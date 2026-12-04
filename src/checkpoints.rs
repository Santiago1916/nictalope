//! Puntos de control por turno: al empezar cada turno de un agente (`UserPromptSubmit`, o lo que
//! `agent_bridge` traduce a eso para Codex, agy y opencode) se guarda el árbol de trabajo del repo
//! del panel, y después se puede volver a cualquiera de esos puntos.
//!
//! Cómo se guarda sin tocar nada tuyo: todo pasa por un índice temporal (`GIT_INDEX_FILE`), nunca por
//! `.git/index`. Se siembra con una copia del índice real (así `git add -A` reusa su caché de stat y no
//! vuelve a leer todo el repo) o con `read-tree HEAD`, se agrega el árbol de trabajo (`add -A`, que
//! respeta `.gitignore`), se escribe el árbol (`write-tree`) y se cuelga de un commit suelto
//! (`commit-tree -p HEAD`) en `refs/nictalope/checkpoints/<clave>/<n>`. La rama, el índice y el stash
//! no se enteran. Si el árbol es igual al del último punto, no se crea otro.
//!
//! Restaurar: se compara el árbol actual con el del punto (`diff-tree`), se muestra qué cambia, se
//! crea o se borra, y al confirmar se guarda antes un punto del estado actual (para deshacer), se
//! borran los archivos que el punto no tenía y se escriben los suyos con `checkout-index` sobre otro
//! índice temporal (`git checkout <commit> -- rutas` tocaría el índice real).
//!
//! Los archivos más grandes que el tope no se guardan y quedan anotados en el commit: al restaurar
//! nunca se tocan (ni los anotados en el punto ni los grandes de ahora), para no perder nada que el
//! punto de deshacer no pudiera devolver. Por lo mismo tampoco se toca lo que hoy está ignorado: si
//! el punto tiene `.env` o `build` y hoy esa ruta existe en disco pero se ignora (no está en el árbol
//! actual ni, por tanto, en el punto de deshacer), queda como está, aunque sea una carpeta; y nada se
//! escribe a través de un archivo o enlace ignorado. Los submódulos tampoco se tocan. Una ruta que no
//! es UTF-8 hace que la restauración se niegue entera, antes de borrar nada.
//!
//! Lo que guarda: todo lo no ignorado del árbol de trabajo. Un `.env` sin ignorar (o cualquier secreto
//! en un archivo rastreable) queda en objetos de git colgados de `refs/nictalope/checkpoints`; un
//! `git push` normal no los sube, pero `git push --mirror` sí los publicaría. Del prompt solo se guarda
//! el comienzo de la primera línea, con los secretos tapados (`secrets_guard::redact`).
//!
//! El límite que queda: el hook `UserPromptSubmit` no espera a que el punto esté guardado, así que si
//! el agente edita en los primeros milisegundos del turno el punto puede incluir esa edición. Para
//! achicar esa ventana los guardados tienen su propio hilo (no esperan a que se lea una lista o una
//! vista previa) y la lista no captura el árbol actual.
//!
//! Todo lo que toca git se arma como una lista de comandos ([`GitCmd`], como en `attempts.rs`) para
//! mostrarla en la confirmación. Corre en un hilo aparte, con un plazo.
//!
//! Retention: every session keeps its newest `keep` points, and a session with no new point in
//! `max_age_days` is deleted whole ([`prune_repo`]). That runs after each save and, for repos you
//! stopped using, in a sweep at startup over the repos noted in `<data>/checkpoint-repos.json`
//! ([`sweep`]); `nictalope checkpoints prune [--all] [--dry-run]` runs it by hand ([`cli`]).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Donde viven los puntos: un espacio de refs propio (ni ramas ni etiquetas, `git push` no los sube).
pub const REF_ROOT: &str = "refs/nictalope/checkpoints";
/// Primera línea del mensaje de cada punto.
const SUBJECT: &str = "nictalope checkpoint";
/// Autor de los commits de los puntos: así no hace falta `user.name` (ni se firma nada con tu nombre).
const AUTHOR: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "nictalope"),
    ("GIT_AUTHOR_EMAIL", "checkpoints@nictalope.invalid"),
    ("GIT_COMMITTER_NAME", "nictalope"),
    ("GIT_COMMITTER_EMAIL", "checkpoints@nictalope.invalid"),
];
/// Modo de git de un submódulo (gitlink).
const GITLINK: &str = "160000";
/// Largo máximo del comienzo del prompt que se guarda en el punto.
const PROMPT_MAX: usize = 80;
/// Error de un comando que no terminó a tiempo.
const TIMEOUT: &str = "tiempo agotado";

/// `[checkpoints]` en config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct CheckpointsConfig {
    /// Guardar un punto al empezar cada turno de un agente.
    pub enabled: bool,
    /// Puntos que se guardan por sesión (los más viejos se podan).
    pub keep: usize,
    /// Repos con más archivos que esto (rastreados + nuevos sin ignorar) no se guardan (0 = sin tope).
    pub max_files: usize,
    /// Archivos más grandes que esto (MB) no se guardan ni se tocan al restaurar (0 = sin tope).
    pub max_file_mb: u64,
    /// Plazo de cada operación (guardar, listar, restaurar), en segundos.
    pub timeout_secs: u64,
    /// Los puntos de sesiones que no se tocan hace más de estos días se borran (0 = nunca).
    pub max_age_days: u64,
}

impl Default for CheckpointsConfig {
    fn default() -> Self {
        Self { enabled: true, keep: 20, max_files: 50_000, max_file_mb: 20, timeout_secs: 20, max_age_days: 14 }
    }
}

/// Topes de una operación.
#[derive(Clone, Debug)]
pub struct Limits {
    pub keep: usize,
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_age_secs: u64,
    pub deadline: Instant,
}

impl Limits {
    /// Los topes de la config, con el plazo contado desde ahora.
    pub fn from_config(c: &CheckpointsConfig) -> Self {
        Self {
            keep: c.keep.max(1),
            max_files: c.max_files,
            max_file_bytes: c.max_file_mb.saturating_mul(1024 * 1024),
            max_age_secs: c.max_age_days.saturating_mul(86_400),
            deadline: Instant::now() + Duration::from_secs(c.timeout_secs.max(1)),
        }
    }
}

// ------------------------------------------------------------------ comandos

/// Un comando de git con la carpeta donde corre, su entorno y lo que lee por la entrada estándar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCmd {
    pub dir: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub stdin: Option<Vec<u8>>,
}

impl GitCmd {
    pub fn new(dir: &Path, args: &[&str]) -> Self {
        Self { dir: dir.to_path_buf(), args: args.iter().map(|s| s.to_string()).collect(), env: Vec::new(), stdin: None }
    }

    /// El mismo comando contra un índice temporal.
    fn index(mut self, index: &Path) -> Self {
        self.env.push(("GIT_INDEX_FILE".into(), index.to_string_lossy().into_owned()));
        self
    }

    fn author(mut self) -> Self {
        self.env.extend(AUTHOR.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        self
    }

    fn input(mut self, data: Vec<u8>) -> Self {
        self.stdin = Some(data);
        self
    }

    /// Tal como se escribiría en un terminal (la entrada estándar se resume).
    pub fn display(&self) -> String {
        let quote = |s: &str| {
            if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@+^{}".contains(c)) {
                s.to_string()
            } else {
                crate::mcp::shell_quote(s)
            }
        };
        let mut out = String::new();
        // Del entorno solo se muestra el índice: el autor es siempre el mismo.
        for (k, v) in self.env.iter().filter(|(k, _)| k == "GIT_INDEX_FILE") {
            out.push_str(&format!("{k}={} ", quote(v)));
        }
        out.push_str(&format!("git -C {}", quote(&self.dir.to_string_lossy())));
        for a in &self.args {
            out.push(' ');
            out.push_str(&quote(a));
        }
        if let Some(data) = &self.stdin {
            let n = data.split(|b| *b == 0 || *b == b'\n').filter(|l| !l.is_empty()).count();
            out.push_str(&format!(" < ({n})"));
        }
        out
    }

    pub fn run(&self, deadline: Instant) -> Result<String, String> {
        run_git(self, deadline).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// La salida tal cual, sin pasar por UTF-8 (rutas con `-z`).
    fn run_bytes(&self, deadline: Instant) -> Result<Vec<u8>, String> {
        run_git(self, deadline)
    }
}

/// Corre git con plazo: si no termina a tiempo, se mata y se devuelve el error.
fn run_git(c: &GitCmd, deadline: Instant) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(&c.dir)
        // Nada de `gc` automático ni firmas: un punto de control no debe tardar ni pedir una clave.
        .args(["-c", "core.quotepath=false", "-c", "gc.auto=0", "-c", "commit.gpgsign=false"])
        .args(&c.args)
        .envs(c.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(if c.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| format!("git: {e}"))?;
    if let (Some(data), Some(mut sin)) = (c.stdin.clone(), child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = sin.write_all(&data);
        });
    }
    let reader = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut v);
            }
            v
        })
    };
    let out = reader(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err = reader(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git {}: {TIMEOUT}", c.args.first().map(String::as_str).unwrap_or("")));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    if !status.success() {
        return Err(String::from_utf8_lossy(&stderr).trim().to_string());
    }
    Ok(stdout)
}

