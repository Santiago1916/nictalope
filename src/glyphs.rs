//! Ligaduras y emoji a color en la grilla (`[font] ligatures` y `[font] color_emoji`).
//!
//! # Decisión
//!
//! Antes de sumar un shaper o un atlas propio se evaluó lo que ya trae egui/epaint 0.37:
//!
//! - **Shaping**: epaint shapea cada texto con `harfrust` (port de HarfBuzz) sobre `skrifa`, con
//!   las features por defecto de OpenType (`liga`, `clig`, `calt`...). La grilla pinta el texto ASCII
//!   contiguo del mismo color como un solo bloque (`painter.text`), así que dentro de ese bloque
//!   las ligaduras se aplican solas. Fira Code, JetBrains Mono y Cascadia Code las hacen con `calt`
//!   y glifos espaciadores: no cambian el número de glifos ni el avance, y la flecha de `->` ocupa
//!   justo sus dos celdas sin desalinear la grilla. Por eso, hasta ahora, con una de esas fuentes las
//!   ligaduras salían a medias (solo dentro de cada bloque) y no había forma de apagarlas.
//! - **Color**: con su feature `color_fonts`, epaint rasteriza glifos `sbix` (Apple Color Emoji),
//!   `CBDT` (Noto Color Emoji) y `COLR` (Segoe UI Emoji) con `vello_cpu`, los guarda en su atlas RGBA
//!   y no los tiñe con el color del texto. Solo suma la crate `glifo` (ya estaba en `Cargo.lock`) y
//!   ~440 KB al binario de release (14,38 → 14,82 MB medido en macOS arm64).
//!
//! Con eso, `swash`, `cosmic-text` o `rustybuzz` + un atlas propio sobran: serían un segundo shaper
//! y un segundo rasterizador para lo mismo. Este módulo solo controla los dos:
//!
//! - **Ligaduras apagadas** (por defecto): antes de dar la fuente a egui, las features `liga`, `clig`
//!   y `calt` de su `GSUB` se quedan sin lookups ([`without_ligatures`]); el resto del `GSUB`
//!   (marcas, formas locales) sigue igual. La grilla se ve celda a celda, como en una terminal
//!   clásica. Costo por cuadro: cero (se parchea una vez, al instalar la fuente).
//! - **Ligaduras encendidas**: la fuente va tal cual y egui las dibuja dentro de cada bloque. El
//!   cursor y la selección siguen celda a celda (el cursor de bloque tapa su celda y redibuja ese
//!   carácter, como en kitty o WezTerm). Un bloque se corta donde cambia el color, así que una
//!   ligadura nunca une celdas de colores distintos.
//! - **Emoji a color** (encendido por defecto, ver el costo abajo): la fuente de emoji del sistema
//!   va en una familia aparte ([`EMOJI_FAMILY`]) y solo los caracteres con presentación emoji
//!   ([`is_emoji_presentation`]: 👍 🚀 ✅...) se pintan con ella, centrados en sus dos celdas
//!   (`WIDE_CHAR`) y achicados para no salirse ([`fit_scale`]). Los símbolos de los agentes
//!   (⏺ ✻ ⎿ ● ✓) no tienen presentación emoji y salen con la fuente de siempre. Sin fuente de
//!   emoji en el sistema queda el emoji monocromo de hoy. La de macOS pesa ~190 MB: se mapea en
//!   memoria en vez de leerse (solo se cargan las páginas que se usan). Solo se mapean las de
//!   carpetas que el usuario no puede escribir; una en `~/.local/share/fonts` se lee entera, para
//!   que pisarla con la app abierta no la tumbe con `SIGBUS` ([`load_emoji_font`]).
//! - **Fuentes rotas**: el recorrido del `GSUB` tiene un tope de trabajo y aritmética sin
//!   desbordes, así que una fuente corrupta no cuelga ni tumba la instalación de fuentes.
//!
//! Costo: en el cuadro, una búsqueda binaria por cada carácter no ASCII y una consulta del ancho
//! del emoji por panel; cada emoji se rasteriza una sola vez por tamaño (luego sale del atlas).
//! Medido en un panel de 108×32 con emoji: el pintado del panel no cambia más allá del ruido
//! (~0,5 ms en debug, con y sin color), y la memoria tampoco (el mapeo no copia la fuente). Por
//! eso el emoji a color va encendido por defecto.
//!
//! No cubre: emoji de texto con selector de variación (`❤️` = U+2764 + U+FE0F, que alacritty mide
//! de una celda) ni secuencias ZWJ (👩‍💻), que alacritty guarda en varias celdas.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{self, FontFamily, FontId, Vec2};
use eframe::epaint::text::FontData;

/// Familia de egui con la fuente de emoji a color delante (y, detrás, las de la grilla).
pub const EMOJI_FAMILY: &str = "nictalope-emoji";

