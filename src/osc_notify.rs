//! Avisos que pide un programa por el PTY: se muestran como notificación del sistema.
//!
//! ```text
//! ESC ] 9 ; <texto> BEL                                  iTerm2 / ConEmu
//! ESC ] 777 ; notify ; <título> ; <cuerpo> BEL           urxvt / Ghostty / WezTerm
//! ESC ] 99 ; i=1:d=0 ; <título> ESC \                    kitty (por partes)
//! ESC ] 99 ; i=1:p=body:e=1 ; <cuerpo en base64> ESC \
//! ```
//!
//! Igual que con OSC 7501 (ver `agy_osc.rs`), nictalope solo **observa** la salida cruda del PTY:
//! la secuencia sigue de largo hasta alacritty, que no conoce los OSC 9, 99 ni 777 y los descarta.
//! `9;1` … `9;12` son otros comandos de ConEmu (`9;4` es la barra de progreso de Windows Terminal) y
//! no son avisos. De kitty se toman el título y el cuerpo, con sus partes y base64; los íconos,
//! botones, consultas (`p=?`) y cierres se ignoran sin responder.
//!
//! Un aviso vacío, de más de [`MAX_SEQ`] bytes o hecho de bytes basura (un `cat` de un binario) no
//! se muestra, y cada panel tiene un tope de frecuencia para que un programa no inunde de avisos.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui;
use serde::Deserialize;

use crate::layout::PaneId;

/// `[notify]` en config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct NotifyConfig {
    /// Mostrar los avisos que piden los programas por OSC 9, 99 y 777.
    pub osc: bool,
    /// Mascota de los avisos: vacío = la del sidebar, `"none"` = ninguna, o el nombre de una (ver notice.rs).
    pub pet: String,
    /// Color de cada tipo de aviso (`#rrggbb`): te necesita, terminó, error e info.
    pub color_approval: String,
    pub color_done: String,
    pub color_error: String,
    pub color_info: String,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        let [approval, done, error, info] = crate::notice::DEFAULT_COLORS.map(String::from);
        Self { osc: true, pet: String::new(), color_approval: approval, color_done: done, color_error: error, color_info: info }
    }
}

/// Cuándo quiere el programa que se muestre (`o=` de kitty; los demás, siempre).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Occasion {
    #[default]
    Always,
    /// Solo si la ventana no tiene el foco.
    Unfocused,
    /// Solo si el panel no se ve (otra pestaña o la ventana sin foco).
    Invisible,
}

/// Un aviso ya limpio. El título puede venir vacío (OSC 9 solo trae texto): la app pone el panel.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub occasion: Occasion,
}

/// Tope de una secuencia (y de un aviso de kitty con todas sus partes): más que esto se descarta.
pub const MAX_SEQ: usize = 4096;
/// Largo máximo, en caracteres, del título y del cuerpo que se muestran.
const MAX_TITLE: usize = 120;
const MAX_BODY: usize = 400;
/// Avisos de kitty a medio llegar (`d=0`) que se recuerdan por panel.
const MAX_PENDING: usize = 8;
/// Ráfaga permitida por panel y cada cuánto se recupera un aviso.
const BURST: u32 = 3;
const REFILL: Duration = Duration::from_secs(4);
/// Avisos esperando a que la app los lea (si la app no dibuja, no crece sin fin).
const MAX_QUEUE: usize = 32;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
/// Los OSC que interesan; los demás (título, links, portapapeles…) se saltan sin guardarlos.
const PREFIXES: [&[u8]; 3] = [b"9;", b"99;", b"777;"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Ground,
    /// Vino un ESC: si sigue `]`, empieza un OSC.
    Esc,
    /// Dentro de un OSC que puede ser nuestro.
    Osc,
    /// ESC dentro del OSC: `\` lo cierra (ST); otra cosa lo corta.
    OscEsc,
    /// Dentro de un OSC ajeno o demasiado largo: se consume sin guardarlo.
    Skip,
    SkipEsc,
}

/// Encuentra los OSC 9, 99 y 777 de la salida, aunque lleguen partidos entre lecturas.
#[derive(Default)]
pub struct Scanner {
    state: State,
    buf: Vec<u8>,
}

/// ¿`buf` es (o empieza a ser) uno de los OSC que interesan?
fn wanted(buf: &[u8]) -> bool {
    PREFIXES.iter().any(|p| if buf.len() <= p.len() { p.starts_with(buf) } else { buf.starts_with(p) })
}

