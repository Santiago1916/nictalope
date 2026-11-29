//! Decodificador de sixel (DCS `ESC P p1;p2;p3 q … ESC \`) a RGBA, por partes.
//!
//! Propio y sin dependencias: el formato es chico (paleta, `#` colores RGB/HLS, `!` repetición,
//! `$` vuelta al principio de la banda, `-` banda siguiente, `"` atributos de raster) y las
//! bibliotecas que lo traen (libsixel, ghostty-vt) arrastran mucho más de lo que se usa. Los bytes
//! llegan en pedazos desde el lector del PTY ([`Decoder::feed`]) y la imagen crece a medida que se
//! pinta; nunca pasa de [`MAX_DIM`] por lado ni del tope de bytes que se le da al crearla: lo que
//! cae afuera se descarta sin error (la imagen queda recortada).
//!
//! [`measure`] recorre lo mismo sin pintar (barato, para el hilo del PTY: el anclaje solo necesita
//! el tamaño) y da exactamente el tamaño que dará [`decode`] (que corre en otro hilo). Cada
//! secuencia tiene además un presupuesto de píxeles escritos (4 veces el tope): repintar lo mismo
//! con `$` una y otra vez no puede tardar sin fin.
//!
//! Simplificaciones: los píxeles se toman cuadrados (se ignora la relación de aspecto de `p1` y de
//! `"`) y los que nadie pintó quedan transparentes (sobre el fondo del panel se ven igual que el
//! «color de fondo» que pide `p2 = 0`).

/// Lado máximo de una imagen sixel, en píxeles.
pub const MAX_DIM: usize = 10_000;

/// Registros de color que se aceptan (los índices más altos se doblan sobre estos).
const REGISTERS: usize = 1024;

/// Paleta por defecto del VT340 (los 16 primeros registros), en porcentajes RGB.
const VT340: [(u32, u32, u32); 16] = [
    (0, 0, 0),
    (20, 20, 80),
    (80, 13, 13),
    (20, 80, 20),
    (80, 20, 80),
    (20, 80, 80),
    (80, 80, 20),
    (53, 53, 53),
    (26, 26, 26),
    (33, 33, 60),
    (60, 26, 26),
    (33, 60, 33),
    (60, 33, 60),
    (33, 60, 60),
    (60, 60, 33),
    (80, 80, 80),
];

/// Una imagen ya decodificada: `rgba` tiene `w * h * 4` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    Data,
    /// Juntando los números de un comando (`#`, `!` o `"`).
    Args(u8),
}

/// Decodificador por partes (ver el comentario del módulo).
pub struct Decoder {
    st: St,
    args: Vec<u32>,
    palette: Vec<u32>,
    color: u32,
    repeat: usize,
    x: usize,
    /// Fila de arriba de la banda actual.
    y: usize,
    /// Tamaño reservado del lienzo (crece de a saltos).
    cw: usize,
    ch: usize,
    /// Hasta dónde se pintó de verdad (lo que se devuelve).
    used_w: usize,
    used_h: usize,
    px: Vec<u32>,
    max_pixels: usize,
    /// `false`: solo se mide (no se reserva ni se pinta nada).
    paint: bool,
    /// Píxeles escritos hasta ahora y el presupuesto.
    written: usize,
    max_written: usize,
}

/// Un píxel opaco: en memoria (little-endian) quedan los bytes R, G, B, A.
fn pack(r: u8, g: u8, b: u8) -> u32 {
    u32::from_le_bytes([r, g, b, 255])
}

/// Porcentaje (0-100) a 0-255.
fn pct(v: u32) -> u8 {
    ((v.min(100) * 255 + 50) / 100) as u8
}

