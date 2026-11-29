//! Imágenes pegadas en un panel: copia privada en disco, marcadores en la pantalla y su asociación.
//!
//! Claude Code (y Codex, opencode…) no muestran la imagen que se pega: dejan un marcador como
//! `[Image #1]`. nictalope guarda su propia copia en el momento de pegar (⌃V, ⌘V o soltar un archivo)
//! y, cuando aparece en pantalla un marcador nuevo, lo asocia a esa copia para dibujar la miniatura.
//!
//! La asociación no supone que la numeración empiece en 1: el agente numera por conversación (al
//! retomar una sesión sigue desde la última). Cada imagen registrada queda «pendiente» con el número
//! más alto que se veía al pegarla, y se ata al primer marcador nuevo con un número mayor. Al cambiar
//! la sesión del agente (`/clear`, otra conversación) todo se reinicia.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Más que esto sin que aparezca su marcador: la imagen no llegó al agente (no había imagen, era un shell…).
pub const PENDING_FOR: Duration = Duration::from_secs(20);
/// Imágenes guardadas por sesión (las más viejas se borran).
pub const MAX_PER_SESSION: usize = 60;
/// Una imagen más grande que esto (en píxeles) no se copia a disco (sí se muestra su miniatura).
pub const MAX_PIXELS: usize = 50_000_000;
/// Un archivo soltado más pesado que esto no se copia.
pub const MAX_FILE_BYTES: u64 = 40 * 1024 * 1024;
/// Carpetas de sesión más viejas que esto se borran al arrancar.
pub const KEEP_FOR: Duration = Duration::from_secs(14 * 24 * 3600);
/// Tope de toda la carpeta: se borran las sesiones más viejas hasta quedar debajo.
pub const MAX_TOTAL_BYTES: u64 = 400 * 1024 * 1024;
/// Lado más largo de la miniatura que se guarda en memoria (alcanza para el tooltip en pantallas 2×).
pub const THUMB_SIDE: usize = 640;

// ------------------------------------------------------------------ marcadores

/// Un marcador de imagen en una fila de la pantalla.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    /// Columnas que ocupa, `[` y `]` incluidos.
    pub cols: Range<usize>,
    /// `[Image #3]` → 3.
    pub number: Option<u32>,
    /// `[image 640x480 PNG]` → (640, 480).
    pub dims: Option<(u32, u32)>,
}

/// Palabras que abren un marcador: `[Image #1]`, `[image 1]`, `[IMG-1]`, `[Pasted image 2]`…
const WORDS: [&str; 2] = ["image", "img"];

/// Busca los marcadores de una fila (un carácter por celda, así el índice es la columna).
pub fn find_markers(row: &str) -> Vec<Marker> {
    let chars: Vec<char> = row.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '[' {
            i += 1;
            continue;
        }
        // El `]` de cierre, cerca y sin otro `[` en el medio.
        let close = chars[i + 1..].iter().take(48).position(|c| *c == ']' || *c == '[');
        match close {
            Some(n) if chars[i + 1 + n] == ']' => {
                let inner: String = chars[i + 1..i + 1 + n].iter().collect();
                if let Some((number, dims)) = parse_inner(&inner) {
                    out.push(Marker { cols: i..i + n + 2, number, dims });
                }
                i += n + 2;
            }
            Some(n) => i += n + 1,
            None => i += 1,
        }
    }
    out
}

/// Número y tamaño de un marcador.
type Parsed = (Option<u32>, Option<(u32, u32)>);

fn parse_inner(inner: &str) -> Option<Parsed> {
    let lower = inner.trim().to_lowercase();
    let body = lower.strip_prefix("pasted ").unwrap_or(&lower);
    let rest = WORDS.iter().find_map(|w| body.strip_prefix(w))?;
    // `[images are cool]` no es un marcador: después de la palabra va un separador o nada.
    if !rest.is_empty() && !rest.starts_with([' ', '#', '-', '_', ':']) {
        return None;
    }
    let rest = rest.trim_start_matches([' ', '#', '-', '_', ':']);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    let number = (!digits.is_empty() && !after.starts_with(['x', '×'])).then(|| digits.parse().ok()).flatten();
    let dims = rest.split_whitespace().find_map(parse_dims);
    (number.is_some() || dims.is_some()).then_some((number, dims))
}

