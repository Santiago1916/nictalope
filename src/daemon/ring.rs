//! La salida reciente de un panel en el daemon, y cómo se repite al reconectar.
//!
//! [`Ring`] guarda los últimos N bytes crudos que escribió el proceso. Al reconectar, la app los
//! pasa por un `Term` nuevo y la pantalla queda reconstruida (alacritty hace el trabajo). Tres
//! cuidados para que repetir sea seguro:
//!
//! - **Borde seguro.** Si el búfer se recortó, la repetición empieza después del primer `\n` o en el
//!   primer `ESC` (lo que venga antes), nunca en la mitad de una secuencia o de un carácter UTF-8.
//! - **Modos.** Lo que se recortó puede haber prendido la pantalla alternativa, el ratón, el pegado
//!   entre corchetes o el protocolo de teclado de kitty. [`Modes`] los sigue sobre todo lo que pasó
//!   y, si hubo recorte, la repetición arranca prendiendo los que siguen activos.
//! - **Nada que conteste ni avise.** Las consultas (DSR, DA, DECRQM, XTVERSION, tamaños, colores
//!   con `?`, DECRQSS, XTGETTCAP) harían que la app conteste al proceso con basura en su entrada;
//!   las campanas, las notificaciones (OSC 9, 99, 777, 1337), los pedidos de permiso de agy
//!   (OSC 7501) y el portapapeles (OSC 52) ya se atendieron cuando pasaron. [`sanitize`] los saca y
//!   a las imágenes de kitty les agrega `q=2` para que el lector no conteste.

use std::collections::VecDeque;

/// Bytes del comienzo de cada secuencia que se miran para clasificarla.
const HEAD: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `ESC` + intermedios + final.
    Esc,
    Csi,
    Osc,
    Dcs,
    Apc,
    /// PM y SOS: se dejan pasar.
    Str,
    /// Cortada por CAN/SUB.
    Aborted,
}

/// El comienzo de una secuencia terminada.
#[derive(Clone, Copy)]
pub struct Seq {
    pub kind: Kind,
    head: [u8; HEAD],
    len: usize,
}

