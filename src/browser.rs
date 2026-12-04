//! Visor de navegador local por Chrome DevTools Protocol (CDP), sin ventana externa ni WebView pesado.
//!
//! Sirve dos casos con la misma pieza:
//! - **Agentes con Playwright MCP (`--headless`):** cuando un proceso hijo del panel abre un puerto
//!   CDP en `127.0.0.1`, nictalope lo detecta en segundo plano y muestra la página en vivo en un
//!   panel dividido (`Page.startScreencast`), reenviando clics, rueda y teclado por CDP.
//! - **Uso directo (`Playwright: tests con UI`, `show-report` o `localhost:PUERTO`):** si el panel
//!   todavía no tiene un navegador headless propio, nictalope lanza Chrome/Chromium/Edge del sistema
//!   en modo `--headless=new` con un perfil temporal y lo cierra al cerrar el panel (0 MB en reposo).

use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::Message;

use crate::layout::PaneId;
use crate::waker::Waker;

/// Tope de píxeles por cuadro recibido del screencast (defensa ante respuestas corruptas).
const MAX_FRAME_PIXELS: u64 = 4_096 * 4_096;

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct BrowserConfig {
    /// Activa el visor integrado por CDP y la detección de sesiones headless de Playwright.
    pub enabled: bool,
    /// Abre automáticamente el panel lateral cuando un agente levanta un navegador CDP en un panel.
    pub auto_open: bool,
    /// Dónde acoplar el visor: `"right"` o `"bottom"`.
    pub dock: String,
    /// Ancho (o alto si va abajo) inicial del panel dividido.
    pub size: f32,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self { enabled: true, auto_open: true, dock: "right".into(), size: 540.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dock {
    Right,
    Bottom,
}

impl Dock {
    pub fn from_cfg(s: &str) -> Self {
        if s.eq_ignore_ascii_case("bottom") { Self::Bottom } else { Self::Right }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Right => Self::Bottom,
            Self::Bottom => Self::Right,
        }
    }
}

/// Pestaña abierta en el navegador remoto (`/json/list`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageTab {
    pub id: String,
    pub title: String,
    pub url: String,
    pub ws_url: String,
}

/// Último cuadro decodificado listo para subir a textura en `egui`.
pub struct Frame {
    pub seq: u64,
    pub w: usize,
    pub h: usize,
    pub css_w: f32,
    pub css_h: f32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct StatusSnap {
    pub port: Option<u16>,
    pub tabs: Vec<PageTab>,
    pub active_tab: Option<String>,
    pub current_url: String,
    pub current_title: String,
    pub connecting: bool,
    pub managed: bool,
    pub error: Option<String>,
}

pub struct Shared {
    pub status: StatusSnap,
    pub frame: Option<Frame>,
}

impl Default for Shared {
    fn default() -> Self {
        Self { status: StatusSnap { connecting: true, ..Default::default() }, frame: None }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum MouseKind {
    Moved,
    Pressed,
    Released,
    Wheel { dx: f32, dy: f32 },
}

#[derive(Clone, Copy, Debug)]
pub enum MouseBtn {
    None,
    Left,
    Middle,
    Right,
}

impl MouseBtn {
    fn cdp_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }
}

pub enum Cmd {
    Navigate(String),
    Reload,
    Back,
    Forward,
    SelectTab(String),
    NewTab(String),
    CloseTab(String),
    Viewport(u32, u32),
    Mouse { kind: MouseKind, x: f32, y: f32, button: MouseBtn, clicks: u8, modifiers: i32 },
    Key { key: String, code: String, vk: i32, text: Option<String>, modifiers: i32 },
    InsertText(String),
}

pub enum Source {
    /// Conectarse a un puerto CDP ya abierto (p. ej. `@playwright/mcp --headless`).
    Attach(u16),
    /// Lanzar un navegador headless propio de nictalope apuntando a `url`.
    Managed { initial_url: String },
}

pub struct Session {
    tx: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    pub shared: Arc<Mutex<Shared>>,
    /// The Chromium nictalope launched, once it runs. The session kills it, not its thread: when the
    /// app quits, the process ends before that thread sees `stop`, and Chromium and its profile
    /// would stay behind.
    managed: Arc<Mutex<Option<ManagedProc>>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Killing it and deleting its profile (~100 ms for a used one) runs on a thread of its own,
        // off the UI thread. On quit, `shutdown` does it before returning.
        if let Some(p) = self.take_managed() {
            let _ = std::thread::Builder::new().name("nictalope-cdp-close".into()).spawn(move || drop(p));
        }
    }
}

impl Session {
    pub fn spawn(source: Source, wake: Waker) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let managed = Arc::new(Mutex::new(None));
        let (stop2, shared2, managed2) = (stop.clone(), shared.clone(), managed.clone());
        let _ = std::thread::Builder::new()
            .name("nictalope-cdp".into())
            .spawn(move || session_loop(source, rx, stop2, shared2, managed2, wake));
        Self { tx, stop, shared, managed }
    }