/// `640x480` o `640×480`.
fn parse_dims(token: &str) -> Option<(u32, u32)> {
    let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '×');
    let (w, h) = token.split_once('x').or_else(|| token.split_once('×'))?;
    Some((w.parse().ok().filter(|w| *w > 0)?, h.parse().ok().filter(|h| *h > 0)?))
}

// ------------------------------------------------------------------ imágenes

/// Miniatura RGBA en memoria (la textura se arma con ella).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// Lo que deja el hilo que copia la imagen.
#[derive(Clone, Debug)]
pub struct Loaded {
    /// Tamaño original.
    pub size: (u32, u32),
    /// La copia en disco (None si era demasiado grande para guardarla).
    pub path: Option<PathBuf>,
    pub thumb: Thumb,
}

#[derive(Clone, Debug)]
pub enum Shot {
    Loading,
    Ready(Loaded),
    Failed,
}

/// Las imágenes pegadas en un panel durante una sesión del agente.
#[derive(Debug, Default)]
pub struct Pasted {
    /// Sesión del agente a la que pertenecen (si se sabe).
    pub session: Option<String>,
    /// Sube con cada reinicio: los resultados de hilos viejos se descartan.
    pub generation: u64,
    pub shots: Vec<Shot>,
    /// (índice en `shots`, número más alto visto al pegarla, cuándo).
    pending: VecDeque<(usize, u32, Instant)>,
    bound: HashMap<u32, usize>,
    max_seen: u32,
    rows: HashMap<u64, Vec<Marker>>,
}

