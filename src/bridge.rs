//! Agent bridge: Claude Code hooks and statusLine notify nictalope of what happens in each
//! session over a local channel (`127.0.0.1`, authenticated with a **per-pane** secret token).
//!
//! - `nictalope hook <Event>` is invoked by Claude: reads the hook JSON from stdin, forwards it
//!   to the app, and for `PermissionRequest` waits for the sidebar decision and prints it.
//!   Codex, agy, and opencode invoke `nictalope hook --agent <x> <Event>`: see `agent_bridge.rs`.
//! - `nictalope statusline` receives the statusLine JSON (quotas, cost, context), forwards it to
//!   the app, and runs the user's configured statusLine so it keeps working unchanged.
//! - `nictalope split|send|read-screen|notify|list` reuse the same channel bidirectionally: see `api.rs`.
//! - When launching `claude`, nictalope passes `--settings <file>` with these hooks: the user's
//!   `settings.json` is never modified.
//!
//! In the app, [`Hook::parse`] (`bridge/event.rs`) types each event once and
//! [`HookState::apply`] (`bridge/state.rs`) is the per-pane state machine: it returns the
//! [`Effect`]s that `app/bridge_view.rs` runs.
//!
//! Each pane receives its own token on creation (`NICTALOPE_HOOK_TOKEN`). The calling pane is
//! always derived from the token, never from the request payload: a process in pane 3 cannot
//! impersonate pane 5.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::layout::PaneId;
use crate::waker::Waker;

mod event;
mod state;

pub use event::{Hook, HookEvent, Permission};
pub use state::{Effect, HookState};

/// How long a permission request waits for a sidebar decision before letting Claude prompt.
pub const PERMISSION_WAIT: Duration = Duration::from_secs(240);
/// Maximum size of a single request line. Larger requests are dropped without reading to completion.
pub const MAX_REQUEST: usize = 64 * 1024;
/// Total deadline to send the entire line (slow-drip bytes cannot extend it).
pub const READ_DEADLINE: Duration = Duration::from_secs(5);
/// Maximum concurrent connections handled (each pending permission request holds one open).
pub const MAX_CONNECTIONS: usize = 64;

pub struct BridgeEvent {
    pub pane: PaneId,
    pub event: String,
    pub payload: Value,
    /// Only for `PermissionRequest`: sends the reply (JSON for hook stdout).
    pub reply: Option<Sender<String>>,
    /// Arrival timestamp (Unix ms). The app processes it on the next frame, which may be much
    /// later when the window is occluded or minimized: the flight recorder uses this timestamp.
    pub at: crate::flight::Ms,
}

/// Active pane tokens: one per open pane, generated on creation.
#[derive(Clone, Default)]
pub struct Tokens(Arc<Mutex<HashMap<PaneId, String>>>);

impl Tokens {
    /// Issues a new token for `pane` (replacing any existing one).
    pub fn issue(&self, pane: PaneId) -> String {
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        if let Ok(mut m) = self.0.lock() {
            m.insert(pane, token.clone());
        }
        token
    }

    /// Pane closed: its token is no longer valid.
    pub fn revoke(&self, pane: PaneId) {
        if let Ok(mut m) = self.0.lock() {
            m.remove(&pane);
        }
    }

    /// Returns the pane owning `token`. Compares against every entry in constant time: does not
    /// short-circuit on the first differing byte or the first matching token.
    pub fn pane_of(&self, token: &str) -> Option<PaneId> {
        let m = self.0.lock().ok()?;
        let mut found = None;
        for (pane, t) in m.iter() {
            if same_token(token, t) {
                found = Some(*pane);
            }
        }
        found
    }
}

/// Constant-time comparison that does not short-circuit on the first differing byte (token length is public).
pub fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub struct Bridge {
    pub addr: String,
    pub tokens: Tokens,
    pub claims: Claims,
}

/// How long `nictalope hook PreToolUse` waits for the clash check. The bridge answers it on its own
/// thread (it does not wait for a frame of the app), so this only matters if nictalope hangs.
pub const CLASH_WAIT: Duration = Duration::from_secs(3);
/// Files remembered for the clash guard; past this the oldest pass is forgotten all at once.
const MAX_CLAIMS: usize = 4096;