    /// Stops the session and hands over its Chromium. `stop` is set with the slot locked, so a
    /// Chromium that is still being launched is either here already or killed by the launcher.
    fn take_managed(&self) -> Option<ManagedProc> {
        let mut slot = self.managed.lock().unwrap_or_else(|p| p.into_inner());
        self.stop.store(true, Ordering::Relaxed);
        slot.take()
    }

    /// On quit: kills nictalope's Chromium and deletes its profile before returning.
    pub fn shutdown(self) {
        drop(self.take_managed());
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
}

// ------------------------------------------------------------------ detector de puertos CDP

#[derive(Default)]
struct ProbeInbox {
    panes: Vec<(PaneId, Vec<u16>)>,
}

/// Descubre en segundo plano cuáles de los puertos TCP de cada panel hablan CDP (`/json/version`).
pub struct PortProbe {
    inbox: Arc<Mutex<ProbeInbox>>,
    found: Arc<Mutex<HashMap<PaneId, u16>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for PortProbe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl PortProbe {
    pub fn spawn(wake: Waker) -> Self {
        let inbox = Arc::new(Mutex::new(ProbeInbox::default()));
        let found = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (i2, f2, s2) = (inbox.clone(), found.clone(), stop.clone());
        let _ = std::thread::Builder::new().name("nictalope-cdp-probe".into()).spawn(move || probe_loop(i2, f2, s2, wake));
        Self { inbox, found, stop }
    }

    pub fn update(&self, panes: Vec<(PaneId, Vec<u16>)>) {
        if let Ok(mut g) = self.inbox.lock() {
            g.panes = panes;
        }
    }

    pub fn cdp_ports(&self) -> HashMap<PaneId, u16> {
        self.found.lock().map(|m| m.clone()).unwrap_or_default()
    }
}

fn probe_loop(inbox: Arc<Mutex<ProbeInbox>>, found: Arc<Mutex<HashMap<PaneId, u16>>>, stop: Arc<AtomicBool>, wake: Waker) {
    let mut known: HashMap<u16, bool> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let panes = inbox.lock().map(|g| g.panes.clone()).unwrap_or_default();
        let active_ports: HashSet<u16> = panes.iter().flat_map(|(_, ps)| ps.iter().copied()).collect();
        known.retain(|p, _| active_ports.contains(p));
        if known.len() > 512 {
            known.clear();
        }
        for &port in &active_ports {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            known.entry(port).or_insert_with(|| probe_cdp_port(port));
        }
        let mut map = HashMap::new();
        for (pane, ps) in &panes {
            if let Some(&p) = ps.iter().find(|p| known.get(p).copied().unwrap_or(false)) {
                map.insert(*pane, p);
            }
        }
        let changed = found.lock().map(|mut g| {
            let diff = *g != map;
            if diff {
                *g = map;
            }
            diff
        });
        if changed.unwrap_or(false) {
            wake();
        }
        for _ in 0..8 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

pub fn is_cdp_version_json(body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(body) else { return false };
    v.get("webSocketDebuggerUrl").and_then(Value::as_str).is_some_and(|u| u.starts_with("ws://"))
        && v.get("Browser").and_then(Value::as_str).is_some()
}

fn probe_cdp_port(port: u16) -> bool {
    http_get_local(port, "/json/version", Duration::from_millis(180)).is_some_and(|body| is_cdp_version_json(&body))
}

// ------------------------------------------------------------------ navegador gestionado

struct ManagedProc {
    child: Child,
    profile_dir: PathBuf,
}

impl Drop for ManagedProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

/// Busca un navegador basado en Chromium instalado en el sistema (o en la caché de Playwright).
pub fn find_browser_binary() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("NICTALOPE_BROWSER_BIN") {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let fixed = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ];
        for c in fixed {
            let p = PathBuf::from(c);
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(home) = dirs::home_dir()
            && let Ok(rd) = std::fs::read_dir(home.join("Library/Caches/ms-playwright"))
        {
            for e in rd.flatten() {
                let p = e.path();
                for sub in [
                    "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
                    "chrome-mac/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
                    "chrome-headless-shell-mac-arm64/chrome-headless-shell",
                ] {
                    let bin = p.join(sub);
                    if bin.is_file() {
                        return Some(bin);
                    }
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Ok(base) = std::env::var(env_key) {
                let base = PathBuf::from(base);
                for rel in [
                    "Google\\Chrome\\Application\\chrome.exe",
                    "Chromium\\Application\\chrome.exe",
                    "BraveSoftware\\Brave-Browser\\Application\\brave.exe",
                    "Microsoft\\Edge\\Application\\msedge.exe",
                ] {
                    let bin = base.join(rel);
                    if bin.is_file() {
                        return Some(bin);
                    }
                }
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(path_var) = std::env::var("PATH") {
            for name in
                ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "brave-browser", "microsoft-edge"]
            {
                for dir in std::env::split_paths(&path_var) {
                    let bin = dir.join(name);
                    if bin.is_file() {
                        return Some(bin);
                    }
                }
            }
        }
    }
    None
}

pub fn parse_devtools_active_port(contents: &str) -> Option<u16> {
    contents.lines().next()?.trim().parse::<u16>().ok().filter(|p| *p > 0)
}

/// Launches nictalope's own headless Chromium into `slot` and waits for its DevTools port.
fn spawn_managed_browser(initial_url: &str, stop: &AtomicBool, slot: &Mutex<Option<ManagedProc>>) -> Result<u16, String> {
    let Some(bin) = find_browser_binary() else {
        return Err("browser.err_no_chrome".into());
    };
    let profile_dir = std::env::temp_dir().join(format!("nictalope-cdp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&profile_dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&profile_dir, std::fs::Permissions::from_mode(0o700));
    }
    let url = normalize_url(initial_url);
    let mut cmd = Command::new(&bin);
    cmd.args([
        "--headless=new",
        "--remote-debugging-port=0",
        "--remote-debugging-address=127.0.0.1",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-sync",
        "--window-size=1280,800",
    ])
    .arg(format!("--user-data-dir={}", profile_dir.display()))
    .arg(&url)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let child = cmd.spawn().map_err(|e| format!("{}: {e}", bin.display()))?;
    let proc = ManagedProc { child, profile_dir: profile_dir.clone() };
    {
        let mut slot = slot.lock().unwrap_or_else(|p| p.into_inner());
        // The session was dropped while this launched: it already took the (empty) slot.
        if stop.load(Ordering::Relaxed) {
            drop(proc);
            return Err("stopped".into());
        }
        *slot = Some(proc);
    }
    let port_file = profile_dir.join("DevToolsActivePort");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        if let Ok(txt) = std::fs::read_to_string(&port_file)
            && let Some(port) = parse_devtools_active_port(&txt)
            && probe_cdp_port(port)
        {
            return Ok(port);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    Err("browser.err_timeout".into())
}

// ------------------------------------------------------------------ bucle CDP

fn session_loop(
    source: Source,
    rx: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    managed: Arc<Mutex<Option<ManagedProc>>>,
    wake: Waker,
) {
    // Whatever Chromium is still in the slot when this thread ends (it gave up, or lost its port).
    let close = || drop(managed.lock().unwrap_or_else(|p| p.into_inner()).take());
    let is_managed = matches!(source, Source::Managed { .. });
    let port: u16 = match source {
        Source::Attach(p) => p,
        Source::Managed { initial_url } => match spawn_managed_browser(&initial_url, &stop, &managed) {
            Ok(p) => p,
            Err(e) => {
                close();
                if let Ok(mut s) = shared.lock() {
                    s.status.connecting = false;
                    s.status.managed = true;
                    s.status.error = Some(e);
                }
                wake();
                return;
            }
        },
    };
    if let Ok(mut s) = shared.lock() {
        s.status.port = Some(port);
        s.status.managed = is_managed;
    }
    wake();

    let mut ws: Option<tungstenite::WebSocket<TcpStream>> = None;
    let mut connected_tab: Option<String> = None;
    let mut desired_tab: Option<String> = None;
    let mut viewport: (u32, u32) = (1280, 800);
    let mut applied_viewport: (u32, u32) = (0, 0);
    let mut next_id: u64 = 1;
    let mut frame_seq: u64 = 0;
    let mut last_list = Instant::now() - Duration::from_secs(5);
    let mut pending_nav: Option<String> = None;

    while !stop.load(Ordering::Relaxed) {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Cmd::SelectTab(id) => {
                    if connected_tab.as_deref() != Some(id.as_str()) {
                        desired_tab = Some(id);
                        ws = None;
                        connected_tab = None;
                    }
                }
                Cmd::NewTab(url) => {
                    let target_url = normalize_url(&url);
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Target.createTarget", json!({ "url": target_url }));
                    } else {
                        let _ = http_put_or_get_new(port, &target_url);
                    }
                    last_list = Instant::now() - Duration::from_secs(5);
                }
                Cmd::CloseTab(id) => {
                    if valid_target_id(&id) {
                        let _ = http_get_local(port, &format!("/json/close/{id}"), Duration::from_millis(300));
                    }
                    if connected_tab.as_deref() == Some(id.as_str()) {
                        ws = None;
                        connected_tab = None;
                        desired_tab = None;
                    }
                    last_list = Instant::now() - Duration::from_secs(5);
                }
                Cmd::Navigate(raw) => {
                    let url = normalize_url(&raw);
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Page.navigate", json!({ "url": url }));
                    } else {
                        pending_nav = Some(url);
                    }
                }
                Cmd::Reload => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Page.reload", json!({}));
                    }
                }
                Cmd::Back => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Runtime.evaluate", json!({ "expression": "history.back()" }));
                    }
                }
                Cmd::Forward => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Runtime.evaluate", json!({ "expression": "history.forward()" }));
                    }
                }
                Cmd::Viewport(w, h) => {
                    let w = w.clamp(480, 1920);
                    let h = h.clamp(320, 1400);
                    if (w.abs_diff(viewport.0) > 12 || h.abs_diff(viewport.1) > 12) && (w, h) != viewport {
                        viewport = (w, h);
                    }
                }
                Cmd::Mouse { kind, x, y, button, clicks, modifiers } => {
                    if let Some(sock) = ws.as_mut() {
                        match kind {
                            MouseKind::Moved => {
                                send_cdp(
                                    sock,
                                    &mut next_id,
                                    "Input.dispatchMouseEvent",
                                    json!({
                                        "type": "mouseMoved",
                                        "x": x,
                                        "y": y,
                                        "button": button.cdp_name(),
                                        "modifiers": modifiers,
                                    }),
                                );
                            }
                            MouseKind::Pressed | MouseKind::Released => {
                                let t = if matches!(kind, MouseKind::Pressed) { "mousePressed" } else { "mouseReleased" };
                                send_cdp(
                                    sock,
                                    &mut next_id,
                                    "Input.dispatchMouseEvent",
                                    json!({
                                        "type": t,
                                        "x": x,
                                        "y": y,
                                        "button": button.cdp_name(),
                                        "clickCount": clicks.max(1),
                                        "modifiers": modifiers,
                                    }),
                                );
                            }
                            MouseKind::Wheel { dx, dy } => {
                                send_cdp(
                                    sock,
                                    &mut next_id,
                                    "Input.dispatchMouseEvent",
                                    json!({
                                        "type": "mouseWheel",
                                        "x": x,
                                        "y": y,
                                        "deltaX": dx,
                                        "deltaY": dy,
                                        "modifiers": modifiers,
                                    }),
                                );
                            }
                        }
                    }
                }
                Cmd::Key { key, code, vk, text, modifiers } => {
                    if let Some(sock) = ws.as_mut() {
                        let mut down = json!({
                            "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
                            "key": key,
                            "code": code,
                            "windowsVirtualKeyCode": vk,
                            "nativeVirtualKeyCode": vk,
                            "modifiers": modifiers,
                        });
                        if let Some(t) = &text {
                            down["text"] = Value::String(t.clone());
                            down["unmodifiedText"] = Value::String(t.clone());
                        }
                        send_cdp(sock, &mut next_id, "Input.dispatchKeyEvent", down);
                        send_cdp(
                            sock,
                            &mut next_id,
                            "Input.dispatchKeyEvent",
                            json!({
                                "type": "keyUp",
                                "key": key,
                                "code": code,
                                "windowsVirtualKeyCode": vk,
                                "nativeVirtualKeyCode": vk,
                                "modifiers": modifiers,
                            }),
                        );
                    }
                }
                Cmd::InsertText(text) => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Input.insertText", json!({ "text": text }));
                    }
                }
            }
        }

        // Refresca la lista de pestañas del navegador remoto cada 1.2 s o cuando no hay conexión activa.
        if ws.is_none() || last_list.elapsed() >= Duration::from_millis(1200) {
            last_list = Instant::now();
            match http_get_local(port, "/json/list", Duration::from_millis(350)).map(|b| parse_targets(&b)) {
                Some(tabs) => {
                    let chosen = desired_tab
                        .as_ref()
                        .and_then(|id| tabs.iter().find(|t| &t.id == id))
                        .or_else(|| connected_tab.as_ref().and_then(|id| tabs.iter().find(|t| &t.id == id)))
                        .or_else(|| tabs.iter().find(|t| t.url != "about:blank"))
                        .or_else(|| tabs.first())
                        .cloned();

                    if let Some(tab) = &chosen
                        && connected_tab.as_deref() != Some(tab.id.as_str())
                    {
                        ws = connect_ws(&tab.ws_url);
                        if let Some(sock) = ws.as_mut() {
                            connected_tab = Some(tab.id.clone());
                            desired_tab = Some(tab.id.clone());
                            send_cdp(sock, &mut next_id, "Page.enable", json!({}));
                            apply_screencast(sock, &mut next_id, viewport);
                            applied_viewport = viewport;
                            if let Some(url) = pending_nav.take() {
                                send_cdp(sock, &mut next_id, "Page.navigate", json!({ "url": url }));
                            }
                        }
                    }

                    if let Ok(mut s) = shared.lock() {
                        s.status.connecting = ws.is_none() && tabs.is_empty();
                        s.status.error = None;
                        if let Some(active) =
                            tabs.iter().find(|t| Some(t.id.as_str()) == connected_tab.as_deref()).or(chosen.as_ref())
                        {
                            s.status.active_tab = Some(active.id.clone());
                            s.status.current_url = active.url.clone();
                            s.status.current_title = active.title.clone();
                        }
                        s.status.tabs = tabs;
                    }
                    wake();
                }
                None => {
                    ws = None;
                    connected_tab = None;
                    if let Ok(mut s) = shared.lock() {
                        s.status.connecting = true;
                    }
                }
            }
        }

        if let Some(sock) = ws.as_mut() {
            if viewport != applied_viewport {
                apply_screencast(sock, &mut next_id, viewport);
                applied_viewport = viewport;
            }
            let mut broken = false;
            for _ in 0..8 {
                match sock.read() {
                    Ok(Message::Text(txt)) => {
                        if let Ok(v) = serde_json::from_str::<Value>(txt.as_str()) {
                            match v.get("method").and_then(Value::as_str) {
                                Some("Page.screencastFrame") => {
                                    if let Some(sid) = v.pointer("/params/sessionId").and_then(Value::as_i64) {
                                        send_cdp(sock, &mut next_id, "Page.screencastFrameAck", json!({ "sessionId": sid }));
                                    }
                                    if let Some(b64) = v.pointer("/params/data").and_then(Value::as_str)
                                        && let Some(png_bytes) = decode_base64(b64)
                                        && let Some((w, h, rgba)) = decode_png_rgba(&png_bytes)
                                    {
                                        let css_w = v
                                            .pointer("/params/metadata/deviceWidth")
                                            .and_then(Value::as_f64)
                                            .map(|x| x as f32)
                                            .filter(|x| *x > 1.0)
                                            .unwrap_or(w as f32);
                                        let css_h = v
                                            .pointer("/params/metadata/deviceHeight")
                                            .and_then(Value::as_f64)
                                            .map(|x| x as f32)
                                            .filter(|x| *x > 1.0)
                                            .unwrap_or(h as f32);
                                        frame_seq = frame_seq.wrapping_add(1);
                                        if let Ok(mut s) = shared.lock() {
                                            s.status.connecting = false;
                                            s.frame =
                                                Some(Frame { seq: frame_seq, w: w as usize, h: h as usize, css_w, css_h, rgba });
                                        }
                                        wake();
                                    }
                                }
                                Some("Page.frameNavigated") => {
                                    if v.pointer("/params/frame/parentId").is_none()
                                        && let Some(u) = v.pointer("/params/frame/url").and_then(Value::as_str)
                                    {
                                        if let Ok(mut s) = shared.lock() {
                                            s.status.current_url = u.to_string();
                                        }
                                        wake();
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(Message::Ping(p)) => {
                        let _ = sock.send(Message::Pong(p));
                    }
                    Ok(Message::Close(_)) => {
                        broken = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(ref e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                        break;
                    }
                    Err(_) => {
                        broken = true;
                        break;
                    }
                }
            }
            if broken {
                ws = None;
                connected_tab = None;
            }
        } else {
            std::thread::sleep(Duration::from_millis(80));
        }
    }
    close();
}

fn connect_ws(ws_url: &str) -> Option<tungstenite::WebSocket<TcpStream>> {
    let rest = ws_url.strip_prefix("ws://")?;
    let host_port = rest.split('/').next()?;
    let addr: SocketAddr = host_port.parse().ok()?;
    if !addr.ip().is_loopback() {
        return None;
    }
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    let (sock, _) = tungstenite::client(ws_url, stream).ok()?;
    let _ = sock.get_ref().set_read_timeout(Some(Duration::from_millis(35)));
    Some(sock)
}

fn send_cdp(sock: &mut tungstenite::WebSocket<TcpStream>, next_id: &mut u64, method: &str, params: Value) {
    let id = *next_id;
    *next_id += 1;
    let msg = json!({ "id": id, "method": method, "params": params }).to_string();
    let _ = sock.send(Message::Text(msg.into()));
}

fn apply_screencast(sock: &mut tungstenite::WebSocket<TcpStream>, next_id: &mut u64, (w, h): (u32, u32)) {
    send_cdp(sock, next_id, "Page.stopScreencast", json!({}));
    send_cdp(
        sock,
        next_id,
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": w,
            "height": h,
            "deviceScaleFactor": 1,
            "mobile": false,
        }),
    );
    send_cdp(
        sock,
        next_id,
        "Page.startScreencast",
        json!({
            "format": "png",
            "maxWidth": w,
            "maxHeight": h,
            "everyNthFrame": 1,
        }),
    );
}

// ------------------------------------------------------------------ utilidades HTTP / JSON / imagen

/// Un id de pestaña CDP solo puede llevar caracteres seguros de segmento de ruta (sin `/` ni `..`
/// ni saltos de línea que inyecten otra petición HTTP).
fn valid_target_id(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn http_get_local(port: u16, path: &str, timeout: Duration) -> Option<String> {
    http_req_local("GET", port, path, timeout)
}

fn http_put_or_get_new(port: u16, url: &str) -> Option<String> {
    let path = format!("/json/new?{}", percent_encode_query(url));
    http_req_local("PUT", port, &path, Duration::from_millis(400))
        .or_else(|| http_req_local("GET", port, &path, Duration::from_millis(400)))
}

fn http_req_local(method: &str, port: u16, path: &str, timeout: Duration) -> Option<String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout).ok()?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    let _ = (&mut stream).take(256 * 1024).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return None;
    }
    Some(body.to_string())
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn parse_targets(json_body: &str) -> Vec<PageTab> {
    let Ok(v) = serde_json::from_str::<Value>(json_body) else { return Vec::new() };
    let Some(arr) = v.as_array() else { return Vec::new() };
    arr.iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("page"))
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            let ws_url = item.get("webSocketDebuggerUrl")?.as_str()?.to_string();
            if !ws_url.starts_with("ws://127.0.0.1:") && !ws_url.starts_with("ws://localhost:") {
                return None;
            }
            let ws_url = ws_url.replacen("ws://localhost:", "ws://127.0.0.1:", 1);
            let title = item.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            let url = item.get("url").and_then(Value::as_str).unwrap_or("").to_string();
            Some(PageTab { id, title, url, ws_url })
        })
        .collect()
}