impl Seq {
    pub fn head(&self) -> &[u8] {
        &self.head[..self.len]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum St {
    Ground,
    Esc,
    Csi,
    Str(Kind),
}

/// Lo que pasó con un byte.
pub enum Step {
    /// Texto o control fuera de toda secuencia.
    Ground(u8),
    /// Empezó una secuencia en este byte.
    Start,
    /// Sigue la secuencia.
    Pending,
    /// Terminó una secuencia. Con `restart`, terminó **antes** de este byte, que empieza otra.
    Done { seq: Seq, restart: bool },
}

/// Separa secuencias de escape de a un byte, aunque lleguen partidas entre lecturas.
pub struct Scanner {
    st: St,
    head: [u8; HEAD],
    len: usize,
}

impl Default for Scanner {
    fn default() -> Self {
        Self { st: St::Ground, head: [0; HEAD], len: 0 }
    }
}

impl Scanner {
    fn push(&mut self, b: u8) {
        if self.len < HEAD {
            self.head[self.len] = b;
            self.len += 1;
        }
    }

    fn finish(&mut self, kind: Kind) -> Seq {
        let seq = Seq { kind, head: self.head, len: self.len };
        self.st = St::Ground;
        self.len = 0;
        seq
    }

    /// ESC que corta lo que venía y empieza otra secuencia.
    fn restart(&mut self, kind: Kind) -> Step {
        let seq = self.finish(kind);
        self.st = St::Esc;
        self.push(0x1b);
        Step::Done { seq, restart: true }
    }

    pub fn feed(&mut self, b: u8) -> Step {
        const CAN: u8 = 0x18;
        const SUB: u8 = 0x1a;
        match self.st {
            St::Ground => {
                if b == 0x1b {
                    self.st = St::Esc;
                    self.push(b);
                    Step::Start
                } else {
                    Step::Ground(b)
                }
            }
            St::Esc => {
                self.push(b);
                match b {
                    b'[' => self.st = St::Csi,
                    b']' => self.st = St::Str(Kind::Osc),
                    b'P' => self.st = St::Str(Kind::Dcs),
                    b'_' => self.st = St::Str(Kind::Apc),
                    b'^' | b'X' => self.st = St::Str(Kind::Str),
                    0x20..=0x2f => {}
                    0x1b => {
                        self.len -= 1;
                        return self.restart(Kind::Esc);
                    }
                    CAN | SUB => return Step::Done { seq: self.finish(Kind::Aborted), restart: false },
                    _ => return Step::Done { seq: self.finish(Kind::Esc), restart: false },
                }
                Step::Pending
            }
            St::Csi => match b {
                0x1b => self.restart(Kind::Aborted),
                CAN | SUB => Step::Done { seq: self.finish(Kind::Aborted), restart: false },
                0x40..=0x7e => {
                    self.push(b);
                    Step::Done { seq: self.finish(Kind::Csi), restart: false }
                }
                _ => {
                    self.push(b);
                    Step::Pending
                }
            },
            St::Str(kind) => match b {
                // ESC termina la cadena (con `\` es el ST de siempre; si no, empieza otra secuencia).
                0x1b => self.restart(kind),
                0x07 if kind == Kind::Osc => {
                    self.push(b);
                    Step::Done { seq: self.finish(kind), restart: false }
                }
                CAN | SUB => Step::Done { seq: self.finish(Kind::Aborted), restart: false },
                _ => {
                    self.push(b);
                    Step::Pending
                }
            },
        }
    }
}

/// Partes de un CSI: prefijo privado (`?`, `>`, `<`, `=`), parámetros, intermedios y final.
struct Csi {
    prefix: Option<u8>,
    params: Vec<u32>,
    inter: Vec<u8>,
    fin: u8,
}

fn parse_csi(head: &[u8]) -> Option<Csi> {
    let body = head.strip_prefix(b"\x1b[")?;
    let (&fin, body) = body.split_last()?;
    let (prefix, body) = match body.first() {
        Some(&p @ (b'?' | b'>' | b'<' | b'=')) => (Some(p), &body[1..]),
        _ => (None, body),
    };
    let split = body.iter().position(|b| (0x20..=0x2f).contains(b)).unwrap_or(body.len());
    let (params, inter) = body.split_at(split);
    let params = params
        .split(|&b| b == b';' || b == b':')
        .map(|p| std::str::from_utf8(p).ok().and_then(|s| s.parse().ok()).unwrap_or(0))
        .collect();
    Some(Csi { prefix, params, inter: inter.to_vec(), fin })
}

/// Modos privados que valen la pena restituir (DECSET/DECRST): teclas del cursor, cursor visible,
/// ratón, foco, pantalla alternativa y pegado entre corchetes.
const MODES: [u32; 11] = [1, 25, 47, 1000, 1002, 1003, 1004, 1006, 1047, 1049, 2004];

/// Estado de los modos al final de todo lo que pasó por el búfer.
#[derive(Default)]
pub struct Modes {
    scan: Scanner,
    /// Bit `i` = `MODES[i]` distinto de su valor inicial.
    changed: u16,
    /// Pila del protocolo de teclado de kitty (`CSI > n u`).
    kitty: Vec<u32>,
}

impl Modes {
    fn set(&mut self, mode: u32, on: bool) {
        if let Some(i) = MODES.iter().position(|&m| m == mode) {
            // El cursor nace visible: lo raro es apagarlo.
            let differs = if mode == 25 { !on } else { on };
            if differs {
                self.changed |= 1 << i;
            } else {
                self.changed &= !(1 << i);
            }
        }
    }

    fn reset(&mut self) {
        self.changed = 0;
        self.kitty.clear();
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            let Step::Done { seq, .. } = self.scan.feed(b) else { continue };
            match seq.kind {
                // RIS (`ESC c`): todo vuelve al principio.
                Kind::Esc if seq.head() == b"\x1bc" => self.reset(),
                Kind::Csi => self.csi(seq.head()),
                _ => {}
            }
        }
    }

    fn csi(&mut self, head: &[u8]) {
        let Some(c) = parse_csi(head) else { return };
        match (c.prefix, c.fin, c.inter.as_slice()) {
            (Some(b'?'), b'h' | b'l', []) => {
                for &p in &c.params {
                    self.set(p, c.fin == b'h');
                }
            }
            // DECSTR (`CSI ! p`): reinicio suave.
            (None, b'p', b"!") => self.reset(),
            (Some(b'>'), b'u', []) => {
                if self.kitty.len() >= 16 {
                    self.kitty.remove(0);
                }
                self.kitty.push(c.params.first().copied().unwrap_or(0));
            }
            (Some(b'<'), b'u', []) => {
                let n = c.params.first().copied().unwrap_or(1).max(1) as usize;
                let keep = self.kitty.len().saturating_sub(n);
                self.kitty.truncate(keep);
            }
            (Some(b'='), b'u', []) => {
                let flags = c.params.first().copied().unwrap_or(0);
                let mode = c.params.get(1).copied().unwrap_or(1);
                let cur = self.kitty.last().copied().unwrap_or(0);
                let new = match mode {
                    2 => cur | flags,
                    3 => cur & !flags,
                    _ => flags,
                };
                match self.kitty.last_mut() {
                    Some(top) => *top = new,
                    None => self.kitty.push(new),
                }
            }
            _ => {}
        }
    }

    /// Secuencias que dejan los modos como están ahora (para el comienzo de una repetición recortada).
    pub fn prefix(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, &m) in MODES.iter().enumerate() {
            if self.changed & (1 << i) != 0 {
                let on = m != 25;
                out.extend_from_slice(format!("\x1b[?{m}{}", if on { 'h' } else { 'l' }).as_bytes());
            }
        }
        for f in &self.kitty {
            out.extend_from_slice(format!("\x1b[>{f}u").as_bytes());
        }
        out
    }
}

