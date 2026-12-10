//! Estado git y de red de cada panel, para las tarjetas del sidebar: la rama (y si es un worktree),
//! el PR abierto de esa rama con el estado de su CI, los puertos que escuchan los procesos del panel
//! y el costo acumulado de las sesiones de Claude en esa rama.
//!
//! Nada de esto corre en el frame: un hilo mira la rama (leyendo `.git`, sin lanzar procesos), los
//! puertos (`lsof` o `netstat`) y el costo (el índice de métricas) cada pocos segundos, y otro hilo
//! pregunta a `gh` por los PR, con caché por rama. Si `gh` no está o no tiene sesión, simplemente
//! no hay PR (sin errores en pantalla).
//!
//! **Costo del PR.** Con un PR abierto, la tarjeta suma las sesiones de todas las ramas y carpetas
//! que apuntan a él:
//! - carpetas: las del mismo repo, es decir la principal, cada worktree enlazado (los que git anota
//!   en `<repo>/.git/worktrees/*/gitdir`, que comparten el `commondir`) y la carpeta de intentos
//!   (`<repo>-intentos`), con y sin canonicalizar;
//! - ramas: la cabeza del PR (`headRefName`) y las ramas locales que se **fusionaron** en ella con
//!   un commit de merge y todavía no están en la base. Así cuenta un intento `intento/*` con el que
//!   te quedaste (se fusiona con `--no-ff`) o la rama de un agente fusionada en la del PR.
//!
//!   No cuentan: una rama cuya punta está en la línea principal de la cabeza (`git rev-list
//!   --first-parent`), porque esa no se fusionó sino que la cabeza salió de ella (la rama padre de
//!   un PR apilado A ← B, o cualquier rama que apunte a un commit anterior de la cabeza: su costo es
//!   de otro trabajo); la cabeza de otro PR abierto (`gh pr list`), para no cobrar el mismo trabajo
//!   en dos PR; un intento descartado (no se fusionó o su rama ya no está); la base; y las ramas que
//!   solo se aplicaron con squash, cherry-pick o fast-forward (git no las ve fusionadas aparte).
//!   Esos `git` y `gh pr list` corren en el hilo de `gh`, una vez por consulta del PR.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::waker::Waker;
use serde::Deserialize;

use crate::layout::PaneId;
use crate::metrics::{self, PriceConfig};

/// `[sidebar.git]`: qué datos se muestran en cada tarjeta.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct GitConfig {
    /// Rama actual del panel (y si es un worktree).
    pub branch: bool,
    /// PR abierto de la rama con su CI (one `gh pr list` per repo).
    pub pr: bool,
    /// Puertos TCP que escuchan los procesos del panel.
    pub ports: bool,
    /// Costo acumulado de las sesiones de Claude en la rama.
    pub cost: bool,
    /// Cada cuánto se refrescan rama, puertos y costo.
    pub interval_secs: u64,
    /// Cuánto dura en caché el PR de una rama.
    pub pr_cache_secs: u64,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self { branch: true, pr: true, ports: true, cost: true, interval_secs: 5, pr_cache_secs: 180 }
    }
}

impl GitConfig {
    pub fn any(&self) -> bool {
        self.branch || self.pr || self.ports || self.cost
    }
}

// ------------------------------------------------------------------ repo y rama

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    /// Raíz del árbol de trabajo (la del worktree, si es uno).
    pub root: PathBuf,
    /// Raíz del repo principal (igual a `root` si no es un worktree).
    pub main: PathBuf,
    /// Rama actual; `None` si HEAD apunta a un commit suelto.
    pub branch: Option<String>,
    /// Commit corto cuando no hay rama.
    pub head: String,
    pub worktree: bool,
}

/// El repo que contiene `dir`, leyendo `.git` directamente (sin lanzar `git` cada pocos segundos).
pub fn find_repo(dir: &Path) -> Option<Repo> {
    for root in dir.ancestors() {
        let dot = root.join(".git");
        let Ok(meta) = std::fs::metadata(&dot) else { continue };
        let (gitdir, linked) = if meta.is_dir() {
            (dot, false)
        } else {
            // Worktree o submódulo: `.git` es un archivo con `gitdir: <ruta>`.
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
            (root.join(target), true)
        };
        // Un worktree tiene `commondir` (la carpeta .git del repo principal); un submódulo no.
        let common = std::fs::read_to_string(gitdir.join("commondir")).ok().map(|c| gitdir.join(c.trim()));
        let worktree = linked && common.is_some();
        let main = match common {
            Some(c) if worktree => {
                let c = std::fs::canonicalize(&c).unwrap_or(c);
                if c.file_name().is_some_and(|n| n == ".git") { c.parent().map(Path::to_path_buf).unwrap_or(c) } else { c }
            }
            _ => root.to_path_buf(),
        };
        let head = std::fs::read_to_string(gitdir.join("HEAD")).unwrap_or_default();
        let head = head.trim();
        let branch = head.strip_prefix("ref:").map(|r| r.trim()).map(|r| r.strip_prefix("refs/heads/").unwrap_or(r).to_string());
        let short = if branch.is_none() { head.chars().take(7).collect() } else { String::new() };
        return Some(Repo { root: root.to_path_buf(), main, branch, head: short, worktree });
    }
    None
}

// ------------------------------------------------------------------ PR

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    None,
    Pending,
    Pass,
    Fail,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub draft: bool,
    pub checks: Checks,
    /// Checks que pasaron y total.
    pub passed: usize,
    pub total: usize,
    /// Rama cabeza (`headRefName`) y base (`baseRefName`) del PR.
    pub head: String,
    pub base: String,
    /// Ramas cuyas sesiones cuentan para el costo del PR: la cabeza y las locales fusionadas en ella
    /// que no están en la base (ver el comentario del módulo).
    pub branches: Vec<String>,
}

/// Campos que se le piden a `gh pr list --json` (one call per repo lists every open PR with its CI).
const PR_FIELDS: &str = "number,state,isDraft,title,url,statusCheckRollup,headRefName,baseRefName";

/// Open PRs asked for per repo (`gh pr list --limit`).
const PR_LIST_LIMIT: &str = "200";

/// Lee un PR (one element of `gh pr list --json` con [`PR_FIELDS`]).
/// Solo cuenta un PR abierto (uno ya fusionado o cerrado de la misma rama no interesa acá).
#[cfg(test)]
pub fn parse_pr(json: &str) -> Option<Pr> {
    pr_from_json(&serde_json::from_str(json).ok()?)
}

/// The open PRs in the output of `gh pr list --json` with [`PR_FIELDS`].
pub fn parse_pr_list(json: &str) -> Vec<Pr> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    v.as_array().into_iter().flatten().filter_map(pr_from_json).collect()
}

