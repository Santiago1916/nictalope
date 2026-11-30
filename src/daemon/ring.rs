//! La salida reciente de un panel en el daemon, y cómo se repite al reconectar.
//!
//! [`Ring`] guarda los últimos N bytes crudos que escribió el proceso. Al reconectar, la app los
//! pasa por un `Term` nuevo y la pantalla queda reconstruida (alacritty hace el trabajo). Tres
//! cuidados para que repetir sea seguro:
//!
//! - **Borde seguro.** Cuando el búfer se llena, se recorta hasta el siguiente `\n` o `ESC` (lo que
//!   venga antes): la repetición nunca empieza en la mitad de una secuencia o de un carácter UTF-8.
//! - **Modos.** Lo recortado pasa por [`Modes`], que sigue la pantalla alternativa, el ratón, el
//!   pegado entre corchetes, el cursor y el protocolo de teclado de kitty **en el punto del corte**;
//!   la repetición arranca prendiendo los que estaban activos ahí (lo que viene después los cambia
//!   como cambiaron de verdad).
//! - **Nada que conteste ni avise.** [`sanitize`] pasa los bytes por el mismo parser que alacritty
//!   (`vte` 0.15) y vuelve a escribir solo lo que este despachó, así que entiende las secuencias
//!   igual que el emulador (C0 dentro de un CSI o un OSC, CAN/SUB, parámetros de más). Se
//!   descartan las consultas (DSR, DA, DECRQM, XTVERSION, reportes de ventana, colores con `?`,
//!   DECRQSS, XTGETTCAP, DECID), las campanas, lo cortado por CAN/SUB y todo OSC que no esté en
//!   [`OSC_ALLOWED`] (títulos, cwd, links, colores, marcas 133): fuera quedan el portapapeles
//!   (52), las notificaciones (9, 99, 777, 1337) y los pedidos de permiso de agy (7501). vte
//!   descarta APC, así que las imágenes de kitty no se repiten (el sixel, que es DCS, sí).

use std::collections::VecDeque;

use alacritty_terminal::vte::{Params, Parser, Perform};

/// OSC que se repiten. Los de colores (4, 10, 11, 12) solo si no son consultas (`?`).
pub const OSC_ALLOWED: [u32; 14] = [0, 1, 2, 4, 7, 8, 10, 11, 12, 104, 110, 111, 112, 133];

/// Hasta dónde se busca un borde seguro al recortar.
const BOUNDARY_SCAN: usize = 64 * 1024;

/// Modos privados que valen la pena restituir (DECSET/DECRST): teclas del cursor, cursor visible,
/// ratón, foco, pantalla alternativa y pegado entre corchetes.
const MODES: [u16; 11] = [1, 25, 47, 1000, 1002, 1003, 1004, 1006, 1047, 1049, 2004];

fn first_param(params: &Params) -> u16 {
    params.iter().next().and_then(|p| p.first()).copied().unwrap_or(0)
}

#[derive(Default)]
struct ModeState {
    /// Bit `i` = `MODES[i]` distinto de su valor inicial.
    changed: u16,
    /// Pila del protocolo de teclado de kitty (`CSI > n u`).
    kitty: Vec<u16>,
}

