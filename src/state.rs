//! Estado de la sesión entre ejecuciones (~/Library/Application Support/nictalope/state.json):
//! pestañas, splits, carpeta de cada panel y la conversación del agente para retomarla.
//! El tema y las mascotas viven en `config.toml`; si un `state.json` viejo los traía, se migran una vez.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::layout::Dir;

pub const VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct State {
    pub version: u32,
    pub sidebar_visible: Option<bool>,
    /// El sidebar como riel de solo íconos (⌘⌥B); `None` = lo que diga `[sidebar] style`.
    #[serde(default)]
    pub sidebar_rail: Option<bool>,
    pub font_size: Option<f32>,
    pub active: usize,
    pub tabs: Vec<SavedNode>,
    /// Ya se mostró la bienvenida.
    #[serde(default)]
    pub welcomed: bool,
    /// Idioma elegido en la app (gana sobre `[ui] language`).
    #[serde(default)]
    pub language: Option<String>,
    /// Ya se avisó lo que cuesta prender el daemon (`[daemon] enabled`).
    #[serde(default)]
    pub daemon_notice: bool,
    /// `true` cuando la ventana se cerró normalmente; `false` mientras corre la app.
    /// Si al abrir sigue en `false`, la app se cerró inesperadamente y se recupera la última sesión.
    #[serde(default = "default_clean_exit")]
    pub clean_exit: bool,
    /// Decisión explícita del usuario al cerrar (`Some(true)` conservar, `Some(false)` descartar).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_session: Option<bool>,
}

fn default_clean_exit() -> bool {
    true
}

/// Cómo abrir la sesión al arrancar la app según el estado guardado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreMode {
    /// La app no cerró limpiamente (`clean_exit == false`): siempre recupera lo último.
    CrashRecovery,
    /// Cierre limpio donde se conservó la sesión.
    Normal,
    /// Empezar limpio (sin pestañas guardadas o descartadas al cerrar).
    Fresh,
}

/// Decide si hay que restaurar las pestañas guardadas al arrancar.
pub fn restore_mode(restore_sessions: bool, saved: &State) -> RestoreMode {
    if saved.tabs.is_empty() {
        return RestoreMode::Fresh;
    }
    if !saved.clean_exit {
        return RestoreMode::CrashRecovery;
    }
    match saved.keep_session {
        Some(true) => RestoreMode::Normal,
        Some(false) => RestoreMode::Fresh,
        None if restore_sessions => RestoreMode::Normal,
        None => RestoreMode::Fresh,
    }
}

/// Tema y mascotas que versiones anteriores guardaban en `state.json`.
#[derive(Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct LegacyLook {
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub pets: Option<Vec<String>>,
}

