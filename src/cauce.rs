//! Integración con [cauce](https://github.com/ingeniomaps/cauce): si un panel trabaja en un repo con
//! una instancia de cauce, nictalope muestra qué tarea tiene tomada cada agente y lo que espera
//! decisión humana. La lectura corre los comandos `--json` de su CLI (`runners`, `human`, `inbox`,
//! `recurring`, `tree`) en un hilo aparte, con timeout. Lo único que escribe son las acciones que la
//! persona confirma en la app: tomar o soltar una tarea y abrir su worktree.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct CauceInfo {
    /// Carpeta de la instancia (la que tiene `planning/` y `tools/ops.js`).
    pub root: PathBuf,
    /// Carpeta donde se abre el runner (la raíz del repo).
    pub repo: PathBuf,
    /// (runner, tarea) por cada tarea tomada.
    pub claims: Vec<(String, String)>,
    pub human_pending: usize,
    pub inbox: usize,
    pub recurring_due: usize,
    /// Tareas del backlog que nadie tomó todavía (en orden).
    pub queued: Vec<String>,
    /// Por qué no se pudo leer (sin node, timeout, salida inválida...).
    pub error: Option<String>,
}

impl CauceInfo {
    /// Tarea tomada por el runner de este agente ("agy" en nictalope es "antigravity" en cauce).
    pub fn task_for(&self, agent: &str) -> Option<&str> {
        let want = if agent == "agy" { "antigravity" } else { agent };
        self.claims.iter().find(|(r, _)| r == want).map(|(_, t)| t.as_str())
    }
}

fn is_instance(dir: &Path) -> bool {
    dir.join("tools/ops.js").is_file() && dir.join("planning").is_dir()
}

/// Busca la instancia subiendo desde `cwd`: `ops/` dentro del repo (modo sidecar), `<repo>-ops` al
/// lado del repo (sidecar privado, fuera del repo público) o `planning/` + `tools/ops.js` en la
/// raíz (modo embebido).
pub fn find_root(cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    let home = dirs::home_dir();
    for dir in cwd.ancestors().take(8) {
        if Some(dir) == home.as_deref() {
            break;
        }
        if dir.join(".git").exists()
            && let (Some(parent), Some(name)) = (dir.parent(), dir.file_name())
        {
            let side = parent.join(format!("{}-ops", name.to_string_lossy()));
            if is_instance(&side) {
                return Some((side, dir.to_path_buf()));
            }
        }
        let ops = dir.join("ops");
        if ops.join("tools/ops.js").is_file() && ops.join("planning").is_dir() {
            return Some((ops, dir.to_path_buf()));
        }
        if dir.join("tools/ops.js").is_file() && dir.join("planning/FLOW.md").is_file() {
            // El propio repo ops (sidecar al lado de los repos) o el modo embebido.
            return Some((dir.to_path_buf(), dir.to_path_buf()));
        }
    }
    None
}

/// Carpeta de un panel → (raíz de la instancia, raíz del repo), o `None` si no hay cauce.
type RootCache = HashMap<PathBuf, Option<(PathBuf, PathBuf)>>;

/// Lector en segundo plano: el monitor le pide carpetas y lee el último resultado sin esperar.
#[derive(Clone)]
pub struct Watcher {
    wanted: Arc<Mutex<HashSet<PathBuf>>>,
    results: Arc<Mutex<HashMap<PathBuf, CauceInfo>>>,
    roots: Arc<Mutex<RootCache>>,
}

