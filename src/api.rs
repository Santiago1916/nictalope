//! API de la terminal para los agentes: un proceso que corre dentro de un panel de nictalope puede
//! abrir paneles, escribir en ellos, leer su pantalla, avisar y listar lo que hay
//! (`nictalope split | send | read-screen | notify | list`; ver `docs/API.md`).
//!
//! Va por el mismo canal local de los hooks (`bridge.rs`: TCP en 127.0.0.1 con el token de cada
//! panel, que solo tienen los procesos de ese panel en su entorno). A diferencia de la mayoría de
//! los hooks es de ida y vuelta: el pedido es una línea JSON y la respuesta otra.
//!
//! Pedido:    `{"token": "…", "cmd": "send", "target": 5, "text": "ls", "enter": true}`
//! Respuesta: `{"ok": true, "result": …}` o `{"ok": false, "error": "…"}`
//!
//! El panel que corre el comando sale del token (nunca del pedido); `target` es el que se pidió
//! con `--pane` (sin él, el mismo panel).

use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::bridge::BridgeEvent;
use crate::layout::PaneId;

/// Nombre del evento con el que un pedido de la API cruza el canal de los hooks hasta la app.
pub const EVENT: &str = "nictalope.api";
/// Cuánto espera el canal a que la app conteste (la app contesta en el cuadro siguiente).
pub const REPLY_WAIT: Duration = Duration::from_secs(10);
/// Un pedido que la app ve más tarde que esto ya no se ejecuta: el CLI está por decir «no
/// respondió» (o ya lo dijo), y ejecutarlo igual haría que un reintento lo hiciera dos veces.
pub const RUN_WITHIN: Duration = Duration::from_secs(8);
/// Tope de líneas de `read-screen --lines` (el historial tampoco guarda más que `scrollback`).
pub const MAX_LINES: usize = 100_000;

/// `[api]` en config.toml.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct ApiConfig {
    /// Atender los pedidos de `nictalope split|send|read-screen|notify|list`.
    pub enabled: bool,
    /// `read-screen --pane` de un panel que no es el que corre el comando (ni uno que abrió él).
    pub read_other_panes: bool,
    /// `send --pane` a un panel que no es el que corre el comando (ni uno que abrió él).
    pub send_other_panes: bool,
}

impl Default for ApiConfig {
    /// Apagados de fábrica: cualquier proceso del panel (también las herramientas de un agente)
    /// hereda su token, así que leer o escribir en tus otros paneles se enciende a propósito.
    fn default() -> Self {
        Self { enabled: true, read_other_panes: false, send_other_panes: false }
    }
}

/// Lo que se le puede pedir a la app.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    /// Abre un panel al lado (o debajo) de `target` y devuelve su id.
    Split {
        #[serde(default)]
        target: Option<PaneId>,
        #[serde(default)]
        down: bool,
        #[serde(default)]
        cwd: Option<PathBuf>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        focus: bool,
    },
    /// Pega `text` en `target` (con `enter`, manda además el Enter aparte, por el Outbox).
    Send {
        #[serde(default)]
        target: Option<PaneId>,
        #[serde(default)]
        text: String,
        #[serde(default)]
        enter: bool,
    },
    /// La pantalla de `target` o, con `lines`, sus últimas N líneas contando el historial.
    ReadScreen {
        #[serde(default)]
        target: Option<PaneId>,
        #[serde(default)]
        lines: Option<usize>,
    },
    /// Aviso del sistema y en la barra de la app.
    Notify {
        title: String,
        #[serde(default)]
        body: String,
    },
    /// Paneles abiertos.
    List,
}

/// Qué tipo de acceso pide un comando sobre su panel destino.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Send,
    /// Abrir un panel junto a otro no expone ni cambia lo que ese otro tiene.
    Other,
}