/// Features de `GSUB` que forman ligaduras y que se apagan con `ligatures = false`.
const LIGATURE_FEATURES: [&[u8; 4]; 3] = [b"liga", b"clig", b"calt"];

/// Si la familia [`EMOJI_FAMILY`] tiene una fuente a color (lo decide `install_fonts`).
static COLOR_EMOJI: AtomicBool = AtomicBool::new(false);

pub fn set_color_emoji(on: bool) {
    COLOR_EMOJI.store(on, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------------------------
// Ligaduras: parche de la tabla GSUB.

fn be16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn be32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// Tope de registros que se miran al parchear una fuente: una fuente rota (o hecha a propósito)
/// podría declarar 4096 × 65535 sustituciones y colgar la instalación de fuentes.
const MAX_GSUB_WORK: usize = 1 << 16;

/// `base + n`, o `None` si se pasa de `usize` (en 32 bits, con offsets de 32 bits, puede pasar).
fn add(base: usize, n: usize) -> Option<usize> {
    base.checked_add(n)
}

/// `base + fixed + size * i`, sin desbordar.
fn rec_at(base: usize, fixed: usize, size: usize, i: usize) -> Option<usize> {
    add(base, fixed)?.checked_add(size.checked_mul(i)?)
}

/// Dónde empieza cada cara del archivo (una `.ttc` trae varias; una `.ttf`, una).
fn face_offsets(b: &[u8]) -> Vec<usize> {
    if b.get(0..4) == Some(b"ttcf") {
        let n = be32(b, 8).unwrap_or(0).min(256);
        (0..n).filter_map(|i| be32(b, 12 + 4 * i)).collect()
    } else {
        vec![0]
    }
}

/// Posición de una tabla (`GSUB`, `cmap`...) de la cara que empieza en `face`.
fn table(b: &[u8], face: usize, tag: &[u8; 4]) -> Option<usize> {
    let n = be16(b, add(face, 4)?)?;
    (0..n)
        .map_while(|i| rec_at(face, 12, 16, i))
        .find(|&rec| b.get(rec..rec.saturating_add(4)) == Some(tag.as_slice()))
        .and_then(|rec| be32(b, add(rec, 8)?))
}

/// Tablas `Feature` de ligadura de un `GSUB`: (tag, posición absoluta de la tabla).
///
/// Mira a lo sumo [`MAX_GSUB_WORK`] registros en total; lo que quede más allá no se apaga (una
/// fuente de verdad tiene unos cientos).
fn ligature_tables(b: &[u8], gsub: usize) -> Vec<([u8; 4], usize)> {
    let mut out = Vec::new();
    let mut work = 0usize;
    let Some(list) = add(gsub, 6).and_then(|at| be16(b, at)).and_then(|o| add(gsub, o)) else { return out };
    let count = be16(b, list).unwrap_or(0);
    let mut tag_of_index = Vec::with_capacity(count);
    for i in 0..count {
        work += 1;
        let Some(rec) = rec_at(list, 2, 6, i) else { break };
        let tag: Option<[u8; 4]> = b.get(rec..rec.saturating_add(4)).and_then(|t| t.try_into().ok());
        let tag = tag.filter(|t| LIGATURE_FEATURES.contains(&t));
        tag_of_index.push(tag);
        if let (Some(t), Some(at)) = (tag, add(rec, 4).and_then(|at| be16(b, at)).and_then(|o| add(list, o))) {
            out.push((t, at));
        }
    }
    // GSUB 1.1 (fuentes variables): `FeatureVariations` cambia una feature por otra tabla según
    // la instancia; esas tablas alternativas también se apagan.
    let minor = add(gsub, 2).and_then(|at| be16(b, at)).unwrap_or(0);
    let variations = if minor >= 1 { add(gsub, 10).and_then(|at| be32(b, at)).filter(|&o| o != 0) } else { None };
    let Some(fv) = variations.and_then(|o| add(gsub, o)) else { return out };
    let n = add(fv, 4).and_then(|at| be32(b, at)).unwrap_or(0);
    for i in 0..n {
        work += 1;
        if work > MAX_GSUB_WORK {
            return out;
        }
        let subst = rec_at(fv, 8 + 4, 8, i).and_then(|at| be32(b, at)).filter(|&o| o != 0).and_then(|o| add(fv, o));
        let Some(subst) = subst else { continue };
        let m = add(subst, 4).and_then(|at| be16(b, at)).unwrap_or(0);
        for j in 0..m {
            work += 1;
            if work > MAX_GSUB_WORK {
                return out;
            }
            let Some(rec) = rec_at(subst, 6, 6, j) else { break };
            let idx = be16(b, rec);
            let alt = add(rec, 2).and_then(|at| be32(b, at)).and_then(|o| add(subst, o));
            let (Some(idx), Some(alt)) = (idx, alt) else { continue };
            if let Some(Some(t)) = tag_of_index.get(idx) {
                out.push((*t, alt));
            }
        }
    }
    out
}

/// Features de ligadura que la fuente sí aplica (con al menos un lookup), sin repetir.
#[cfg(test)]
pub fn ligature_features(b: &[u8]) -> Vec<[u8; 4]> {
    let mut tags = Vec::new();
    for face in face_offsets(b) {
        let Some(gsub) = table(b, face, b"GSUB") else { continue };
        for (tag, feature) in ligature_tables(b, gsub) {
            if add(feature, 2).and_then(|at| be16(b, at)).unwrap_or(0) > 0 && !tags.contains(&tag) {
                tags.push(tag);
            }
        }
    }
    tags
}

/// La fuente sin ligaduras: `liga`, `clig` y `calt` quedan sin lookups en todas sus caras.
///
/// No se borran ni se renombran (el orden de la `FeatureList` se mantiene y harfrust las sigue
/// encontrando): solo dejan de hacer algo. Los checksums de las tablas no se recalculan; ni skrifa
/// ni harfrust los validan. Una fuente sin `GSUB` (o que no se entiende) vuelve tal cual.
pub fn without_ligatures(mut b: Vec<u8>) -> Vec<u8> {
    for face in face_offsets(&b) {
        let Some(gsub) = table(&b, face, b"GSUB") else { continue };
        for (_, feature) in ligature_tables(&b, gsub) {
            // Feature = featureParamsOffset (u16) + lookupIndexCount (u16) + índices.
            let Some(range) = add(feature, 2).zip(add(feature, 4)) else { continue };
            if let Some(count) = b.get_mut(range.0..range.1) {
                count.copy_from_slice(&[0, 0]);
            }
        }
    }
    b
}

// ---------------------------------------------------------------------------------------------
// Emoji a color.

/// Fuentes de emoji a color de cada sistema, en orden de preferencia.
pub fn emoji_font_candidates() -> Vec<PathBuf> {
    let fixed: &[&str] = if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/Apple Color Emoji.ttc"]
    } else if cfg!(windows) {
        &["C:\\Windows\\Fonts\\seguiemj.ttf"]
    } else {
        &[
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto/NotoColorEmoji.ttf",
            "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto-color-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/TTF/NotoColorEmoji.ttf",
            "/usr/share/fonts/truetype/NotoColorEmoji.ttf",
        ]
    };
    fixed.iter().map(PathBuf::from).collect()
}

/// Carpetas donde buscar si ninguna ruta fija existe (Linux: cada distro la pone en otro lado).
/// Es lo que lee fontconfig, sin lanzar `fc-list`. Las del usuario (`~/.local/share/fonts`,
/// `~/.fonts`) también cuentan, pero una fuente de ahí se lee entera, no se mapea
/// ([`load_emoji_font`]).
pub fn emoji_search_dirs() -> Vec<PathBuf> {
    if cfg!(any(target_os = "macos", windows)) {
        return Vec::new();
    }
    let mut out = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
    if let Some(home) = dirs::home_dir() {
        out.push(home.join(".local/share/fonts"));
        out.push(home.join(".fonts"));
    }
    out
}

/// Nombres de archivo de fuentes de emoji a color que se reconocen al buscar en carpetas.
fn is_emoji_font_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.starts_with("notocoloremoji") || n == "seguiemj.ttf" || n.starts_with("twemoji"))
        && (n.ends_with(".ttf") || n.ends_with(".otf"))
}