fn text_hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl Pasted {
    pub fn new(session: Option<String>) -> Self {
        Self { session, ..Default::default() }
    }

    /// Sin imágenes no hay nada que buscar en la pantalla.
    pub fn is_empty(&self) -> bool {
        self.shots.iter().all(|s| matches!(s, Shot::Failed))
    }

    /// Los marcadores de una fila, con caché por texto (la pantalla casi no cambia entre cuadros).
    pub fn markers(&mut self, row: &str) -> &[Marker] {
        if self.rows.len() > 1024 {
            self.rows.clear();
        }
        // Lo barato primero: sin `[` no hay marcador.
        let key = if row.contains('[') { text_hash(row) } else { 0 };
        self.rows.entry(key).or_insert_with(|| if key == 0 { Vec::new() } else { find_markers(row) })
    }

    /// Una imagen nueva, pegada cuando el número más alto visible era `visible_max`.
    pub fn begin(&mut self, visible_max: u32, now: Instant) -> usize {
        let floor = visible_max.max(self.max_seen).max(self.bound.keys().copied().max().unwrap_or(0));
        self.shots.push(Shot::Loading);
        let idx = self.shots.len() - 1;
        self.pending.push_back((idx, floor, now));
        idx
    }

    /// El hilo terminó: la imagen está lista o no había imagen.
    pub fn finish(&mut self, idx: usize, result: Option<Loaded>) {
        let Some(shot) = self.shots.get_mut(idx) else { return };
        match result {
            Some(l) => *shot = Shot::Ready(l),
            None => {
                *shot = Shot::Failed;
                self.pending.retain(|(i, _, _)| *i != idx);
                self.bound.retain(|_, i| *i != idx);
            }
        }
    }

    /// Ata los marcadores nuevos de la pantalla a las imágenes pendientes, en orden.
    pub fn bind(&mut self, visible: &[Marker], now: Instant) {
        self.pending.retain(|(_, _, at)| now.duration_since(*at) < PENDING_FOR);
        let mut numbers: Vec<u32> = visible.iter().filter_map(|m| m.number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        for n in &numbers {
            if self.bound.contains_key(n) {
                continue;
            }
            match self.pending.front() {
                Some(&(idx, floor, _)) if *n > floor => {
                    self.pending.pop_front();
                    self.bound.insert(*n, idx);
                }
                _ => {}
            }
        }
        // Los marcadores con tamaño (`[image 640x480 PNG]`) se atan por el tamaño, no por el número.
        for m in visible.iter().filter(|m| m.number.is_none()) {
            let Some(d) = m.dims else { continue };
            if let Some(pos) = self.pending.iter().position(|(i, _, _)| self.size_of(*i) == Some(d)) {
                self.pending.remove(pos);
            }
        }
        if let Some(n) = numbers.last() {
            self.max_seen = self.max_seen.max(*n);
        }
    }

    fn size_of(&self, idx: usize) -> Option<(u32, u32)> {
        match self.shots.get(idx)? {
            Shot::Ready(l) => Some(l.size),
            _ => None,
        }
    }

    /// La imagen de un marcador (índice en `shots`), si ya se sabe.
    pub fn shot_for(&self, m: &Marker) -> Option<usize> {
        if let Some(n) = m.number {
            return self.bound.get(&n).copied();
        }
        let d = m.dims?;
        (0..self.shots.len()).rev().find(|i| self.size_of(*i) == Some(d))
    }

    /// Otra sesión del agente: la numeración vuelve a empezar.
    pub fn reset(&mut self, session: Option<String>) {
        *self = Self { session, generation: self.generation + 1, ..Default::default() };
    }

    /// ¿Hay imágenes pegadas que todavía no tienen marcador? (el hilo aún no termina o el agente no respondió).
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

// ------------------------------------------------------------------ disco

/// `<datos>/pasted-images`.
pub fn base_dir(data: &Path) -> PathBuf {
    data.join("pasted-images")
}

/// Nombre seguro para la carpeta de una sesión.
pub fn session_dir(base: &Path, key: &str) -> PathBuf {
    let clean: String = key.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    base.join(if clean.is_empty() { "sin-sesion".to_string() } else { clean })
}

/// Crea la carpeta con permisos privados (solo el usuario).
/// También la de arriba (`pasted-images`), que guarda las de todas las sesiones.
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let private = std::fs::Permissions::from_mode(0o700);
        if let Some(parent) = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "pasted-images")) {
            std::fs::set_permissions(parent, private.clone())?;
        }
        std::fs::set_permissions(dir, private)?;
    }
    Ok(())
}

/// Escribe un archivo que solo el usuario puede leer.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(bytes)
}

/// Un nombre nuevo en la carpeta de la sesión; deja como mucho `MAX_PER_SESSION` imágenes.
pub fn next_file(dir: &Path) -> PathBuf {
    let mut files = list_files(dir);
    files.sort_by_key(|(_, t, _)| *t);
    while files.len() >= MAX_PER_SESSION {
        let (p, _, _) = files.remove(0);
        let _ = std::fs::remove_file(p);
    }
    let ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let mut n = 0;
    loop {
        let p = dir.join(format!("{ms}-{n}.png"));
        if !p.exists() {
            return p;
        }
        n += 1;
    }
}

fn list_files(dir: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (e.path(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))
        })
        .collect()
}

/// Limpieza al arrancar: fuera las sesiones viejas y, si la carpeta pesa demasiado, las más antiguas.
/// `keep` es la carpeta en uso (nunca se borra).
pub fn cleanup(base: &Path, now: SystemTime, keep: Option<&Path>) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    let mut dirs: Vec<(PathBuf, SystemTime, u64)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            let files = list_files(&e.path());
            let newest = files.iter().map(|(_, t, _)| *t).max().unwrap_or(SystemTime::UNIX_EPOCH);
            (e.path(), newest, files.iter().map(|(_, _, s)| s).sum())
        })
        .collect();
    dirs.retain(|(p, newest, _)| {
        let old = now.duration_since(*newest).is_ok_and(|age| age > KEEP_FOR);
        if old && Some(p.as_path()) != keep {
            let _ = std::fs::remove_dir_all(p);
            return false;
        }
        true
    });
    dirs.sort_by_key(|(_, t, _)| *t);
    let mut total: u64 = dirs.iter().map(|(_, _, s)| s).sum();
    for (p, _, size) in dirs {
        if total <= MAX_TOTAL_BYTES {
            break;
        }
        if Some(p.as_path()) != keep {
            let _ = std::fs::remove_dir_all(&p);
            total = total.saturating_sub(size);
        }
    }
}