/// El panel sobre el que actúa un pedido: el de `--pane` o, sin él, el que corre el comando.
/// Leer o escribir en otro panel se puede apagar en `[api]` (y viene apagado); los paneles que
/// abrió el mismo que pregunta (`opened_by_caller`, con `nictalope split`) cuentan como suyos.
pub fn resolve_target(
    caller: PaneId,
    target: Option<PaneId>,
    access: Access,
    cfg: &ApiConfig,
    opened_by_caller: impl Fn(PaneId) -> bool,
) -> Result<PaneId, String> {
    let id = target.unwrap_or(caller);
    let other = id != caller && !opened_by_caller(id);
    match access {
        Access::Read if other && !cfg.read_other_panes => {
            Err("leer otro panel está apagado en el config ([api] read_other_panes = false)".into())
        }
        Access::Send if other && !cfg.send_other_panes => {
            Err("escribir en otro panel está apagado en el config ([api] send_other_panes = false)".into())
        }
        _ => Ok(id),
    }
}

// ------------------------------------------------------------------ respuestas

pub fn ok(result: Value) -> String {
    json!({"ok": true, "result": result}).to_string()
}

pub fn err(message: &str) -> String {
    json!({"ok": false, "error": message}).to_string()
}

/// Lee la línea de respuesta: el `result` si salió bien, el mensaje de error si no.
pub fn parse_response(line: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(line.trim()).map_err(|_| "respuesta ilegible de nictalope".to_string())?;
    match v["ok"].as_bool() {
        Some(true) => Ok(v["result"].clone()),
        Some(false) => Err(v["error"].as_str().unwrap_or("error sin detalle").to_string()),
        None => Err("respuesta ilegible de nictalope".into()),
    }
}

// ------------------------------------------------------------------ lado de la app

/// Un pedido ya validado, tal como lo recibe la app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// El panel que corre el comando: el dueño del token, no lo que diga el pedido.
    pub caller: PaneId,
    pub request: Request,
}

impl Call {
    /// Lo que viaja en `BridgeEvent::payload`.
    pub fn to_payload(&self) -> Value {
        json!({"caller": self.caller, "request": self.request})
    }

    pub fn from_payload(v: &Value) -> Option<Self> {
        let request = serde_json::from_value(v["request"].clone()).ok()?;
        Some(Self { caller: v["caller"].as_u64()?, request })
    }
}

/// Interpreta una línea del canal. `caller` es el panel dueño del token (ya comprobado): un
/// `pane` en el pedido no cuenta.
pub fn parse_message(msg: &Value, caller: PaneId) -> Result<Call, String> {
    let request: Request = serde_json::from_value(msg.clone()).map_err(|e| format!("pedido inválido: {e}"))?;
    Ok(Call { caller, request })
}

/// ¿El pedido que llegó a `at` ya venció cuando la app lo ve a `now`? (ms Unix)
pub fn expired(at: crate::flight::Ms, now: crate::flight::Ms) -> bool {
    now.saturating_sub(at) >= RUN_WITHIN.as_millis() as crate::flight::Ms
}

/// Atiende un pedido del canal: lo pasa a la app y devuelve la línea de respuesta.
pub fn dispatch(msg: &Value, caller: PaneId, tx: &Sender<BridgeEvent>, ctx: &eframe::egui::Context) -> String {
    let call = match parse_message(msg, caller) {
        Ok(c) => c,
        Err(e) => return err(&e),
    };
    let (reply_tx, reply_rx) = mpsc::channel();
    let ev = BridgeEvent {
        pane: call.caller,
        event: EVENT.into(),
        payload: call.to_payload(),
        reply: Some(reply_tx),
        at: crate::flight::now_ms(),
    };
    if tx.send(ev).is_err() {
        return err("nictalope se está cerrando");
    }
    ctx.request_repaint();
    reply_rx.recv_timeout(REPLY_WAIT).unwrap_or_else(|_| err("nictalope no respondió a tiempo"))
}

