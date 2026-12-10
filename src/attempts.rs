//! Mismo prompt a varios agentes: cada intento trabaja en su propio worktree de git (una carpeta
//! hermana del repo, `<repo>-intentos/<slug>-<n>`, con la rama `intento/<slug>-<n>` desde el HEAD),
//! y al final se comparan los diffs contra esa base para quedarse con uno.
//!
//! Todo lo que toca git se arma primero como una lista de comandos ([`GitCmd`]) para mostrarla tal
//! cual en la confirmación y recién después correrla.
//!
//! Retención: nada se borra solo. Al fusionar el elegido, la confirmación de descarte ya lo trae
//! marcado (su rama se borra con `branch -d`, que falla si no está fusionada). Para lo que quedó
//! olvidado, [`find_attempts`] + [`stale`] listan los intentos sin actividad hace [`STALE_DAYS`]
//! días (`git worktree list --porcelain` y `git branch --merged`) y [`sweep_plan`] arma los
//! comandos, que se muestran antes de correrlos.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::layout::{Dir, PaneId};
use crate::project::{PaneSpec, Plan};
use crate::review::{self, FileDiff};

pub const MIN: usize = 2;
pub const MAX: usize = 4;
/// Agentes que se ofrecen (si están instalados), en este orden.
pub const AGENTS: [&str; 4] = ["claude", "codex", "agy", "opencode"];
/// Largo máximo del slug (la carpeta y la rama lo llevan).
const SLUG_MAX: usize = 24;

/// Un comando de git con la carpeta donde corre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCmd {
    pub dir: PathBuf,
    pub args: Vec<String>,
}

impl GitCmd {
    pub fn new(dir: &Path, args: &[&str]) -> Self {
        Self { dir: dir.to_path_buf(), args: args.iter().map(|s| s.to_string()).collect() }
    }

    /// Tal como se mostraría en un terminal.
    pub fn display(&self) -> String {
        let quote = |s: &str| {
            if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@+".contains(c)) {
                s.to_string()
            } else {
                crate::mcp::shell_quote(s)
            }
        };
        let mut out = format!("git -C {}", quote(&self.dir.to_string_lossy()));
        for a in &self.args {
            out.push(' ');
            out.push_str(&quote(a));
        }
        out
    }

    pub fn run(&self) -> Result<String, String> {
        let args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        review::git(&self.dir, &args)
    }
}

/// Corre los comandos en orden y se detiene en el primero que falla: (índice, error).
pub fn run_all(cmds: &[GitCmd]) -> Result<(), (usize, String)> {
    for (i, c) in cmds.iter().enumerate() {
        c.run().map_err(|e| (i, e))?;
    }
    Ok(())
}

/// Un nombre corto y seguro para carpetas y ramas, sacado de las primeras palabras del prompt.
pub fn slug(prompt: &str) -> String {
    let mut out = String::new();
    // Se salta `@archivo` y `/comando`: no dicen de qué se trata.
    for word in prompt.split_whitespace().filter(|w| !w.starts_with('@') && !w.starts_with('/')) {
        let clean: String = word.chars().filter_map(fold).collect();
        if clean.is_empty() {
            continue;
        }
        let extra = if out.is_empty() { clean.len() } else { clean.len() + 1 };
        if out.len() + extra > SLUG_MAX {
            if out.is_empty() {
                out = clean[..SLUG_MAX].to_string();
            }
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(&clean);
    }
    if out.is_empty() { "intento".to_string() } else { out }
}

/// Minúscula ASCII sin tildes; lo que no sirve en una rama se descarta.
fn fold(c: char) -> Option<char> {
    let c = c.to_lowercase().next().unwrap_or(c);
    let c = match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        c => c,
    };
    c.is_ascii_alphanumeric().then_some(c)
}

/// `<padre>/<repo>-intentos`: fuera del repo, para que los intentos no aparezcan como archivos nuevos.
pub fn attempts_dir(repo: &Path) -> PathBuf {
    let name = repo.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
    repo.parent().unwrap_or(repo).join(format!("{name}-intentos"))
}

pub fn folder(repo: &Path, slug: &str, n: usize) -> PathBuf {
    attempts_dir(repo).join(format!("{slug}-{n}"))
}

