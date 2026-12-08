//! Utilidades generales de la ventana, fuentes, formato y watchers auxiliares.

use super::*;
use crate::notice::Kind as Notice;

/// Link OSC 8 (los que imprimen `ls --hyperlink`, gh, los agentes...) bajo un punto, con su tramo en la línea.
pub(super) fn hyperlink_at<T>(term: &alacritty_terminal::Term<T>, point: alacritty_terminal::index::Point) -> Option<Found> {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Point};
    let grid = term.grid();
    // Los links con que se marcan los prompts (shell_marks.rs) y las imágenes (graphics.rs) no son links de verdad.
    let uri = grid[point]
        .hyperlink()
        .filter(|h| !crate::shell_marks::is_ours(h.uri()) && !crate::graphics::is_ours(h.uri()))?
        .uri()
        .to_string();
    let same = |c: usize| grid[Point::new(point.line, Column(c))].hyperlink().is_some_and(|h| h.uri() == uri);
    let mut start = point.column.0;
    while start > 0 && same(start - 1) {
        start -= 1;
    }
    let mut end = point.column.0;
    while end + 1 < term.columns() && same(end + 1) {
        end += 1;
    }
    let kind = if uri.starts_with("file://") { Kind::Path } else { Kind::Url };
    let text =
        uri.strip_prefix("file://").map(|rest| rest.find('/').map(|i| rest[i..].to_string()).unwrap_or_default()).unwrap_or(uri);
    Some(Found { range: Point::new(point.line, Column(start))..=Point::new(point.line, Column(end)), text, kind })
}

pub(super) fn leaves(node: &Node) -> Vec<PaneId> {
    let mut v = Vec::new();
    node.leaves(&mut v);
    v
}

pub(super) fn build_keymap(cfg: &Config) -> Vec<(Action, Combo)> {
    let mut merged: HashMap<String, String> =
        config::default_keys(platform::IS_MAC).into_iter().map(|(a, k)| (a.to_string(), k.to_string())).collect();
    for (a, k) in &cfg.keys {
        merged.insert(a.clone(), k.clone());
    }
    let mut out = Vec::new();
    for (name, combos) in merged {
        if let Some(action) = Action::from_name(&name) {
            for c in parse_list(&combos) {
                out.push((action, c));
            }
        }
    }
    out
}

pub(super) fn install_fonts(ctx: &egui::Context, cfg: &Config) {
    let mut defs = FontDefinitions::default();
    let candidates =
        cfg.font.path.iter().filter(|p| !p.is_empty()).cloned().chain(platform::mono_fonts().iter().map(|s| s.to_string()));
    for path in candidates {
        let path = shellexpand(&path);
        if let Ok(bytes) = std::fs::read(&path) {
            // Ligaduras apagadas: la fuente va sin `liga`/`calt` (ver glyphs.rs).
            let bytes = if cfg.font.ligatures { bytes } else { crate::glyphs::without_ligatures(bytes) };
            defs.font_data.insert("term".into(), Arc::new(FontData::from_owned(bytes)));
            if let Some(mono) = defs.families.get_mut(&FontFamily::Monospace) {
                mono.insert(0, "term".into());
            }
            break;
        }
    }
    // Respaldo para símbolos que usan los agentes (⏺ ✻ ⎿ ◐ ...) y que SF Mono no trae.
    for (i, path) in platform::symbol_fonts().iter().enumerate() {
        let name = format!("symbols-{i}");
        if let Ok(bytes) = std::fs::read(path) {
            defs.font_data.insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
            for fam in [FontFamily::Monospace, FontFamily::Proportional] {
                if let Some(list) = defs.families.get_mut(&fam) {
                    list.push(name.clone());
                }
            }
        }
    }
    crate::glyphs::install_emoji(&mut defs, cfg.font.color_emoji);
    // Negrita de verdad para los títulos (va después de los respaldos, para heredarlos).
    ui_kit::install_bold(&mut defs);
    ctx.set_fonts(defs);
}

fn shellexpand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
}