/// La primera fuente de emoji que exista: primero las rutas fijas, después una búsqueda poco
/// profunda (hasta dos subcarpetas) en las carpetas de fuentes. Corre al instalar las fuentes, nunca en el cuadro.
pub fn find_emoji_font(candidates: &[PathBuf], search_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Some(p) = candidates.iter().find(|p| p.is_file()) {
        return Some(p.clone());
    }
    fn walk(dir: &Path, depth: usize) -> Option<PathBuf> {
        let mut entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
        entries.sort();
        let is_font = |p: &&PathBuf| p.is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(is_emoji_font_name);
        if let Some(f) = entries.iter().find(is_font) {
            return Some(f.clone());
        }
        if depth == 0 {
            return None;
        }
        entries.iter().filter(|p| p.is_dir()).find_map(|p| walk(p, depth - 1))
    }
    search_dirs.iter().find_map(|d| walk(d, 2))
}

/// Carpetas de fuentes que solo el sistema escribe: lo único que se mapea en memoria.
///
/// Un archivo mapeado que alguien trunca en el lugar (un `cp` encima, por ejemplo) hace caer la
/// app con `SIGBUS` la próxima vez que se lee un emoji. `/System/Library/Fonts` es de solo lectura
/// en macOS (SIP) y `/usr/share/fonts` es del gestor de paquetes, que reemplaza los archivos con
/// `rename` (el mapeo sigue viendo el viejo). `/Library/Fonts` o `/usr/local` no entran: en macOS
/// los puede escribir cualquier administrador o Homebrew. En Windows no hace falta: el sistema
/// no deja truncar un archivo mientras está mapeado.
const SYSTEM_FONT_DIRS: [&str; 2] = ["/System/Library/Fonts/", "/usr/share/fonts/"];