// ------------------------------------------------------------------ PNG

/// PNG RGBA (compresión rápida: una captura retina no debe tardar).
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Decodifica un PNG a RGBA de 8 bits.
pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("PNG demasiado grande")?];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let px = info.width as usize * info.height as usize;
    if px > MAX_PIXELS * 2 {
        return Err("PNG demasiado grande".into());
    }
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("PNG con paleta sin expandir".into()),
    };
    Ok((info.width, info.height, rgba))
}

/// Achica (promediando cada bloque) hasta que el lado más largo quepa en `side`.
pub fn thumbnail(w: usize, h: usize, rgba: &[u8], side: usize) -> Thumb {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return Thumb { w: 1, h: 1, rgba: vec![0; 4] };
    }
    let scale = (w.max(h) as f64 / side as f64).max(1.0);
    let (tw, th) = (((w as f64 / scale).round() as usize).max(1), ((h as f64 / scale).round() as usize).max(1));
    if (tw, th) == (w, h) {
        return Thumb { w, h, rgba: rgba[..w * h * 4].to_vec() };
    }
    let mut out = Vec::with_capacity(tw * th * 4);
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut acc = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = (y * w + x) * 4;
                    for (a, v) in acc.iter_mut().zip(&rgba[p..p + 4]) {
                        *a += *v as u64;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            out.extend(acc.iter().map(|a| (a / n) as u8));
        }
    }
    Thumb { w: tw, h: th, rgba: out }
}

/// Guarda una imagen RGBA (del portapapeles) en la carpeta y arma su miniatura.
pub fn save_rgba(dir: &Path, w: usize, h: usize, rgba: &[u8]) -> Option<Loaded> {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let thumb = thumbnail(w, h, rgba, THUMB_SIDE);
    let path = (w * h <= MAX_PIXELS)
        .then(|| {
            let bytes = encode_png(w as u32, h as u32, &rgba[..w * h * 4]).ok()?;
            private_dir(dir).ok()?;
            let p = next_file(dir);
            write_private(&p, &bytes).ok()?;
            Some(p)
        })
        .flatten();
    Some(Loaded { size: (w as u32, h as u32), path, thumb })
}

/// ¿Parece una imagen por la extensión? (lo que se suelta sobre el panel).
pub fn is_image_path(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "tif" | "tiff" | "bmp")
}

/// Copia un archivo de imagen soltado. Los PNG se copian tal cual; en macOS los demás formatos se
/// convierten con `sips` (viene con el sistema). En Linux y Windows solo PNG.
pub fn save_file(dir: &Path, src: &Path) -> Option<Loaded> {
    let meta = std::fs::metadata(src).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    private_dir(dir).ok()?;
    let dest = next_file(dir);
    let bytes = std::fs::read(src).ok()?;
    let png_bytes = if bytes.starts_with(b"\x89PNG") {
        write_private(&dest, &bytes).ok()?;
        bytes
    } else if cfg!(target_os = "macos") {
        let ok = std::process::Command::new("sips")
            .args(["-s", "format", "png"])
            .arg(src)
            .arg("--out")
            .arg(&dest)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            let _ = std::fs::remove_file(&dest);
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::read(&dest).ok()?
    } else {
        return None;
    };
    let Ok((w, h, rgba)) = decode_png(&png_bytes) else {
        let _ = std::fs::remove_file(&dest);
        return None;
    };
    let thumb = thumbnail(w as usize, h as usize, &rgba, THUMB_SIDE);
    Some(Loaded { size: (w, h), path: Some(dest), thumb })
}