fn git(dir: &Path, args: &[&str], deadline: Instant) -> Result<String, String> {
    GitCmd::new(dir, args).run(deadline)
}

/// Un índice temporal que se borra (con su `.lock`) al soltarlo.
struct TempIndex(PathBuf);

impl TempIndex {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        Self(std::env::temp_dir().join(format!("nictalope-cp-{}-{n}-{nanos}.index", std::process::id())))
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let mut lock = self.0.clone().into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }
}

// ------------------------------------------------------------------ claves y refs

/// Identifica esta ejecución de nictalope (la hora de arranque): los números de panel se repiten
/// entre ejecuciones y sin esto se mezclarían sesiones distintas bajo `pane-N`.
fn run_id() -> u64 {
    static RUN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *RUN.get_or_init(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    })
}

/// La clave de los puntos de una sesión: su id si se sabe (sobrevive a reabrir nictalope), o el panel
/// con la ejecución.
pub fn key_for(session: Option<&str>, pane: u64) -> String {
    let clean: String =
        session.unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    if clean.is_empty() { format!("pane-{pane}-{}", run_id()) } else { clean }
}

pub fn ref_name(key: &str, n: u32) -> String {
    format!("{REF_ROOT}/{key}/{n}")
}

/// Raíz del repo que contiene `dir`.
pub fn repo_root(dir: &Path, deadline: Instant) -> Option<PathBuf> {
    git(dir, &["rev-parse", "--show-toplevel"], deadline).ok().map(|s| PathBuf::from(s.trim())).filter(|p| p.is_dir())
}

/// La ruta resuelta (en macOS `/tmp` es `/private/tmp`), o la misma si no existe.
pub fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn has_head(root: &Path, deadline: Instant) -> bool {
    git(root, &["rev-parse", "-q", "--verify", "HEAD^{commit}"], deadline).is_ok()
}

// ------------------------------------------------------------------ captura

/// El árbol de trabajo escrito como un árbol de git (sin commit todavía).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub tree: String,
    /// Archivos que no entraron por grandes.
    pub skipped: Vec<String>,
}

/// Por qué no se guardó un punto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    NotARepo,
    /// El repo tiene más archivos que el tope.
    TooManyFiles(usize),
}

fn nul_list(s: &str) -> impl Iterator<Item = &str> {
    s.split('\0').filter(|p| !p.is_empty())
}

/// Siembra el índice temporal: copia del real (con su caché de stat) o el árbol de HEAD (o vacío).
fn seed_index(root: &Path, index: &Path, deadline: Instant) -> Result<(), String> {
    let real = git(root, &["rev-parse", "--git-path", "index"], deadline).map(|s| root.join(s.trim()))?;
    if real.is_file() && std::fs::copy(&real, index).is_ok() {
        // La copia lleva la fecha del índice real: git la usa para reconocer las entradas «racy»
        // (un archivo editado en el mismo instante que su entrada, con el mismo tamaño). Con la fecha
        // de la copia (Linux no la conserva) confiaría en un stat viejo y el punto perdería esa edición.
        // Si no se puede, se arma desde HEAD: más lento, pero git relee todo.
        let dated = std::fs::metadata(&real)
            .and_then(|m| m.modified())
            .and_then(|t| std::fs::OpenOptions::new().write(true).open(index)?.set_modified(t));
        if dated.is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(index);
    }
    let cmd = if has_head(root, deadline) {
        GitCmd::new(root, &["read-tree", "HEAD"])
    } else {
        GitCmd::new(root, &["read-tree", "--empty"])
    };
    cmd.index(index).run(deadline).map(|_| ())
}

/// Guarda el árbol de trabajo en un índice temporal y lo escribe como árbol.
fn capture(root: &Path, lim: &Limits) -> Result<Result<Capture, Skip>, String> {
    let index = TempIndex::new();
    seed_index(root, &index.0, lim.deadline)?;
    let ls = |extra: &[&str]| {
        let mut args = vec!["ls-files", "-z", "--exclude-standard"];
        args.extend_from_slice(extra);
        GitCmd::new(root, &args).index(&index.0).run(lim.deadline)
    };
    let all = ls(&["-c", "-o"])?;
    let total = nul_list(&all).count();
    if lim.max_files > 0 && total > lim.max_files {
        return Ok(Err(Skip::TooManyFiles(total)));
    }
    // Lo que `add -A` tendría que leer: lo modificado y lo nuevo. Lo grande se deja afuera.
    let changed = ls(&["-m", "-o"])?;
    let mut skipped: Vec<String> = nul_list(&changed)
        .filter(|p| {
            lim.max_file_bytes > 0
                && std::fs::symlink_metadata(root.join(p)).is_ok_and(|m| m.is_file() && m.len() > lim.max_file_bytes)
        })
        .map(str::to_string)
        .collect();
    skipped.sort();
    skipped.dedup();
    let mut args: Vec<String> = ["add", "-A", "--ignore-errors"].iter().map(|s| s.to_string()).collect();
    if !skipped.is_empty() {
        args.push("--".into());
        args.push(".".into());
        args.extend(skipped.iter().map(|p| format!(":(exclude,literal){p}")));
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // `--ignore-errors` sigue con los demás si uno no se puede leer, pero igual sale con error:
    // ese error no corta el punto; el plazo vencido, sí.
    if let Err(e) = GitCmd::new(root, &args).index(&index.0).run(lim.deadline)
        && e.contains(TIMEOUT)
    {
        return Err(e);
    }
    let tree = GitCmd::new(root, &["write-tree"]).index(&index.0).run(lim.deadline)?.trim().to_string();
    Ok(Ok(Capture { tree, skipped }))
}

// ------------------------------------------------------------------ puntos

/// Un punto de control guardado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub n: u32,
    pub commit: String,
    pub tree: String,
    /// Hora Unix (segundos).
    pub time: i64,
    /// El comienzo del prompt del turno, si se supo.
    pub prompt: String,
    /// Qué lo creó cuando no fue un turno (el punto de deshacer de una restauración).
    pub label: String,
    pub skipped: Vec<String>,
    /// Lo que cambió después de este punto, hasta el siguiente. `None` en el último: hasta ahora no
    /// se calcula al listar (haría falta capturar el árbol entero); se ve en la vista previa.
    pub files: Option<Vec<String>>,
}

fn message(prompt: &str, label: &str, skipped: &[String]) -> String {
    let mut m = format!("{SUBJECT}\n\n");
    let first = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let first: String = crate::secrets_guard::redact(first).chars().take(PROMPT_MAX).collect();
    if !first.is_empty() {
        m.push_str(&format!("prompt: {first}\n"));
    }
    if !label.is_empty() {
        m.push_str(&format!("label: {label}\n"));
    }
    for p in skipped {
        // En JSON: una ruta con saltos de línea no rompe el mensaje.
        m.push_str(&format!("skipped: {}\n", serde_json::to_string(p).unwrap_or_default()));
    }
    m
}

fn parse_message(body: &str, cp: &mut Checkpoint) {
    for line in body.lines() {
        if let Some(v) = line.strip_prefix("prompt: ") {
            cp.prompt = v.to_string();
        } else if let Some(v) = line.strip_prefix("label: ") {
            cp.label = v.to_string();
        } else if let Some(v) = line.strip_prefix("skipped: ")
            && let Ok(p) = serde_json::from_str::<String>(v)
        {
            cp.skipped.push(p);
        }
    }
}

/// Los puntos de `key`, del más viejo al más nuevo (sin `files`).
fn read_points(root: &Path, key: &str, deadline: Instant) -> Result<Vec<Checkpoint>, String> {
    let pattern = format!("{REF_ROOT}/{key}");
    let prefix = format!("{pattern}/");
    let format = "--format=%(refname)%00%(objectname)%00%(tree)%00%(committerdate:unix)%00%(contents)%1e";
    let out = git(root, &["for-each-ref", format, &pattern], deadline)?;
    let mut points: Vec<Checkpoint> = out
        .split('\u{1e}')
        .filter_map(|rec| {
            let mut it = rec.trim_start_matches(['\n', '\r']).splitn(5, '\0');
            let n = it.next()?.strip_prefix(&prefix)?.parse().ok()?;
            let mut cp = Checkpoint {
                n,
                commit: it.next()?.to_string(),
                tree: it.next()?.to_string(),
                time: it.next()?.trim().parse().unwrap_or(0),
                prompt: String::new(),
                label: String::new(),
                skipped: Vec::new(),
                files: None,
            };
            parse_message(it.next().unwrap_or(""), &mut cp);
            Some(cp)
        })
        .collect();
    points.sort_by_key(|c| c.n);
    Ok(points)
}

/// One checkpoint ref as `for-each-ref` lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PointRef {
    name: String,
    oid: String,
    /// The session key (`refs/nictalope/checkpoints/<key>/<n>`).
    key: String,
    n: u32,
    /// Committer time, Unix seconds.
    time: i64,
}