pub fn branch(slug: &str, n: usize) -> String {
    format!("intento/{slug}-{n}")
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    review::git(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
}

/// El slug con un sufijo (`-b`, `-c`…) si alguna carpeta o rama de los `count` intentos ya existe.
pub fn free_slug(base: &str, count: usize, taken: impl Fn(&str, usize) -> bool) -> String {
    let free = |s: &str| (1..=count).all(|n| !taken(s, n));
    if free(base) {
        return base.to_string();
    }
    for c in 'b'..='z' {
        let s = format!("{base}-{c}");
        if free(&s) {
            return s;
        }
    }
    format!("{base}-{}", std::process::id())
}

pub fn add_worktree(repo: &Path, path: &Path, branch: &str, base: &str) -> GitCmd {
    GitCmd::new(repo, &["worktree", "add", "-b", branch, &path.to_string_lossy(), base])
}

pub fn commit_all(worktree: &Path, message: &str) -> Vec<GitCmd> {
    vec![GitCmd::new(worktree, &["add", "-A"]), GitCmd::new(worktree, &["commit", "-m", message])]
}

pub fn merge(repo: &Path, branch: &str) -> GitCmd {
    GitCmd::new(repo, &["merge", "--no-ff", "--no-edit", branch])
}

pub fn merge_abort(repo: &Path) -> GitCmd {
    GitCmd::new(repo, &["merge", "--abort"])
}

pub fn remove_worktree(repo: &Path, path: &Path, force: bool) -> GitCmd {
    let path = path.to_string_lossy();
    if force {
        GitCmd::new(repo, &["worktree", "remove", "--force", &path])
    } else {
        GitCmd::new(repo, &["worktree", "remove", &path])
    }
}

pub fn delete_branch(repo: &Path, branch: &str) -> GitCmd {
    GitCmd::new(repo, &["branch", "-D", branch])
}

/// La rama actual del repo (None si el HEAD está suelto).
pub fn current_branch(repo: &Path) -> Option<String> {
    review::git(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Hay cambios sin commitear (incluidos archivos nuevos).
pub fn is_dirty(dir: &Path) -> bool {
    review::git(dir, &["status", "--porcelain"]).is_ok_and(|s| !s.trim().is_empty())
}

/// Commits del intento desde la base.
pub fn commits_since(dir: &Path, base: &str) -> usize {
    review::git(dir, &["rev-list", "--count", &format!("{base}..HEAD")]).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Estado de un intento.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

pub fn totals(files: &[FileDiff]) -> Totals {
    Totals { files: files.len(), added: files.iter().map(|f| f.added).sum(), removed: files.iter().map(|f| f.removed).sum() }
}

/// Un intento: un agente en su worktree.
pub struct Attempt {
    pub n: usize,
    pub command: String,
    pub path: PathBuf,
    pub branch: String,
    pub pane: Option<PaneId>,
    pub spawned: Instant,
    /// El prompt ya se pegó.
    pub sent: bool,
    /// El agente avisó que terminó (`Stop`), o lo marcaste a mano.
    pub done: bool,
    /// Ya no existe: se descartó (o se quitó tras elegirlo).
    pub removed: bool,
    /// Al reabrir nictalope su worktree ya no estaba en disco.
    pub missing: bool,
    /// Viene de una ejecución anterior: su panel (si se restauró) se reconoce por la carpeta.
    pub restored: bool,
}

/// Un grupo de intentos del mismo prompt.
pub struct AttemptSet {
    pub id: u64,
    pub repo: PathBuf,
    pub base: String,
    pub prompt: String,
    pub attempts: Vec<Attempt>,
    /// Índice del intento con el que te quedaste.
    pub kept: Option<usize>,
}

impl AttemptSet {
    pub fn short_base(&self) -> &str {
        &self.base[..self.base.len().min(7)]
    }

    pub fn live(&self) -> impl Iterator<Item = &Attempt> {
        self.attempts.iter().filter(|a| !a.removed)
    }

    pub fn done_count(&self) -> usize {
        self.live().filter(|a| a.done).count()
    }

    /// Mensaje del commit de lo que el intento dejó sin commitear.
    pub fn commit_message(&self, n: usize) -> String {
        let first = self.prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let first: String = first.chars().take(60).collect();
        format!("intento {n}: {first}").trim_end().to_string()
    }
}

/// Lo que hay que correr para quedarse con un intento: commitear lo pendiente en su rama y
/// fusionarla (`--no-ff`) en la rama actual del repo original.
pub fn keep_plan(set: &AttemptSet, i: usize, dirty: bool) -> Vec<GitCmd> {
    let a = &set.attempts[i];
    let mut cmds = if dirty { commit_all(&a.path, &set.commit_message(a.n)) } else { Vec::new() };
    cmds.push(merge(&set.repo, &a.branch));
    cmds
}

/// Corre el plan de quedarse; si el `merge` falla (conflicto), lo deshace con `merge --abort`.
pub fn keep(repo: &Path, cmds: &[GitCmd]) -> Result<(), String> {
    match run_all(cmds) {
        Ok(()) => Ok(()),
        Err((i, e)) => {
            let is_merge = cmds.get(i).is_some_and(|c| c.args.first().is_some_and(|a| a == "merge"));
            if is_merge && review::git(repo, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok() {
                let _ = merge_abort(repo).run();
            }
            Err(e)
        }
    }
}

/// Quitar un intento: su worktree (con `--force` solo si lo pediste) y después su rama.
pub fn discard_plan(repo: &Path, path: &Path, branch: &str, force: bool) -> Vec<GitCmd> {
    vec![remove_worktree(repo, path, force), delete_branch(repo, branch)]
}

/// Quitar un intento cuyo worktree ya no está en disco: git lo olvida (`worktree prune`) y se
/// borra su rama si sigue.
pub fn discard_missing_plan(repo: &Path, branch: &str, branch_exists: bool) -> Vec<GitCmd> {
    let mut cmds = vec![GitCmd::new(repo, &["worktree", "prune"])];
    if branch_exists {
        cmds.push(delete_branch(repo, branch));
    }
    cmds
}

/// Borra una rama solo si ya está fusionada en el HEAD del repo (`-d`: git se niega si no).
pub fn delete_merged_branch(repo: &Path, branch: &str) -> GitCmd {
    GitCmd::new(repo, &["branch", "-d", branch])
}

/// Días sin actividad desde los que el barrido ofrece quitar un intento.
pub const STALE_DAYS: u64 = 14;

/// Una entrada de `git worktree list --porcelain`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// La rama sin `refs/heads/` (None si el HEAD está suelto).
    pub branch: Option<String>,
    pub locked: bool,
    /// git ya no encuentra su carpeta.
    pub prunable: bool,
}

/// Lee la salida de `git worktree list --porcelain` (la primera entrada es el repo principal).
pub fn parse_worktrees(out: &str) -> Vec<Worktree> {
    let mut list = Vec::new();
    let mut cur: Option<Worktree> = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            list.extend(cur.take());
            cur = Some(Worktree { path: PathBuf::from(p), ..Default::default() });
        } else if let Some(w) = cur.as_mut() {
            if let Some(b) = line.strip_prefix("branch ") {
                w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            } else if line == "locked" || line.starts_with("locked ") {
                w.locked = true;
            } else if line == "prunable" || line.starts_with("prunable ") {
                w.prunable = true;
            }
        }
    }
    list.extend(cur);
    list
}

/// Un intento que el barrido encontró en el repo: un worktree de `<repo>-intentos` con su rama
/// `intento/…`, o una rama `intento/…` que ya no tiene worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub branch: Option<String>,
    /// La carpeta del worktree (None: solo queda la rama).
    pub path: Option<PathBuf>,
    /// Última actividad (segundos Unix): el último commit de la rama, o la carpeta o el índice del
    /// worktree si son más nuevos.
    pub last: i64,
    /// Su rama ya está en el HEAD del repo: quitarla no pierde commits.
    pub merged: bool,
    /// Tiene cambios sin commitear: no se toca.
    pub dirty: bool,
    /// Su carpeta ya no está (solo queda que git la olvide).
    pub missing: bool,
    /// `git worktree lock`: no se toca.
    pub locked: bool,
}

impl Found {
    pub fn age_days(&self, now: i64) -> u64 {
        (now - self.last).max(0) as u64 / 86_400
    }
}

fn mtime_secs(path: &Path) -> Option<i64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// El repo principal de `dir` (también si `dir` es uno de sus worktrees) y los intentos que tiene.
pub fn find_attempts(dir: &Path) -> Result<(PathBuf, Vec<Found>), String> {
    let worktrees = parse_worktrees(&review::git(dir, &["worktree", "list", "--porcelain"])?);
    let Some(main) = worktrees.first().map(|w| w.path.clone()) else {
        return Err("git worktree list: sin worktrees".into());
    };
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let home = attempts_dir(&main);
    let home_c = canon(&home);
    let inside = |p: &Path| p.parent().is_some_and(|d| d == home || d == home_c || canon(d) == home_c);
    let merged: HashSet<String> =
        review::git(&main, &["branch", "--merged", "HEAD", "--format=%(refname:short)", "--list", "intento/*"])?
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
    let tips: HashMap<String, i64> =
        review::git(&main, &["for-each-ref", "--format=%(refname:short)%09%(committerdate:unix)", "refs/heads/intento/"])?
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(b, t)| (b.to_string(), t.trim().parse().unwrap_or(0)))
            .collect();
    // Una rama sacada en cualquier worktree (también el principal) no se ofrece como «solo la rama».
    let with_worktree: HashSet<&String> = worktrees.iter().filter_map(|w| w.branch.as_ref()).collect();
    let mut found = Vec::new();
    for w in worktrees.iter().skip(1) {
        let Some(branch) = w.branch.as_ref().filter(|b| b.starts_with("intento/")) else { continue };
        if !inside(&w.path) {
            continue;
        }
        let missing = w.prunable || !w.path.is_dir();
        let mut last = tips.get(branch).copied().unwrap_or(0);
        if !missing {
            last = last.max(mtime_secs(&w.path).unwrap_or(0));
            if let Ok(index) = review::git(&w.path, &["rev-parse", "--git-path", "index"]) {
                let index = PathBuf::from(index.trim());
                let index = if index.is_absolute() { index } else { w.path.join(index) };
                last = last.max(mtime_secs(&index).unwrap_or(0));
            }
        }
        found.push(Found {
            merged: merged.contains(branch),
            dirty: !missing && is_dirty(&w.path),
            branch: Some(branch.clone()),
            path: Some(w.path.clone()),
            last,
            missing,
            locked: w.locked,
        });
    }
    for (branch, last) in &tips {
        if !with_worktree.contains(branch) {
            found.push(Found {
                branch: Some(branch.clone()),
                path: None,
                last: *last,
                merged: merged.contains(branch),
                dirty: false,
                missing: false,
                locked: false,
            });
        }
    }
    found.sort_by_key(|f| (f.last, f.branch.clone()));
    Ok((main, found))
}