/// ¿Se deja pasar esta secuencia al repetir? (ver el comentario del módulo).
fn keep(seq: &Seq) -> bool {
    let head = seq.head();
    match seq.kind {
        // DECID (`ESC Z`) pide la identificación del terminal.
        Kind::Esc => head != b"\x1bZ",
        Kind::Csi => {
            let Some(c) = parse_csi(head) else { return true };
            let first = c.params.first().copied().unwrap_or(0);
            !match c.fin {
                // DSR / CPR, en todas sus formas, y DA1/DA2/DA3.
                b'n' | b'c' => true,
                // XTVERSION (`CSI > q`); `CSI SP q` es la forma del cursor y se queda.
                b'q' => c.prefix == Some(b'>'),
                // DECRQM (`CSI ? Ps $ p`).
                b'p' => c.inter.contains(&b'$'),
                // Consulta del protocolo de teclado de kitty (`CSI ? u`).
                b'u' => c.prefix == Some(b'?'),
                // Reportes de ventana (estado, posición, tamaños, título).
                b't' => c.prefix.is_none() && matches!(first, 11 | 13 | 14 | 15 | 16 | 18 | 19 | 20 | 21),
                // DECREQTPARM.
                b'x' => true,
                _ => false,
            }
        }
        Kind::Osc => {
            let body = head.strip_prefix(b"\x1b]").unwrap_or(head);
            let body = body.strip_suffix(b"\x07").unwrap_or(body);
            let mut fields = body.split(|&b| b == b';');
            let num = fields.next().and_then(|n| std::str::from_utf8(n).ok()).and_then(|n| n.parse::<u32>().ok());
            if matches!(num, Some(9 | 52 | 99 | 777 | 1337 | 5522 | 7501)) {
                return false;
            }
            // Consultas de color (`OSC 4;n;?`, `OSC 10;?`...).
            !fields.any(|f| f == b"?")
        }
        // DECRQSS (`DCS $ q`) y XTGETTCAP (`DCS + q`).
        Kind::Dcs => !(head.starts_with(b"\x1bP$q") || head.starts_with(b"\x1bP+q")),
        Kind::Apc | Kind::Str | Kind::Aborted => true,
    }
}

/// Copia una secuencia que se queda (sus bytes originales) a `out`.
fn emit(out: &mut Vec<u8>, seq: &Seq, bytes: &[u8]) {
    // Imágenes de kitty: `q=2` al final de las claves para que nadie conteste (si el programa puso
    // su propio `q`, gana el último, como lo lee graphics.rs).
    if seq.kind == Kind::Apc && bytes.starts_with(b"\x1b_G") {
        let rest = &bytes[3..];
        let keys_end = rest.iter().position(|&b| b == b';' || b == 0x1b).unwrap_or(rest.len());
        out.extend_from_slice(b"\x1b_G");
        out.extend_from_slice(&rest[..keys_end]);
        if keys_end > 0 {
            out.push(b',');
        }
        out.extend_from_slice(b"q=2");
        out.extend_from_slice(&rest[keys_end..]);
        return;
    }
    out.extend_from_slice(bytes);
}

