//! Temas incluidos. `theme = "nombre"` en config.toml (o el selector del sidebar) elige uno;
//! lo que pongas en `[colors]` se aplica encima.

use crate::config::ColorConfig;

pub const PRESETS: &[&str] =
    &["nictalope", "grafito", "tokyo-night", "catppuccin-mocha", "gruvbox-dark", "dracula", "nord", "github-light"];

pub fn preset(name: &str) -> Option<ColorConfig> {
    // (fondo, texto, cursor, selección, ui_fondo, ui_superficie, ui_texto, ui_apagado, acento, working, waiting, done, normal x8, bright x8)
    let p: [&str; 28] = match name {
        "nictalope" => return Some(ColorConfig::default()),
        "grafito" => [
            "#0d0d10", "#d6d6dc", "#e8e8ee", "#2c4a6e", "#141418", "#1d1d23", "#d0d0d8", "#7a7a86", "#e07a5f", "#e5c07b",
            "#7a7a86", "#98c379", "#1c1c22", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#c8c8d0",
            "#5c6370", "#ff7b86", "#b5e890", "#ffd68a", "#7cc4ff", "#dd96f0", "#6fd6e3", "#ffffff",
        ],
        "tokyo-night" => [
            "#1a1b26", "#c0caf5", "#c0caf5", "#283457", "#16161e", "#1f2335", "#a9b1d6", "#565f89", "#7aa2f7", "#e0af68",
            "#565f89", "#9ece6a", "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
            "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5",
        ],
        "catppuccin-mocha" => [
            "#1e1e2e", "#cdd6f4", "#f5e0dc", "#45475a", "#181825", "#313244", "#cdd6f4", "#6c7086", "#cba6f7", "#f9e2af",
            "#6c7086", "#a6e3a1", "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
            "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
        ],
        "gruvbox-dark" => [
            "#282828", "#ebdbb2", "#ebdbb2", "#504945", "#1d2021", "#3c3836", "#ebdbb2", "#928374", "#fe8019", "#fabd2f",
            "#928374", "#b8bb26", "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
            "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
        ],
        "dracula" => [
            "#282a36", "#f8f8f2", "#f8f8f2", "#44475a", "#21222c", "#343746", "#f8f8f2", "#6272a4", "#bd93f9", "#f1fa8c",
            "#6272a4", "#50fa7b", "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2",
            "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff",
        ],
        "nord" => [
            "#2e3440", "#d8dee9", "#d8dee9", "#434c5e", "#272c36", "#3b4252", "#e5e9f0", "#616e88", "#88c0d0", "#ebcb8b",
            "#616e88", "#a3be8c", "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
            "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4",
        ],
        "github-light" => [
            "#ffffff", "#1f2328", "#1f2328", "#b6e3ff", "#f6f8fa", "#eaeef2", "#1f2328", "#656d76", "#0969da", "#9a6700",
            "#656d76", "#1a7f37", "#24292f", "#cf222e", "#116329", "#4d2d00", "#0969da", "#8250df", "#1b7c83", "#6e7781",
            "#57606a", "#a40e26", "#1a7f37", "#633c01", "#218bff", "#a475f9", "#3192aa", "#8c959f",
        ],
        _ => return None,
    };
    let s = |i: usize| p[i].to_string();
    Some(ColorConfig {
        background: s(0),
        foreground: s(1),
        cursor: s(2),
        selection: s(3),
        ui_background: s(4),
        ui_surface: s(5),
        ui_text: s(6),
        ui_muted: s(7),
        accent: s(8),
        working: s(9),
        waiting: s(10),
        done: s(11),
        normal: std::array::from_fn(|i| s(12 + i)),
        bright: std::array::from_fn(|i| s(20 + i)),
    })
}