/// Los encontrados sin actividad hace `days` días o más.
pub fn stale(found: Vec<Found>, now: i64, days: u64) -> Vec<Found> {
    found.into_iter().filter(|f| f.age_days(now) >= days).collect()
}

/// Lo que se corre para quitar los intentos viejos elegidos: `worktree prune` si alguno ya no está
/// en disco, `worktree remove` sin `--force` (git se niega si aparecieron cambios) y después cada
/// rama: `-d` si está fusionada, `-D` si no (lo pediste a sabiendas: sus commits se pierden).
pub fn sweep_plan(repo: &Path, items: &[&Found]) -> Vec<GitCmd> {
    let mut cmds = Vec::new();
    if items.iter().any(|f| f.missing) {
        cmds.push(GitCmd::new(repo, &["worktree", "prune"]));
    }
    for f in items.iter().filter(|f| !f.missing) {
        if let Some(path) = &f.path {
            cmds.push(remove_worktree(repo, path, false));
        }
    }
    for f in items {
        if let Some(b) = &f.branch {
            cmds.push(if f.merged { delete_merged_branch(repo, b) } else { delete_branch(repo, b) });
        }
    }
    cmds
}

/// Un intento tal como se guarda entre ejecuciones.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SavedAttempt {
    pub n: usize,
    pub command: String,
    pub path: PathBuf,
    pub branch: String,
    pub sent: bool,
    pub done: bool,
    pub removed: bool,
}

