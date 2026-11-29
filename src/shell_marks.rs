//! Marcas semánticas del shell (OSC 133): dónde empieza cada prompt y cada salida de comando.
//!
//! alacritty_terminal 0.26 descarta OSC 133, así que las secuencias se reconocen antes, en el
//! lector del PTY ([`Tracker`], usado por `record::RecPty`). Cada marca se **reemplaza** por algo
//! que alacritty sí guarda en la grilla: el prompt y lo que se teclea en él (de `A` a `C`) quedan
//! dentro de un link OSC 8 con la URI [`URI`]. Así la posición vive en las propias celdas y
//! sobrevive a todo lo que les pasa: el scroll del historial (también cuando se llena y se
//! descartan líneas viejas), el reflujo al cambiar el ancho y el `clear`. Los links propios no se
//! pintan ni se abren (ver `is_ours`).
//!
//! - `A` (empieza el prompt) abre el link; `C` (empieza la salida) y `D` (terminó) lo cierran.
//!   Un shell que no manda `C` (bash 3.2, sin `PS0`) lo cierra con `B` (fin del prompt), para que
//!   la salida no quede adentro; mientras el shell mande `C`, `B` no cierra nada y lo tecleado
//!   (aunque ocupe varias líneas) queda con el prompt.
//! - La salida del comando `k` son las líneas entre el último renglón marcado de su prompt y el
//!   primero del prompt siguiente ([`blocks`] y [`output_range`]).
//! - `C` y `D` también se anotan con su hora y el código de salida en [`Marks`], que la interfaz
//!   lee para avisar cuando termina un comando largo.
//!
//! Las secuencias pueden llegar partidas entre lecturas: lo que podría ser el comienzo de una
//! marca se retiene hasta saberlo (nunca más de [`MAX_PAYLOAD`] bytes). Retener un escape a medias
//! no cambia nada en pantalla: alacritty tampoco hace nada con él hasta que llega el resto.

use std::io::{self, Read};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;

/// URI de los links con que se marcan los prompts.
pub const URI: &str = "nictalope:prompt";

/// Bytes que se retienen como mucho esperando el final de una marca.
pub const MAX_PAYLOAD: usize = 1024;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const OPEN: &[u8] = b"\x1b]8;;nictalope:prompt\x07";
const CLOSE: &[u8] = b"\x1b]8;;\x07";

/// ¿Es uno de los links con que marcamos los prompts? (no se pinta ni se abre como link).
pub fn is_ours(uri: &str) -> bool {
    uri == URI
}

/// Una marca OSC 133 reconocida.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    /// `A`: empieza el prompt.
    Prompt,
    /// `B`: termina el prompt y empieza lo que se teclea.
    Input,
    /// `C`: empieza la salida del comando (con el comando, si el shell lo manda).
    Output(Option<String>),
    /// `D`: terminó el comando (con su código de salida).
    Done(Option<i32>),
}

impl Marker {
    fn parse(payload: &[u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(payload);
        let mut fields = text.split(';');
        Some(match fields.next()? {
            "A" => Self::Prompt,
            "B" => Self::Input,
            "C" => {
                // `cmdline=` va al final (puede tener `;`); `cmdline_url=` va codificado (kitty).
                let rest = text.get(2..).unwrap_or_default();
                let cmd = if let Some(i) = rest.find("cmdline=") {
                    Some(rest[i + "cmdline=".len()..].to_string())
                } else {
                    rest.split(';').find_map(|f| f.strip_prefix("cmdline_url=")).map(percent_decode)
                };
                Self::Output(cmd.map(|c| clean(&c)).filter(|c| !c.is_empty()))
            }
            "D" => Self::Done(fields.next().and_then(|f| f.trim().parse().ok())),
            _ => return None,
        })
    }

    /// Lo que recibe alacritty en lugar de la marca (`with_c`: el shell ya mandó alguna `C`).
    fn replacement(&self, with_c: bool) -> &'static [u8] {
        match self {
            Self::Prompt => OPEN,
            Self::Output(_) | Self::Done(_) => CLOSE,
            Self::Input if with_c => b"",
            Self::Input => CLOSE,
        }
    }
}

