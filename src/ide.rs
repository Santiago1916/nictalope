//! nictalope as a Claude Code "IDE": implements the same protocol used by the VS Code extension
//! and claudecode.nvim (a local WebSocket server speaking MCP / JSON-RPC 2.0).
//!
//! - Each `claude` launched from a pane gets its own server on `127.0.0.1` (so every request is
//!   tied to its pane) and a lock file `<CLAUDE_CONFIG_DIR or ~/.claude>/ide/<port>.lock` holding
//!   the pid, workspace folder, IDE name, and auth token; Claude discovers it via
//!   `CLAUDE_CODE_SSE_PORT` and authenticates with the `x-claude-code-ide-authorization` header.
//! - `openDiff` is blocking: the request is forwarded to the UI, which displays the diff with
//!   Accept / Reject controls and replies with `FILE_SAVED` (with contents) or `DIFF_REJECTED`.
//!   Claude writes the file; nictalope does not touch it.
//! - nictalope sends context to Claude via `selection_changed` and `at_mentioned`.
//!
//! Protocol: <https://github.com/coder/claudecode.nvim/blob/main/PROTOCOL.md>.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::Message;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::WebSocketConfig;

use crate::layout::PaneId;
use crate::review::{FileDiff, FileStatus, Line, LineKind};

/// Name displayed in Claude's `/ide` command.
pub const IDE_NAME: &str = "nictalope";
const AUTH_HEADER: &str = "x-claude-code-ide-authorization";
/// Default MCP protocol version when Claude does not specify one.
const MCP_VERSION: &str = "2025-03-26";
/// Interval for polling outbound messages to send to Claude.
const POLL: Duration = Duration::from_millis(40);
/// Context lines around each change.
const CONTEXT: usize = 3;
/// Maximum number of diff lines (matches review mode).
const MAX_LINES: usize = 4000;
/// Above this edit distance, the diff falls back to "everything in the middle changed".
const MAX_EDIT: usize = 2000;
/// Files larger than this are not read for diffing.
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// Maximum concurrent WebSocket connections per server.
const MAX_CONNECTIONS: usize = 16;
/// Maximum WebSocket message/frame size.
const MAX_WS_MESSAGE: usize = 8 * 1024 * 1024;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Events sent from the IDE server to the UI.
pub enum Event {
    Connected {
        pane: PaneId,
    },
    Disconnected {
        pane: PaneId,
    },
    /// Claude proposes an edit and waits for the user's decision.
    OpenDiff {
        pane: PaneId,
        client: u64,
        diff: Box<DiffRequest>,
        reply: Reply,
    },
    /// Claude closes a diff (e.g. because the user responded in its terminal).
    CloseTab {
        pane: PaneId,
        client: u64,
        tab: String,
    },
    CloseAll {
        pane: PaneId,
        client: u64,
    },
    OpenFile {
        path: PathBuf,
        line: Option<u32>,
    },
}

pub struct DiffRequest {
    pub tab: String,
    /// Proposed file contents: returned verbatim with `FILE_SAVED`.
    pub contents: String,
    /// Precomputed diff (short path, lines, +/−).
    pub file: FileDiff,
}

/// Pending reply to a Claude request; sent back over the originating connection.
pub struct Reply {
    id: Value,
    out: Sender<String>,
    /// Diff tab marked closed when replying.
    tab: Option<(Arc<Mutex<Shared>>, u64, String)>,
}

impl Reply {
    fn send(self, result: Value) {
        if let Some((shared, client, tab)) = &self.tab {
            lock(shared).tabs.retain(|(c, t)| !(c == client && t == tab));
        }
        let _ = self.out.send(json!({"jsonrpc": "2.0", "id": self.id, "result": result}).to_string());
    }

    /// User accepted: Claude writes `contents` to disk.
    pub fn accept(self, contents: &str) {
        self.send(texts(&["FILE_SAVED", contents]));
    }

    pub fn reject(self, tab: &str) {
        self.send(texts(&["DIFF_REJECTED", tab]));
    }

    /// Claude closed the diff on its own (answered in its terminal): neither accept nor reject.
    pub fn closed(self) {
        self.send(text("TAB_CLOSED"));
    }
}

fn texts(items: &[&str]) -> Value {
    json!({"content": items.iter().map(|t| json!({"type": "text", "text": t})).collect::<Vec<_>>()})
}

fn text(s: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": s.into()}]})
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// State shared across connections of a single server.
#[derive(Default)]
pub struct Shared {
    folder: PathBuf,
    /// Most recent selection sent (for `getCurrentSelection` / `getLatestSelection`).
    selection: Option<Value>,
    /// Active connections: client id and outbound channel.
    clients: Vec<(u64, Sender<String>)>,
    /// Open diffs (client, `tab_name`), tracked for `closeAllDiffTabs`.
    tabs: Vec<(u64, String)>,
}

/// Per-pane IDE server. Dropping it stops the listener and deletes its lock file.
pub struct Server {
    pub port: u16,
    lock: PathBuf,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
}

static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);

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