/// Tope para las fuentes que se leen enteras (Noto Color Emoji pesa ~10 MB; Twemoji, ~2 MB).
const MAX_READ_FONT: u64 = 64 << 20;

/// ¿Se puede mapear esta ruta (ya resuelta, sin enlaces)? Solo bajo [`SYSTEM_FONT_DIRS`].
fn is_system_font_path(canonical: &Path) -> bool {
    let Some(s) = canonical.to_str() else { return false };
    if s.contains("/../") || s.contains("\\..\\") {
        return false;
    }
    // En Windows, `canonicalize` antepone `\\?\` y las mayúsculas no cuentan.
    let win = s.strip_prefix("\\\\?\\").unwrap_or(s).to_ascii_lowercase();
    SYSTEM_FONT_DIRS.iter().any(|dir| s.starts_with(dir)) || win.starts_with(WINDOWS_FONT_DIR)
}

/// La carpeta de fuentes de Windows (la única que se mapea ahí), en minúsculas.
const WINDOWS_FONT_DIR: &str = "c:\\windows\\fonts\\";

/// Si la fuente se mapea en vez de leerse: carpeta del sistema y, en Unix, dueño root y sin
/// permiso de escritura para nadie más (aunque esté en `/usr/share/fonts`).
fn should_map(path: &Path) -> bool {
    let Ok(canonical) = path.canonicalize() else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if !is_system_font_path(&canonical) {
            return false;
        }
        let Ok(meta) = std::fs::metadata(&canonical) else { return false };
        meta.uid() == 0 && meta.mode() & 0o022 == 0
    }
    #[cfg(not(unix))]
    is_system_font_path(&canonical)
}

/// Abre la fuente de emoji. La del sistema se mapea sin copiarla (la de macOS pesa ~190 MB y solo
/// se lee lo que se usa); cualquier otra (p. ej. en `~/.local/share/fonts`) se lee entera, con un
/// tope de [`MAX_READ_FONT`].
pub fn load_emoji_font(path: &Path) -> Option<FontData> {
    let file = std::fs::File::open(path).ok()?;
    let blob: Blob = if should_map(path) {
        // SAFETY: `should_map` solo deja pasar fuentes en carpetas que el usuario no puede
        // escribir (ver `SYSTEM_FONT_DIRS`), con dueño root y sin escritura para el grupo ni el
        // resto: nadie fuera del sistema puede truncarlas mientras están mapeadas. Las
        // actualizaciones del sistema las reemplazan con `rename`, y el mapeo sigue en el
        // archivo viejo. En Windows el sistema no deja truncar un archivo mapeado.
        Arc::new(unsafe { memmap2::Mmap::map(&file) }.ok()?)
    } else {
        if file.metadata().ok()?.len() > MAX_READ_FONT {
            return None;
        }
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_READ_FONT + 1), &mut bytes).ok()?;
        if bytes.len() as u64 > MAX_READ_FONT {
            return None;
        }
        Arc::new(bytes)
    };
    if (*blob).as_ref().len() < 12 {
        return None;
    }
    Some(FontData::from_blob(blob, 0))
}