/// Sin caracteres de control y con largo acotado (el comando viene del PTY: es texto ajeno).
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect::<String>().trim().to_string()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).and_then(|c| hex(*c)), b.get(i + 2).and_then(|c| hex(*c)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    Ground,
    /// Vino un ESC.
    Esc,
    /// `ESC ]` y los primeros `n` bytes de `133;`.
    Prefix(usize),
    /// Dentro de la marca, hasta BEL o ST.
    Payload,
    /// ESC dentro de la marca: la termina (si sigue `\` es el ST).
    PayloadEsc,
}

/// Reconoce las marcas en el flujo de bytes y las reemplaza (ver el comentario del módulo).
pub struct Filter {
    st: St,
    /// Bytes retenidos de una posible marca (se sueltan tal cual si resulta no serlo).
    held: Vec<u8>,
    payload: Vec<u8>,
    /// El shell manda `C` (ver el comentario del módulo).
    with_c: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self { st: St::Ground, held: Vec::new(), payload: Vec::new(), with_c: false }
    }
}

impl Filter {
    /// No hay nada retenido: un pedazo sin ESC pasa tal cual.
    pub fn idle(&self) -> bool {
        self.st == St::Ground
    }

    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>, events: &mut Vec<Marker>) {
        let mut i = 0;
        while i < input.len() {
            if self.st == St::Ground {
                // Lo normal: todo hasta el próximo ESC pasa de una.
                match input[i..].iter().position(|&b| b == ESC) {
                    Some(n) => {
                        out.extend_from_slice(&input[i..i + n]);
                        i += n;
                    }
                    None => {
                        out.extend_from_slice(&input[i..]);
                        return;
                    }
                }
            }
            self.byte(input[i], out, events);
            i += 1;
        }
    }

    fn byte(&mut self, b: u8, out: &mut Vec<u8>, events: &mut Vec<Marker>) {
        match self.st {
            St::Ground => {
                if b == ESC {
                    self.held.push(b);
                    self.st = St::Esc;
                } else {
                    out.push(b);
                }
            }
            St::Esc if b == b']' => {
                self.held.push(b);
                self.st = St::Prefix(0);
            }
            St::Prefix(n) if b == b"133;"[n] => {
                self.held.push(b);
                self.st = if n == 3 { St::Payload } else { St::Prefix(n + 1) };
            }
            St::Esc | St::Prefix(_) => self.release(b, out, events),
            St::Payload => match b {
                BEL => self.dispatch(out, events),
                ESC => {
                    self.held.push(b);
                    self.st = St::PayloadEsc;
                }
                // CAN y SUB cortan la secuencia: que alacritty la vea entera, como siempre.
                0x18 | 0x1a => {
                    out.append(&mut self.held);
                    out.push(b);
                    self.reset();
                }
                _ if self.payload.len() >= MAX_PAYLOAD => {
                    // Demasiado larga para ser una marca: se suelta y alacritty sigue con ella.
                    out.append(&mut self.held);
                    out.push(b);
                    self.reset();
                }
                _ => {
                    self.held.push(b);
                    self.payload.push(b);
                }
            },
            St::PayloadEsc => {
                self.dispatch(out, events);
                if b != b'\\' {
                    // El ESC empezó otra secuencia.
                    self.held.push(ESC);
                    self.st = St::Esc;
                    self.byte(b, out, events);
                }
            }
        }
    }

    /// No era una marca: lo retenido sale tal cual y el byte se procesa de nuevo desde cero.
    fn release(&mut self, b: u8, out: &mut Vec<u8>, events: &mut Vec<Marker>) {
        out.append(&mut self.held);
        self.reset();
        self.byte(b, out, events);
    }

    fn dispatch(&mut self, out: &mut Vec<u8>, events: &mut Vec<Marker>) {
        if let Some(m) = Marker::parse(&self.payload) {
            self.with_c |= matches!(m, Marker::Output(_));
            out.extend_from_slice(m.replacement(self.with_c));
            events.push(m);
        }
        // Una OSC 133 desconocida (P, L...) se descarta: alacritty la ignoraría igual.
        self.reset();
    }

    fn reset(&mut self) {
        self.held.clear();
        self.payload.clear();
        self.st = St::Ground;
    }
}