impl ModeState {
    fn set(&mut self, mode: u16, on: bool) {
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
}

impl Perform for ModeState {
    fn csi_dispatch(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        match (inter, action) {
            (b"?", 'h' | 'l') => {
                for p in params.iter() {
                    if let Some(&m) = p.first() {
                        self.set(m, action == 'h');
                    }
                }
            }
            // DECSTR (`CSI ! p`): reinicio suave.
            (b"!", 'p') => self.reset(),
            (b">", 'u') => {
                if self.kitty.len() >= 16 {
                    self.kitty.remove(0);
                }
                self.kitty.push(first_param(params));
            }
            (b"<", 'u') => {
                let n = first_param(params).max(1) as usize;
                let keep = self.kitty.len().saturating_sub(n);
                self.kitty.truncate(keep);
            }
            (b"=", 'u') => {
                let mut it = params.iter();
                let flags = it.next().and_then(|p| p.first()).copied().unwrap_or(0);
                let mode = it.next().and_then(|p| p.first()).copied().unwrap_or(1);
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

    fn esc_dispatch(&mut self, inter: &[u8], ignore: bool, byte: u8) {
        // RIS (`ESC c`): todo vuelve al principio.
        if !ignore && inter.is_empty() && byte == b'c' {
            self.reset();
        }
    }
}

/// Estado de los modos según lo que pasó por él (en el anillo: lo que se recortó).
#[derive(Default)]
pub struct Modes {
    parser: Parser,
    st: ModeState,
}

impl Modes {
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.st, bytes);
    }

    /// Secuencias que dejan los modos como están ahora (para el comienzo de una repetición recortada).
    pub fn prefix(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, &m) in MODES.iter().enumerate() {
            if self.st.changed & (1 << i) != 0 {
                let on = m != 25;
                out.extend_from_slice(format!("\x1b[?{m}{}", if on { 'h' } else { 'l' }).as_bytes());
            }
        }
        for f in &self.st.kitty {
            out.extend_from_slice(format!("\x1b[>{f}u").as_bytes());
        }
        out
    }
}

fn push_params(out: &mut Vec<u8>, params: &Params) {
    // vte da `[0]` tanto para `CSI m` como para `CSI 0 m`: alacritty no los distingue, y sin
    // parámetros queda más parecido a lo que se escribió.
    if params.len() == 1 && params.iter().next() == Some(&[0][..]) {
        return;
    }
    for (i, p) in params.iter().enumerate() {
        if i > 0 {
            out.push(b';');
        }
        for (j, v) in p.iter().enumerate() {
            if j > 0 {
                out.push(b':');
            }
            out.extend_from_slice(v.to_string().as_bytes());
        }
    }
}

/// Encabezado de un CSI o un DCS: marcador privado, parámetros, intermedios y final.
fn push_control(out: &mut Vec<u8>, intro: &[u8], params: &Params, inter: &[u8], action: char) {
    out.extend_from_slice(intro);
    out.extend(inter.iter().filter(|b| (0x3c..=0x3f).contains(*b)));
    push_params(out, params);
    out.extend(inter.iter().filter(|b| (0x20..=0x2f).contains(*b)));
    let mut buf = [0u8; 4];
    out.extend_from_slice(action.encode_utf8(&mut buf).as_bytes());
}

fn keep_csi(params: &Params, inter: &[u8], action: char) -> bool {
    let has = |b: u8| inter.contains(&b);
    !match action {
        // DSR / CPR en todas sus formas, DA1/DA2/DA3 y DECREQTPARM.
        'n' | 'c' | 'x' => true,
        // XTVERSION (`CSI > q`); `CSI SP q` es la forma del cursor y se queda.
        'q' => has(b'>'),
        // DECRQM (`CSI ? Ps $ p`).
        'p' => has(b'$'),
        // Consulta del protocolo de teclado de kitty (`CSI ? u`).
        'u' => has(b'?'),
        // Reportes de ventana (estado, posición, tamaños, título).
        't' => inter.is_empty() && matches!(first_param(params), 11 | 13 | 14 | 15 | 16 | 18 | 19 | 20 | 21),
        _ => false,
    }
}

fn keep_osc(params: &[&[u8]]) -> bool {
    let num = params.first().and_then(|n| std::str::from_utf8(n).ok()).and_then(|n| n.parse::<u32>().ok());
    let Some(num) = num.filter(|n| OSC_ALLOWED.contains(n)) else { return false };
    !(matches!(num, 4 | 10 | 11 | 12) && params[1..].iter().any(|p| *p == b"?"))
}

/// Una cadena (OSC o DCS) ya despachada que espera ver cómo terminó: con ST se escribe, cortada
/// por CAN/SUB se descarta.
struct Pending {
    bytes: Vec<u8>,
    keep: bool,
}

/// Vuelve a escribir lo que despacha vte, sin lo que contestaría o avisaría.
#[derive(Default)]
struct Replay {
    out: Vec<u8>,
    pending: Option<Pending>,
    dcs: Option<Pending>,
    /// Sube con cada cosa terminada (para saber dónde quedó la última).
    done: u64,
}

impl Replay {
    fn settle(&mut self) {
        if let Some(p) = self.pending.take()
            && p.keep
        {
            self.out.extend_from_slice(&p.bytes);
            self.out.extend_from_slice(b"\x1b\\");
        }
    }
}

impl Perform for Replay {
    fn print(&mut self, c: char) {
        self.settle();
        let mut buf = [0u8; 4];
        self.out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        self.done += 1;
    }