impl Server {
    /// Starts the server for `pane` and writes its lock file into `lock_dir` (`…/.claude/ide`).
    pub fn start(pane: PaneId, folder: PathBuf, lock_dir: &Path, tx: Sender<Event>, wake: Wake) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let lock = write_lock(lock_dir, port, &folder, &token)?;
        let shared = Arc::new(Mutex::new(Shared { folder, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        let (sh, st) = (shared.clone(), stop.clone());
        let spawned = std::thread::Builder::new().name(format!("nictalope-ide-{pane}")).spawn(move || {
            for stream in listener.incoming() {
                if st.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let Some(slot) = Slot::take(&active) else { continue };
                let conn = Conn {
                    pane,
                    client: NEXT_CLIENT.fetch_add(1, Ordering::Relaxed),
                    tx: tx.clone(),
                    shared: sh.clone(),
                    wake: wake.clone(),
                    stop: st.clone(),
                };
                let token = token.clone();
                let _ = std::thread::Builder::new().name("nictalope-ide-conn".into()).spawn(move || {
                    let _slot = slot;
                    conn.serve(stream, &token);
                });
            }
        });
        if let Err(e) = spawned {
            let _ = std::fs::remove_file(&lock);
            return Err(e);
        }
        Ok(Self { port, lock, shared, stop })
    }

    pub fn connected(&self) -> bool {
        !lock(&self.shared).clients.is_empty()
    }

    /// Sends a JSON-RPC notification to all Claude clients connected to this pane.
    pub fn notify(&self, method: &str, params: Value) -> bool {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string();
        let sh = lock(&self.shared);
        sh.clients.iter().filter(|(_, out)| out.send(msg.clone()).is_ok()).count() > 0
    }

    /// Sends a selection to Claude (empty `text` clears it) and caches it for `getLatestSelection`.
    pub fn select(&self, file: &Path, text: &str) -> bool {
        let mut params = selection(file, text);
        if text.is_empty()
            && let Some(o) = params.as_object_mut()
        {
            // Omit file fields: otherwise Claude treats it as an "open file" and attaches it to the next prompt.
            o.remove("filePath");
            o.remove("fileUrl");
        }
        lock(&self.shared).selection = (!text.is_empty()).then(|| params.clone());
        self.notify("selection_changed", params)
    }

    /// Sends `@file#L<a>-<b>` to Claude's prompt (`line_*` are 1-based; converted to 0-based on the wire).
    pub fn mention(&self, file: &Path, line_start: Option<u32>, line_end: Option<u32>) -> bool {
        let mut params = json!({"filePath": file.to_string_lossy()});
        if let Some(a) = line_start {
            params["lineStart"] = json!(a.saturating_sub(1));
            params["lineEnd"] = json!(line_end.unwrap_or(a).max(a).saturating_sub(1));
        }
        self.notify("at_mentioned", params)
    }

    #[cfg(test)]
    pub fn lock_path(&self) -> &Path {
        &self.lock
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_file(&self.lock);
        // Wake the accept loop so it observes `stop` and exits.
        let _ = TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_millis(200));
    }
}

/// Builds `selection_changed` params (0-based positions, exclusive `end` as in VS Code).
fn selection(file: &Path, text: &str) -> Value {
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len().saturating_sub(1);
    let end_char = lines.last().map(|l| l.len()).unwrap_or(0);
    json!({
        "text": text,
        "filePath": file.to_string_lossy(),
        "fileUrl": file_url(file),
        "selection": {
            "start": {"line": 0, "character": 0},
            "end": {"line": last, "character": end_char},
            "isEmpty": text.is_empty(),
        }
    })
}

fn file_url(p: &Path) -> String {
    format!("file://{}", p.to_string_lossy())
}

/// Directory for lock files: the pane's account dir or the default (`$CLAUDE_CONFIG_DIR`, `~/.claude`).
pub fn lock_dir(claude_dir: Option<&Path>) -> Option<PathBuf> {
    let base = match claude_dir {
        Some(d) => d.to_path_buf(),
        None => std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))?,
    };
    Some(base.join("ide"))
}