impl Watcher {
    pub fn spawn(interval: Duration) -> Self {
        let w = Watcher { wanted: Arc::default(), results: Arc::default(), roots: Arc::default() };
        let worker = w.clone();
        std::thread::Builder::new()
            .name("nictalope-cauce".into())
            .spawn(move || {
                let mut last: HashMap<PathBuf, Instant> = HashMap::new();
                loop {
                    let wanted: Vec<PathBuf> = worker.wanted.lock().map(|s| s.iter().cloned().collect()).unwrap_or_default();
                    for root in wanted {
                        if last.get(&root).is_some_and(|t| t.elapsed() < interval) {
                            continue;
                        }
                        last.insert(root.clone(), Instant::now());
                        let repo = worker
                            .roots
                            .lock()
                            .ok()
                            .and_then(|r| r.values().flatten().find(|(o, _)| *o == root).map(|(_, rp)| rp.clone()));
                        let info = read(&root, repo.unwrap_or_else(|| root.clone()));
                        if let Ok(mut res) = worker.results.lock() {
                            res.insert(root, info);
                        }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            })
            .ok();
        w
    }

    /// Estado de la instancia que contiene `cwd`, si hay una (la primera lectura llega a los pocos segundos).
    pub fn info_for(&self, cwd: &Path) -> Option<CauceInfo> {
        let found = {
            let mut roots = self.roots.lock().ok()?;
            roots.entry(cwd.to_path_buf()).or_insert_with(|| find_root(cwd)).clone()
        };
        let (root, repo) = found?;
        if let Ok(mut w) = self.wanted.lock() {
            w.insert(root.clone());
        }
        let cached = self.results.lock().ok()?.get(&root).cloned();
        Some(cached.unwrap_or(CauceInfo { root, repo, ..Default::default() }))
    }
}

fn read(root: &Path, repo: PathBuf) -> CauceInfo {
    let mut info = CauceInfo { root: root.to_path_buf(), repo, ..Default::default() };
    let Some(node) = crate::platform::node() else {
        info.error = Some("cauce necesita Node.js y no lo encontré".into());
        return info;
    };
    let run = |cmd: &str| -> Result<serde_json::Value, String> {
        let out = run_with_timeout(
            Command::new(&node)
                .arg(root.join("tools/ops.js"))
                .arg(cmd)
                .arg(root.join("planning"))
                .arg("--json")
                .current_dir(root),
            Duration::from_secs(8),
        )?;
        // Sin datos algunos comandos imprimen un aviso en texto en vez de JSON: cuenta como vacío.
        Ok(serde_json::from_str(out.trim()).unwrap_or(serde_json::Value::Null))
    };
    match run("runners") {
        Ok(v) => {
            info.claims = v
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| Some((c["runner"].as_str()?.to_string(), c["task"].as_str()?.to_string())))
                .collect();
        }
        Err(e) => {
            info.error = Some(e);
            return info;
        }
    }
    if let Ok(v) = run("human") {
        info.human_pending = v
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| !r["state"].as_str().unwrap_or("").to_lowercase().contains("resuel"))
            .count();
    }
    if let Ok(v) = run("inbox") {
        info.inbox = v.as_object().into_iter().flatten().filter_map(|(_, s)| s.as_array()).map(Vec::len).sum();
    }
    if let Ok(v) = run("tree") {
        info.queued = queued_tasks(&v);
    }
    if let Ok(v) = run("recurring") {
        info.recurring_due = v.as_array().into_iter().flatten().filter(|r| r["overdue"].as_bool() == Some(true)).count();
    }
    info
}

/// Tareas del backlog sin dueño, en el orden del backlog (de la salida de `tree --json`).
fn queued_tasks(tree: &serde_json::Value) -> Vec<String> {
    let claimed: HashSet<&str> = tree["claims"].as_array().into_iter().flatten().filter_map(|c| c["slug"].as_str()).collect();
    tree["backlog"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["tasks"].as_array().into_iter().flatten())
        .filter_map(|t| t["slug"].as_str())
        .filter(|s| !claimed.contains(s))
        .map(str::to_string)
        .collect()
}

/// Qué hacer con una tarea (siempre después de que la persona confirma).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Claim,
    Release,
    /// Crea (o reutiliza) el worktree de la tarea y devuelve su carpeta.
    Worktree,
}

/// Nombre de runner de cauce para el agente de un panel (agy se llama antigravity en cauce).
pub fn runner_for(agent: Option<&str>) -> String {
    match agent {
        Some("agy") => "antigravity".into(),
        Some(a) => a.to_string(),
        None => "nictalope".into(),
    }
}

