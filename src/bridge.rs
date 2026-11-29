//! Puente con los agentes: los hooks y el statusLine de Claude Code le avisan a nictalope lo que
//! pasa en cada sesión, por un canal local (`127.0.0.1`, con un token secreto **por panel**).
//!
//! - `nictalope hook <Evento>` lo corre Claude: lee el JSON del hook por la entrada estándar, lo
//!   manda a la app y, si es `PermissionRequest`, espera la decisión del sidebar y la imprime.
//!   Codex, agy y opencode llaman a `nictalope hook --agent <x> <Evento>`: ver `agent_bridge.rs`.
//! - `nictalope statusline` recibe el JSON del statusLine (cuotas, costo, contexto), lo manda a la
//!   app y ejecuta el statusLine que tenías configurado, para que siga igual.
//! - `nictalope split|send|read-screen|notify|list` usan el mismo canal, de ida y vuelta: ver `api.rs`.
//! - Al lanzar `claude`, nictalope agrega `--settings <archivo>` con esos hooks: tu
//!   `settings.json` no se toca.
//!
//! Cada panel recibe su propio token al abrirse (`NICTALOPE_HOOK_TOKEN`). El panel que habla sale
//! del token, nunca de lo que diga el pedido: un proceso del panel 3 no puede hacerse pasar por el 5.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::layout::PaneId;

/// Cuánto espera un pedido de permiso la respuesta del sidebar antes de dejar que Claude pregunte.
pub const PERMISSION_WAIT: Duration = Duration::from_secs(240);
/// Tope de una línea de pedido. Lo que pase de esto se corta sin leerlo entero.
pub const MAX_REQUEST: usize = 64 * 1024;
/// Tiempo para mandar la línea entera (en total: un goteo de bytes tampoco lo estira).
pub const READ_DEADLINE: Duration = Duration::from_secs(5);
/// Conexiones atendidas a la vez (un pedido de permiso tiene la suya abierta mientras espera).
pub const MAX_CONNECTIONS: usize = 64;

pub struct BridgeEvent {
    pub pane: PaneId,
    pub event: String,
    pub payload: Value,
    /// Solo en `PermissionRequest`: por aquí va la respuesta (JSON para la salida del hook).
    pub reply: Option<Sender<String>>,
    /// Cuándo llegó (ms Unix). La app lo atiende recién en su próximo cuadro, que con la ventana
    /// tapada o minimizada puede ser mucho después: la grabadora de vuelo usa esta hora.
    pub at: crate::flight::Ms,
}

/// Los tokens de los paneles abiertos: uno por panel, generado al abrirlo.
#[derive(Clone, Default)]
pub struct Tokens(Arc<Mutex<HashMap<PaneId, String>>>);

impl Tokens {
    /// Token nuevo para `pane` (reemplaza el que tuviera).
    pub fn issue(&self, pane: PaneId) -> String {
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        if let Ok(mut m) = self.0.lock() {
            m.insert(pane, token.clone());
        }
        token
    }

    /// El panel se cerró: su token deja de valer.
    pub fn revoke(&self, pane: PaneId) {
        if let Ok(mut m) = self.0.lock() {
            m.remove(&pane);
        }
    }

    /// El panel dueño del token. Se compara con todos, en tiempo constante: no se corta en el
    /// primer byte distinto ni en el primer token que coincide.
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

/// Comparación que no se corta en el primer byte distinto (el largo de los tokens es público).
pub fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub struct Bridge {
    pub addr: String,
    pub tokens: Tokens,
}

/// Cuenta una conexión mientras vive.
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

/// Abre el canal local. Los eventos llegan por el `Receiver`.
pub fn start(ctx: eframe::egui::Context) -> Option<(Bridge, Receiver<BridgeEvent>)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let addr = listener.local_addr().ok()?.to_string();
    let tokens = Tokens::default();
    let (tx, rx) = mpsc::channel();
    let known = tokens.clone();
    let active = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("nictalope-bridge".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                // Sin lugar, la conexión se cierra enseguida: nadie llena la app de hilos.
                let Some(slot) = Slot::take(&active) else { continue };
                let (tx, ctx, known) = (tx.clone(), ctx.clone(), known.clone());
                let _ = std::thread::Builder::new().name("nictalope-bridge-conn".into()).spawn(move || {
                    let _slot = slot;
                    handle(stream, &known, &tx, &ctx);
                });
            }
        })
        .ok()?;
    Some((Bridge { addr, tokens }, rx))
}