/// Aclara (o oscurece, si `k` < 0) un color de forma uniforme.
pub(super) fn lift(c: Color32, k: f32) -> Color32 {
    let f = |v: u8| (v as f32 + 255.0 * k).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

pub(super) fn luminance(c: Color32) -> f32 {
    (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
}

pub(super) fn is_shell(name: &str) -> bool {
    matches!(name, "zsh" | "bash" | "fish" | "sh" | "login" | "nu")
}

/// Claude Code pone el tema de la conversación en el título, con un spinner delante. Si el título
/// es una ruta (muchos shells ponen la carpeta), queda solo el nombre de la carpeta.
pub(super) fn clean_title(t: &str) -> String {
    let t = t.trim();
    if let Some(dir) = path_title(t) {
        return dir;
    }
    t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()
}

/// La última carpeta de un título que es una ruta: `~/src/app`, `/tmp/x` o el `usuario@host: ~/src`
/// de bash. `None` si el título no es una ruta.
fn path_title(t: &str) -> Option<String> {
    let path = match t.split_once(':') {
        Some((who, rest)) if who.contains('@') && !who.contains(char::is_whitespace) => rest.trim(),
        _ => t,
    };
    let is_path = path == "~" || path.starts_with('/') || path.starts_with("~/");
    if !is_path {
        return None;
    }
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    Some(if last.is_empty() { "/".into() } else { last.into() })
}

/// El ancho en pantalla de un texto de una línea.
pub(super) fn text_width(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x
}

/// `text` si entra en `max_w`; si no, su final con `…` delante (para rutas: lo útil es el final).
/// Busca el corte por bisección, así son pocas mediciones aunque la ruta sea larga.
pub(super) fn fit_tail(ui: &egui::Ui, text: &str, font: &FontId, max_w: f32) -> String {
    if text_width(ui, text, font) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let tail = |skip: usize| -> String { std::iter::once('…').chain(chars[skip..].iter().copied()).collect() };
    // `lo` es el menor corte que entra; `hi` el mayor que no.
    let (mut hi, mut lo) = (0, chars.len());
    while lo - hi > 1 {
        let mid = (hi + lo) / 2;
        if text_width(ui, &tail(mid), font) <= max_w { lo = mid } else { hi = mid }
    }
    tail(lo)
}

/// El nombre corto de una carpeta para pestañas y tarjetas: su última parte, `~` para el home.
/// La ruta entera sigue en la barra de estado.
pub(super) fn folder_name(p: &std::path::Path) -> String {
    if dirs::home_dir().is_some_and(|h| h == p) {
        return "~".into();
    }
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| short_path(p))
}

pub(super) fn short_path(p: &std::path::Path) -> String {
    let s = p.to_string_lossy();
    match dirs::home_dir() {
        Some(h) if s.starts_with(&*h.to_string_lossy()) => format!("~{}", &s[h.to_string_lossy().len()..]),
        _ => s.into_owned(),
    }
}

pub(super) fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max.max(4) {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.max(4) - 1).collect();
        t.push('…');
        t
    }
}

pub(super) fn fmt_age(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

pub fn fmt_tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1e3),
        1_000_000..=999_999_999 => format!("{:.2}M", n as f64 / 1e6),
        _ => format!("{:.2}B", n as f64 / 1e9),
    }
}

pub(super) fn notify_done(pane: PaneId, agent: &str, title: &str) {
    let msg = if title.is_empty() { tf("notify.done", &[("agent", agent)]) } else { format!("{agent}: {}", clean_title(title)) };
    platform::notify(Notice::Done, Some(pane), "nictalope", &msg);
}

/// BMP de 32 bits sin compresión (suficiente para capturas de depuración, sin dependencias).
pub fn write_bmp(path: &std::path::Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = img.resolution();
    let data_len = w * h * 4;
    let mut out = Vec::with_capacity(54 + data_len);
    let u32le = |v: u32| v.to_le_bytes();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&u32le((54 + data_len) as u32));
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&u32le(54));
    out.extend_from_slice(&u32le(40));
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes()); // de arriba hacia abajo
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for px in img.pixels() {
        out.extend_from_slice(&[px.b(), px.g(), px.r(), px.a()]);
    }
    std::fs::write(path, out)
}

/// Lista las sesiones en segundo plano de Claude (cada 15 s si hay alguna, o cada 60 s en reposo).
pub(super) fn spawn_bg_watcher(out: Arc<std::sync::Mutex<Vec<BgSession>>>, ctx: egui::Context) {
    let _ = std::thread::Builder::new().name("nictalope-bg".into()).spawn(move || {
        let Some(claude) = platform::which("claude") else { return };
        loop {
            let list = std::process::Command::new(&claude)
                .args(["agents", "--json", "--all"])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
                .map(|v| {
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .filter(|s| s["kind"].as_str() == Some("background"))
                        .filter_map(|s| {
                            Some(BgSession {
                                id: s["id"].as_str()?.to_string(),
                                name: s["name"].as_str().unwrap_or("").to_string(),
                                state: s["state"].as_str().unwrap_or("").to_string(),
                                cwd: s["cwd"].as_str().unwrap_or("").to_string(),
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let empty = list.is_empty();
            if let Ok(mut l) = out.lock() {
                if *l.iter().map(|s| (&s.id, &s.state)).collect::<Vec<_>>()
                    != list.iter().map(|s| (&s.id, &s.state)).collect::<Vec<_>>()
                {
                    ctx.request_repaint();
                }
                *l = list;
            }
            std::thread::sleep(Duration::from_secs(if empty { 60 } else { 15 }));
        }
    });
}

/// "2 h 10 min" hasta un instante Unix.
pub(super) fn until(epoch: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let s = (epoch - now).max(0);
    let (h, m) = (s / 3600, (s % 3600) / 60);
    if h >= 24 {
        format!("{} d {} h", h / 24, h % 24)
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_titulo_ruta_queda_en_su_carpeta() {
        assert_eq!(clean_title("~/Documents/Private/nictalope"), "nictalope");
        assert_eq!(clean_title("/private/var/folders/m8/T/carrito/"), "carrito");
        assert_eq!(clean_title("santi@mac: ~/src/app"), "app");
        assert_eq!(clean_title("~"), "~");
        assert_eq!(clean_title("/"), "/");
        // Lo que no es una ruta sigue como antes: sin el spinner de Claude Code delante.
        assert_eq!(clean_title("✳ Arreglar el login"), "Arreglar el login");
        assert_eq!(clean_title("vim: notas.md"), "vim: notas.md");
        assert_eq!(clean_title(""), "");
    }

    #[test]
    fn el_nombre_de_carpeta_es_la_ultima_parte() {
        assert_eq!(folder_name(std::path::Path::new("/tmp/nictalope-ui-smoke.x/carrito")), "carrito");
        assert_eq!(folder_name(std::path::Path::new("/")), "/");
        if let Some(home) = dirs::home_dir() {
            assert_eq!(folder_name(&home), "~");
        }
    }
}
