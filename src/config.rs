//! Configuración en TOML (~/.config/nictalope/config.toml), con recarga en caliente.

use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use egui::Color32;
use notify::{RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// Tema incluido: nictalope, grafito, tokyo-night, catppuccin-mocha, gruvbox-dark, dracula, nord, github-light.
    pub theme: Option<String>,
    pub font: FontConfig,
    pub ui: UiConfig,
    pub colors: ColorConfig,
    pub window: WindowConfig,
    pub sidebar: SidebarConfig,
    pub terminal: TerminalConfig,
    /// acción -> combinación(es), separadas por coma. Ej: `split_right = "cmd+d"`.
    pub keys: HashMap<String, String>,
    /// Comandos que aparecen en "Nueva sesión" del sidebar.
    pub launchers: Vec<Launcher>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FontConfig {
    /// Ruta a un .ttf/.otf/.ttc. Vacío = SF Mono / Menlo del sistema.
    pub path: Option<String>,
    pub size: f32,
    pub line_height: f32,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct UiConfig {
    /// Animaciones de la interfaz (pulso de estado, transiciones, sidebar deslizable).
    pub animations: bool,
    /// Duración base de las transiciones, en segundos.
    pub animation_time: f32,
    pub corner_radius: u8,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self { animations: true, animation_time: 0.18, corner_radius: 6 }
    }
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(default)]
pub struct ColorConfig {
    pub foreground: String,
    pub background: String,
    pub cursor: String,
    pub selection: String,
    pub ui_background: String,
    pub ui_surface: String,
    pub ui_text: String,
    pub ui_muted: String,
    pub accent: String,
    pub working: String,
    pub waiting: String,
    pub done: String,
    pub normal: [String; 8],
    pub bright: [String; 8],
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct WindowConfig {
    pub padding: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SidebarConfig {
    pub visible: bool,
    pub width: f32,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct TerminalConfig {
    /// Shell a usar. Vacío = $SHELL.
    pub shell: Option<String>,
    pub scrollback: usize,
    /// ⌥ + letra manda ESC + letra (Meta). Apagado por defecto para teclados en español.
    pub option_as_alt: bool,
    /// Milisegundos sin salida para pasar de "Working" a "Waiting".
    pub idle_after_ms: u64,
    /// Cerrar el panel cuando el shell termina.
    pub close_on_exit: bool,
    /// Al abrir nictalope, recrear las pestañas y retomar las conversaciones de los agentes.
    pub restore_sessions: bool,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Launcher {
    pub name: String,
    pub command: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: None,
            font: FontConfig::default(),
            ui: UiConfig::default(),
            colors: ColorConfig::default(),
            window: WindowConfig::default(),
            sidebar: SidebarConfig::default(),
            terminal: TerminalConfig::default(),
            keys: HashMap::new(),
            launchers: vec![
                Launcher { name: "Shell".into(), command: String::new() },
                Launcher { name: "Claude Code".into(), command: "claude".into() },
                Launcher { name: "Codex".into(), command: "codex".into() },
                Launcher { name: "Antigravity (agy)".into(), command: "agy".into() },
                Launcher { name: "Gemini".into(), command: "gemini".into() },
            ],
        }
    }
}

impl Default for FontConfig {
    fn default() -> Self {
        Self { path: None, size: 13.0, line_height: 1.25 }
    }
}

impl Default for ColorConfig {
    /// Tema `nictalope`: verde fósforo sobre negro.
    fn default() -> Self {
        let s = |v: &str| v.to_string();
        Self {
            background: s("#050806"),
            foreground: s("#8dffb0"),
            cursor: s("#39ff7a"),
            selection: s("#12401f"),
            ui_background: s("#030503"),
            ui_surface: s("#0b160e"),
            ui_text: s("#a8f5c0"),
            ui_muted: s("#3f7a52"),
            accent: s("#39ff7a"),
            working: s("#d7ff3a"),
            waiting: s("#3f7a52"),
            done: s("#00e5ff"),
            normal: [
                s("#0b120d"),
                s("#ff3b5c"),
                s("#39ff7a"),
                s("#d7ff3a"),
                s("#2bd4ff"),
                s("#c77dff"),
                s("#00f0c8"),
                s("#b8f5cc"),
            ],
            bright: [
                s("#2e4a36"),
                s("#ff6b85"),
                s("#7dffa6"),
                s("#eaff7a"),
                s("#6be2ff"),
                s("#dba6ff"),
                s("#5cffe0"),
                s("#e8fff0"),
            ],
        }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self { padding: 8.0, width: 1280.0, height: 800.0 }
    }
}

impl Default for SidebarConfig {
    fn default() -> Self {
        Self { visible: true, width: 250.0 }
    }
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            shell: None,
            scrollback: 5_000,
            option_as_alt: false,
            idle_after_ms: 1500,
            close_on_exit: true,
            restore_sessions: true,
        }
    }
}

/// Atajos por defecto. El archivo de config los sobrescribe uno a uno.
pub const DEFAULT_KEYS: &[(&str, &str)] = &[
    ("new_tab", "cmd+t"),
    ("new_claude", "cmd+shift+t"),
    ("close_pane", "cmd+w"),
    ("split_right", "cmd+d"),
    ("split_down", "cmd+shift+d"),
    // En teclado español [ y ] van con ⌥, por eso cada uno tiene una alternativa con flechas.
    ("next_pane", "cmd+],cmd+alt+right"),
    ("prev_pane", "cmd+[,cmd+alt+left"),
    ("next_tab", "cmd+shift+],ctrl+tab"),
    ("prev_tab", "cmd+shift+[,ctrl+shift+tab"),
    ("next_theme", "cmd+alt+t"),
    ("toggle_sidebar", "cmd+b"),
    ("font_bigger", "cmd+=,cmd+shift+="),
    ("font_smaller", "cmd+-"),
    ("font_reset", "cmd+0"),
    ("clear", "cmd+k"),
    ("open_config", "cmd+,"),
];

pub fn config_path() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config/nictalope/config.toml")
}