/// The clash guard: who edited each file last. Before Claude edits a file, its `PreToolUse` hook
/// asks the bridge; if another open pane (any agent) edited that file last, the answer is
/// `permissionDecision: "ask"` and Claude stops to ask you. Once you allow it, that pane is the
/// last one to edit the file, so the other agent is the one asked if it comes back.
///
/// It is fed by `PostToolUse` on the bridge's own thread, so it keeps working while the window is
/// hidden (the app only processes events on its frames).
#[derive(Clone, Default)]
pub struct Claims(Arc<Mutex<ClaimsInner>>);

#[derive(Default)]
struct ClaimsInner {
    enabled: bool,
    last: HashMap<String, PaneId>,
    names: HashMap<PaneId, String>,
}

impl Claims {
    /// `[integrations.claude] clash_guard`.
    pub fn set_enabled(&self, on: bool) {
        if let Ok(mut c) = self.0.lock() {
            c.enabled = on;
        }
    }

    /// The pane's name, for the reason Claude shows («Codex ya editó…»).
    pub fn set_name(&self, pane: PaneId, name: &str) {
        if let Ok(mut c) = self.0.lock()
            && c.names.get(&pane).is_none_or(|n| n != name)
        {
            c.names.insert(pane, name.to_string());
        }
    }

    fn record(&self, pane: PaneId, file: &str) {
        if let Ok(mut c) = self.0.lock() {
            if c.last.len() >= MAX_CLAIMS && !c.last.contains_key(file) {
                c.last.clear();
            }
            c.last.insert(file.to_string(), pane);
        }
    }

    /// Pane closed: its edits no longer block anyone.
    pub fn forget(&self, pane: PaneId) {
        if let Ok(mut c) = self.0.lock() {
            c.last.retain(|_, p| *p != pane);
            c.names.remove(&pane);
        }
    }

    /// The name of another pane that edited `file` last, if the guard is on.
    fn other_editor(&self, pane: PaneId, file: &str) -> Option<String> {
        let c = self.0.lock().ok()?;
        if !c.enabled {
            return None;
        }
        let other = *c.last.get(file).filter(|p| **p != pane)?;
        Some(c.names.get(&other).cloned().unwrap_or_else(|| crate::i18n::tf("clash.pane", &[("n", &other.to_string())])))
    }

    /// The `PreToolUse` answer for an edit by `pane`: "ask" on a clash, empty otherwise.
    fn answer(&self, pane: PaneId, payload: &Value) -> String {
        let Some(file) = edited_file(payload) else { return String::new() };
        let Some(other) = self.other_editor(pane, file) else { return String::new() };
        let short =
            std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.into());
        ask(&crate::i18n::tf("clash.ask", &[("b", &other), ("file", &short)]))
    }
}

/// The file an edit tool touches (`tool_input.file_path` or `notebook_path`).
fn edited_file(payload: &Value) -> Option<&str> {
    let input = &payload["tool_input"];
    input["file_path"].as_str().or(input["notebook_path"].as_str()).filter(|f| !f.is_empty())
}

/// Counts an active connection for its lifetime.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(active: &Arc<AtomicUsize>) -> Option<Self> {
        if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            active.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(active.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Starts the local bridge server. Incoming events are delivered over the `Receiver`.
pub fn start(wake: Waker) -> Option<(Bridge, Receiver<BridgeEvent>)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let addr = listener.local_addr().ok()?.to_string();
    let tokens = Tokens::default();
    let claims = Claims::default();
    let (tx, rx) = mpsc::channel();
    let known = tokens.clone();
    let guard = claims.clone();
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("nictalope-bridge".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                // When full, drop the connection immediately to prevent thread exhaustion.
                let Some(slot) = Slot::take(&active) else { continue };
                let (tx, wake, known, guard) = (tx.clone(), wake.clone(), known.clone(), guard.clone());
                let _ = std::thread::Builder::new().name("nictalope-bridge-conn".into()).spawn(move || {
                    let _slot = slot;
                    handle(stream, &known, &guard, &tx, &wake);
                });
            }
        })
        .ok()?;
    Some((Bridge { addr, tokens, claims }, rx))
}

