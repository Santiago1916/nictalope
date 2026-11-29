//! Los pedidos de permiso de agy (Antigravity CLI) en la bandeja «Te necesitan».
//!
//! Los hooks de agy no sirven para esto: `PreToolUse` corre antes de **cada** herramienta (también
//! `view_file`) y tiene que decidir (`allow`, `deny`, `ask`, `force_ask`); no hay un «que decida tu
//! política de siempre» (una decisión vacía bloquea la herramienta), así que el hook no sabe cuándo
//! agy va a preguntar. Lo que sí avisa justo eso es el estado de terminal por **OSC 7501**, que agy
//! emite desde la 1.4 (con `AGY_CLI_OSC7501=on`, porque nictalope no contesta su consulta):
//!
//! ```text
//! ESC ] 7501 ; state=blocked:kind=permission:app=antigravity:msg=<base64 "Approve Bash: wc -c README.md"> BEL
//! ESC ] 7501 ; state=working:app=antigravity BEL
//! ```
//!
//! nictalope lee esas secuencias de la salida cruda del PTY (antes de que lleguen a alacritty, que
//! las ignora), pone el pedido en la bandeja y, al responder, elige la opción en el propio prompt de
//! agy con su número (`1. Yes, run command` … `4. No, cancel`). Si el prompt ya no está en pantalla
//! no se manda nada: queda para responder en la TUI.

use std::sync::Mutex;

use eframe::egui;

use crate::layout::PaneId;

/// Variable con la que agy emite OSC 7501 sin esperar la respuesta a su consulta.
pub const ENV_VAR: &str = "AGY_CLI_OSC7501";

/// Un aviso de estado de agy (`state=…:kind=…:app=…:msg=…`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    /// `working`, `idle`, `done`, `failed` o `blocked`.
    pub state: String,
    /// Solo en `blocked`: `permission`, `question`, `auth`…
    pub kind: Option<String>,
    pub app: Option<String>,
    /// Detalle ya decodificado (p. ej. «Approve Bash: wc -c README.md»).
    pub msg: Option<String>,
}

impl Report {
    /// ¿Está esperando que apruebes una herramienta? La confianza en la carpeta («Trust this
    /// folder?») también llega como `permission`, pero esa se responde en la TUI.
    pub fn asks_permission(&self) -> bool {
        self.state == "blocked"
            && self.kind.as_deref() == Some("permission")
            && !self.msg.as_deref().is_some_and(|m| m.starts_with("Trust "))
    }
}

/// `state=blocked:kind=permission:app=antigravity:msg=QXBw…` → [`Report`].
pub fn parse(payload: &str) -> Option<Report> {
    let mut r = Report::default();
    for field in payload.split(':') {
        let Some((k, v)) = field.split_once('=') else { continue };
        match k {
            "state" => r.state = v.to_string(),
            "kind" => r.kind = Some(v.to_string()),
            "app" => r.app = Some(v.to_string()),
            "msg" => r.msg = base64(v).and_then(|b| String::from_utf8(b).ok()).filter(|m| !m.trim().is_empty()),
            _ => {}
        }
    }
    (!r.state.is_empty()).then_some(r)
}

/// Base64 estándar (con o sin `=`); `None` si trae otra cosa.
fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

const START: &[u8] = b"\x1b]7501;";
/// Una secuencia más larga que esto no es nuestra (o se cortó): se descarta.
const MAX_LEN: usize = 8192;

/// Encuentra las secuencias OSC 7501 en la salida, aunque lleguen partidas entre lecturas.
#[derive(Default)]
pub struct Scanner {
    pending: Vec<u8>,
}