/// Los bytes de una fuente, mapeados o en memoria (el `Blob` que pide epaint).
type Blob = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// Rangos con `Emoji_Presentation=Yes` (Unicode 15.1, `emoji-data.txt`): los que se ven como
/// emoji sin selector de variación y que alacritty mide de dos celdas.
const EMOJI_PRESENTATION: &[(u32, u32)] = &[
    (0x231A, 0x231B),
    (0x23E9, 0x23EC),
    (0x23F0, 0x23F0),
    (0x23F3, 0x23F3),
    (0x25FD, 0x25FE),
    (0x2614, 0x2615),
    (0x2648, 0x2653),
    (0x267F, 0x267F),
    (0x2693, 0x2693),
    (0x26A1, 0x26A1),
    (0x26AA, 0x26AB),
    (0x26BD, 0x26BE),
    (0x26C4, 0x26C5),
    (0x26CE, 0x26CE),
    (0x26D4, 0x26D4),
    (0x26EA, 0x26EA),
    (0x26F2, 0x26F3),
    (0x26F5, 0x26F5),
    (0x26FA, 0x26FA),
    (0x26FD, 0x26FD),
    (0x2705, 0x2705),
    (0x270A, 0x270B),
    (0x2728, 0x2728),
    (0x274C, 0x274C),
    (0x274E, 0x274E),
    (0x2753, 0x2755),
    (0x2757, 0x2757),
    (0x2795, 0x2797),
    (0x27B0, 0x27B0),
    (0x27BF, 0x27BF),
    (0x2B1B, 0x2B1C),
    (0x2B50, 0x2B50),
    (0x2B55, 0x2B55),
    (0x1F004, 0x1F004),
    (0x1F0CF, 0x1F0CF),
    (0x1F18E, 0x1F18E),
    (0x1F191, 0x1F19A),
    (0x1F1E6, 0x1F1FF),
    (0x1F201, 0x1F201),
    (0x1F21A, 0x1F21A),
    (0x1F22F, 0x1F22F),
    (0x1F232, 0x1F236),
    (0x1F238, 0x1F23A),
    (0x1F250, 0x1F251),
    (0x1F300, 0x1F320),
    (0x1F32D, 0x1F335),
    (0x1F337, 0x1F37C),
    (0x1F37E, 0x1F393),
    (0x1F3A0, 0x1F3CA),
    (0x1F3CF, 0x1F3D3),
    (0x1F3E0, 0x1F3F0),
    (0x1F3F4, 0x1F3F4),
    (0x1F3F8, 0x1F43E),
    (0x1F440, 0x1F440),
    (0x1F442, 0x1F4FC),
    (0x1F4FF, 0x1F53D),
    (0x1F54B, 0x1F54E),
    (0x1F550, 0x1F567),
    (0x1F57A, 0x1F57A),
    (0x1F595, 0x1F596),
    (0x1F5A4, 0x1F5A4),
    (0x1F5FB, 0x1F64F),
    (0x1F680, 0x1F6C5),
    (0x1F6CC, 0x1F6CC),
    (0x1F6D0, 0x1F6D2),
    (0x1F6D5, 0x1F6D7),
    (0x1F6DC, 0x1F6DF),
    (0x1F6EB, 0x1F6EC),
    (0x1F6F4, 0x1F6FC),
    (0x1F7E0, 0x1F7EB),
    (0x1F7F0, 0x1F7F0),
    (0x1F90C, 0x1F93A),
    (0x1F93C, 0x1F945),
    (0x1F947, 0x1F9FF),
    (0x1FA70, 0x1FA7C),
    (0x1FA80, 0x1FA89),
    (0x1FA8F, 0x1FAC6),
    (0x1FACE, 0x1FADC),
    (0x1FADF, 0x1FAE9),
    (0x1FAF0, 0x1FAF8),
];