/// Reads a single request line: at most [`MAX_REQUEST`] bytes within [`READ_DEADLINE`] total.
/// Returns `None` if either limit is exceeded or the payload is not valid UTF-8.
fn read_request(stream: &mut TcpStream) -> Option<String> {
    let deadline = Instant::now() + READ_DEADLINE;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.iter().position(|&b| b == b'\n') {
            buf.truncate(end);
            break;
        }
        if buf.len() > MAX_REQUEST {
            return None;
        }
    }
    if buf.len() > MAX_REQUEST {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn handle(mut stream: TcpStream, tokens: &Tokens, claims: &Claims, tx: &Sender<BridgeEvent>, wake: &Waker) {
    let Some(line) = read_request(&mut stream) else { return };
    let at = crate::flight::now_ms();
    let Ok(msg) = serde_json::from_str::<Value>(&line) else { return };
    // Only panes from this run hold a token, each with its own: the calling pane comes from it.
    // Any `pane` field in the request is ignored.
    let Some(pane) = msg["token"].as_str().and_then(|t| tokens.pane_of(t)) else { return };
    // API requests (`nictalope split|send|read-screen|notify|list`): always return a reply.
    if msg.get("cmd").is_some() {
        let answer = crate::api::dispatch(&msg, pane, tx, wake);
        let _ = stream.write_all(answer.as_bytes());
        let _ = stream.write_all(b"\n");
        return;
    }
    let event = msg["event"].as_str().unwrap_or("").to_string();
    let payload = msg["payload"].clone();
    // The clash guard answers here, without the app: an edit must not wait for a frame.
    if event == "PreToolUse" {
        let answer = claims.answer(pane, &payload);
        let _ = stream.write_all(answer.as_bytes());
        let _ = stream.write_all(b"\n");
        return;
    }
    if event == "PostToolUse"
        && let Some(file) = edited_file(&payload)
    {
        claims.record(pane, file);
    }
    let wants_reply = event == "PermissionRequest";
    let (reply_tx, reply_rx) = mpsc::channel();
    let _ = tx.send(BridgeEvent { pane, event, payload, reply: wants_reply.then_some(reply_tx), at });
    wake();
    if wants_reply {
        let answer = reply_rx.recv_timeout(PERMISSION_WAIT).unwrap_or_default();
        let _ = stream.write_all(answer.as_bytes());
        let _ = stream.write_all(b"\n");
    }
}

/// Shrinks a payload that exceeds `max` bytes: truncates long strings (e.g. `Write` content,
/// tool output) and, if still too large, long arrays. The app relies on short fields (paths, ids,
/// names); truncated values end with "…".
pub fn fit(payload: Value, max: usize) -> Value {
    let size = |v: &Value| v.to_string().len();
    if size(&payload) <= max {
        return payload;
    }
    for chars in [8192, 2048, 512, 128] {
        let v = cut(&payload, chars, usize::MAX);
        if size(&v) <= max {
            return v;
        }
    }
    let v = cut(&payload, 128, 32);
    if size(&v) <= max { v } else { json!({"truncated": true}) }
}

fn cut(v: &Value, chars: usize, items: usize) -> Value {
    match v {
        Value::String(s) if s.chars().count() > chars => Value::String(format!("{}…", s.chars().take(chars).collect::<String>())),
        Value::Array(a) => Value::Array(a.iter().take(items).map(|x| cut(x, chars, items)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), cut(x, chars, items))).collect()),
        other => other.clone(),
    }
}

/// Responses for `PermissionRequest`, matching the format documented by Claude Code.
pub fn allow() -> String {
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}}).to_string()
}

pub fn allow_for_session(suggestions: &Value) -> String {
    // Claude proposes its own rules (`permission_suggestions`); return them with destination
    // "session" so they apply only for the current session.
    let rules: Vec<Value> = suggestions
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let mut s = s.clone();
            if let Some(o) = s.as_object_mut() {
                o.insert("destination".into(), "session".into());
            }
            s
        })
        .collect();
    if rules.is_empty() {
        return allow();
    }
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow", "updatedPermissions": rules}}}).to_string()
}

/// `PreToolUse` answer that makes Claude stop and ask you, showing `reason`.
pub fn ask(reason: &str) -> String {
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": reason}})
        .to_string()
}

pub fn deny(message: &str) -> String {
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "deny", "message": message}}})
        .to_string()
}

/// Events nictalope listens to.
pub const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "Notification",
    "Stop",
    "SubagentStart",
    "SubagentStop",
    "TaskCreated",
    "TaskCompleted",
    "PreCompact",
    "PostCompact",
    "PostToolUse",
    "PreToolUse",
    "PermissionRequest",
];

