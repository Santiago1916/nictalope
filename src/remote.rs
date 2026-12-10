//! Local-first remote web terminal (`[remote]`, off by default).
//!
//! Serves an embedded mobile-first PWA and a WebSocket endpoint (`/ws`) on a single TCP port using
//! `std::net::TcpListener` and `tungstenite` (no `tokio`, no cloud, no external CDNs).
//!
//! Security:
//! - Disabled by default (`[remote] enabled = false`); `bind` defaults to `127.0.0.1` in config.
//! - Ephemeral 192-bit token generated per start (rotatable on demand, invalidating all sessions).
//! - Constant-time token comparison (`bridge::same_token`), per-IP rate limiting on failed auth,
//!   `HttpOnly; SameSite=Strict` cookie exchange (stripping `?t=` via `302 /`), and `Origin` ==
//!   `Host` validation on WebSocket upgrades against CSWSH.
//! - `read_only` and `allow_spawn` are enforced server-side on every WebSocket command.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tungstenite::Message;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::WebSocketConfig;

use crate::bridge::same_token;
use crate::layout::PaneId;

pub mod qr;

/// Embedded mobile-first PWA (HTML + CSS + JS, zero external network dependencies).
const UI_HTML: &str = include_str!("remote/ui.html");
const MANIFEST_JSON: &str = r##"{"name":"nictalope remote","short_name":"nictalope","start_url":"/","display":"standalone","background_color":"#0a0a0a","theme_color":"#0a0a0a"}"##;

const COOKIE_NAME: &str = "nictalope_remote";
const MAX_CONNECTIONS: usize = 16;
const MAX_HTTP_REQ: usize = 16 * 1024;
const MAX_AUDIO_REQ: usize = 4 * 1024 * 1024;
const MAX_WS_MSG: usize = 256 * 1024;
const MAX_AUTH_FAILS: u32 = 10;
const AUTH_WINDOW: Duration = Duration::from_secs(60);
const MAX_HISTORY: usize = 500;
const POLL_MS: u64 = 40;

pub type Wake = crate::waker::Waker;

/// `[remote]` section in `config.toml`.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct RemoteConfig {
    /// Start the remote web server automatically when nictalope launches (off by default).
    pub enabled: bool,
    /// Bind address: `"127.0.0.1"` (loopback), `"0.0.0.0"` (LAN/Tailscale), or a specific IP.
    pub bind: String,
    /// HTTP/WebSocket port (`0` = OS-assigned). Default: `7681`.
    pub port: u16,
    /// View-only mode: blocks typing, sending prompts, approving permissions, and spawning panes.
    pub read_only: bool,
    /// Allow opening new panes or launching configured agents from the remote UI.
    pub allow_spawn: bool,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self { enabled: false, bind: "127.0.0.1".into(), port: 7681, read_only: false, allow_spawn: true }
    }
}

/// Detected local network addresses to make phone pairing one-click.
#[derive(Clone, Debug, Default)]
pub struct NetAddrs {
    pub tailscale: Option<String>,
    pub lan: Option<String>,
}

/// Commands sent from a remote browser client to the desktop `App`.
#[derive(Debug, Clone)]
pub enum RemoteCommand {
    /// Raw bytes/keystrokes to write into a pane's PTY.
    Input { pane: PaneId, data: String },
    /// Prompt text (pasted cleanly + optional Enter via Outbox for TUI agents).
    Send { pane: PaneId, text: String, enter: bool },
    /// Answer a pending permission approval ("allow", "session", or "deny").
    Approval { index: usize, decision: String },
    /// Open a new tab or split pane (optionally running a launcher command).
    Spawn { cwd: Option<PathBuf>, command: Option<String>, split: bool },
    /// Focus a pane in the desktop app.
    Focus { pane: PaneId },
    /// The diff and recent commits of a task (answered as a `task_diff` event).
    TaskDiff { task: u64 },
    /// Make a task in the repo of `pane` (needs `allow_spawn`).
    NewTask { pane: PaneId, title: String, prompt: String },
}

/// Snapshot of a single pane's screen sent over WebSocket.
#[derive(Serialize, Clone, Debug)]
pub struct ScreenPayload {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub pane: PaneId,
    pub cols: usize,
    pub rows: usize,
    pub cursor_row: usize,
    pub cursor_col: usize,
    /// Lines encoded with minimal SGR color escapes (`\x1b[...m`) rendered safely in the browser.
    pub lines: Vec<String>,
}

struct Sub {
    pane: PaneId,
    history: usize,
}

/// Publishes one-off events to the connected clients, from any thread.
#[derive(Clone)]
pub struct Events(Arc<Shared>);

