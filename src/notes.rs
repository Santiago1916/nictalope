//! Notas en Markdown para anotar procesos, checklists y comandos frecuentes.
//!
//! - **Generales:** `~/.config/nictalope/notes/*.md` (junto a `config.toml`; respeta `NICTALOPE_CONFIG`).
//! - **De proyecto (privadas):** `<data_dir>/notes/<proyecto-hash>/*.md`, asociadas a la raíz del repo
//!   (o carpeta) del panel activo sin ensuciar `git status`.
//! - **Compartidas del repo:** si existe `.nictalope/notes/*.md` en el repositorio, también se listan.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{config, git_info};

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct NotesConfig {
    /// Activa el panel lateral de notas y sus entradas en `⌘P`.
    pub enabled: bool,
    /// Ancho inicial del panel lateral de notas.
    pub width: f32,
}

impl Default for NotesConfig {
    fn default() -> Self {
        Self { enabled: true, width: 400.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteScope {
    /// Nota personal disponible desde cualquier carpeta (`~/.config/nictalope/notes/`).
    Global,
    /// Nota privada atada al proyecto/repositorio actual (`<data_dir>/notes/<repo>/`).
    Project,
    /// Nota versionada dentro del repositorio (`.nictalope/notes/`).
    RepoShared,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteMeta {
    pub path: PathBuf,
    pub title: String,
    pub preview: String,
    pub scope: NoteScope,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskItem {
    /// Índice de línea (base 0) en el Markdown para poder alternar `[ ]` ↔ `[x]`.
    pub line_idx: usize,
    pub checked: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeSnippet {
    pub lang: String,
    pub code: String,
}

pub fn global_notes_dir() -> PathBuf {
    config::config_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")).join("notes")
}

/// Raíz canónica del proyecto para `cwd` (la raíz principal del repo git, o la propia carpeta).
pub fn project_root(cwd: Option<&Path>) -> Option<PathBuf> {
    let dir = cwd?;
    if let Some(repo) = git_info::find_repo(dir) { Some(repo.main) } else { Some(dir.to_path_buf()) }
}

pub fn project_notes_dir(root: &Path) -> PathBuf {
    let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let name = canon
        .file_name()
        .map(|n| sanitize_slug(&n.to_string_lossy()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "proyecto".into());
    let mut hasher = Sha256::new();
    hasher.update(canon.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let short_hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    crate::paths::data_dir().join("notes").join(format!("{name}-{short_hex}"))
}

pub fn repo_shared_notes_dir(root: &Path) -> PathBuf {
    root.join(".nictalope").join("notes")
}

/// Lista todas las notas relevantes para `cwd` (primero las del proyecto, luego las generales).
pub fn list_notes(cwd: Option<&Path>) -> Vec<NoteMeta> {
    let mut out = Vec::new();
    if let Some(root) = project_root(cwd) {
        read_notes_dir(&project_notes_dir(&root), NoteScope::Project, &mut out);
        read_notes_dir(&repo_shared_notes_dir(&root), NoteScope::RepoShared, &mut out);
    }
    read_notes_dir(&global_notes_dir(), NoteScope::Global, &mut out);
    out
}

fn read_notes_dir(dir: &Path, scope: NoteScope, out: &mut Vec<NoteMeta>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|x| x.to_str()).is_some_and(|e| matches!(e, "md" | "txt")))
        .collect();
    files.sort();
    for path in files {
        let body = std::fs::read_to_string(&path).unwrap_or_default();
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let (title, preview) = summarize(&stem, &body);
        out.push(NoteMeta { path, title, preview, scope });
    }
}

pub fn summarize(fallback_stem: &str, body: &str) -> (String, String) {
    let mut lines = body.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or("");
    if let Some(h) = first.strip_prefix('#').map(|s| s.trim_start_matches('#').trim()).filter(|s| !s.is_empty()) {
        let prev = lines.next().unwrap_or("").chars().take(80).collect();
        (h.chars().take(60).collect(), prev)
    } else {
        let title = if fallback_stem.trim().is_empty() { "Nota".into() } else { fallback_stem.replace(['-', '_'], " ") };
        (title, first.chars().take(80).collect())
    }
}

pub fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() {
            for low in ch.to_lowercase() {
                out.push(low);
            }
            prev_dash = false;
        } else if matches!(ch, ' ' | '-' | '_' | '.') && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').chars().take(48).collect()
}

/// Crea una nota nueva con título `title` en la carpeta pedida (`Global` o `Project`) sin pisar existentes.
pub fn create_note(title: &str, scope: NoteScope, cwd: Option<&Path>) -> Result<PathBuf, String> {
    let dir = match scope {
        NoteScope::Global => global_notes_dir(),
        NoteScope::Project => {
            let root = project_root(cwd).unwrap_or_else(|| PathBuf::from("."));
            project_notes_dir(&root)
        }
        NoteScope::RepoShared => {
            let root = project_root(cwd).unwrap_or_else(|| PathBuf::from("."));
            repo_shared_notes_dir(&root)
        }
    };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let clean_title = if title.trim().is_empty() { "Proceso" } else { title.trim() };
    let slug = {
        let s = sanitize_slug(clean_title);
        if s.is_empty() { "nota".into() } else { s }
    };
    let mut candidate = dir.join(format!("{slug}.md"));
    let mut n = 2u32;
    while candidate.exists() {
        candidate = dir.join(format!("{slug}-{n}.md"));
        n += 1;
    }
    let initial = format!("# {clean_title}\n\n- [ ] Paso 1\n- [ ] Paso 2\n\n```sh\n# Comando de ejemplo\n```\n");
    std::fs::write(&candidate, initial).map_err(|e| e.to_string())?;
    Ok(candidate)
}

/// Saves a note atomically: the text goes to a temporary file next to it that is then renamed over
/// the note, so a crash or a full disk never leaves it half written. A note that is a link is
/// written where the link points, and an existing note keeps its permissions.
pub fn save_note(path: &Path, content: &str) -> Result<(), String> {
    use std::io::Write;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let parent = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "nota".into());
    let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        if let Ok(meta) = std::fs::metadata(&target) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        std::fs::rename(&tmp, &target)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Extrae las tareas `- [ ]` / `- [x]` (fuera de bloques de código) para poder marcarlas con un clic.
pub fn extract_tasks(markdown: &str) -> Vec<TaskItem> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (idx, line) in markdown.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some((checked, rest)) = parse_task_prefix(trimmed) {
            out.push(TaskItem { line_idx: idx, checked, text: rest.trim().to_string() });
        }
    }
    out
}

fn parse_task_prefix(trimmed: &str) -> Option<(bool, &str)> {
    let bullet_rest = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* "))?;
    if let Some(r) = bullet_rest.strip_prefix("[ ] ") {
        Some((false, r))
    } else if let Some(r) = bullet_rest.strip_prefix("[x] ").or_else(|| bullet_rest.strip_prefix("[X] ")) {
        Some((true, r))
    } else if bullet_rest == "[ ]" {
        Some((false, ""))
    } else if bullet_rest.eq_ignore_ascii_case("[x]") {
        Some((true, ""))
    } else {
        None
    }
}

/// Alterna el estado `[ ]` ↔ `[x]` en la línea `line_idx` conservando la sangría y los saltos de línea.
pub fn toggle_task_line(markdown: &str, line_idx: usize) -> Option<String> {
    let mut lines: Vec<String> = markdown.split('\n').map(str::to_string).collect();
    let line = lines.get_mut(line_idx)?;
    let had_cr = line.ends_with('\r');
    if had_cr {
        line.pop();
    }
    let indent_len = line.len() - line.trim_start().len();
    let indent = &line[..indent_len];
    let trimmed = &line[indent_len..];
    let replaced = if let Some(rest) = trimmed.strip_prefix("- [ ]") {
        format!("{indent}- [x]{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("- [x]").or_else(|| trimmed.strip_prefix("- [X]")) {
        format!("{indent}- [ ]{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("* [ ]") {
        format!("{indent}* [x]{rest}")
    } else {
        let rest = trimmed.strip_prefix("* [x]").or_else(|| trimmed.strip_prefix("* [X]"))?;
        format!("{indent}* [ ]{rest}")
    };
    *line = if had_cr { format!("{replaced}\r") } else { replaced };
    Some(lines.join("\n"))
}

/// Extrae los bloques de código con triple acento grave para ofrecer pegarlos o copiarlos con un clic.
pub fn extract_code_blocks(markdown: &str) -> Vec<CodeSnippet> {
    let mut out = Vec::new();
    let mut current: Option<(String, Vec<&str>)> = None;
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            if let Some((lang, buf)) = current.take() {
                let code = buf.join("\n").trim().to_string();
                if !code.is_empty() {
                    out.push(CodeSnippet { lang, code });
                }
            } else {
                let lang = fence_rest.split_whitespace().next().unwrap_or("").to_string();
                current = Some((lang, Vec::new()));
            }
        } else if let Some((_, buf)) = current.as_mut() {
            buf.push(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_saved_whole_and_keep_their_permissions() {
        let dir = std::env::temp_dir().join(format!("nictalope-notes-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let note = dir.join("deploy.md");
        save_note(&note, "# uno\n").unwrap();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "# uno\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        save_note(&note, "# dos\n").unwrap();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "# dos\n");
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "no temporary file left behind: {left:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&note).unwrap().permissions().mode() & 0o777, 0o600);
            // A note that is a link is written where it points; the link stays a link.
            let link = dir.join("link.md");
            std::os::unix::fs::symlink(&note, &link).unwrap();
            save_note(&link, "# tres\n").unwrap();
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read_to_string(&note).unwrap(), "# tres\n");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tasks_and_toggle_preserve_markdown_and_ignore_fences() {
        let md = "# Deploy\n- [ ] Revisar rama\n```sh\n- [ ] no es tarea\n```\n  - [x] Correr tests\n";
        let tasks = extract_tasks(md);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0], TaskItem { line_idx: 1, checked: false, text: "Revisar rama".into() });
        assert_eq!(tasks[1], TaskItem { line_idx: 5, checked: true, text: "Correr tests".into() });

        let next = toggle_task_line(md, 1).unwrap();
        assert!(next.contains("- [x] Revisar rama"));
        let back = toggle_task_line(&next, 5).unwrap();
        assert!(back.contains("  - [ ] Correr tests"));
    }

    #[test]
    fn extracts_fenced_code_blocks() {
        let md = "Texto\n```bash\ncargo test\ncargo clippy\n```\nOtro\n```\nls -la\n```";
        let blocks = extract_code_blocks(md);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].lang, "bash");
        assert_eq!(blocks[0].code, "cargo test\ncargo clippy");
        assert_eq!(blocks[1].code, "ls -la");
    }

    #[test]
    fn slug_and_summary_are_clean() {
        assert_eq!(sanitize_slug("Guía de Deploy v1.0!"), "guía-de-deploy-v1-0");
        let (title, prev) = summarize("mi-nota", "# Paso a paso\nValidar migraciones antes de subir");
        assert_eq!(title, "Paso a paso");
        assert_eq!(prev, "Validar migraciones antes de subir");
    }
}
