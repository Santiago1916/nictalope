//! Compositor de prompts: un editor de varias líneas para escribirle al agente con el ratón, con
//! `@archivo`, una biblioteca de prompts y el historial de lo que ya mandaste.
//!
//! - Biblioteca: `~/.config/nictalope/prompts/*.md` (tuyos), y los comandos de Claude
//!   (`.claude/commands/` del proyecto y `~/.claude/commands/`), que se insertan como `/nombre`.
//! - Historial: los últimos prompts enviados, en la carpeta de estado.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::layout::PaneId;

const HISTORY_MAX: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Un prompt tuyo: se inserta su texto.
    Mine,
    /// Un prompt de un plugin aprobado: se inserta su texto.
    Plugin,
    /// Comando de Claude del proyecto: se inserta `/nombre`.
    Project,
    /// Comando de Claude de tu usuario.
    User,
}

#[derive(Clone, Debug)]
pub struct Snippet {
    pub name: String,
    pub description: String,
    pub body: String,
    pub source: Source,
}

impl Snippet {
    /// Lo que se inserta en el editor.
    pub fn insertion(&self) -> String {
        match self.source {
            Source::Mine | Source::Plugin => self.body.clone(),
            Source::Project | Source::User => format!("/{} ", self.name),
        }
    }
}

/// El editor abierto.
pub struct Composer {
    pub pane: PaneId,
    pub text: String,
    pub cwd: Option<PathBuf>,
    pub library: Vec<Snippet>,
    /// Fila elegida en la lista de `@archivos`.
    pub pick: usize,
    /// Nombre a medio escribir para guardar en la biblioteca.
    pub saving: Option<String>,
    /// Cursor que hay que poner en el próximo cuadro (índice de carácter).
    pub set_cursor: Option<usize>,
    pub focus: bool,
}

impl Composer {
    pub fn new(pane: PaneId, cwd: Option<PathBuf>, text: String) -> Self {
        let library = library(cwd.as_deref());
        let end = text.chars().count();
        Self { pane, text, cwd, library, pick: 0, saving: None, set_cursor: Some(end), focus: true }
    }
}

/// Si el cursor está al final de una palabra que empieza con `@`, devuelve dónde empieza (en
/// caracteres) y lo que va escrito después de la `@`.
pub fn mention_at(text: &str, cursor: usize) -> Option<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let mut i = cursor;
    while i > 0 && !chars[i - 1].is_whitespace() {
        i -= 1;
        if chars[i] == '@' {
            // La @ tiene que abrir la palabra (no un correo como yo@x.com).
            if i == 0 || chars[i - 1].is_whitespace() {
                return Some((i, chars[i + 1..cursor].iter().collect()));
            }
            return None;
        }
    }
    None
}

/// Reemplaza `@consulta` (de `start` al cursor) por `@ruta ` y devuelve el cursor nuevo.
pub fn insert_mention(text: &mut String, start: usize, cursor: usize, path: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let before: String = chars[..start].iter().collect();
    let after: String = chars[cursor..].iter().collect();
    let token = format!("@{path} ");
    *text = format!("{before}{token}{after}");
    start + token.chars().count()
}

/// Inserta `s` en la posición `cursor` (en caracteres) y devuelve el cursor nuevo.
pub fn insert_at(text: &mut String, cursor: usize, s: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let before: String = chars[..cursor].iter().collect();
    let after: String = chars[cursor..].iter().collect();
    *text = format!("{before}{s}{after}");
    cursor + s.chars().count()
}

pub fn prompts_dir() -> PathBuf {
    config::config_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")).join("prompts")
}

/// Separa el frontmatter (`---` … `---`) y saca la `description`.
fn split_frontmatter(text: &str) -> (String, String) {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else {
        return (String::new(), text.to_string());
    };
    let Some(end) = rest.find("\n---") else { return (String::new(), text.to_string()) };
    let desc = rest[..end]
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .map(|d| d.trim().trim_matches(['"', '\'']).to_string())
        .unwrap_or_default();
    let body = rest[end + 4..].trim_start_matches(['\r', '\n']).to_string();
    (desc, body)
}

/// Primera línea con texto (la descripción cuando no hay frontmatter).
fn first_line(body: &str) -> String {
    let l = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    l.trim_start_matches('#').trim().chars().take(90).collect()
}

/// Lee los `.md` de `dir` (y sus subcarpetas, como hace Claude).
fn read_dir(dir: &Path, source: Source, out: &mut Vec<Snippet>) {
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                if depth < 3 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("");
            if !matches!(ext, "md" | "txt") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let (desc, body) = split_frontmatter(&text);
            let description = if desc.is_empty() { first_line(&body) } else { desc };
            out.push(Snippet { name, description, body: body.trim_end().to_string(), source });
        }
    }
}