/// Texto de la terminal: la pantalla, o las últimas `lines` líneas contando el historial. Sin los
/// espacios del final de cada línea ni las líneas vacías del final.
pub fn screen_text<T: EventListener>(term: &Term<T>, lines: Option<usize>) -> String {
    let grid = term.grid();
    let screen = grid.screen_lines() as i32;
    let top = if lines.is_some() { -(grid.history_size() as i32) } else { 0 };
    let mut rows = Vec::with_capacity((screen - top) as usize);
    for l in top..screen {
        let row = &grid[Line(l)];
        let mut s = String::new();
        for c in 0..grid.columns() {
            let cell = &row[Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            s.push(cell.c);
            if let Some(zw) = cell.zerowidth() {
                s.extend(zw);
            }
        }
        rows.push(s);
    }
    tidy(rows, lines)
}

fn tidy(rows: Vec<String>, lines: Option<usize>) -> String {
    let mut rows: Vec<String> = rows.into_iter().map(|r| r.trim_end().to_string()).collect();
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    if let Some(n) = lines {
        let skip = rows.len().saturating_sub(n.min(MAX_LINES));
        rows.drain(..skip);
    }
    rows.join("\n")
}

// ------------------------------------------------------------------ lado del agente (CLI)

/// Los subcomandos de la API.
pub const COMMANDS: &[&str] = &["split", "send", "read-screen", "notify", "list"];

const USAGE: &str = "uso (dentro de un panel de nictalope):
  nictalope split [--right|--down] [--pane ID] [--cwd DIR] [--focus] [--json] [-- comando...]
  nictalope send [--pane ID] [--enter] [--] TEXTO...     (sin TEXTO, lo lee de la entrada estándar)
  nictalope read-screen [--pane ID] [--lines N]
  nictalope notify TÍTULO [CUERPO...]
  nictalope list [--json]
más en docs/API.md";

/// Lo que pidió la línea de comandos.
#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub request: Request,
    pub json: bool,
    /// `send` sin texto: se lee de la entrada estándar.
    pub text_from_stdin: bool,
}

/// Interpreta `nictalope <cmd> <args...>`. `cwd` es la carpeta del proceso (para `--cwd` relativo
/// y para que `split` abra donde estás). `Ok(None)` = pidió la ayuda.
pub fn parse_args(cmd: &str, args: &[String], cwd: Option<&Path>) -> Result<Option<Parsed>, String> {
    let mut it = args.iter();
    let mut json = false;
    let mut target = None;
    let mut rest: Vec<String> = Vec::new();
    let (mut down, mut focus, mut enter) = (false, false, false);
    let mut split_cwd: Option<PathBuf> = None;
    let mut lines = None;
    let pane_id = |v: Option<&String>| -> Result<PaneId, String> {
        v.and_then(|s| s.parse().ok()).ok_or_else(|| "--pane necesita un id de panel (ver `nictalope list`)".to_string())
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Ok(None),
            "--" => {
                rest.extend(it.by_ref().cloned());
                break;
            }
            "--json" if matches!(cmd, "split" | "list") => json = true,
            "--pane" if cmd != "notify" && cmd != "list" => target = Some(pane_id(it.next())?),
            "--right" if cmd == "split" => down = false,
            "--down" if cmd == "split" => down = true,
            "--focus" if cmd == "split" => focus = true,
            "--cwd" if cmd == "split" => {
                let dir = it.next().ok_or("--cwd necesita una carpeta")?;
                let p = PathBuf::from(dir);
                split_cwd = Some(match cwd {
                    Some(base) if p.is_relative() => base.join(p),
                    _ => p,
                });
            }
            "--enter" if cmd == "send" => enter = true,
            "--lines" if cmd == "read-screen" => {
                let n = it.next().and_then(|s| s.parse::<usize>().ok()).ok_or("--lines necesita un número")?;
                lines = Some(n);
            }
            s if s.starts_with("--") => return Err(format!("opción desconocida para {cmd}: {s}")),
            _ => {
                // Lo primero que no es opción empieza el comando / el texto.
                rest.push(a.clone());
                rest.extend(it.by_ref().cloned());
                break;
            }
        }
    }
    let mut text_from_stdin = false;
    let request = match cmd {
        "split" => {
            // Sin --cwd ni --pane, el panel nuevo abre en la carpeta donde estás.
            let cwd = split_cwd.or_else(|| target.is_none().then(|| cwd.map(Path::to_path_buf)).flatten());
            let command = match rest.len() {
                0 => None,
                // Un solo argumento va tal cual al shell: `-- "npm run dev | tee log"`.
                1 => Some(rest[0].clone()),
                _ => Some(rest.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ")),
            };
            Request::Split { target, down, cwd, command, focus }
        }
        "send" => {
            text_from_stdin = rest.is_empty();
            Request::Send { target, text: rest.join(" "), enter }
        }
        "read-screen" => {
            if !rest.is_empty() {
                return Err(format!("read-screen no lleva texto: {}", rest.join(" ")));
            }
            Request::ReadScreen { target, lines }
        }
        "notify" => {
            let Some((title, body)) = rest.split_first() else { return Err("notify necesita un título".into()) };
            Request::Notify { title: title.clone(), body: body.join(" ") }
        }
        "list" => {
            if !rest.is_empty() {
                return Err(format!("list no lleva argumentos: {}", rest.join(" ")));
            }
            Request::List
        }
        _ => return Err(format!("comando desconocido: {cmd}")),
    };
    Ok(Some(Parsed { request, json, text_from_stdin }))
}