impl Scanner {
    /// Los cuerpos de las secuencias completas que trae `bytes` (lo que va entre `7501;` y el BEL).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut found = Vec::new();
        if self.pending.is_empty() && !bytes.contains(&0x1b) {
            return found;
        }
        let mut data = std::mem::take(&mut self.pending);
        data.extend_from_slice(bytes);
        let mut i = 0;
        while let Some(pos) = find(&data[i..], START).map(|p| p + i) {
            let body = pos + START.len();
            let end = data[body..].iter().position(|&b| b == 0x07 || b == 0x1b).map(|p| p + body);
            match end {
                // `ESC \` (ST) o BEL cierran la secuencia; un ESC suelto al final puede ser la mitad del ST.
                Some(e) if data[e] == 0x07 || data.get(e + 1) == Some(&b'\\') => {
                    found.push(String::from_utf8_lossy(&data[body..e]).into_owned());
                    i = if data[e] == 0x07 { e + 1 } else { e + 2 };
                }
                Some(e) if e + 1 < data.len() => i = e,
                _ => {
                    if data.len() - pos <= MAX_LEN {
                        self.pending = data[pos..].to_vec();
                    }
                    return found;
                }
            }
        }
        // El final puede ser el comienzo de una secuencia (`ESC ] 75`…).
        let tail = &data[i..];
        if let Some(k) = (1..START.len()).rev().find(|&k| tail.ends_with(&START[..k])) {
            self.pending = START[..k].to_vec();
        }
        found
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Avisos de todos los paneles, esperando a que la app los lea (los escribe el hilo de cada PTY).
static QUEUE: Mutex<Vec<(PaneId, Report)>> = Mutex::new(Vec::new());

pub fn drain() -> Vec<(PaneId, Report)> {
    QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Lo que se engancha al lector del PTY de un panel (ver `record::RecPty`).
pub struct Watch {
    pane: PaneId,
    scanner: Scanner,
    ctx: egui::Context,
}

impl Watch {
    pub fn new(pane: PaneId, ctx: egui::Context) -> Self {
        Self { pane, scanner: Scanner::default(), ctx }
    }

    pub fn output(&mut self, bytes: &[u8]) {
        let found = self.scanner.feed(bytes);
        if found.is_empty() {
            return;
        }
        // NICTALOPE_AGY_OSC_LOG=<archivo>: deja constancia de cada aviso (para probar a mano).
        if let Some(path) = std::env::var_os("NICTALOPE_AGY_OSC_LOG")
            && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
        {
            use std::io::Write;
            for p in &found {
                let _ = writeln!(f, "{} {p}", self.pane);
            }
        }
        let reports: Vec<Report> = found.iter().filter_map(|p| parse(p)).collect();
        if let Ok(mut q) = QUEUE.lock() {
            q.extend(reports.into_iter().map(|r| (self.pane, r)));
        }
        self.ctx.request_repaint();
    }
}

/// Una opción del prompt de permiso de agy: la tecla que la elige y su texto.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub key: char,
    pub label: String,
}

/// La opción numerada de una línea (`> 1. Yes, run command`, `  4. No, cancel`).
fn choice(line: &str) -> Option<Choice> {
    let s = line.trim_start().trim_start_matches(['>', '❯', '›', '▸']).trim_start();
    let mut chars = s.chars();
    let key = chars.next().filter(|c| ('1'..='9').contains(c))?;
    let label = chars.as_str().strip_prefix(". ")?.trim();
    (!label.is_empty()).then(|| Choice { key, label: label.to_string() })
}

/// Las opciones del prompt de permiso visible: el último bloque de líneas numeradas (desde abajo)
/// que tenga un «Yes». Vacío si no hay prompt en pantalla.
pub fn choices(screen: &[String]) -> Vec<Choice> {
    let mut block: Vec<Choice> = Vec::new();
    for line in screen.iter().rev() {
        match choice(line) {
            Some(c) => block.push(c),
            None if !block.is_empty() => {
                if block.iter().any(|c| c.label.starts_with("Yes")) {
                    break;
                }
                block.clear();
            }
            None => {}
        }
    }
    block.reverse();
    if block.iter().any(|c| c.label.starts_with("Yes")) { block } else { Vec::new() }
}

/// La tecla para la decisión de la bandeja (`allow`, `session` o `deny`). `None` si el prompt no
/// tiene esa opción (entonces no se manda nada y se responde en la TUI).
pub fn key_for(decision: &str, choices: &[Choice]) -> Option<char> {
    let yes = || choices.iter().find(|c| c.label.starts_with("Yes"));
    let pick = match decision {
        "allow" => yes(),
        "session" => choices
            .iter()
            .find(|c| {
                let l = c.label.to_lowercase();
                l.starts_with("yes") && (l.contains("this conversation") || l.contains("this session"))
            })
            .or_else(yes),
        _ => choices.iter().find(|c| c.label.starts_with("No")),
    };
    pick.map(|c| c.key)
}

/// Herramienta y resumen para la tarjeta: del detalle del aviso («Approve Bash: wc -c README.md») o,
/// si agy lo manda sin detalle (`AGY_CLI_OSC7501_MESSAGES=brief`), de la pantalla.
pub fn describe(msg: Option<&str>, screen: &[String]) -> (String, String) {
    if let Some(m) = msg.map(str::trim) {
        let m = m.strip_prefix("Approve ").unwrap_or(m);
        return match m.split_once(": ") {
            Some((tool, what)) if !tool.is_empty() && tool.len() <= 32 => (tool.to_string(), what.trim().to_string()),
            _ => ("agy".to_string(), m.to_string()),
        };
    }
    let what = screen
        .iter()
        .position(|l| l.trim().starts_with("Requesting permission for"))
        .and_then(|i| screen.get(i + 1))
        .map(|l| l.trim().to_string())
        .unwrap_or_default();
    ("agy".to_string(), what)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Secuencias reales de agy 1.5.20 (capturadas del PTY).
    const PERMISSION: &[u8] =
        b"\x1b]7501;state=blocked:kind=permission:app=antigravity:msg=QXBwcm92ZSBCYXNoOiB3YyAtYyBSRUFETUUubWQ=\x07";
    const WORKING: &[u8] = b"\x1b]7501;state=working:app=antigravity\x07";

    #[test]
    fn parses_agy_reports() {
        let body = "state=blocked:kind=permission:app=antigravity:msg=QXBwcm92ZSBCYXNoOiB3YyAtYyBSRUFETUUubWQ=";
        let r = parse(body).unwrap();
        assert!(r.asks_permission());
        assert_eq!(r.msg.as_deref(), Some("Approve Bash: wc -c README.md"));
        assert_eq!(r.app.as_deref(), Some("antigravity"));
        let trust = parse("state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/").unwrap();
        assert_eq!(trust.msg.as_deref(), Some("Trust this folder?"));
        assert!(!trust.asks_permission());
        let idle = parse("state=idle:app=antigravity").unwrap();
        assert!(!idle.asks_permission());
        assert_eq!(idle.msg, None);
        assert!(parse("garbage").is_none());
        assert_eq!(base64("aG9sYQ").unwrap(), b"hola");
        assert!(base64("no es base64!").is_none());
    }

    #[test]
    fn finds_sequences_even_when_split() {
        let mut s = Scanner::default();
        let mut stream = b"texto\x1b[1mnegrita".to_vec();
        stream.extend_from_slice(PERMISSION);
        stream.extend_from_slice(b"\x1b[H prompt ");
        stream.extend_from_slice(WORKING);
        // Todas las formas de partirlo dan lo mismo.
        for cut in 0..stream.len() {
            let mut got = s.feed(&stream[..cut]);
            got.extend(s.feed(&stream[cut..]));
            assert_eq!(got.len(), 2, "corte en {cut}");
            assert!(got[0].starts_with("state=blocked:kind=permission"));
            assert_eq!(got[1], "state=working:app=antigravity");
            assert!(s.pending.is_empty(), "corte en {cut}");
        }
        // Con ST (`ESC \`) en vez de BEL, y sin secuencias: nada.
        assert_eq!(s.feed(b"\x1b]7501;state=done\x1b\\"), vec!["state=done".to_string()]);
        assert!(s.feed(b"\x1b]0;titulo\x07 hola").is_empty());
        assert!(s.feed(b"sin escapes").is_empty());
    }

    #[test]
    fn drops_runaway_sequences() {
        let mut s = Scanner::default();
        assert!(s.feed(b"\x1b]7501;").is_empty());
        assert!(s.feed(&vec![b'a'; MAX_LEN * 2]).is_empty());
        assert!(s.pending.is_empty());
        assert_eq!(s.feed(WORKING), vec!["state=working:app=antigravity".to_string()]);
    }

    /// La pantalla del prompt de agy 1.5.20 para un comando.
    fn prompt_screen() -> Vec<String> {
        [
            "> Haz algo:",
            "  1. una lista del modelo",
            "  2. que no es el prompt",
            "Requesting permission for:",
            "   wc -c README.md",
            "",
            "Run this command?",
            "> 1. Yes, run command",
            "  2. Yes, and always allow in this conversation for commands that start with 'wc'",
            "  3. Yes, and always allow for commands that start with 'wc' (Persist to settings.json)",
            "  4. No, cancel",
            "",
            "  ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command",
            "esc to cancel",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn picks_the_option_of_each_decision() {
        let c = choices(&prompt_screen());
        assert_eq!(c.len(), 4);
        assert_eq!(key_for("allow", &c), Some('1'));
        assert_eq!(key_for("session", &c), Some('2'));
        assert_eq!(key_for("deny", &c), Some('4'));
        // Sin «en esta conversación», la sesión es un permitir; sin «No», no se manda nada.
        let only = vec![Choice { key: '1', label: "Yes".into() }];
        assert_eq!(key_for("session", &only), Some('1'));
        assert_eq!(key_for("deny", &only), None);
        // Sin prompt en pantalla (ya se respondió en la TUI): nada.
        let gone: Vec<String> = prompt_screen()[..3].to_vec();
        assert!(choices(&gone).is_empty());
        assert_eq!(key_for("allow", &choices(&gone)), None);
    }

    #[test]
    fn describes_the_request() {
        assert_eq!(describe(Some("Approve Bash: wc -c README.md"), &[]), ("Bash".into(), "wc -c README.md".into()));
        assert_eq!(describe(Some("Trust this folder?"), &[]), ("agy".into(), "Trust this folder?".into()));
        assert_eq!(describe(None, &prompt_screen()), ("agy".into(), "wc -c README.md".into()));
    }
}
