//! Panel de Ajustes: diseños (conjuntos de tema, letra, esquinas, transparencia y mascota), y cómo
//! se guarda lo elegido en config.toml sin tocar los comentarios ni el resto del archivo.
//!
//! La interfaz está en `app/settings_view.rs`. Mientras el panel está abierto, lo que se ve es un
//! `Look` (el borrador, o el diseño bajo el ratón) aplicado encima de la config; «Guardar» escribe en
//! config.toml solo las claves que cambiaron, y «Cancelar» (o Esc) deja todo como estaba.

use crate::awake::Mode;
use crate::config::Config;
use crate::schedule::ViewConfig;
use crate::translucency;

/// Transparencia máxima del deslizador: 70 % = `[window] opacity = 0.3` (el mínimo que se lee).
pub const MAX_TRANSPARENCY: u8 = 70;

/// Lo que se puede cambiar desde el panel: lo que define cómo se ve la terminal.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub theme: String,
    pub font_size: f32,
    pub line_height: f32,
    pub corner_radius: u8,
    /// `[window] opacity`, 0.3–1.0.
    pub opacity: f32,
    pub blur: bool,
    /// Mascotas visibles; vacío = sin mascota (`[pet] enabled = false`).
    pub pets: Vec<String>,
}

impl Look {
    /// Lo que se ve ahora: la config (con el tema ya resuelto) y las mascotas elegidas.
    pub fn current(cfg: &Config, pets: Vec<String>) -> Self {
        Self {
            theme: cfg.theme.clone().unwrap_or_else(|| "nictalope".into()),
            font_size: cfg.font.size,
            line_height: cfg.font.line_height,
            corner_radius: cfg.ui.corner_radius,
            opacity: translucency::opacity(&cfg.window),
            blur: cfg.window.blur,
            pets,
        }
    }

    /// El aspecto que describe `cfg` (tal como viene de `config.toml`).
    pub fn from_file(cfg: &Config) -> Self {
        let pets = if cfg.pet.enabled { cfg.pet.kinds.clone() } else { Vec::new() };
        Self::current(cfg, pets)
    }

    /// Pone este aspecto sobre `cfg` (el tema se aplica al cargar, porque mezcla `[colors]`).
    pub fn apply(&self, cfg: &mut Config) {
        cfg.font.size = self.font_size;
        cfg.font.line_height = self.line_height;
        cfg.ui.corner_radius = self.corner_radius;
        cfg.window.opacity = self.opacity;
        cfg.window.blur = self.blur;
        cfg.pet.enabled = !self.pets.is_empty();
        if !self.pets.is_empty() {
            cfg.pet.kinds = self.pets.clone();
        }
    }

    /// Transparencia en % (0 = opaca … 70).
    pub fn transparency(&self) -> u8 {
        percent_from_opacity(self.opacity)
    }

    pub fn set_transparency(&mut self, percent: u8) {
        self.opacity = opacity_from_percent(percent);
    }
}

/// `[window] opacity` para un % de transparencia (se acota a 0–70 %).
pub fn opacity_from_percent(percent: u8) -> f32 {
    (100 - percent.min(MAX_TRANSPARENCY)) as f32 / 100.0
}

/// % de transparencia de una opacidad (redondeado, 0–70).
pub fn percent_from_opacity(opacity: f32) -> u8 {
    let o = if opacity.is_finite() { opacity.clamp(translucency::MIN_OPACITY, 1.0) } else { 1.0 };
    ((1.0 - o) * 100.0).round() as u8
}

/// Un diseño de la galería: un conjunto coherente sobre los temas incluidos.
pub struct Design {
    /// Clave estable; el nombre y la descripción salen de i18n (`design.<id>` y `design.<id>.desc`).
    pub id: &'static str,
    name: &'static str,
    desc: &'static str,
    pub theme: &'static str,
    pub font_size: f32,
    pub line_height: f32,
    pub corner_radius: u8,
    pub opacity: f32,
    pub blur: bool,
    pub pets: &'static [&'static str],
}

impl Design {
    pub fn look(&self) -> Look {
        Look {
            theme: self.theme.into(),
            font_size: self.font_size,
            line_height: self.line_height,
            corner_radius: self.corner_radius,
            opacity: self.opacity,
            blur: self.blur,
            pets: self.pets.iter().map(|p| p.to_string()).collect(),
        }
    }

    pub fn name_key(&self) -> &'static str {
        self.name
    }

    pub fn desc_key(&self) -> &'static str {
        self.desc
    }

    /// El aspecto `l` es este diseño (con margen para los decimales del archivo).
    pub fn matches(&self, l: &Look) -> bool {
        let d = self.look();
        d.theme == l.theme
            && (d.font_size - l.font_size).abs() < 0.05
            && (d.line_height - l.line_height).abs() < 0.005
            && d.corner_radius == l.corner_radius
            && percent_from_opacity(d.opacity) == percent_from_opacity(l.opacity)
            && d.blur == l.blur
            && d.pets == l.pets
    }
}

macro_rules! design {
    ($id:literal, $theme:literal, $size:literal, $lh:literal, $r:literal, $op:literal, $blur:literal, [$($pet:literal),*]) => {
        Design {
            id: $id,
            name: concat!("design.", $id),
            desc: concat!("design.", $id, ".desc"),
            theme: $theme,
            font_size: $size,
            line_height: $lh,
            corner_radius: $r,
            opacity: $op,
            blur: $blur,
            pets: &[$($pet),*],
        }
    };
}

