//! Tarjeta para compartir una sesión de agente: nombre, agente y modelo, duración, tokens, costo,
//! archivos tocados (solo cuántos y sus nombres, nunca el contenido) y la mascota, con el tema actual.
//!
//! La tarjeta se pinta con egui en la ventana y se recorta de una captura (`ViewportCommand::Screenshot`),
//! así usa las mismas fuentes y colores que la app sin dibujar texto a mano.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

/// Lo que muestra la tarjeta.
#[derive(Clone, Debug, Default)]
pub struct Card {
    pub name: String,
    pub agent: String,
    pub model: Option<String>,
    pub duration: Duration,
    pub tokens: Option<u64>,
    pub cost: Option<f64>,
    /// Nombres de los archivos editados (sin carpeta ni repetidos).
    pub files: Vec<String>,
    pub pet: Option<String>,
}

/// Resultado de guardar: ruta y si quedó en el portapapeles.
pub type Outcome = Result<(PathBuf, bool), String>;

/// Una tarjeta en pantalla esperando su captura.
pub struct Job {
    pub card: Card,
    /// The weekly summary instead of a session (`card.name` is then only the file name).
    pub week: Option<crate::metrics::WeekSummary>,
    pub opened: Instant,
    /// Ya se pidió la captura.
    pub requested: bool,
    pub result: Arc<Mutex<Option<Outcome>>>,
}

impl Job {
    pub fn new(card: Card) -> Self {
        Self { card, week: None, opened: Instant::now(), requested: false, result: Arc::default() }
    }

    /// The weekly summary card, saved as `name`.png.
    pub fn week(summary: crate::metrics::WeekSummary, name: String, pet: Option<String>) -> Self {
        Self { week: Some(summary), ..Self::new(Card { name, pet, ..Default::default() }) }
    }
}

/// Solo el nombre de cada archivo, en el orden en que se tocaron y sin repetir.
pub fn file_names(paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let name = p.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(p).to_string();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Los primeros `max` nombres y cuántos quedan afuera.
pub fn shown_files(names: &[String], max: usize) -> (&[String], usize) {
    let n = names.len().min(max);
    (&names[..n], names.len() - n)
}

/// `45 s`, `12 min`, `1 h 05 min`.
pub fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        _ => format!("{} h {:02} min", s / 3600, (s / 60) % 60),
    }
}

pub fn fmt_cost(c: f64) -> String {
    format!("${c:.2}")
}

/// Recorta `rect` (en pixeles) de una captura de la ventana: RGBA de arriba hacia abajo.
pub fn crop(img: &egui::ColorImage, rect: egui::Rect) -> Option<(u32, u32, Vec<u8>)> {
    let [w, h] = img.resolution();
    let x0 = (rect.min.x.round().max(0.0) as usize).min(w);
    let y0 = (rect.min.y.round().max(0.0) as usize).min(h);
    let x1 = (rect.max.x.round().max(0.0) as usize).min(w);
    let y1 = (rect.max.y.round().max(0.0) as usize).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        for px in &img.pixels()[y * w + x0..y * w + x1] {
            // La tarjeta es opaca: el alfa de la captura se ignora.
            rgba.extend_from_slice(&[px.r(), px.g(), px.b(), 255]);
        }
    }
    Some(((x1 - x0) as u32, (y1 - y0) as u32, rgba))
}

/// PNG comprimido.
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::High);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Carpeta de imágenes del sistema + `nictalope`.
pub fn default_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    dirs::picture_dir().unwrap_or_else(|| home.join("Pictures")).join("nictalope")
}

thread_local! {
    // En Linux el contenido del portapapeles vive mientras viva el `Clipboard`: se guarda aquí.
    static CLIPBOARD: std::cell::RefCell<Option<arboard::Clipboard>> = const { std::cell::RefCell::new(None) };
}

/// Copia la imagen al portapapeles; false si el sistema no deja.
pub fn copy_image(w: u32, h: u32, rgba: &[u8]) -> bool {
    CLIPBOARD.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = arboard::Clipboard::new().ok();
        }
        let Some(clip) = c.as_mut() else { return false };
        let img = arboard::ImageData { width: w as usize, height: h as usize, bytes: rgba.into() };
        clip.set_image(img).is_ok()
    })
}

/// Recorta, guarda el PNG en `dir` y lo copia al portapapeles.
pub fn save(img: &egui::ColorImage, rect_px: egui::Rect, dir: &Path, name: &str) -> Outcome {
    let (w, h, rgba) = crop(img, rect_px).ok_or_else(|| "captura vacía".to_string())?;
    let bytes = encode_png(w, h, &rgba)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = crate::record::unique_path(dir, name, "png");
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let copied = copy_image(w, h, &rgba);
    Ok((path, copied))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, ColorImage, Rect, pos2};

    #[test]
    fn only_file_names_never_paths() {
        let files = vec![
            "/home/u/repo/src/main.rs".to_string(),
            "C:\\repo\\README.md".to_string(),
            "/otra/carpeta/src/main.rs".to_string(),
            "/repo/dir/".to_string(),
        ];
        assert_eq!(file_names(&files), vec!["main.rs", "README.md", "dir"]);
        let names = file_names(&files);
        assert_eq!(shown_files(&names, 2), (&names[..2], 1));
        assert_eq!(shown_files(&names, 10).1, 0);
    }

    #[test]
    fn durations_and_costs() {
        assert_eq!(fmt_duration(Duration::from_secs(45)), "45 s");
        assert_eq!(fmt_duration(Duration::from_secs(12 * 60 + 5)), "12 min");
        assert_eq!(fmt_duration(Duration::from_secs(3600 + 5 * 60)), "1 h 05 min");
        assert_eq!(fmt_cost(1.234), "$1.23");
    }

    #[test]
    fn crops_inside_the_image() {
        let mut img = ColorImage::filled([4, 3], Color32::BLACK);
        img.pixels_mut()[4 + 1] = Color32::from_rgb(10, 20, 30); // (1, 1)
        let (w, h, rgba) = crop(&img, Rect::from_min_max(pos2(1.0, 1.0), pos2(3.0, 3.0))).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[..4], &[10, 20, 30, 255]);
        // Se recorta al borde si el rect se sale, y nada si queda vacío.
        assert_eq!(crop(&img, Rect::from_min_max(pos2(2.0, 0.0), pos2(99.0, 99.0))).map(|c| (c.0, c.1)), Some((2, 3)));
        assert!(crop(&img, Rect::from_min_max(pos2(5.0, 5.0), pos2(9.0, 9.0))).is_none());
    }

    #[test]
    fn png_round_trip() {
        let rgba: Vec<u8> = (0..6 * 4 * 4).map(|i| (i % 251) as u8).collect();
        let bytes = encode_png(6, 4, &rgba).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (6, 4));
        assert_eq!(&buf[..info.buffer_size()], &rgba[..]);
    }
}