/// Atomically writes `<dir>/<port>.lock` (mode 0600 inside a 0700 dir) via a temp file + rename.
fn write_lock(dir: &Path, port: u16, folder: &Path, token: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let body = json!({
        "pid": std::process::id(),
        "workspaceFolders": [folder.to_string_lossy()],
        "ideName": IDE_NAME,
        "transport": "ws",
        "runningInWindows": cfg!(windows),
        "authToken": token,
    })
    .to_string();
    let path = dir.join(format!("{port}.lock"));
    let tmp = dir.join(format!(".{port}.lock.{}.{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    write_private_file(&tmp, body.as_bytes())?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(path)
}

/// Creates a new file with mode `0600` from the start (no `umask` race window, no symlink following).
fn write_private_file(path: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path)?;
    if let Err(e) = file.write_all(data) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

/// Constant-time token comparison (does not short-circuit on the first differing byte).
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ------------------------------------------------------------------ single connection

struct Conn {
    pane: PaneId,
    client: u64,
    tx: Sender<Event>,
    shared: Arc<Mutex<Shared>>,
    wake: Wake,
    stop: Arc<AtomicBool>,
}

impl Conn {
    fn emit(&self, ev: Event) {
        let _ = self.tx.send(ev);
        (self.wake)();
    }

    fn serve(self, stream: TcpStream, token: &str) {
        if self.stop.load(Ordering::Relaxed) {
            return;
        }
        debug("conexión nueva");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        // Error type is fixed by tungstenite.
        #[allow(clippy::result_large_err)]
        let auth = |req: &Request, mut resp: Response| -> Result<Response, ErrorResponse> {
            let given = req.headers().get(AUTH_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
            debug(&format!("handshake: token {}", if same_token(given, token) { "ok" } else { "inválido" }));
            if same_token(given, token) {
                // Claude requests the `mcp` subprotocol: echo it back.
                let wants_mcp = req
                    .headers()
                    .get("sec-websocket-protocol")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.split(',').any(|p| p.trim() == "mcp"));
                if wants_mcp {
                    resp.headers_mut().insert("sec-websocket-protocol", tungstenite::http::HeaderValue::from_static("mcp"));
                }
                Ok(resp)
            } else {
                let mut deny = ErrorResponse::new(Some("unauthorized".into()));
                *deny.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
                Err(deny)
            }
        };
        let ws_cfg = WebSocketConfig::default().max_message_size(Some(MAX_WS_MESSAGE)).max_frame_size(Some(MAX_WS_MESSAGE));
        let mut ws = match tungstenite::accept_hdr_with_config(stream, auth, Some(ws_cfg)) {
            Ok(ws) => ws,
            Err(e) => {
                debug(&format!("handshake fallido: {e}"));
                return;
            }
        };
        let _ = ws.get_mut().set_read_timeout(Some(POLL));
        let _ = ws.get_mut().set_nodelay(true);
        let (out_tx, out_rx) = mpsc::channel::<String>();
        lock(&self.shared).clients.push((self.client, out_tx.clone()));
        self.emit(Event::Connected { pane: self.pane });
        let mut last_io = std::time::Instant::now();
        let mut cur_timeout = POLL;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                let _ = ws.close(None);
                let _ = ws.flush();
                break;
            }
            let mut failed = false;
            let mut sent_any = false;
            while let Ok(msg) = out_rx.try_recv() {
                sent_any = true;
                if ws.send(Message::text(msg)).is_err() {
                    failed = true;
                    break;
                }
            }
            if failed {
                break;
            }
            if sent_any {
                last_io = std::time::Instant::now();
            }
            let want_timeout = if last_io.elapsed() < Duration::from_secs(2) { POLL } else { Duration::from_millis(250) };
            if want_timeout != cur_timeout {
                cur_timeout = want_timeout;
                let _ = ws.get_mut().set_read_timeout(Some(cur_timeout));
            }
            match ws.read() {
                Ok(Message::Text(t)) => {
                    last_io = std::time::Instant::now();
                    if let Some(answer) = self.handle(t.as_str(), &out_tx) {
                        let _ = out_tx.send(answer);
                    }
                }
                Ok(_) => {
                    last_io = std::time::Instant::now();
                }
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    // Nothing to read: flush any pending outbound frames (including pongs).
                    let _ = ws.flush();
                }
                Err(_) => break,
            }
        }
        {
            let mut sh = lock(&self.shared);
            sh.clients.retain(|(c, _)| *c != self.client);
            sh.tabs.retain(|(c, _)| *c != self.client);
        }
        self.emit(Event::Disconnected { pane: self.pane });
    }

    /// Handles a JSON-RPC message from Claude; returns an immediate reply when applicable.
    fn handle(&self, raw: &str, out: &Sender<String>) -> Option<String> {
        debug(&format!("← {}", raw.chars().take(300).collect::<String>()));
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            return Some(error(Value::Null, -32700, "Parse error"));
        };
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("");
        let params = &msg["params"];
        let Some(id) = id.filter(|i| !i.is_null()) else {
            // Notifications (`notifications/initialized`, `ide_connected`...): no reply expected.
            return None;
        };
        let result = match method {
            "initialize" => json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or(MCP_VERSION),
                "capabilities": {"logging": {}, "prompts": {"listChanged": true}, "tools": {"listChanged": true}},
                "serverInfo": {"name": IDE_NAME, "version": env!("CARGO_PKG_VERSION")},
            }),
            "ping" => json!({}),
            "prompts/list" => json!({"prompts": []}),
            "resources/list" => json!({"resources": []}),
            "tools/list" => json!({"tools": tool_list()}),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = if params["arguments"].is_object() { params["arguments"].clone() } else { json!({}) };
                match self.call(name, &args, id.clone(), out) {
                    Ok(Some(r)) => r,
                    Ok(None) => return None,
                    Err((code, m)) => return Some(error(id, code, &m)),
                }
            }
            _ => return Some(error(id, -32601, &format!("Method not found: {method}"))),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
    }

    /// Dispatches MCP tools. `Ok(None)` means the response will be sent asynchronously (`openDiff`).
    fn call(&self, name: &str, args: &Value, id: Value, out: &Sender<String>) -> Result<Option<Value>, (i64, String)> {
        let path_arg = |k: &str| args[k].as_str().map(PathBuf::from);
        let folder = lock(&self.shared).folder.clone();
        let r = match name {
            "openDiff" => {
                let s =
                    |k: &str| args[k].as_str().map(str::to_string).ok_or((-32602, format!("Missing required parameter: {k}")));
                let (old, new, contents, tab) =
                    (s("old_file_path")?, s("new_file_path")?, s("new_file_contents")?, s("tab_name")?);
                let old_path = confine_to_workspace(&folder, Path::new(&old))?;
                let diff = build_request(&old_path, Path::new(&new), contents, tab.clone(), &folder);
                lock(&self.shared).tabs.push((self.client, tab.clone()));
                let reply = Reply { id, out: out.clone(), tab: Some((self.shared.clone(), self.client, tab)) };
                self.emit(Event::OpenDiff { pane: self.pane, client: self.client, diff: Box::new(diff), reply });
                return Ok(None);
            }
            "close_tab" => {
                let tab = args["tab_name"].as_str().unwrap_or("").to_string();
                lock(&self.shared).tabs.retain(|(c, t)| !(*c == self.client && *t == tab));
                self.emit(Event::CloseTab { pane: self.pane, client: self.client, tab });
                text("TAB_CLOSED")
            }
            "closeAllDiffTabs" => {
                let n = {
                    let mut sh = lock(&self.shared);
                    let before = sh.tabs.len();
                    sh.tabs.retain(|(c, _)| *c != self.client);
                    before - sh.tabs.len()
                };
                self.emit(Event::CloseAll { pane: self.pane, client: self.client });
                text(format!("CLOSED_{n}_DIFF_TABS"))
            }
            "openFile" => {
                let Some(path) = path_arg("filePath") else {
                    return Err((-32602, "Missing required parameter: filePath".into()));
                };
                let path = confine_to_workspace(&folder, &path)?;
                let front = args["makeFrontmost"].as_bool().unwrap_or(true);
                let needle = args["startText"].as_str().filter(|s| !s.is_empty());
                let body = if needle.is_some() || !front {
                    std::fs::metadata(&path)
                        .ok()
                        .filter(|m| m.len() <= MAX_FILE)
                        .and_then(|_| std::fs::read_to_string(&path).ok())
                } else {
                    None
                };
                let line = needle.zip(body.as_deref()).and_then(|(n, b)| line_of(b, n));
                let shown = path.to_string_lossy().into_owned();
                self.emit(Event::OpenFile { path: path.clone(), line });
                if front {
                    text(format!("Opened file: {shown}"))
                } else {
                    let lines = body.as_deref().map(|t| t.lines().count()).unwrap_or(0);
                    text(json!({"success": true, "filePath": shown, "languageId": "plaintext", "lineCount": lines}).to_string())
                }
            }
            "getCurrentSelection" | "getLatestSelection" => {
                let sel = lock(&self.shared).selection.clone();
                match sel {
                    Some(mut s) => {
                        s["success"] = json!(true);
                        text(s.to_string())
                    }
                    None if name == "getCurrentSelection" => {
                        text(json!({"success": false, "message": "No active editor found"}).to_string())
                    }
                    None => text(json!({"success": false, "message": "No selection available"}).to_string()),
                }
            }
            "getOpenEditors" => text(json!({"tabs": []}).to_string()),
            "getWorkspaceFolders" => {
                let p = folder.to_string_lossy().into_owned();
                let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
                text(
                    json!({"success": true, "folders": [{"name": name, "uri": file_url(&folder), "path": p}], "rootPath": p})
                        .to_string(),
                )
            }
            "getDiagnostics" => text("[]"),
            "checkDocumentDirty" | "saveDocument" => {
                let p = args["filePath"].as_str().unwrap_or("");
                // nictalope has no editor buffers, so nothing is ever unsaved.
                text(json!({"success": false, "message": format!("Document not open: {p}")}).to_string())
            }
            _ => return Err((-32601, format!("Tool not found: {name}"))),
        };
        Ok(Some(r))
    }
}