/// Corre la acción en la instancia. Devuelve el mensaje de cauce o, para `Worktree`, la carpeta.
pub fn act(root: &Path, op: Op, task: &str, runner: &str) -> Result<String, String> {
    let node = crate::platform::node().ok_or("cauce necesita Node.js y no lo encontré")?;
    let verb = match op {
        Op::Claim => "claim",
        Op::Release => "release",
        Op::Worktree => "worktree",
    };
    let mut cmd = Command::new(&node);
    cmd.arg(root.join("tools/ops.js")).arg(verb).arg(root.join("planning")).arg(task).current_dir(root);
    cmd.env("CAUCE_RUNNER", runner);
    if op == Op::Worktree {
        cmd.arg("--json");
    }
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        let msg = if stderr.is_empty() { stdout } else { stderr };
        return Err(msg.lines().last().unwrap_or("cauce falló").to_string());
    }
    if op == Op::Worktree {
        let v: serde_json::Value = serde_json::from_str(&stdout).map_err(|e| e.to_string())?;
        return v["work"]
            .as_str()
            .or(v["path"].as_str())
            .map(str::to_string)
            .ok_or_else(|| "cauce no devolvió la carpeta".into());
    }
    Ok(stdout.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string())
}

fn run_with_timeout(cmd: &mut Command, limit: Duration) -> Result<String, String> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > limit => {
                let _ = child.kill();
                return Err("cauce tardó demasiado en responder".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_sidecar_and_embedded_instances() {
        let base = std::env::temp_dir().join(format!("nictalope-cauce-{}", std::process::id()));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("ops/tools")).unwrap();
        std::fs::create_dir_all(repo.join("ops/planning")).unwrap();
        std::fs::create_dir_all(repo.join("apps/api")).unwrap();
        std::fs::write(repo.join("ops/tools/ops.js"), "").unwrap();
        let (root, at) = find_root(&repo.join("apps/api")).unwrap();
        assert_eq!(root, repo.join("ops"));
        assert_eq!(at, repo);

        let emb = base.join("emb");
        std::fs::create_dir_all(emb.join("tools")).unwrap();
        std::fs::create_dir_all(emb.join("planning")).unwrap();
        std::fs::write(emb.join("tools/ops.js"), "").unwrap();
        std::fs::write(emb.join("planning/FLOW.md"), "").unwrap();
        assert_eq!(find_root(&emb).unwrap().0, emb);
        assert!(find_root(&base).is_none());

        // Sidecar privado al lado del repo: <repo>-ops.
        let pub_repo = base.join("terminal");
        std::fs::create_dir_all(pub_repo.join(".git")).unwrap();
        std::fs::create_dir_all(pub_repo.join("src")).unwrap();
        std::fs::create_dir_all(base.join("terminal-ops/tools")).unwrap();
        std::fs::create_dir_all(base.join("terminal-ops/planning")).unwrap();
        std::fs::write(base.join("terminal-ops/tools/ops.js"), "").unwrap();
        let (root, at) = find_root(&pub_repo.join("src")).unwrap();
        assert_eq!(root, base.join("terminal-ops"));
        assert_eq!(at, pub_repo);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn lists_unclaimed_tasks_in_order() {
        let tree = serde_json::json!({
            "backlog": [
                {"slug": "a", "tasks": [{"slug": "t1"}, {"slug": "t2"}]},
                {"slug": "b", "tasks": [{"slug": "t3"}]}
            ],
            "claims": [{"slug": "t2", "owner": "x"}]
        });
        assert_eq!(queued_tasks(&tree), vec!["t1".to_string(), "t3".into()]);
        assert_eq!(runner_for(Some("agy")), "antigravity");
        assert_eq!(runner_for(None), "nictalope");
    }

    /// Contra una copia de una instancia real: `NICTALOPE_CAUCE_TEST=<carpeta> cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn claims_and_releases_on_a_real_instance() {
        let Some(root) = std::env::var_os("NICTALOPE_CAUCE_TEST").map(PathBuf::from) else { return };
        let task = std::env::var("NICTALOPE_CAUCE_TASK").unwrap_or_else(|_| "n-agentes-worktrees".into());
        act(&root, Op::Claim, &task, "prueba").unwrap();
        let again = act(&root, Op::Claim, &task, "otro");
        assert!(again.is_err(), "otro runner no debería poder tomarla: {again:?}");
        act(&root, Op::Release, &task, "prueba").unwrap();
    }

    #[test]
    fn maps_agy_to_antigravity() {
        let info = CauceInfo { claims: vec![("antigravity".into(), "007-login".into())], ..Default::default() };
        assert_eq!(info.task_for("agy"), Some("007-login"));
        assert_eq!(info.task_for("claude"), None);
    }
}