fn pr_from_json(v: &serde_json::Value) -> Option<Pr> {
    if v["state"].as_str()? != "OPEN" {
        return None;
    }
    let (mut passed, mut failed, mut pending, mut total) = (0, 0, 0, 0);
    for c in v["statusCheckRollup"].as_array().into_iter().flatten() {
        // CheckRun: status + conclusion; StatusContext: state.
        let status = c["status"].as_str().unwrap_or("");
        let result = c["conclusion"].as_str().filter(|s| !s.is_empty()).or_else(|| c["state"].as_str()).unwrap_or("");
        total += 1;
        if !status.is_empty() && status != "COMPLETED" {
            pending += 1;
            continue;
        }
        match result {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => passed += 1,
            "PENDING" | "EXPECTED" | "QUEUED" | "IN_PROGRESS" | "" => pending += 1,
            _ => failed += 1,
        }
    }
    let checks = if failed > 0 {
        Checks::Fail
    } else if pending > 0 {
        Checks::Pending
    } else if total > 0 {
        Checks::Pass
    } else {
        Checks::None
    };
    let head = v["headRefName"].as_str().unwrap_or("").to_string();
    Some(Pr {
        number: v["number"].as_u64()?,
        title: v["title"].as_str().unwrap_or("").to_string(),
        url: v["url"].as_str().unwrap_or("").to_string(),
        draft: v["isDraft"].as_bool().unwrap_or(false),
        checks,
        passed,
        total,
        branches: if head.is_empty() { Vec::new() } else { vec![head.clone()] },
        head,
        base: v["baseRefName"].as_str().unwrap_or("").to_string(),
    })
}

/// Salida de `git branch --format=%(objectname) %(refname:short)`: (punta, rama).
pub fn parse_tips(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (sha, name) = l.trim().split_once(' ')?;
            let name = name.trim();
            (!name.is_empty() && !name.starts_with('(')).then(|| (sha.to_string(), name.to_string()))
        })
        .collect()
}

/// De las ramas contenidas en la cabeza (y no en la base), las que se fusionaron en ella: fuera la
/// propia cabeza, las que apuntan a un commit de su línea principal (`first_parent`: la cabeza
/// salió de ellas, como la rama padre de un PR apilado) y las cabezas de otros PR abiertos.
pub fn pick_merged(tips: &[(String, String)], head: &str, first_parent: &HashSet<String>, other_prs: &[String]) -> Vec<String> {
    tips.iter()
        .filter(|(sha, name)| name != head && !first_parent.contains(sha) && !other_prs.contains(name))
        .map(|(_, name)| name.clone())
        .collect()
}

/// Ramas locales que se fusionaron en `head` y que no están en la base del PR (ver
/// [`pick_merged`]). Prueba con la base remota (`origin/<base>`, la que está al día) y si no existe
/// con la local; sin ninguna, nada.
fn merged_into(dir: &Path, head: &str, base: &str, other_prs: &[String]) -> Vec<String> {
    if head.is_empty() || base.is_empty() {
        return Vec::new();
    }
    let git = |args: &[&str]| {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(dir).args(args);
        run(cmd, Duration::from_secs(10)).filter(|(ok, _)| *ok).map(|(_, out)| out)
    };
    for base in [format!("origin/{base}"), base.to_string()] {
        let fmt = "--format=%(objectname) %(refname:short)";
        let Some(out) = git(&["branch", fmt, "--merged", head, "--no-merged", &base]) else { continue };
        let tips = parse_tips(&out);
        if tips.iter().all(|(_, name)| name == head) {
            return Vec::new();
        }
        // La línea principal de la cabeza desde la base. Si falla no se sabe qué se fusionó y no se
        // suma nada: mejor quedarse corto que cobrar el trabajo de otro PR.
        let not_base = format!("^{base}");
        let Some(line) = git(&["rev-list", "--first-parent", head, &not_base]) else { return Vec::new() };
        let first: HashSet<String> = line.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        return pick_merged(&tips, head, &first, other_prs);
    }
    Vec::new()
}

// ------------------------------------------------------------------ costo del PR

/// Las carpetas que cuentan como el mismo repo que `repo` (ver el comentario del módulo). Solo lee
/// archivos de `.git`: se puede llamar en cada vuelta del hilo.
pub fn repo_folders(repo: &Repo) -> Vec<PathBuf> {
    let mut list = vec![repo.main.clone(), repo.root.clone()];
    if let Ok(dir) = std::fs::read_dir(repo.main.join(".git").join("worktrees")) {
        for e in dir.flatten() {
            let Ok(text) = std::fs::read_to_string(e.path().join("gitdir")) else { continue };
            // `gitdir` apunta al `.git` del worktree (absoluto, o relativo a esta carpeta).
            if let Some(root) = e.path().join(text.trim()).parent() {
                list.push(root.to_path_buf());
            }
        }
    }
    list.push(crate::attempts::attempts_dir(&repo.main));
    let mut out: Vec<PathBuf> = Vec::new();
    for p in list {
        let canon = std::fs::canonicalize(&p).ok();
        for p in std::iter::once(p).chain(canon) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// El costo del PR del panel: las sesiones de sus ramas (más la rama local, por si se llama
/// distinto que la cabeza) en todas las carpetas del repo. `None` sin PR o sin sesiones.
pub fn pr_spend(
    snap: &metrics::Snapshot,
    pr: Option<&Pr>,
    branch: &str,
    folders: &[PathBuf],
    prices: &HashMap<String, PriceConfig>,
) -> Option<metrics::Spend> {
    let pr = pr?;
    let mut branches = pr.branches.clone();
    for b in [pr.head.as_str(), branch] {
        if !b.is_empty() && !branches.iter().any(|x| x == b) {
            branches.push(b.to_string());
        }
    }
    let folders: Vec<String> = folders.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let s = metrics::spend(snap, &folders, &branches, prices);
    (s.tokens.messages > 0).then_some(s)
}

// ------------------------------------------------------------------ puertos

/// Salida de `lsof -Fpn`: líneas `p<pid>` seguidas de `n<dirección>:<puerto>`.
pub fn parse_lsof(out: &str) -> Vec<(u32, u16)> {
    let mut list = Vec::new();
    let mut pid = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.trim().parse::<u32>().ok();
        } else if let (Some(n), Some(p)) = (line.strip_prefix('n'), pid)
            && let Some(port) = n.rsplit(':').next().and_then(|x| x.trim().parse::<u16>().ok())
        {
            list.push((p, port));
        }
    }
    list
}