/// Settings for `claude --settings`: nictalope's hooks and the statusLine wrapper.
pub fn claude_settings(exe: &str) -> Value {
    let q = crate::mcp::shell_quote(exe);
    let mut hooks = serde_json::Map::new();
    for ev in EVENTS {
        let mut h = json!({"type": "command", "command": format!("{q} hook {ev}")});
        if *ev == "PermissionRequest" {
            h["timeout"] = json!(PERMISSION_WAIT.as_secs() + 30);
        } else {
            h["timeout"] = json!(10);
        }
        let mut entry = json!({"hooks": [h]});
        if *ev == "PostToolUse" || *ev == "PreToolUse" {
            // File-editing tools only: "touched files", clash warnings and the clash guard.
            entry["matcher"] = json!("Edit|Write|MultiEdit|NotebookEdit");
        }
        hooks.insert(ev.to_string(), json!([entry]));
    }
    json!({
        "hooks": hooks,
        "statusLine": {"type": "command", "command": format!("{q} statusline")},
    })
}

// ------------------------------------------------------------------ agent side (CLI)

/// Sends an event; with `wait`, reads the answer for at most that long.
fn send(event: &str, payload: Value, wait: Option<Duration>) -> Option<String> {
    let addr = std::env::var("NICTALOPE_HOOK_ADDR").ok()?;
    let token = std::env::var("NICTALOPE_HOOK_TOKEN").ok()?;
    let mut s = TcpStream::connect_timeout(&addr.parse().ok()?, Duration::from_secs(2)).ok()?;
    // Pane ID is not sent: the app derives it from the token. Oversized payloads are shrunk to fit.
    let room = MAX_REQUEST.saturating_sub(json!({"token": token, "event": event, "payload": null}).to_string().len() + 16);
    let msg = json!({"token": token, "event": event, "payload": fit(payload, room)});
    s.write_all(format!("{msg}\n").as_bytes()).ok()?;
    let wait = wait?;
    let _ = s.set_read_timeout(Some(wait));
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).ok()?;
    Some(answer.trim().to_string()).filter(|a| !a.is_empty())
}

/// Sends a Claude-style hook event from inside a pane without waiting for an answer (the demo agent).
pub fn notify_event(event: &str, payload: Value) {
    let _ = send(event, payload, None);
}

/// Sends a `PermissionRequest` and waits for the sidebar decision. `None` if nictalope is not
/// reachable or nobody answered (the approvals tray is off).
pub fn ask_permission(payload: Value) -> Option<String> {
    send("PermissionRequest", payload, Some(PERMISSION_WAIT + Duration::from_secs(5)))
}

/// `nictalope hook [--agent <x>] <Event>`: invoked by agent hooks (defaults to Claude).
/// The adapter translates the event into Claude's vocabulary and the sidebar decision into the
/// output format expected by that agent. Always exits 0 so the agent is never blocked if nictalope
/// is unreachable.
pub fn hook_cli(args: &[String]) -> i32 {
    let (agent, event) = match args {
        [flag, agent, event, ..] if flag == "--agent" => (agent.as_str(), event.as_str()),
        [event, ..] => ("claude", event.as_str()),
        [] => ("claude", ""),
    };
    let Some(adapter) = crate::agent_bridge::by_id(agent) else { return 0 };
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let mut answer = None;
    let mut sent = Vec::new();
    for out in adapter.translate(event, payload) {
        let wait = match out.event.as_str() {
            "PermissionRequest" => Some(PERMISSION_WAIT + Duration::from_secs(5)),
            // Only Claude asks before editing (the others' adapters do not send it).
            "PreToolUse" if agent == "claude" => Some(CLASH_WAIT),
            _ => None,
        };
        sent.push(json!({"event": out.event, "payload": out.payload}));
        if let Some(a) = send(&out.event, out.payload, wait) {
            answer = Some(a);
        }
    }
    let reply = adapter.reply(event, answer.as_deref());
    if let Some(out) = &reply {
        println!("{out}");
    }
    // NICTALOPE_HOOK_LOG=<file>: logs every event (for manual bridge testing).
    if let Some(path) = std::env::var_os("NICTALOPE_HOOK_LOG")
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let line = json!({"agent": agent, "event": event, "sent": sent, "reply": reply});
        let _ = writeln!(f, "{line}");
    }
    0
}

/// `nictalope statusline`: forwards metrics to the app and renders the user's statusLine (or a minimal fallback).
pub fn statusline_cli() -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let _ = send("StatusLine", payload.clone(), None);
    if let Some(cmd) = user_statusline() {
        let shell = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
        if let Ok(mut child) = std::process::Command::new(shell.0)
            .args([shell.1, &cmd])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::inherit())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(input.as_bytes());
            }
            let status = child.wait().map(|s| s.code().unwrap_or(0)).unwrap_or(0);
            return status;
        }
    }
    println!("{}", compact_status(&payload));
    0
}