/// Saca de una repetición lo que contestaría o avisaría (ver el comentario del módulo).
pub fn sanitize(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut sc = Scanner::default();
    let mut start = 0;
    // La cadena anterior se sacó y la cortó un ESC: si es su ST (`ESC \\`), se va con ella.
    let mut drop_st = false;
    for (i, &b) in data.iter().enumerate() {
        match sc.feed(b) {
            // BEL suelto: la campana ya sonó.
            Step::Ground(0x07) => drop_st = false,
            Step::Ground(b) => {
                drop_st = false;
                out.push(b);
            }
            Step::Start => start = i,
            Step::Pending => {}
            Step::Done { seq, restart } => {
                let end = if restart { i } else { i + 1 };
                if !(drop_st && seq.kind == Kind::Esc && seq.head() == b"\x1b\\") {
                    let kept = keep(&seq);
                    if kept {
                        emit(&mut out, &seq, &data[start..end]);
                    }
                    drop_st = !kept && restart && matches!(seq.kind, Kind::Osc | Kind::Dcs | Kind::Apc | Kind::Str);
                } else {
                    drop_st = false;
                }
                if restart {
                    start = i;
                }
            }
        }
    }
    // Una secuencia a medias al final se deja tal cual: el proceso la completará.
    if sc.st != St::Ground {
        out.extend_from_slice(&data[start..]);
    }
    out
}

/// Primer byte desde donde se puede repetir un búfer recortado.
pub fn safe_start(data: &[u8]) -> usize {
    for (i, &b) in data.iter().enumerate() {
        match b {
            b'\n' => return i + 1,
            0x1b => return i,
            _ => {}
        }
    }
    // Sin ningún borde: al menos no empezar en la mitad de un carácter UTF-8.
    data.iter().position(|&b| !(0x80..0xc0).contains(&b)).unwrap_or(data.len())
}