/// Lee una línea de pedido: como mucho [`MAX_REQUEST`] bytes y en [`READ_DEADLINE`] en total.
/// `None` si se pasa de alguno de los dos o no es texto.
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

fn handle(mut stream: TcpStream, tokens: &Tokens, tx: &Sender<BridgeEvent>, ctx: &eframe::egui::Context) {
    let Some(line) = read_request(&mut stream) else { return };
    let at = crate::flight::now_ms();
    let Ok(msg) = serde_json::from_str::<Value>(&line) else { return };
    // Solo los paneles de esta ejecución tienen un token, y cada uno el suyo: el panel que habla
    // sale de ahí. Un `pane` en el pedido no cuenta.
    let Some(pane) = msg["token"].as_str().and_then(|t| tokens.pane_of(t)) else { return };
    // Pedidos de la API (`nictalope split|send|read-screen|notify|list`): siempre llevan respuesta.
    if msg.get("cmd").is_some() {
        let answer = crate::api::dispatch(&msg, pane, tx, ctx);
        let _ = stream.write_all(answer.as_bytes());
        let _ = stream.write_all(b"\n");
        return;
    }
    let event = msg["event"].as_str().unwrap_or("").to_string();
    let payload = msg["payload"].clone();
    let wants_reply = event == "PermissionRequest";
    let (reply_tx, reply_rx) = mpsc::channel();
    let _ = tx.send(BridgeEvent { pane, event, payload, reply: wants_reply.then_some(reply_tx), at });
    ctx.request_repaint();
    if wants_reply {
        let answer = reply_rx.recv_timeout(PERMISSION_WAIT).unwrap_or_default();
        let _ = stream.write_all(answer.as_bytes());
        let _ = stream.write_all(b"\n");
    }
}

/// Achica un payload que no entra en `max` bytes: corta los textos largos (el contenido de un
/// `Write`, la salida de una herramienta) y, si aún no entra, las listas largas. La app usa los
/// campos cortos (rutas, ids, nombres); lo cortado termina en «…».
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

/// Respuestas para `PermissionRequest`, con el formato de la documentación de Claude Code.
pub fn allow() -> String {
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}}).to_string()
}

pub fn allow_for_session(suggestions: &Value) -> String {
    // Claude propone sus propias reglas (`permission_suggestions`); se devuelven con destino "session",
    // que dura solo esta sesión.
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

pub fn deny(message: &str) -> String {
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "deny", "message": message}}})
        .to_string()
}

/// Eventos que nictalope escucha.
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
    "PermissionRequest",
];

/// Settings para `claude --settings`: los hooks de nictalope y el statusLine envoltorio.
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
        if *ev == "PostToolUse" {
            // Solo las ediciones: para «archivos tocados» y choques entre agentes.
            entry["matcher"] = json!("Edit|Write|MultiEdit|NotebookEdit");
        }
        hooks.insert(ev.to_string(), json!([entry]));
    }
    json!({
        "hooks": hooks,
        "statusLine": {"type": "command", "command": format!("{q} statusline")},
    })
}

// ------------------------------------------------------------------ lado del agente (CLI)

fn send(event: &str, payload: Value, wait: bool) -> Option<String> {
    let addr = std::env::var("NICTALOPE_HOOK_ADDR").ok()?;
    let token = std::env::var("NICTALOPE_HOOK_TOKEN").ok()?;
    let mut s = TcpStream::connect_timeout(&addr.parse().ok()?, Duration::from_secs(2)).ok()?;
    // El panel no viaja: la app lo saca del token. Lo que no entra en una línea se achica.
    let room = MAX_REQUEST.saturating_sub(json!({"token": token, "event": event, "payload": null}).to_string().len() + 16);
    let msg = json!({"token": token, "event": event, "payload": fit(payload, room)});
    s.write_all(format!("{msg}\n").as_bytes()).ok()?;
    if !wait {
        return None;
    }
    let _ = s.set_read_timeout(Some(PERMISSION_WAIT + Duration::from_secs(5)));
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).ok()?;
    Some(answer.trim().to_string()).filter(|a| !a.is_empty())
}

/// `nictalope hook [--agent <x>] <Evento>`: lo corren los hooks del agente (Claude si no se dice).
/// El adaptador traduce el evento al vocabulario de Claude y la decisión del sidebar a la salida
/// que espera ese agente. Siempre termina con 0 para no frenar al agente si nictalope no está.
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
        let wait = out.event == "PermissionRequest";
        sent.push(json!({"event": out.event, "payload": out.payload}));
        if let Some(a) = send(&out.event, out.payload, wait) {
            answer = Some(a);
        }
    }
    let reply = adapter.reply(event, answer.as_deref());
    if let Some(out) = &reply {
        println!("{out}");
    }
    // NICTALOPE_HOOK_LOG=<archivo>: deja constancia de cada evento (para probar el puente a mano).
    if let Some(path) = std::env::var_os("NICTALOPE_HOOK_LOG")
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let line = json!({"agent": agent, "event": event, "sent": sent, "reply": reply});
        let _ = writeln!(f, "{line}");
    }
    0
}