/// Verifies that `target` (relative to `folder` or absolute) stays inside `folder`, resolving
/// symlinks. For files that do not exist yet (e.g. `openDiff` for a new file), resolves the
/// nearest existing ancestor and rejects `..` in the non-existent tail.
fn confine_to_workspace(folder: &Path, target: &Path) -> Result<PathBuf, (i64, String)> {
    let root = folder.canonicalize().map_err(|_| (-32602, "Invalid workspace folder".into()))?;
    let resolved = if target.is_absolute() { target.to_path_buf() } else { folder.join(target) };
    let canon = if let Ok(c) = resolved.canonicalize() {
        c
    } else {
        let mut cur = resolved.as_path();
        let mut tail = Vec::new();
        let base = loop {
            if let Ok(c) = cur.canonicalize() {
                break c;
            }
            let Some(name) = cur.file_name() else {
                return Err((-32602, "Path is outside workspace".into()));
            };
            tail.push(name.to_os_string());
            let Some(parent) = cur.parent() else {
                return Err((-32602, "Path is outside workspace".into()));
            };
            cur = parent;
        };
        let mut out = base;
        for seg in tail.into_iter().rev() {
            out.push(seg);
        }
        out
    };
    if !canon.starts_with(&root) {
        return Err((-32602, "Path is outside workspace".into()));
    }
    Ok(canon)
}

/// When `NICTALOPE_IDE_DEBUG=1` is set, logs protocol traffic to stderr (without large payloads).
fn debug(msg: &str) {
    if std::env::var_os("NICTALOPE_IDE_DEBUG").is_some() {
        eprintln!("[ide] {msg}");
    }
}

