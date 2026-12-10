//! La bienvenida: un recorrido corto (idioma y lo que hace la app, diseño, mascota, empezar).
//! Aquí va lo que no dibuja: los pasos, los puntos de lo que hace nictalope con su atajo (sacado de
//! los atajos de fábrica, para que no se desactualice) y qué agentes hay instalados. La interfaz
//! está en `app/welcome_view.rs`.

use std::collections::HashMap;
use std::ffi::OsStr;

use crate::keys::{Combo, parse_list};

/// Los pasos del recorrido, en orden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Step {
    /// Título, idioma y lo que hace nictalope hoy.
    #[default]
    Intro,
    /// Las tarjetas de diseño de Ajustes.
    Design,
    /// Las mascotas dibujadas.
    Pet,
    /// Los agentes instalados, un shell o Ajustes.
    Start,
}

impl Step {
    pub const ALL: [Step; 4] = [Step::Intro, Step::Design, Step::Pet, Step::Start];

    /// Posición desde 0.
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    /// El paso `i` (desde 0); fuera de rango, el último.
    pub fn at(i: usize) -> Step {
        Self::ALL[i.min(Self::ALL.len() - 1)]
    }

    /// El siguiente (el último se queda donde está).
    pub fn next(self) -> Step {
        Self::at(self.index() + 1)
    }

    /// El anterior (el primero se queda donde está).
    pub fn prev(self) -> Step {
        Self::at(self.index().saturating_sub(1))
    }

    pub fn is_first(self) -> bool {
        self.index() == 0
    }

    pub fn is_last(self) -> bool {
        self.index() == Self::ALL.len() - 1
    }

    /// Clave i18n del título del paso.
    pub fn title_key(self) -> &'static str {
        match self {
            Step::Intro => "welcome.title",
            Step::Design => "welcome.design.title",
            Step::Pet => "welcome.pet.title",
            Step::Start => "welcome.start.title",
        }
    }

    /// Clave i18n de la línea bajo el título.
    pub fn hint_key(self) -> &'static str {
        match self {
            Step::Intro => "welcome.subtitle",
            Step::Design => "welcome.design.hint",
            Step::Pet => "welcome.pet.hint",
            Step::Start => "welcome.start.hint",
        }
    }
}

/// Un punto de lo que hace nictalope, con las acciones cuyos atajos se muestran al lado.
pub struct Feature {
    pub title: &'static str,
    pub body: &'static str,
    /// Nombres de acción de `DEFAULT_KEYS` (`[keys]` en config.toml).
    pub actions: &'static [&'static str],
}

/// Lo que se cuenta en el primer paso.
pub const FEATURES: &[Feature] = &[
    Feature { title: "welcome.f.palette", body: "welcome.f.palette.body", actions: &["palette"] },
    Feature { title: "welcome.f.agents", body: "welcome.f.agents.body", actions: &["toggle_sidebar"] },
    Feature { title: "welcome.f.review", body: "welcome.f.review.body", actions: &["review", "compose", "reader"] },
    Feature { title: "welcome.f.parallel", body: "welcome.f.parallel.body", actions: &["attempts"] },
    Feature { title: "welcome.f.safe", body: "welcome.f.safe.body", actions: &["flight", "reveal_secrets"] },
    Feature { title: "welcome.f.settings", body: "welcome.f.settings.body", actions: &["settings"] },
];

/// Los atajos de `action` tal como están: los de `[keys]` si el usuario los cambió, si no los de
/// fábrica de la plataforma.
pub fn combos_for<'a>(action: &str, mac: bool, overrides: &'a HashMap<String, String>) -> Option<&'a str> {
    if let Some(c) = overrides.get(action) {
        return Some(c.as_str());
    }
    crate::config::default_keys(mac).into_iter().find(|(a, _)| *a == action).map(|(_, c)| c)
}

/// El atajo de `action` para mostrar (`⌘P`, `Ctrl+Shift+R`). `space` es el nombre de la barra
/// espaciadora en el idioma activo.
pub fn shortcut(action: &str, mac: bool, overrides: &HashMap<String, String>, space: &str) -> Option<String> {
    label(combos_for(action, mac, overrides)?, mac, space)
}