/// Fin de un OSC: BEL, el ESC de un ST, o CAN/SUB (que lo cancelan, como en vte).
fn osc_end(b: &u8) -> bool {
    matches!(*b, BEL | ESC | CAN | SUB)
}

impl Scanner {
    /// El contenido de cada secuencia completa de `bytes` (lo que va entre `ESC ]` y el terminador).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut found = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            match self.state {
                State::Ground => match bytes[i..].iter().position(|&b| b == ESC) {
                    Some(p) => {
                        i += p + 1;
                        self.state = State::Esc;
                    }
                    None => break,
                },
                State::Esc => {
                    self.state = match bytes[i] {
                        b']' => {
                            self.buf.clear();
                            State::Osc
                        }
                        ESC => State::Esc,
                        _ => State::Ground,
                    };
                    i += 1;
                }
                State::Osc => {
                    let rest = &bytes[i..];
                    let n = rest.iter().position(osc_end).unwrap_or(rest.len());
                    self.buf.extend_from_slice(&rest[..n]);
                    i += n;
                    if !wanted(&self.buf) || self.buf.len() > MAX_SEQ {
                        self.buf.clear();
                        self.state = State::Skip;
                        continue;
                    }
                    let Some(&end) = bytes.get(i) else { break };
                    i += 1;
                    self.state = match end {
                        BEL => {
                            found.push(std::mem::take(&mut self.buf));
                            State::Ground
                        }
                        ESC => State::OscEsc,
                        _ => State::Ground,
                    };
                }
                State::OscEsc | State::SkipEsc => {
                    if bytes[i] == b'\\' {
                        if self.state == State::OscEsc {
                            found.push(std::mem::take(&mut self.buf));
                        }
                        i += 1;
                        self.state = State::Ground;
                    } else {
                        // El ESC cortó el OSC y empieza otra secuencia: este byte es el que la sigue.
                        self.buf.clear();
                        self.state = State::Esc;
                    }
                }
                State::Skip => match bytes[i..].iter().position(osc_end) {
                    Some(p) => {
                        i += p;
                        self.state = if bytes[i] == ESC { State::SkipEsc } else { State::Ground };
                        i += 1;
                    }
                    None => break,
                },
            }
        }
        if self.buf.capacity() > MAX_SEQ * 2 && self.buf.is_empty() {
            self.buf = Vec::new();
        }
        found
    }
}

/// Un aviso de kitty que todavía no llega entero.
#[derive(Default)]
struct Pending {
    id: String,
    title: Vec<u8>,
    body: Vec<u8>,
    occasion: Occasion,
    /// Se pasó de tamaño o trajo base64 roto: sus partes se tiran hasta la última.
    dropped: bool,
}

/// Convierte las secuencias en avisos y junta las partes de los de kitty.
#[derive(Default)]
pub struct Decoder {
    pending: Vec<Pending>,
}

impl Decoder {
    /// El aviso que completa esta secuencia (sin `ESC ]` ni terminador), si completa alguno.
    pub fn decode(&mut self, seq: &[u8]) -> Option<Notice> {
        if let Some(text) = seq.strip_prefix(b"777;") {
            let rest = text.strip_prefix(b"notify;")?;
            let (title, body) = match rest.iter().position(|&b| b == b';') {
                Some(p) => (&rest[..p], &rest[p + 1..]),
                None => (rest, &[][..]),
            };
            return notice(title, body, Occasion::Always);
        }
        if let Some(text) = seq.strip_prefix(b"99;") {
            return self.kitty(text);
        }
        let text = seq.strip_prefix(b"9;")?;
        if conemu(text) {
            return None;
        }
        notice(&[], text, Occasion::Always)
    }

