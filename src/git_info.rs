//! Estado git y de red de cada panel, para las tarjetas del sidebar: la rama (y si es un worktree),
//! el PR abierto de esa rama con el estado de su CI, los puertos que escuchan los procesos del panel
//! y el costo acumulado de las sesiones de Claude en esa rama.
//!
//! Nada de esto corre en el frame: un hilo mira la rama (leyendo `.git`, sin lanzar procesos), los
//! puertos (`lsof` o `netstat`) y el costo (el índice de métricas) cada pocos segundos, y otro hilo
//! pregunta a `gh` por los PR, con caché por rama. Si `gh` no está o no tiene sesión, simplemente
//! no hay PR (sin errores en pantalla).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::Deserialize;

use crate::layout::PaneId;
use crate::metrics::{self, PriceConfig};

/// `[sidebar.git]`: qué datos se muestran en cada tarjeta.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct GitConfig {
    /// Rama actual del panel (y si es un worktree).
    pub branch: bool,
    /// PR abierto de la rama con su CI (`gh pr view`).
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
}

/// Lee la salida de `gh pr view --json number,state,isDraft,title,url,statusCheckRollup`.
/// Solo cuenta un PR abierto (uno ya fusionado o cerrado de la misma rama no interesa acá).
pub fn parse_pr(json: &str) -> Option<Pr> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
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
    Some(Pr {
        number: v["number"].as_u64()?,
        title: v["title"].as_str().unwrap_or("").to_string(),
        url: v["url"].as_str().unwrap_or("").to_string(),
        draft: v["isDraft"].as_bool().unwrap_or(false),
        checks,
        passed,
        total,
    })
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
    ttl: Duration,
}

pub struct Watcher {
    inbox: Arc<Mutex<Inbox>>,
    out: Arc<Mutex<HashMap<PaneId, PaneGit>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Watcher {
    pub fn spawn(ctx: egui::Context) -> Watcher {
        let inbox: Arc<Mutex<Inbox>> = Arc::default();
        let out: Arc<Mutex<HashMap<PaneId, PaneGit>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let prs: Arc<Mutex<PrCache>> = Arc::default();
        {
            let (inbox, out, stop, prs, ctx) = (inbox.clone(), out.clone(), stop.clone(), prs.clone(), ctx.clone());
            let _ = std::thread::Builder::new().name("nictalope-git".into()).spawn(move || scan_loop(inbox, out, stop, prs, ctx));
        }
        {
            let (stop, prs) = (stop.clone(), prs.clone());
            let _ = std::thread::Builder::new().name("nictalope-gh".into()).spawn(move || pr_loop(stop, prs, ctx));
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

    pub fn get(&self, pane: PaneId) -> Option<PaneGit> {
        self.out.lock().ok()?.get(&pane).cloned()
    }
}

fn scan_loop(
    inbox: Arc<Mutex<Inbox>>,
    out: Arc<Mutex<HashMap<PaneId, PaneGit>>>,
    stop: Arc<AtomicBool>,
    prs: Arc<Mutex<PrCache>>,
    ctx: egui::Context,
) {
    while !stop.load(Ordering::Relaxed) {
        let (reqs, cfg, prices, shared) = match inbox.lock() {
            Ok(mut i) => {
                i.kick = false;
                (i.reqs.clone(), i.cfg.clone(), i.prices.clone(), i.metrics.clone())
            }
            Err(_) => return,
        };
        let snap = shared.filter(|_| cfg.cost).and_then(|s| s.lock().ok().map(|s| s.snapshot.clone()));
        let ports =
            if cfg.ports { listening(&reqs.iter().flat_map(|r| r.pids.iter().copied()).collect::<Vec<_>>()) } else { Vec::new() };
        let mut next = HashMap::new();
        let mut wanted = Vec::new();
        {
            let mut cache = prs.lock().unwrap_or_else(|e| e.into_inner());
            cache.ttl = Duration::from_secs(cfg.pr_cache_secs.max(30));
            for r in &reqs {
                let repo = if cfg.branch || cfg.pr || cfg.cost { r.cwd.as_deref().and_then(find_repo) } else { None };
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
                        let repos = [repo.root.to_string_lossy().into_owned(), repo.main.to_string_lossy().into_owned()];
                        let (t, c) = metrics::branch_cost(snap, &repos, branch, &prices);
                        g.cost = (t.messages > 0).then_some((c, t.total()));
                    }
                }
                g.repo = repo;
                next.insert(r.pane, g);
            }
            cache.wanted = wanted;
        }
        let changed = match out.lock() {
            Ok(mut o) => {
                let changed = *o != next;
                *o = next;
                changed
            }
            Err(_) => return,
        };
        if changed {
            ctx.request_repaint();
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

fn pr_loop(stop: Arc<AtomicBool>, prs: Arc<Mutex<PrCache>>, ctx: egui::Context) {
    let mut gh: Option<Option<&'static str>> = None;
    while !stop.load(Ordering::Relaxed) {
        let job = prs.lock().ok().and_then(|mut c| {
            let job = (!c.wanted.is_empty()).then(|| c.wanted.remove(0));
            c.busy = job.as_ref().map(|(k, _)| k.clone());
            job
        });
        let Some((key, dir)) = job else {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        };
        // Se busca `gh` una vez; sin `gh` no hay PR que mostrar y el hilo se queda quieto.
        let bin = *gh.get_or_insert_with(|| {
            crate::platform::gh_candidates().iter().copied().find(|p| !Path::new(p).is_absolute() || Path::new(p).exists())
        });
        let pr = bin.and_then(|bin| {
            let mut cmd = Command::new(bin);
            cmd.args(["pr", "view", &key.1, "--json", "number,state,isDraft,title,url,statusCheckRollup"])
                .current_dir(&dir)
                .env("GH_PROMPT_DISABLED", "1")
                .env("NO_COLOR", "1");
            run(cmd, Duration::from_secs(20)).filter(|(ok, _)| *ok).and_then(|(_, out)| parse_pr(&out))
        });
        if let Ok(mut c) = prs.lock() {
            let changed = c.known.get(&key).is_none_or(|(_, old)| *old != pr);
            c.known.insert(key, (Instant::now(), pr));
            c.busy = None;
            if changed {
                ctx.request_repaint();
            }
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
                r#"{{"number":42,"state":"{state}","isDraft":false,"title":"feat: algo","url":"https://github.com/o/r/pull/42","statusCheckRollup":[{checks}]}}"#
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
        assert_eq!(pr("OPEN", &format!("{ok},{run}")).unwrap().checks, Checks::Pending);
        assert_eq!(pr("OPEN", &format!("{ok},{ctx_wait}")).unwrap().checks, Checks::Pending);
        assert_eq!(pr("OPEN", &format!("{ok},{run},{bad}")).unwrap().checks, Checks::Fail);
        assert_eq!(pr("OPEN", "").unwrap().checks, Checks::None);
        assert!(pr("MERGED", ok).is_none() && pr("CLOSED", ok).is_none());
        assert!(parse_pr("no es json").is_none());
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
}