impl Events {
    pub fn publish(&self, json: String) {
        if let Ok(mut guard) = self.0.event_json.lock() {
            guard.0 = guard.0.wrapping_add(1);
            guard.1 = json;
        }
        (self.0.wake)();
    }
}

struct Shared {
    token: Mutex<String>,
    read_only: AtomicBool,
    allow_spawn: AtomicBool,
    generation: AtomicU64,
    stop: AtomicBool,
    active_conns: Arc<AtomicUsize>,
    ws_clients: AtomicUsize,
    state_json: Mutex<(u64, String)>,
    voice_json: Mutex<(u64, String)>,
    /// One-off answers (a task's diff), sent to the clients connected when they arrive.
    event_json: Mutex<(u64, String)>,
    screens: Mutex<HashMap<PaneId, (u64, String)>>,
    subs: Mutex<HashMap<u64, Sub>>,
    next_sub: AtomicU64,
    auth_fails: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    cmd_tx: Sender<RemoteCommand>,
    wake: Wake,
}

impl Shared {
    fn current_token(&self) -> String {
        self.token.lock().map(|t| t.clone()).unwrap_or_default()
    }

    fn verify_token(&self, ip: IpAddr, candidate: &str) -> Result<(), bool> {
        if self.is_rate_limited(ip) {
            return Err(true);
        }
        let expected = self.current_token();
        if !expected.is_empty() && same_token(candidate, &expected) {
            if let Ok(mut m) = self.auth_fails.lock() {
                m.remove(&ip);
            }
            Ok(())
        } else {
            self.record_auth_fail(ip);
            Err(false)
        }
    }

    fn is_rate_limited(&self, ip: IpAddr) -> bool {
        let Ok(mut m) = self.auth_fails.lock() else { return false };
        if let Some((count, since)) = m.get(&ip) {
            if since.elapsed() > AUTH_WINDOW {
                m.remove(&ip);
                return false;
            }
            return *count >= MAX_AUTH_FAILS;
        }
        false
    }

    fn record_auth_fail(&self, ip: IpAddr) {
        let Ok(mut m) = self.auth_fails.lock() else { return };
        if m.len() > 256 {
            m.retain(|_, (_, since)| since.elapsed() <= AUTH_WINDOW);
        }
        let entry = m.entry(ip).or_insert((0, Instant::now()));
        if entry.1.elapsed() > AUTH_WINDOW {
            *entry = (1, Instant::now());
        } else {
            entry.0 = entry.0.saturating_add(1);
        }
    }
}

/// Handle to the running remote HTTP + WebSocket server.
pub struct RemoteServer {
    pub bind_addr: SocketAddr,
    shared: Arc<Shared>,
    cmd_rx: Receiver<RemoteCommand>,
}