    fn execute(&mut self, byte: u8) {
        self.done += 1;
        if matches!(byte, 0x18 | 0x1a) {
            // CAN/SUB: lo que estaba abierto se cortó y no cuenta.
            self.pending = None;
            return;
        }
        self.settle();
        // La campana ya sonó y ENQ pediría la respuesta del terminal.
        if !matches!(byte, 0x05 | 0x07) {
            self.out.push(byte);
        }
    }

    fn csi_dispatch(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.settle();
        self.done += 1;
        if !ignore && keep_csi(params, inter, action) {
            push_control(&mut self.out, b"\x1b[", params, inter, action);
        }
    }

    fn esc_dispatch(&mut self, inter: &[u8], ignore: bool, byte: u8) {
        self.done += 1;
        // El ST de la cadena pendiente: se escribe con ella.
        if inter.is_empty() && byte == b'\\' && self.pending.is_some() {
            self.settle();
            return;
        }
        self.settle();
        // DECID (`ESC Z`) pide la identificación del terminal, y un ST suelto (el de un APC, que
        // vte descarta) no hace nada.
        if ignore || (inter.is_empty() && matches!(byte, b'Z' | b'\\')) {
            return;
        }
        self.out.push(0x1b);
        self.out.extend_from_slice(inter);
        self.out.push(byte);
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        self.settle();
        self.done += 1;
        let keep = keep_osc(params);
        let mut bytes = b"\x1b]".to_vec();
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                bytes.push(b';');
            }
            bytes.extend_from_slice(p);
        }
        if bell_terminated {
            if keep {
                self.out.extend_from_slice(&bytes);
                self.out.push(0x07);
            }
        } else {
            self.pending = Some(Pending { bytes, keep });
        }
    }

    fn hook(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.settle();
        // DECRQSS (`DCS $ q`) y XTGETTCAP (`DCS + q`) son consultas.
        let keep = !ignore && !(action == 'q' && (inter.contains(&b'$') || inter.contains(&b'+')));
        let mut bytes = Vec::new();
        push_control(&mut bytes, b"\x1bP", params, inter, action);
        self.dcs = Some(Pending { bytes, keep });
    }

    fn put(&mut self, byte: u8) {
        if let Some(d) = self.dcs.as_mut().filter(|d| d.keep) {
            d.bytes.push(byte);
        }
    }

    fn unhook(&mut self) {
        self.done += 1;
        self.pending = self.dcs.take();
    }
}

/// Saca de una repetición lo que contestaría o avisaría (ver el comentario del módulo). Lo que
/// queda a medias al final se deja tal cual: el proceso lo completa en vivo, y entonces sí es suyo.
pub fn sanitize(data: &[u8]) -> Vec<u8> {
    let mut parser = Parser::new();
    let mut r = Replay { out: Vec::with_capacity(data.len()), ..Default::default() };
    let mut complete = 0;
    // Dónde terminó la cadena que quedó pendiente (el ESC que espera su `\`).
    let mut pending_at = 0;
    for (i, b) in data.iter().enumerate() {
        let (before, was_pending) = (r.done, r.pending.is_some());
        parser.advance(&mut r, std::slice::from_ref(b));
        if r.done != before {
            complete = i + 1;
        }
        if r.pending.is_some() && !was_pending {
            pending_at = i;
        }
    }
    // Una cadena terminada en un ESC que todavía no tiene su `\`: se escribe sin terminar y siguen
    // los bytes crudos desde ese ESC, así lo que llegue en vivo la cierra (y no se pinta una barra
    // suelta ni se pierde lo que vino después).
    if let Some(p) = r.pending.take() {
        if p.keep {
            r.out.extend_from_slice(&p.bytes);
        }
        r.out.extend_from_slice(&data[pending_at..]);
        return r.out;
    }
    r.out.extend_from_slice(&data[complete..]);
    r.out
}