/// La galería. El primero es el de fábrica (los valores de la plantilla de config.toml).
pub const DESIGNS: &[Design] = &[
    design!("nictalope", "nictalope", 13.0, 1.25, 6, 1.0, false, ["buho"]),
    design!("paper", "github-light", 13.5, 1.4, 10, 1.0, false, ["gato"]),
    design!("neon", "dracula", 13.0, 1.25, 12, 0.92, false, ["robot"]),
    design!("minimal", "grafito", 12.5, 1.2, 0, 1.0, false, []),
    design!("glass", "tokyo-night", 13.0, 1.3, 14, 0.7, true, ["fantasma"]),
    design!("retro", "gruvbox-dark", 14.0, 1.15, 2, 1.0, false, ["zorro"]),
    design!("nordic", "nord", 13.0, 1.4, 8, 0.88, true, ["buho"]),
    design!("pastel", "catppuccin-mocha", 13.5, 1.35, 12, 1.0, false, ["gato", "fantasma"]),
];

// ------------------------------------------------------------------ privacidad e integraciones

/// Lo de la sección «Privacidad e integraciones»: terminal rápida, API para agentes y secretos.
/// No se previsualiza (no cambia cómo se ve): se aplica al guardar.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// `[quick_terminal] enabled` y `hotkey`.
    pub quick_enabled: bool,
    pub quick_hotkey: String,
    /// `[api] enabled`, `read_other_panes` y `send_other_panes`.
    pub api_enabled: bool,
    pub api_read_other: bool,
    pub api_send_other: bool,
    pub api_create_tasks: bool,
    pub api_mcp: bool,
    /// `[secrets] mask` y `warn`.
    pub secrets_mask: bool,
    pub secrets_warn: bool,
    /// `[terminal] image_previews` e `image_strip` (en la sección «Ventana»).
    pub image_previews: bool,
    pub image_strip: bool,
    /// `[window] backdrop` (en la sección «Ventana», solo Windows 11). No va en `Look`: los diseños no
    /// lo eligen y no hay vista previa; DWM lo cambia en vivo al guardar.
    pub backdrop: translucency::Backdrop,
    /// `[notify] pet` (sección «Avisos»): vacío = la del sidebar, `"none"` = ninguna.
    pub notify_pet: String,
    /// `[notify] color_approval`, `color_done`, `color_error` y `color_info`, en el orden de `notice::Kind::ALL`.
    pub notify_colors: [String; 4],
}

impl Options {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            quick_enabled: cfg.quick_terminal.enabled,
            quick_hotkey: cfg.quick_terminal.hotkey.clone(),
            api_enabled: cfg.api.enabled,
            api_read_other: cfg.api.read_other_panes,
            api_send_other: cfg.api.send_other_panes,
            api_create_tasks: cfg.api.create_tasks,
            api_mcp: cfg.api.mcp,
            secrets_mask: cfg.secrets.mask,
            secrets_warn: cfg.secrets.warn,
            image_previews: cfg.terminal.image_previews,
            image_strip: cfg.terminal.image_strip,
            backdrop: translucency::Backdrop::parse(&cfg.window.backdrop),
            notify_pet: cfg.notify.pet.clone(),
            notify_colors: crate::notice::Kind::ALL.map(|k| k.color_hex(&cfg.notify).to_string()),
        }
    }
}

/// Alternativa sugerida al atajo de fábrica de la terminal rápida (⌃` es la terminal de VS Code).
pub const QUICK_ALTERNATIVE: &str = "alt+space";

/// Un atajo apretado en el teclado (tecla de egui y modificadores) en la forma de la config
/// (`ctrl+grave`, `alt+space`, `cmd+shift+t`). `None` sin modificador o con una tecla que no sirve.
pub fn hotkey_from_keys(key: eframe::egui::Key, m: eframe::egui::Modifiers) -> Option<String> {
    use eframe::egui::Key;
    let name = match key {
        Key::Backtick => "grave".to_string(),
        Key::Escape => return None,
        k => k.name().to_lowercase(),
    };
    let mut parts = Vec::new();
    if m.mac_cmd || (m.command && !m.ctrl) {
        parts.push("cmd");
    }
    if m.ctrl {
        parts.push("ctrl");
    }
    if m.alt {
        parts.push("alt");
    }
    if m.shift {
        parts.push("shift");
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("{}+{name}", parts.join("+")))
}

/// Un atajo de la config para mostrarlo: `⌃` ` en macOS, `Ctrl+`` en los demás.
pub fn pretty_hotkey(s: &str, mac: bool) -> String {
    let parts: Vec<String> = s
        .split('+')
        .map(|p| {
            let p = p.trim().to_lowercase();
            match (p.as_str(), mac) {
                ("ctrl" | "control", true) => "⌃".into(),
                ("alt" | "opt" | "option", true) => "⌥".into(),
                ("shift", true) => "⇧".into(),
                ("cmd" | "command" | "super" | "meta", true) => "⌘".into(),
                ("ctrl" | "control", false) => "Ctrl".into(),
                ("alt" | "opt" | "option", false) => "Alt".into(),
                ("shift", false) => "Shift".into(),
                ("cmd" | "command" | "super" | "meta", false) => "Super".into(),
                ("grave" | "backtick" | "`", _) => "`".into(),
                ("space", _) => crate::i18n::t("settings.key_space").into(),
                (k, _) => {
                    let mut c = k.chars();
                    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
                }
            }
        })
        .collect();
    parts.join(if mac { "" } else { "+" })
}

// ------------------------------------------------------------------ horario