fn error(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

/// 1-based line number of the first occurrence of `needle`.
fn line_of(text: &str, needle: &str) -> Option<u32> {
    let at = text.find(needle)?;
    Some(text[..at].matches('\n').count() as u32 + 1)
}

/// Tools advertised to Claude (`close_tab` is intentionally omitted: internal, matching VS Code).
fn tool_list() -> Value {
    let path = |d: &str| json!({"type": "string", "description": d});
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    json!([
        {"name": "openDiff", "description": "Open a diff view comparing old file content with new file content",
         "inputSchema": obj(json!({
            "old_file_path": path("Path to the old file to compare"),
            "new_file_path": path("Path to the new file to compare"),
            "new_file_contents": path("Contents for the new file version"),
            "tab_name": path("Name for the diff tab/view"),
         }), &["old_file_path", "new_file_path", "new_file_contents", "tab_name"])},
        {"name": "openFile", "description": "Open a file in the editor and optionally select a range of text",
         "inputSchema": obj(json!({
            "filePath": path("Path to the file to open"),
            "preview": {"type": "boolean", "default": false},
            "startText": path("Text pattern to find the selection start"),
            "endText": path("Text pattern to find the selection end"),
            "selectToEndOfLine": {"type": "boolean", "default": false},
            "makeFrontmost": {"type": "boolean", "default": true},
         }), &["filePath"])},
        {"name": "getCurrentSelection", "description": "Get the current text selection in the active editor", "inputSchema": obj(json!({}), &[])},
        {"name": "getLatestSelection", "description": "Get the most recent text selection (even if not in the active editor)", "inputSchema": obj(json!({}), &[])},
        {"name": "getOpenEditors", "description": "Get information about currently open editors", "inputSchema": obj(json!({}), &[])},
        {"name": "getWorkspaceFolders", "description": "Get all workspace folders currently open in the IDE", "inputSchema": obj(json!({}), &[])},
        {"name": "getDiagnostics", "description": "Get language diagnostics from the editor",
         "inputSchema": obj(json!({"uri": path("Optional file URI to get diagnostics for")}), &[])},
        {"name": "checkDocumentDirty", "description": "Check if a document has unsaved changes (is dirty)",
         "inputSchema": obj(json!({"filePath": path("Path to the file to check")}), &["filePath"])},
        {"name": "saveDocument", "description": "Save a document with unsaved changes",
         "inputSchema": obj(json!({"filePath": path("Path to the file to save")}), &["filePath"])},
        {"name": "closeAllDiffTabs", "description": "Close all diff tabs in the editor", "inputSchema": obj(json!({}), &[])},
    ])
}

/// Builds the diff for a proposed edit: compares on-disk contents against `contents`.
fn build_request(old: &Path, new: &Path, contents: String, tab: String, folder: &Path) -> DiffRequest {
    let exists = old.is_file();
    let big = std::fs::metadata(old).map(|m| m.len() > MAX_FILE).unwrap_or(false);
    let before =
        if exists && !big { std::fs::read(old).ok().map(|b| String::from_utf8(b).ok()) } else { Some(Some(String::new())) };
    // Short path relative to the pane folder (`/tmp` and `/private/tmp` count as the same).
    let real = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let shown = new
        .strip_prefix(folder)
        .or_else(|_| new.strip_prefix(&real))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| new.to_string_lossy().into_owned());
    let mut file = match before {
        Some(Some(old_text)) if !big => line_diff(&shown, &old_text, &contents),
        _ => {
            let mut f = line_diff(&shown, "", "");
            f.binary = true;
            f
        }
    };
    if !exists {
        file.status = FileStatus::Added;
    }
    DiffRequest { tab, contents, file }
}

// ------------------------------------------------------------------ line diff

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Eq(usize, usize),
    Del(usize),
    Ins(usize),
}

/// Unified diff of `old` against `new`, in the same format rendered by review mode.
pub fn line_diff(path: &str, old: &str, new: &str) -> FileDiff {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let ops = diff_ops(&a, &b);
    let mut f = FileDiff {
        path: path.to_string(),
        status: FileStatus::Modified,
        added: 0,
        removed: 0,
        lines: Vec::new(),
        binary: false,
        truncated: false,
        by_agent: true,
    };
    // Operations to display: changes plus `CONTEXT` equal lines on each side.
    let changed: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| !matches!(o, Op::Eq(..))).map(|(i, _)| i).collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for &i in &changed {
        let (s, e) = (i.saturating_sub(CONTEXT), (i + CONTEXT + 1).min(ops.len()));
        match ranges.last_mut() {
            Some(last) if s <= last.1 => last.1 = e,
            _ => ranges.push((s, e)),
        }
    }
    let line_no = |op: &Op| match *op {
        Op::Eq(i, j) => (Some(i as u32 + 1), Some(j as u32 + 1)),
        Op::Del(i) => (Some(i as u32 + 1), None),
        Op::Ins(j) => (None, Some(j as u32 + 1)),
    };
    for (s, e) in ranges {
        let part = &ops[s..e];
        let old_n = part.iter().filter(|o| !matches!(o, Op::Ins(_))).count();
        let new_n = part.iter().filter(|o| !matches!(o, Op::Del(_))).count();
        // Starting line of the hunk on each side (count of preceding lines).
        let old_before = ops[..s].iter().filter(|o| !matches!(o, Op::Ins(_))).count();
        let new_before = ops[..s].iter().filter(|o| !matches!(o, Op::Del(_))).count();
        let start = |before: usize, n: usize| if n == 0 { before } else { before + 1 };
        f.lines.push(Line {
            kind: LineKind::Hunk,
            old: None,
            new: None,
            text: format!("@@ -{},{old_n} +{},{new_n} @@", start(old_before, old_n), start(new_before, new_n)),
        });
        for op in part {
            let (o, n) = line_no(op);
            let (kind, t) = match *op {
                Op::Eq(i, _) => (LineKind::Context, a[i]),
                Op::Del(i) => (LineKind::Removed, a[i]),
                Op::Ins(j) => (LineKind::Added, b[j]),
            };
            if f.lines.len() < MAX_LINES {
                f.lines.push(Line { kind, old: o, new: n, text: t.to_string() });
            } else {
                f.truncated = true;
            }
        }
    }
    f.added = ops.iter().filter(|o| matches!(o, Op::Ins(_))).count();
    f.removed = ops.iter().filter(|o| matches!(o, Op::Del(_))).count();
    f
}