/// Carga la config. Si no existe, escribe la plantilla comentada.
/// `theme_override` es el tema elegido en el selector (gana sobre `theme` del archivo).
pub fn load(theme_override: Option<&str>) -> Result<Config, String> {
    let path = config_path();
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, TEMPLATE);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("no se pudo leer {}: {e}", path.display()))?;
    let raw: toml::Table = toml::from_str(&text).map_err(|e| format!("config.toml: {e}"))?;
    let mut cfg: Config = toml::Value::Table(raw.clone()).try_into().map_err(|e| format!("config.toml: {e}"))?;
    let name = theme_override.map(str::to_string).or_else(|| cfg.theme.clone());
    if let Some(name) = name {
        let base = crate::themes::preset(&name).ok_or_else(|| format!("tema desconocido: {name}"))?;
        // El tema es la base; las claves de [colors] del usuario van encima.
        let mut table = toml::Table::try_from(base).map_err(|e| e.to_string())?;
        if let Some(toml::Value::Table(user)) = raw.get("colors") {
            for (k, v) in user {
                table.insert(k.clone(), v.clone());
            }
        }
        cfg.colors = toml::Value::Table(table).try_into().map_err(|e| format!("[colors]: {e}"))?;
        cfg.theme = Some(name);
    }
    Ok(cfg)
}

/// Observa la carpeta de la config y avisa cuando el archivo cambia.
pub fn watch(ctx: egui::Context) -> (Option<notify::RecommendedWatcher>, Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let path = config_path();
    let target = path.clone();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && ev.paths.iter().any(|p| p.file_name() == target.file_name())
        {
            let _ = tx.send(());
            ctx.request_repaint();
        }
    });
    let watcher = match watcher {
        Ok(mut w) => {
            if let Some(dir) = path.parent() {
                let _ = w.watch(dir, RecursiveMode::NonRecursive);
            }
            Some(w)
        }
        Err(_) => None,
    };
    (watcher, rx)
}