/// Lo de la sección «Horario» que se guarda: el modo despierto (`[awake] mode` y `display`) y la
/// jornada (`[schedule_view] workday`). Los activadores se editan en `[[schedule]]`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduleOpts {
    pub awake: Mode,
    pub display: bool,
    pub workday: String,
}

impl ScheduleOpts {
    pub fn from_config(cfg: &Config) -> Self {
        Self { awake: Mode::parse(&cfg.awake.mode), display: cfg.awake.display, workday: cfg.schedule_view.workday.clone() }
    }
}

/// Cómo se escribe cada modo en `[awake] mode`.
pub fn awake_mode_value(m: Mode) -> &'static str {
    match m {
        Mode::Off => "off",
        Mode::On => "on",
        Mode::Auto => "auto",
    }
}

/// La jornada `HH:MM-HH:MM` sirve (o está vacía: entonces la vista no la dibuja).
pub fn workday_ok(s: &str) -> bool {
    s.trim().is_empty() || ViewConfig { workday: s.trim().into(), ..Default::default() }.workday().is_some()
}

/// Como `write_changes`, para la sección «Horario». `None` si no hay nada que cambiar.
pub fn write_schedule(text: &str, new: &ScheduleOpts, file: &ScheduleOpts) -> Result<Option<String>, String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    let mut changed = false;
    if new.awake != file.awake {
        set(&mut doc, Some("awake"), "mode", awake_mode_value(new.awake).into())?;
        changed = true;
    }
    if new.display != file.display {
        set(&mut doc, Some("awake"), "display", new.display.into())?;
        changed = true;
    }
    if new.workday.trim() != file.workday.trim() {
        set(&mut doc, Some("schedule_view"), "workday", new.workday.trim().into())?;
        changed = true;
    }
    Ok(changed.then(|| doc.to_string()))
}

// ------------------------------------------------------------------ guardar en config.toml

/// Escribe en el texto de config.toml lo que difiere de lo que el archivo dice hoy (`file` y
/// `file_opts`). Conserva comentarios, orden y formato; el comentario al final de una línea queda en
/// su columna. Devuelve `None` si no hay nada que cambiar.
pub fn write_changes(
    text: &str,
    look: &Look,
    file: &Look,
    opts: &Options,
    file_opts: &Options,
) -> Result<Option<String>, String> {
    use toml_edit::{Array, Value};
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    // Una clave suelta nueva iría arriba de todo, encima del comentario de cabecera: se escribe a
    // mano antes de la primera tabla (y de los comentarios pegados a ella).
    if look.theme != file.theme && doc.get("theme").is_none() {
        let line = format!("theme = {}", Value::from(look.theme.as_str()).decorated("", ""));
        let with = insert_root_line(text, &line);
        if let Ok(d) = with.parse::<toml_edit::DocumentMut>()
            && d.get("theme").is_some_and(|i| i.as_str() == Some(look.theme.as_str()))
        {
            doc = d;
        }
    }
    let mut changed = false;
    let mut put = |table: Option<&str>, key: &str, v: Value| -> Result<(), String> {
        set(&mut doc, table, key, v)?;
        changed = true;
        Ok(())
    };
    if look.theme != file.theme {
        put(None, "theme", look.theme.as_str().into())?;
    }
    if (look.font_size - file.font_size).abs() > 0.001 {
        put(Some("font"), "size", num(look.font_size).into())?;
    }
    if (look.line_height - file.line_height).abs() > 0.0001 {
        put(Some("font"), "line_height", num(look.line_height).into())?;
    }
    if look.corner_radius != file.corner_radius {
        put(Some("ui"), "corner_radius", i64::from(look.corner_radius).into())?;
    }
    if percent_from_opacity(look.opacity) != percent_from_opacity(file.opacity) {
        let o = f64::from(100 - look.transparency()) / 100.0;
        put(Some("window"), "opacity", o.into())?;
    }
    if look.blur != file.blur {
        put(Some("window"), "blur", look.blur.into())?;
    }
    if look.pets != file.pets {
        put(Some("pet"), "enabled", (!look.pets.is_empty()).into())?;
        if !look.pets.is_empty() {
            put(Some("pet"), "kinds", Value::Array(look.pets.iter().map(String::as_str).collect::<Array>()))?;
        }
    }
    let flags = [
        (opts.quick_enabled, file_opts.quick_enabled, "quick_terminal", "enabled"),
        (opts.api_enabled, file_opts.api_enabled, "api", "enabled"),
        (opts.api_read_other, file_opts.api_read_other, "api", "read_other_panes"),
        (opts.api_send_other, file_opts.api_send_other, "api", "send_other_panes"),
        (opts.api_create_tasks, file_opts.api_create_tasks, "api", "create_tasks"),
        (opts.api_mcp, file_opts.api_mcp, "api", "mcp"),
        (opts.secrets_mask, file_opts.secrets_mask, "secrets", "mask"),
        (opts.secrets_warn, file_opts.secrets_warn, "secrets", "warn"),
        (opts.image_previews, file_opts.image_previews, "terminal", "image_previews"),
        (opts.image_strip, file_opts.image_strip, "terminal", "image_strip"),
    ];
    for (new, old, table, key) in flags {
        if new != old {
            put(Some(table), key, new.into())?;
        }
    }
    if opts.quick_hotkey != file_opts.quick_hotkey {
        put(Some("quick_terminal"), "hotkey", opts.quick_hotkey.as_str().into())?;
    }
    if opts.backdrop != file_opts.backdrop {
        put(Some("window"), "backdrop", opts.backdrop.as_str().into())?;
    }
    if opts.notify_pet != file_opts.notify_pet {
        put(Some("notify"), "pet", opts.notify_pet.as_str().into())?;
    }
    let color_keys = ["color_approval", "color_done", "color_error", "color_info"];
    for ((new, old), key) in opts.notify_colors.iter().zip(&file_opts.notify_colors).zip(color_keys) {
        if !new.eq_ignore_ascii_case(old) {
            put(Some("notify"), key, new.as_str().into())?;
        }
    }
    Ok(changed.then(|| preserve_eol(text, doc.to_string())))
}