impl RemoteServer {
    pub fn start(bind: &str, port: u16, read_only: bool, allow_spawn: bool, wake: Wake) -> anyhow::Result<Self> {
        let ip: IpAddr = bind.trim().parse().map_err(|e| anyhow::anyhow!("dirección inválida '{bind}': {e}"))?;
        let listener = TcpListener::bind(SocketAddr::new(ip, port))?;
        let bind_addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            token: Mutex::new(new_token()),
            read_only: AtomicBool::new(read_only),
            allow_spawn: AtomicBool::new(allow_spawn),
            generation: AtomicU64::new(1),
            stop: AtomicBool::new(false),
            active_conns: Arc::new(AtomicUsize::new(0)),
            ws_clients: AtomicUsize::new(0),
            state_json: Mutex::new((0, String::new())),
            voice_json: Mutex::new((0, String::new())),
            event_json: Mutex::new((0, String::new())),
            screens: Mutex::new(HashMap::new()),
            subs: Mutex::new(HashMap::new()),
            next_sub: AtomicU64::new(1),
            auth_fails: Mutex::new(HashMap::new()),
            cmd_tx,
            wake,
        });

        let s = shared.clone();
        std::thread::Builder::new().name("nictalope-remote".into()).spawn(move || accept_loop(listener, s))?;

        Ok(Self { bind_addr, shared, cmd_rx })
    }

    pub fn token(&self) -> String {
        self.shared.current_token()
    }

    pub fn rotate_token(&self) -> String {
        let tok = new_token();
        if let Ok(mut guard) = self.shared.token.lock() {
            *guard = tok.clone();
        }
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        tok
    }

    pub fn set_read_only(&self, v: bool) {
        self.shared.read_only.store(v, Ordering::SeqCst);
    }

    pub fn read_only(&self) -> bool {
        self.shared.read_only.load(Ordering::SeqCst)
    }

    pub fn set_allow_spawn(&self, v: bool) {
        self.shared.allow_spawn.store(v, Ordering::SeqCst);
    }

    pub fn allow_spawn(&self) -> bool {
        self.shared.allow_spawn.load(Ordering::SeqCst)
    }

    pub fn client_count(&self) -> usize {
        self.shared.ws_clients.load(Ordering::Relaxed)
    }

    /// Pairing URL for `display_host` (e.g. Tailscale IP, LAN IP, or `127.0.0.1`).
    pub fn pairing_url(&self, display_host: &str) -> String {
        format!("http://{}:{}/?t={}", display_host, self.bind_addr.port(), self.token())
    }

    pub fn publish_state(&self, json: String) {
        if let Ok(mut guard) = self.shared.state_json.lock()
            && guard.1 != json
        {
            guard.0 = guard.0.wrapping_add(1);
            guard.1 = json;
        }
    }

    /// Broadcasts a spoken agent reply or approval announcement to connected remote clients.
    pub fn publish_voice(&self, json: String) {
        if let Ok(mut guard) = self.shared.voice_json.lock() {
            guard.0 = guard.0.wrapping_add(1);
            guard.1 = json;
        }
    }

    /// A handle a worker thread can publish one-off events with (a task's diff).
    pub fn events(&self) -> Events {
        Events(self.shared.clone())
    }

    /// The port it listens on (for a link to the page without the token).
    pub fn port(&self) -> u16 {
        self.bind_addr.port()
    }

    pub fn publish_screen(&self, pane: PaneId, json: String) {
        if let Ok(mut guard) = self.shared.screens.lock() {
            let entry = guard.entry(pane).or_insert_with(|| (0, String::new()));
            if entry.1 != json {
                entry.0 = entry.0.wrapping_add(1);
                entry.1 = json;
            }
        }
    }

    /// Panes currently watched by at least one connected remote client, with their max requested history.
    pub fn subscribed_panes(&self) -> Vec<(PaneId, usize)> {
        let Ok(subs) = self.shared.subs.lock() else { return Vec::new() };
        let mut by_pane: HashMap<PaneId, usize> = HashMap::new();
        for sub in subs.values() {
            let h = sub.history.min(MAX_HISTORY);
            by_pane.entry(sub.pane).and_modify(|e| *e = (*e).max(h)).or_insert(h);
        }
        by_pane.into_iter().collect()
    }

    pub fn take_commands(&self) -> Vec<RemoteCommand> {
        self.cmd_rx.try_iter().collect()
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 192-bit random hex token (48 chars: fits comfortably in QR Version 5 with any IPv4 + port).
fn new_token() -> String {
    let full = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    full[..48].to_string()
}

/// Detects the machine's Tailscale IPv4 (`100.64.0.0/10`) and primary LAN IPv4 without extra crates.
pub fn detect_net_addrs() -> NetAddrs {
    NetAddrs { tailscale: detect_tailscale_ip(), lan: detect_lan_ip() }
}

fn detect_tailscale_ip() -> Option<String> {
    let out = std::process::Command::new("tailscale").args(["ip", "-4"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .map(str::trim)
        .find(|line| line.parse::<Ipv4Addr>().is_ok_and(|ip| ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1])))
        .map(str::to_string)
}

fn detect_lan_ip() -> Option<String> {
    // Standard zero-packet route lookup: asks the OS which local interface reaches the internet.
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip.to_string()),
        _ => None,
    }
}

// ------------------------------------------------------------------ server loop

struct ConnSlot(Arc<AtomicUsize>);

impl ConnSlot {
    fn take(counter: &Arc<AtomicUsize>) -> Option<Self> {
        if counter.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            counter.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(counter.clone()))
    }
}