/// ¿Se ve como emoji por defecto? (👍 🚀 ✅ sí; ⏺ ✻ ● ✓ no).
pub fn is_emoji_presentation(c: char) -> bool {
    let c = c as u32;
    if c < 0x231A {
        return false;
    }
    EMOJI_PRESENTATION
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Cuánto achicar el emoji para que su avance (`emoji_w`) quepa en `box_w` (sus dos celdas), con
/// un margen de un 4 % para que no toque al vecino. Nunca lo agranda.
pub fn fit_scale(emoji_w: f32, box_w: f32) -> f32 {
    if emoji_w <= 0.0 || !emoji_w.is_finite() || box_w <= 0.0 {
        return 1.0;
    }
    (box_w * 0.96 / emoji_w).clamp(0.4, 1.0)
}

/// La fuente para los emoji de este cuadro, ya del tamaño que cabe en dos celdas, o `None` si el
/// emoji a color está apagado (o no hay fuente) y se pinta como siempre.
pub fn emoji_font(ctx: &egui::Context, font: &FontId, cell: Vec2) -> Option<FontId> {
    emoji_font_if(COLOR_EMOJI.load(Ordering::Relaxed), ctx, font, cell)
}

/// [`emoji_font`] con el interruptor explícito (los tests no dependen del estático global).
fn emoji_font_if(on: bool, ctx: &egui::Context, font: &FontId, cell: Vec2) -> Option<FontId> {
    if !on {
        return None;
    }
    let base = FontId::new(font.size, FontFamily::Name(EMOJI_FAMILY.into()));
    let w = ctx.fonts_mut(|f| f.glyph_width(&base, '😀'));
    Some(FontId::new(font.size * fit_scale(w, 2.0 * cell.x), base.family))
}

/// Registra [`EMOJI_FAMILY`]: la fuente de emoji a color (si `on` y el sistema tiene una) delante
/// de las de la grilla. La familia existe siempre, aunque esté apagado, para que un cuadro pintado
/// justo al cambiar la config no pida una familia que egui todavía no tiene.
pub fn install_emoji(defs: &mut egui::FontDefinitions, on: bool) {
    let mut family = defs.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let font = if on { find_emoji_font(&emoji_font_candidates(), &emoji_search_dirs()) } else { None };
    let data = font.as_deref().and_then(load_emoji_font);
    let color = data.is_some();
    if let Some(data) = data {
        defs.font_data.insert("emoji-color".into(), Arc::new(data));
        family.insert(0, "emoji-color".into());
    }
    defs.families.insert(FontFamily::Name(EMOJI_FAMILY.into()), family);
    set_color_emoji(color);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Glifos que da harfrust (el port de HarfBuzz que usa epaint, con sus features por defecto) para `text`.
    fn shape(font: &[u8], text: &str) -> Vec<u32> {
        // `Font` es dueño de sus datos (solo toma `&'static [u8]` o `Vec<u8>`): en un test, copiarlos sale barato.
        let font = harfrust::Font::new(font.to_vec(), 0).unwrap();
        let shaper = harfrust::ShaperFont::new(&font);
        let mut buf = harfrust::Buffer::new();
        buf.push_str(text);
        buf.guess_segment_properties();
        harfrust::shape(&shaper, &mut buf, harfrust::ShapeOptions::new()).unwrap();
        assert!(buf.allocation_successful());
        buf.glyph_infos().iter().map(|g| g.glyph_id).collect()
    }

    #[test]
    fn ligatures_are_detected_and_turned_off() {
        // Ubuntu (la fuente de la interfaz de egui, siempre en el árbol de cargo) une «fi» con `liga`.
        let font = epaint_default_fonts::UBUNTU_LIGHT;
        assert!(ligature_features(font).contains(b"liga"));
        assert_eq!(shape(font, "fi").len(), 1, "con liga, «fi» es un solo glifo");

        let plain = without_ligatures(font.to_vec());
        assert!(ligature_features(&plain).is_empty());
        let apart = shape(&plain, "fi");
        assert_eq!(apart, vec![shape(&plain, "f")[0], shape(&plain, "i")[0]], "sin liga, un glifo por carácter");
        // Lo demás no cambia: un texto sin ligaduras da los mismos glifos que antes.
        assert_eq!(shape(&plain, "a -> b"), shape(font, "a -> b"));
        assert_eq!(plain.len(), font.len());
    }

    #[test]
    fn fonts_without_ligatures_stay_the_same() {
        // Hack (la monoespaciada de egui) no tiene ligaduras: el parche no toca ni un byte.
        let hack = epaint_default_fonts::HACK_REGULAR;
        assert!(ligature_features(hack).is_empty());
        assert_eq!(without_ligatures(hack.to_vec()), hack);
        // Lo que no es una fuente vuelve tal cual (y no entra en pánico).
        for junk in [vec![], vec![0u8; 3], b"ttcf\0\0\0\0\xff\xff\xff\xff".to_vec(), vec![0xff; 64]] {
            assert_eq!(without_ligatures(junk.clone()), junk);
            assert!(ligature_features(&junk).is_empty());
        }
    }

    #[test]
    fn collections_patch_every_face() {
        // Una .ttc hecha a mano con dos caras que apuntan a las mismas tablas de Ubuntu.
        let ttf = epaint_default_fonts::UBUNTU_LIGHT;
        let base = 12 + 8;
        let mut ttc = b"ttcf\x00\x01\x00\x00\x00\x00\x00\x02".to_vec();
        ttc.extend_from_slice(&(base as u32).to_be_bytes());
        ttc.extend_from_slice(&(base as u32).to_be_bytes());
        // Los offsets de las tablas son absolutos dentro del archivo: se corren `base` bytes.
        let mut face = ttf.to_vec();
        for i in 0..be16(&face, 4).unwrap() {
            let at = 12 + 16 * i + 8;
            let off = be32(&face, at).unwrap() + base;
            face[at..at + 4].copy_from_slice(&(off as u32).to_be_bytes());
        }
        ttc.extend_from_slice(&face);
        assert_eq!(face_offsets(&ttc), vec![base, base]);
        assert!(ligature_features(&ttc).contains(b"liga"));
        assert!(ligature_features(&without_ligatures(ttc)).is_empty());
    }

    /// Una fuente mínima con un `GSUB` 1.1 cuyo `FeatureVariations` declara 2³² − 1 registros, 4096
    /// de ellos apuntando a una sustitución de 65535 entradas: sin tope serían ~268 millones de vueltas.
    fn hostile_gsub() -> Vec<u8> {
        let put16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_be_bytes());
        let put32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_be_bytes());
        let g = 28u32;
        let mut b = Vec::new();
        put32(&mut b, 0x0001_0000);
        put16(&mut b, 1);
        b.extend_from_slice(&[0; 6]);
        b.extend_from_slice(b"GSUB");
        put32(&mut b, 0);
        put32(&mut b, g);
        put32(&mut b, 0);
        assert_eq!(b.len(), g as usize);
        // Cabecera GSUB 1.1: scriptList, featureList (a 14), lookupList, featureVariations (a 28).
        put32(&mut b, 0x0001_0001);
        put16(&mut b, 0);
        put16(&mut b, 14);
        put16(&mut b, 0);
        put32(&mut b, 28);
        // FeatureList: una `liga` con un lookup.
        put16(&mut b, 1);
        b.extend_from_slice(b"liga");
        put16(&mut b, 8);
        put16(&mut b, 0);
        put16(&mut b, 1);
        put16(&mut b, 0);
        // FeatureVariations: count = u32::MAX; 4096 registros a la misma sustitución.
        let fv = b.len() as u32;
        put32(&mut b, 0x0001_0000);
        put32(&mut b, u32::MAX);
        let records = 4096u32;
        let subst = 8 + 8 * records;
        for _ in 0..records {
            put32(&mut b, 0);
            put32(&mut b, subst);
        }
        assert_eq!(b.len() as u32, fv + subst);
        // FeatureTableSubstitution: 65535 entradas declaradas; solo la primera existe, y apunta a
        // una tabla alternativa con un lookup.
        put32(&mut b, 0x0001_0000);
        put16(&mut b, u16::MAX);
        put16(&mut b, 0);
        put32(&mut b, 12);
        put16(&mut b, 0);
        put16(&mut b, 1);
        put16(&mut b, 0);
        b
    }

    #[test]
    fn hostile_gsub_has_a_work_cap() {
        let font = hostile_gsub();
        let t = std::time::Instant::now();
        let tables = ligature_tables(&font, 28);
        let patched = without_ligatures(font.clone());
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "tardó {:?}", t.elapsed());
        // La `liga` y su alternativa se apagan igual (están dentro del tope)...
        assert!(tables.len() >= 2 && tables.len() <= MAX_GSUB_WORK);
        assert!(ligature_features(&font).contains(b"liga"));
        assert!(ligature_features(&patched).is_empty());
        // ...y no se escribe nada fuera de las tablas `Feature`.
        assert_eq!(font.iter().zip(&patched).filter(|(a, b)| a != b).count(), 2);
    }

    #[test]
    fn offsets_never_overflow() {
        // Offsets enormes (como en 32 bits, donde `face + 12 + 16 * i` se pasaría): `None`, no pánico.
        assert_eq!(rec_at(usize::MAX - 4, 12, 16, 1), None);
        assert_eq!(rec_at(8, 2, 6, usize::MAX), None);
        assert_eq!(table(&[0, 0, 0, 0, 0xff, 0xff], usize::MAX - 2, b"GSUB"), None);
        let mut gsub = vec![0u8, 1, 0, 1, 0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 0xff, 0xff];
        gsub.resize(64, 0xff);
        assert!(ligature_tables(&gsub, usize::MAX - 8).is_empty());
        assert!(ligature_tables(&gsub, 0).is_empty());
    }

    #[test]
    fn only_system_fonts_are_mapped() {
        for p in ["/System/Library/Fonts/Apple Color Emoji.ttc", "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf"] {
            assert!(is_system_font_path(Path::new(p)), "{p} se mapea");
        }
        for p in [
            "/home/ana/.local/share/fonts/NotoColorEmoji.ttf",
            "/home/ana/.fonts/NotoColorEmoji.ttf",
            "/Library/Fonts/NotoColorEmoji.ttf",
            "/usr/local/share/fonts/NotoColorEmoji.ttf",
            "/usr/share/fontsx/NotoColorEmoji.ttf",
            "/usr/share/fonts/../../../home/ana/NotoColorEmoji.ttf",
        ] {
            assert!(!is_system_font_path(Path::new(p)), "{p} se lee entera");
        }
        assert!(is_system_font_path(Path::new(r"\\?\C:\Windows\Fonts\seguiemj.ttf")));
        assert!(is_system_font_path(Path::new(r"C:\WINDOWS\Fonts\seguiemj.ttf")));
        assert!(!is_system_font_path(Path::new(r"C:\Users\ana\AppData\Local\Microsoft\Windows\Fonts\x.ttf")));
        assert!(!is_system_font_path(Path::new(r"C:\Windows\Fonts\..\Temp\x.ttf")));
    }

    #[test]
    fn user_fonts_are_read_with_a_size_cap() {
        let tmp = std::env::temp_dir().join(format!("nictalope-glyphs-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // Una fuente del usuario (aquí, en el temporal) se lee: después se puede pisar sin riesgo.
        let font = tmp.join("NotoColorEmoji.ttf");
        std::fs::write(&font, epaint_default_fonts::HACK_REGULAR).unwrap();
        assert!(!should_map(&font), "una fuente del usuario no se mapea");
        let data = load_emoji_font(&font).expect("se lee");
        std::fs::write(&font, b"pisada").unwrap();
        assert_eq!(data.bytes(), epaint_default_fonts::HACK_REGULAR);
        // Más grande que el tope (archivo disperso, no ocupa disco): no se carga.
        if !cfg!(windows) {
            let big = std::fs::File::create(tmp.join("big.ttf")).unwrap();
            big.set_len(MAX_READ_FONT + 1).unwrap();
            assert!(load_emoji_font(&tmp.join("big.ttf")).is_none());
        }
        // Demasiado chica para ser una fuente.
        std::fs::write(tmp.join("tiny.ttf"), b"ttf").unwrap();
        assert!(load_emoji_font(&tmp.join("tiny.ttf")).is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    #[ignore = "necesita Fira Code o JetBrains Mono: NICTALOPE_LIGATURE_FONT=/ruta.ttf"]
    fn coding_font_arrow_keeps_one_glyph_per_cell() {
        let path = std::env::var("NICTALOPE_LIGATURE_FONT").expect("NICTALOPE_LIGATURE_FONT");
        let font = std::fs::read(path).unwrap();
        assert!(ligature_features(&font).contains(b"calt"));
        let joined = shape(&font, "->");
        let plain = without_ligatures(font.clone());
        let apart = shape(&plain, "->");
        // Con espaciadores: dos glifos para dos celdas, distintos de `-` y `>` sueltos.
        assert_eq!(joined.len(), 2);
        assert_ne!(joined, apart);
        assert_eq!(apart, vec![shape(&plain, "-")[0], shape(&plain, ">")[0]]);
    }

    #[test]
    fn emoji_presentation() {
        for c in ['👍', '🚀', '✅', '❌', '⭐', '🇨', '🤖', '🫶', '⌛', '⚡'] {
            assert!(is_emoji_presentation(c), "{c} es emoji");
        }
        // Los símbolos de Claude Code y compañía siguen con la fuente de la grilla.
        for c in ['a', '-', '>', '⏺', '●', '✻', '⎿', '✓', '✔', '❤', '⚠', '→', '█', '中', '©'] {
            assert!(!is_emoji_presentation(c), "{c} no es emoji por defecto");
        }
        // Ordenada y sin solapes: la búsqueda binaria lo necesita.
        assert!(EMOJI_PRESENTATION.windows(2).all(|w| w[0].1 < w[1].0 && w[0].0 <= w[0].1));
    }

    #[test]
    fn emoji_fits_in_two_cells() {
        assert_eq!(fit_scale(10.0, 20.0), 1.0);
        assert!((fit_scale(20.0, 16.0) - 0.768).abs() < 1e-4);
        assert_eq!(fit_scale(0.0, 16.0), 1.0);
        assert_eq!(fit_scale(f32::NAN, 16.0), 1.0);
        assert_eq!(fit_scale(1000.0, 16.0), 0.4);
    }

    #[test]
    fn finds_emoji_font_with_fake_paths() {
        let tmp = std::env::temp_dir().join(format!("nictalope-glyphs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let deep = tmp.join("share/fonts/truetype/noto");
        std::fs::create_dir_all(&deep).unwrap();
        let missing = tmp.join("no-existe/Apple Color Emoji.ttc");

        // Ni rutas fijas ni carpetas con la fuente.
        assert_eq!(find_emoji_font(std::slice::from_ref(&missing), std::slice::from_ref(&tmp)), None);

        // La búsqueda la encuentra dos carpetas más abajo (como /usr/share/fonts/truetype/noto) y no
        // confunde otras fuentes.
        std::fs::write(deep.join("NotoSans-Regular.ttf"), b"x").unwrap();
        std::fs::write(deep.join("NotoColorEmoji.ttf"), b"x").unwrap();
        let share = tmp.join("share/fonts");
        assert_eq!(
            find_emoji_font(std::slice::from_ref(&missing), std::slice::from_ref(&share)),
            Some(deep.join("NotoColorEmoji.ttf"))
        );
        // Cuatro carpetas más abajo ya no se busca.
        assert_eq!(find_emoji_font(&[], std::slice::from_ref(&tmp)), None);

        // Una ruta fija que existe gana a la búsqueda.
        let fixed = tmp.join("seguiemj.ttf");
        std::fs::write(&fixed, b"x").unwrap();
        assert_eq!(find_emoji_font(&[missing, fixed.clone()], &[share]), Some(fixed));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn emoji_font_names() {
        assert!(is_emoji_font_name("NotoColorEmoji.ttf"));
        assert!(is_emoji_font_name("NotoColorEmoji-Regular.ttf"));
        assert!(is_emoji_font_name("Twemoji.Mozilla.ttf"));
        assert!(!is_emoji_font_name("NotoEmoji-Regular.ttf"), "la monocroma no cuenta");
        assert!(!is_emoji_font_name("NotoColorEmoji.txt"));
    }

    #[test]
    fn color_emoji_off_paints_as_always() {
        let ctx = egui::Context::default();
        assert_eq!(emoji_font_if(false, &ctx, &FontId::monospace(13.0), egui::vec2(8.0, 16.0)), None);
    }

    #[test]
    fn system_emoji_font_loads_when_present() {
        // En CI puede no haber fuente de emoji (Linux sin Noto): entonces no hay nada que probar.
        let Some(path) = find_emoji_font(&emoji_font_candidates(), &emoji_search_dirs()) else { return };
        if cfg!(target_os = "macos") {
            assert!(should_map(&path), "Apple Color Emoji se mapea");
        }
        let data = load_emoji_font(&path).expect("se carga");
        let bytes = data.bytes();
        assert!(face_offsets(bytes).iter().any(|&f| table(bytes, f, b"cmap").is_some()));
    }
}