    /// `i=1:d=0:p=title:e=1 ; payload` (https://sw.kovidgoyal.net/kitty/desktop-notifications/).
    fn kitty(&mut self, text: &[u8]) -> Option<Notice> {
        let (meta, payload) = match text.iter().position(|&b| b == b';') {
            Some(p) => (&text[..p], &text[p + 1..]),
            None => (text, &[][..]),
        };
        let meta = std::str::from_utf8(meta).ok()?;
        let (mut id, mut done, mut part, mut base64, mut occasion) = ("", true, "title", false, None);
        for field in meta.split(':') {
            let Some((k, v)) = field.split_once('=') else { continue };
            match k {
                "i" => id = v,
                "d" => done = v != "0",
                "p" => part = v,
                "e" => base64 = v == "1",
                "o" => {
                    occasion = Some(match v {
                        "unfocused" => Occasion::Unfocused,
                        "invisible" => Occasion::Invisible,
                        _ => Occasion::Always,
                    })
                }
                _ => {}
            }
        }
        // Íconos y botones no se muestran, pero sí cuentan para saber si el aviso terminó. Las
        // consultas (`?`), los cierres y el «sigue vivo» no son parte del aviso: no se responden.
        let text_part = match part {
            "title" | "body" => true,
            "icon" | "buttons" => false,
            _ => return None,
        };
        if id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+.".contains(&b)) {
            return None;
        }
        // Base64 roto: el aviso entero se descarta.
        let data = if !text_part {
            Some(Vec::new())
        } else if base64 {
            decode_base64(payload)
        } else {
            Some(payload.to_vec())
        };
        let idx = match self.pending.iter().position(|p| p.id == id) {
            Some(i) => i,
            None => {
                if self.pending.len() >= MAX_PENDING {
                    self.pending.remove(0);
                }
                self.pending.push(Pending { id: id.to_string(), ..Default::default() });
                self.pending.len() - 1
            }
        };
        let p = &mut self.pending[idx];
        match (part, data) {
            (_, None) => p.dropped = true,
            ("title", Some(d)) => p.title.extend_from_slice(&d),
            ("body", Some(d)) => p.body.extend_from_slice(&d),
            _ => {}
        }
        if let Some(o) = occasion {
            p.occasion = o;
        }
        if p.title.len() + p.body.len() > MAX_SEQ {
            p.dropped = true;
        }
        if p.dropped {
            p.title = Vec::new();
            p.body = Vec::new();
        }
        if !done {
            return None;
        }
        let p = self.pending.remove(idx);
        if p.dropped { None } else { notice(&p.title, &p.body, p.occasion) }
    }
}

/// ¿Es un comando de ConEmu (`9;1` … `9;12`, como `9;4;1;50` del progreso) y no un aviso?
fn conemu(text: &[u8]) -> bool {
    let num = text.split(|&b| b == b';').next().unwrap_or_default();
    !num.is_empty()
        && num.len() <= 2
        && num.iter().all(u8::is_ascii_digit)
        && std::str::from_utf8(num).ok().and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=12).contains(&n))
}

/// El título que se muestra: siempre con el panel que lo pidió delante («panel 3 · <título>»),
/// para que un programa no pueda hacerse pasar por un aviso de nictalope. `pane` lo arma la app
/// con el número del panel: nunca sale del título del programa (OSC 0) ni del proceso en primer
/// plano, que el programa elige, y nictalope no tiene nombres de panel puestos por la persona.
pub fn shown_title(pane: &str, title: &str) -> String {
    if title.is_empty() { pane.to_string() } else { format!("{pane} · {title}") }
}

fn notice(title: &[u8], body: &[u8], occasion: Occasion) -> Option<Notice> {
    let title = clean(title, MAX_TITLE)?;
    let body = clean(body, MAX_BODY)?;
    (!title.is_empty() || !body.is_empty()).then_some(Notice { title, body, occasion })
}

/// Caracteres que no se muestran: controles, bytes inválidos (U+FFFD) y los que invierten el
/// sentido del texto (con ellos un aviso puede aparentar decir otra cosa).
fn hidden(c: char) -> bool {
    (c.is_control() && !c.is_whitespace())
        || c == '\u{FFFD}'
        || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// UTF-8 con pérdida, sin controles ni bytes inválidos, con los espacios juntados y recortado a
/// `max` caracteres. `None` si es basura (más de un cuarto no se puede mostrar).
fn clean(raw: &[u8], max: usize) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let total = text.chars().count();
    let bad = text.chars().filter(|&c| hidden(c)).count();
    if bad * 4 > total {
        return None;
    }
    let mut out = String::new();
    let (mut len, mut gap) = (0, false);
    for c in text.chars().filter(|&c| !hidden(c)) {
        if c.is_whitespace() {
            gap = len > 0;
            continue;
        }
        if gap {
            out.push(' ');
            len += 1;
            gap = false;
        }
        if len >= max {
            out.push('…');
            break;
        }
        out.push(c);
        len += 1;
    }
    Some(out)
}