impl Drop for ConnSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let Some(slot) = ConnSlot::take(&shared.active_conns) else {
                    drop(stream);
                    continue;
                };
                let s = shared.clone();
                let _ = std::thread::Builder::new().name("nictalope-remote-conn".into()).spawn(move || {
                    let _slot = slot;
                    handle_connection(stream, peer.ip(), s);
                });
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn handle_connection(stream: TcpStream, ip: IpAddr, shared: Arc<Shared>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    // Peek the HTTP request line + headers to decide whether to upgrade to WebSocket.
    let mut peek_buf = [0u8; 4096];
    let n = match stream.peek(&mut peek_buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let head = String::from_utf8_lossy(&peek_buf[..n]);
    let is_ws = head.starts_with("GET /ws")
        && head.lines().any(|l| l.to_ascii_lowercase().starts_with("upgrade:") && l.to_ascii_lowercase().contains("websocket"));

    if is_ws {
        handle_ws(stream, ip, shared);
    } else {
        handle_http(stream, ip, shared);
    }
}

// ------------------------------------------------------------------ HTTP handler

fn handle_http(mut stream: TcpStream, ip: IpAddr, shared: Arc<Shared>) {
    let Some((head, body)) = read_http_raw(&mut stream) else { return };
    let mut lines = head.lines();
    let Some(req_line) = lines.next() else { return };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let mut cookie_tok = None;
    let mut content_type = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("cookie") {
                cookie_tok = extract_cookie(v, COOKIE_NAME);
            } else if k.trim().eq_ignore_ascii_case("content-type") {
                content_type = v.trim().to_ascii_lowercase();
            }
        }
    }

    match (method, path) {
        ("GET", "/manifest.webmanifest") => {
            write_http(&mut stream, "200 OK", "application/manifest+json; charset=utf-8", &[], MANIFEST_JSON);
        }
        ("POST", "/voice") => {
            let authed = cookie_tok.as_deref().is_some_and(|c| shared.verify_token(ip, c).is_ok());
            if !authed {
                write_http(&mut stream, "401 Unauthorized", "application/json", &[], r#"{"ok":false,"error":"unauthorized"}"#);
                return;
            }
            if shared.read_only.load(Ordering::Relaxed) {
                write_http(&mut stream, "403 Forbidden", "application/json", &[], r#"{"ok":false,"error":"read_only"}"#);
                return;
            }
            let ext = if content_type.contains("mp4") || content_type.contains("m4a") {
                "m4a"
            } else if content_type.contains("wav") {
                "wav"
            } else if content_type.contains("ogg") {
                "ogg"
            } else {
                "webm"
            };
            let locale = extract_query_param(query, "lang").unwrap_or_else(|| "es-ES".into());
            let tmp = std::env::temp_dir().join(format!("nictalope-voice-{}.{ext}", uuid::Uuid::new_v4().simple()));
            if std::fs::write(&tmp, &body).is_err() {
                write_http(&mut stream, "500 Internal Server Error", "application/json", &[], r#"{"ok":false,"error":"io"}"#);
                return;
            }
            let res = crate::voice::transcribe_file(&tmp, &locale);
            let _ = std::fs::remove_file(&tmp);
            match res {
                Ok(text) => {
                    let payload = serde_json::json!({"ok": true, "text": text}).to_string();
                    write_http(&mut stream, "200 OK", "application/json; charset=utf-8", &[], &payload);
                }
                Err(err) => {
                    let payload = serde_json::json!({"ok": false, "error": err}).to_string();
                    write_http(&mut stream, "422 Unprocessable Entity", "application/json; charset=utf-8", &[], &payload);
                }
            }
        }
        ("POST", "/auth") => {
            let body_str = String::from_utf8_lossy(&body);
            let tok = serde_json::from_str::<Value>(&body_str)
                .ok()
                .and_then(|v| v["token"].as_str().map(str::to_string))
                .unwrap_or_default();
            match shared.verify_token(ip, &tok) {
                Ok(()) => {
                    let cookie = format!("{COOKIE_NAME}={tok}; HttpOnly; SameSite=Strict; Path=/");
                    write_http(
                        &mut stream,
                        "200 OK",
                        "application/json; charset=utf-8",
                        &[("Set-Cookie", &cookie)],
                        r#"{"ok":true}"#,
                    );
                }
                Err(true) => write_http(
                    &mut stream,
                    "429 Too Many Requests",
                    "application/json",
                    &[],
                    r#"{"ok":false,"error":"rate_limited"}"#,
                ),
                Err(false) => write_http(
                    &mut stream,
                    "401 Unauthorized",
                    "application/json",
                    &[],
                    r#"{"ok":false,"error":"invalid_token"}"#,
                ),
            }
        }
        ("GET", "/") => {
            // Pairing link `/?t=<token>`: exchange for an HttpOnly cookie and redirect to `/` to strip token from URL.
            if let Some(q_tok) = extract_query_param(query, "t").or_else(|| extract_query_param(query, "token")) {
                match shared.verify_token(ip, &q_tok) {
                    Ok(()) => {
                        let cookie = format!("{COOKIE_NAME}={q_tok}; HttpOnly; SameSite=Strict; Path=/");
                        write_http(
                            &mut stream,
                            "302 Found",
                            "text/plain; charset=utf-8",
                            &[("Set-Cookie", &cookie), ("Location", "/")],
                            "Redirecting...",
                        );
                        return;
                    }
                    Err(true) => {
                        write_http(
                            &mut stream,
                            "429 Too Many Requests",
                            "text/plain; charset=utf-8",
                            &[],
                            "Too many attempts. Try again in a minute.",
                        );
                        return;
                    }
                    Err(false) => {}
                }
            }
            let authed = cookie_tok.as_deref().is_some_and(|c| shared.verify_token(ip, c).is_ok());
            let html = UI_HTML.replace("__NICTALOPE_AUTHED__", if authed { "true" } else { "false" });
            write_http(&mut stream, "200 OK", "text/html; charset=utf-8", &[("Cache-Control", "no-store")], &html);
        }
        _ => {
            write_http(&mut stream, "404 Not Found", "text/plain; charset=utf-8", &[], "Not found");
        }
    }
}

fn read_http_raw(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 4096];
    let mut content_len = 0usize;
    let mut header_end = None;
    let mut max_total = MAX_HTTP_REQ;
    loop {
        let n = match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => break,
            Err(_) => return None,
        };
        if buf.len() + n > max_total {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&buf[..pos]);
            if head.starts_with("POST /voice") {
                max_total = MAX_AUDIO_REQ;
            }
            for line in head.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0).min(max_total);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            break;
        }
    }
    let end = header_end.unwrap_or(buf.len());
    let head_len = end.saturating_sub(4).min(buf.len());
    let head = String::from_utf8(buf[..head_len].to_vec()).ok()?;
    let body = if end <= buf.len() { buf[end..].to_vec() } else { Vec::new() };
    Some((head, body))
}