/// Un comando que terminó.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub cmd: Option<String>,
    pub secs: f64,
    pub exit: Option<i32>,
}

#[derive(Default)]
struct MarksInner {
    /// Llegó al menos una marca: el shell tiene la integración.
    seen: bool,
    running: Option<(Instant, Option<String>)>,
    finished: Vec<Finished>,
}

/// Lo que se sabe de los comandos de un panel, compartido entre el hilo del PTY y la interfaz.
#[derive(Clone, Default)]
pub struct Marks(Arc<Mutex<MarksInner>>);

impl Marks {
    pub fn record(&self, m: &Marker, at: Instant) {
        let Ok(mut s) = self.0.lock() else { return };
        s.seen = true;
        match m {
            Marker::Output(cmd) => s.running = Some((at, cmd.clone())),
            Marker::Done(exit) => {
                if let Some((since, cmd)) = s.running.take() {
                    let secs = at.saturating_duration_since(since).as_secs_f64();
                    s.finished.push(Finished { cmd, secs, exit: *exit });
                    // Si nadie los lee (ventana sin repintar), no crecen sin fin.
                    let extra = s.finished.len().saturating_sub(16);
                    s.finished.drain(..extra);
                }
            }
            Marker::Prompt | Marker::Input => {}
        }
    }

    pub fn seen(&self) -> bool {
        self.0.lock().map(|s| s.seen).unwrap_or(false)
    }

    /// ¿Hay un comando corriendo? (desde cuándo).
    #[cfg(test)]
    pub fn running_since(&self) -> Option<Instant> {
        self.0.lock().ok()?.running.as_ref().map(|r| r.0)
    }

    pub fn take_finished(&self) -> Vec<Finished> {
        self.0.lock().map(|mut s| std::mem::take(&mut s.finished)).unwrap_or_default()
    }
}

/// El lado del PTY: lee, deja pasar la salida con las marcas reemplazadas y anota los comandos.
#[derive(Default)]
pub struct Tracker {
    filter: Filter,
    /// Imágenes (protocolo gráfico de kitty y sixel, ver graphics.rs): se reemplazan antes que
    /// las marcas, sobre los bytes tal como llegaron.
    pub graphics: Option<crate::graphics::Filter>,
    /// Salida de `graphics` (la entrada de las marcas).
    stage: Vec<u8>,
    /// Despierta a alacritty cuando queda salida retenida en `pending` (ver `graphics::Wake`).
    pub wake: crate::graphics::Wake,
    pub marks: Marks,
    out: Vec<u8>,
    /// Salida ya filtrada que no cupo en el búfer de alacritty (casi nunca: se lee a lo sumo un
    /// cuarto del búfer y una marca crece menos de tres veces).
    pending: Vec<u8>,
    events: Vec<Marker>,
}

impl Tracker {
    pub fn new(marks: Marks) -> Self {
        Self { marks, ..Default::default() }
    }

    /// Lee de `src` hacia `buf`. `raw` recibe los bytes tal como llegaron (para la grabación).
    pub fn read<R: Read>(&mut self, src: &mut R, buf: &mut [u8], raw: impl FnOnce(&[u8])) -> io::Result<usize> {
        self.wake.clear();
        let read = self.read_filtered(src, buf, raw);
        // Lo que no cupo se entrega en la próxima lectura: que alacritty la haga aunque el PTY no
        // traiga nada nuevo.
        if !self.pending.is_empty() {
            self.wake.ping();
        }
        read
    }