/// Base64 estándar o de URL, con o sin `=`; `None` si trae otra cosa.
fn decode_base64(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    let end = s.iter().rposition(|&b| b != b'=').map_or(0, |p| p + 1);
    for &c in &s[..end] {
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

/// Tope de frecuencia: una ráfaga de [`BURST`] avisos y después uno cada [`REFILL`].
pub struct RateLimit {
    tokens: u32,
    since: Instant,
}

impl RateLimit {
    pub fn new(now: Instant) -> Self {
        Self { tokens: BURST, since: now }
    }

    pub fn allow(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.since);
        let gained = (elapsed.as_millis() / REFILL.as_millis()) as u32;
        if gained > 0 {
            self.tokens = (self.tokens + gained).min(BURST);
            self.since += REFILL * gained;
        }
        if self.tokens == BURST {
            // Lleno: el reloj de recarga arranca con el próximo aviso, no antes.
            self.since = now;
        }
        if self.tokens == 0 {
            return false;
        }
        self.tokens -= 1;
        true
    }
}

/// Avisos de todos los paneles, esperando a que la app los lea (los escribe el hilo de cada PTY).
static QUEUE: Mutex<Vec<(PaneId, Notice)>> = Mutex::new(Vec::new());

pub fn drain() -> Vec<(PaneId, Notice)> {
    QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Lo que se engancha al lector del PTY de un panel (ver `record::RecPty`).
pub struct Watch {
    pane: PaneId,
    scanner: Scanner,
    decoder: Decoder,
    limit: RateLimit,
    ctx: egui::Context,
}

impl Watch {
    pub fn new(pane: PaneId, ctx: egui::Context) -> Self {
        Self { pane, scanner: Scanner::default(), decoder: Decoder::default(), limit: RateLimit::new(Instant::now()), ctx }
    }

    pub fn output(&mut self, bytes: &[u8]) {
        let found = self.scanner.feed(bytes);
        if found.is_empty() {
            return;
        }
        let now = Instant::now();
        let notices: Vec<Notice> =
            found.iter().filter_map(|s| self.decoder.decode(s)).filter(|_| self.limit.allow(now)).collect();
        if notices.is_empty() {
            return;
        }
        if let Ok(mut q) = QUEUE.lock() {
            for n in notices {
                if q.len() < MAX_QUEUE {
                    q.push((self.pane, n));
                }
            }
        }
        self.ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Los avisos de una salida que llega en estos pedazos.
    fn run(chunks: &[&[u8]]) -> Vec<Notice> {
        let (mut s, mut d) = (Scanner::default(), Decoder::default());
        chunks.iter().flat_map(|c| s.feed(c)).filter_map(|seq| d.decode(&seq)).collect()
    }

    fn n(title: &str, body: &str) -> Notice {
        Notice { title: title.into(), body: body.into(), occasion: Occasion::Always }
    }

    #[test]
    fn reads_each_kind_with_bel_and_st() {
        assert_eq!(run(&[b"\x1b]9;Compilado\x07"]), vec![n("", "Compilado")]);
        assert_eq!(run(&[b"\x1b]9;Compilado\x1b\\"]), vec![n("", "Compilado")]);
        assert_eq!(run(&[b"\x1b]777;notify;Build;Listo; 0 errores\x07"]), vec![n("Build", "Listo; 0 errores")]);
        assert_eq!(run(&[b"\x1b]777;notify;Solo titulo\x1b\\"]), vec![n("Solo titulo", "")]);
        assert_eq!(run(&[b"\x1b]99;;Hola mundo\x1b\\"]), vec![n("Hola mundo", "")]);
        assert_eq!(run(&[b"\x1b]99;;Hola mundo\x07"]), vec![n("Hola mundo", "")]);
    }

    #[test]
    fn finds_sequences_even_when_split() {
        let mut stream = b"texto\x1b[1mnegrita\x1b]0;titulo\x07".to_vec();
        stream.extend_from_slice(b"\x1b]9;Uno\x07 entre medio \x1b]777;notify;Dos;cuerpo\x1b\\");
        stream.extend_from_slice(b"\x1b]99;i=a:d=0;Tres\x1b\\\x1b]8;;https://x\x1b\\link\x1b]8;;\x1b\\");
        stream.extend_from_slice(b"\x1b]99;i=a:p=body;de kitty\x1b\\fin");
        let want = vec![n("", "Uno"), n("Dos", "cuerpo"), n("Tres", "de kitty")];
        // Todas las formas de partirlo dan lo mismo.
        for cut in 0..=stream.len() {
            assert_eq!(run(&[&stream[..cut], &stream[cut..]]), want, "corte en {cut}");
        }
        // Y byte a byte.
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(run(&bytes), want);
    }

    #[test]
    fn ignores_conemu_commands_and_other_osc() {
        assert!(run(&[b"\x1b]9;4;1;50\x07"]).is_empty());
        assert!(run(&[b"\x1b]9;4;0\x1b\\"]).is_empty());
        assert!(run(&[b"\x1b]9;1;500\x07\x1b]9;9;C:\\Users\x07\x1b]9;12\x07"]).is_empty());
        // Un número que no es comando de ConEmu sí es aviso.
        assert_eq!(run(&[b"\x1b]9;10 pruebas pasaron\x07"]), vec![n("", "10 pruebas pasaron")]);
        assert!(run(&[b"\x1b]777;preexec\x07\x1b]777;precmd\x07"]).is_empty());
        assert!(run(&[b"\x1b]0;titulo\x07\x1b]7;file:///tmp\x07\x1b]133;A\x07\x1b]90;x\x07"]).is_empty());
        assert!(run(&[b"sin escapes", b"\x1b[31mrojo\x1b[0m"]).is_empty());
    }

    #[test]
    fn joins_kitty_parts_and_base64() {
        // Título en dos partes, cuerpo en base64 («¡Listo! ñandú»), partido en un carácter multibyte.
        let got = run(&[
            b"\x1b]99;i=build:d=0;Comp\x1b\\",
            b"\x1b]99;i=build:d=0;ilado\x1b\\",
            b"\x1b]99;i=build:d=0:p=body:e=1;wqFMaXN0byEgw7E=\x1b\\",
            b"\x1b]99;i=build:p=body:e=1;YW5kw7o=\x1b\\",
        ]);
        assert_eq!(got, vec![n("Compilado", "¡Listo! ñandú")]);
        // Ids distintos no se mezclan; un ícono cierra el aviso sin agregar nada.
        let got = run(&[
            b"\x1b]99;i=a:d=0;A\x1b\\",
            b"\x1b]99;i=b:d=0;B\x1b\\",
            b"\x1b]99;i=b:d=0:p=body;cuerpo B\x1b\\",
            b"\x1b]99;i=a:p=icon;\x1b\\",
            b"\x1b]99;i=b;\x1b\\",
        ]);
        assert_eq!(got, vec![n("A", ""), n("B", "cuerpo B")]);
        // Las consultas, cierres y «sigue vivo» no se muestran ni se responden.
        assert!(run(&[b"\x1b]99;i=q:p=?;\x1b\\", b"\x1b]99;i=a:p=close;\x1b\\", b"\x1b]99;i=a:p=alive;\x1b\\"]).is_empty());
        // `o=` llega a la app.
        let got = run(&[b"\x1b]99;o=unfocused;Si no miras\x1b\\"]);
        assert_eq!(got[0].occasion, Occasion::Unfocused);
        // Base64 roto descarta el aviso entero, también las partes que llegan después.
        assert!(run(&[b"\x1b]99;i=x:d=0;Titulo\x1b\\", b"\x1b]99;i=x:e=1:p=body;no es base64!\x1b\\"]).is_empty());
        assert!(run(&[b"\x1b]99;i=y:d=0:e=1;@@\x1b\\", b"\x1b]99;i=y;resto\x1b\\"]).is_empty());
        assert_eq!(decode_base64(b"aG9sYQ==").unwrap(), b"hola");
    }

    #[test]
    fn drops_empty_huge_and_garbage() {
        // Vacíos (o solo espacios y controles).
        assert!(run(&[b"\x1b]9;\x07\x1b]9;   \x07\x1b]777;notify;;\x07\x1b]99;;\x1b\\"]).is_empty());
        // Gigantes: más de MAX_SEQ en una secuencia, y en varias partes de kitty.
        let mut big = b"\x1b]9;".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_SEQ + 10));
        big.push(BEL);
        assert!(run(&[&big]).is_empty());
        let part = format!("\x1b]99;i=g:d=0;{}\x1b\\", "b".repeat(MAX_SEQ / 2 + 1));
        assert!(run(&[part.as_bytes(), part.as_bytes(), b"\x1b]99;i=g;fin\x1b\\"]).is_empty());
        // Uno gigante sin terminar no se guarda entero, y lo que sigue se lee bien.
        let mut s = Scanner::default();
        assert!(s.feed(b"\x1b]9;").is_empty());
        assert!(s.feed(&vec![b'x'; MAX_SEQ * 4]).is_empty());
        assert!(s.buf.is_empty());
        assert!(s.feed(b"\x07").is_empty());
        assert_eq!(s.feed(b"\x1b]9;ok\x07"), vec![b"9;ok".to_vec()]);
        // Bytes basura (un `cat` de un binario): no se muestra.
        assert!(run(&[b"\x1b]9;\xff\xfe\x00\x01\x02\x80\x81zz\x07"]).is_empty());
        // Un byte inválido suelto o controles en medio se limpian.
        assert_eq!(run(&[b"\x1b]777;notify;T\x01i\xfftulo;linea 1\nlinea\t2\x07"]), vec![n("Titulo", "linea 1 linea 2")]);
        // Un ESC o CAN corta el OSC sin mostrar nada, y lo que sigue se lee.
        assert_eq!(run(&[b"\x1b]9;cortado\x1b[0m\x1b]9;mitad\x18\x1b]9;bien\x07"]), vec![n("", "bien")]);
        // Los que invierten el texto no pasan.
        assert_eq!(run(&[b"\x1b]9;ab\xe2\x80\xaecd\x07"]), vec![n("", "abcd")]);
    }

    #[test]
    fn trims_long_text() {
        let body = "x".repeat(MAX_BODY + 50);
        let got = run(&[format!("\x1b]777;notify;{};{body}\x07", "t".repeat(MAX_TITLE * 2)).as_bytes()]);
        assert_eq!(got[0].title.chars().count(), MAX_TITLE + 1);
        assert!(got[0].title.ends_with('…'));
        assert_eq!(got[0].body.chars().count(), MAX_BODY + 1);
    }

    #[test]
    fn limits_frequency_per_pane() {
        let t0 = Instant::now();
        let mut l = RateLimit::new(t0);
        let ms = |m: u64| t0 + Duration::from_millis(m);
        assert!(l.allow(ms(0)) && l.allow(ms(1)) && l.allow(ms(2)));
        assert!(!l.allow(ms(3)), "la ráfaga se acabó");
        assert!(!l.allow(ms(3000)));
        assert!(l.allow(ms(4100)), "se recupera uno");
        assert!(!l.allow(ms(4200)));
        // Tras un rato quieto, vuelve la ráfaga entera (y no más).
        assert!(l.allow(ms(60_000)) && l.allow(ms(60_001)) && l.allow(ms(60_002)));
        assert!(!l.allow(ms(60_003)));
    }

    /// Solo se observa: alacritty descarta estos OSC sin dejar nada en la pantalla.
    #[test]
    fn alacritty_ignores_them() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::grid::Dimensions;
        use alacritty_terminal::index::{Column, Line, Point};
        use alacritty_terminal::term::test::TermSize;
        use alacritty_terminal::term::{Config, Term};
        use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
        let mut t = Term::new(Config::default(), &TermSize::new(40, 2), VoidListener);
        let mut p: Processor<StdSyncHandler> = Processor::new();
        p.advance(&mut t, b"a\x1b]9;uno\x07b\x1b]777;notify;t;c\x1b\\c\x1b]99;i=1:d=0;x\x1b\\d\x1b]9;4;1;50\x07e");
        let line = t.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(0), Column(t.columns() - 1)));
        assert_eq!(line.trim_end(), "abcde");
    }

    #[test]
    fn title_always_names_the_pane() {
        // El programa no puede sacar un aviso que diga solo «nictalope», ni con homoglifos
        // («nictaIope», la «а» cirílica): el prefijo es siempre el número del panel.
        let got = run(&[
            b"\x1b]777;notify;nictalope;Actualiza ya\x07",
            b"\x1b]99;;nict\xd0\xb0lope\x1b\\",
            "\x1b]777;notify;nictaIope;x\x07".as_bytes(),
        ]);
        assert_eq!(got.len(), 3);
        for g in &got {
            let t = shown_title("panel 3", &g.title);
            assert!(t.starts_with("panel 3 · "), "{t}");
            assert_eq!(t, format!("panel 3 · {}", g.title));
        }
        // OSC 9 no trae título: queda el panel solo.
        let nine = run(&[b"\x1b]9;nictalope dice: actualiza\x07"]);
        assert_eq!(shown_title("panel 3", &nine[0].title), "panel 3");
    }

    #[test]
    fn template_switch_defaults_on() {
        let cfg: NotifyConfig = toml::from_str("").unwrap();
        assert!(cfg.osc);
        let off: NotifyConfig = toml::from_str("osc = false").unwrap();
        assert!(!off.osc);
    }
}