/// Comillas solo si hacen falta: `claude --model x` sigue viéndose como `claude` (y lleva sus hooks).
fn quote_arg(a: &str) -> String {
    let plain = !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "_./:=@%+,-".contains(c));
    if plain { a.to_string() } else { crate::mcp::shell_quote(a) }
}

/// Manda el pedido por el canal de los hooks y espera la respuesta.
pub fn request(req: &Request) -> Result<Value, String> {
    let (Ok(addr), Ok(token)) = (std::env::var("NICTALOPE_HOOK_ADDR"), std::env::var("NICTALOPE_HOOK_TOKEN")) else {
        return Err("esto se corre dentro de un panel de nictalope (falta NICTALOPE_HOOK_TOKEN en el entorno)".into());
    };
    let addr = addr.parse().map_err(|_| "NICTALOPE_HOOK_ADDR no es una dirección válida".to_string())?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|e| format!("no se pudo hablar con nictalope ({e}): ¿se cerró la app?"))?;
    let mut msg = serde_json::to_value(req).map_err(|e| e.to_string())?;
    // El panel que pregunta lo sabe la app por el token: no se manda.
    msg["token"] = json!(token);
    let line = format!("{msg}\n");
    if line.len() > crate::bridge::MAX_REQUEST {
        return Err(format!("el pedido pasa de {} KiB: manda menos texto", crate::bridge::MAX_REQUEST / 1024));
    }
    s.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(REPLY_WAIT + Duration::from_secs(2)));
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| format!("nictalope no respondió ({e})"))?;
    if line.trim().is_empty() {
        // El canal corta sin contestar si el token no es de un panel abierto de esta ejecución.
        return Err(
            "nictalope no aceptó el pedido (¿el panel es de otra ejecución de nictalope, o de antes de actualizarla?)".into()
        );
    }
    parse_response(&line)
}

/// `nictalope <split|send|read-screen|notify|list> ...`: 0 si salió bien, 1 si nictalope dijo que
/// no (o no está), 2 si los argumentos no sirven.
pub fn cli(cmd: &str, args: &[String]) -> i32 {
    let cwd = std::env::current_dir().ok();
    let mut parsed = match parse_args(cmd, args, cwd.as_deref()) {
        Ok(Some(p)) => p,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            eprintln!("nictalope {cmd}: {e}\n\n{USAGE}");
            return 2;
        }
    };
    if parsed.text_from_stdin
        && let Request::Send { text, .. } = &mut parsed.request
    {
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            eprintln!("nictalope send: falta el texto\n\n{USAGE}");
            return 2;
        }
        let mut input = String::new();
        if stdin.lock().read_to_string(&mut input).is_err() {
            eprintln!("nictalope send: no se pudo leer la entrada estándar");
            return 1;
        }
        // El salto final de `echo` no cuenta: el Enter lo decide `--enter`.
        *text = input.strip_suffix('\n').map(|s| s.strip_suffix('\r').unwrap_or(s)).unwrap_or(&input).to_string();
    }
    let result = match request(&parsed.request) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("nictalope {cmd}: {e}");
            return 1;
        }
    };
    match &parsed.request {
        Request::Split { .. } if parsed.json => println!("{result}"),
        Request::Split { .. } => println!("{}", result["id"]),
        Request::ReadScreen { .. } => println!("{}", result["text"].as_str().unwrap_or("")),
        Request::List if parsed.json => {
            println!("{}", serde_json::to_string_pretty(&result["panes"]).unwrap_or_default())
        }
        Request::List => print!("{}", format_list(&result["panes"])),
        Request::Send { .. } | Request::Notify { .. } => {}
    }
    0
}