/// Salida de `netstat -ano -p TCP` (y `-p TCPv6`) en Windows: `TCP  0.0.0.0:8000  0.0.0.0:0  LISTENING  1234`.
/// El estado viene traducido (`ESCUCHANDO`, `ABHÖREN`…), así que no se mira: escucha la fila cuya
/// dirección remota es la vacía (`0.0.0.0:0` o `[::]:0`). El pid es la última columna.
pub fn parse_netstat(out: &str) -> Vec<(u32, u16)> {
    let mut found = Vec::new();
    for l in out.lines() {
        let cols: Vec<&str> = l.split_whitespace().collect();
        if cols.len() < 5 || !cols[0].to_ascii_lowercase().starts_with("tcp") || !matches!(cols[2], "0.0.0.0:0" | "[::]:0") {
            continue;
        }
        let (Some(port), Some(pid)) =
            (cols[1].rsplit(':').next().and_then(|p| p.parse::<u16>().ok()), cols.last().and_then(|p| p.parse::<u32>().ok()))
        else {
            continue;
        };
        if !found.contains(&(pid, port)) {
            found.push((pid, port));
        }
    }
    found
}

/// (pid, puerto) de los que escuchan entre `pids`. Vacío si no hay con qué mirarlo.
fn listening(pids: &[u32]) -> Vec<(u32, u16)> {
    if pids.is_empty() {
        return Vec::new();
    }
    let wanted: HashSet<u32> = pids.iter().copied().collect();
    let found = if cfg!(windows) {
        // IPv4 e IPv6 por separado: `-p TCP` solo trae IPv4.
        let mut out = String::new();
        for proto in ["TCP", "TCPv6"] {
            let mut cmd = Command::new("netstat");
            cmd.args(["-ano", "-p", proto]);
            if let Some((_, o)) = run(cmd, Duration::from_secs(5)) {
                out.push_str(&o);
            }
        }
        parse_netstat(&out)
    } else {
        let list = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let lsof = ["/usr/sbin/lsof", "/usr/bin/lsof", "/bin/lsof"].into_iter().find(|p| Path::new(p).exists()).unwrap_or("lsof");
        let mut cmd = Command::new(lsof);
        cmd.args(["-a", "-nP", "-iTCP", "-sTCP:LISTEN", "-p", &list, "-Fpn"]);
        // lsof sale con 1 si algún pid no tiene nada: lo que imprimió sirve igual.
        run(cmd, Duration::from_secs(5)).map(|(_, out)| parse_lsof(&out)).unwrap_or_default()
    };
    found.into_iter().filter(|(p, _)| wanted.contains(p)).collect()
}

/// How long the listening ports are reused when no new long-lived process showed up.
const PORTS_TTL: Duration = Duration::from_secs(15);

/// The last `lsof`/`netstat` answer. The children of the panes change all the time (a `sleep`, a
/// compiler, `git`), so the cache does not depend on the exact set of pids: it asks again when it is
/// older than [`PORTS_TTL`] or when a pid it never asked about is still alive a tick later (a server
/// that just started). Short-lived pids never trigger a new `lsof`.
#[derive(Default)]
struct PortCache {
    /// When it asked, and about which pids.
    asked: Option<Instant>,
    covered: HashSet<u32>,
    found: Vec<(u32, u16)>,
    /// The pids of the previous tick.
    seen: HashSet<u32>,
}

impl PortCache {
    fn ports(&mut self, pids: &HashSet<u32>, now: Instant, lookup: impl FnOnce(&[u32]) -> Vec<(u32, u16)>) -> Vec<(u32, u16)> {
        if pids.is_empty() {
            *self = Self::default();
            return Vec::new();
        }
        let expired = self.asked.is_none_or(|at| now.duration_since(at) >= PORTS_TTL);
        let new_and_stable = pids.iter().any(|p| !self.covered.contains(p) && self.seen.contains(p));
        if expired || new_and_stable {
            let mut list: Vec<u32> = pids.iter().copied().collect();
            list.sort_unstable();
            self.found = lookup(&list);
            self.asked = Some(now);
            self.covered = pids.clone();
        }
        self.seen = pids.clone();
        // A process that ended takes its ports with it right away.
        self.found.iter().filter(|(p, _)| pids.contains(p)).copied().collect()
    }
}

/// Corre un comando con tiempo límite (si se cuelga, se mata): (salió bien, stdout).
fn run(mut cmd: Command, timeout: Duration) -> Option<(bool, String)> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().ok()?;
                return Some((status.success(), String::from_utf8_lossy(&out).into_owned()));
            }
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

// ------------------------------------------------------------------ hilos

/// Lo que la interfaz pide por cada panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Req {
    pub pane: PaneId,
    pub cwd: Option<PathBuf>,
    pub pids: Vec<u32>,
}

/// Lo que se muestra de un panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaneGit {
    pub repo: Option<Repo>,
    pub pr: Option<Pr>,
    pub ports: Vec<u16>,
    /// Costo de la rama en USD y tokens, si hubo sesiones de Claude en ella.
    pub cost: Option<(f64, u64)>,
    /// Costo del PR abierto: todas sus ramas en todas las carpetas del repo.
    pub pr_cost: Option<metrics::Spend>,
}

impl PaneGit {
    pub fn is_empty(&self) -> bool {
        self.repo.is_none() && self.ports.is_empty()
    }
}

#[derive(Default)]
struct Inbox {
    reqs: Vec<Req>,
    cfg: GitConfig,
    prices: HashMap<String, PriceConfig>,
    metrics: Option<Arc<Mutex<metrics::Shared>>>,
    /// Cambió la lista: refrescar ya, sin esperar el intervalo.
    kick: bool,
    /// Drop the cached PRs on the next scan (a PR was just opened or pushed to).
    forget_prs: bool,
}

/// Caché de una rama sin PR abierto.
const NO_PR_TTL: Duration = Duration::from_secs(60);

/// (repo principal, rama) -> (cuándo se consultó, PR abierto).
type PrKey = (PathBuf, String);

#[derive(Default)]
struct PrCache {
    known: HashMap<PrKey, (Instant, Option<Pr>)>,
    /// Ramas para consultar (o reconsultar), con la carpeta donde correr `gh`.
    wanted: Vec<(PrKey, PathBuf)>,
    /// La que se está consultando ahora (para no pedirla dos veces).
    busy: Option<PrKey>,
    /// Ask `gh pr list` again instead of reusing the last answer (a PR was just opened).
    drop_lists: bool,
    ttl: Duration,
    /// Goes up on every [`PrCache::forget`]: an answer to a query started before it is stale.
    generation: u64,
}