fn write_http(stream: &mut TcpStream, status: &str, content_type: &str, extra: &[(&str, &str)], body: &str) {
    let mut resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        resp.push_str(&format!("{k}: {v}\r\n"));
    }
    resp.push_str("\r\n");
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

// ------------------------------------------------------------------ WebSocket handler

#[allow(clippy::result_large_err)]
fn handle_ws(stream: TcpStream, ip: IpAddr, shared: Arc<Shared>) {
    let epoch = shared.generation.load(Ordering::SeqCst);
    let auth_shared = shared.clone();

    let cfg = WebSocketConfig::default().max_message_size(Some(MAX_WS_MSG)).max_frame_size(Some(MAX_WS_MSG));
    let Ok(mut ws) = tungstenite::accept_hdr_with_config(
        stream,
        move |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            // 1. Validate Origin against Host (anti-CSWSH).
            if let Some(origin) = req.headers().get("origin").and_then(|v| v.to_str().ok()) {
                let host = req.headers().get("host").and_then(|v| v.to_str().ok()).unwrap_or("");
                if !origin_matches_host(origin, host) {
                    return Err(reject(403, "Forbidden origin"));
                }
            }
            // 2. Authenticate via HttpOnly cookie, Bearer header, or query param.
            let candidate = req
                .headers()
                .get("cookie")
                .and_then(|v| v.to_str().ok())
                .and_then(|c| extract_cookie(c, COOKIE_NAME))
                .or_else(|| {
                    req.headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|h| h.strip_prefix("Bearer ").map(str::to_string))
                })
                .or_else(|| {
                    req.uri().query().and_then(|q| extract_query_param(q, "t").or_else(|| extract_query_param(q, "token")))
                })
                .unwrap_or_default();

            match auth_shared.verify_token(ip, &candidate) {
                Ok(()) => Ok(resp),
                Err(true) => Err(reject(429, "Rate limited")),
                Err(false) => Err(reject(401, "Unauthorized")),
            }
        },
        Some(cfg),
    ) else {
        return;
    };

    let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(POLL_MS)));
    let _ = ws.get_ref().set_write_timeout(Some(Duration::from_secs(5)));

    let sub_id = shared.next_sub.fetch_add(1, Ordering::Relaxed);
    shared.ws_clients.fetch_add(1, Ordering::Relaxed);
    (shared.wake)();

    let mut sent_state_ver = 0u64;
    let mut sent_voice_ver = shared.voice_json.lock().map(|g| g.0).unwrap_or(0);
    let mut sent_event_ver = shared.event_json.lock().map(|g| g.0).unwrap_or(0);
    let mut watched_pane: Option<PaneId> = None;
    let mut sent_screen_ver = 0u64;

    while !shared.stop.load(Ordering::Relaxed) && shared.generation.load(Ordering::SeqCst) == epoch {
        // Push latest sidebar/approvals state if changed.
        let next_state = shared
            .state_json
            .lock()
            .ok()
            .and_then(|g| if g.0 != sent_state_ver && !g.1.is_empty() { Some((g.0, g.1.clone())) } else { None });
        if let Some((ver, payload)) = next_state {
            if ws.send(Message::Text(payload.into())).is_err() {
                break;
            }
            sent_state_ver = ver;
        }

        // Push spoken reply/approval announcement if a new one arrived.
        let next_voice = shared
            .voice_json
            .lock()
            .ok()
            .and_then(|g| if g.0 != sent_voice_ver && !g.1.is_empty() { Some((g.0, g.1.clone())) } else { None });
        if let Some((ver, payload)) = next_voice {
            if ws.send(Message::Text(payload.into())).is_err() {
                break;
            }
            sent_voice_ver = ver;
        }

        // Push a one-off event (a task's diff) if a new one arrived.
        let next_event = shared
            .event_json
            .lock()
            .ok()
            .and_then(|g| if g.0 != sent_event_ver && !g.1.is_empty() { Some((g.0, g.1.clone())) } else { None });
        if let Some((ver, payload)) = next_event {
            if ws.send(Message::Text(payload.into())).is_err() {
                break;
            }
            sent_event_ver = ver;
        }

        // Push latest screen for the subscribed pane if changed.
        if let Some(pid) = watched_pane {
            let next_screen = shared.screens.lock().ok().and_then(|m| {
                m.get(&pid).and_then(|(v, s)| if *v != sent_screen_ver && !s.is_empty() { Some((*v, s.clone())) } else { None })
            });
            if let Some((ver, payload)) = next_screen {
                if ws.send(Message::Text(payload.into())).is_err() {
                    break;
                }
                sent_screen_ver = ver;
            }
        }

        // Read incoming client messages (non-blocking via short read timeout).
        match ws.read() {
            Ok(Message::Text(txt)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                    handle_ws_command(&v, sub_id, &shared, &mut watched_pane, &mut sent_screen_ver);
                }
            }
            Ok(Message::Ping(p)) => {
                if ws.send(Message::Pong(p)).is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(ref e)) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }

    if let Ok(mut subs) = shared.subs.lock() {
        subs.remove(&sub_id);
    }
    shared.ws_clients.fetch_sub(1, Ordering::Relaxed);
    (shared.wake)();
}

