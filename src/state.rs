//! Estado entre ejecuciones (~/Library/Application Support/nictalope/state.json):
//! pestañas, splits, carpeta de cada panel y la conversación del agente para retomarla.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::layout::Dir;

pub const VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct State {
    pub version: u32,
    pub theme: Option<String>,
    pub sidebar_visible: Option<bool>,
    pub font_size: Option<f32>,
    pub active: usize,
    pub tabs: Vec<SavedNode>,
    /// Mascotas elegidas en el sidebar (gana sobre `[pet] kinds`).
    #[serde(default)]
    pub pets: Option<Vec<String>>,
    /// Ya se mostró la bienvenida.
    #[serde(default)]
    pub welcomed: bool,
    /// Idioma elegido en la app (gana sobre `[ui] language`).
    #[serde(default)]
    pub language: Option<String>,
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
    },
    Split {
        row: bool,
        ratio: f32,
        a: Box<SavedNode>,
        b: Box<SavedNode>,
    },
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
        (Some(_), _) => command.map(str::to_string),
        (None, _) => None,
    }
}

pub fn path() -> PathBuf {
    crate::config::data_dir().join("state.json")
}

pub fn load() -> Option<State> {
    let text = std::fs::read_to_string(path()).ok()?;
    let s: State = serde_json::from_str(&text).ok()?;
    (s.version == VERSION).then_some(s)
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
                }),
                b: Box::new(SavedNode::Leaf {
                    cwd: Some("/tmp".into()),
                    command: Some("claude".into()),
                    agent: Some("claude".into()),
                    session_id: Some("x".into()),
                    focused: false,
                    profile: Some("Trabajo".into()),
                }),
            }],
            ..Default::default()
        };
        let back: State = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back == s);
    }
}