/// `toml_edit` normaliza los saltos de línea a `\n`: si el archivo venía con CRLF (Windows), se respeta.
fn preserve_eol(original: &str, out: String) -> String {
    if original.contains("\r\n") { out.replace("\r\n", "\n").replace('\n', "\r\n") } else { out }
}

/// Actualiza `theme` en el texto de `config.toml` respetando comentarios y formato. `None` si ya tenía ese valor.
pub fn write_theme(text: &str, theme: &str) -> Result<Option<String>, String> {
    use toml_edit::Value;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    if doc.get("theme").and_then(|i| i.as_str()) == Some(theme) {
        return Ok(None);
    }
    if doc.get("theme").is_none() {
        let line = format!("theme = {}", Value::from(theme).decorated("", ""));
        let with = insert_root_line(text, &line);
        if let Ok(d) = with.parse::<toml_edit::DocumentMut>()
            && d.get("theme").and_then(|i| i.as_str()) == Some(theme)
        {
            return Ok(Some(preserve_eol(text, d.to_string())));
        }
    }
    set(&mut doc, None, "theme", theme.into())?;
    Ok(Some(preserve_eol(text, doc.to_string())))
}

/// Actualiza `[pet] enabled` y `kinds` en el texto de `config.toml` respetando comentarios. `None` si no cambia nada.
pub fn write_pets(text: &str, pets: &[String]) -> Result<Option<String>, String> {
    use toml_edit::{Array, Value};
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    let tbl = doc.get("pet").and_then(|i| i.as_table_like());
    let cur_enabled = tbl.and_then(|t| t.get("enabled")).and_then(|i| i.as_bool());
    let cur_kinds: Option<Vec<&str>> =
        tbl.and_then(|t| t.get("kinds")).and_then(|i| i.as_array()).and_then(|a| a.iter().map(|v| v.as_str()).collect());
    let want_enabled = !pets.is_empty();
    let want_kinds: Vec<&str> = pets.iter().map(String::as_str).collect();
    let same_kinds = cur_kinds.as_deref() == Some(want_kinds.as_slice());
    let mut changed = false;
    if cur_enabled != Some(want_enabled) {
        set(&mut doc, Some("pet"), "enabled", want_enabled.into())?;
        changed = true;
    }
    if want_enabled && !same_kinds {
        let arr: Array = want_kinds.into_iter().collect();
        set(&mut doc, Some("pet"), "kinds", Value::Array(arr))?;
        changed = true;
    }
    Ok(changed.then(|| preserve_eol(text, doc.to_string())))
}

/// Migra `theme` y `pets` desde un `state.json` anterior al texto de `config.toml` solo cuando esas
/// claves no estaban ya definidas en `config.toml` (lo escrito en `config.toml` siempre gana).
pub fn migrate_look(text: &str, theme: Option<&str>, pets: Option<&[String]>) -> Result<Option<String>, String> {
    let theme = theme.filter(|t| crate::themes::preset(t).is_some());
    if theme.is_none() && pets.is_none() {
        return Ok(None);
    }
    let doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("config.toml: {e}"))?;
    let need_theme = theme.filter(|_| doc.get("theme").is_none());
    let has_pets =
        doc.get("pet").and_then(|i| i.as_table_like()).is_some_and(|t| t.contains_key("enabled") || t.contains_key("kinds"));
    let need_pets = pets.filter(|_| !has_pets);
    let mut current: Option<String> = None;
    if let Some(t) = need_theme
        && let Some(next) = write_theme(current.as_deref().unwrap_or(text), t)?
    {
        current = Some(next);
    }
    if let Some(p) = need_pets
        && let Some(next) = write_pets(current.as_deref().unwrap_or(text), p)?
    {
        current = Some(next);
    }
    Ok(current)
}

fn update_file(path: &std::path::Path, f: impl FnOnce(&str) -> Result<Option<String>, String>) -> Result<bool, String> {
    if path.exists() {
        let text = std::fs::read_to_string(path).map_err(|e| format!("no se pudo leer {}: {e}", path.display()))?;
        return match f(&text)? {
            Some(out) => std::fs::write(path, out).map(|_| true).map_err(|e| e.to_string()),
            None => Ok(false),
        };
    }
    let out = f(crate::config::TEMPLATE)?.unwrap_or_else(|| crate::config::TEMPLATE.to_string());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, out).map(|_| true).map_err(|e| e.to_string())
}

/// Guarda `theme` en `path` (creándolo desde `TEMPLATE` si aún no existe; sin pisarlo si está roto).
pub fn save_theme_at(path: &std::path::Path, theme: &str) -> Result<bool, String> {
    update_file(path, |text| write_theme(text, theme))
}