pub fn hex(s: &str) -> Color32 {
    let s = s.trim().trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(s.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255);
    if s.len() >= 6 { Color32::from_rgb(p(0), p(2), p(4)) } else { Color32::from_rgb(255, 0, 255) }
}

const TEMPLATE: &str = r##"# nictalope — configuración
# Se recarga sola al guardar. Borra este archivo para volver a los valores por defecto.

# Tema: nictalope (verde hacker), grafito, tokyo-night, catppuccin-mocha, gruvbox-dark, dracula, nord, github-light.
# También se cambia en vivo desde el sidebar o con ⌘⌥T.
theme = "nictalope"

[font]
# path = "/Library/Fonts/JetBrainsMono-Regular.ttf"   # vacío = SF Mono del sistema
size = 13.0
line_height = 1.25

[ui]
animations = true               # pulso de estado, transiciones, sidebar deslizable
animation_time = 0.18
corner_radius = 6

[window]
padding = 8.0
width = 1280.0
height = 800.0

[sidebar]
visible = true
width = 250.0

[terminal]
# shell = "/bin/zsh"            # vacío = $SHELL
scrollback = 5000
option_as_alt = false           # true = ⌥+letra manda Meta (rompe @ # | en teclado español). ⌥←/⌥→ siempre saltan palabras
idle_after_ms = 1500            # sin salida durante esto => la sesión pasa a "Waiting"
close_on_exit = true
restore_sessions = true         # al reabrir, recrea pestañas y retoma las conversaciones (claude --resume)

# Colores: descomenta solo lo que quieras cambiar sobre el tema.
# [colors]
# background = "#050806"
# foreground = "#8dffb0"
# cursor = "#39ff7a"
# selection = "#12401f"
# ui_background = "#030503"
# ui_surface = "#0b160e"
# ui_text = "#a8f5c0"
# ui_muted = "#3f7a52"
# accent = "#39ff7a"
# working = "#d7ff3a"
# waiting = "#3f7a52"
# done = "#00e5ff"
# normal = ["#0b120d", "#ff3b5c", "#39ff7a", "#d7ff3a", "#2bd4ff", "#c77dff", "#00f0c8", "#b8f5cc"]
# bright = ["#2e4a36", "#ff6b85", "#7dffa6", "#eaff7a", "#6be2ff", "#dba6ff", "#5cffe0", "#e8fff0"]

# Atajos: acción = "combinación" (varias separadas por coma).
# Modificadores: cmd, ctrl, alt (opt), shift. Teclas: a-z, 0-9, [, ], =, -, ",", Enter, Tab, F1...
[keys]
# new_tab = "cmd+t"
# new_claude = "cmd+shift+t"
# close_pane = "cmd+w"
# split_right = "cmd+d"
# split_down = "cmd+shift+d"
# next_pane = "cmd+],cmd+alt+right"
# prev_pane = "cmd+[,cmd+alt+left"
# next_tab = "cmd+shift+],ctrl+tab"
# prev_tab = "cmd+shift+[,ctrl+shift+tab"
# next_theme = "cmd+alt+t"
# toggle_sidebar = "cmd+b"
# font_bigger = "cmd+="
# font_smaller = "cmd+-"
# font_reset = "cmd+0"
# clear = "cmd+k"
# open_config = "cmd+,"

# Comandos del botón "Nueva sesión". command vacío = shell normal.
[[launchers]]
name = "Shell"
command = ""

[[launchers]]
name = "Claude Code"
command = "claude"

[[launchers]]
name = "Codex"
command = "codex"

[[launchers]]
name = "Antigravity (agy)"
command = "agy"

[[launchers]]
name = "Gemini"
command = "gemini"
"##;

#[cfg(test)]
mod tests {
    #[test]
    fn template_parses_and_matches_defaults() {
        let cfg: super::Config = toml::from_str(super::TEMPLATE).unwrap();
        let d = super::Config::default();
        assert_eq!(cfg.font.size, d.font.size);
        assert_eq!(cfg.terminal.option_as_alt, d.terminal.option_as_alt);
        assert_eq!(cfg.launchers.len(), d.launchers.len());
    }
}