/// Reads `for-each-ref` lines (`refname NUL objectname NUL committerdate:unix`). Refs that do not
/// follow `<REF_ROOT>/<key>/<n>` are not ours and are left out (so nothing ever deletes them).
fn parse_point_refs(out: &str) -> Vec<PointRef> {
    let prefix = format!("{REF_ROOT}/");
    out.lines()
        .filter_map(|line| {
            let mut it = line.splitn(3, '\0');
            let name = it.next()?;
            let oid = it.next()?.trim();
            let time = it.next()?.trim().parse().unwrap_or(0);
            let (key, n) = name.strip_prefix(&prefix)?.split_once('/')?;
            let n = n.parse().ok()?;
            (!key.is_empty() && !oid.is_empty()).then(|| PointRef {
                name: name.to_string(),
                oid: oid.to_string(),
                key: key.to_string(),
                n,
                time,
            })
        })
        .collect()
}

/// Every checkpoint ref of the repo.
fn point_refs(root: &Path, deadline: Instant) -> Result<Vec<PointRef>, String> {
    let out = git(root, &["for-each-ref", "--format=%(refname)%00%(objectname)%00%(committerdate:unix)", REF_ROOT], deadline)?;
    Ok(parse_point_refs(&out))
}

/// The retention policy: in every session only the newest `keep` points stay, and a session whose
/// newest point is older than `max_age_secs` goes away whole (0 = never). `current` (the session
/// being saved right now) is never dropped for its age. Returns the refs to delete, oldest first.
fn expired(refs: &[PointRef], current: Option<&str>, keep: usize, max_age_secs: u64, now: i64) -> Vec<PointRef> {
    let mut sessions: HashMap<&str, Vec<&PointRef>> = HashMap::new();
    for r in refs {
        sessions.entry(r.key.as_str()).or_default().push(r);
    }
    let mut gone = Vec::new();
    for (key, mut points) in sessions {
        points.sort_by_key(|r| r.n);
        let newest = points.iter().map(|r| r.time).max().unwrap_or(0);
        let stale = max_age_secs > 0 && Some(key) != current && now - newest > max_age_secs as i64;
        let extra = if stale { points.len() } else { points.len().saturating_sub(keep.max(1)) };
        gone.extend(points[..extra].iter().map(|r| (*r).clone()));
    }
    gone.sort_by(|a, b| (a.time, &a.name).cmp(&(b.time, &b.name)));
    gone
}

/// Deletes the refs in one `update-ref --stdin` transaction, each only if it still points where it
/// did when it was listed: a ref that someone moved or re-created meanwhile is not touched (and
/// the whole transaction is refused).
fn delete_points(root: &Path, refs: &[PointRef], deadline: Instant) -> Result<(), String> {
    if refs.is_empty() {
        return Ok(());
    }
    let input: String = refs.iter().map(|r| format!("delete {} {}\n", r.name, r.oid)).collect();
    GitCmd::new(root, &["update-ref", "--stdin"]).input(input.into_bytes()).run(deadline).map(|_| ())
}

/// Applies the retention policy to every session of the repo at `root` and returns the refs it
/// deleted (or, with `dry_run`, the ones it would delete). If another process changed the refs in
/// between (the transaction is refused), it lists them again and retries once.
pub fn prune_repo(root: &Path, current: Option<&str>, lim: &Limits, dry_run: bool) -> Result<Vec<String>, String> {
    let plan =
        || point_refs(root, lim.deadline).map(|refs| expired(&refs, current, lim.keep, lim.max_age_secs, crate::metrics::now()));
    let mut gone = plan()?;
    if !dry_run && delete_points(root, &gone, lim.deadline).is_err() {
        gone = plan()?;
        delete_points(root, &gone, lim.deadline)?;
    }
    Ok(gone.into_iter().map(|r| r.name).collect())
}

/// Pruning after a save: the same policy, with `key` as the session being saved.
fn prune(root: &Path, key: &str, lim: &Limits) -> Result<(), String> {
    prune_repo(root, Some(key), lim, false).map(|_| ())
}

/// Does the repo still have any checkpoint?
fn has_points(root: &Path, deadline: Instant) -> Result<bool, String> {
    point_refs(root, deadline).map(|r| !r.is_empty())
}

// ------------------------------------------------------------------ repos with checkpoints

/// The registry keeps at most this many repos; the least recently saved ones are forgotten first.
const MAX_REPOS: usize = 100;
/// The startup sweep waits this long, so its git processes do not compete with opening the window.
const SWEEP_DELAY: Duration = Duration::from_secs(20);

/// The repos where nictalope saved checkpoints (`<data>/checkpoint-repos.json`). Pruning normally
/// runs when a point is saved, so a repo you stop using would keep its refs (and the blobs they
/// hold, up to `max_file_mb` each) forever; the sweep goes through these repos instead.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Registry {
    /// (repo root, last save in Unix seconds), most recent first.
    repos: Vec<(PathBuf, i64)>,
}

pub fn registry_path() -> PathBuf {
    crate::config::data_dir().join("checkpoint-repos.json")
}

impl Registry {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            crate::state::write_private(path, &json);
        }
    }

    /// Moves `root` to the front (or adds it) and forgets the oldest beyond [`MAX_REPOS`].
    pub fn touch(&mut self, root: &Path, now: i64) {
        self.repos.retain(|(p, _)| p != root);
        self.repos.insert(0, (root.to_path_buf(), now));
        self.repos.truncate(MAX_REPOS);
    }

    #[cfg(test)]
    fn repos(&self) -> impl Iterator<Item = &Path> {
        self.repos.iter().map(|(p, _)| p.as_path())
    }
}

/// Notes in the registry at `path` that the repo at `root` just got a checkpoint.
pub fn remember(path: &Path, root: &Path, now: i64) {
    let mut reg = Registry::load(path);
    reg.touch(&canonical(root), now);
    reg.save(path);
}

/// What a prune did (or would do) in one repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pruned {
    pub root: PathBuf,
    pub deleted: Vec<String>,
    pub error: Option<String>,
}

/// Applies the retention policy to every repo of the registry at `path`. A repo that no longer
/// exists (or is no longer a git repo) or has no checkpoints left is forgotten; one that fails (a
/// deadline, a lock) stays for the next sweep. With `dry_run` nothing is deleted or forgotten.
pub fn sweep(path: &Path, cfg: &CheckpointsConfig, dry_run: bool) -> Vec<Pruned> {
    let reg = Registry::load(path);
    let mut forget = Vec::new();
    let mut out = Vec::new();
    for entry in &reg.repos {
        let root = &entry.0;
        let lim = Limits::from_config(cfg);
        if repo_root(root, lim.deadline).is_none() {
            forget.push(entry.clone());
            continue;
        }
        match prune_repo(root, None, &lim, dry_run) {
            Ok(deleted) => {
                if !dry_run && !has_points(root, lim.deadline).unwrap_or(true) {
                    forget.push(entry.clone());
                }
                out.push(Pruned { root: root.clone(), deleted, error: None });
            }
            Err(e) => out.push(Pruned { root: root.clone(), deleted: Vec::new(), error: Some(e) }),
        }
    }
    if !dry_run && !forget.is_empty() {
        // Read it again: a repo saved while the sweep ran (same path, newer time) is not forgotten.
        let mut current = Registry::load(path);
        current.repos.retain(|e| !forget.contains(e));
        current.save(path);
    }
    out
}

/// The startup sweep, on its own thread (after [`SWEEP_DELAY`]).
pub fn sweep_in_background(cfg: CheckpointsConfig) {
    let _ = std::thread::Builder::new().name("nictalope-checkpoints-sweep".into()).spawn(move || {
        std::thread::sleep(SWEEP_DELAY);
        sweep(&registry_path(), &cfg, false);
    });
}

/// `nictalope checkpoints prune [--all] [--dry-run]`: applies the retention policy (`keep` per session,
/// `max_age_days` per session) in the repo of the current folder, or with `--all` in every repo
/// where nictalope saved checkpoints. `--dry-run` only lists what it would delete.
pub fn cli(args: &[String]) -> i32 {
    use crate::i18n::{t, tf};
    let cfg = crate::config::load(None).unwrap_or_default();
    crate::i18n::set(crate::i18n::resolve(&cfg.ui.language));
    let flags: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let known = flags.iter().all(|f| matches!(*f, "--all" | "--dry-run"));
    if args.first().map(String::as_str) != Some("prune") || !known {
        eprintln!("{}", t("checkpoints.cli_usage"));
        return 2;
    }
    let (all, dry_run) = (flags.contains(&"--all"), flags.contains(&"--dry-run"));
    let results = if all {
        sweep(&registry_path(), &cfg.checkpoints, dry_run)
    } else {
        let lim = Limits::from_config(&cfg.checkpoints);
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let Some(root) = repo_root(&cwd, lim.deadline) else {
            eprintln!("✗ {}", t("checkpoints.cli_no_repo"));
            return 1;
        };
        match prune_repo(&root, None, &lim, dry_run) {
            Ok(deleted) => vec![Pruned { root, deleted, error: None }],
            Err(e) => vec![Pruned { root, deleted: Vec::new(), error: Some(e) }],
        }
    };
    if results.is_empty() {
        println!("{}", t("checkpoints.cli_no_repos"));
    }
    let mut code = 0;
    for r in &results {
        let path = r.root.to_string_lossy();
        let n = r.deleted.len().to_string();
        let vars = [("path", path.as_ref()), ("n", n.as_str())];
        match &r.error {
            Some(e) => {
                eprintln!("✗ {path}: {e}");
                code = 1;
            }
            None if r.deleted.is_empty() => println!("{}", tf("checkpoints.cli_nothing", &vars)),
            None if dry_run => println!("{}", tf("checkpoints.cli_would", &vars)),
            None => println!("{}", tf("checkpoints.cli_deleted", &vars)),
        }
        for name in &r.deleted {
            println!("  {name}");
        }
    }
    code
}