fn handle_ws_command(v: &Value, sub_id: u64, shared: &Arc<Shared>, watched_pane: &mut Option<PaneId>, sent_screen_ver: &mut u64) {
    let ro = shared.read_only.load(Ordering::Relaxed);
    match v["type"].as_str().unwrap_or("") {
        "subscribe" => {
            if let Some(pane) = v["pane"].as_u64() {
                let history = v["history"].as_u64().unwrap_or(200) as usize;
                *watched_pane = Some(pane);
                *sent_screen_ver = 0;
                if let Ok(mut subs) = shared.subs.lock() {
                    subs.insert(sub_id, Sub { pane, history: history.min(MAX_HISTORY) });
                }
                (shared.wake)();
            }
        }
        "input" if !ro => {
            if let (Some(pane), Some(data)) = (v["pane"].as_u64(), v["data"].as_str()) {
                let _ = shared.cmd_tx.send(RemoteCommand::Input { pane, data: data.to_string() });
                (shared.wake)();
            }
        }
        "send" if !ro => {
            if let (Some(pane), Some(text)) = (v["pane"].as_u64(), v["text"].as_str()) {
                let enter = v["enter"].as_bool().unwrap_or(true);
                let _ = shared.cmd_tx.send(RemoteCommand::Send { pane, text: text.to_string(), enter });
                (shared.wake)();
            }
        }
        "approval" if !ro => {
            if let (Some(index), Some(decision)) = (v["index"].as_u64(), v["decision"].as_str())
                && matches!(decision, "allow" | "session" | "deny")
            {
                let _ = shared.cmd_tx.send(RemoteCommand::Approval { index: index as usize, decision: decision.to_string() });
                (shared.wake)();
            }
        }
        "spawn" if !ro && shared.allow_spawn.load(Ordering::Relaxed) => {
            let cwd = v["cwd"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from);
            let command = v["command"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let split = v["split"].as_bool().unwrap_or(false);
            let _ = shared.cmd_tx.send(RemoteCommand::Spawn { cwd, command, split });
            (shared.wake)();
        }
        "task_diff" => {
            if let Some(task) = v["task"].as_u64() {
                let _ = shared.cmd_tx.send(RemoteCommand::TaskDiff { task });
                (shared.wake)();
            }
        }
        "new_task" if !ro && shared.allow_spawn.load(Ordering::Relaxed) => {
            let title = v["title"].as_str().map(str::trim).unwrap_or("");
            if let Some(pane) = v["pane"].as_u64()
                && !title.is_empty()
            {
                let prompt = v["prompt"].as_str().unwrap_or("").chars().take(20_000).collect();
                let title = title.chars().take(200).collect();
                let _ = shared.cmd_tx.send(RemoteCommand::NewTask { pane, title, prompt });
                (shared.wake)();
            }
        }
        "focus" => {
            if let Some(pane) = v["pane"].as_u64() {
                let _ = shared.cmd_tx.send(RemoteCommand::Focus { pane });
                (shared.wake)();
            }
        }
        _ => {}
    }
}

fn reject(code: u16, msg: &str) -> ErrorResponse {
    tungstenite::http::Response::builder().status(code).body(Some(msg.to_string())).expect("valid error response")
}

/// Validates that an HTTP `Origin` header matches the request `Host` header (host + optional port).
pub(crate) fn origin_matches_host(origin: &str, host: &str) -> bool {
    let stripped = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")).unwrap_or("");
    let origin_host = stripped.split('/').next().unwrap_or("");
    !host.is_empty() && origin_host.eq_ignore_ascii_case(host.trim())
}

pub(crate) fn extract_cookie(header: &str, name: &str) -> Option<String> {
    for part in header.split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k.trim() == name
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

pub(crate) fn extract_query_param(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == name
            && !v.is_empty()
        {
            return Some(v.to_string());
        }
    }
    None
}

// ------------------------------------------------------------------ screen capture

/// Renders the visible grid + up to `history` scrollback lines from an `alacritty_terminal::Term`
/// into compact SGR-colored strings, optionally redacting secrets (`[secrets] mask`).
pub fn capture_screen<T: EventListener>(pane: PaneId, term: &Term<T>, history: usize, mask_secrets: bool) -> ScreenPayload {
    let grid = term.grid();
    let cols = grid.columns();
    let rows = grid.screen_lines();
    let avail_hist = grid.history_size().min(history.min(MAX_HISTORY));
    let start_line = -(avail_hist as i32);

    let mut lines = Vec::with_capacity(avail_hist + rows);
    for l in start_line..(rows as i32) {
        let row = &grid[Line(l)];
        let mut plain = String::with_capacity(cols);
        let mut last_non_space = 0usize;
        for c in 0..cols {
            let cell = &row[Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            plain.push(cell.c);
            if cell.c != ' ' {
                last_non_space = c + 1;
            }
        }
        if last_non_space == 0 {
            lines.push(String::new());
            continue;
        }
        if mask_secrets {
            let redacted = crate::secrets_guard::redact(plain.trim_end());
            if redacted != plain.trim_end() {
                lines.push(redacted);
                continue;
            }
        }
        let mut out = String::with_capacity(last_non_space + 16);
        let mut cur_fg: Option<Color> = None;
        let mut cur_bold = false;
        for c in 0..last_non_space {
            let cell = &row[Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let bold = cell.flags.contains(Flags::BOLD);
            let fg = (cell.fg != Color::Named(NamedColor::Foreground)).then_some(cell.fg);
            if fg != cur_fg || bold != cur_bold {
                out.push_str("\x1b[0");
                if bold {
                    out.push_str(";1");
                }
                if let Some(color) = fg {
                    push_sgr_fg(&mut out, color);
                }
                out.push('m');
                cur_fg = fg;
                cur_bold = bold;
            }
            out.push(cell.c);
        }
        if cur_fg.is_some() || cur_bold {
            out.push_str("\x1b[0m");
        }
        lines.push(out);
    }

    let cursor = grid.cursor.point;
    ScreenPayload {
        kind: "screen",
        pane,
        cols,
        rows,
        cursor_row: avail_hist + cursor.line.0.max(0) as usize,
        cursor_col: cursor.column.0,
        lines,
    }
}

fn push_sgr_fg(out: &mut String, color: Color) {
    match color {
        Color::Named(n) => {
            let code = match n {
                NamedColor::Black => 30,
                NamedColor::Red => 31,
                NamedColor::Green => 32,
                NamedColor::Yellow => 33,
                NamedColor::Blue => 34,
                NamedColor::Magenta => 35,
                NamedColor::Cyan => 36,
                NamedColor::White => 37,
                NamedColor::BrightBlack => 90,
                NamedColor::BrightRed => 91,
                NamedColor::BrightGreen => 92,
                NamedColor::BrightYellow => 93,
                NamedColor::BrightBlue => 94,
                NamedColor::BrightMagenta => 95,
                NamedColor::BrightCyan => 96,
                NamedColor::BrightWhite => 97,
                _ => return,
            };
            out.push_str(&format!(";{code}"));
        }
        Color::Indexed(idx) => out.push_str(&format!(";38;5;{idx}")),
        Color::Spec(rgb) => out.push_str(&format!(";38;2;{};{};{}", rgb.r, rgb.g, rgb.b)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noop_wake() -> Wake {
        Arc::new(|| {})
    }

    #[test]
    fn origin_cookie_and_query_helpers() {
        assert!(origin_matches_host("http://100.64.1.2:7681", "100.64.1.2:7681"));
        assert!(origin_matches_host("https://mac.tailnet.ts.net/", "mac.tailnet.ts.net"));
        assert!(!origin_matches_host("http://evil.com", "127.0.0.1:7681"));
        assert!(!origin_matches_host("http://127.0.0.1:7681.evil.com", "127.0.0.1:7681"));
        assert_eq!(extract_cookie("a=1; nictalope_remote=secret123; b=2", COOKIE_NAME).as_deref(), Some("secret123"));
        assert_eq!(extract_query_param("foo=1&t=abc999&bar=2", "t").as_deref(), Some("abc999"));
    }

    #[test]
    fn http_pairing_exchanges_token_for_httponly_cookie_and_rate_limits() {
        let srv = RemoteServer::start("127.0.0.1", 0, false, true, noop_wake()).unwrap();
        let addr = srv.bind_addr;
        let tok = srv.token();

        // 1. Valid pairing URL returns 302 -> / with HttpOnly SameSite=Strict cookie.
        let mut s = TcpStream::connect(addr).unwrap();
        write!(s, "GET /?t={tok} HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 302 Found"));
        assert!(resp.contains("HttpOnly; SameSite=Strict"));
        assert!(resp.contains("Location: /"));

        // 2. Repeated invalid POST /auth triggers 429 rate limit.
        let mut got_429 = false;
        for _ in 0..=MAX_AUTH_FAILS {
            let mut s = TcpStream::connect(addr).unwrap();
            let body = r#"{"token":"wrong"}"#;
            write!(
                s,
                "POST /auth HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            if r.starts_with("HTTP/1.1 429") {
                got_429 = true;
                break;
            }
        }
        assert!(got_429, "expected 429 after repeated failed auth attempts");
    }

    #[test]
    fn ws_rejects_bad_origin_and_enforces_read_only() {
        let srv = RemoteServer::start("127.0.0.1", 0, true, false, noop_wake()).unwrap();
        let addr = srv.bind_addr;
        let tok = srv.token();

        // 1. Cross-origin WebSocket upgrade must be rejected (403).
        let bad_req = tungstenite::http::Request::builder()
            .uri(format!("ws://{addr}/ws?t={tok}"))
            .header("Host", addr.to_string())
            .header("Origin", "http://evil.example")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(())
            .unwrap();
        assert!(tungstenite::connect(bad_req).is_err());

        // 2. Valid WebSocket connects, receives state, and read_only blocks input/approval/spawn.
        srv.publish_state(r#"{"type":"state","read_only":true,"panes":[],"approvals":[]}"#.into());
        let ok_req = tungstenite::http::Request::builder()
            .uri(format!("ws://{addr}/ws?t={tok}"))
            .header("Host", addr.to_string())
            .header("Origin", format!("http://{addr}"))
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(())
            .unwrap();
        let (mut ws, _) = tungstenite::connect(ok_req).expect("valid ws connects");
        let msg = ws.read().expect("initial state");
        assert!(msg.to_text().unwrap().contains("\"type\":\"state\""));

        // Send mutating commands while read_only = true -> must be ignored.
        ws.send(Message::Text(r#"{"type":"input","pane":1,"data":"rm -rf /"}"#.into())).unwrap();
        ws.send(Message::Text(r#"{"type":"approval","index":0,"decision":"allow"}"#.into())).unwrap();
        ws.send(Message::Text(r#"{"type":"spawn","command":"claude"}"#.into())).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        assert!(srv.take_commands().is_empty());

        // Turn off read_only -> input now arrives.
        srv.set_read_only(false);
        ws.send(Message::Text(r#"{"type":"send","pane":1,"text":"hi","enter":true}"#.into())).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        let cmds = srv.take_commands();
        assert_eq!(cmds.len(), 1);
        assert!(matches!(&cmds[0], RemoteCommand::Send { pane: 1, text, enter: true } if text == "hi"));

        // Voice broadcast reaches the connected WebSocket client in real time.
        srv.publish_voice(r#"{"type":"voice","kind":"approval","pane":1,"text":"Claude necesita una decisión"}"#.into());
        let voice_msg = ws.read().expect("voice broadcast");
        let voice_txt = voice_msg.to_text().unwrap();
        assert!(voice_txt.contains("\"type\":\"voice\"") && voice_txt.contains("\"kind\":\"approval\""));
    }
}