#[cfg(test)]
mod tests {
    use super::*;

    type Found = (Range<usize>, Option<u32>, Option<(u32, u32)>);

    fn m(row: &str) -> Vec<Found> {
        find_markers(row).into_iter().map(|m| (m.cols, m.number, m.dims)).collect()
    }

    #[test]
    fn detects_marker_forms() {
        assert_eq!(m("> [Image #1] mira esto"), vec![(2..12, Some(1), None)]);
        assert_eq!(m("[image 2]"), vec![(0..9, Some(2), None)]);
        assert_eq!(m("[IMG-3] - [IMG-4]"), vec![(0..7, Some(3), None), (10..17, Some(4), None)]);
        assert_eq!(m("[Pasted image 12]"), vec![(0..17, Some(12), None)]);
        assert_eq!(m("[Image 5]"), vec![(0..9, Some(5), None)]);
        assert_eq!(m("[img#6]"), vec![(0..7, Some(6), None)]);
        assert_eq!(m("[image 640x480 PNG]"), vec![(0..19, None, Some((640, 480)))]);
        assert_eq!(m("[Image #2 1024×768]"), vec![(0..19, Some(2), Some((1024, 768)))]);
    }

    #[test]
    fn ignores_things_that_are_not_markers() {
        assert!(m("[images are cool]").is_empty());
        assert!(m("[Image]").is_empty());
        assert!(m("[Pasted text #1 +20 lines]").is_empty());
        assert!(m("[imagination 3]").is_empty());
        assert!(m("[Image #1").is_empty());
        assert!(m("array[image[1]]").is_empty());
        assert!(m("sin corchetes Image #1").is_empty());
    }

    #[test]
    fn columns_count_cells_not_bytes() {
        // Un carácter por celda: la ñ y el emoji ocupan su índice, no sus bytes.
        assert_eq!(m("ñandú [Image #1]"), vec![(6..16, Some(1), None)]);
    }

    fn ready(p: &mut Pasted, idx: usize, size: (u32, u32)) {
        p.finish(idx, Some(Loaded { size, path: None, thumb: Thumb { w: 1, h: 1, rgba: vec![0; 4] } }));
    }

    fn marker(n: u32) -> Marker {
        Marker { cols: 0..10, number: Some(n), dims: None }
    }

    #[test]
    fn binds_new_numbers_in_order() {
        let now = Instant::now();
        let mut p = Pasted::default();
        assert!(p.is_empty());
        let a = p.begin(0, now);
        let b = p.begin(0, now);
        ready(&mut p, a, (10, 10));
        ready(&mut p, b, (20, 20));
        p.bind(&[marker(2), marker(1)], now);
        assert_eq!(p.shot_for(&marker(1)), Some(a));
        assert_eq!(p.shot_for(&marker(2)), Some(b));
        assert_eq!(p.pending(), 0);
        // Un tercero sigue la cuenta de la conversación.
        let c = p.begin(2, now);
        p.bind(&[marker(1), marker(2), marker(3)], now);
        assert_eq!(p.shot_for(&marker(3)), Some(c));
    }

    #[test]
    fn resumed_session_does_not_bind_old_markers() {
        // Al retomar, el historial ya muestra [Image #4]: la imagen nueva será la #5.
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(4, now);
        p.bind(&[marker(4)], now);
        assert_eq!(p.shot_for(&marker(4)), None);
        p.bind(&[marker(4), marker(5)], now);
        assert_eq!(p.shot_for(&marker(5)), Some(a));
    }

    #[test]
    fn failed_or_stale_pastes_do_not_bind() {
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(0, now);
        p.finish(a, None);
        assert!(p.is_empty());
        p.bind(&[marker(1)], now);
        assert_eq!(p.shot_for(&marker(1)), None);
        let b = p.begin(0, now);
        p.bind(&[marker(1)], now + PENDING_FOR + Duration::from_secs(1));
        assert_eq!(p.shot_for(&marker(1)), None);
        assert_ne!(a, b);
    }