/// Cuántos bytes del comienzo hay que saltar para empezar en un borde seguro.
fn safe_start(buf: &VecDeque<u8>) -> usize {
    for (i, &b) in buf.iter().take(BOUNDARY_SCAN).enumerate() {
        match b {
            b'\n' => return i + 1,
            0x1b => return i,
            _ => {}
        }
    }
    // Sin ningún borde cerca: al menos no empezar en la mitad de un carácter UTF-8.
    buf.iter().take(4).take_while(|&&b| (0x80..0xc0).contains(&b)).count()
}

/// Búfer circular de la salida cruda reciente.
pub struct Ring {
    buf: VecDeque<u8>,
    cap: usize,
    /// Los modos en el punto del corte (se alimenta con lo que se recorta).
    modes: Modes,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self { buf: VecDeque::new(), cap: cap.max(1), modes: Modes::default() }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    fn cut(&mut self, n: usize) {
        let gone: Vec<u8> = self.buf.drain(..n.min(self.buf.len())).collect();
        self.modes.feed(&gone);
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend(bytes);
        let over = self.buf.len().saturating_sub(self.cap);
        if over > 0 {
            self.cut(over);
            let skip = safe_start(&self.buf);
            self.cut(skip);
        }
    }

    /// Lo que se manda al reconectar.
    pub fn snapshot(&self) -> Vec<u8> {
        let (a, b) = self.buf.as_slices();
        let mut all = Vec::with_capacity(self.buf.len());
        all.extend_from_slice(a);
        all.extend_from_slice(b);
        let mut out = self.modes.prefix();
        out.extend(sanitize(&all));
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
        // Recortado: empieza después del primer salto de línea.
        assert_eq!(r.snapshot(), b"ijk");
        // Una escritura más grande que todo el búfer deja solo su cola.
        r.push(b"0123456789\nxy");
        assert!(r.len() <= 8);
        assert_eq!(r.snapshot(), b"xy");
    }

    #[test]
    fn cut_never_splits_utf8_or_escapes() {
        let mut r = Ring::new(10);
        r.push(b"[31mrojo\x1b[0mxyz");
        assert_eq!(r.snapshot(), b"\x1b[mxyz");
        // "ñ" = c3 b1: si el corte cae en b1, se salta.
        let mut r = Ring::new(3);
        r.push("añbc".as_bytes());
        assert_eq!(r.snapshot(), b"bc");
    }

    /// Los modos son los del punto del corte, no los del final: un vim más largo que el búfer
    /// sigue en la pantalla alternativa al repetir.
    #[test]
    fn trimmed_replay_restores_modes_at_the_cut() {
        let mut r = Ring::new(32);
        r.push(b"\x1b[?1049h\x1b[?1000;1006h\x1b[?2004h\x1b[?25l\x1b[>1u");
        r.push(b"\x1b[?1000l");
        r.push(&[b'x'; 40]);
        r.push(b"\nfin");
        let text = String::from_utf8_lossy(&r.snapshot()).into_owned();
        assert!(text.starts_with("\x1b[?25l\x1b[?1006h\x1b[?1049h\x1b[?2004h\x1b[>1u"), "{text:?}");
        assert!(!text.contains("?1000h"));
        assert!(text.ends_with("fin"));
        // Lo que sigue en el búfer cambia los modos de verdad: no se adelanta el final.
        let mut r = Ring::new(16);
        r.push(b"\x1b[?1049h");
        r.push(&[b'y'; 20]);
        r.push(b"\n\x1b[?1049lchau");
        let text = String::from_utf8_lossy(&r.snapshot()).into_owned();
        assert!(text.starts_with("\x1b[?1049h"), "{text:?}");
        assert!(text.contains("\x1b[?1049lchau"), "{text:?}");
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
\x1bP$qm\x1b\\\x1bP+q544e\x1b\\\x1bZ\x05c";
        assert_eq!(sanitize(input), b"abc");
    }