pub fn normalize_url(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return "about:blank".into();
    }
    if let Some(port_rest) = s.strip_prefix(':') {
        return format!("http://127.0.0.1:{port_rest}");
    }
    if s.starts_with("http://")
        || s.starts_with("https://")
        || s.starts_with("about:")
        || s.starts_with("data:")
        || s.starts_with("file://")
    {
        return s.to_string();
    }
    if s.starts_with("localhost") || s.starts_with("127.0.0.1") || s.starts_with("[::1]") {
        return format!("http://{s}");
    }
    let host_part = s.split('/').next().unwrap_or(s);
    if !s.contains(char::is_whitespace) && (host_part.contains('.') || host_part.contains(':')) {
        return format!("https://{s}");
    }
    format!("https://www.google.com/search?q={}", percent_encode_query(s))
}

pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk.len() > 2 && chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk.len() > 3 && chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

pub fn decode_png_rgba(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let limits = png::Limits { bytes: 64 * 1024 * 1024 };
    let mut dec = png::Decoder::new_with_limits(io::Cursor::new(data), limits);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let (w, h) = reader.info().size();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_FRAME_PIXELS {
        return None;
    }
    let size = reader.output_buffer_size()?;
    let mut buf = vec![0; size];
    let frame = reader.next_frame(&mut buf).ok()?;
    buf.truncate(frame.buffer_size());
    let px = (w as usize) * (h as usize);
    let rgba = match frame.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    (rgba.len() >= px * 4).then(|| {
        let mut out = rgba;
        out.truncate(px * 4);
        (w, h, out)
    })
}