/// Uno de los combos de `combos` para mostrar. En macOS se prefiere el que usa ⌘ (⌃Espacio suele
/// cambiar el teclado, por eso la barra muestra ⌘P); en los demás, el primero.
pub fn label(combos: &str, mac: bool, space: &str) -> Option<String> {
    let list = parse_list(combos);
    let pick = if mac { list.iter().find(|c| c.physical(true).0).or(list.first()) } else { list.first() };
    pick.map(|c| combo_text(c, mac, space))
}

/// Las teclas que de verdad se aprietan (`Combo::physical`): `⌘⇧R` en macOS, `Ctrl+Shift+Alt+R` fuera.
fn combo_text(c: &Combo, mac: bool, space: &str) -> String {
    let (cmd, ctrl, alt, shift, key) = c.physical(mac);
    let key = match key {
        eframe::egui::Key::Space => space.to_string(),
        k => k.symbol_or_name().to_string(),
    };
    let mods: Vec<&str> = if mac {
        [(cmd, "⌘"), (ctrl, "⌃"), (alt, "⌥"), (shift, "⇧")].into_iter().filter(|(on, _)| *on).map(|(_, s)| s).collect()
    } else {
        [(ctrl, "Ctrl"), (shift, "Shift"), (alt, "Alt")].into_iter().filter(|(on, _)| *on).map(|(_, s)| s).collect()
    };
    if mac { format!("{}{key}", mods.concat()) } else { mods.into_iter().chain([key.as_str()]).collect::<Vec<_>>().join("+") }
}

/// Un agente que se puede abrir desde el último paso.
#[derive(Debug, PartialEq, Eq)]
pub struct Agent {
    /// El ejecutable (y el comando de la pestaña nueva).
    pub command: &'static str,
    /// Cómo se llama (es igual en todos los idiomas).
    pub name: &'static str,
}

/// Los agentes que se buscan, en el orden en que se ofrecen.
pub const AGENTS: &[Agent] = &[
    Agent { command: "claude", name: "Claude Code" },
    Agent { command: "codex", name: "Codex" },
    Agent { command: "agy", name: "Antigravity" },
    Agent { command: "opencode", name: "OpenCode" },
    Agent { command: "gemini", name: "Gemini" },
    Agent { command: "copilot", name: "Copilot" },
    Agent { command: "cursor-agent", name: "Cursor" },
    Agent { command: "amp", name: "Amp" },
    Agent { command: "goose", name: "Goose" },
    Agent { command: "qwen", name: "Qwen Code" },
    Agent { command: "crush", name: "Crush" },
    Agent { command: "droid", name: "Droid" },
    Agent { command: "cline", name: "Cline" },
    Agent { command: "kilocode", name: "Kilo Code" },
    Agent { command: "auggie", name: "Auggie" },
    Agent { command: "kimi", name: "Kimi" },
    Agent { command: "kiro-cli", name: "Kiro" },
    Agent { command: "grok", name: "Grok" },
    Agent { command: "devin", name: "Devin for Terminal" },
    Agent { command: "hermes", name: "Hermes Agent" },
    Agent { command: "mimo", name: "MiMo Code" },
    Agent { command: "openclaude", name: "OpenClaude" },
    Agent { command: "codebuddy", name: "CodeBuddy Code" },
    Agent { command: "commandcode", name: "Command Code" },
    Agent { command: "freebuff", name: "Freebuff" },
    Agent { command: "aider", name: "aider" },
];

/// Los agentes de [`AGENTS`] para los que `found` dice que hay ejecutable.
pub fn detect(found: impl Fn(&str) -> bool) -> Vec<&'static Agent> {
    AGENTS.iter().filter(|a| found(a.command)).collect()
}

/// Los agentes instalados: en el `PATH` o, si no, en las carpetas habituales (`platform::which`,
/// porque desde el Dock no siempre llega el `PATH` del shell).
pub fn installed() -> Vec<&'static Agent> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    detect(|c| on_path(&path, c) || crate::platform::which(c).is_some())
}