/// `nictalope statusline`: avisa a la app y muestra el statusLine que tenías (o uno mínimo).
pub fn statusline_cli() -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let _ = send("StatusLine", payload.clone(), false);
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

/// El statusLine que el usuario tenía en su settings.json (respetando CLAUDE_CONFIG_DIR).
fn user_statusline() -> Option<String> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))?;
    let text = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v["statusLine"]["command"].as_str().map(str::to_string).filter(|c| !c.contains("nictalope"))
}

/// Línea mínima si no tenías statusLine: modelo · contexto · cuota de 5 h.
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
        let (bridge, rx) = start(eframe::egui::Context::default()).expect("canal local");
        let token = bridge.tokens.issue(7);
        let sent = crate::flight::now_ms();
        let mut s = TcpStream::connect(&bridge.addr).unwrap();
        let msg = json!({"token": token, "event": "Stop", "payload": {}});
        s.write_all(format!("{msg}\n").as_bytes()).unwrap();
        // La app recién lo atiende un rato después (la ventana estaba tapada): vale la hora de llegada.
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
        let (bridge, rx) = start(eframe::egui::Context::default()).expect("canal local");
        let three = bridge.tokens.issue(3);
        bridge.tokens.issue(5);
        // El panel 3 dice ser el 5 (como con `NICTALOPE_PANE_ID=5`): cuenta el token.
        let msg = json!({"token": three, "pane": "5", "event": "Stop", "payload": {}});
        let _s = send_line(&bridge.addr, format!("{msg}\n").as_bytes());
        let ev = rx.recv_timeout(Duration::from_secs(5)).expect("llegó el evento");
        assert_eq!(ev.pane, 3);
        // Un token ajeno, uno revocado o ninguno: no llega nada.
        bridge.tokens.revoke(3);
        for token in [json!(three), json!("0".repeat(64)), Value::Null] {
            let msg = json!({"token": token, "pane": "5", "event": "Stop", "payload": {}});
            let _s = send_line(&bridge.addr, format!("{msg}\n").as_bytes());
        }
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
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
        let (bridge, rx) = start(eframe::egui::Context::default()).expect("canal local");
        let token = bridge.tokens.issue(1);
        // Una línea enorme (sin salto) con un token válido al final: se corta antes de llegar a él.
        let mut s = TcpStream::connect(&bridge.addr).unwrap();
        let big = format!("{{\"event\":\"Stop\",\"payload\":\"{}\",\"token\":\"{token}\"}}\n", "x".repeat(MAX_REQUEST + 10));
        let _ = s.write_all(big.as_bytes());
        let mut rest = Vec::new();
        let _ = s.read_to_end(&mut rest);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        // Un payload grande desde el CLI entra achicado.
        let payload = json!({"tool_input": {"file_path": "/a.rs", "content": "y".repeat(200_000)}, "session_id": "s"});
        let small = fit(payload, 60_000);
        assert!(small.to_string().len() <= 60_000);
        assert_eq!(small["tool_input"]["file_path"], "/a.rs");
        assert!(small["tool_input"]["content"].as_str().unwrap().ends_with('…'));
        assert_eq!(fit(json!({"a": 1}), 100), json!({"a": 1}));
    }

    #[test]
    fn too_many_connections_are_turned_away() {
        let (bridge, _rx) = start(eframe::egui::Context::default()).expect("canal local");
        // Las primeras se quedan calladas (ocupan su lugar hasta el tiempo límite).
        let idle: Vec<TcpStream> = (0..MAX_CONNECTIONS).map(|_| TcpStream::connect(&bridge.addr).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(300));
        let mut extra = TcpStream::connect(&bridge.addr).unwrap();
        extra.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf = [0u8; 1];
        // La que sobra se cierra enseguida (EOF o reset), sin esperar el tiempo límite.
        let started = Instant::now();
        match extra.read(&mut buf) {
            Ok(n) => assert_eq!(n, 0),
            Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}"),
        }
        assert!(started.elapsed() < Duration::from_millis(1500), "tardó {:?}", started.elapsed());
        drop(idle);
    }
}