    /// Los casos en que un parser propio se separaba de vte (y de alacritty).
    #[test]
    fn sanitize_matches_vte_on_tricky_input() {
        // CAN/SUB terminan el OSC en vte: el portapapeles y agy no pasan igual.
        assert_eq!(sanitize(b"\x1b]52;c;aGk=\x18ok"), b"ok");
        assert_eq!(sanitize(b"\x1b]7501;permiso\x1aok"), b"ok");
        // Un OSC permitido cortado por CAN tampoco (está abortado).
        assert_eq!(sanitize(b"\x1b]0;titulo\x18ok"), b"ok");
        // C0 dentro del número del OSC: vte lo ignora y queda OSC 52.
        assert_eq!(sanitize(b"\x1b]5\n2;c;aGk=\x07ok"), b"ok");
        // C0 y DEL después de ESC: el C0 se ejecuta y la secuencia sigue siendo un DSR.
        assert_eq!(sanitize(b"\x1b\n[6nok"), b"\nok");
        assert_eq!(sanitize(b"\x1b\x7f[6nok"), b"ok");
        // C0 en el medio de un CSI: se ejecuta y el CSI sigue (es `CSI 14 t`, un reporte).
        assert_eq!(sanitize(b"\x1b[1\n4tok"), b"\nok");
        // Un CSI de más de 48 bytes sigue siendo lo que es.
        let long = format!("\x1b[{}6nok", "1;".repeat(30));
        assert_eq!(sanitize(long.as_bytes()), b"ok");
        // DCS con un C0 antes de `$q`: vte lo ignora y es DECRQSS.
        assert_eq!(sanitize(b"\x1bP\n$qm\x1b\\ok"), b"ok");
        // Lo abortado por CAN dentro de un CSI no se repite.
        assert_eq!(sanitize(b"\x1b[31\x18ok"), b"ok");
        // Un DCS cortado por SUB se descarta (incluso si sería sixel).
        assert_eq!(sanitize(b"\x1bPq#0;2;0;0;0\x1aok"), b"ok");
    }

    #[test]
    fn sanitize_keeps_drawing() {
        let input =
            "\x1b[1;31mrojo\x1b[m \x1b[2 q\x1b[?2004h\x1b]0;título\x07\x1b]133;A\x07\x1b]8;;http://x;y\x1b\\l\x1b]8;;\x1b\\\
\x1b[8;24;80t\x1b[22;0t\x1b[!p\x1b(B\x1b7\x1b8\x1b[4:3m ñandú\x1b]11;#000000\x07\x1bPq#0;2;0;0;0~\x1b\\"
                .as_bytes();
        assert_eq!(String::from_utf8_lossy(&sanitize(input)), String::from_utf8_lossy(input));
        // Una secuencia a medias al final queda como está (el proceso la termina en vivo).
        assert_eq!(sanitize(b"ok\x1b]0;tit"), b"ok\x1b]0;tit");
        assert_eq!(sanitize(b"ok\x1b[6"), b"ok\x1b[6");
        assert_eq!(sanitize("ok\u{f1}".as_bytes()[..3].as_ref()), b"ok\xc3");
        // OSC terminado en un ESC sin su `\` todavía.
        assert_eq!(sanitize(b"ok\x1b]0;t\x1b"), b"ok\x1b]0;t\x1b");
        assert_eq!(sanitize(b"ok\x1b]52;c;x\x1b"), b"ok\x1b");
        // Lo que vino después del ESC (ignorado por vte mientras espera) también queda.
        assert_eq!(sanitize(b"ok\x1b]0;t\x1b\x7f"), b"ok\x1b]0;t\x1b\x7f");
        // ESC dentro de un CSI lo corta y empieza otra.
        assert_eq!(sanitize(b"\x1b[1\x1b[6nZ"), b"Z");
    }

    #[test]
    fn images_from_kitty_are_not_replayed() {
        assert_eq!(sanitize(b"a\x1b_Ga=T,f=100;AAAA\x1b\\b"), b"ab");
    }
}