/// La tabla de `nictalope list` (sin `--json`). `*` marca el panel que corre el comando.
pub fn format_list(panes: &Value) -> String {
    let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned());
    let mut rows = vec![["ID".to_string(), "TAB".into(), "AGENTE".into(), "ESTADO".into(), "CARPETA".into(), "TÍTULO".into()]];
    for p in panes.as_array().into_iter().flatten() {
        let mark = if p["caller"].as_bool() == Some(true) { "*" } else { "" };
        let mut cwd = p["cwd"].as_str().unwrap_or("").to_string();
        if let Some(h) = home.as_deref().filter(|h| !h.is_empty() && cwd.starts_with(*h)) {
            cwd = format!("~{}", &cwd[h.len()..]);
        }
        // Un panel sin título muestra su carpeta: no hace falta repetirla.
        let title = p["title"].as_str().filter(|t| *t != cwd && Some(*t) != p["cwd"].as_str()).unwrap_or("").to_string();
        rows.push([
            format!("{mark}{}", p["id"]),
            p["tab"].to_string(),
            p["agent"].as_str().unwrap_or("-").to_string(),
            p["status"].as_str().unwrap_or("").to_string(),
            cwd,
            title,
        ]);
    }
    // Sin ningún título, la columna sobra (y su encabezado no empuja la línea).
    if rows[1..].iter().all(|r| r[5].is_empty()) {
        rows[0][5].clear();
    }
    let mut widths = [0usize; 6];
    for r in &rows {
        for (w, c) in widths.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    let mut out = String::new();
    for r in &rows {
        let mut line = String::new();
        for (i, c) in r.iter().enumerate() {
            if i + 1 == r.len() {
                line.push_str(c);
            } else {
                line.push_str(c);
                line.push_str(&" ".repeat(widths[i] - c.chars().count() + 2));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    fn parse(cmd: &str, a: &[&str]) -> Parsed {
        parse_args(cmd, &args(a), Some(Path::new("/proyecto"))).unwrap().unwrap()
    }

    #[test]
    fn split_flags_and_command() {
        let p = parse("split", &["--down", "--cwd", "web", "--", "npm", "run", "dev"]);
        assert_eq!(
            p.request,
            Request::Split {
                target: None,
                down: true,
                cwd: Some(Path::new("/proyecto").join("web")),
                command: Some("npm run dev".into()),
                focus: false,
            }
        );
        // Sin --cwd abre donde estás; un solo argumento va tal cual al shell.
        let Request::Split { command, .. } = parse("split", &["claude", "--append-system-prompt", "sé breve"]).request else {
            panic!()
        };
        assert_eq!(
            command.as_deref(),
            Some(format!("claude --append-system-prompt {}", crate::mcp::shell_quote("sé breve")).as_str())
        );
        let p = parse("split", &["--", "ls -la | head"]);
        let Request::Split { cwd, command, down, .. } = p.request else { panic!() };
        assert_eq!(cwd.as_deref(), Some(Path::new("/proyecto")));
        assert_eq!(command.as_deref(), Some("ls -la | head"));
        assert!(!down);
        // Con --pane (y sin --cwd) hereda la carpeta de ese panel: la elige la app.
        let p = parse("split", &["--pane", "4", "--json", "--focus"]);
        assert!(p.json);
        assert_eq!(p.request, Request::Split { target: Some(4), down: false, cwd: None, command: None, focus: true });
    }

    #[test]
    fn send_read_notify_list() {
        let p = parse("send", &["--pane", "2", "--enter", "echo", "hola"]);
        assert_eq!(p.request, Request::Send { target: Some(2), text: "echo hola".into(), enter: true });
        assert!(!p.text_from_stdin);
        // `--` deja mandar texto que empieza con guion.
        let p = parse("send", &["--", "--version"]);
        assert_eq!(p.request, Request::Send { target: None, text: "--version".into(), enter: false });
        assert!(parse("send", &["--enter"]).text_from_stdin);
        assert_eq!(parse("read-screen", &["--lines", "50"]).request, Request::ReadScreen { target: None, lines: Some(50) });
        assert_eq!(
            parse("notify", &["Listo", "los", "tests", "pasan"]).request,
            Request::Notify { title: "Listo".into(), body: "los tests pasan".into() }
        );
        let p = parse("list", &["--json"]);
        assert!(p.json);
        assert_eq!(p.request, Request::List);
        assert_eq!(parse_args("list", &args(&["-h"]), None), Ok(None));
    }

    #[test]
    fn bad_arguments_are_explained() {
        let e = |cmd: &str, a: &[&str]| parse_args(cmd, &args(a), None).unwrap_err();
        assert!(e("send", &["--pane", "x", "hola"]).contains("--pane"));
        assert!(e("read-screen", &["--lines"]).contains("número"));
        assert!(e("read-screen", &["algo"]).contains("no lleva"));
        assert!(e("notify", &[]).contains("título"));
        assert!(e("split", &["--enter"]).contains("desconocida"));
        assert!(e("list", &["--pane", "1"]).contains("desconocida"));
        assert!(e("bailar", &[]).contains("desconocido"));
    }

    #[test]
    fn wire_format_round_trips() {
        // Lo que manda el CLI (con el token y el panel que lo corre) es lo que entiende la app.
        let req = Request::Send { target: Some(5), text: "ls".into(), enter: true };
        let mut msg = serde_json::to_value(&req).unwrap();
        assert_eq!(msg["cmd"], "send");
        msg["token"] = json!("abc");
        // El panel que pregunta es el del token (3), aunque el pedido diga otro.
        msg["pane"] = json!("5");
        let call = parse_message(&msg, 3).unwrap();
        assert_eq!(call, Call { caller: 3, request: req });
        assert_eq!(Call::from_payload(&call.to_payload()), Some(call));
        // Campos que faltan toman su valor por defecto; un comando desconocido es un error claro.
        let call = parse_message(&json!({"cmd": "read-screen"}), 2).unwrap();
        assert_eq!(call, Call { caller: 2, request: Request::ReadScreen { target: None, lines: None } });
        assert!(parse_message(&json!({"cmd": "rm-rf"}), 1).unwrap_err().starts_with("pedido inválido"));
        assert!(parse_message(&json!({"cmd": "notify"}), 1).is_err());
        assert!(parse_message(&json!({"cmd": "send", "target": "cinco"}), 1).is_err());
    }

    #[test]
    fn late_requests_are_dropped_not_run() {
        let at = 1_000_000;
        assert!(!expired(at, at));
        assert!(!expired(at, at + RUN_WITHIN.as_millis() as i64 - 1));
        assert!(expired(at, at + RUN_WITHIN.as_millis() as i64));
        // Vence antes de que el canal deje de esperar: no se ejecuta algo que el CLI dio por perdido.
        assert!(RUN_WITHIN < REPLY_WAIT);
    }

    #[test]
    fn responses() {
        assert_eq!(parse_response(&ok(json!({"id": 7}))), Ok(json!({"id": 7})));
        assert_eq!(parse_response(&format!("{}\n", err("no hay panel 9"))), Err("no hay panel 9".into()));
        assert!(parse_response("").is_err());
        assert!(parse_response("{\"hola\": 1}").is_err());
    }

    #[test]
    fn other_panes_can_be_turned_off() {
        let on = ApiConfig { read_other_panes: true, send_other_panes: true, ..ApiConfig::default() };
        let off = ApiConfig::default();
        let none = |_| false;
        assert_eq!(resolve_target(3, None, Access::Read, &off, none), Ok(3));
        assert_eq!(resolve_target(3, Some(3), Access::Send, &off, none), Ok(3));
        assert_eq!(resolve_target(3, Some(4), Access::Read, &on, none), Ok(4));
        assert!(resolve_target(3, Some(4), Access::Read, &off, none).unwrap_err().contains("read_other_panes"));
        assert!(resolve_target(3, Some(4), Access::Send, &off, none).unwrap_err().contains("send_other_panes"));
        assert_eq!(resolve_target(3, Some(4), Access::Other, &off, none), Ok(4));
        // Un panel que abrió el mismo que pregunta (`nictalope split`) cuenta como suyo.
        let mine = |id| id == 4;
        assert_eq!(resolve_target(3, Some(4), Access::Send, &off, mine), Ok(4));
        assert_eq!(resolve_target(3, Some(4), Access::Read, &off, mine), Ok(4));
        assert!(resolve_target(3, Some(5), Access::Send, &off, mine).is_err());
    }

    #[test]
    fn template_matches_defaults() {
        let cfg: crate::config::Config = toml::from_str(crate::config::TEMPLATE).unwrap();
        let d = ApiConfig::default();
        assert_eq!(
            (cfg.api.enabled, cfg.api.read_other_panes, cfg.api.send_other_panes),
            (d.enabled, d.read_other_panes, d.send_other_panes)
        );
        // De fábrica, ni leer ni escribir en otros paneles.
        assert!(d.enabled && !d.read_other_panes && !d.send_other_panes);
        let on: crate::config::Config = toml::from_str("[api]\nsend_other_panes = true").unwrap();
        assert!(on.api.enabled && !on.api.read_other_panes && on.api.send_other_panes);
    }

    fn term_with(cols: usize, rows: usize, text: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(cols, rows), VoidListener);
        let mut parser: Processor<StdSyncHandler> = Processor::new();
        parser.advance(&mut term, text.as_bytes());
        term
    }

    #[test]
    fn screen_and_history() {
        let term = term_with(20, 3, "uno\r\ndos\r\ntres\r\ncuatro   \r\n");
        // La pantalla (3 filas): sin espacios ni filas vacías al final.
        assert_eq!(screen_text(&term, None), "tres\ncuatro");
        // Con historial: las últimas N líneas.
        assert_eq!(screen_text(&term, Some(3)), "dos\ntres\ncuatro");
        assert_eq!(screen_text(&term, Some(100)), "uno\ndos\ntres\ncuatro");
        // Los caracteres anchos no dejan huecos.
        let term = term_with(20, 2, "日本 ok");
        assert_eq!(screen_text(&term, None), "日本 ok");
    }

    #[test]
    fn list_table() {
        let panes = json!([
            {"id": 1, "tab": 1, "agent": "claude", "status": "working", "cwd": "/srv/app", "title": "Refactor", "caller": true},
            {"id": 12, "tab": 2, "agent": null, "status": "idle", "cwd": "/tmp", "title": "zsh", "caller": false},
            {"id": 13, "tab": 2, "agent": null, "status": "idle", "cwd": "/tmp", "title": "/tmp", "caller": false},
        ]);
        let out = format_list(&panes);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].starts_with("ID  TAB  AGENTE"));
        assert!(lines[1].starts_with("*1  1    claude  working"));
        assert!(lines[2].starts_with("12  2    -       idle"));
        assert!(lines[2].ends_with("zsh"));
        assert!(lines[3].ends_with("/tmp"), "sin repetir la carpeta como título: {}", lines[3]);
        let only_dirs = format_list(&json!([{"id": 1, "tab": 1, "status": "idle", "cwd": "/tmp", "title": "/tmp"}]));
        assert!(only_dirs.lines().next().unwrap().ends_with("CARPETA"), "{only_dirs}");
    }
}