/// Lo que pasó al pedir un punto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Snap {
    /// Se creó el punto `n`.
    Created(u32),
    /// El árbol es igual al del último punto (`n`): no se creó otro.
    Unchanged(u32),
    Skipped(Skip),
}

/// Guarda un punto del árbol ya capturado (o devuelve el último si es igual).
fn commit_point(root: &Path, key: &str, cap: &Capture, prompt: &str, label: &str, lim: &Limits) -> Result<Snap, String> {
    let points = read_points(root, key, lim.deadline)?;
    if let Some(last) = points.last()
        && last.tree == cap.tree
    {
        return Ok(Snap::Unchanged(last.n));
    }
    let n = points.last().map(|c| c.n + 1).unwrap_or(1);
    let msg = message(prompt, label, &cap.skipped);
    let mut args = vec!["commit-tree", cap.tree.as_str(), "-m", msg.as_str()];
    if has_head(root, lim.deadline) {
        args.extend(["-p", "HEAD"]);
    }
    let commit = GitCmd::new(root, &args).author().run(lim.deadline)?.trim().to_string();
    // Con el valor viejo en cero: si el ref ya existiera (otro proceso), falla en vez de pisarlo.
    let zero = "0".repeat(commit.len());
    git(root, &["update-ref", "-m", SUBJECT, &ref_name(key, n), &commit, &zero], lim.deadline)?;
    // The point is already saved: a prune that fails (another process moved the refs, the deadline
    // ran out) only leaves extra points for the next save or sweep.
    let _ = prune(root, key, lim);
    Ok(Snap::Created(n))
}

/// Guarda un punto del repo que contiene `cwd` al empezar un turno.
pub fn snapshot(cwd: &Path, key: &str, prompt: &str, lim: &Limits) -> Result<Snap, String> {
    let Some(root) = repo_root(cwd, lim.deadline) else { return Ok(Snap::Skipped(Skip::NotARepo)) };
    match capture(&root, lim)? {
        Ok(cap) => commit_point(&root, key, &cap, prompt, "", lim),
        Err(skip) => Ok(Snap::Skipped(skip)),
    }
}

fn changed_names(root: &Path, a: &str, b: &str, deadline: Instant) -> Result<Vec<String>, String> {
    let out = git(root, &["diff-tree", "-r", "-z", "--no-renames", "--name-only", a, b], deadline)?;
    Ok(nul_list(&out).map(str::to_string).collect())
}

/// El repo y sus puntos, del más viejo al más nuevo, con lo que cambió entre cada uno y el siguiente.
/// No captura el árbol actual: solo compara árboles ya guardados (barato, no compite con los guardados).
pub fn list(cwd: &Path, key: &str, lim: &Limits) -> Result<(PathBuf, Vec<Checkpoint>), String> {
    let root = repo_root(cwd, lim.deadline).ok_or_else(|| crate::i18n::t("checkpoints.no_repo").to_string())?;
    let mut points = read_points(&root, key, lim.deadline)?;
    let trees: Vec<String> = points.iter().map(|c| c.tree.clone()).collect();
    for (i, cp) in points.iter_mut().enumerate() {
        if let Some(next) = trees.get(i + 1) {
            cp.files = Some(changed_names(&root, &cp.tree, next, lim.deadline)?);
        }
    }
    Ok((root, points))
}

// ------------------------------------------------------------------ restaurar

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Existe en los dos: se reescribe con el contenido del punto.
    Modify,
    /// Solo existe en el punto: se crea.
    Create,
    /// Solo existe ahora: se borra.
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
}

/// Lo que haría restaurar un punto, para mostrarlo antes.
#[derive(Clone, Debug)]
pub struct Preview {
    pub root: PathBuf,
    pub key: String,
    pub target: Checkpoint,
    /// El árbol de ahora: si cambia antes de confirmar, no se restaura.
    pub current: Capture,
    pub changes: Vec<Change>,
    /// Rutas que no se tocan (grandes o submódulos).
    pub untouched: Vec<String>,
    /// El número que tendrá el punto de deshacer (o el último, si ya es igual a ahora).
    pub undo: Snap,
}

impl Preview {
    pub fn count(&self, kind: ChangeKind) -> usize {
        self.changes.iter().filter(|c| c.kind == kind).count()
    }

    fn to_write(&self) -> Vec<&str> {
        self.changes.iter().filter(|c| c.kind != ChangeKind::Delete).map(|c| c.path.as_str()).collect()
    }

    fn to_delete(&self) -> Vec<&str> {
        self.changes.iter().filter(|c| c.kind == ChangeKind::Delete).map(|c| c.path.as_str()).collect()
    }

    /// Los comandos de git que escriben los archivos del punto (rutas separadas por NUL).
    fn write_cmds(&self, index: &Path) -> Vec<GitCmd> {
        let paths = self.to_write();
        if paths.is_empty() {
            return Vec::new();
        }
        let mut input = Vec::new();
        for p in paths {
            input.extend_from_slice(p.as_bytes());
            input.push(0);
        }
        vec![
            GitCmd::new(&self.root, &["read-tree", &self.target.tree]).index(index),
            GitCmd::new(&self.root, &["checkout-index", "-f", "-z", "--stdin"]).index(index).input(input),
        ]
    }

    /// El plan tal como se muestra: el punto de deshacer, los borrados y los comandos de git.
    pub fn plan_lines(&self) -> Vec<String> {
        use crate::i18n::{t, tf};
        let mut out = Vec::new();
        match &self.undo {
            Snap::Created(n) => {
                let r = ref_name(&self.key, *n);
                out.push(format!("# 1. {}", tf("checkpoints.plan_undo", &[("n", &n.to_string()), ("ref", &r)])));
            }
            Snap::Unchanged(n) => out.push(format!("# 1. {}", tf("checkpoints.plan_undo_same", &[("n", &n.to_string())]))),
            Snap::Skipped(_) => {}
        }
        let del = self.to_delete();
        if !del.is_empty() {
            out.push(format!("# 2. {}", t("checkpoints.plan_delete")));
            out.extend(del.iter().map(|p| format!("rm {}", crate::mcp::shell_quote(p))));
        }
        let cmds = self.write_cmds(&std::env::temp_dir().join("nictalope-cp-tmp.index"));
        if !cmds.is_empty() {
            out.push(format!("# 3. {}", t("checkpoints.plan_write")));
            out.extend(cmds.iter().map(GitCmd::display));
        }
        out
    }
}

/// Lee `diff-tree --raw -z`: (cambios, submódulos que se dejan quietos). Una ruta que no es UTF-8
/// no se podría escribir ni borrar con seguridad: se rechaza la restauración entera.
fn parse_raw(out: &[u8]) -> Result<(Vec<Change>, Vec<String>), String> {
    let mut changes = Vec::new();
    let mut gitlinks = Vec::new();
    let mut it = out.split(|b| *b == 0);
    while let Some(meta) = it.next() {
        let meta = String::from_utf8_lossy(meta);
        let Some(meta) = meta.trim_start_matches(['\n', '\r']).strip_prefix(':') else { continue };
        let Some(path) = it.next() else { break };
        let path = std::str::from_utf8(path)
            .map_err(|_| crate::i18n::tf("checkpoints.not_utf8", &[("path", &String::from_utf8_lossy(path))]))?;
        let f: Vec<&str> = meta.split(' ').collect();
        let field = |i: usize| f.get(i).copied().unwrap_or("");
        if field(0) == GITLINK || field(1) == GITLINK {
            gitlinks.push(path.to_string());
            continue;
        }
        // De `ahora` a `punto`: A = está en el punto y no ahora, D = está ahora y no en el punto.
        let kind = match field(4).chars().next() {
            Some('A') => ChangeKind::Create,
            Some('D') => ChangeKind::Delete,
            _ => ChangeKind::Modify,
        };
        changes.push(Change { path: path.to_string(), kind });
    }
    Ok((changes, gitlinks))
}