/// Tus prompts primero, después los comandos del proyecto y los de tu usuario.
pub fn library(cwd: Option<&Path>) -> Vec<Snippet> {
    let mut out = Vec::new();
    read_dir(&prompts_dir(), Source::Mine, &mut out);
    for d in crate::plugins::prompt_dirs() {
        read_dir(&d, Source::Plugin, &mut out);
    }
    // Los comandos del proyecto pueden estar en la carpeta o en alguna de arriba (la raíz del repo).
    if let Some(cwd) = cwd {
        let mut dir = Some(cwd);
        while let Some(d) = dir {
            let cmds = d.join(".claude/commands");
            if cmds.is_dir() {
                read_dir(&cmds, Source::Project, &mut out);
                break;
            }
            if d.join(".git").exists() {
                break;
            }
            dir = d.parent();
        }
    }
    let user = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
        .map(|d| d.join("commands"));
    if let Some(u) = user {
        read_dir(&u, Source::User, &mut out);
    }
    let rank = |s: Source| match s {
        Source::Mine => 0,
        Source::Plugin => 1,
        Source::Project => 2,
        Source::User => 3,
    };
    out.sort_by(|a, b| rank(a.source).cmp(&rank(b.source)).then_with(|| a.name.cmp(&b.name)));
    // Un mismo comando en el proyecto y en el usuario: gana el del proyecto.
    let cmd = |s: Source| matches!(s, Source::Project | Source::User);
    out.dedup_by(|b, a| a.name == b.name && cmd(a.source) && cmd(b.source));
    out
}

/// Nombre de archivo seguro a partir del nombre que escribiste.
fn slug(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "prompt".into() } else { s }
}

/// Guarda el prompt en tu biblioteca. Devuelve la ruta (sin pisar uno que ya exista).
pub fn save(name: &str, body: &str) -> std::io::Result<PathBuf> {
    let dir = prompts_dir();
    std::fs::create_dir_all(&dir)?;
    let base = slug(name);
    let mut path = dir.join(format!("{base}.md"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}-{n}.md"));
        n += 1;
    }
    std::fs::write(&path, format!("{}\n", body.trim_end()))?;
    Ok(path)
}

#[derive(Default, Serialize, Deserialize)]
pub struct History {
    pub items: Vec<String>,
}

fn history_path() -> PathBuf {
    crate::paths::data_dir().join("prompt-history.json")
}

impl History {
    pub fn load() -> Self {
        std::fs::read_to_string(history_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// El más reciente primero; uno repetido sube arriba.
    pub fn push(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.items.retain(|t| t != text);
        self.items.insert(0, text.to_string());
        self.items.truncate(HISTORY_MAX);
        if let Ok(json) = serde_json::to_string(self) {
            crate::state::write_private(&history_path(), &json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_mention_under_the_cursor() {
        assert_eq!(mention_at("mira @src/ma", 12), Some((5, "src/ma".into())));
        assert_eq!(mention_at("@", 1), Some((0, String::new())));
        assert_eq!(mention_at("escríbele a yo@x.com", 20), None);
        assert_eq!(mention_at("@src/a.rs listo", 15), None);
        // Con tildes: los índices son de caracteres, no de bytes.
        assert_eq!(mention_at("revisá @car", 11), Some((7, "car".into())));
    }

    #[test]
    fn inserts_mentions_and_text() {
        let mut t = "mira @ca y dime".to_string();
        let c = insert_mention(&mut t, 5, 8, "src/carrito.rs");
        assert_eq!(t, "mira @src/carrito.rs  y dime");
        assert_eq!(c, 21);
        let mut t = "ñandú".to_string();
        assert_eq!(insert_at(&mut t, 2, "X"), 3);
        assert_eq!(t, "ñaXndú");
    }

    #[test]
    fn reads_frontmatter_and_slugs() {
        let (d, b) = split_frontmatter("---\ndescription: \"Revisa el PR\"\nallowed-tools: Bash\n---\n\nHaz esto\n");
        assert_eq!((d.as_str(), b.as_str()), ("Revisa el PR", "Haz esto\n"));
        let (d, b) = split_frontmatter("# Título\ncuerpo");
        assert_eq!((d.as_str(), first_line(&b).as_str()), ("", "Título"));
        assert_eq!(slug(" Revisar PR / rápido "), "revisar-pr---rápido");
        assert_eq!(slug("///"), "prompt");
    }

    #[test]
    fn commands_insert_as_slash() {
        let s = Snippet { name: "deploy".into(), description: String::new(), body: "x".into(), source: Source::Project };
        assert_eq!(s.insertion(), "/deploy ");
        let m = Snippet { source: Source::Mine, ..s };
        assert_eq!(m.insertion(), "x");
    }
}