/// Búfer circular de la salida cruda reciente.
pub struct Ring {
    buf: VecDeque<u8>,
    cap: usize,
    trimmed: bool,
    modes: Modes,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self { buf: VecDeque::new(), cap: cap.max(1), trimmed: false, modes: Modes::default() }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.modes.feed(bytes);
        let bytes = if bytes.len() > self.cap {
            self.trimmed = true;
            self.buf.clear();
            &bytes[bytes.len() - self.cap..]
        } else {
            bytes
        };
        let over = (self.buf.len() + bytes.len()).saturating_sub(self.cap);
        if over > 0 {
            self.trimmed = true;
            self.buf.drain(..over);
        }
        self.buf.extend(bytes);
    }

    /// Lo que se manda al reconectar.
    pub fn snapshot(&self) -> Vec<u8> {
        let (a, b) = self.buf.as_slices();
        let mut all = Vec::with_capacity(self.buf.len());
        all.extend_from_slice(a);
        all.extend_from_slice(b);
        let mut out = Vec::with_capacity(all.len() + 64);
        let start = if self.trimmed {
            out.extend(self.modes.prefix());
            safe_start(&all)
        } else {
            0
        };
        out.extend(sanitize(&all[start..]));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_the_tail() {
        let mut r = Ring::new(8);
        r.push(b"abc");
        r.push(b"def");
        assert_eq!(r.snapshot(), b"abcdef");
        r.push(b"gh\nijk");
        assert_eq!(r.len(), 8);
        // Recortado: empieza después del primer salto de línea.
        assert_eq!(r.snapshot(), b"ijk");
        // Una escritura más grande que todo el búfer deja solo su cola.
        r.push(b"0123456789\nxy");
        assert_eq!(r.len(), 8);
        assert_eq!(r.snapshot(), b"xy");
    }

    #[test]
    fn untrimmed_starts_at_zero() {
        let mut r = Ring::new(64);
        r.push(b"no newline yet");
        assert_eq!(r.snapshot(), b"no newline yet");
    }

    #[test]
    fn safe_start_never_splits_utf8_or_escapes() {
        assert_eq!(safe_start(b"[31mrojo\x1b[0m\n"), 8);
        assert_eq!(safe_start(b"abc\ndef"), 4);
        // "ñ" = c3 b1: si el corte cae en b1, se salta.
        assert_eq!(safe_start(&[0xb1, b'a', b'b']), 1);
        assert_eq!(safe_start(b""), 0);
    }

    #[test]
    fn trimmed_replay_restores_modes() {
        let mut r = Ring::new(32);
        // Pantalla alternativa, ratón SGR, pegado entre corchetes, cursor oculto y kitty.
        r.push(b"\x1b[?1049h\x1b[?1000;1006h\x1b[?2004h\x1b[?25l\x1b[>1u");
        r.push(b"\x1b[?1000l");
        r.push(&[b'x'; 40]);
        r.push(b"\nfin");
        let snap = r.snapshot();
        let text = String::from_utf8_lossy(&snap);
        assert!(text.starts_with("\x1b[?25l\x1b[?1006h\x1b[?1049h\x1b[?2004h\x1b[>1u"), "{text:?}");
        assert!(!text.contains("?1000h"));
        assert!(text.ends_with("fin"));
        // RIS borra lo anterior.
        let mut r = Ring::new(8);
        r.push(b"\x1b[?2004h\x1bc");
        r.push(b"0123456789");
        assert!(!String::from_utf8_lossy(&r.snapshot()).contains("2004"));
    }

    #[test]
    fn modes_survive_split_reads() {
        let mut m = Modes::default();
        for b in b"\x1b[?2004h" {
            m.feed(&[*b]);
        }
        assert_eq!(m.prefix(), b"\x1b[?2004h");
        m.feed(b"\x1b[?20");
        m.feed(b"04l");
        assert!(m.prefix().is_empty());
        // Kitty: push, set con modo 2 (or), pop.
        m.feed(b"\x1b[>1u\x1b[=4;2u");
        assert_eq!(m.prefix(), b"\x1b[>5u");
        m.feed(b"\x1b[<u");
        assert!(m.prefix().is_empty());
    }

    #[test]
    fn sanitize_drops_queries_bells_and_notifications() {
        let input = b"a\x07b\x1b[6n\x1b[c\x1b[>c\x1b[?6n\x1b[>q\x1b[?2004$p\x1b[?u\x1b[14t\x1b[18t\
\x1b]11;?\x07\x1b]4;1;?\x1b\\\x1b]52;c;aGk=\x07\x1b]9;hola\x07\x1b]777;notify;t;b\x07\x1b]7501;x\x07\
\x1bP$qm\x1b\\\x1bP+q544e\x1b\\\x1bZc";
        assert_eq!(sanitize(input), b"abc");
    }

    #[test]
    fn sanitize_keeps_drawing() {
        let input =
            "\x1b[1;31mrojo\x1b[0m \x1b[2 q\x1b[?2004h\x1b]0;título\x07\x1b]133;A\x07\x1b]8;;http://x\x1b\\l\x1b]8;;\x1b\\\
\x1b[8;24;80t\x1b[22;0t\x1b[!p\x1b(B\x1b7\x1b8 ñandú"
                .as_bytes();
        assert_eq!(sanitize(input), input);
        // Una secuencia a medias al final queda como está.
        assert_eq!(sanitize(b"ok\x1b]0;tit"), b"ok\x1b]0;tit");
        // ESC dentro de un CSI lo corta y empieza otra.
        assert_eq!(sanitize(b"\x1b[1\x1b[6nZ"), b"\x1b[1Z");
    }

    #[test]
    fn kitty_images_replay_quietly() {
        assert_eq!(sanitize(b"\x1b_Ga=T,f=100;AAAA\x1b\\"), b"\x1b_Ga=T,f=100,q=2;AAAA\x1b\\");
        assert_eq!(sanitize(b"\x1b_Ga=p,i=3\x1b\\"), b"\x1b_Ga=p,i=3,q=2\x1b\\");
        assert_eq!(sanitize(b"\x1b_G;AAAA\x1b\\"), b"\x1b_Gq=2;AAAA\x1b\\");
        // Otros APC pasan tal cual.
        assert_eq!(sanitize(b"\x1b_xyz\x1b\\"), b"\x1b_xyz\x1b\\");
    }
}