    fn read_filtered<R: Read>(&mut self, src: &mut R, buf: &mut [u8], raw: impl FnOnce(&[u8])) -> io::Result<usize> {
        if !self.pending.is_empty() {
            let k = self.pending.len().min(buf.len());
            buf[..k].copy_from_slice(&self.pending[..k]);
            self.pending.drain(..k);
            if self.pending.is_empty() && self.pending.capacity() > 64 * 1024 {
                self.pending = Vec::new();
            }
            return Ok(k);
        }
        let cap = (buf.len() / 4).max(1).min(buf.len());
        let n = src.read(&mut buf[..cap])?;
        if n == 0 {
            return Ok(0);
        }
        raw(&buf[..n]);
        let staged = match self.graphics.as_mut() {
            Some(g) if !g.idle() || buf[..n].contains(&ESC) => {
                self.stage.clear();
                g.feed(&buf[..n], &mut self.stage);
                true
            }
            _ => false,
        };
        if !staged && self.filter.idle() && !buf[..n].contains(&ESC) {
            return Ok(n);
        }
        self.out.clear();
        let input: &[u8] = if staged { &self.stage } else { &buf[..n] };
        self.filter.feed(input, &mut self.out, &mut self.events);
        let now = Instant::now();
        for m in self.events.drain(..) {
            self.marks.record(&m, now);
        }
        if self.out.is_empty() {
            // Todo quedó retenido (una marca o una imagen a medias): el resto llega en la próxima lectura.
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let k = self.out.len().min(buf.len());
        buf[..k].copy_from_slice(&self.out[..k]);
        self.pending.extend_from_slice(&self.out[k..]);
        if self.out.capacity() > 64 * 1024 {
            self.out = Vec::new();
        }
        Ok(k)
    }

    /// Escribe en el PTY las respuestas del protocolo gráfico de kitty (si hay).
    pub fn flush_replies<W: io::Write>(&mut self, w: &mut W) {
        if let Some(g) = self.graphics.as_mut() {
            g.flush_replies(w);
        }
    }
}

/// Un prompt en la grilla: del primer al último renglón marcado (líneas de alacritty: las del
/// historial son negativas).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub first: i32,
    pub last: i32,
}

/// Los prompts que hay en la grilla (historial incluido), de arriba hacia abajo.
///
/// Renglones seguidos con el mismo link son el mismo prompt (uno de dos líneas, o lo tecleado
/// que se pasó de largo). Un prompt redibujado (cambio de tamaño, `zle reset-prompt`) abre otro
/// link encima del anterior y comparte renglones con él, así que también se une.
pub fn blocks<T>(term: &Term<T>) -> Vec<Block> {
    let grid = term.grid();
    let top = -(grid.history_size() as i32);
    let bottom = grid.screen_lines() as i32 - 1;
    let cols = grid.columns();
    let mut out: Vec<Block> = Vec::new();
    let mut prev: Vec<String> = Vec::new();
    for l in top..=bottom {
        let row = &grid[Line(l)];
        let mut ids: Vec<String> = Vec::new();
        for c in 0..cols {
            let cell = &row[Column(c)];
            if cell.extra.is_none() {
                continue;
            }
            if let Some(h) = cell.hyperlink().filter(|h| is_ours(h.uri()))
                && !ids.iter().any(|i| i == h.id())
            {
                ids.push(h.id().to_string());
            }
        }
        if ids.is_empty() {
            prev.clear();
            continue;
        }
        match out.last_mut() {
            Some(b) if b.last == l - 1 && ids.iter().any(|i| prev.contains(i)) => b.last = l,
            _ => out.push(Block { first: l, last: l }),
        }
        prev = ids;
    }
    out
}

/// Líneas de la salida del comando del prompt `i`: desde el renglón siguiente al prompt hasta
/// antes del prompt siguiente (o hasta `limit`, la línea del cursor, si es el último).
pub fn output_range(blocks: &[Block], i: usize, limit: i32) -> Option<(i32, i32)> {
    let start = blocks.get(i)?.last + 1;
    let end = blocks.get(i + 1).map(|b| b.first - 1).unwrap_or(limit);
    (start <= end).then_some((start, end))
}

/// El prompt cuyo comando abarca la línea `line` (su prompt o su salida).
pub fn block_at(blocks: &[Block], line: i32) -> Option<usize> {
    blocks.iter().rposition(|b| b.first <= line)
}

/// El prompt al que se salta desde la vista que empieza en `top`: el anterior queda arriba de la
/// vista; el siguiente, debajo de su primera línea. `None` = no hay.
pub fn jump_target(blocks: &[Block], top: i32, up: bool) -> Option<i32> {
    if up { blocks.iter().rev().map(|b| b.first).find(|&l| l < top) } else { blocks.iter().map(|b| b.first).find(|&l| l > top) }
}