    #[test]
    fn reset_starts_numbering_again() {
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(0, now);
        ready(&mut p, a, (10, 10));
        p.bind(&[marker(1)], now);
        let g = p.generation;
        p.reset(Some("nueva".into()));
        assert!(p.is_empty());
        assert_eq!(p.generation, g + 1);
        assert_eq!(p.shot_for(&marker(1)), None);
        let b = p.begin(0, now);
        p.bind(&[marker(1)], now);
        assert_eq!(p.shot_for(&marker(1)), Some(b));
    }

    #[test]
    fn dims_markers_match_by_size() {
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(0, now);
        ready(&mut p, a, (640, 480));
        let mk = Marker { cols: 0..19, number: None, dims: Some((640, 480)) };
        p.bind(std::slice::from_ref(&mk), now);
        assert_eq!(p.pending(), 0);
        assert_eq!(p.shot_for(&mk), Some(a));
        assert_eq!(p.shot_for(&Marker { dims: Some((1, 1)), ..mk }), None);
    }

    #[test]
    fn row_cache_returns_same_markers() {
        let mut p = Pasted::default();
        assert_eq!(p.markers("[Image #1]").len(), 1);
        assert_eq!(p.markers("[Image #1]").len(), 1);
        assert!(p.markers("nada").is_empty());
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nictalope-pasted-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn saves_private_png_and_thumbnail() {
        let base = tmp("save");
        let dir = session_dir(&base, "abc-123/../x");
        assert!(dir.ends_with("abc-123x"));
        let rgba: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 256) as u8, 10, 20, 255]).collect();
        let l = save_rgba(&dir, 40, 20, &rgba).unwrap();
        assert_eq!(l.size, (40, 20));
        let path = l.path.unwrap();
        let (w, h, back) = decode_png(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!((w, h), (40, 20));
        assert_eq!(back, rgba);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // Un archivo soltado (PNG) también se copia.
        let copy = save_file(&dir, &path).unwrap();
        assert_ne!(copy.path.as_ref(), Some(&path));
        assert_eq!(copy.size, (40, 20));
        assert!(save_file(&dir, &dir.join("no-existe.png")).is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn thumbnail_fits_and_averages() {
        let rgba: Vec<u8> = (0..4 * 2).flat_map(|i| if i % 2 == 0 { [0, 0, 0, 255] } else { [200, 200, 200, 255] }).collect();
        let t = thumbnail(4, 2, &rgba, 2);
        assert_eq!((t.w, t.h), (2, 1));
        assert_eq!(&t.rgba[..4], &[100, 100, 100, 255]);
        let same = thumbnail(4, 2, &rgba, 10);
        assert_eq!((same.w, same.h), (4, 2));
    }

    #[test]
    fn keeps_at_most_max_per_session() {
        let dir = tmp("cap");
        private_dir(&dir).unwrap();
        for i in 0..MAX_PER_SESSION + 5 {
            write_private(&dir.join(format!("{i:04}.png")), b"x").unwrap();
        }
        let _ = next_file(&dir);
        assert_eq!(list_files(&dir).len(), MAX_PER_SESSION - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_drops_old_sessions_but_keeps_current() {
        let base = tmp("cleanup");
        let (old, cur) = (base.join("vieja"), base.join("actual"));
        for d in [&old, &cur] {
            private_dir(d).unwrap();
            write_private(&d.join("1.png"), b"x").unwrap();
        }
        // Dentro de un mes, las dos son viejas: se borra la que no está en uso.
        let later = SystemTime::now() + KEEP_FOR + Duration::from_secs(3600);
        cleanup(&base, later, Some(&cur));
        assert!(!old.exists());
        assert!(cur.exists());
        // Hoy no se borra nada.
        cleanup(&base, SystemTime::now(), None);
        assert!(cur.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