impl PrCache {
    /// Drops every known PR (one was just opened or pushed to).
    fn forget(&mut self) {
        self.known.clear();
        self.drop_lists = true;
        self.generation += 1;
    }

    /// Takes the next branch to query, with the generation it starts in.
    fn start(&mut self) -> Option<(PrKey, PathBuf, u64)> {
        let job = (!self.wanted.is_empty()).then(|| self.wanted.remove(0));
        self.busy = job.as_ref().map(|(k, _)| k.clone());
        job.map(|(k, dir)| (k, dir, self.generation))
    }

    /// Stores the answer for `key`. One from before a [`forget`](Self::forget) is dropped and the
    /// branch queued again (the scan skipped it while busy). `true` if what is shown changed.
    fn finish(&mut self, key: PrKey, dir: PathBuf, generation: u64, pr: Option<Pr>) -> bool {
        self.busy = None;
        if generation != self.generation {
            if !self.wanted.iter().any(|(k, _)| *k == key) {
                self.wanted.insert(0, (key, dir));
            }
            return false;
        }
        let changed = self.known.get(&key).is_none_or(|(_, old)| *old != pr);
        self.known.insert(key, (Instant::now(), pr));
        changed
    }
}

/// What the scan thread publishes per pane. Entries are shared (`Arc`) and only replaced when
/// they change, so the UI reads them every frame without copying.
type Published = Arc<Mutex<HashMap<PaneId, Arc<PaneGit>>>>;

