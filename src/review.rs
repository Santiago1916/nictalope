//! Revisión de cambios: el diff de lo que cambió en el repo desde que arrancó la sesión del agente,
//! con comentarios por línea que vuelven al agente como un prompt.
//!
//! La base es el commit que había al `SessionStart`; así se ve también lo que el agente commiteó.
//! Los archivos nuevos sin rastrear se muestran completos, como agregados.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::layout::PaneId;

/// Árbol vacío de git: la base cuando el repo todavía no tiene commits.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// Tope de líneas por archivo (un lockfile regenerado no debe trabar la ventana).
const MAX_LINES: usize = 4000;
/// Archivos nuevos más grandes que esto no se leen.
const MAX_NEW_FILE: u64 = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// Encabezado `@@ -a,b +c,d @@`.
    Hunk,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    /// Con la ruta anterior.
    Renamed(String),
}

#[derive(Clone, Debug)]
pub struct FileDiff {
    pub path: String,
    pub status: FileStatus,
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
    pub binary: bool,
    pub truncated: bool,
    /// El agente de este panel lo editó (según `PostToolUse`).
    pub by_agent: bool,
}

impl FileDiff {
    fn new(path: String) -> Self {
        Self {
            path,
            status: FileStatus::Modified,
            added: 0,
            removed: 0,
            lines: Vec::new(),
            binary: false,
            truncated: false,
            by_agent: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub file: String,
    /// Número de línea: el nuevo, o el viejo si la línea fue borrada.
    pub line: u32,
    pub removed: bool,
    pub code: String,
    pub text: String,
}

impl Comment {
    pub fn is_on(&self, file: &str, l: &Line) -> bool {
        self.file == file
            && match l.kind {
                LineKind::Removed => self.removed && l.old == Some(self.line),
                LineKind::Added | LineKind::Context => !self.removed && l.new == Some(self.line),
                LineKind::Hunk => false,
            }
    }
}

/// Lo que se está revisando (vive mientras el modo revisión está abierto).
pub struct Review {
    pub pane: PaneId,
    pub root: PathBuf,
    pub base: String,
    pub agent_files: Vec<String>,
    pub files: Vec<FileDiff>,
    pub selected: usize,
    pub comments: Vec<Comment>,
    /// Comentario a medio escribir: (archivo, índice de la línea, texto).
    pub draft: Option<(usize, usize, String)>,
    pub only_agent: bool,
    pub scroll_to_top: bool,
}

impl Review {
    pub fn open(pane: PaneId, root: PathBuf, base: String, agent_files: Vec<String>) -> Result<Self, String> {
        let files = load(&root, &base, &agent_files)?;
        let only_agent = files.iter().any(|f| f.by_agent);
        Ok(Self {
            pane,
            root,
            base,
            agent_files,
            files,
            selected: 0,
            comments: Vec::new(),
            draft: None,
            only_agent,
            scroll_to_top: true,
        })
    }

    /// Vuelve a leer el diff, conservando el archivo elegido y los comentarios.
    pub fn reload(&mut self) -> Result<(), String> {
        let current = self.files.get(self.selected).map(|f| f.path.clone());
        self.files = load(&self.root, &self.base, &self.agent_files)?;
        self.selected = current.and_then(|c| self.files.iter().position(|f| f.path == c)).unwrap_or(0);
        self.draft = None;
        Ok(())
    }

    /// Índices de los archivos visibles con el filtro actual.
    pub fn visible(&self) -> Vec<usize> {
        (0..self.files.len()).filter(|&i| !self.only_agent || self.files[i].by_agent).collect()
    }

    pub fn short_base(&self) -> &str {
        if self.base == EMPTY_TREE { "∅" } else { &self.base[..self.base.len().min(7)] }
    }
}

pub(crate) fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args(["-c", "core.quotepath=false"]).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Raíz del repo que contiene `dir`.
pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    git(dir, &["rev-parse", "--show-toplevel"]).ok().map(|s| PathBuf::from(s.trim())).filter(|p| p.is_dir())
}

/// El commit actual, o el árbol vacío si todavía no hay commits.
pub fn head(root: &Path) -> String {
    git(root, &["rev-parse", "HEAD"]).map(|s| s.trim().to_string()).unwrap_or_else(|_| EMPTY_TREE.to_string())
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Lee el diff de `root` contra `base` (más los archivos nuevos sin rastrear).
pub fn load(root: &Path, base: &str, agent_files: &[String]) -> Result<Vec<FileDiff>, String> {
    // Si la base ya no existe (rebase, otro clon), se compara contra HEAD.
    let base = if git(root, &["cat-file", "-e", &format!("{base}^{{tree}}")]).is_ok() { base.to_string() } else { head(root) };
    let diff = git(root, &["diff", "--no-color", "--no-ext-diff", "--find-renames", "-U3", &base, "--"])?;
    let mut files = parse(&diff);
    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for path in untracked.split('\0').filter(|p| !p.is_empty()) {
        files.push(new_file(root, path));
    }
    let root_c = canonical(root);
    let mine: Vec<PathBuf> = agent_files.iter().map(|f| canonical(Path::new(f))).collect();
    for f in &mut files {
        let abs = root_c.join(&f.path);
        f.by_agent = mine.iter().any(|m| *m == abs || *m == root.join(&f.path));
    }
    files.sort_by(|a, b| b.by_agent.cmp(&a.by_agent).then_with(|| a.path.cmp(&b.path)));
    Ok(files)
}

fn new_file(root: &Path, path: &str) -> FileDiff {
    let mut f = FileDiff::new(path.to_string());
    f.status = FileStatus::Added;
    let full = root.join(path);
    let too_big = std::fs::metadata(&full).map(|m| m.len() > MAX_NEW_FILE).unwrap_or(true);
    match std::fs::read(&full).ok().filter(|_| !too_big).and_then(|b| String::from_utf8(b).ok()) {
        Some(text) => {
            let total = text.lines().count();
            f.lines.push(Line { kind: LineKind::Hunk, old: None, new: None, text: format!("@@ -0,0 +1,{total} @@") });
            for (i, l) in text.lines().enumerate() {
                if f.lines.len() > MAX_LINES {
                    f.truncated = true;
                    break;
                }
                f.lines.push(Line { kind: LineKind::Added, old: None, new: Some(i as u32 + 1), text: l.to_string() });
            }
            f.added = total;
        }
        None => f.binary = true,
    }
    f
}

/// Ruta de un encabezado `--- a/x` / `+++ b/x` (sin el prefijo, sin comillas).
fn header_path(s: &str) -> Option<String> {
    let s = s.trim_end_matches('\t').trim();
    let s = s.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(s);
    if s == "/dev/null" {
        return None;
    }
    Some(s.strip_prefix("a/").or_else(|| s.strip_prefix("b/")).unwrap_or(s).to_string())
}

/// `@@ -12,3 +14,5 @@ fn x()` → (12, 14).
fn hunk_start(s: &str) -> Option<(u32, u32)> {
    let mut it = s.split_whitespace().skip(1);
    let old = it.next()?.strip_prefix('-')?.split(',').next()?.parse().ok()?;
    let new = it.next()?.strip_prefix('+')?.split(',').next()?.parse().ok()?;
    Some((old, new))
}

/// Interpreta la salida de `git diff` (formato unificado).
pub fn parse(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for raw in diff.lines() {
        if let Some(rest) = raw.strip_prefix("diff --git ") {
            // Ruta provisional (se corrige con +++/rename to); sirve para binarios y modos.
            let path = rest.rsplit_once(" b/").map(|(_, b)| b.to_string()).unwrap_or_else(|| rest.to_string());
            files.push(FileDiff::new(path));
            in_hunk = false;
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if !in_hunk || raw.starts_with("@@") {
            if raw.starts_with("new file mode") {
                f.status = FileStatus::Added;
            } else if raw.starts_with("deleted file mode") {
                f.status = FileStatus::Deleted;
            } else if let Some(from) = raw.strip_prefix("rename from ") {
                f.status = FileStatus::Renamed(from.to_string());
            } else if let Some(to) = raw.strip_prefix("rename to ") {
                f.path = to.to_string();
            } else if raw.starts_with("Binary files ") || raw.starts_with("GIT binary patch") {
                f.binary = true;
            } else if let Some(p) = raw.strip_prefix("--- ") {
                if let (Some(p), FileStatus::Deleted) = (header_path(p), &f.status) {
                    f.path = p;
                }
            } else if let Some(p) = raw.strip_prefix("+++ ") {
                if let Some(p) = header_path(p) {
                    f.path = p;
                }
            } else if raw.starts_with("@@")
                && let Some((o, n)) = hunk_start(raw)
            {
                old = o;
                new = n;
                in_hunk = true;
                f.lines.push(Line { kind: LineKind::Hunk, old: None, new: None, text: raw.to_string() });
            }
            continue;
        }
        let (kind, text) = match raw.as_bytes().first() {
            Some(b'+') => (LineKind::Added, &raw[1..]),
            Some(b'-') => (LineKind::Removed, &raw[1..]),
            Some(b' ') => (LineKind::Context, &raw[1..]),
            Some(b'\\') => continue, // «\ No newline at end of file»
            None => (LineKind::Context, ""),
            _ => {
                in_hunk = false;
                continue;
            }
        };
        let line = match kind {
            LineKind::Added => {
                f.added += 1;
                new += 1;
                Line { kind, old: None, new: Some(new - 1), text: text.to_string() }
            }
            LineKind::Removed => {
                f.removed += 1;
                old += 1;
                Line { kind, old: Some(old - 1), new: None, text: text.to_string() }
            }
            _ => {
                old += 1;
                new += 1;
                Line { kind, old: Some(old - 1), new: Some(new - 1), text: text.to_string() }
            }
        };
        if f.lines.len() < MAX_LINES {
            f.lines.push(line);
        } else {
            f.truncated = true;
        }
    }
    files
}

/// El prompt que recibe el agente. `intro` y `removed` vienen traducidos; `removed` lleva `{file}`
/// y `{line}`.
pub fn prompt(comments: &[Comment], intro: &str, removed: &str) -> String {
    let mut out = String::from(intro);
    out.push('\n');
    for (i, c) in comments.iter().enumerate() {
        let place = if c.removed {
            removed.replace("{file}", &c.file).replace("{line}", &c.line.to_string())
        } else {
            format!("{}:{}", c.file, c.line)
        };
        out.push_str(&format!("\n{}. {place}\n", i + 1));
        let code = c.code.trim();
        if !code.is_empty() {
            let code: String = code.chars().take(160).collect();
            out.push_str(&format!("   > {code}\n"));
        }
        for l in c.text.trim().lines() {
            out.push_str(&format!("   {l}\n"));
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 1111111..2222222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,4 +1,5 @@ fn main() {
 uno
-dos
+DOS
+tres
 cuatro
\\ No newline at end of file
diff --git a/nuevo.txt b/nuevo.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/nuevo.txt
@@ -0,0 +1 @@
+hola
diff --git a/viejo.txt b/viejo.txt
deleted file mode 100644
--- a/viejo.txt
+++ /dev/null
@@ -1 +0,0 @@
-adiós
diff --git a/x.png b/x.png
Binary files a/x.png and b/x.png differ
diff --git a/antes.rs b/despues.rs
similarity index 90%
rename from antes.rs
rename to despues.rs
";

    #[test]
    fn parses_unified_diff() {
        let f = parse(DIFF);
        assert_eq!(f.len(), 5);
        assert_eq!(f[0].path, "src/a.rs");
        assert_eq!((f[0].added, f[0].removed), (2, 1));
        let nums: Vec<_> = f[0].lines.iter().map(|l| (l.kind, l.old, l.new)).collect();
        assert_eq!(
            nums,
            vec![
                (LineKind::Hunk, None, None),
                (LineKind::Context, Some(1), Some(1)),
                (LineKind::Removed, Some(2), None),
                (LineKind::Added, None, Some(2)),
                (LineKind::Added, None, Some(3)),
                (LineKind::Context, Some(3), Some(4)),
            ]
        );
        assert_eq!((f[1].path.as_str(), &f[1].status), ("nuevo.txt", &FileStatus::Added));
        assert_eq!((f[2].path.as_str(), &f[2].status, f[2].removed), ("viejo.txt", &FileStatus::Deleted, 1));
        assert!(f[3].binary);
        assert_eq!((f[4].path.as_str(), &f[4].status), ("despues.rs", &FileStatus::Renamed("antes.rs".into())));
    }

    #[test]
    fn comments_anchor_to_their_line() {
        let f = parse(DIFF);
        let c = Comment { file: "src/a.rs".into(), line: 2, removed: false, code: "DOS".into(), text: "x".into() };
        let on: Vec<_> = f[0].lines.iter().map(|l| c.is_on("src/a.rs", l)).collect();
        assert_eq!(on, vec![false, false, false, true, false, false]);
        let r = Comment { removed: true, ..c };
        assert!(r.is_on("src/a.rs", &f[0].lines[2]));
    }

    #[test]
    fn builds_the_prompt() {
        let cs = vec![
            Comment { file: "src/a.rs".into(), line: 2, removed: false, code: "  DOS ".into(), text: "en minúscula".into() },
            Comment { file: "b.rs".into(), line: 7, removed: true, code: String::new(), text: "¿por qué?\nexplica".into() },
        ];
        let p = prompt(&cs, "Comentarios:", "{file} (línea {line} borrada)");
        assert_eq!(
            p,
            "Comentarios:\n\n1. src/a.rs:2\n   > DOS\n   en minúscula\n\n2. b.rs (línea 7 borrada)\n   ¿por qué?\n   explica"
        );
    }

    #[test]
    fn reads_a_real_repo() {
        let dir = std::env::temp_dir().join(format!("nictalope-review-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| git(&dir, args).unwrap();
        if git(&dir, &["init", "-q"]).is_err() {
            return; // sin git en la máquina de pruebas
        }
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "base",
        ]);
        let base = head(&dir);
        std::fs::write(dir.join("a.txt"), "uno\ndos\n").unwrap();
        run(&["add", "a.txt"]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "a",
        ]);
        std::fs::write(dir.join("a.txt"), "uno\nDOS\n").unwrap();
        std::fs::write(dir.join("b.txt"), "nuevo\n").unwrap();
        let agent = vec![dir.join("b.txt").to_string_lossy().into_owned()];
        let files = load(&dir, &base, &agent).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(files.len(), 2);
        // El del agente va primero; el commiteado después de la base también aparece.
        assert_eq!((files[0].path.as_str(), files[0].by_agent, &files[0].status), ("b.txt", true, &FileStatus::Added));
        assert_eq!((files[1].path.as_str(), files[1].added, files[1].removed), ("a.txt", 2, 0));
    }
}