/// La identidad de un archivo en disco: dos rutas que dan la misma son el mismo archivo (pasa con
/// `README.md` y `readme.md` en un disco que no distingue mayúsculas, o con NFC y NFD en APFS).
#[cfg(unix)]
fn file_id(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

/// Fuera de unix: la ruta tal como la guarda el disco (Windows devuelve el nombre real).
#[cfg(not(unix))]
fn file_id(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok()
}

/// ¿Lo que hay en `full` es justo lo que el plan va a borrar? Un archivo (o enlace) lo es si es el
/// mismo que alguna ruta de `deleting`; una carpeta, si todo lo que tiene adentro se borra (si hay
/// algo más, como un ignorado, no).
fn goes_away(root: &Path, full: &Path, deleting: &[&str]) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(full) else { return true };
    if meta.is_dir() {
        let Ok(entries) = std::fs::read_dir(full) else { return false };
        return entries.flatten().all(|e| goes_away(root, &e.path(), deleting));
    }
    let Some(id) = file_id(full) else { return false };
    deleting.iter().any(|d| file_id(&root.join(d)).is_some_and(|other| other == id))
}

/// ¿Hay en disco algo que el árbol actual no tiene (ignorado hoy) donde se escribiría `c`?
/// Pisarlo lo perdería: el punto de deshacer tampoco lo guarda. Lo mismo si se escribiría a través
/// de un archivo o enlace ignorado (un antecesor que no es carpeta). Lo que el plan borra antes de
/// escribir no cuenta: una carpeta que pasa a ser archivo, o un cambio solo de mayúsculas.
fn blocked_on_disk(root: &Path, c: &Change, deleting: &[&str]) -> bool {
    let full = root.join(&c.path);
    let meta = std::fs::symlink_metadata(&full);
    match c.kind {
        ChangeKind::Delete => false,
        // Está en el árbol actual: en disco es ese archivo, salvo que ahora sea una carpeta.
        ChangeKind::Modify => meta.is_ok_and(|m| m.is_dir()) && !goes_away(root, &full, deleting),
        ChangeKind::Create => {
            if meta.is_ok() && !goes_away(root, &full, deleting) {
                return true;
            }
            let mut up = Path::new(&c.path).parent();
            while let Some(a) = up.filter(|a| !a.as_os_str().is_empty()) {
                let anc = root.join(a);
                if std::fs::symlink_metadata(&anc).is_ok_and(|m| !m.is_dir()) && !goes_away(root, &anc, deleting) {
                    return true;
                }
                up = a.parent();
            }
            false
        }
    }
}

/// Después de borrar y antes de escribir: lo primero que esté en el camino de una escritura (algo
/// que apareció en disco mientras tanto, o que no se pudo borrar).
fn in_the_way(root: &Path, writes: &[&Change]) -> Option<String> {
    writes.iter().find(|c| blocked_on_disk(root, c, &[])).map(|c| c.path.clone())
}

/// Lo que de verdad se haría al ir del árbol actual al del punto: (cambios, rutas que no se tocan).
fn plan_changes(root: &Path, current: &Capture, target: &Checkpoint, lim: &Limits) -> Result<(Vec<Change>, Vec<String>), String> {
    let out = GitCmd::new(root, &["diff-tree", "-r", "-z", "--no-renames", "--raw", &current.tree, &target.tree])
        .run_bytes(lim.deadline)?;
    let (mut changes, mut untouched) = parse_raw(&out)?;
    // Lo grande (en el punto o ahora) no se toca: el punto de deshacer no podría devolverlo.
    let big: Vec<String> = target.skipped.iter().chain(current.skipped.iter()).cloned().collect();
    changes.retain(|c| !big.contains(&c.path));
    untouched.extend(big);
    // Lo ignorado de hoy que está en el camino, tampoco.
    let deleting: Vec<String> = changes.iter().filter(|c| c.kind == ChangeKind::Delete).map(|c| c.path.clone()).collect();
    let deleting: Vec<&str> = deleting.iter().map(String::as_str).collect();
    changes.retain(|c| {
        let blocked = blocked_on_disk(root, c, &deleting);
        if blocked {
            untouched.push(c.path.clone());
        }
        !blocked
    });
    untouched.sort();
    untouched.dedup();
    Ok((changes, untouched))
}

/// Calcula qué cambiaría al restaurar el punto `n` de `key`.
pub fn preview(cwd: &Path, key: &str, n: u32, lim: &Limits) -> Result<Preview, String> {
    use crate::i18n::{t, tf};
    let root = repo_root(cwd, lim.deadline).ok_or_else(|| t("checkpoints.no_repo").to_string())?;
    let points = read_points(&root, key, lim.deadline)?;
    let target = points.iter().find(|c| c.n == n).cloned().ok_or_else(|| tf("checkpoints.missing", &[("n", &n.to_string())]))?;
    let current = match capture(&root, lim)? {
        Ok(c) => c,
        Err(Skip::TooManyFiles(k)) => return Err(tf("checkpoints.too_many", &[("n", &k.to_string())])),
        Err(Skip::NotARepo) => return Err(t("checkpoints.no_repo").to_string()),
    };
    let (changes, untouched) = plan_changes(&root, &current, &target, lim)?;
    let undo = match points.last() {
        Some(last) if last.tree == current.tree => Snap::Unchanged(last.n),
        Some(last) => Snap::Created(last.n + 1),
        None => Snap::Created(1),
    };
    Ok(Preview { root, key: key.to_string(), target, current, changes, untouched, undo })
}

/// Lo que dejó una restauración.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    pub n: u32,
    /// El punto con el estado de antes (para deshacer).
    pub undo: u32,
    pub written: usize,
    pub deleted: usize,
    /// Rutas que al terminar no quedaron como en el punto (alguien escribió en medio).
    pub drift: Vec<String>,
}