/// Un grupo de intentos tal como se guarda (`attempts.json` en la carpeta de datos).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SavedSet {
    pub id: u64,
    pub repo: PathBuf,
    pub base: String,
    pub prompt: String,
    pub kept: Option<usize>,
    pub attempts: Vec<SavedAttempt>,
}

const STORE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Store {
    version: u32,
    sets: Vec<SavedSet>,
}

impl AttemptSet {
    pub fn to_saved(&self) -> SavedSet {
        SavedSet {
            id: self.id,
            repo: self.repo.clone(),
            base: self.base.clone(),
            prompt: self.prompt.clone(),
            kept: self.kept,
            attempts: self
                .attempts
                .iter()
                .map(|a| SavedAttempt {
                    n: a.n,
                    command: a.command.clone(),
                    path: a.path.clone(),
                    branch: a.branch.clone(),
                    sent: a.sent,
                    done: a.done,
                    removed: a.removed,
                })
                .collect(),
        }
    }

    /// El grupo guardado, con cada worktree revisado en disco. `None` si ya no queda nada que
    /// mirar: el repo desapareció o todos sus intentos se habían quitado.
    pub fn from_saved(s: SavedSet) -> Option<Self> {
        if !s.repo.is_dir() || s.attempts.iter().all(|a| a.removed) {
            return None;
        }
        let now = Instant::now();
        let len = s.attempts.len();
        let attempts = s
            .attempts
            .into_iter()
            .map(|a| Attempt {
                missing: !a.removed && !a.path.is_dir(),
                n: a.n,
                command: a.command,
                path: a.path,
                branch: a.branch,
                pane: None,
                spawned: now,
                // Un prompt que no alcanzó a salir no se pega solo en una sesión retomada.
                sent: true,
                done: a.done,
                removed: a.removed,
                restored: true,
            })
            .collect();
        Some(Self { id: s.id, repo: s.repo, base: s.base, prompt: s.prompt, kept: s.kept.filter(|k| *k < len), attempts })
    }

    /// Intentos sin worktree en disco (sin contar los quitados).
    pub fn missing_count(&self) -> usize {
        self.live().filter(|a| a.missing).count()
    }
}

/// Dónde se guardan los grupos de intentos.
pub fn store_path() -> PathBuf {
    crate::paths::data_dir().join("attempts.json")
}

/// Guarda los grupos (escritura atómica y privada: lleva rutas y prompts).
pub fn save_to(path: &Path, sets: &[SavedSet]) {
    let store = Store { version: STORE_VERSION, sets: sets.to_vec() };
    if let Ok(json) = serde_json::to_string_pretty(&store) {
        crate::state::write_private(path, &json);
    }
}

/// Lee los grupos guardados; un archivo que falta, roto o de otra versión no trae ninguno.
pub fn load_from(path: &Path) -> Vec<AttemptSet> {
    let Some(store) = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<Store>(&s).ok()) else {
        return Vec::new();
    };
    if store.version != STORE_VERSION {
        return Vec::new();
    }
    store.sets.into_iter().filter_map(AttemptSet::from_saved).collect()
}

/// Crea los worktrees de `count` intentos. Si alguno falla, quita los que alcanzó a crear (están
/// vacíos: recién salen de la base).
pub fn create(repo: &Path, base: &str, slug: &str, count: usize) -> Result<Vec<(PathBuf, String)>, String> {
    std::fs::create_dir_all(attempts_dir(repo)).map_err(|e| e.to_string())?;
    let mut made: Vec<(PathBuf, String)> = Vec::new();
    for n in 1..=count {
        let (path, br) = (folder(repo, slug, n), branch(slug, n));
        if let Err(e) = add_worktree(repo, &path, &br, base).run() {
            for (p, b) in &made {
                let _ = run_all(&discard_plan(repo, p, b, false));
            }
            let _ = std::fs::remove_dir(attempts_dir(repo));
            return Err(e);
        }
        made.push((path, br));
    }
    Ok(made)
}

/// La carpeta de intentos se borra solo si quedó vacía.
pub fn tidy(repo: &Path) {
    let _ = std::fs::remove_dir(attempts_dir(repo));
}