impl LegacyLook {
    pub fn is_empty(&self) -> bool {
        self.theme.is_none() && self.pets.is_none()
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedNode {
    Leaf {
        cwd: Option<PathBuf>,
        command: Option<String>,
        agent: Option<String>,
        session_id: Option<String>,
        focused: bool,
        /// Perfil de cuenta del panel (para retomar la conversación con la misma cuenta).
        #[serde(default)]
        profile: Option<String>,
        /// Carpeta de configuración de Claude (`CLAUDE_CONFIG_DIR`) cuando el panel usó otra cuenta sin perfil.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        claude_dir: Option<PathBuf>,
        /// El panel en el daemon (`[daemon] enabled`): al reabrir se reconecta en vez de recrearse.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        daemon: Option<DaemonRef>,
    },
    Split {
        row: bool,
        ratio: f32,
        a: Box<SavedNode>,
        b: Box<SavedNode>,
    },
}

/// Un panel que vive en el daemon: su id, la clave para reconectarse y su tamaño (para que la
/// pantalla se repita con el ancho que tenía).
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct DaemonRef {
    pub id: u64,
    pub key: String,
    #[serde(default)]
    pub cols: u16,
    #[serde(default)]
    pub rows: u16,
}

impl SavedNode {
    pub fn dir(row: bool) -> Dir {
        if row { Dir::Row } else { Dir::Column }
    }
}

/// Comando para retomar la conversación de un agente al reabrir nictalope.
pub fn resume_command(agent: Option<&str>, session_id: Option<&str>, command: Option<&str>) -> Option<String> {
    match (agent, session_id) {
        (Some("claude"), Some(id)) => Some(format!("claude --resume {id}")),
        (Some("claude"), None) => Some("claude --continue".into()),
        (Some("codex"), _) => Some("codex resume --last".into()),
        (Some("agy"), _) => Some("agy -c".into()),
        // La demo de la bienvenida no se vuelve a abrir sola.
        (Some("demo"), _) => None,
        (Some(_), _) => command.map(str::to_string),
        (None, _) => None,
    }
}

pub fn path() -> PathBuf {
    crate::config::data_dir().join("state.json")
}

pub fn parse(text: &str) -> Option<(State, LegacyLook)> {
    let s: State = serde_json::from_str(text).ok()?;
    if s.version != VERSION {
        return None;
    }
    let legacy: LegacyLook = serde_json::from_str(text).unwrap_or_default();
    Some((s, legacy))
}

/// Carga `state_path` y, si traía `theme` o `pets` de versiones anteriores, los migra una sola vez
/// a `config_path` (sin pisar lo que ya diga `config.toml`) y reescribe `state_path` sin ellos.
pub fn load_from(state_path: &Path, config_path: &Path) -> Option<State> {
    let text = std::fs::read_to_string(state_path).ok()?;
    let (state, legacy) = parse(&text)?;
    if !legacy.is_empty()
        && crate::settings::migrate_file(config_path, legacy.theme.as_deref(), legacy.pets.as_deref()).is_ok()
        && let Ok(json) = serde_json::to_string_pretty(&state)
    {
        write_private(state_path, &json);
    }
    Some(state)
}

pub fn load() -> Option<State> {
    load_from(&path(), &crate::config::config_path())
}

pub fn save(state: &State) {
    if let Ok(json) = serde_json::to_string_pretty(state) {
        write_private(&path(), &json);
    }
}

/// Escritura atómica (tmp + rename) y solo legible por tu usuario (0600):
/// el estado guarda carpetas e ids de conversaciones.
pub fn write_private(p: &std::path::Path, contents: &str) {
    use std::io::Write;
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = p.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&tmp);
    if let Ok(mut f) = file
        && f.write_all(contents.as_bytes()).is_ok()
    {
        let _ = std::fs::rename(&tmp, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_uses_exact_claude_session() {
        assert_eq!(resume_command(Some("claude"), Some("abc"), None).as_deref(), Some("claude --resume abc"));
        assert_eq!(resume_command(None, None, Some("npm run dev")), None);
        assert_eq!(resume_command(Some("demo"), None, Some("nictalope demo-agent")), None);
    }

    #[test]
    fn roundtrip() {
        let s = State {
            version: VERSION,
            tabs: vec![SavedNode::Split {
                row: true,
                ratio: 0.4,
                a: Box::new(SavedNode::Leaf {
                    cwd: None,
                    command: None,
                    agent: None,
                    session_id: None,
                    focused: true,
                    profile: None,
                    claude_dir: None,
                    daemon: None,
                }),
                b: Box::new(SavedNode::Leaf {
                    cwd: Some("/tmp".into()),
                    command: Some("claude".into()),
                    agent: Some("claude".into()),
                    session_id: Some("x".into()),
                    focused: false,
                    profile: Some("Trabajo".into()),
                    claude_dir: Some("/Users/u/.claude-work".into()),
                    daemon: Some(DaemonRef { id: 9_007_199_254_740_991, key: "k".repeat(64), cols: 120, rows: 40 }),
                }),
            }],
            ..Default::default()
        };
        let back: State = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back == s);
    }

    #[test]
    fn state_never_serializes_theme_or_pets() {
        let old = r#"{"version":1,"theme":"dracula","pets":["gato","zorro"],"active":0,"tabs":[],"welcomed":true}"#;
        let (s, legacy) = parse(old).unwrap();
        assert_eq!(legacy.theme.as_deref(), Some("dracula"));
        assert_eq!(legacy.pets, Some(vec!["gato".to_string(), "zorro".to_string()]));
        assert!(s.welcomed);
        let saved = serde_json::to_string_pretty(&s).unwrap();
        assert!(!saved.contains("\"theme\""), "{saved}");
        assert!(!saved.contains("\"pets\""), "{saved}");
    }

    #[test]
    fn migrates_legacy_theme_and_pets_when_config_lacks_them() {
        let dir = std::env::temp_dir().join(format!("nictalope-state-mig-1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let st_path = dir.join("state.json");
        std::fs::write(&cfg_path, "# mi config\n[font]\nsize = 14.0\n").unwrap();
        std::fs::write(&st_path, r#"{"version":1,"theme":"dracula","pets":["gato"],"active":0,"tabs":[],"welcomed":true}"#)
            .unwrap();

        let s = load_from(&st_path, &cfg_path).unwrap();
        assert!(s.welcomed);
        let cfg_text = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(cfg_text.contains("# mi config"), "{cfg_text}");
        let cfg: crate::config::Config = toml::from_str(&cfg_text).unwrap();
        assert_eq!(cfg.theme.as_deref(), Some("dracula"));
        assert_eq!(cfg.font.size, 14.0);
        assert!(cfg.pet.enabled);
        assert_eq!(cfg.pet.kinds, vec!["gato".to_string()]);

        let st_text = std::fs::read_to_string(&st_path).unwrap();
        assert!(!st_text.contains("\"theme\""), "{st_text}");
        assert!(!st_text.contains("\"pets\""), "{st_text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migration_does_not_overwrite_existing_config_theme_or_pets() {
        let dir = std::env::temp_dir().join(format!("nictalope-state-mig-2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");
        let st_path = dir.join("state.json");
        let initial = "# cabecera\ntheme = \"nord\"\n\n[pet]\nenabled = true\nkinds = [\"zorro\"]\n";
        std::fs::write(&cfg_path, initial).unwrap();
        std::fs::write(&st_path, r#"{"version":1,"theme":"dracula","pets":["gato"],"active":0,"tabs":[],"welcomed":true}"#)
            .unwrap();

        let _ = load_from(&st_path, &cfg_path).unwrap();
        assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), initial);
        let st_text = std::fs::read_to_string(&st_path).unwrap();
        assert!(!st_text.contains("\"theme\"") && !st_text.contains("\"pets\""), "{st_text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migration_creates_config_from_template_when_missing() {
        let dir = std::env::temp_dir().join(format!("nictalope-state-mig-3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("sub").join("config.toml");
        let st_path = dir.join("state.json");
        std::fs::write(&st_path, r#"{"version":1,"theme":"dracula","pets":[],"active":0,"tabs":[],"welcomed":false}"#).unwrap();

        let _ = load_from(&st_path, &cfg_path).unwrap();
        let cfg_text = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(cfg_text.starts_with("# nictalope — configuración\n"));
        let cfg: crate::config::Config = toml::from_str(&cfg_text).unwrap();
        assert_eq!(cfg.theme.as_deref(), Some("dracula"));
        assert!(!cfg.pet.enabled);
        let st_text = std::fs::read_to_string(&st_path).unwrap();
        assert!(!st_text.contains("\"theme\"") && !st_text.contains("\"pets\""), "{st_text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un state.json de antes del daemon se sigue leyendo (sin `daemon`), y sin daemon no se escribe.
    #[test]
    fn daemon_id_is_optional() {
        let old = r#"{"version":1,"active":0,"tabs":[{"kind":"leaf","cwd":null,"command":null,"agent":null,"session_id":null,"focused":true}]}"#;
        let s: State = serde_json::from_str(old).unwrap();
        assert!(matches!(&s.tabs[0], SavedNode::Leaf { daemon: None, .. }));
        assert!(!serde_json::to_string(&s).unwrap().contains("\"daemon\""));
        assert!(s.clean_exit);
        assert_eq!(s.keep_session, None);
    }

    #[test]
    fn crash_recovery_always_restores_even_when_restore_sessions_is_false() {
        let leaf = SavedNode::Leaf {
            cwd: None,
            command: None,
            agent: None,
            session_id: None,
            focused: true,
            profile: None,
            claude_dir: None,
            daemon: None,
        };
        let crashed = State { version: VERSION, tabs: vec![leaf.clone()], clean_exit: false, ..Default::default() };
        assert_eq!(restore_mode(false, &crashed), RestoreMode::CrashRecovery);
        assert_eq!(restore_mode(true, &crashed), RestoreMode::CrashRecovery);

        let kept = State {
            version: VERSION,
            tabs: vec![leaf.clone()],
            clean_exit: true,
            keep_session: Some(true),
            ..Default::default()
        };
        assert_eq!(restore_mode(false, &kept), RestoreMode::Normal);

        let discarded = State {
            version: VERSION,
            tabs: vec![leaf.clone()],
            clean_exit: true,
            keep_session: Some(false),
            ..Default::default()
        };
        assert_eq!(restore_mode(true, &discarded), RestoreMode::Fresh);

        let legacy = State { version: VERSION, tabs: vec![leaf], clean_exit: true, keep_session: None, ..Default::default() };
        assert_eq!(restore_mode(true, &legacy), RestoreMode::Normal);
        assert_eq!(restore_mode(false, &legacy), RestoreMode::Fresh);

        let empty = State { version: VERSION, tabs: vec![], clean_exit: false, ..Default::default() };
        assert_eq!(restore_mode(true, &empty), RestoreMode::Fresh);
    }
}