/// Borra un archivo del árbol de trabajo y las carpetas que quedan vacías hasta la raíz.
fn remove_path(root: &Path, rel: &str) -> Result<(), String> {
    let full = root.join(rel);
    match std::fs::symlink_metadata(&full) {
        Ok(m) if m.is_dir() => return Ok(()),
        Ok(_) => std::fs::remove_file(&full).map_err(|e| format!("{rel}: {e}"))?,
        Err(_) => return Ok(()),
    }
    let mut dir = full.parent();
    while let Some(d) = dir {
        // `remove_dir` solo borra carpetas vacías: en la primera con algo adentro se para.
        if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(())
}

/// Restaura el punto de la vista previa. Si el árbol cambió desde entonces, no toca nada y lo dice.
pub fn restore(p: &Preview, lim: &Limits) -> Result<Restored, String> {
    let current = match capture(&p.root, lim)? {
        Ok(c) => c,
        Err(Skip::TooManyFiles(k)) => return Err(crate::i18n::tf("checkpoints.too_many", &[("n", &k.to_string())])),
        Err(Skip::NotARepo) => return Err(crate::i18n::t("checkpoints.no_repo").to_string()),
    };
    // Se vuelve a calcular todo antes de borrar nada: si el árbol o lo ignorado del camino cambió
    // desde la vista previa (o hay una ruta que no es UTF-8), no se toca ningún archivo.
    if current.tree != p.current.tree {
        return Err(crate::i18n::t("checkpoints.changed").to_string());
    }
    let (changes, _) = plan_changes(&p.root, &current, &p.target, lim)?;
    if changes != p.changes {
        return Err(crate::i18n::t("checkpoints.changed").to_string());
    }
    // Primero el punto de deshacer: si algo falla después, el estado de antes ya está guardado.
    let label = format!("restore #{}", p.target.n);
    let undo = match commit_point(&p.root, &p.key, &current, "", &label, lim)? {
        Snap::Created(n) | Snap::Unchanged(n) => n,
        Snap::Skipped(_) => return Err(crate::i18n::t("checkpoints.no_undo").to_string()),
    };
    // Borrar antes de escribir: un archivo que pasa a ser carpeta (o al revés) necesita el lugar libre.
    let del = p.to_delete();
    for path in &del {
        remove_path(&p.root, path)?;
    }
    // Justo antes de escribir, otra vez: si algo apareció en el camino, no se escribe nada.
    let writes: Vec<&Change> = p.changes.iter().filter(|c| c.kind != ChangeKind::Delete).collect();
    if let Some(path) = in_the_way(&p.root, &writes) {
        let vars = [("path", path), ("n", undo.to_string()), ("d", del.len().to_string())];
        let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
        return Err(crate::i18n::tf("checkpoints.aborted", &vars));
    }
    let index = TempIndex::new();
    for c in p.write_cmds(&index.0) {
        c.run(lim.deadline)?;
    }
    // ¿Quedó como el punto? Lo que no se toca (ignorado, grande) no cuenta.
    let drift = match capture(&p.root, lim) {
        Ok(Ok(after)) => plan_changes(&p.root, &after, &p.target, lim).map(|(c, _)| c).unwrap_or_default(),
        _ => Vec::new(),
    };
    let drift = drift.into_iter().map(|c| c.path).collect();
    Ok(Restored { n: p.target.n, undo, written: p.to_write().len(), deleted: del.len(), drift })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim() -> Limits {
        Limits::from_config(&CheckpointsConfig { timeout_secs: 60, ..Default::default() })
    }

    fn git_ok(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Un repo de prueba con un commit (`a.txt` = v0, `.gitignore` con `*.log`) o sin commits.
    fn repo(name: &str, commit: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nictalope-cp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git_ok(&dir, &["init", "-q"]);
        for (k, v) in [("user.email", "t@t"), ("user.name", "t"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
            git_ok(&dir, &["config", k, v]);
        }
        if commit {
            write(&dir, "a.txt", "v0\n");
            write(&dir, ".gitignore", "*.log\n");
            git_ok(&dir, &["add", "-A"]);
            git_ok(&dir, &["commit", "-q", "-m", "base"]);
        }
        dir
    }

    fn write(dir: &Path, rel: &str, s: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn read(dir: &Path, rel: &str) -> String {
        std::fs::read_to_string(dir.join(rel)).unwrap()
    }

    fn snap(dir: &Path, prompt: &str) -> Snap {
        snapshot(dir, "s1", prompt, &lim()).unwrap()
    }

    fn restore_n(dir: &Path, n: u32) -> (Preview, Restored) {
        let p = preview(dir, "s1", n, &lim()).unwrap();
        let r = restore(&p, &lim()).unwrap();
        (p, r)
    }

    /// Lo que no debe cambiar: el índice real (entradas y lo preparado), la rama, HEAD y el stash.
    fn untouched_state(dir: &Path) -> Vec<String> {
        vec![
            git_ok(dir, &["ls-files", "-s"]),
            git_ok(dir, &["diff", "--cached", "--name-status"]),
            git_ok(dir, &["stash", "list"]),
            git_ok(dir, &["symbolic-ref", "HEAD"]),
            git_ok(dir, &["rev-parse", "HEAD"]),
            git_ok(dir, &["branch", "--list"]),
        ]
    }

    #[test]
    fn two_turns_restore_the_first_without_touching_index_branch_or_stash() {
        let dir = repo("accept", true);
        // Un stash y algo preparado en el índice, para ver que siguen igual.
        write(&dir, "a.txt", "stashed\n");
        git_ok(&dir, &["stash", "push", "-q", "-m", "mio"]);
        write(&dir, "staged.txt", "preparado\n");
        git_ok(&dir, &["add", "staged.txt"]);
        let before = untouched_state(&dir);

        assert_eq!(snap(&dir, "primer turno: cambia a"), Snap::Created(1));
        write(&dir, "a.txt", "v1\n");
        assert_eq!(snap(&dir, "segundo turno"), Snap::Created(2));
        write(&dir, "a.txt", "v2\n");

        let (p, r) = restore_n(&dir, 1);
        assert_eq!(p.changes, vec![Change { path: "a.txt".into(), kind: ChangeKind::Modify }]);
        assert_eq!(read(&dir, "a.txt"), "v0\n");
        assert_eq!(read(&dir, "staged.txt"), "preparado\n");
        assert_eq!(r.undo, 3);
        assert_eq!(untouched_state(&dir), before);

        // Deshacer: el punto 3 tiene lo de antes de restaurar.
        let (_, r) = restore_n(&dir, 3);
        assert_eq!(read(&dir, "a.txt"), "v2\n");
        // El estado de antes (v0) es igual al punto 1, pero no al último (3): se guarda como 4.
        assert_eq!(r.undo, 4);
        assert_eq!(untouched_state(&dir), before);

        // La lista: el prompt y lo que cambió entre cada punto y el siguiente.
        let (_, points) = list(&dir, "s1", &lim()).unwrap();
        assert_eq!(points.iter().map(|c| c.n).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        assert_eq!(points[0].prompt, "primer turno: cambia a");
        assert_eq!(points[0].files, Some(vec!["a.txt".to_string()]));
        assert_eq!(points[2].label, "restore #1");
        // El último no se compara con el árbol de ahora: la lista no lo captura.
        assert_eq!(points[3].files, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listing_does_not_capture_the_working_tree() {
        let dir = repo("list-light", true);
        snap(&dir, "uno");
        write(&dir, "a.txt", "contenido que solo está en disco\n");
        let (_, points) = list(&dir, "s1", &lim()).unwrap();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].files, None);
        // Si la lista hubiera capturado el árbol, el blob de ese contenido ya existiría.
        let blob = git_ok(&dir, &["hash-object", "a.txt"]);
        let exists = Command::new("git").arg("-C").arg(&dir).args(["cat-file", "-e", blob.trim()]).status().unwrap();
        assert!(!exists.success());
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        assert!(canonical(&dir.join("sub")).starts_with(canonical(&dir)));
        assert_eq!(canonical(&dir.join("no-existe")), dir.join("no-existe"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_files_are_deleted_and_ignored_ones_stay() {
        let dir = repo("new", true);
        write(&dir, "keep.log", "ignorado antes\n");
        assert_eq!(snap(&dir, "uno"), Snap::Created(1));
        write(&dir, "nuevo/dentro/b.txt", "nuevo\n");
        write(&dir, "keep.log", "ignorado después\n");
        write(&dir, "otro.log", "también ignorado\n");
        std::fs::remove_file(dir.join("a.txt")).unwrap();

        let p = preview(&dir, "s1", 1, &lim()).unwrap();
        assert_eq!(p.count(ChangeKind::Delete), 1);
        assert_eq!(p.count(ChangeKind::Create), 1);
        assert!(p.changes.iter().all(|c| !c.path.ends_with(".log")));
        let plan = p.plan_lines();
        assert!(plan.iter().any(|l| l.contains("checkout-index -f -z --stdin < (1)")), "{plan:?}");
        assert!(plan.iter().any(|l| l.starts_with("rm ") && l.contains("nuevo/dentro/b.txt")), "{plan:?}");
        restore(&p, &lim()).unwrap();

        assert!(!dir.join("nuevo").exists(), "las carpetas que quedan vacías también se van");
        assert_eq!(read(&dir, "a.txt"), "v0\n");
        assert_eq!(read(&dir, "keep.log"), "ignorado después\n");
        assert_eq!(read(&dir, "otro.log"), "también ignorado\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_changes_no_new_point() {
        let dir = repo("same", true);
        assert_eq!(snap(&dir, "uno"), Snap::Created(1));
        assert_eq!(snap(&dir, "dos"), Snap::Unchanged(1));
        write(&dir, "a.txt", "v1\n");
        assert_eq!(snap(&dir, "tres"), Snap::Created(2));
        let refs = git_ok(&dir, &["for-each-ref", "--format=%(refname)", REF_ROOT]);
        assert_eq!(refs.lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A checkpoint ref with a fixed committer time (Unix seconds).
    fn point_at(dir: &Path, key: &str, n: u32, time: i64) {
        let tree = git_ok(dir, &["write-tree"]).trim().to_string();
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["commit-tree", &tree, "-m", SUBJECT])
            .env("GIT_COMMITTER_DATE", format!("{time} +0000"))
            .output()
            .unwrap();
        let commit = String::from_utf8_lossy(&out.stdout).trim().to_string();
        git_ok(dir, &["update-ref", &ref_name(key, n), &commit]);
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = point_refs(dir, lim().deadline).unwrap().into_iter().map(|r| r.name).collect();
        v.sort();
        v
    }

    #[test]
    fn the_policy_keeps_recent_sessions_and_drops_stale_ones() {
        let r =
            |key: &str, n: u32, time: i64| PointRef { name: ref_name(key, n), oid: format!("{n:040}"), key: key.into(), n, time };
        let now = 100 * 86_400;
        let refs = vec![r("old", 1, 10), r("old", 2, 20), r("new", 1, now - 50), r("new", 2, now - 40), r("new", 3, now - 30)];
        let gone: Vec<String> = expired(&refs, None, 20, 14 * 86_400, now).into_iter().map(|r| r.name).collect();
        assert_eq!(gone, vec![ref_name("old", 1), ref_name("old", 2)]);
        // The session being saved is never dropped for its age, only trimmed to `keep`.
        let gone: Vec<String> = expired(&refs, Some("old"), 1, 14 * 86_400, now).into_iter().map(|r| r.name).collect();
        assert_eq!(gone, vec![ref_name("old", 1), ref_name("new", 1), ref_name("new", 2)]);
        // max_age_days = 0: nothing goes away for its age.
        assert!(expired(&refs, None, 20, 0, now).is_empty());
        // Refs that are not `<root>/<key>/<n>` are not ours.
        let out = format!(
            "{REF_ROOT}/s/1\0abc\0{now}\n{REF_ROOT}/weird\0abc\0{now}\n{REF_ROOT}/s/x\0abc\0{now}\nrefs/heads/main\0abc\0{now}\n"
        );
        assert_eq!(parse_point_refs(&out).len(), 1);
    }

    #[test]
    fn prune_deletes_old_refs_and_keeps_recent_ones() {
        let dir = repo("prune-repo", true);
        let now = crate::metrics::now();
        point_at(&dir, "vieja", 1, 1_000_000_000);
        point_at(&dir, "vieja", 2, 1_000_000_100);
        point_at(&dir, "nueva", 1, now - 60);
        // A ref under the root that does not look like a checkpoint is never touched.
        let head = git_ok(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        git_ok(&dir, &["update-ref", &format!("{REF_ROOT}/ajena"), &head]);
        let would = prune_repo(&dir, None, &lim(), true).unwrap();
        assert_eq!(would, vec![ref_name("vieja", 1), ref_name("vieja", 2)]);
        assert_eq!(names(&dir).len(), 3, "dry run deletes nothing");
        let gone = prune_repo(&dir, None, &lim(), false).unwrap();
        assert_eq!(gone, would);
        assert_eq!(names(&dir), vec![ref_name("nueva", 1)]);
        assert!(git_ok(&dir, &["for-each-ref", &format!("{REF_ROOT}/ajena")]).contains("ajena"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_sweep_prunes_registered_repos_and_forgets_empty_ones() {
        let (a, b) = (repo("sweep-a", true), repo("sweep-b", true));
        let reg = std::env::temp_dir().join(format!("nictalope-cp-registry-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&reg);
        let now = crate::metrics::now();
        point_at(&a, "vieja", 1, 1_000_000_000);
        point_at(&a, "nueva", 1, now - 60);
        point_at(&b, "vieja", 1, 1_000_000_000);
        let gone = std::env::temp_dir().join(format!("nictalope-cp-gone-{}", std::process::id()));
        remember(&reg, &gone, now - 3);
        remember(&reg, &b, now - 2);
        remember(&reg, &a, now - 1);
        let cfg = CheckpointsConfig { timeout_secs: 60, ..Default::default() };
        // Dry run: reports, deletes and forgets nothing.
        let dry = sweep(&reg, &cfg, true);
        assert_eq!(dry.iter().map(|p| p.deleted.len()).sum::<usize>(), 2);
        assert_eq!(Registry::load(&reg).repos().count(), 3);
        assert_eq!(names(&b).len(), 1);
        let done = sweep(&reg, &cfg, false);
        assert!(done.iter().all(|p| p.error.is_none()));
        assert_eq!(names(&a), vec![ref_name("nueva", 1)]);
        assert!(names(&b).is_empty());
        // `b` has nothing left and `gone` does not exist: only `a` stays registered.
        let left: Vec<PathBuf> = Registry::load(&reg).repos().map(Path::to_path_buf).collect();
        assert_eq!(left, vec![canonical(&a)]);
        let _ = std::fs::remove_file(&reg);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn the_registry_is_most_recent_first_and_bounded() {
        let mut reg = Registry::default();
        for i in 0..(MAX_REPOS + 5) {
            reg.touch(Path::new(&format!("/r/{i}")), i as i64);
        }
        reg.touch(Path::new("/r/7"), 1_000);
        let first: Vec<&Path> = reg.repos().take(2).collect();
        assert_eq!(first, vec![Path::new("/r/7"), Path::new(&format!("/r/{}", MAX_REPOS + 4))]);
        assert_eq!(reg.repos().count(), MAX_REPOS);
    }

    #[test]
    fn prunes_old_points_and_stale_sessions() {
        let dir = repo("prune", true);
        let lim = Limits { keep: 3, ..lim() };
        for i in 0..5 {
            write(&dir, "a.txt", &format!("v{i}\n"));
            snapshot(&dir, "s1", "turno", &lim).unwrap();
        }
        let points = read_points(&dir, "s1", lim.deadline).unwrap();
        assert_eq!(points.iter().map(|c| c.n).collect::<Vec<_>>(), vec![3, 4, 5]);
        // Una sesión que nadie toca hace años se borra entera al guardar en otra.
        let out = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["commit-tree", &points[0].tree, "-m", SUBJECT])
            .env("GIT_COMMITTER_DATE", "1000000000 +0000")
            .output()
            .unwrap();
        let old = String::from_utf8_lossy(&out.stdout).trim().to_string();
        git_ok(&dir, &["update-ref", &ref_name("vieja", 1), &old]);
        assert_eq!(read_points(&dir, "vieja", lim.deadline).unwrap().len(), 1);
        write(&dir, "a.txt", "otra\n");
        snapshot(&dir, "s1", "turno", &lim).unwrap();
        assert!(read_points(&dir, "vieja", lim.deadline).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn big_files_are_left_alone() {
        let dir = repo("big", true);
        let lim = Limits { max_file_bytes: 1024, ..lim() };
        write(&dir, "grande.bin", &"x".repeat(4096));
        assert_eq!(snapshot(&dir, "s1", "uno", &lim).unwrap(), Snap::Created(1));
        let points = read_points(&dir, "s1", lim.deadline).unwrap();
        assert_eq!(points[0].skipped, vec!["grande.bin".to_string()]);
        write(&dir, "a.txt", "v1\n");
        let p = preview(&dir, "s1", 1, &lim).unwrap();
        assert!(p.untouched.contains(&"grande.bin".to_string()));
        restore(&p, &lim).unwrap();
        assert_eq!(read(&dir, "a.txt"), "v0\n");
        assert_eq!(read(&dir, "grande.bin").len(), 4096, "no se borra aunque no esté en el punto");
        // Y un repo con más archivos que el tope no se guarda.
        let few = Limits { max_files: 1, ..lim };
        assert_eq!(snapshot(&dir, "s2", "x", &few).unwrap(), Snap::Skipped(Skip::TooManyFiles(3)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn works_without_commits_and_outside_repos() {
        let dir = repo("empty", false);
        write(&dir, "a.txt", "primero\n");
        assert_eq!(snap(&dir, "uno"), Snap::Created(1));
        write(&dir, "a.txt", "después\n");
        write(&dir, "b.txt", "nuevo\n");
        restore_n(&dir, 1);
        assert_eq!(read(&dir, "a.txt"), "primero\n");
        assert!(!dir.join("b.txt").exists());
        // Sin commits, el índice real sigue vacío.
        assert!(git_ok(&dir, &["ls-files"]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);

        let outside = std::env::temp_dir().join(format!("nictalope-cp-norepo-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        // La carpeta temporal podría estar dentro de un repo en alguna máquina: solo se exige que no falle.
        assert!(snapshot(&outside, "s1", "", &lim()).is_ok());
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn refuses_when_the_tree_changed_after_the_preview() {
        let dir = repo("race", true);
        snap(&dir, "uno");
        write(&dir, "a.txt", "v1\n");
        let p = preview(&dir, "s1", 1, &lim()).unwrap();
        write(&dir, "a.txt", "v2 (el agente siguió)\n");
        assert!(restore(&p, &lim()).is_err());
        assert_eq!(read(&dir, "a.txt"), "v2 (el agente siguió)\n");
        assert_eq!(read_points(&dir, "s1", lim().deadline).unwrap().len(), 1, "sin restaurar no hay punto de deshacer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys_commands_and_messages() {
        assert_eq!(key_for(Some("3f2a-91/../x"), 7), "3f2a-91x");
        // Sin sesión: el panel más la ejecución, para no mezclar el panel 7 de hoy con el de ayer.
        let k = key_for(None, 7);
        assert!(k.starts_with("pane-7-") && k.len() > "pane-7-".len(), "{k}");
        assert_eq!(key_for(Some("../"), 7), k, "estable dentro de la ejecución");
        assert!(k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        let dir = Path::new("/tmp/r");
        let c =
            GitCmd::new(dir, &["checkout-index", "-f", "-z", "--stdin"]).index(Path::new("/tmp/i x")).input(b"a\0b\0".to_vec());
        assert_eq!(c.display(), "GIT_INDEX_FILE='/tmp/i x' git -C /tmp/r checkout-index -f -z --stdin < (2)");
        let m = message("  \nhola mundo\nsegunda", "", &["a\nb".to_string()]);
        let mut cp = Checkpoint {
            n: 1,
            commit: String::new(),
            tree: String::new(),
            time: 0,
            prompt: String::new(),
            label: String::new(),
            skipped: Vec::new(),
            files: None,
        };
        parse_message(&m, &mut cp);
        assert_eq!(cp.prompt, "hola mundo");
        assert_eq!(cp.skipped, vec!["a\nb".to_string()]);
        // Un secreto en el prompt no llega al mensaje del commit.
        let key = ["AK", "IA", "Q7ZX3M2LP4VN6RT9"].concat();
        let m = message(&format!("usa la clave {key} para subirlo"), "", &[]);
        assert!(!m.contains(&key), "{m}");
        assert!(m.contains("prompt: usa la clave AKIA"), "{m}");
    }

    #[test]
    fn what_is_ignored_today_is_never_overwritten() {
        // En el punto, `.env` y `build` no estaban ignorados; hoy sí, y tienen lo de verdad.
        let dir = repo("ignored-now", true);
        write(&dir, ".env", "TOKEN=viejo\n");
        write(&dir, "build", "era un archivo\n");
        write(&dir, "gen/x.txt", "dentro de gen\n");
        assert_eq!(snap(&dir, "uno"), Snap::Created(1));
        write(&dir, ".gitignore", "*.log\n.env\nbuild/\ngen\n");
        write(&dir, ".env", "TOKEN=secreto-real\n");
        std::fs::remove_file(dir.join("build")).unwrap();
        write(&dir, "build/salida.js", "compilado\n");
        // `gen` pasa a ser un archivo ignorado: escribir `gen/x.txt` lo borraría.
        std::fs::remove_dir_all(dir.join("gen")).unwrap();
        write(&dir, "gen", "archivo ignorado\n");
        write(&dir, "a.txt", "v1\n");

        let p = preview(&dir, "s1", 1, &lim()).unwrap();
        for path in [".env", "build", "gen/x.txt"] {
            assert!(p.untouched.contains(&path.to_string()), "{path} debería quedar quieto: {:?}", p.untouched);
            assert!(p.changes.iter().all(|c| c.path != path), "{path} no debería cambiar: {:?}", p.changes);
        }
        restore(&p, &lim()).unwrap();
        assert_eq!(read(&dir, "a.txt"), "v0\n");
        assert_eq!(read(&dir, ".gitignore"), "*.log\n", "lo no ignorado sí se restaura");
        assert_eq!(read(&dir, ".env"), "TOKEN=secreto-real\n");
        assert_eq!(read(&dir, "build/salida.js"), "compilado\n", "la carpeta entera sigue");
        assert_eq!(read(&dir, "gen"), "archivo ignorado\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_was_a_file_comes_back_as_the_file() {
        // En el punto `gen` es un archivo; hoy es una carpeta (no ignorada) con `gen/x.txt`.
        let dir = repo("dir-to-file", true);
        write(&dir, "gen", "era un archivo\n");
        assert_eq!(snap(&dir, "uno"), Snap::Created(1));
        std::fs::remove_file(dir.join("gen")).unwrap();
        write(&dir, "gen/x.txt", "dentro\n");
        let p = preview(&dir, "s1", 1, &lim()).unwrap();
        assert!(p.untouched.is_empty(), "{:?}", p.untouched);
        assert!(p.changes.contains(&Change { path: "gen".into(), kind: ChangeKind::Create }), "{:?}", p.changes);
        let r = restore(&p, &lim()).unwrap();
        assert_eq!(read(&dir, "gen"), "era un archivo\n");
        assert!(r.drift.is_empty(), "{:?}", r.drift);
        // Con un ignorado adentro, la carpeta no se toca (y por eso tampoco `gen`).
        write(&dir, ".gitignore", "*.log\n");
        std::fs::remove_file(dir.join("gen")).unwrap();
        write(&dir, "gen/x.txt", "dentro\n");
        write(&dir, "gen/notas.log", "ignorado\n");
        let p = preview(&dir, "s1", 1, &lim()).unwrap();
        assert!(p.untouched.contains(&"gen".to_string()), "{:?}", p.untouched);
        restore(&p, &lim()).unwrap();
        assert_eq!(read(&dir, "gen/notas.log"), "ignorado\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Lo que hay en disco es el mismo archivo que se borra (mismo inodo): no bloquea la escritura.
    /// Es lo que pasa con un cambio solo de mayúsculas en un disco que no las distingue; aquí se
    /// simula con un enlace duro, que da el mismo inodo en cualquier sistema de archivos.
    #[cfg(unix)]
    #[test]
    fn the_same_file_under_another_name_is_not_in_the_way() {
        let dir = repo("same-inode", true);
        // Dos nombres que no chocan ni en un disco que no distingue mayúsculas.
        write(&dir, "viejo.md", "hola\n");
        std::fs::hard_link(dir.join("viejo.md"), dir.join("nuevo.md")).unwrap();
        let c = Change { path: "nuevo.md".into(), kind: ChangeKind::Create };
        assert!(!blocked_on_disk(&dir, &c, &["viejo.md"]));
        assert!(blocked_on_disk(&dir, &c, &[]), "si no se borra, sí está en el camino");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// En macOS (APFS no distingue mayúsculas): el punto tiene `readme.md` y hoy está `README.md`.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_case_only_rename_is_restored() {
        let dir = repo("case", true);
        write(&dir, "readme.md", "minúsculas\n");
        assert_eq!(snap(&dir, "uno"), Snap::Created(1));
        std::fs::rename(dir.join("readme.md"), dir.join("README.md")).unwrap();
        write(&dir, "README.md", "mayúsculas\n");
        let p = preview(&dir, "s1", 1, &lim()).unwrap();
        // Si el disco distingue mayúsculas (un volumen así existe en macOS), es un caso normal.
        let insensitive = dir.join("readme.md").exists();
        let r = restore(&p, &lim()).unwrap();
        let names: Vec<String> =
            std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.contains(&"readme.md".to_string()), "{names:?}");
        assert!(!names.contains(&"README.md".to_string()), "{names:?}");
        assert_eq!(read(&dir, "readme.md"), "minúsculas\n");
        assert!(r.drift.is_empty(), "{:?} (insensible: {insensitive})", r.drift);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn aborts_before_writing_if_something_appears_in_the_way() {
        let dir = repo("in-the-way", true);
        let c = Change { path: "nuevo/b.txt".into(), kind: ChangeKind::Create };
        assert_eq!(in_the_way(&dir, &[&c]), None);
        // Un archivo donde iría la carpeta (o el propio archivo) aparece entre borrar y escribir.
        write(&dir, "nuevo", "apareció\n");
        assert_eq!(in_the_way(&dir, &[&c]), Some("nuevo/b.txt".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edit_in_the_same_instant_as_its_entry_is_not_missed() {
        // Mismo tamaño y misma fecha que la entrada del índice: solo la fecha del índice delata que
        // hay que releerlo, así que la copia del índice tiene que conservarla.
        let dir = repo("racy", true);
        snap(&dir, "uno");
        let when = std::fs::metadata(dir.join("a.txt")).unwrap().modified().unwrap();
        write(&dir, "a.txt", "v9\n");
        // El índice real escrito en el mismo instante (lo normal con el reloj grueso de Linux): git
        // trata la entrada como «racy» y relee el archivo.
        for f in ["a.txt", ".git/index"] {
            std::fs::OpenOptions::new().write(true).open(dir.join(f)).unwrap().set_modified(when).unwrap();
        }
        let before = capture(&dir, &lim()).unwrap().unwrap();
        let again = capture(&dir, &lim()).unwrap().unwrap();
        assert_eq!(before.tree, again.tree, "dos capturas sin cambios dan el mismo árbol");
        let head = git(&dir, &["rev-parse", "HEAD^{tree}"], Instant::now() + Duration::from_secs(20)).unwrap();
        assert_ne!(before.tree, head.trim(), "la edición entra en el punto");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_drift_when_the_result_is_not_the_point() {
        let dir = repo("drift", true);
        snap(&dir, "uno");
        write(&dir, "a.txt", "v1\n");
        let p = preview(&dir, "s1", 1, &lim()).unwrap();
        let r = restore(&p, &lim()).unwrap();
        assert!(r.drift.is_empty());
        // Lo que se compara al final: si el árbol no es el del punto, aparece la ruta.
        write(&dir, "a.txt", "lo escribió un agente en medio\n");
        let after = capture(&dir, &lim()).unwrap().unwrap();
        let (d, _) = plan_changes(&dir, &after, &p.target, &lim()).unwrap();
        assert_eq!(d.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), vec!["a.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_when_something_ignored_appears_after_the_preview() {
        let dir = repo("ignored-race", true);
        snap(&dir, "uno");
        write(&dir, "a.txt", "v1\n");
        write(&dir, "x.log", "nuevo\n");
        // El punto 2 tiene `x.log` sin ignorar; hoy está ignorado y no existe.
        write(&dir, ".gitignore", "");
        snap(&dir, "dos");
        write(&dir, ".gitignore", "*.log\n");
        std::fs::remove_file(dir.join("x.log")).unwrap();
        let p = preview(&dir, "s1", 2, &lim()).unwrap();
        assert!(p.changes.iter().any(|c| c.path == "x.log" && c.kind == ChangeKind::Create));
        // Aparece antes de confirmar (el árbol no cambia: está ignorado).
        write(&dir, "x.log", "lo escribió otro proceso\n");
        assert!(restore(&p, &lim()).is_err());
        assert_eq!(read(&dir, "x.log"), "lo escribió otro proceso\n");
        assert_eq!(read(&dir, "a.txt"), "v1\n", "no se tocó nada");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_utf8_paths_refuse_the_whole_restore() {
        let raw = b":100644 100644 aaaa bbbb M\0ok.txt\0:100644 000000 aaaa 0000 D\0mal\xff.txt\0";
        assert!(parse_raw(raw).is_err());
        let (c, _) = parse_raw(b":100644 100644 aaaa bbbb M\0ok.txt\0").unwrap();
        assert_eq!(c, vec![Change { path: "ok.txt".into(), kind: ChangeKind::Modify }]);
    }

    /// En Linux un nombre puede no ser UTF-8 (en macOS APFS no lo deja crear): la restauración se
    /// niega antes de borrar nada.
    #[cfg(target_os = "linux")]
    #[test]
    fn non_utf8_file_on_disk_blocks_restore_before_deleting() {
        use std::os::unix::ffi::OsStrExt;
        let dir = repo("not-utf8", true);
        snap(&dir, "uno");
        write(&dir, "nuevo.txt", "nuevo\n");
        std::fs::write(dir.join(std::ffi::OsStr::from_bytes(b"mal\xff.txt")), "x").unwrap();
        assert!(preview(&dir, "s1", 1, &lim()).is_err());
        assert!(dir.join("nuevo.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