/// HLS de DEC (el tono 0 es azul, 120 rojo y 240 verde) a RGB.
fn hls(h: u32, l: u32, s: u32) -> u32 {
    let h = ((h % 360) as f32 + 240.0) % 360.0;
    let (l, s) = (l.min(100) as f32 / 100.0, s.min(100) as f32 / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    pack(to(r), to(g), to(b))
}

impl Decoder {
    /// `max_bytes`: tope del RGBA resultante.
    pub fn new(max_bytes: usize) -> Self {
        Self::with_mode(max_bytes, true)
    }

    fn with_mode(max_bytes: usize, paint: bool) -> Self {
        let mut palette = vec![pack(0, 0, 0); REGISTERS];
        for (i, &(r, g, b)) in VT340.iter().enumerate() {
            palette[i] = pack(pct(r), pct(g), pct(b));
        }
        Self {
            st: St::Data,
            args: Vec::new(),
            palette,
            color: pack(pct(80), pct(80), pct(80)),
            repeat: 1,
            x: 0,
            y: 0,
            cw: 0,
            ch: 0,
            used_w: 0,
            used_h: 0,
            px: Vec::new(),
            max_pixels: max_bytes / 4,
            paint,
            written: 0,
            max_written: max_bytes,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        if let St::Args(cmd) = self.st {
            match b {
                b'0'..=b'9' => {
                    if let Some(last) = self.args.last_mut() {
                        *last = last.saturating_mul(10).saturating_add((b - b'0') as u32);
                    }
                    return;
                }
                b';' => {
                    if self.args.len() < 8 {
                        self.args.push(0);
                    }
                    return;
                }
                _ => {
                    self.command(cmd);
                    self.st = St::Data;
                }
            }
        }
        match b {
            b'#' | b'!' | b'"' => {
                self.args.clear();
                self.args.push(0);
                self.st = St::Args(b);
            }
            b'$' => self.x = 0,
            b'-' => {
                self.x = 0;
                self.y = self.y.saturating_add(6);
            }
            0x3f..=0x7e => {
                let n = std::mem::replace(&mut self.repeat, 1);
                self.sixel(b - 0x3f, n);
            }
            _ => {}
        }
    }

    fn command(&mut self, cmd: u8) {
        let a = |i: usize| self.args.get(i).copied().unwrap_or(0);
        match cmd {
            b'#' => {
                let reg = a(0) as usize % REGISTERS;
                if self.args.len() >= 5 {
                    self.palette[reg] = match a(1) {
                        1 => hls(a(2), a(3), a(4)),
                        _ => pack(pct(a(2)), pct(a(3)), pct(a(4))),
                    };
                }
                self.color = self.palette[reg];
            }
            b'!' => self.repeat = (a(0) as usize).clamp(1, MAX_DIM),
            b'"' => {
                // `"pan;pad;ph;pv`: el tamaño anunciado reserva el lienzo de una vez.
                let (w, h) = (a(2) as usize, a(3) as usize);
                if w > 0 && h > 0 {
                    self.reserve(w.min(MAX_DIM), h.min(MAX_DIM));
                }
            }
            _ => {}
        }
    }

    /// Agranda el lienzo para que quepa `w × h` (`false` si pasaría del tope).
    fn reserve(&mut self, w: usize, h: usize) -> bool {
        if w <= self.cw && h <= self.ch {
            return true;
        }
        if w > MAX_DIM || h > MAX_DIM {
            return false;
        }
        let grow = |want: usize, have: usize| if want > have { want.max(have * 2).min(MAX_DIM) } else { have };
        let (mut nw, mut nh) = (grow(w, self.cw), grow(h, self.ch));
        if nw * nh > self.max_pixels {
            // Con el salto no entra: lo justo en el lado que no crece y lo más que entra en el que
            // crece (si no, cada columna nueva volvería a copiar el lienzo entero).
            (nw, nh) = (w.max(self.cw), h.max(self.ch));
            if nw * nh > self.max_pixels {
                return false;
            }
            if w > self.cw {
                nw = (self.max_pixels / nh).min(MAX_DIM).max(nw);
            }
            if h > self.ch {
                nh = (self.max_pixels / nw).min(MAX_DIM).max(nh);
            }
        }
        // Reservar y copiar también cuesta: cuenta contra el presupuesto (igual al medir).
        self.written = self.written.saturating_add(nw * nh);
        if self.paint {
            let mut px = vec![0u32; nw * nh];
            for row in 0..self.ch {
                px[row * nw..row * nw + self.cw].copy_from_slice(&self.px[row * self.cw..(row + 1) * self.cw]);
            }
            self.px = px;
        }
        self.cw = nw;
        self.ch = nh;
        true
    }

    /// `n` columnas iguales desde la posición actual; `bits`: el bit 0 es la fila de arriba.
    fn sixel(&mut self, bits: u8, n: usize) {
        let (x0, y0) = (self.x, self.y);
        self.x = self.x.saturating_add(n);
        if bits == 0 {
            return;
        }
        // Filas que hacen falta: hasta el bit encendido más bajo de la banda.
        let rows = 8 - bits.leading_zeros() as usize;
        let x1 = self.x.min(MAX_DIM);
        if x0 >= x1 || self.written >= self.max_written || !self.reserve(x1, (y0 + rows).min(MAX_DIM)) {
            return;
        }
        self.written = self.written.saturating_add((x1 - x0) * bits.count_ones() as usize);
        for bit in 0..rows {
            if bits & (1 << bit) == 0 {
                continue;
            }
            let y = y0 + bit;
            if y >= self.ch {
                break;
            }
            if self.paint {
                self.px[y * self.cw + x0..y * self.cw + x1].fill(self.color);
            }
            self.used_h = self.used_h.max(y + 1);
            self.used_w = self.used_w.max(x1);
        }
    }

    /// La imagen pintada (`None` si quedó vacía).
    pub fn finish(mut self) -> Option<Rgba> {
        if let St::Args(cmd) = self.st {
            self.command(cmd);
        }
        let (w, h) = (self.used_w, self.used_h);
        if w == 0 || h == 0 {
            return None;
        }
        let mut rgba = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            for &p in &self.px[row * self.cw..row * self.cw + w] {
                rgba.extend_from_slice(&p.to_le_bytes());
            }
        }
        Some(Rgba { w: w as u32, h: h as u32, rgba })
    }

    /// Ancho y alto que tendrá la imagen, sin pintarla.
    fn size(&self) -> Option<(u32, u32)> {
        (self.used_w > 0 && self.used_h > 0).then_some((self.used_w as u32, self.used_h as u32))
    }
}

/// Decodifica un sixel entero (lo que va entre `q` y el ST).
pub fn decode(data: &[u8], max_bytes: usize) -> Option<Rgba> {
    let mut d = Decoder::new(max_bytes);
    d.feed(data);
    d.finish()
}

/// El tamaño que dará [`decode`] con los mismos datos, sin reservar ni pintar.
pub fn measure(data: &[u8], max_bytes: usize) -> Option<(u32, u32)> {
    let mut d = Decoder::with_mode(max_bytes, false);
    d.feed(data);
    if let St::Args(cmd) = d.st {
        d.command(cmd);
    }
    d.size()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1 << 20;

    fn at(img: &Rgba, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.w + x) * 4) as usize;
        img.rgba[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn colors_rgb_and_hls() {
        // Registro 1 rojo (RGB), 2 verde (HLS: el tono 240 de DEC) y 3 azul (HLS 0).
        let img = decode(b"#1;2;100;0;0#2;1;240;50;100#3;1;0;50;100#1~#2~#3~", MIB).unwrap();
        assert_eq!((img.w, img.h), (3, 6));
        assert_eq!(at(&img, 0, 0), [255, 0, 0, 255]);
        assert_eq!(at(&img, 1, 5), [0, 255, 0, 255]);
        assert_eq!(at(&img, 2, 3), [0, 0, 255, 255]);
        // Elegir un registro sin definirlo usa la paleta del VT340 (el 1 es azul).
        let img = decode(b"#1~", MIB).unwrap();
        assert_eq!(at(&img, 0, 0), [51, 51, 204, 255]);
    }

    #[test]
    fn repeat_and_partial_bits() {
        // `!5@`: cinco columnas con solo la fila de arriba (bit 0); `A` (bit 1): la segunda fila.
        let img = decode(b"#0;2;100;100;100!5@A", MIB).unwrap();
        assert_eq!((img.w, img.h), (6, 2));
        assert_eq!(at(&img, 4, 0), [255, 255, 255, 255]);
        assert_eq!(at(&img, 4, 1)[3], 0, "bit apagado: transparente");
        assert_eq!(at(&img, 5, 1), [255, 255, 255, 255]);
        assert_eq!(at(&img, 5, 0)[3], 0);
    }

    #[test]
    fn several_bands_and_carriage_return() {
        // Banda 1: dos columnas rojas; `$` vuelve y pinta encima la primera en verde; `-` baja.
        let img = decode(b"#1;2;100;0;0~~$#2;2;0;100;0~-#1~", MIB).unwrap();
        assert_eq!((img.w, img.h), (2, 12));
        assert_eq!(at(&img, 0, 0), [0, 255, 0, 255]);
        assert_eq!(at(&img, 1, 0), [255, 0, 0, 255]);
        assert_eq!(at(&img, 0, 6), [255, 0, 0, 255]);
        assert_eq!(at(&img, 1, 6)[3], 0);
    }

    #[test]
    fn raster_attributes_and_chunks_give_the_same_image() {
        let data: &[u8] = b"\"1;1;40;12#5;2;10;20;30!40~-!40~";
        let whole = decode(data, MIB).unwrap();
        assert_eq!((whole.w, whole.h), (40, 12));
        let mut d = Decoder::new(MIB);
        for c in data.chunks(3) {
            d.feed(c);
        }
        assert_eq!(d.finish().unwrap(), whole);
    }

    #[test]
    fn garbage_and_huge_sizes_do_not_blow_up() {
        assert_eq!(decode(b"", MIB), None);
        assert_eq!(decode(b"-$-!99", MIB), None);
        assert_eq!(decode(b"\x00\x01zz\xff###;;;;;;;;;;;;;;;;!", MIB).map(|i| i.w), Some(2));
        // Repetición y tamaño anunciado enormes: quedan dentro de los topes.
        let img = decode(b"\"1;1;999999;999999!4294967299~", 4 * MIB).unwrap();
        assert!(img.w as usize <= MAX_DIM && img.rgba.len() <= 4 * MIB);
        // Muchas bandas: no pasa del lado máximo (lo de abajo se recorta).
        let img = decode(&b"~-".repeat(100_000), MIB).unwrap();
        assert!(img.h as usize <= MAX_DIM && img.rgba.len() <= MIB, "{}x{}", img.w, img.h);
        // Ancho que no entra en el tope de bytes: se corta, no revienta.
        let img = decode(b"!4000~-!4000~-!4000~", 100_000).unwrap();
        assert!(img.rgba.len() <= 100_000);
        // Números que desbordan no hacen pánico.
        assert!(decode(b"#99999999999999999999;2;999;999;999~", MIB).is_some());
    }

    #[test]
    fn measure_matches_decode() {
        let cases: [&[u8]; 6] = [
            b"#1~~$#2~-#1~",
            b"\"1;1;40;12!40~-!40~",
            b"!5@A",
            b"-$-!99",
            b"!4000~-!4000~-!4000~",
            b"\"1;1;999999;999999!4294967299~",
        ];
        for c in cases {
            for max in [100_000, MIB] {
                assert_eq!(measure(c, max), decode(c, max).map(|i| (i.w, i.h)), "{:?}", String::from_utf8_lossy(c));
            }
        }
    }

    #[test]
    fn growing_one_column_at_a_time_past_the_limit_is_cheap() {
        // El escenario de la revisión: un lienzo grande anunciado y después de a una columna.
        let mut data = b"\"1;1;5000;3000#1;2;100;0;0!5000~".to_vec();
        data.extend_from_slice(&[b'~'; 700]);
        let t0 = std::time::Instant::now();
        let img = decode(&data, 64 << 20).unwrap();
        assert!(t0.elapsed() < std::time::Duration::from_secs(3), "{:?}", t0.elapsed());
        assert_eq!((img.h, img.w >= 5000), (6, true));
        assert_eq!(measure(&data, 64 << 20), Some((img.w, img.h)));
        // Lo mismo sin el raster: crece duplicando y tampoco se arrastra.
        let mut data = b"#1;2;100;0;0!3000~".to_vec();
        data.extend_from_slice(&b"-".repeat(400));
        data.extend_from_slice(&b"~".repeat(2000));
        let t0 = std::time::Instant::now();
        let img = decode(&data, 16 << 20).unwrap();
        assert!(t0.elapsed() < std::time::Duration::from_secs(3), "{:?}", t0.elapsed());
        assert_eq!(measure(&data, 16 << 20), Some((img.w, img.h)));
    }

    #[test]
    fn pixel_budget_stops_endless_overdraw() {
        // Una columna de 100 px repintada 100.000 veces con `$`: el presupuesto (4× el tope) corta.
        let mut data = b"#1;2;100;0;0".to_vec();
        data.extend_from_slice(&b"!100~$".repeat(100_000));
        let mut d = Decoder::new(MIB);
        d.feed(&data);
        assert!(d.written <= MIB + 600, "{}", d.written);
        assert_eq!(d.finish().map(|i| (i.w, i.h)), Some((100, 6)));
    }
}