/// Traduce una tecla de `egui` a `(key, code, virtualKeyCode)` de CDP.
pub fn egui_key_to_cdp(key: egui::Key) -> Option<(&'static str, &'static str, i32)> {
    use egui::Key as K;
    Some(match key {
        K::Enter => ("Enter", "Enter", 13),
        K::Tab => ("Tab", "Tab", 9),
        K::Backspace => ("Backspace", "Backspace", 8),
        K::Delete => ("Delete", "Delete", 46),
        K::Escape => ("Escape", "Escape", 27),
        K::Space => (" ", "Space", 32),
        K::ArrowLeft => ("ArrowLeft", "ArrowLeft", 37),
        K::ArrowUp => ("ArrowUp", "ArrowUp", 38),
        K::ArrowRight => ("ArrowRight", "ArrowRight", 39),
        K::ArrowDown => ("ArrowDown", "ArrowDown", 40),
        K::Home => ("Home", "Home", 36),
        K::End => ("End", "End", 35),
        K::PageUp => ("PageUp", "PageUp", 33),
        K::PageDown => ("PageDown", "PageDown", 34),
        _ => return None,
    })
}

pub fn cdp_modifiers(m: egui::Modifiers) -> i32 {
    let mut bits = 0;
    if m.alt {
        bits |= 1;
    }
    if m.ctrl {
        bits |= 2;
    }
    if m.mac_cmd {
        bits |= 4;
    }
    if m.shift {
        bits |= 8;
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session that owns a stand-in for Chromium (`sleep`) and a profile folder.
    #[cfg(unix)]
    fn session_with_a_browser() -> (Session, i32, PathBuf) {
        let dir = std::env::temp_dir().join(format!("nictalope-cdp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        std::fs::write(dir.join("Default").join("Preferences"), "{}").unwrap();
        let child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id() as i32;
        let (tx, _rx) = mpsc::channel();
        let managed = Arc::new(Mutex::new(Some(ManagedProc { child, profile_dir: dir.clone() })));
        let session = Session { tx, stop: Arc::new(AtomicBool::new(false)), shared: Arc::default(), managed };
        (session, pid, dir)
    }

    #[cfg(unix)]
    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[cfg(unix)]
    #[test]
    fn quitting_kills_the_browser_and_deletes_its_profile_before_returning() {
        let (session, pid, dir) = session_with_a_browser();
        let stop = session.stop.clone();
        session.shutdown();
        assert!(stop.load(Ordering::Relaxed), "the session thread is told to stop");
        assert!(!alive(pid), "the browser is dead (and reaped) when shutdown returns");
        assert!(!dir.exists(), "its profile is gone when shutdown returns");
    }

    #[cfg(unix)]
    #[test]
    fn closing_the_browser_kills_it_and_deletes_its_profile_off_the_caller_thread() {
        let (session, pid, dir) = session_with_a_browser();
        drop(session);
        let start = Instant::now();
        while (alive(pid) || dir.exists()) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(pid) && !dir.exists(), "dropping the session cleans up on its own thread");
    }

    #[test]
    fn normalize_url_handles_ports_localhost_and_domains() {
        assert_eq!(normalize_url(""), "about:blank");
        assert_eq!(normalize_url(":3000"), "http://127.0.0.1:3000");
        assert_eq!(normalize_url(":5173/login"), "http://127.0.0.1:5173/login");
        assert_eq!(normalize_url("localhost:8080/app"), "http://localhost:8080/app");
        assert_eq!(normalize_url("127.0.0.1:9323"), "http://127.0.0.1:9323");
        assert_eq!(normalize_url("example.com"), "https://example.com");
        assert_eq!(normalize_url("https://roax.ai"), "https://roax.ai");
        assert_eq!(normalize_url("google"), "https://www.google.com/search?q=google");
        assert_eq!(normalize_url("rust egui"), "https://www.google.com/search?q=rust%20egui");
    }

    #[test]
    fn base64_decodes_standard_vectors() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("SG9sYSBOaWN0YWxvcGU=").unwrap(), b"Hola Nictalope");
    }

    #[test]
    fn parses_cdp_version_and_page_targets() {
        let ver = r#"{"Browser":"Chrome/136.0","webSocketDebuggerUrl":"ws://127.0.0.1:61585/devtools/browser/abc"}"#;
        assert!(is_cdp_version_json(ver));
        assert!(!is_cdp_version_json(r#"{"status":"ok"}"#));

        let list = r#"[
            {"id":"1","type":"page","title":"App","url":"http://localhost:3000","webSocketDebuggerUrl":"ws://127.0.0.1:61585/devtools/page/1"},
            {"id":"2","type":"browser_ui","title":"Omnibox","url":"chrome://omnibox","webSocketDebuggerUrl":"ws://127.0.0.1:61585/devtools/page/2"},
            {"id":"3","type":"page","title":"Remoto","url":"https://evil","webSocketDebuggerUrl":"ws://10.0.0.2:9222/devtools/page/3"}
        ]"#;
        let tabs = parse_targets(list);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, "1");
        assert_eq!(tabs[0].title, "App");
    }

    #[test]
    fn parses_devtools_active_port_file() {
        assert_eq!(parse_devtools_active_port("61551\n/devtools/browser/uuid\n"), Some(61551));
        assert_eq!(parse_devtools_active_port(""), None);
    }

    #[test]
    fn validates_close_tab_target_id() {
        for ok in ["1", "A1B2C3D4", "page-1_2.3"] {
            assert!(valid_target_id(ok), "{ok}");
        }
        for bad in ["", ".", "..", "../version", "a/b", "a?x=1", "1 HTTP/1.1\r\nHost: evil", "a b"] {
            assert!(!valid_target_id(bad), "no debería aceptar {bad:?}");
        }
    }
}