/// ¿Hay un ejecutable `name` en alguna carpeta de `path` (con el formato de la variable `PATH`)?
pub fn on_path(path: &OsStr, name: &str) -> bool {
    let names: Vec<String> =
        if cfg!(windows) { vec![format!("{name}.exe"), format!("{name}.cmd")] } else { vec![name.to_string()] };
    std::env::split_paths(path).any(|dir| names.iter().any(|n| dir.join(n).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_go_forward_and_back_without_leaving_the_tour() {
        assert_eq!(Step::ALL.len(), 4);
        assert_eq!(Step::default(), Step::Intro);
        assert!(Step::Intro.is_first() && !Step::Intro.is_last());
        assert_eq!(Step::Intro.next(), Step::Design);
        assert_eq!(Step::Design.next(), Step::Pet);
        assert_eq!(Step::Pet.next(), Step::Start);
        assert_eq!(Step::Start.next(), Step::Start);
        assert!(Step::Start.is_last());
        assert_eq!(Step::Start.prev(), Step::Pet);
        assert_eq!(Step::Intro.prev(), Step::Intro);
        assert_eq!(Step::at(99), Step::Start);
        for (i, s) in Step::ALL.iter().enumerate() {
            assert_eq!(s.index(), i);
            assert_eq!(Step::at(i), *s);
        }
    }

    #[test]
    fn every_feature_shortcut_comes_from_the_default_keys() {
        let none = HashMap::new();
        for f in FEATURES {
            assert!(!f.actions.is_empty(), "{} sin atajo", f.title);
            for a in f.actions {
                assert!(crate::config::DEFAULT_KEYS.iter().any(|(k, _)| k == a), "{a} no está en DEFAULT_KEYS");
                assert!(crate::keys::Action::from_name(a).is_some(), "{a} no es una acción");
                for mac in [true, false] {
                    assert!(shortcut(a, mac, &none, "Space").is_some(), "{a} sin atajo (mac={mac})");
                }
            }
        }
        assert!((4..=6).contains(&FEATURES.len()));
    }

    #[test]
    fn shortcuts_are_the_keys_of_each_platform() {
        let none = HashMap::new();
        let s = |a: &str, mac: bool| shortcut(a, mac, &none, "Space").unwrap();
        // macOS: ⌘ antes que ⌃ en la barra (⌃Espacio cambia el teclado).
        assert_eq!(s("palette", true), "⌘P");
        assert_eq!(s("settings", true), "⌘,");
        assert_eq!(s("review", true), "⌘⇧R");
        assert_eq!(s("reveal_secrets", true), "⌘⌥V");
        // Linux y Windows: `cmd` es Ctrl+Shift y `cmd+shift` suma Alt (Combo::physical).
        assert_eq!(s("palette", false), "Ctrl+Space");
        assert_eq!(s("settings", false), "Ctrl+Shift+,");
        assert_eq!(s("review", false), "Ctrl+Shift+Alt+R");
        assert_eq!(s("toggle_sidebar", false), "Ctrl+Shift+B");
        assert_eq!(shortcut("no_existe", true, &none, "Space"), None);
    }

    #[test]
    fn a_custom_key_wins_over_the_default() {
        let custom = HashMap::from([("review".to_string(), "cmd+alt+r".to_string())]);
        assert_eq!(shortcut("review", true, &custom, "Space").as_deref(), Some("⌘⌥R"));
        assert_eq!(shortcut("palette", true, &custom, "Espacio").as_deref(), Some("⌘P"));
        assert_eq!(label("ctrl+space", true, "Espacio").as_deref(), Some("⌃Espacio"));
    }

    #[test]
    fn detects_agents_with_a_fake_path() {
        let root = std::env::temp_dir().join(format!("nictalope-welcome-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let exe = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
        std::fs::write(a.join(exe("codex")), "").unwrap();
        std::fs::write(b.join(exe("claude")), "").unwrap();
        // Una carpeta llamada como un agente no cuenta.
        std::fs::create_dir_all(b.join(exe("gemini"))).unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        let found: Vec<&str> = detect(|n| on_path(&path, n)).iter().map(|a| a.command).collect();
        assert_eq!(found, ["claude", "codex"]);
        assert!(detect(|n| on_path(OsStr::new(""), n)).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn agents_are_the_ones_the_app_knows() {
        for a in AGENTS {
            assert!(crate::sessions::AGENTS.iter().any(|(bin, _)| bin == &a.command), "{} no se reconoce", a.command);
        }
    }
}