/// Texto de las líneas `start..=end`, sin renglones vacíos al principio ni al final.
pub fn text<T>(term: &Term<T>, (start, end): (i32, i32)) -> String {
    let last = Column(term.grid().columns().saturating_sub(1));
    let s = term.bounds_to_string(Point::new(Line(start), Column(0)), Point::new(Line(end), last));
    let lines: Vec<&str> = s.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.is_empty());
    let lastl = lines.iter().rposition(|l| !l.is_empty());
    match (first, lastl) {
        (Some(a), Some(b)) => lines[a..=b].join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config as TermConfig;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    fn run(chunks: &[&[u8]]) -> (Vec<u8>, Vec<Marker>) {
        let mut f = Filter::default();
        let (mut out, mut ev) = (Vec::new(), Vec::new());
        for c in chunks {
            f.feed(c, &mut out, &mut ev);
        }
        (out, ev)
    }

    #[test]
    fn plain_bytes_and_other_escapes_pass_untouched() {
        let s: &[u8] = b"hola \x1b[31mrojo\x1b[0m \x1b]0;titulo\x07 \x1b]1337;x\x07 \x1b]13;y\x1b\\ fin";
        let (out, ev) = run(&[s]);
        assert_eq!(out, s);
        assert!(ev.is_empty());
    }

    #[test]
    fn markers_are_replaced() {
        let (out, ev) =
            run(&[b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07a b\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07"]);
        let mut want = Vec::new();
        want.extend_from_slice(OPEN);
        want.extend_from_slice(b"$ ");
        // Antes de ver una C, B cierra el link (bash 3.2); después, no.
        want.extend_from_slice(CLOSE);
        want.extend_from_slice(b"ls\r\n");
        want.extend_from_slice(CLOSE);
        want.extend_from_slice(b"a b\r\n");
        want.extend_from_slice(CLOSE);
        want.extend_from_slice(OPEN);
        want.extend_from_slice(b"$ ");
        assert_eq!(out, want);
        assert_eq!(
            ev,
            vec![Marker::Prompt, Marker::Input, Marker::Output(None), Marker::Done(Some(0)), Marker::Prompt, Marker::Input]
        );
    }

    #[test]
    fn markers_split_between_reads() {
        let whole: &[u8] = b"x\x1b]133;D;127\x1b\\y\x1b]133;C;cmdline=sleep 3; echo ok\x07z";
        let (want, want_ev) = run(&[whole]);
        // Partido en cada posición posible (y byte a byte): siempre el mismo resultado.
        for cut in 0..whole.len() {
            let (out, ev) = run(&[&whole[..cut], &whole[cut..]]);
            assert_eq!(out, want, "corte en {cut}");
            assert_eq!(ev, want_ev);
        }
        let bytes: Vec<&[u8]> = whole.chunks(1).collect();
        assert_eq!(run(&bytes), (want, want_ev.clone()));
        assert_eq!(want_ev, vec![Marker::Done(Some(127)), Marker::Output(Some("sleep 3; echo ok".into()))]);
    }

    #[test]
    fn esc_inside_marker_ends_it_and_starts_another_sequence() {
        let (out, ev) = run(&[b"\x1b]133;A\x1b[1mX"]);
        let mut want = OPEN.to_vec();
        want.extend_from_slice(b"\x1b[1mX");
        assert_eq!(out, want);
        assert_eq!(ev, vec![Marker::Prompt]);
    }

    #[test]
    fn unterminated_marker_is_released_after_the_limit() {
        let mut s = b"\x1b]133;".to_vec();
        s.extend(std::iter::repeat_n(b'x', MAX_PAYLOAD + 10));
        let (out, ev) = run(&[&s]);
        assert_eq!(out, s);
        assert!(ev.is_empty());
    }

    #[test]
    fn command_line_from_kitty_url_form() {
        assert_eq!(Marker::parse(b"C;cmdline_url=git%20log%0A"), Some(Marker::Output(Some("git log".into()))));
        assert_eq!(Marker::parse(b"D"), Some(Marker::Done(None)));
        assert_eq!(Marker::parse(b"P;k=s"), None);
    }

    #[test]
    fn marks_measure_commands() {
        let m = Marks::default();
        let t0 = Instant::now();
        m.record(&Marker::Done(Some(0)), t0); // D sin C (primer prompt): nada
        assert!(m.take_finished().is_empty());
        m.record(&Marker::Output(Some("make".into())), t0);
        assert!(m.running_since().is_some());
        m.record(&Marker::Done(Some(2)), t0 + std::time::Duration::from_secs(3));
        let f = m.take_finished();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].cmd.as_deref(), f[0].exit, f[0].secs.round()), (Some("make"), Some(2), 3.0));
        assert!(m.seen() && m.running_since().is_none());
    }

    struct Chunks(Vec<Vec<u8>>);
    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let c = &mut self.0[0];
            let k = c.len().min(buf.len());
            buf[..k].copy_from_slice(&c[..k]);
            c.drain(..k);
            if c.is_empty() {
                self.0.remove(0);
            }
            Ok(k)
        }
    }

    #[test]
    fn tracker_holds_partial_markers_and_records_raw_bytes() {
        let mut t = Tracker::default();
        let mut src = Chunks(vec![b"ok\x1b]13".to_vec(), b"3;C\x07out".to_vec()]);
        let mut buf = [0u8; 4096];
        let mut raw = Vec::new();
        let n = t.read(&mut src, &mut buf, |b| raw.extend_from_slice(b)).unwrap();
        assert_eq!(&buf[..n], b"ok");
        let n = t.read(&mut src, &mut buf, |b| raw.extend_from_slice(b)).unwrap();
        let mut want = CLOSE.to_vec();
        want.extend_from_slice(b"out");
        assert_eq!(&buf[..n], &want[..]);
        assert_eq!(raw, b"ok\x1b]133;C\x07out");
        assert!(t.marks.running_since().is_some());
        // Solo una marca a medias: no hay nada que entregar todavía.
        let mut src = Chunks(vec![b"\x1b]133;".to_vec()]);
        assert_eq!(t.read(&mut src, &mut buf, |_| {}).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn tracker_never_loses_bytes_with_tiny_buffers() {
        let mut t = Tracker::default();
        let input = b"\x1b]133;A\x07$ \x1b]133;C\x07".repeat(3);
        let mut want = Vec::new();
        Filter::default().feed(&input, &mut want, &mut Vec::new());
        let mut src = Chunks(vec![input]);
        let mut got = Vec::new();
        let mut buf = [0u8; 5];
        loop {
            match t.read(&mut src, &mut buf, |_| {}) {
                Ok(n) => got.extend_from_slice(&buf[..n]),
                // WouldBlock también cuando todo quedó retenido: se sigue mientras haya entrada.
                Err(_) if t.pending.is_empty() && src.0.is_empty() => break,
                Err(_) => {}
            }
        }
        assert_eq!(got, want);
    }

    /// Una sesión de shell de mentira pasada por el filtro y por el parser real de alacritty.
    fn term_with(rows: usize, history: usize, bytes: &[u8]) -> Term<VoidListener> {
        let cfg = TermConfig { scrolling_history: history, ..Default::default() };
        let mut term = Term::new(cfg, &TermSize::new(20, rows), VoidListener);
        let mut out = Vec::new();
        Filter::default().feed(bytes, &mut out, &mut Vec::new());
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, &out);
        term
    }

    fn session(cmds: &[(&str, &[&str])]) -> Vec<u8> {
        let mut s = Vec::new();
        for (cmd, lines) in cmds {
            s.extend_from_slice(format!("\x1b]133;A\x07$ \x1b]133;B\x07{cmd}\r\n\x1b]133;C\x07").as_bytes());
            for l in *lines {
                s.extend_from_slice(format!("{l}\r\n").as_bytes());
            }
            s.extend_from_slice(b"\x1b]133;D;0\x07");
        }
        s.extend_from_slice(b"\x1b]133;A\x07$ ");
        s
    }

    #[test]
    fn prompts_and_outputs_survive_scrolling_into_history() {
        let out: Vec<String> = (0..30).map(|i| format!("linea {i}")).collect();
        let out: Vec<&str> = out.iter().map(String::as_str).collect();
        let term = term_with(5, 1000, &session(&[("uno", &["a", "b"]), ("largo", &out), ("vacio", &[])]));
        let b = blocks(&term);
        assert_eq!(b.len(), 4, "{b:?}");
        let cursor = term.grid().cursor.point.line.0;
        assert_eq!(text(&term, output_range(&b, 0, cursor).unwrap()), "a\nb");
        assert!(text(&term, output_range(&b, 1, cursor).unwrap()).starts_with("linea 0\nlinea 1"));
        assert_eq!(output_range(&b, 2, cursor), None);
        // El último prompt es el actual: no tiene salida.
        assert_eq!(output_range(&b, 3, cursor), None);
        assert!(b[0].first < 0, "el primer prompt quedó en el historial");
        assert_eq!(block_at(&b, b[1].first + 3), Some(1));
        // Saltos desde la vista de abajo (top = 0).
        assert_eq!(jump_target(&b, 0, true), Some(b[1].first));
        assert_eq!(jump_target(&b, 0, false), Some(b[2].first));
        assert_eq!(jump_target(&b, b[0].first, false), Some(b[1].first));
        assert_eq!(jump_target(&b, b[0].first, true), None);
    }

    #[test]
    fn marks_survive_a_full_history() {
        // Con el historial lleno se descartan las líneas viejas: las marcas se van con ellas.
        let lines: Vec<String> = (0..50).map(|i| format!("l{i}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let term = term_with(5, 10, &session(&[("viejo", &lines), ("nuevo", &["x"])]));
        let b = blocks(&term);
        assert_eq!(b.len(), 2, "{b:?}");
        let cursor = term.grid().cursor.point.line.0;
        assert_eq!(text(&term, output_range(&b, 0, cursor).unwrap()), "x");
    }

    #[test]
    fn redrawn_prompt_is_one_block_and_two_line_prompt_too() {
        // Prompt de dos líneas, redibujado en el lugar (\r + ESC[A + de nuevo A).
        let s = b"\x1b]133;A\x07~/repo-largo\r\n$ \x1b[A\r\x1b]133;A\x07~/repo\r\n$ ls\r\n\x1b]133;C\x07a\r\n\x1b]133;D;0\x07\x1b]133;A\x07~/repo\r\n$ ";
        let term = term_with(10, 100, s);
        let b = blocks(&term);
        assert_eq!(b, vec![Block { first: 0, last: 1 }, Block { first: 3, last: 4 }]);
        assert_eq!(text(&term, output_range(&b, 0, 4).unwrap()), "a");
    }

    #[test]
    fn shell_without_c_still_separates_the_output() {
        // bash 3.2: A y B en el prompt, D en PROMPT_COMMAND, sin PS0.
        let s = b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\nuno\r\ndos\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07";
        let term = term_with(10, 100, s);
        let b = blocks(&term);
        assert_eq!(b, vec![Block { first: 0, last: 0 }, Block { first: 3, last: 3 }]);
        assert_eq!(text(&term, output_range(&b, 0, 3).unwrap()), "uno\ndos");
    }

    #[test]
    fn interrupted_prompt_is_its_own_block() {
        // Ctrl+C en el prompt: no hay C ni D, el siguiente A empieza en la línea de abajo.
        let s = b"\x1b]133;A\x07$ algo^C\r\n\x1b]133;A\x07$ ";
        let term = term_with(10, 100, s);
        assert_eq!(blocks(&term), vec![Block { first: 0, last: 0 }, Block { first: 1, last: 1 }]);
    }

    #[test]
    fn tracker_releases_oversized_scratch_buffer_after_escape_burst() {
        let mut t = Tracker::new(Marks::default());
        let mut big = vec![b'x'; 120_000];
        big[0..4].copy_from_slice(b"\x1b[0m");
        let mut cursor = std::io::Cursor::new(big);
        let mut buf = vec![0u8; 1024 * 1024];
        let n = t.read(&mut cursor, &mut buf, |_| {}).unwrap();
        assert_eq!(n, 120_000);
        assert_eq!(t.out.capacity(), 0);
    }
}
