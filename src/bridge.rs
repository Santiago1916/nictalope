//! Puente con los agentes: los hooks y el statusLine de Claude Code le avisan a nictalope lo que
//! pasa en cada sesión, por un canal local (`127.0.0.1`, con un token secreto por ejecución).
//!
//! - `nictalope hook <Evento>` lo corre Claude: lee el JSON del hook por la entrada estándar, lo
//!   manda a la app y, si es `PermissionRequest`, espera la decisión del sidebar y la imprime.
//!   Codex, agy y opencode llaman a `nictalope hook --agent <x> <Evento>`: ver `agent_bridge.rs`.
//! - `nictalope statusline` recibe el JSON del statusLine (cuotas, costo, contexto), lo manda a la
//!   app y ejecuta el statusLine que tenías configurado, para que siga igual.
//! - `nictalope split|send|read-screen|notify|list` usan el mismo canal, de ida y vuelta: ver `api.rs`.
//! - Al lanzar `claude`, nictalope agrega `--settings <archivo>` con esos hooks: tu
//!   `settings.json` no se toca.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use serde_json::{Value, json};

use crate::layout::PaneId;

/// Cuánto espera un pedido de permiso la respuesta del sidebar antes de dejar que Claude pregunte.
pub const PERMISSION_WAIT: Duration = Duration::from_secs(240);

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

pub struct Bridge {
    pub addr: String,
    pub token: String,
}

/// Abre el canal local. Los eventos llegan por el `Receiver`.
pub fn start(ctx: eframe::egui::Context) -> Option<(Bridge, Receiver<BridgeEvent>)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let addr = listener.local_addr().ok()?.to_string();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let (tx, rx) = mpsc::channel();
    let expected = token.clone();
    std::thread::Builder::new()
        .name("nictalope-bridge".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let tx = tx.clone();
                let ctx = ctx.clone();
                let expected = expected.clone();
                std::thread::spawn(move || handle(stream, &expected, &tx, &ctx));
            }
        })
        .ok()?;
    Some((Bridge { addr, token }, rx))
}

fn handle(stream: TcpStream, expected: &str, tx: &Sender<BridgeEvent>, ctx: &eframe::egui::Context) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let at = crate::flight::now_ms();
    let Ok(msg) = serde_json::from_str::<Value>(&line) else { return };
    // Solo los paneles de esta ejecución conocen el token.
    if msg["token"].as_str() != Some(expected) {
        return;
    }
    // Pedidos de la API (`nictalope split|send|read-screen|notify|list`): siempre llevan respuesta.
    if msg.get("cmd").is_some() {
        let answer = crate::api::dispatch(&msg, tx, ctx);
        let mut out = stream;
        let _ = out.write_all(answer.as_bytes());
        let _ = out.write_all(b"\n");
        return;
    }
    let Some(pane) = msg["pane"].as_str().and_then(|p| p.parse().ok()) else { return };
    let event = msg["event"].as_str().unwrap_or("").to_string();
    let payload = msg["payload"].clone();
    let wants_reply = event == "PermissionRequest";
    let (reply_tx, reply_rx) = mpsc::channel();
    let _ = tx.send(BridgeEvent { pane, event, payload, reply: wants_reply.then_some(reply_tx), at });
    ctx.request_repaint();
    if wants_reply {
        let answer = reply_rx.recv_timeout(PERMISSION_WAIT).unwrap_or_default();
        let mut out = stream;
        let _ = out.write_all(answer.as_bytes());
        let _ = out.write_all(b"\n");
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
    let pane = std::env::var("NICTALOPE_PANE_ID").ok()?;
    let mut s = TcpStream::connect_timeout(&addr.parse().ok()?, Duration::from_secs(2)).ok()?;
    let msg = json!({"token": token, "pane": pane, "event": event, "payload": payload});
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
        let sent = crate::flight::now_ms();
        let mut s = TcpStream::connect(&bridge.addr).unwrap();
        let msg = json!({"token": bridge.token, "pane": "7", "event": "Stop", "payload": {}});
        s.write_all(format!("{msg}\n").as_bytes()).unwrap();
        // La app recién lo atiende un rato después (la ventana estaba tapada): vale la hora de llegada.
        let ev = rx.recv_timeout(Duration::from_secs(5)).expect("llegó el evento");
        std::thread::sleep(Duration::from_millis(400));
        let handled = crate::flight::now_ms();
        assert_eq!((ev.pane, ev.event.as_str()), (7, "Stop"));
        assert!(ev.at >= sent && ev.at <= handled - 400, "llegó a {} (enviado {sent}, atendido {handled})", ev.at);
    }
}