/// Returns the statusLine command from the user's settings.json (respecting CLAUDE_CONFIG_DIR).
fn user_statusline() -> Option<String> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))?;
    let text = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v["statusLine"]["command"].as_str().map(str::to_string).filter(|c| !c.contains("nictalope"))
}

/// Minimal fallback statusLine when none is configured: model · context · 5h quota.
pub fn compact_status(p: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(m) = p["model"]["display_name"].as_str() {
        parts.push(m.to_string());
    }
    if let Some(c) = p["context_window"]["used_percentage"].as_f64() {
        parts.push(format!("ctx {c:.0}%"));
    }
    if let Some(r) = p["rate_limits"]["five_hour"]["used_percentage"].as_f64() {
        parts.push(format!("5h {r:.0}%"));
    }
    if let Some(r) = p["rate_limits"]["seven_day"]["used_percentage"].as_f64() {
        parts.push(format!("7d {r:.0}%"));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions_follow_the_documented_shape() {
        let a: Value = serde_json::from_str(&allow()).unwrap();
        assert_eq!(a["hookSpecificOutput"]["decision"]["behavior"], "allow");
        let d: Value = serde_json::from_str(&deny("no")).unwrap();
        assert_eq!(d["hookSpecificOutput"]["decision"]["message"], "no");
        let sugg = json!([{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "npm test"}], "behavior": "allow", "destination": "localSettings"}]);
        let s: Value = serde_json::from_str(&allow_for_session(&sugg)).unwrap();
        assert_eq!(s["hookSpecificOutput"]["decision"]["updatedPermissions"][0]["destination"], "session");
    }

    #[test]
    fn settings_have_every_hook_and_the_statusline() {
        let s = claude_settings("/Applications/nictalope.app/Contents/MacOS/nictalope");
        for ev in EVENTS {
            assert!(s["hooks"][ev].is_array(), "falta {ev}");
        }
        assert!(s["statusLine"]["command"].as_str().unwrap().ends_with("statusline"));
        let p = json!({"model": {"display_name": "Opus"}, "context_window": {"used_percentage": 8}, "rate_limits": {"five_hour": {"used_percentage": 23.5}}});
        assert_eq!(compact_status(&p), "Opus · ctx 8% · 5h 24%");
    }

    #[test]
    fn events_carry_the_time_they_arrived() {
        let (bridge, rx) = start(crate::waker::noop()).expect("canal local");
        let token = bridge.tokens.issue(7);
        let sent = crate::flight::now_ms();
        let mut s = TcpStream::connect(&bridge.addr).unwrap();
        let msg = json!({"token": token, "event": "Stop", "payload": {}});
        s.write_all(format!("{msg}\n").as_bytes()).unwrap();
        // The app processes it later (e.g. window was occluded): the arrival timestamp is what counts.
        let ev = rx.recv_timeout(Duration::from_secs(5)).expect("llegó el evento");
        std::thread::sleep(Duration::from_millis(400));
        let handled = crate::flight::now_ms();
        assert_eq!((ev.pane, ev.event.as_str()), (7, "Stop"));
        assert!(ev.at >= sent && ev.at <= handled - 400, "llegó a {} (enviado {sent}, atendido {handled})", ev.at);
    }

    fn send_line(addr: &str, line: &[u8]) -> TcpStream {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(line).unwrap();
        s
    }

    #[test]
    fn the_pane_comes_from_the_token_not_the_request() {
        let (bridge, rx) = start(crate::waker::noop()).expect("canal local");
        let three = bridge.tokens.issue(3);
        bridge.tokens.issue(5);
        // Pane 3 claims to be pane 5 (e.g. via `NICTALOPE_PANE_ID=5`): the token wins.
        let msg = json!({"token": three, "pane": "5", "event": "Stop", "payload": {}});
        let _s = send_line(&bridge.addr, format!("{msg}\n").as_bytes());
        let ev = rx.recv_timeout(Duration::from_secs(5)).expect("llegó el evento");
        assert_eq!(ev.pane, 3);
        // Unknown, revoked, or missing token: nothing is delivered.
        bridge.tokens.revoke(3);
        for token in [json!(three), json!("0".repeat(64)), Value::Null] {
            let msg = json!({"token": token, "pane": "5", "event": "Stop", "payload": {}});
            let _s = send_line(&bridge.addr, format!("{msg}\n").as_bytes());
        }
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
    }

    #[test]
    fn the_clash_guard_asks_before_editing_another_agents_file() {
        let (bridge, rx) = start(crate::waker::noop()).expect("canal local");
        bridge.claims.set_enabled(true);
        let (a, b) = (bridge.tokens.issue(1), bridge.tokens.issue(2));
        bridge.claims.set_name(1, "Codex");
        let edit = |token: &str, event: &str| {
            let payload = json!({"tool_name": "Edit", "tool_input": {"file_path": "/w/src/app.rs"}});
            let msg = json!({"token": token, "event": event, "payload": payload});
            let s = send_line(&bridge.addr, format!("{msg}\n").as_bytes());
            if event != "PreToolUse" {
                // PostToolUse still reaches the app (touched files, the clash toast).
                assert_eq!(rx.recv_timeout(Duration::from_secs(5)).expect("llegó").event, "PostToolUse");
                return String::new();
            }
            let mut answer = String::new();
            BufReader::new(s).read_line(&mut answer).unwrap();
            answer.trim().to_string()
        };
        assert_eq!(edit(&b, "PreToolUse"), "", "nobody edited it yet");
        edit(&a, "PostToolUse");
        assert_eq!(edit(&a, "PreToolUse"), "", "its own file");
        let ask: Value = serde_json::from_str(&edit(&b, "PreToolUse")).expect("ask");
        assert_eq!(ask["hookSpecificOutput"]["permissionDecision"], "ask");
        assert!(ask["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap().contains("Codex"));
        // Once allowed, pane 2 edited it last: now pane 1 is the one asked.
        edit(&b, "PostToolUse");
        assert_eq!(edit(&b, "PreToolUse"), "");
        assert!(edit(&a, "PreToolUse").contains("\"ask\""));
        // Pane 2 closed, or the guard off: no more asking.
        bridge.claims.forget(2);
        assert_eq!(edit(&a, "PreToolUse"), "");
        edit(&b, "PostToolUse");
        bridge.claims.set_enabled(false);
        assert_eq!(edit(&a, "PreToolUse"), "");
    }

    #[test]
    fn tokens_are_per_pane() {
        let t = Tokens::default();
        let (a, b) = (t.issue(1), t.issue(2));
        assert_ne!(a, b);
        assert_eq!((t.pane_of(&a), t.pane_of(&b)), (Some(1), Some(2)));
        assert_eq!(t.pane_of(&a[..a.len() - 1]), None);
        assert_eq!(t.pane_of(""), None);
        t.revoke(1);
        assert_eq!(t.pane_of(&a), None);
        assert!(same_token("abc", "abc") && !same_token("abc", "abd") && !same_token("abc", "abcd"));
    }

    #[test]
    fn oversized_requests_are_cut_without_reading_them() {
        let (bridge, rx) = start(crate::waker::noop()).expect("canal local");
        let token = bridge.tokens.issue(1);
        // An oversized line (no newline) with a valid token at the end: cut off before reaching it.
        let mut s = TcpStream::connect(&bridge.addr).unwrap();
        let big = format!("{{\"event\":\"Stop\",\"payload\":\"{}\",\"token\":\"{token}\"}}\n", "x".repeat(MAX_REQUEST + 10));
        let _ = s.write_all(big.as_bytes());
        let mut rest = Vec::new();
        let _ = s.read_to_end(&mut rest);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        // A large payload from the CLI is shrunk to fit.
        let payload = json!({"tool_input": {"file_path": "/a.rs", "content": "y".repeat(200_000)}, "session_id": "s"});
        let small = fit(payload, 60_000);
        assert!(small.to_string().len() <= 60_000);
        assert_eq!(small["tool_input"]["file_path"], "/a.rs");
        assert!(small["tool_input"]["content"].as_str().unwrap().ends_with('…'));
        assert_eq!(fit(json!({"a": 1}), 100), json!({"a": 1}));
    }

    #[test]
    fn too_many_connections_are_turned_away() {
        let (bridge, _rx) = start(crate::waker::noop()).expect("canal local");
        // The first batch stays silent (holding their slots until the deadline).
        let idle: Vec<TcpStream> = (0..MAX_CONNECTIONS).map(|_| TcpStream::connect(&bridge.addr).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(300));
        let mut extra = TcpStream::connect(&bridge.addr).unwrap();
        extra.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf = [0u8; 1];
        // The overflow connection is closed immediately (EOF or reset), without waiting for the deadline.
        let started = Instant::now();
        match extra.read(&mut buf) {
            Ok(n) => assert_eq!(n, 0),
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}"),
        }
        assert!(started.elapsed() < Duration::from_millis(1500), "tardó {:?}", started.elapsed());
        drop(idle);
    }
}