/// Guarda todo un aspecto (un diseño de la bienvenida) en `path`, con el mismo cuidado que «Guardar»
/// en Ajustes: solo las claves que cambian, sin tocar comentarios (creándolo desde `TEMPLATE` si falta).
pub fn save_look_at(path: &std::path::Path, look: &Look) -> Result<bool, String> {
    update_file(path, |text| {
        let cfg: Config = toml::from_str(text).map_err(|e| format!("config.toml: {e}"))?;
        let opts = Options::from_config(&cfg);
        write_changes(text, look, &Look::from_file(&cfg), &opts, &opts)
    })
}

/// Guarda las mascotas en `path` (creándolo desde `TEMPLATE` si aún no existe; sin pisarlo si está roto).
pub fn save_pets_at(path: &std::path::Path, pets: &[String]) -> Result<bool, String> {
    update_file(path, |text| write_pets(text, pets))
}

/// Migra `theme` y `pets` desde `state.json` al archivo `path`. Si `path` aún no existía, parte de `TEMPLATE`.
pub fn migrate_file(path: &std::path::Path, theme: Option<&str>, pets: Option<&[String]>) -> Result<bool, String> {
    let theme = theme.filter(|t| crate::themes::preset(t).is_some());
    if theme.is_none() && pets.is_none() {
        return Ok(false);
    }
    if path.exists() {
        let text = std::fs::read_to_string(path).map_err(|e| format!("no se pudo leer {}: {e}", path.display()))?;
        return match migrate_look(&text, theme, pets)? {
            Some(out) => std::fs::write(path, out).map(|_| true).map_err(|e| e.to_string()),
            None => Ok(false),
        };
    }
    let mut out = crate::config::TEMPLATE.to_string();
    if let Some(t) = theme
        && let Some(next) = write_theme(&out, t)?
    {
        out = next;
    }
    if let Some(p) = pets
        && let Some(next) = write_pets(&out, p)?
    {
        out = next;
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, out).map(|_| true).map_err(|e| e.to_string())
}

/// `line` justo antes de la primera tabla del archivo, sin separarla de los comentarios que la
/// describen (los que están pegados encima, sin línea en blanco). Sin tablas, va al final.
fn insert_root_line(text: &str, line: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.lines().collect();
    let Some(mut at) = lines.iter().position(|l| l.trim_start().starts_with('[')) else {
        let sep = if text.is_empty() || text.ends_with('\n') { "" } else { nl };
        return format!("{text}{sep}{line}{nl}");
    };
    while at > 0 && lines[at - 1].trim_start().starts_with('#') {
        at -= 1;
    }
    let mut out: Vec<String> = lines[..at].iter().map(|l| l.to_string()).collect();
    out.push(line.to_string());
    out.push(String::new());
    out.extend(lines[at..].iter().map(|l| l.to_string()));
    let mut s = out.join(nl);
    if text.ends_with('\n') {
        s.push_str(nl);
    }
    s
}

/// Un f32 de la interfaz como lo escribiría una persona (13.5, no 13.5000003).
fn num(x: f32) -> f64 {
    format!("{x:.2}").parse().unwrap_or(f64::from(x))
}