pub struct Watcher {
    inbox: Arc<Mutex<Inbox>>,
    out: Published,
    stop: Arc<AtomicBool>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Watcher {
    pub fn spawn(wake: Waker) -> Watcher {
        let inbox: Arc<Mutex<Inbox>> = Arc::default();
        let out: Published = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let prs: Arc<Mutex<PrCache>> = Arc::default();
        {
            let (inbox, out, stop, prs, wake) = (inbox.clone(), out.clone(), stop.clone(), prs.clone(), wake.clone());
            let _ =
                std::thread::Builder::new().name("nictalope-git".into()).spawn(move || scan_loop(inbox, out, stop, prs, wake));
        }
        {
            let (stop, prs) = (stop.clone(), prs.clone());
            let _ = std::thread::Builder::new().name("nictalope-gh".into()).spawn(move || pr_loop(stop, prs, wake));
        }
        Watcher { inbox, out, stop }
    }

    /// Lo que hay que mirar; si la lista cambió, el hilo refresca enseguida.
    pub fn request(
        &self,
        reqs: Vec<Req>,
        cfg: &GitConfig,
        prices: &HashMap<String, PriceConfig>,
        metrics: Option<Arc<Mutex<metrics::Shared>>>,
    ) {
        let Ok(mut i) = self.inbox.lock() else { return };
        let shape = |r: &[Req]| r.iter().map(|x| (x.pane, x.cwd.clone())).collect::<Vec<_>>();
        if shape(&i.reqs) != shape(&reqs) || i.cfg != *cfg || i.metrics.is_some() != metrics.is_some() {
            i.kick = true;
        }
        i.reqs = reqs;
        if i.cfg != *cfg {
            i.cfg = cfg.clone();
        }
        if i.prices != *prices {
            i.prices = prices.clone();
        }
        i.metrics = metrics;
    }

    /// Scan now and ask `gh` again for every branch (their PR may have just been opened).
    pub fn kick(&self) {
        if let Ok(mut i) = self.inbox.lock() {
            i.kick = true;
            i.forget_prs = true;
        }
    }

    pub fn get(&self, pane: PaneId) -> Option<Arc<PaneGit>> {
        self.out.lock().ok()?.get(&pane).cloned()
    }
}

/// Publishes `next`, keeping the `Arc` of every entry that did not change. `true` if any did.
fn publish(out: &mut HashMap<PaneId, Arc<PaneGit>>, next: HashMap<PaneId, PaneGit>) -> bool {
    let mut changed = out.len() != next.len();
    out.retain(|id, _| next.contains_key(id));
    for (id, g) in next {
        match out.get(&id) {
            Some(old) if **old == g => {}
            _ => {
                out.insert(id, Arc::new(g));
                changed = true;
            }
        }
    }
    changed
}

fn scan_loop(inbox: Arc<Mutex<Inbox>>, out: Published, stop: Arc<AtomicBool>, prs: Arc<Mutex<PrCache>>, wake: Waker) {
    let mut cached_ports = PortCache::default();
    while !stop.load(Ordering::Relaxed) {
        let (reqs, cfg, prices, shared) = match inbox.lock() {
            Ok(mut i) => {
                i.kick = false;
                if std::mem::take(&mut i.forget_prs)
                    && let Ok(mut c) = prs.lock()
                {
                    c.forget();
                }
                (i.reqs.clone(), i.cfg.clone(), i.prices.clone(), i.metrics.clone())
            }
            Err(_) => return,
        };
        let snap = shared.filter(|_| cfg.cost).and_then(|s| s.lock().ok().map(|s| s.snapshot.clone()));
        let ports = if cfg.ports {
            let all_pids: HashSet<u32> = reqs.iter().flat_map(|r| r.pids.iter().copied()).collect();
            cached_ports.ports(&all_pids, Instant::now(), listening)
        } else {
            cached_ports = PortCache::default();
            Vec::new()
        };
        let mut next = HashMap::new();
        let mut wanted = Vec::new();
        {
            let mut cache = prs.lock().unwrap_or_else(|e| e.into_inner());
            cache.ttl = Duration::from_secs(cfg.pr_cache_secs.max(30));
            if cache.known.len() > 256 {
                let cutoff = Duration::from_secs(1800);
                cache.known.retain(|_, (at, _)| at.elapsed() < cutoff);
            }
            // Las carpetas y metadatos git se resuelven una vez por carpeta/rama aunque haya 20 paneles en ella.
            let mut repos_by_cwd: HashMap<PathBuf, Option<Repo>> = HashMap::new();
            let mut costs_by_branch: HashMap<(PathBuf, String), Option<(f64, u64)>> = HashMap::new();
            let mut folders: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
            for r in &reqs {
                let repo = if cfg.branch || cfg.pr || cfg.cost {
                    r.cwd.as_ref().and_then(|cwd| repos_by_cwd.entry(cwd.clone()).or_insert_with(|| find_repo(cwd)).clone())
                } else {
                    None
                };
                let mut g = PaneGit::default();
                let mut mine: Vec<u16> = ports.iter().filter(|(p, _)| r.pids.contains(p)).map(|(_, port)| *port).collect();
                mine.sort_unstable();
                mine.dedup();
                g.ports = mine;
                if let Some(repo) = &repo
                    && let Some(branch) = &repo.branch
                {
                    if cfg.pr {
                        let key = (repo.main.clone(), branch.clone());
                        let stale = match cache.known.get(&key) {
                            Some((at, pr)) => {
                                g.pr = pr.clone();
                                // Sin PR (o si `gh` falló) se vuelve a mirar antes: el agente puede abrirlo en un rato.
                                let ttl = if pr.is_some() { cache.ttl } else { cache.ttl.min(NO_PR_TTL) };
                                at.elapsed() > ttl
                            }
                            None => true,
                        };
                        if stale && cache.busy.as_ref() != Some(&key) && !wanted.iter().any(|(k, _)| *k == key) {
                            wanted.push((key, repo.root.clone()));
                        }
                    }
                    if let Some(snap) = &snap {
                        let bkey = (repo.root.clone(), branch.clone());
                        g.cost = *costs_by_branch.entry(bkey).or_insert_with(|| {
                            let repos = [repo.root.to_string_lossy().into_owned(), repo.main.to_string_lossy().into_owned()];
                            let (t, c) = metrics::branch_cost(snap, &repos, branch, &prices);
                            (t.messages > 0).then_some((c, t.total()))
                        });
                        if g.pr.is_some() {
                            let list = folders.entry(repo.main.clone()).or_insert_with(|| repo_folders(repo));
                            // Otro panel del mismo repo pudo llenar la lista: que esté también esta carpeta.
                            if !list.contains(&repo.root) {
                                list.push(repo.root.clone());
                            }
                            g.pr_cost = pr_spend(snap, g.pr.as_ref(), branch, list, &prices);
                        }
                    }
                }
                g.repo = repo;
                next.insert(r.pane, g);
            }
            cache.wanted = wanted;
        }
        let changed = match out.lock() {
            Ok(mut o) => publish(&mut o, next),
            Err(_) => return,
        };
        if changed {
            wake();
        }
        let wait = Duration::from_secs(cfg.interval_secs.clamp(1, 120));
        let start = Instant::now();
        while start.elapsed() < wait {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if inbox.lock().map(|i| i.kick).unwrap_or(false) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// How long one repo's `gh pr list` answers for its branches: they go stale together and come up one
/// after another in `wanted`, so a single call serves them all.
const PR_LIST_REUSE: Duration = Duration::from_secs(20);

fn pr_loop(stop: Arc<AtomicBool>, prs: Arc<Mutex<PrCache>>, wake: Waker) {
    let mut gh: Option<Option<&'static str>> = None;
    // Open PRs per main repo from one `gh pr list` (`None` if `gh` failed), with when it ran.
    let mut lists: HashMap<PathBuf, (Instant, Option<Vec<Pr>>)> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let job = prs.lock().ok().and_then(|mut c| {
            if std::mem::take(&mut c.drop_lists) {
                lists.clear();
            }
            c.start()
        });
        let Some((key, dir, generation)) = job else {
            if lists.len() > 128 {
                lists.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(1800));
            }
            std::thread::sleep(Duration::from_millis(800));
            continue;
        };
        // Se busca `gh` una vez; sin `gh` no hay PR que mostrar y el hilo se queda quieto.
        let bin = *gh.get_or_insert_with(|| {
            crate::platform::gh_candidates().iter().copied().find(|p| !Path::new(p).is_absolute() || Path::new(p).exists())
        });
        if lists.get(&key.0).is_none_or(|(at, _)| at.elapsed() >= PR_LIST_REUSE) {
            let list = bin.and_then(|bin| {
                let mut cmd = Command::new(bin);
                cmd.args(["pr", "list", "--state", "open", "--limit", PR_LIST_LIMIT, "--json", PR_FIELDS])
                    .current_dir(&dir)
                    .env("GH_PROMPT_DISABLED", "1")
                    .env("NO_COLOR", "1");
                run(cmd, Duration::from_secs(20)).filter(|(ok, _)| *ok).map(|(_, out)| parse_pr_list(&out))
            });
            lists.insert(key.0.clone(), (Instant::now(), list));
        }
        let open: &[Pr] = lists.get(&key.0).and_then(|(_, l)| l.as_deref()).unwrap_or_default();
        // Las ramas que se fusionaron en la del PR (con su rama local, que es la que existe acá),
        // sin las cabezas de otros PR abiertos.
        let pr = open.iter().find(|p| p.head == key.1).cloned().map(|mut pr| {
            let others: Vec<String> = open.iter().map(|p| p.head.clone()).filter(|h| *h != pr.head && *h != key.1).collect();
            for b in merged_into(&dir, &key.1, &pr.base, &others) {
                if !pr.branches.contains(&b) {
                    pr.branches.push(b);
                }
            }
            pr
        });
        if let Ok(mut c) = prs.lock()
            && c.finish(key, dir, generation, pr)
        {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prs_and_their_checks() {
        let pr = |state: &str, checks: &str| {
            parse_pr(&format!(
                r#"{{"number":42,"state":"{state}","isDraft":false,"title":"feat: algo","url":"https://github.com/o/r/pull/42","headRefName":"feat/x","baseRefName":"develop","statusCheckRollup":[{checks}]}}"#
            ))
        };
        let ok = r#"{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"}"#;
        let skip = r#"{"__typename":"CheckRun","status":"COMPLETED","conclusion":"SKIPPED"}"#;
        let run = r#"{"__typename":"CheckRun","status":"IN_PROGRESS","conclusion":""}"#;
        let bad = r#"{"__typename":"CheckRun","status":"COMPLETED","conclusion":"FAILURE"}"#;
        let ctx_ok = r#"{"__typename":"StatusContext","state":"SUCCESS"}"#;
        let ctx_wait = r#"{"__typename":"StatusContext","state":"PENDING"}"#;
        let p = pr("OPEN", &format!("{ok},{skip},{ctx_ok}")).unwrap();
        assert_eq!((p.number, p.checks, p.passed, p.total), (42, Checks::Pass, 3, 3));
        assert_eq!(p.url, "https://github.com/o/r/pull/42");
        assert_eq!((p.head.as_str(), p.base.as_str(), p.branches.clone()), ("feat/x", "develop", vec!["feat/x".to_string()]));
        assert_eq!(pr("OPEN", &format!("{ok},{run}")).unwrap().checks, Checks::Pending);
        assert_eq!(pr("OPEN", &format!("{ok},{ctx_wait}")).unwrap().checks, Checks::Pending);
        assert_eq!(pr("OPEN", &format!("{ok},{run},{bad}")).unwrap().checks, Checks::Fail);
        assert_eq!(pr("OPEN", "").unwrap().checks, Checks::None);
        assert!(pr("MERGED", ok).is_none() && pr("CLOSED", ok).is_none());
        assert!(parse_pr("no es json").is_none());
    }

    #[test]
    fn a_pr_answer_from_before_a_forget_is_requeued_not_stored() {
        let mut c = PrCache::default();
        let key: PrKey = (PathBuf::from("/r"), "feat/x".into());
        c.wanted.push((key.clone(), PathBuf::from("/r/wt")));
        let (k, dir, generation) = c.start().unwrap();
        assert_eq!(c.busy.as_ref(), Some(&key));
        // The PR is opened while `gh pr list` runs: the answer in flight says "no PR".
        c.forget();
        assert!(!c.finish(k, dir, generation, None));
        assert!(c.known.is_empty() && c.busy.is_none());
        assert_eq!(c.wanted, vec![(key.clone(), PathBuf::from("/r/wt"))]);
        // The query asked again stores its answer.
        let (k, dir, generation) = c.start().unwrap();
        assert!(c.finish(k, dir, generation, Some(fake_pr(&["feat/x"]))));
        assert!(c.known.get(&key).is_some_and(|(_, pr)| pr.is_some()));
    }

    #[test]
    fn publishing_keeps_unchanged_entries_shared() {
        let mut out = HashMap::new();
        let g = |port: u16| PaneGit { ports: vec![port], ..Default::default() };
        assert!(publish(&mut out, HashMap::from([(1, g(3000)), (2, g(5173))])));
        let (a, b) = (out[&1].clone(), out[&2].clone());
        assert!(!publish(&mut out, HashMap::from([(1, g(3000)), (2, g(5173))])), "nothing changed");
        assert!(Arc::ptr_eq(&a, &out[&1]) && Arc::ptr_eq(&b, &out[&2]));
        assert!(publish(&mut out, HashMap::from([(1, g(3000)), (2, g(8080))])));
        assert!(Arc::ptr_eq(&a, &out[&1]), "pane 1 did not change");
        assert_eq!(out[&2].ports, vec![8080]);
        assert!(publish(&mut out, HashMap::from([(2, g(8080))])), "pane 1 closed");
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn port_cache_ignores_short_lived_children() {
        let mut cache = PortCache::default();
        let calls = std::cell::Cell::new(0);
        let lookup = |pids: &[u32]| {
            calls.set(calls.get() + 1);
            pids.iter().filter(|p| **p == 10 || **p == 30).map(|p| (*p, 3000 + *p as u16)).collect()
        };
        let set = |v: &[u32]| v.iter().copied().collect::<HashSet<u32>>();
        let t0 = Instant::now();
        assert_eq!(cache.ports(&set(&[10, 11]), t0, lookup), vec![(10, 3010)]);
        assert_eq!(calls.get(), 1);
        // A different short-lived child every tick: no new `lsof`.
        for (i, child) in [12, 13, 14].into_iter().enumerate() {
            cache.ports(&set(&[10, child]), t0 + Duration::from_secs(i as u64 + 1), lookup);
        }
        assert_eq!(calls.get(), 1, "churning pids reuse the answer");
        // A server appears (30) and is still there the next tick: asked right then.
        let t1 = t0 + Duration::from_secs(4);
        assert_eq!(cache.ports(&set(&[10, 30]), t1, lookup), vec![(10, 3010)]);
        assert_eq!(calls.get(), 1);
        assert_eq!(cache.ports(&set(&[10, 30]), t1, lookup), vec![(10, 3010), (30, 3030)]);
        assert_eq!(calls.get(), 2);
        // The server ends: its port goes away without asking; past the TTL it asks again.
        assert_eq!(cache.ports(&set(&[10]), t1, lookup), vec![(10, 3010)]);
        assert_eq!(calls.get(), 2);
        cache.ports(&set(&[10]), t1 + PORTS_TTL, lookup);
        assert_eq!(calls.get(), 3);
        assert!(cache.ports(&HashSet::new(), t1, lookup).is_empty());
    }

    #[test]
    fn parses_listening_ports() {
        let lsof = "p123\nf5\nn*:8000\nf6\nn127.0.0.1:5173\np456\nf3\nn[::1]:3000\n";
        assert_eq!(parse_lsof(lsof), vec![(123, 8000), (123, 5173), (456, 3000)]);
        assert!(parse_lsof("").is_empty());
        let netstat = "\r\nActive Connections\r\n\r\n  Proto  Local Address          Foreign Address        State           PID\r\n  TCP    0.0.0.0:8000           0.0.0.0:0              LISTENING       4321\r\n  TCP    127.0.0.1:50000        127.0.0.1:50001        ESTABLISHED     4321\r\n  TCP    [::]:3000              [::]:0                 LISTENING       99\r\n  UDP    0.0.0.0:5353           *:*                                    77\r\n";
        assert_eq!(parse_netstat(netstat), vec![(4321, 8000), (99, 3000)]);
        // Windows en español (`-p TCP` y luego `-p TCPv6`): el estado no se lee, cuenta la dirección remota.
        let es = "\r\nConexiones activas\r\n\r\n  Proto  Dirección local          Dirección remota        Estado           PID\r\n  TCP    0.0.0.0:8000           0.0.0.0:0              ESCUCHANDO       4321\r\n  TCP    127.0.0.1:50000        127.0.0.1:50001        ESTABLECIDO      4321\r\n  TCP    127.0.0.1:50001        127.0.0.1:50000        TIME_WAIT        0\r\n";
        let es6 = "\r\nConexiones activas\r\n\r\n  Proto  Dirección local          Dirección remota        Estado           PID\r\n  TCP    [::]:3000              [::]:0                 ESCUCHANDO       99\r\n  TCP    [::1]:5173             [::]:0                 ESCUCHANDO       77\r\n  TCP    [::1]:5173             [::1]:60000            ESTABLECIDO      77\r\n";
        assert_eq!(parse_netstat(&format!("{es}{es6}")), vec![(4321, 8000), (99, 3000), (77, 5173)]);
        // Alemán, por si acaso: lo mismo.
        assert_eq!(parse_netstat("  TCP    0.0.0.0:445    0.0.0.0:0    ABHÖREN    4\r\n"), vec![(4, 445)]);
    }

    #[test]
    fn parses_branch_lists_and_picks_the_merged_ones() {
        let out = "aaa feat/x\r\nbbb intento/x-1\nccc (HEAD detached at abc1234)\n\nddd feat/a\neee feat/c\n";
        let tips = parse_tips(out);
        let names: Vec<&str> = tips.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["feat/x", "intento/x-1", "feat/a", "feat/c"]);
        assert_eq!(tips[1], ("bbb".to_string(), "intento/x-1".to_string()));
        assert!(parse_tips("").is_empty());
        let list = parse_pr_list(
            r#"[{"number":1,"state":"OPEN","isDraft":false,"title":"a","url":"u1","headRefName":"feat/x","baseRefName":"develop","statusCheckRollup":[]},
                {"number":2,"state":"OPEN","isDraft":true,"title":"c","url":"u2","headRefName":"feat/c","baseRefName":"develop","statusCheckRollup":[{"__typename":"CheckRun","status":"COMPLETED","conclusion":"FAILURE"}]},
                {"number":3,"state":"MERGED","title":"old","url":"u3","headRefName":"feat/old","baseRefName":"develop"}]"#,
        );
        let heads: Vec<&str> = list.iter().map(|p| p.head.as_str()).collect();
        assert_eq!(heads, ["feat/x", "feat/c"], "only open PRs");
        assert_eq!((list[1].number, list[1].draft, list[1].checks), (2, true, Checks::Fail));
        assert!(parse_pr_list("no es json").is_empty());
        // feat/a está en la línea principal de la cabeza (la cabeza salió de ella) y feat/c es la
        // cabeza de otro PR: solo queda el intento fusionado.
        let first: HashSet<String> = ["aaa", "ddd"].map(String::from).into();
        assert_eq!(pick_merged(&tips, "feat/x", &first, &["feat/c".into()]), ["intento/x-1"]);
        assert_eq!(pick_merged(&tips, "feat/x", &HashSet::new(), &[]), ["intento/x-1", "feat/a", "feat/c"]);
    }

    /// Un PR de mentira con su cabeza y las ramas que cuentan.
    fn fake_pr(branches: &[&str]) -> Pr {
        Pr {
            number: 7,
            title: "t".into(),
            url: String::new(),
            draft: false,
            checks: Checks::None,
            passed: 0,
            total: 0,
            head: "feat/x".into(),
            base: "main".into(),
            branches: branches.iter().map(|b| b.to_string()).collect(),
        }
    }

    /// Un índice con sesiones en `(carpeta, rama, modelo)`.
    fn snapshot(sessions: &[(&Path, &str, &str)]) -> metrics::Snapshot {
        let mut idx = metrics::Index::default();
        let root = idx.intern("/c");
        let ctx = metrics::FileCtx { root, project: "-x".into(), agent: None, subagent: false };
        for (i, (cwd, branch, model)) in sessions.iter().enumerate() {
            let line = serde_json::json!({
                "type": "assistant", "requestId": format!("r{i}"), "timestamp": "2026-11-28T10:00:00Z",
                "cwd": cwd.to_string_lossy(), "gitBranch": branch,
                "message": {"id": format!("m{i}"), "model": model, "usage": {"input_tokens": 1000, "output_tokens": 100}},
            });
            idx.add(&metrics::parse_line(&line.to_string()).unwrap(), &ctx);
        }
        idx.snapshot()
    }

    fn git(dir: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "core.autocrlf=false", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Un repo con un commit, una rama, un worktree y un HEAD suelto (con `git` de verdad).
    #[test]
    fn reads_branch_and_worktrees_from_dot_git() {
        let base = std::env::temp_dir().join(format!("nictalope-gitinfo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        assert!(find_repo(&base).is_none_or(|r| r.root != base), "sin .git propio");
        if !git(&repo, &["init", "-q", "-b", "main"]) {
            return; // sin git no hay nada que probar
        }
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        assert!(git(&repo, &["add", "."]) && git(&repo, &["commit", "-qm", "init"]));
        assert!(git(&repo, &["switch", "-qc", "feat/x"]));
        let r = find_repo(&repo.join("src")).unwrap();
        assert_eq!((r.root.as_path(), r.branch.as_deref(), r.worktree), (repo.as_path(), Some("feat/x"), false));
        assert_eq!(r.main, repo);

        let wt = base.join("wt");
        assert!(git(&repo, &["worktree", "add", "-q", "-b", "feat/y", wt.to_str().unwrap()]));
        let w = find_repo(&wt).unwrap();
        assert_eq!((w.branch.as_deref(), w.worktree), (Some("feat/y"), true));
        assert_eq!(w.root, wt);
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap();
        assert_eq!(canon(&w.main), canon(&repo));

        assert!(git(&wt, &["checkout", "-q", "--detach"]));
        let d = find_repo(&wt).unwrap();
        assert_eq!(d.branch, None);
        assert_eq!(d.head.len(), 7);
        std::fs::remove_dir_all(&base).ok();
    }

    /// El costo del PR con un repo de verdad: la rama del PR en el repo y en un worktree fuera de
    /// él (los dos suman), un intento fusionado en ella (suma), otro sin fusionar y la base (no).
    #[test]
    fn adds_up_the_pr_across_worktrees() {
        let base = std::env::temp_dir().join(format!("nictalope-prcost-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        if !git(&repo, &["init", "-q", "-b", "main"]) {
            return; // sin git no hay nada que probar
        }
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        assert!(git(&repo, &["add", "."]) && git(&repo, &["commit", "-qm", "init"]));
        assert!(git(&repo, &["switch", "-qc", "feat/x"]));
        std::fs::write(repo.join("b.txt"), "b\n").unwrap();
        assert!(git(&repo, &["add", "."]) && git(&repo, &["commit", "-qm", "b"]));
        // Un intento en la carpeta de intentos, que se fusiona en la rama del PR, y otro que no.
        let kept = crate::attempts::attempts_dir(&repo).join("x-1");
        let lost = crate::attempts::attempts_dir(&repo).join("x-2");
        assert!(git(&repo, &["worktree", "add", "-q", "-b", "intento/x-1", kept.to_str().unwrap()]));
        assert!(git(&repo, &["worktree", "add", "-q", "-b", "intento/x-2", lost.to_str().unwrap()]));
        std::fs::write(kept.join("c.txt"), "c\n").unwrap();
        assert!(git(&kept, &["add", "."]) && git(&kept, &["commit", "-qm", "c"]));
        std::fs::write(lost.join("d.txt"), "d\n").unwrap();
        assert!(git(&lost, &["add", "."]) && git(&lost, &["commit", "-qm", "d"]));
        assert!(git(&repo, &["merge", "-q", "--no-ff", "--no-edit", "intento/x-1"]));
        // Otro worktree del mismo repo, fuera de él, que trabaja la rama del PR después.
        let wt = base.join("app-wt");
        assert!(git(&repo, &["switch", "-q", "main"]));
        assert!(git(&repo, &["worktree", "add", "-q", wt.to_str().unwrap(), "feat/x"]));

        let merged = merged_into(&wt, "feat/x", "main", &[]);
        assert_eq!(merged, ["intento/x-1"], "ni la cabeza, ni la base, ni el intento sin fusionar");
        assert!(merged_into(&wt, "feat/x", "no-existe", &[]).is_empty());

        let r = find_repo(&wt).unwrap();
        let folders = repo_folders(&r);
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap();
        for f in [&repo, &wt, &kept, &lost] {
            assert!(folders.iter().any(|x| canon(x) == canon(f)), "{f:?} en {folders:?}");
        }
        assert!(!folders.iter().any(|x| x.exists() && canon(x) == canon(&base)), "la carpeta de arriba no");

        let (opus, sonnet) = ("claude-opus-5-5", "claude-sonnet-4-5");
        // El `cwd` de las sesiones con la ruta real (en macOS `/var` es `/private/var`; en Windows,
        // `\\?\` y nombres largos): `repo_folders` trae también las canonicalizadas.
        let (repo, wt, kept, lost) = (canon(&repo), canon(&wt), canon(&kept), canon(&lost));
        let otro = canon(&base).join("otro");
        let snap = snapshot(&[
            (&repo, "feat/x", opus),
            (&wt, "feat/x", sonnet),
            (&kept, "intento/x-1", opus),
            (&lost, "intento/x-2", opus),
            (&repo, "main", opus),
            (&otro, "feat/x", opus),
        ]);
        let prices = HashMap::new();
        let mut pr = fake_pr(&["feat/x"]);
        pr.branches.extend(merged.iter().filter(|b| *b != "feat/x").cloned());
        let s = pr_spend(&snap, Some(&pr), "feat/x", &folders, &prices).unwrap();
        assert_eq!(s.tokens.messages, 3, "repo + worktree + intento fusionado");
        assert_eq!(s.folders, 3);
        let cost = |m: &str| {
            metrics::Tokens { input: 1000, output: 100, messages: 1, ..Default::default() }
                .cost(&metrics::price_for(m, &prices).unwrap())
        };
        assert!((s.cost - 2.0 * cost(opus) - cost(sonnet)).abs() < 1e-12, "cada modelo con su precio");
        // Solo la cabeza (sin ramas fusionadas): las dos carpetas de la misma rama.
        let s = pr_spend(&snap, Some(&fake_pr(&[])), "feat/x", &folders, &prices).unwrap();
        assert_eq!((s.tokens.messages, s.branches.clone()), (2, vec!["feat/x".to_string()]));
        // Sin PR no hay costo del PR; con PR pero sin sesiones en sus ramas, tampoco.
        assert!(pr_spend(&snap, None, "feat/x", &folders, &prices).is_none());
        let mut nada = fake_pr(&[]);
        nada.head = "feat/z".into();
        assert!(pr_spend(&snap, Some(&nada), "feat/z", &folders, &prices).is_none());
        std::fs::remove_dir_all(&base).ok();
    }

    /// PR apilado A ← B: B sale de feat/a, así que feat/a está contenida en feat/b, pero su costo es
    /// del PR A. Al de B solo se suman las ramas que se fusionaron en ella: un intento con el que te
    /// quedaste, no la rama padre, ni una rama que apunte a un commit anterior de B, ni la cabeza de
    /// otro PR abierto (aunque esté fusionada).
    #[test]
    fn a_stacked_pr_does_not_count_its_parent() {
        let base = std::env::temp_dir().join(format!("nictalope-prstack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        if !git(&repo, &["init", "-q", "-b", "main"]) {
            return; // sin git no hay nada que probar
        }
        let commit = |dir: &Path, file: &str| {
            std::fs::write(dir.join(file), format!("{file}\n")).unwrap();
            assert!(git(dir, &["add", "."]) && git(dir, &["commit", "-qm", file]));
        };
        commit(&repo, "a.txt");
        assert!(git(&repo, &["switch", "-qc", "feat/a"]));
        commit(&repo, "a1.txt");
        assert!(git(&repo, &["switch", "-qc", "feat/b"]));
        commit(&repo, "b1.txt");
        assert!(git(&repo, &["branch", "marca"])); // apunta a un commit anterior de B
        commit(&repo, "b2.txt");
        for (branch, file) in [("intento/b-1", "i.txt"), ("feat/c", "c.txt")] {
            assert!(git(&repo, &["switch", "-qc", branch, "feat/b"]));
            commit(&repo, file);
            assert!(git(&repo, &["switch", "-q", "feat/b"]));
            assert!(git(&repo, &["merge", "-q", "--no-ff", "--no-edit", branch]));
        }

        let others = ["feat/a".to_string(), "feat/c".to_string()];
        // Con la base en main (B abierto contra main) y con la base en feat/a (apilado de verdad).
        for pr_base in ["main", "feat/a"] {
            assert_eq!(merged_into(&repo, "feat/b", pr_base, &others), ["intento/b-1"], "base {pr_base}");
            // Aunque `gh` no responda, la rama padre y la marca siguen fuera.
            let mut alone = merged_into(&repo, "feat/b", pr_base, &[]);
            alone.sort();
            assert_eq!(alone, ["feat/c", "intento/b-1"], "base {pr_base}, sin la lista de PR");
        }
        // Y A no recibe nada de B.
        assert!(merged_into(&repo, "feat/a", "main", &["feat/b".into()]).is_empty());

        let opus = "claude-opus-5-5";
        let here = std::fs::canonicalize(&repo).unwrap();
        let snap = snapshot(&[
            (&here, "feat/a", opus),
            (&here, "feat/a", opus),
            (&here, "feat/b", opus),
            (&here, "intento/b-1", opus),
            (&here, "marca", opus),
            (&here, "feat/c", opus),
        ]);
        let prices = HashMap::new();
        let folders = vec![here.clone()];
        let mut b = fake_pr(&["feat/b"]);
        (b.head, b.base) = ("feat/b".into(), "main".into());
        b.branches.extend(merged_into(&repo, "feat/b", "main", &others));
        let s = pr_spend(&snap, Some(&b), "feat/b", &folders, &prices).unwrap();
        assert_eq!(s.branches, ["feat/b", "intento/b-1"], "el costo de B no incluye el de A");
        assert_eq!(s.tokens.messages, 2);
        let mut a = fake_pr(&["feat/a"]);
        (a.head, a.base) = ("feat/a".into(), "main".into());
        let s = pr_spend(&snap, Some(&a), "feat/a", &folders, &prices).unwrap();
        assert_eq!((s.tokens.messages, s.branches.clone()), (2, vec!["feat/a".to_string()]));
        std::fs::remove_dir_all(&base).ok();
    }
}