/// Cómo se reparten los paneles en la pestaña: 2 y 3 lado a lado, 4 en una grilla de 2×2.
pub fn layout(mut panes: Vec<PaneSpec>) -> Option<Plan> {
    let split = |dir, ratio, a: Plan, b: Plan| Plan::Split { dir, ratio, a: Box::new(a), b: Box::new(b) };
    let count = panes.len();
    let mut take = || panes.remove(0);
    Some(match count {
        0 => return None,
        1 => Plan::Pane(take()),
        2 => split(Dir::Row, 0.5, Plan::Pane(take()), Plan::Pane(take())),
        3 => {
            let (a, b, c) = (take(), take(), take());
            split(Dir::Row, 1.0 / 3.0, Plan::Pane(a), split(Dir::Row, 0.5, Plan::Pane(b), Plan::Pane(c)))
        }
        _ => {
            let (a, b, c, d) = (take(), take(), take(), take());
            split(
                Dir::Row,
                0.5,
                split(Dir::Column, 0.5, Plan::Pane(a), Plan::Pane(c)),
                split(Dir::Column, 0.5, Plan::Pane(b), Plan::Pane(d)),
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_short_and_safe() {
        assert_eq!(slug("Agrega un botón de «Guardar» al formulario"), "agrega-un-boton-de");
        assert_eq!(slug("@src/app.rs arregla   el ñandú!"), "arregla-el-nandu");
        assert_eq!(slug("/review"), "intento");
        assert_eq!(slug("¿?¡!"), "intento");
        assert_eq!(slug("supercalifragilisticoespialidoso"), "supercalifragilisticoesp");
        assert!(slug("Haz X y Y con Z y W, más todo lo demás").len() <= SLUG_MAX);
    }

    #[test]
    fn folders_and_branches() {
        let repo = Path::new("/home/ana/code/web");
        assert_eq!(attempts_dir(repo), Path::new("/home/ana/code/web-intentos"));
        assert_eq!(folder(repo, "fix-login", 2), Path::new("/home/ana/code/web-intentos/fix-login-2"));
        assert_eq!(branch("fix-login", 2), "intento/fix-login-2");
        // Si ya hay un intento con ese nombre, se busca otro sufijo.
        assert_eq!(free_slug("fix", 3, |_, _| false), "fix");
        assert_eq!(free_slug("fix", 3, |s, n| s == "fix" && n == 3), "fix-b");
        assert_eq!(free_slug("fix", 2, |s, _| s == "fix" || s == "fix-b"), "fix-c");
    }

    #[test]
    fn builds_git_commands() {
        let repo = Path::new("/r/web");
        let wt = Path::new("/r/web-intentos/x-1");
        assert_eq!(
            add_worktree(repo, wt, "intento/x-1", "abc123").display(),
            "git -C /r/web worktree add -b intento/x-1 /r/web-intentos/x-1 abc123"
        );
        assert_eq!(merge(repo, "intento/x-1").display(), "git -C /r/web merge --no-ff --no-edit intento/x-1");
        assert_eq!(remove_worktree(repo, wt, false).display(), "git -C /r/web worktree remove /r/web-intentos/x-1");
        assert_eq!(remove_worktree(repo, wt, true).args, ["worktree", "remove", "--force", "/r/web-intentos/x-1"]);
        assert_eq!(delete_branch(repo, "intento/x-1").display(), "git -C /r/web branch -D intento/x-1");
        let c = commit_all(wt, "intento 1: haz 'esto'");
        assert_eq!(c[0].display(), "git -C /r/web-intentos/x-1 add -A");
        // Se muestra con las comillas de la plataforma (en Windows se duplica la comilla simple).
        let expected = if cfg!(windows) {
            "git -C /r/web-intentos/x-1 commit -m 'intento 1: haz ''esto'''"
        } else {
            "git -C /r/web-intentos/x-1 commit -m 'intento 1: haz '\\''esto'\\'''"
        };
        assert_eq!(c[1].display(), expected);
        assert_eq!(GitCmd::new(Path::new("/con espacio"), &["status"]).display(), "git -C '/con espacio' status");
    }

    fn set_for(repo: &Path, base: &str, made: &[(PathBuf, String)]) -> AttemptSet {
        AttemptSet {
            id: 1,
            repo: repo.to_path_buf(),
            base: base.to_string(),
            prompt: "Cambia el saludo\ny más".into(),
            attempts: made
                .iter()
                .enumerate()
                .map(|(i, (path, branch))| Attempt {
                    n: i + 1,
                    command: "claude".into(),
                    path: path.clone(),
                    branch: branch.clone(),
                    pane: None,
                    spawned: Instant::now(),
                    sent: true,
                    done: true,
                    removed: false,
                    missing: false,
                    restored: false,
                })
                .collect(),
            kept: None,
        }
    }

    #[test]
    fn keep_plan_commits_only_when_dirty() {
        let set = set_for(Path::new("/r/web"), "abc", &[(PathBuf::from("/r/web-intentos/x-1"), "intento/x-1".into())]);
        assert_eq!(set.commit_message(1), "intento 1: Cambia el saludo");
        let clean: Vec<String> = keep_plan(&set, 0, false).iter().map(GitCmd::display).collect();
        assert_eq!(clean, ["git -C /r/web merge --no-ff --no-edit intento/x-1"]);
        let dirty = keep_plan(&set, 0, true);
        assert_eq!(dirty.len(), 3);
        assert_eq!(dirty[1].args, ["commit", "-m", "intento 1: Cambia el saludo"]);
    }

    #[test]
    fn layouts_by_count() {
        let p = |n: usize| PaneSpec { command: Some(format!("c{n}")), cwd: PathBuf::from("/"), profile: None, focus: false };
        let names = |plan: &Plan| plan.panes().iter().map(|s| s.command.clone().unwrap()).collect::<Vec<_>>();
        assert!(layout(vec![]).is_none());
        let two = layout(vec![p(1), p(2)]).unwrap();
        assert!(matches!(two, Plan::Split { dir: Dir::Row, .. }));
        let four = layout(vec![p(1), p(2), p(3), p(4)]).unwrap();
        // 1 y 3 a la izquierda, 2 y 4 a la derecha: se leen en orden por filas.
        assert_eq!(names(&four), ["c1", "c3", "c2", "c4"]);
        assert_eq!(names(&layout(vec![p(1), p(2), p(3)]).unwrap()), ["c1", "c2", "c3"]);
    }

    fn git_ok(dir: &Path, args: &[&str]) {
        review::git(dir, args).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    }

    /// Repo real: dos intentos, cada uno cambia cosas, se comparan, te quedas con el segundo y se
    /// descarta el primero (que tiene cambios sin commitear, así que sin `--force` no se deja).
    #[test]
    fn full_flow_in_a_real_repo() {
        let tmp = std::env::temp_dir().join(format!("nictalope-attempts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        if review::git(&repo, &["init", "-q", "-b", "main"]).is_err() {
            return; // sin git en la máquina de pruebas
        }
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@t"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
            ("core.autocrlf", "false"),
        ] {
            git_ok(&repo, &["config", k, v]);
        }
        std::fs::write(repo.join("saludo.txt"), "hola\n").unwrap();
        git_ok(&repo, &["add", "-A"]);
        git_ok(&repo, &["commit", "-q", "-m", "base"]);
        let base = review::head(&repo);

        let s =
            free_slug(&slug("Cambia el saludo"), 2, |s, n| folder(&repo, s, n).exists() || branch_exists(&repo, &branch(s, n)));
        assert_eq!(s, "cambia-el-saludo");
        let made = create(&repo, &base, &s, 2).unwrap();
        assert!(made.iter().all(|(p, _)| p.is_dir()));
        assert!(branch_exists(&repo, "intento/cambia-el-saludo-2"));
        // Con el nombre ocupado, el siguiente grupo usa otro sufijo.
        let again = free_slug(&s, 2, |s, n| folder(&repo, s, n).exists() || branch_exists(&repo, &branch(s, n)));
        assert_eq!(again, "cambia-el-saludo-b");

        // Intento 1: sin commitear. Intento 2: un commit y además un archivo nuevo sin commitear.
        std::fs::write(made[0].0.join("saludo.txt"), "hola mundo\n").unwrap();
        std::fs::write(made[1].0.join("saludo.txt"), "buenas\n").unwrap();
        git_ok(&made[1].0, &["commit", "-q", "-am", "otro saludo"]);
        std::fs::write(made[1].0.join("nuevo.txt"), "uno\ndos\n").unwrap();

        let mut set = set_for(&repo, &base, &made);
        let t1 = totals(&review::load(&made[0].0, &base, &[]).unwrap());
        let t2 = totals(&review::load(&made[1].0, &base, &[]).unwrap());
        assert_eq!(t1, Totals { files: 1, added: 1, removed: 1 });
        assert_eq!(t2, Totals { files: 2, added: 3, removed: 1 });
        assert!(is_dirty(&made[0].0) && is_dirty(&made[1].0));
        assert_eq!((commits_since(&made[0].0, &base), commits_since(&made[1].0, &base)), (0, 1));

        // Quedarse con el 2.
        let plan = keep_plan(&set, 1, is_dirty(&made[1].0));
        keep(&repo, &plan).unwrap();
        set.kept = Some(1);
        assert_eq!(std::fs::read_to_string(repo.join("saludo.txt")).unwrap(), "buenas\n");
        assert_eq!(std::fs::read_to_string(repo.join("nuevo.txt")).unwrap(), "uno\ndos\n");
        assert_eq!(current_branch(&repo).as_deref(), Some("main"));
        let parents = review::git(&repo, &["rev-list", "--parents", "-n1", "HEAD"]).unwrap();
        assert_eq!(parents.split_whitespace().count(), 3, "un merge con dos padres");
        assert!(!is_dirty(&repo));

        // Descartar el 1: sin --force falla (tiene cambios), y la rama queda.
        let soft = discard_plan(&repo, &made[0].0, &made[0].1, false);
        assert_eq!(run_all(&soft).map_err(|(i, _)| i), Err(0));
        assert!(made[0].0.is_dir() && branch_exists(&repo, &made[0].1));
        run_all(&discard_plan(&repo, &made[0].0, &made[0].1, true)).unwrap();
        assert!(!made[0].0.exists() && !branch_exists(&repo, &made[0].1));
        // El elegido ya está fusionado: se quita limpio.
        run_all(&discard_plan(&repo, &made[1].0, &made[1].1, false)).unwrap();
        tidy(&repo);
        assert!(!attempts_dir(&repo).exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Guardar y cargar: lo que importa vuelve igual, el worktree que ya no está queda marcado y
    /// los grupos sin nada que mirar no vuelven.
    #[test]
    fn saves_and_loads_sets() {
        let tmp = std::env::temp_dir().join(format!("nictalope-attempts-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("web");
        let (one, two) = (tmp.join("web-intentos").join("x-1"), tmp.join("web-intentos").join("x-2"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&one).unwrap();
        // El 2 no tiene carpeta: se borró mientras nictalope estaba cerrado.
        let mut set = set_for(&repo, "abc1234", &[(one.clone(), "intento/x-1".into()), (two.clone(), "intento/x-2".into())]);
        set.id = 7;
        set.kept = Some(0);
        set.attempts[1].done = false;
        set.attempts[1].sent = false;
        // Un grupo cuyo repo ya no existe y otro con todo quitado no vuelven.
        let gone = AttemptSet { id: 8, repo: tmp.join("no-esta"), ..set_for(&repo, "abc", &[(one.clone(), "b".into())]) };
        let mut empty = set_for(&repo, "abc", &[(one.clone(), "c".into())]);
        empty.id = 9;
        empty.attempts[0].removed = true;

        let file = tmp.join("datos").join("attempts.json");
        let saved: Vec<SavedSet> = [&set, &gone, &empty].iter().map(|s| s.to_saved()).collect();
        save_to(&file, &saved);
        let back = load_from(&file);
        assert_eq!(back.len(), 1);
        let b = &back[0];
        assert_eq!(
            (b.id, b.repo.as_path(), b.base.as_str(), b.prompt.as_str()),
            (7, repo.as_path(), "abc1234", set.prompt.as_str())
        );
        assert_eq!(b.kept, Some(0));
        assert_eq!(b.attempts.len(), 2);
        let a = &b.attempts[0];
        assert_eq!((a.n, a.command.as_str(), a.path.as_path(), a.branch.as_str()), (1, "claude", one.as_path(), "intento/x-1"));
        assert!(a.done && !a.missing && a.restored && a.pane.is_none());
        let a = &b.attempts[1];
        assert!(a.missing && !a.done && !a.removed);
        // El prompt que no salió no se pega solo al retomar.
        assert!(a.sent);
        assert_eq!(b.missing_count(), 1);
        // Lo cargado se vuelve a guardar igual (salvo `sent`, que ya se resolvió).
        let again = b.to_saved();
        assert_eq!(again.attempts[0], saved[0].attempts[0]);
        assert_eq!(again.attempts[1], SavedAttempt { sent: true, ..saved[0].attempts[1].clone() });

        // Sin archivo, roto o de otra versión: nada.
        assert!(load_from(&tmp.join("no-hay.json")).is_empty());
        std::fs::write(&file, "{ esto no es json").unwrap();
        assert!(load_from(&file).is_empty());
        std::fs::write(&file, r#"{"version": 99, "sets": []}"#).unwrap();
        assert!(load_from(&file).is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Un intento cuyo worktree se borró a mano se descarta con `worktree prune` y su rama.
    #[test]
    fn discards_a_missing_worktree() {
        let tmp = std::env::temp_dir().join(format!("nictalope-attempts-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        if review::git(&repo, &["init", "-q", "-b", "main"]).is_err() {
            return;
        }
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@t"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
            ("core.autocrlf", "false"),
        ] {
            git_ok(&repo, &["config", k, v]);
        }
        std::fs::write(repo.join("a.txt"), "uno\n").unwrap();
        git_ok(&repo, &["add", "-A"]);
        git_ok(&repo, &["commit", "-q", "-m", "base"]);
        let base = review::head(&repo);
        let made = create(&repo, &base, "m", 1).unwrap();
        std::fs::remove_dir_all(&made[0].0).unwrap();
        let file = tmp.join("attempts.json");
        save_to(&file, &[set_for(&repo, &base, &made).to_saved()]);
        let back = load_from(&file);
        assert!(back[0].attempts[0].missing);
        let cmds = discard_missing_plan(&repo, &made[0].1, branch_exists(&repo, &made[0].1));
        assert_eq!(cmds.len(), 2);
        run_all(&cmds).unwrap();
        assert!(!branch_exists(&repo, &made[0].1));
        // Sin la rama, basta con el prune.
        assert_eq!(discard_missing_plan(&repo, "intento/no", false).len(), 1);
        tidy(&repo);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_worktree_porcelain() {
        let out = "worktree /r/web\nHEAD abc\nbranch refs/heads/main\n\n\
                   worktree /r/web-intentos/x-1\nHEAD def\nbranch refs/heads/intento/x-1\nlocked en un disco externo\n\n\
                   worktree /r/web-intentos/x-2\nHEAD 123\ndetached\nprunable gitdir file points to non-existent location\n";
        let w = parse_worktrees(out);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0], Worktree { path: "/r/web".into(), branch: Some("main".into()), locked: false, prunable: false });
        assert_eq!((w[1].branch.as_deref(), w[1].locked, w[1].prunable), (Some("intento/x-1"), true, false));
        assert_eq!((w[2].branch.as_deref(), w[2].locked, w[2].prunable), (None, false, true));
        assert!(parse_worktrees("").is_empty());
    }

    #[test]
    fn sweep_plan_prunes_first_and_deletes_merged_branches_safely() {
        let repo = Path::new("/r/web");
        let f = |branch: &str, path: Option<&str>, merged: bool, missing: bool| Found {
            branch: Some(branch.into()),
            path: path.map(PathBuf::from),
            last: 0,
            merged,
            dirty: false,
            missing,
            locked: false,
        };
        let (a, b, c, d) = (
            f("intento/x-1", Some("/r/web-intentos/x-1"), true, false),
            f("intento/x-2", Some("/r/web-intentos/x-2"), false, false),
            f("intento/x-3", Some("/r/web-intentos/x-3"), true, true),
            f("intento/solo", None, true, false),
        );
        let plan: Vec<String> = sweep_plan(repo, &[&a, &b, &c, &d]).iter().map(GitCmd::display).collect();
        assert_eq!(
            plan,
            [
                "git -C /r/web worktree prune",
                "git -C /r/web worktree remove /r/web-intentos/x-1",
                "git -C /r/web worktree remove /r/web-intentos/x-2",
                "git -C /r/web branch -d intento/x-1",
                "git -C /r/web branch -D intento/x-2",
                "git -C /r/web branch -d intento/x-3",
                "git -C /r/web branch -d intento/solo",
            ]
        );
        assert!(sweep_plan(repo, &[]).is_empty());
        assert_eq!(Found { last: 1_000, ..a.clone() }.age_days(1_000 + 15 * 86_400), 15);
        assert_eq!(Found { last: 5_000, ..a }.age_days(1_000), 0);
    }

    /// Repo real con un intento fusionado, uno sin fusionar, uno con cambios, uno sin carpeta y una
    /// rama suelta: el barrido los encuentra con su estado, solo los viejos cuentan y quitar los
    /// que se pueden deja intacto el que tiene cambios.
    #[test]
    fn finds_and_sweeps_old_attempts() {
        let tmp = std::env::temp_dir().join(format!("nictalope-attempts-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        if review::git(&repo, &["init", "-q", "-b", "main"]).is_err() {
            return;
        }
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@t"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
            ("core.autocrlf", "false"),
        ] {
            git_ok(&repo, &["config", k, v]);
        }
        std::fs::write(repo.join("a.txt"), "uno\n").unwrap();
        git_ok(&repo, &["add", "-A"]);
        git_ok(&repo, &["commit", "-q", "-m", "base"]);
        let base = review::head(&repo);
        let made = create(&repo, &base, "s", 4).unwrap();
        // 1: un commit ya fusionado. 2: un commit sin fusionar. 3: cambios sin commitear. 4: sin carpeta.
        std::fs::write(made[0].0.join("b.txt"), "b\n").unwrap();
        git_ok(&made[0].0, &["add", "-A"]);
        git_ok(&made[0].0, &["commit", "-q", "-m", "b"]);
        git_ok(&repo, &["merge", "-q", "--no-ff", "--no-edit", &made[0].1]);
        std::fs::write(made[1].0.join("c.txt"), "c\n").unwrap();
        git_ok(&made[1].0, &["add", "-A"]);
        git_ok(&made[1].0, &["commit", "-q", "-m", "c"]);
        std::fs::write(made[2].0.join("a.txt"), "cambiado\n").unwrap();
        std::fs::remove_dir_all(&made[3].0).unwrap();
        git_ok(&repo, &["branch", "intento/suelta"]);
        // Una rama de otro nombre y un worktree fuera de `-intentos` no son intentos.
        git_ok(&repo, &["branch", "otra"]);

        // Desde un worktree también se llega al repo principal.
        let (main, found) = find_attempts(&made[1].0).unwrap();
        assert_eq!(main.canonicalize().unwrap(), repo.canonicalize().unwrap());
        let by = |b: &str| found.iter().find(|f| f.branch.as_deref() == Some(b)).unwrap_or_else(|| panic!("{b}"));
        assert_eq!(found.len(), 5);
        let one = by(&made[0].1);
        assert!(one.merged && !one.dirty && !one.missing && one.path.is_some());
        let two = by(&made[1].1);
        assert!(!two.merged && !two.dirty);
        assert!(by(&made[2].1).dirty);
        // Recién creado y sin commits propios: su rama apunta a la base, que está en el HEAD.
        let four = by(&made[3].1);
        assert!(four.missing && four.merged);
        let loose = by("intento/suelta");
        assert!(loose.path.is_none() && loose.merged);

        // Todo es de hoy: nada es viejo. Dentro de 30 días, todos.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        assert!(stale(found.clone(), now, STALE_DAYS).is_empty());
        let old = stale(found, now + 30 * 86_400, STALE_DAYS);
        assert_eq!(old.len(), 5);

        let chosen: Vec<&Found> = old.iter().filter(|f| !f.dirty && !f.locked).collect();
        run_all(&sweep_plan(&main, &chosen)).unwrap();
        assert!(!made[0].0.exists() && !made[1].0.exists());
        for b in [&made[0].1, &made[1].1, &made[3].1, &"intento/suelta".to_string()] {
            assert!(!branch_exists(&repo, b), "{b}");
        }
        // El de los cambios sigue entero, y lo que no era intento también.
        assert!(made[2].0.is_dir() && branch_exists(&repo, &made[2].1));
        assert!(branch_exists(&repo, "otra"));
        let (_, left) = find_attempts(&repo).unwrap();
        assert_eq!(left.len(), 1);

        // Una rama sin fusionar no se deja borrar con `-d`.
        git_ok(&made[2].0, &["commit", "-q", "-am", "d"]);
        assert!(delete_merged_branch(&repo, &made[2].1).run().is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn keep_aborts_a_conflicting_merge() {
        let tmp = std::env::temp_dir().join(format!("nictalope-attempts-conflict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        if review::git(&repo, &["init", "-q", "-b", "main"]).is_err() {
            return;
        }
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@t"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
            ("core.autocrlf", "false"),
        ] {
            git_ok(&repo, &["config", k, v]);
        }
        std::fs::write(repo.join("a.txt"), "uno\n").unwrap();
        git_ok(&repo, &["add", "-A"]);
        git_ok(&repo, &["commit", "-q", "-m", "base"]);
        let base = review::head(&repo);
        let made = create(&repo, &base, "c", 1).unwrap();
        std::fs::write(made[0].0.join("a.txt"), "del intento\n").unwrap();
        // Mientras tanto, el repo original cambió la misma línea.
        std::fs::write(repo.join("a.txt"), "del repo\n").unwrap();
        git_ok(&repo, &["commit", "-q", "-am", "en paralelo"]);
        let set = set_for(&repo, &base, &made);
        assert!(keep(&repo, &keep_plan(&set, 0, true)).is_err());
        // Nada a medias: sin merge en curso y el archivo como estaba.
        assert!(review::git(&repo, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_err());
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "del repo\n");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