/// `[table] key = v` (o `key = v` en la raíz), creando la tabla si no existe. Si la clave ya estaba,
/// el valor nuevo hereda sus espacios y su comentario.
pub(crate) fn set(
    doc: &mut toml_edit::DocumentMut,
    table: Option<&str>,
    key: &str,
    mut v: toml_edit::Value,
) -> Result<(), String> {
    let t: &mut dyn toml_edit::TableLike = match table {
        None => doc.as_table_mut(),
        Some(name) => {
            let item = doc.as_table_mut().entry(name).or_insert_with(toml_edit::table);
            item.as_table_like_mut().ok_or_else(|| format!("config.toml: «{name}» no es una tabla"))?
        }
    };
    if let Some(old) = t.get(key).and_then(|i| i.as_value()) {
        let bare = |v: &toml_edit::Value| v.clone().decorated("", "").to_string().len();
        let (old_len, new_len) = (bare(old), bare(&v));
        let mut decor = old.decor().clone();
        // Que el comentario de la línea no se corra: se ajustan los espacios antes del `#`.
        if let Some(suffix) = decor.suffix().and_then(|s| s.as_str()).map(str::to_string) {
            let pad = suffix.len() - suffix.trim_start_matches(' ').len();
            if pad > 0 && suffix.trim_start().starts_with('#') {
                let pad = (pad + old_len).saturating_sub(new_len).max(1);
                decor.set_suffix(format!("{}{}", " ".repeat(pad), suffix.trim_start_matches(' ')));
            }
        }
        *v.decor_mut() = decor;
    }
    // Reemplazar en su lugar (y no `insert`) conserva la clave con su decoración: el comentario de
    // arriba de la línea es parte de la clave.
    match t.get_mut(key) {
        Some(item) => *item = toml_edit::Item::Value(v),
        None => {
            t.insert(key, toml_edit::Item::Value(v));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn save_look_writes_a_whole_design_and_keeps_comments() {
        let path = std::env::temp_dir().join(format!("nictalope-look-{}.toml", std::process::id()));
        std::fs::write(&path, "# mi config\ntheme = \"nictalope\"\n\n[api]\nenabled = false # a mano\n").unwrap();
        let paper = DESIGNS.iter().find(|d| d.id == "paper").unwrap().look();
        assert!(save_look_at(&path, &paper).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mi config"));
        assert!(text.contains("enabled = false # a mano"));
        assert!(DESIGNS[1].matches(&Look::from_file(&cfg(&text))));
        // Lo mismo otra vez no escribe nada.
        assert!(!save_look_at(&path, &paper).unwrap());
        let _ = std::fs::remove_file(&path);
    }

    /// Guardar solo el aspecto (las opciones quedan como están).
    fn wl(text: &str, look: &Look, file: &Look) -> Result<Option<String>, String> {
        let o = Options::from_config(&Config::default());
        write_changes(text, look, file, &o, &o)
    }

    #[test]
    fn options_are_saved_with_their_comments() {
        let text = crate::config::TEMPLATE;
        let c = cfg(text);
        let (look, file) = (Look::from_file(&c), Options::from_config(&c));
        let mut o = file.clone();
        o.quick_enabled = true;
        o.quick_hotkey = QUICK_ALTERNATIVE.into();
        o.api_send_other = true;
        o.secrets_warn = false;
        o.image_previews = false;
        o.image_strip = false;
        let out = write_changes(text, &look, &look, &o, &file).unwrap().unwrap();
        let back = cfg(&out);
        assert_eq!(Options::from_config(&back), o);
        assert!(back.quick_terminal.enabled && back.quick_terminal.hotkey == "alt+space");
        assert!(back.api.send_other_panes && !back.api.read_other_panes && !back.secrets.warn);
        assert!(!back.terminal.image_previews);
        assert!(!back.terminal.image_strip);
        assert_eq!(text.lines().zip(out.lines()).filter(|(a, b)| a != b).count(), 6);
        let line = out.lines().find(|l| l.starts_with("image_previews")).unwrap();
        let old = text.lines().find(|l| l.starts_with("image_previews")).unwrap();
        assert_eq!(line.find('#'), old.find('#'));
        let line = out.lines().find(|l| l.starts_with("image_strip")).unwrap();
        let old = text.lines().find(|l| l.starts_with("image_strip")).unwrap();
        assert_eq!(line.find('#'), old.find('#'));
        let line = out.lines().find(|l| l.starts_with("send_other_panes")).unwrap();
        let old = text.lines().find(|l| l.starts_with("send_other_panes")).unwrap();
        assert_eq!(line.find('#'), old.find('#'));
        assert!(crate::quick::parse(&o.quick_hotkey).is_ok());
    }

    #[test]
    fn backdrop_is_saved_in_place() {
        use crate::translucency::Backdrop;
        let text = crate::config::TEMPLATE;
        let c = cfg(text);
        let (look, file) = (Look::from_file(&c), Options::from_config(&c));
        assert_eq!(file.backdrop, Backdrop::Acrylic);
        let o = Options { backdrop: Backdrop::Mica, ..file.clone() };
        let out = write_changes(text, &look, &look, &o, &file).unwrap().unwrap();
        assert_eq!(Backdrop::parse(&cfg(&out).window.backdrop), Backdrop::Mica);
        assert_eq!(text.lines().zip(out.lines()).filter(|(a, b)| a != b).count(), 1);
        let line = out.lines().find(|l| l.starts_with("backdrop")).unwrap();
        let old = text.lines().find(|l| l.starts_with("backdrop")).unwrap();
        assert_eq!(line.find('#'), old.find('#'));
        // Sin la clave en el archivo, se crea en [window].
        let text = "[window]\nopacity = 0.8\n";
        let file = Options::from_config(&cfg(text));
        let look = Look::from_file(&cfg(text));
        let out = write_changes(text, &look, &look, &o, &file).unwrap().unwrap();
        assert_eq!(cfg(&out).window.backdrop, "mica");
    }

    #[test]
    fn hotkeys_from_the_keyboard() {
        use eframe::egui::{Key, Modifiers};
        let ctrl = Modifiers { ctrl: true, ..Default::default() };
        let alt = Modifiers { alt: true, ..Default::default() };
        let cmd_shift = Modifiers { mac_cmd: true, command: true, shift: true, ..Default::default() };
        assert_eq!(hotkey_from_keys(Key::Backtick, ctrl).as_deref(), Some("ctrl+grave"));
        assert_eq!(hotkey_from_keys(Key::Space, alt).as_deref(), Some("alt+space"));
        assert_eq!(hotkey_from_keys(Key::T, cmd_shift).as_deref(), Some("cmd+shift+t"));
        assert_eq!(hotkey_from_keys(Key::T, Modifiers::default()), None);
        assert_eq!(hotkey_from_keys(Key::Escape, ctrl), None);
        for k in ["ctrl+grave", "alt+space", "cmd+shift+t", "ctrl+alt+f5"] {
            assert!(crate::quick::parse(k).is_ok(), "{k}");
        }
        assert_eq!(pretty_hotkey("ctrl+grave", true), "⌃`");
        assert_eq!(pretty_hotkey("cmd+shift+t", true), "⌘⇧T");
        assert_eq!(pretty_hotkey("ctrl+alt+f5", false), "Ctrl+Alt+F5");
    }

    #[test]
    fn transparency_maps_to_opacity() {
        assert_eq!(opacity_from_percent(0), 1.0);
        assert_eq!(opacity_from_percent(30), 0.7);
        assert_eq!(opacity_from_percent(70), 0.3);
        assert_eq!(opacity_from_percent(95), 0.3);
        for p in 0..=MAX_TRANSPARENCY {
            assert_eq!(percent_from_opacity(opacity_from_percent(p)), p);
        }
        assert_eq!(percent_from_opacity(0.1), 70);
        assert_eq!(percent_from_opacity(f32::NAN), 0);
    }

    #[test]
    fn designs_use_existing_themes_and_pets() {
        let mut ids = std::collections::HashSet::new();
        for d in DESIGNS {
            assert!(crate::themes::preset(d.theme).is_some(), "tema desconocido en {}", d.id);
            for p in d.pets {
                assert!(crate::pet::BUILTIN.contains(p), "mascota desconocida en {}", d.id);
            }
            assert!((translucency::MIN_OPACITY..=1.0).contains(&d.opacity));
            assert!(ids.insert(d.id), "diseño repetido: {}", d.id);
        }
        assert!((6..=8).contains(&DESIGNS.len()));
    }

    #[test]
    fn every_design_has_a_name_in_every_language() {
        for lang in crate::i18n::Lang::ALL {
            crate::i18n::set(lang);
            for d in DESIGNS {
                for k in [d.name_key(), d.desc_key()] {
                    assert_ne!(crate::i18n::t(k), k, "falta la traducción {k}");
                }
            }
        }
        crate::i18n::set(crate::i18n::Lang::Es);
    }

    #[test]
    fn the_default_design_is_the_template() {
        let c = cfg(crate::config::TEMPLATE);
        assert!(DESIGNS[0].matches(&Look::from_file(&c)));
        assert!(!DESIGNS[1].matches(&Look::from_file(&c)));
    }

    #[test]
    fn apply_sets_the_config() {
        let mut c = Config::default();
        DESIGNS.iter().find(|d| d.id == "glass").unwrap().look().apply(&mut c);
        assert_eq!(c.window.opacity, 0.7);
        assert!(c.window.blur && c.pet.enabled);
        assert_eq!(c.pet.kinds, vec!["fantasma".to_string()]);
        DESIGNS.iter().find(|d| d.id == "minimal").unwrap().look().apply(&mut c);
        assert!(!c.pet.enabled);
        assert_eq!(c.ui.corner_radius, 0);
    }

    #[test]
    fn saving_keeps_comments_and_untouched_keys() {
        let text = crate::config::TEMPLATE;
        let file = Look::from_file(&cfg(text));
        let mut look = file.clone();
        look.theme = "dracula".into();
        look.set_transparency(30);
        look.pets = vec!["gato".into(), "robot".into()];
        let out = wl(text, &look, &file).unwrap().unwrap();
        // Los comentarios siguen ahí, y el de la línea cambiada en su columna.
        assert!(out.starts_with("# nictalope — configuración\n"));
        assert!(out.contains("# Dibuja tu propia mascota"));
        let old = text.lines().find(|l| l.starts_with("opacity =")).unwrap();
        let new = out.lines().find(|l| l.starts_with("opacity =")).unwrap();
        assert_eq!(new.find('#'), old.find('#'));
        assert!(new.starts_with("opacity = 0.7 "));
        assert!(out.contains("theme = \"dracula\"\n"));
        assert!(out.contains("kinds = [\"gato\", \"robot\"]"));
        // Solo cambiaron esas líneas.
        let diff = text.lines().zip(out.lines()).filter(|(a, b)| a != b).count();
        assert_eq!(diff, 3);
        assert_eq!(text.lines().count(), out.lines().count());
        // Y se vuelve a leer igual.
        let back = Look::from_file(&cfg(&out));
        assert_eq!(back, look);
    }

    #[test]
    fn nothing_changed_writes_nothing() {
        let text = crate::config::TEMPLATE;
        let file = Look::from_file(&cfg(text));
        assert_eq!(wl(text, &file, &file).unwrap(), None);
    }

    #[test]
    fn missing_tables_and_keys_are_created() {
        let text = "# mío\n\n# Claude\n[integrations.claude]\nbackground = false\n";
        let file = Look::from_file(&cfg(text));
        let mut look = file.clone();
        look.theme = "nord".into();
        look.blur = true;
        look.pets.clear();
        let out = wl(text, &look, &file).unwrap().unwrap();
        assert!(out.starts_with("# mío\n"));
        let c = cfg(&out);
        assert_eq!(c.theme.as_deref(), Some("nord"));
        assert!(c.window.blur && !c.pet.enabled && !c.integrations.claude.background);
        // La clave suelta va después de la cabecera y antes de la primera tabla con su comentario.
        assert!(out.starts_with("# mío\n\ntheme = \"nord\"\n\n# Claude\n[integrations.claude]\n"), "{out}");
        // Sin tablas, al final.
        assert_eq!(insert_root_line("a = 1", "theme = \"x\""), "a = 1\ntheme = \"x\"\n");
    }

    #[test]
    fn inline_and_dotted_tables_work() {
        let text = "window = { opacity = 1.0 }\nfont.size = 12.0\n";
        let file = Look::from_file(&cfg(text));
        let mut look = file.clone();
        look.set_transparency(20);
        look.font_size = 15.0;
        let out = wl(text, &look, &file).unwrap().unwrap();
        let c = cfg(&out);
        assert_eq!(c.window.opacity, 0.8);
        assert_eq!(c.font.size, 15.0);
    }

    #[test]
    fn schedule_options_are_saved_with_their_comments() {
        let text = crate::config::TEMPLATE;
        let file = ScheduleOpts::from_config(&cfg(text));
        assert_eq!(file.awake, Mode::Off);
        assert_eq!(write_schedule(text, &file, &file).unwrap(), None);
        let new = ScheduleOpts { awake: Mode::Auto, display: true, workday: " 08:30-17:00 ".into() };
        let out = write_schedule(text, &new, &file).unwrap().unwrap();
        let back = ScheduleOpts::from_config(&cfg(&out));
        assert_eq!(back, ScheduleOpts { workday: "08:30-17:00".into(), ..new.clone() });
        assert_eq!(text.lines().zip(out.lines()).filter(|(a, b)| a != b).count(), 3);
        let (old, line) =
            (text.lines().find(|l| l.starts_with("mode = ")).unwrap(), out.lines().find(|l| l.starts_with("mode = ")).unwrap());
        assert!(line.starts_with("mode = \"auto\""));
        assert_eq!(line.find('#'), old.find('#'));
        // Sin las tablas, se crean.
        let out = write_schedule("", &new, &ScheduleOpts::from_config(&Config::default())).unwrap().unwrap();
        assert_eq!(ScheduleOpts::from_config(&cfg(&out)).awake, Mode::Auto);
        for m in [Mode::Off, Mode::On, Mode::Auto] {
            assert_eq!(Mode::parse(awake_mode_value(m)), m);
        }
    }

    #[test]
    fn the_workday_is_checked() {
        assert!(workday_ok("09:00-18:00") && workday_ok(" 8-17 ") && workday_ok(""));
        assert!(!workday_ok("18:00-09:00") && !workday_ok("nueve") && !workday_ok("25:00-26:00"));
    }

    #[test]
    fn a_broken_file_is_not_overwritten() {
        let look = Look::from_file(&Config::default());
        let mut other = look.clone();
        other.theme = "nord".into();
        assert!(wl("theme = [", &other, &look).is_err());
        assert!(wl("ui = 3\n", &Look { corner_radius: 2, ..look.clone() }, &look).is_err());
        assert!(write_theme("theme = [", "nord").is_err());
        assert!(write_pets("pet = 3\n", &["gato".into()]).is_err());
    }

    #[test]
    fn write_theme_preserves_comments_and_crlf() {
        let tpl = crate::config::TEMPLATE;
        assert_eq!(write_theme(tpl, "nictalope").unwrap(), None);
        let out = write_theme(tpl, "dracula").unwrap().unwrap();
        assert!(out.starts_with("# nictalope — configuración\n"));
        assert!(out.contains("theme = \"dracula\"\n"));
        assert_eq!(tpl.lines().zip(out.lines()).filter(|(a, b)| a != b).count(), 1);

        // Con comentario en la misma línea y con CRLF sin clave previa.
        let inline = "theme = \"nictalope\"   # mi tema favorito\n[font]\nsize = 14.0\n";
        let out2 = write_theme(inline, "nord").unwrap().unwrap();
        assert_eq!(out2.lines().next().unwrap().find('#'), inline.lines().next().unwrap().find('#'));
        assert_eq!(cfg(&out2).theme.as_deref(), Some("nord"));

        let crlf = "# cabecera\r\n\r\n# fuente\r\n[font]\r\nsize = 14.0\r\n";
        let out3 = write_theme(crlf, "tokyo-night").unwrap().unwrap();
        assert!(out3.starts_with("# cabecera\r\n\r\ntheme = \"tokyo-night\"\r\n\r\n# fuente\r\n[font]\r\n"), "{out3:?}");
    }

    #[test]
    fn write_pets_handles_multiple_and_empty_preserving_comments() {
        let tpl = crate::config::TEMPLATE;
        assert_eq!(write_pets(tpl, &["buho".into()]).unwrap(), None);
        let pets = vec!["gato".to_string(), "zorro".to_string()];
        let out = write_pets(tpl, &pets).unwrap().unwrap();
        let old_kinds = tpl.lines().find(|l| l.starts_with("kinds =")).unwrap();
        let new_kinds = out.lines().find(|l| l.starts_with("kinds =")).unwrap();
        assert_eq!(new_kinds.find('#'), old_kinds.find('#'));
        assert_eq!(Look::from_file(&cfg(&out)).pets, pets);

        let off = write_pets(&out, &[]).unwrap().unwrap();
        assert!(!cfg(&off).pet.enabled);
        assert!(Look::from_file(&cfg(&off)).pets.is_empty());
        assert!(off.contains("# buho, gato, zorro"));
        assert_eq!(write_pets(&off, &[]).unwrap(), None);

        let minimal = "# mi config\n[font]\nsize = 14.0\n";
        let created = write_pets(minimal, &["gato".into()]).unwrap().unwrap();
        assert!(created.contains("# mi config"));
        let c = cfg(&created);
        assert!(c.pet.enabled && c.pet.kinds == vec!["gato".to_string()]);
    }

    #[test]
    fn migrate_look_only_fills_missing_keys() {
        let minimal = "# mi config\n[font]\nsize = 14.0\n";
        let pets = vec!["gato".to_string()];
        let out = migrate_look(minimal, Some("dracula"), Some(&pets)).unwrap().unwrap();
        assert!(out.contains("# mi config"));
        let c = cfg(&out);
        assert_eq!(c.theme.as_deref(), Some("dracula"));
        assert!(c.pet.enabled && c.pet.kinds == pets);

        // Si config.toml ya tiene theme o [pet], manda config.toml.
        let existing = "theme = \"nord\"\n[pet]\nkinds = [\"zorro\"]\n";
        assert_eq!(migrate_look(existing, Some("dracula"), Some(&pets)).unwrap(), None);

        // Lista vacía en state.json migra como enabled = false cuando [pet] solo tenía place.
        let partial = "[pet]\nplace = \"terminal\"\n";
        let out_empty = migrate_look(partial, None, Some(&[])).unwrap().unwrap();
        let cp = cfg(&out_empty);
        assert!(!cp.pet.enabled && cp.pet.place == "terminal");
    }
}