/// Strips common prefix/suffix and runs Myers diff on the middle slice.
fn diff_ops(a: &[&str], b: &[&str]) -> Vec<Op> {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut ops: Vec<Op> = (0..pre).map(|i| Op::Eq(i, i)).collect();
    let middle = myers(ma, mb, MAX_EDIT).unwrap_or_else(|| {
        // Too different: treat the entire middle section as deleted then inserted.
        (0..ma.len()).map(Op::Del).chain((0..mb.len()).map(Op::Ins)).collect()
    });
    ops.extend(middle.into_iter().map(|o| match o {
        Op::Eq(i, j) => Op::Eq(i + pre, j + pre),
        Op::Del(i) => Op::Del(i + pre),
        Op::Ins(j) => Op::Ins(j + pre),
    }));
    ops.extend((0..suf).map(|k| Op::Eq(a.len() - suf + k, b.len() - suf + k)));
    ops
}

/// Myers O(ND) shortest edit script; returns `None` if more than `max_d` edits are required.
fn myers(a: &[&str], b: &[&str], max_d: usize) -> Option<Vec<Op>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    if max == 0 {
        return Some(Vec::new());
    }
    let off = max as isize;
    let mut v = vec![0isize; 2 * max + 2];
    // For each step d, stores the furthest x reached on diagonals -d..=d.
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=(max.min(max_d) as isize) {
        let mut k = -d;
        while k <= d {
            let at = |k: isize| (off + k) as usize;
            let mut x = if k == -d || (k != d && v[at(k - 1)] < v[at(k + 1)]) { v[at(k + 1)] } else { v[at(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[at(k)] = x;
            if x >= n && y >= m {
                trace.push(v[at(-d)..=at(d)].to_vec());
                return Some(backtrack(&trace, n, m));
            }
            k += 2;
        }
        trace.push(v[(off - d) as usize..=(off + d) as usize].to_vec());
    }
    None
}

fn backtrack(trace: &[Vec<isize>], n: isize, m: isize) -> Vec<Op> {
    let (mut x, mut y) = (n, m);
    let mut ops = Vec::new();
    for d in (1..trace.len()).rev() {
        let di = d as isize;
        let prev = &trace[d - 1];
        let get = |k: isize| prev[(k + di - 1) as usize];
        let k = x - y;
        let pk = if k == -di || (k != di && get(k - 1) < get(k + 1)) { k + 1 } else { k - 1 };
        let px = get(pk);
        let py = px - pk;
        while x > px && y > py {
            ops.push(Op::Eq((x - 1) as usize, (y - 1) as usize));
            x -= 1;
            y -= 1;
        }
        if x == px {
            ops.push(Op::Ins((y - 1) as usize));
        } else {
            ops.push(Op::Del((x - 1) as usize));
        }
        x = px;
        y = py;
    }
    while x > 0 && y > 0 {
        ops.push(Op::Eq((x - 1) as usize, (y - 1) as usize));
        x -= 1;
        y -= 1;
    }
    ops.reverse();
    ops
}

// ------------------------------------------------------------------ UI state

/// An edit awaiting the user's decision. If dropped undecided (pane or app closed), Claude
/// receives `DIFF_REJECTED` so it does not hang waiting.
pub struct Pending {
    pub pane: PaneId,
    pub client: u64,
    pub diff: Box<DiffRequest>,
    pub reply: Option<Reply>,
    pub at: Instant,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(r) = self.reply.take() {
            r.reject(&self.diff.tab);
        }
    }
}

/// Per-pane IDE servers, event channel, and pending diff queue.
pub struct Hub {
    pub servers: HashMap<PaneId, Server>,
    pub tx: Sender<Event>,
    pub rx: Receiver<Event>,
    pub wake: Wake,
    pub queue: Vec<Pending>,
    /// Whether the diff overlay is visible (Esc hides it without deciding; it stays in the sidebar card).
    pub shown: bool,
    /// Order in which panes connected (last entry is the default context target).
    pub recent: Vec<PaneId>,
    /// Panes that were sent a selection: `(file, has_seen_a_turn)`.
    pub selections: HashMap<PaneId, (PathBuf, bool)>,
    /// Demo hooks already triggered.
    pub dev_done: Vec<&'static str>,
}

impl Hub {
    pub fn new(wake: Wake) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            servers: HashMap::new(),
            tx,
            rx,
            wake,
            queue: Vec::new(),
            shown: false,
            recent: Vec::new(),
            selections: HashMap::new(),
            dev_done: Vec::new(),
        }
    }

    /// Starts the IDE server for a pane and returns the env vars to pass to its `claude` process.
    pub fn open(&mut self, pane: PaneId, folder: PathBuf, claude_dir: Option<&Path>) -> Option<HashMap<String, String>> {
        let dir = lock_dir(claude_dir)?;
        let server = Server::start(pane, folder, &dir, self.tx.clone(), self.wake.clone()).ok()?;
        let mut env = HashMap::new();
        env.insert("CLAUDE_CODE_SSE_PORT".into(), server.port.to_string());
        env.insert("ENABLE_IDE_INTEGRATION".into(), "true".into());
        self.servers.insert(pane, server);
        Some(env)
    }

    pub fn connected(&self, pane: PaneId) -> bool {
        self.servers.get(&pane).is_some_and(Server::connected)
    }

    /// Stops all servers (deleting their lock files) and rejects any pending diffs.
    pub fn shutdown(&mut self) {
        self.queue.clear();
        self.servers.clear();
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tungstenite::client::IntoClientRequest;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nictalope-ide-test-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn token_of(lock: &Path) -> String {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(lock).unwrap()).unwrap();
        v["authToken"].as_str().unwrap().to_string()
    }

    type Ws = tungstenite::WebSocket<TcpStream>;

    fn connect(port: u16, token: Option<&str>) -> Result<Ws, tungstenite::Error> {
        let mut req = format!("ws://127.0.0.1:{port}").into_client_request().unwrap();
        if let Some(t) = token {
            req.headers_mut().insert(AUTH_HEADER, t.parse().unwrap());
        }
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tungstenite::client(req, stream).map(|(ws, _)| ws).map_err(|e| match e {
            tungstenite::HandshakeError::Failure(e) => e,
            tungstenite::HandshakeError::Interrupted(_) => tungstenite::Error::ConnectionClosed,
        })
    }

    fn rpc(ws: &mut Ws, id: u64, method: &str, params: Value) -> Value {
        ws.send(Message::text(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string())).unwrap();
        loop {
            let m = ws.read().unwrap();
            if let Message::Text(t) = m {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["id"] == json!(id) {
                    return v;
                }
            }
        }
    }

    fn start(name: &str) -> (Server, Receiver<Event>, PathBuf) {
        let dir = temp(name);
        let (tx, rx) = mpsc::channel();
        let s = Server::start(7, dir.clone(), &dir.join("ide"), tx, Arc::new(|| {})).unwrap();
        (s, rx, dir)
    }

    #[test]
    fn writes_and_removes_the_lock_file() {
        let (s, _rx, dir) = start("lock");
        let lock = dir.join("ide").join(format!("{}.lock", s.port));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&lock).unwrap()).unwrap();
        assert_eq!(v["ideName"], IDE_NAME);
        assert_eq!(v["transport"], "ws");
        assert_eq!(v["pid"], std::process::id());
        assert_eq!(v["workspaceFolders"][0], dir.to_string_lossy().as_ref());
        assert!(v["authToken"].as_str().unwrap().len() >= 32);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("ide")).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777, 0o600);
        }
        drop(s);
        assert!(!lock.exists());
    }

    #[test]
    fn rejects_a_wrong_token() {
        let (s, _rx, _dir) = start("auth");
        assert!(connect(s.port, Some("not-the-token")).is_err());
        assert!(connect(s.port, None).is_err());
        assert!(!s.connected());
    }

    #[test]
    fn speaks_mcp_and_answers_open_diff() {
        let (s, rx, dir) = start("proto");
        let file = dir.join("hola.txt");
        std::fs::write(&file, "uno\ndos\ntres\n").unwrap();
        let mut ws = connect(s.port, Some(&token_of(s.lock_path()))).unwrap();

        let init = rpc(&mut ws, 1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}}));
        assert_eq!(init["result"]["serverInfo"]["name"], IDE_NAME);
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Event::Connected { pane: 7 })));

        let tools = rpc(&mut ws, 2, "tools/list", json!({}));
        let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        for t in ["openDiff", "openFile", "getWorkspaceFolders", "getDiagnostics", "getCurrentSelection", "closeAllDiffTabs"] {
            assert!(names.contains(&t), "falta {t}");
        }

        let folders = rpc(&mut ws, 3, "tools/call", json!({"name": "getWorkspaceFolders", "arguments": {}}));
        let inner: Value = serde_json::from_str(folders["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(inner["rootPath"], dir.to_string_lossy().as_ref());

        // openDiff does not reply until the UI decides.
        let path = file.to_string_lossy();
        let call = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "openDiff", "arguments": {
            "old_file_path": path, "new_file_path": path, "new_file_contents": "uno\nDOS\ntres\n", "tab_name": "t1"}}});
        ws.send(Message::text(call.to_string())).unwrap();
        let (diff, reply) = loop {
            match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
                Event::OpenDiff { diff, reply, .. } => break (diff, reply),
                _ => continue,
            }
        };
        assert_eq!(diff.file.path, "hola.txt");
        assert_eq!((diff.file.added, diff.file.removed), (1, 1));
        reply.accept(&diff.contents);
        let answer = loop {
            if let Message::Text(t) = ws.read().unwrap() {
                break serde_json::from_str::<Value>(t.as_str()).unwrap();
            }
        };
        assert_eq!(answer["id"], 4);
        assert_eq!(answer["result"]["content"][0]["text"], "FILE_SAVED");
        assert_eq!(answer["result"]["content"][1]["text"], "uno\nDOS\ntres\n");
        // nictalope does not write the file: Claude does.
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "uno\ndos\ntres\n");

        // Reject and close.
        let call = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "openDiff", "arguments": {
            "old_file_path": path, "new_file_path": path, "new_file_contents": "x\n", "tab_name": "t2"}}});
        ws.send(Message::text(call.to_string())).unwrap();
        let reply = loop {
            if let Event::OpenDiff { reply, .. } = rx.recv_timeout(Duration::from_secs(2)).unwrap() {
                break reply;
            }
        };
        reply.reject("t2");
        let answer = loop {
            if let Message::Text(t) = ws.read().unwrap() {
                break serde_json::from_str::<Value>(t.as_str()).unwrap();
            }
        };
        assert_eq!(answer["result"]["content"][0]["text"], "DIFF_REJECTED");
        let closed = rpc(&mut ws, 6, "tools/call", json!({"name": "close_tab", "arguments": {"tab_name": "t2"}}));
        assert_eq!(closed["result"]["content"][0]["text"], "TAB_CLOSED");

        // Context sent to Claude.
        assert!(s.mention(&file, Some(2), Some(3)));
        let note = loop {
            if let Message::Text(t) = ws.read().unwrap() {
                break serde_json::from_str::<Value>(t.as_str()).unwrap();
            }
        };
        assert_eq!(note["method"], "at_mentioned");
        assert_eq!((note["params"]["lineStart"].as_u64(), note["params"]["lineEnd"].as_u64()), (Some(1), Some(2)));
        assert!(s.select(&file, "a\nbc"));
        let sel = rpc(&mut ws, 7, "tools/call", json!({"name": "getLatestSelection", "arguments": {}}));
        let inner: Value = serde_json::from_str(sel["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(inner["text"], "a\nbc");
        assert_eq!(inner["selection"]["end"]["line"], 1);

        let unknown = rpc(&mut ws, 8, "tools/call", json!({"name": "executeCode", "arguments": {}}));
        assert_eq!(unknown["error"]["code"], -32601);
        drop(ws);
    }

    #[test]
    fn diffs_lines_like_git() {
        let f = line_diff("a.rs", "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n", "a\nb\nc\nd\nE\nf\ng\nh\ni\nj\nk\n");
        assert_eq!((f.added, f.removed), (2, 1));
        let shown: Vec<String> = f
            .lines
            .iter()
            .map(|l| match l.kind {
                LineKind::Hunk => l.text.clone(),
                LineKind::Added => format!("+{}", l.text),
                LineKind::Removed => format!("-{}", l.text),
                LineKind::Context => format!(" {}", l.text),
            })
            .collect();
        assert_eq!(shown, ["@@ -2,9 +2,10 @@", " b", " c", " d", "-e", "+E", " f", " g", " h", " i", " j", "+k"]);
        let removed = f.lines.iter().find(|l| l.kind == LineKind::Removed).unwrap();
        assert_eq!((removed.old, removed.new), (Some(5), None));
        // New file and emptied file.
        let n = line_diff("n", "", "x\ny\n");
        assert_eq!(n.lines[0].text, "@@ -0,0 +1,2 @@");
        let e = line_diff("e", "x\n", "");
        assert_eq!(e.lines[0].text, "@@ -1,1 +0,0 @@");
        // Two distant changes: two hunks.
        let old: String = (0..40).map(|i| format!("linea {i}\n")).collect();
        let new = old.replace("linea 3\n", "tres\n").replace("linea 30\n", "treinta\n");
        assert_eq!(line_diff("x", &old, &new).lines.iter().filter(|l| l.kind == LineKind::Hunk).count(), 2);
        // Myers finds the shortest edit script.
        let ops = diff_ops(&["a", "b", "c", "a", "b", "b", "a"], &["c", "b", "a", "b", "a", "c"]);
        assert_eq!(ops.iter().filter(|o| !matches!(o, Op::Eq(..))).count(), 5);
    }

    #[test]
    fn rejects_paths_outside_workspace_in_open_file_and_open_diff() {
        let (s, rx, dir) = start("confine");
        let outside_dir = temp("outside");
        let outside_file = outside_dir.join("secret.txt");
        std::fs::write(&outside_file, "top-secret\n").unwrap();
        let mut ws = connect(s.port, Some(&token_of(s.lock_path()))).unwrap();
        let _ = rx.recv_timeout(Duration::from_secs(2));

        // openFile outside workspace (absolute and relative with ..).
        let r1 =
            rpc(&mut ws, 1, "tools/call", json!({"name": "openFile", "arguments": {"filePath": outside_file.to_string_lossy()}}));
        assert_eq!(r1["error"]["code"], -32602, "{r1}");
        let r2 = rpc(&mut ws, 2, "tools/call", json!({"name": "openFile", "arguments": {"filePath": "../escape.txt"}}));
        assert_eq!(r2["error"]["code"], -32602, "{r2}");

        // openDiff outside workspace (existing and non-existent).
        let r3 = rpc(
            &mut ws,
            3,
            "tools/call",
            json!({"name": "openDiff", "arguments": {
                "old_file_path": outside_file.to_string_lossy(),
                "new_file_path": outside_file.to_string_lossy(),
                "new_file_contents": "x\n",
                "tab_name": "evil1"
            }}),
        );
        assert_eq!(r3["error"]["code"], -32602, "{r3}");
        let r4 = rpc(
            &mut ws,
            4,
            "tools/call",
            json!({"name": "openDiff", "arguments": {
                "old_file_path": outside_dir.join("new.txt").to_string_lossy(),
                "new_file_path": outside_dir.join("new.txt").to_string_lossy(),
                "new_file_contents": "x\n",
                "tab_name": "evil2"
            }}),
        );
        assert_eq!(r4["error"]["code"], -32602, "{r4}");

        // openDiff for a new file inside the workspace is allowed.
        let new_inside = dir.join("sub/nuevo.rs");
        let call = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "openDiff", "arguments": {
            "old_file_path": new_inside.to_string_lossy(),
            "new_file_path": new_inside.to_string_lossy(),
            "new_file_contents": "fn main() {}\n",
            "tab_name": "ok-new"
        }}});
        ws.send(Message::text(call.to_string())).unwrap();
        let (diff, reply) = loop {
            match rx.recv_timeout(Duration::from_secs(2)).unwrap() {
                Event::OpenDiff { diff, reply, .. } => break (diff, reply),
                _ => continue,
            }
        };
        assert_eq!(diff.file.status, FileStatus::Added);
        reply.reject("ok-new");

        drop(ws);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }
}
