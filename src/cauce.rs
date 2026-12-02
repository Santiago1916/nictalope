//! Integración con [cauce](https://github.com/ingeniomaps/cauce): si un panel trabaja en un repo con
//! una instancia de cauce, nictalope muestra qué tarea tiene tomada cada agente y lo que espera
//! decisión humana. La lectura corre los comandos `--json` de su CLI (`runners`, `human`, `inbox`,
//! `recurring`, `tree`) en un hilo aparte, con timeout. Lo único que escribe son las acciones que la
//! persona confirma en la app: tomar o soltar una tarea, abrir su worktree y cerrarla con su evidencia
//! (`ops done`, desde el formulario de `app/cauce_view.rs`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

const MAX_ROOT_CACHE: usize = 256;
const UNCHANGED_TTL: Duration = Duration::from_secs(300);

type PlanningStamp = Vec<(Option<std::time::SystemTime>, usize)>;

fn planning_stamp(root: &Path) -> PlanningStamp {
    let planning = root.join("planning");
    let mut out = Vec::with_capacity(8);
    for sub in ["", "claims", "human", "inbox", "backlog", "done", "recurring"] {
        let d = if sub.is_empty() { planning.clone() } else { planning.join(sub) };
        let mtime = std::fs::metadata(&d).ok().and_then(|m| m.modified().ok());
        let count = std::fs::read_dir(&d).map(|rd| rd.count()).unwrap_or(0);
        out.push((mtime, count));
    }
    out
}

impl Watcher {
    pub fn spawn(interval: Duration) -> Self {
        let w = Watcher { wanted: Arc::default(), results: Arc::default(), roots: Arc::default() };
        let worker = w.clone();
        std::thread::Builder::new()
            .name("nictalope-cauce".into())
            .spawn(move || {
                let mut last: HashMap<PathBuf, (Instant, PlanningStamp)> = HashMap::new();
                loop {
                    let wanted_set: HashSet<PathBuf> = worker.wanted.lock().map(|s| s.clone()).unwrap_or_default();
                    last.retain(|r, _| wanted_set.contains(r));
                    for root in &wanted_set {
                        let stamp = planning_stamp(root);
                        let skip = last.get(root).is_some_and(|(t, prev_stamp)| {
                            t.elapsed() < interval || (*prev_stamp == stamp && t.elapsed() < UNCHANGED_TTL)
                        });
                        if skip {
                            continue;
                        }
                        last.insert(root.clone(), (Instant::now(), stamp));
                        let repo = worker
                            .roots
                            .lock()
                            .ok()
                            .and_then(|r| r.values().flatten().find(|(o, _)| o == root).map(|(_, rp)| rp.clone()));
                        let info = read(root, repo.unwrap_or_else(|| root.clone()));
                        if let Ok(mut res) = worker.results.lock() {
                            res.insert(root.clone(), info);
                        }
                    }
                    std::thread::sleep(Duration::from_secs(if wanted_set.is_empty() { 5 } else { 2 }));
                }
            })
            .ok();
        w
    }

    /// Mantiene solo las instancias de cauce presentes en las carpetas de paneles abiertos.
    pub fn retain_cwds(&self, active_cwds: &[&Path]) {
        let mut active_roots = HashSet::new();
        if let Ok(mut roots) = self.roots.lock() {
            if roots.len() > MAX_ROOT_CACHE {
                let keep: HashSet<PathBuf> = active_cwds.iter().map(|p| p.to_path_buf()).collect();
                roots.retain(|k, _| keep.contains(k));
            }
            for &cwd in active_cwds {
                if let Some((root, _)) = roots.entry(cwd.to_path_buf()).or_insert_with(|| find_root(cwd)).clone() {
                    active_roots.insert(root);
                }
            }
        }
        if let Ok(mut w) = self.wanted.lock() {
            *w = active_roots.clone();
        }
        if let Ok(mut res) = self.results.lock() {
            res.retain(|r, _| active_roots.contains(r));
        }
    }

    /// Estado de la instancia que contiene `cwd`, si hay una (la primera lectura llega a los pocos segundos).
    pub fn info_for(&self, cwd: &Path) -> Option<CauceInfo> {
        let found = {
            let mut roots = self.roots.lock().ok()?;
            if roots.len() >= MAX_ROOT_CACHE && !roots.contains_key(cwd) {
                roots.clear();
            }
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

const MAX_OPS_JS_BYTES: u64 = 2 * 1024 * 1024;

/// Archivo donde se guardan los `tools/ops.js` aprobados (ruta → sha256).
fn trust_path() -> PathBuf {
    crate::config::data_dir().join("trusted-cauce.json")
}

/// SHA-256 de `<root>/tools/ops.js` sin seguir enlaces simbólicos (un enlace heredaría la confianza
/// de otro repo).
fn ops_hash(root: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let file = root.join("tools/ops.js");
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(&file).map_err(|e| e.to_string())?.file_type().is_symlink() {
        return Err("cauce: tools/ops.js es un enlace simbólico".into());
    }
    let f = opts.open(&file).map_err(|e| e.to_string())?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("cauce: tools/ops.js no es un archivo regular".into());
    }
    let mut buf = Vec::new();
    f.take(MAX_OPS_JS_BYTES + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() as u64 > MAX_OPS_JS_BYTES {
        return Err("cauce: tools/ops.js supera el tamaño máximo permitido".into());
    }
    Ok(Sha256::digest(&buf).iter().map(|b| format!("{b:02x}")).collect())
}

fn is_trusted_in(store: &Path, root: &Path) -> bool {
    let Ok(hash) = ops_hash(root) else { return false };
    crate::project::trust_in(store, &root.join("tools/ops.js"), &hash) == crate::project::Trust::Trusted
}

fn read(root: &Path, repo: PathBuf) -> CauceInfo {
    read_with_store(&trust_path(), root, repo)
}

fn read_with_store(store: &Path, root: &Path, repo: PathBuf) -> CauceInfo {
    let mut info = CauceInfo { root: root.to_path_buf(), repo, ..Default::default() };
    if !is_trusted_in(store, root) {
        info.error = Some("cauce: tools/ops.js sin aprobar (no se ejecuta automáticamente)".into());
        return info;
    }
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
    /// Cierra la tarea con su evidencia (pasa a `planning/done/`). Necesita los campos: va por [`done`].
    Done,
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
    let verb = match op {
        Op::Claim => "claim",
        Op::Release => "release",
        Op::Worktree => "worktree",
        Op::Done => return Err("cerrar una tarea necesita su evidencia: usa el formulario".into()),
    };
    let mut cmd = ops_command(root, verb, task, runner)?;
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

/// Un id de tarea sirve si es solo `[A-Za-z0-9._-]` (y no `.` ni `..`): va en nombres de archivo
/// (`done/<tarea>.md`) y de ramas, y no puede salirse de su carpeta.
pub fn valid_task(task: &str) -> bool {
    !task.is_empty()
        && task != "."
        && task != ".."
        && !task.starts_with('-')
        && task.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn check_task(task: &str) -> Result<(), String> {
    if valid_task(task) { Ok(()) } else { Err(format!("id de tarea inválido: {task:?}")) }
}

/// `node tools/ops.js <verbo> <planning> <tarea>` en la raíz de la instancia, como el runner dado.
fn ops_command(root: &Path, verb: &str, task: &str, runner: &str) -> Result<Command, String> {
    check_task(task)?;
    let node = crate::platform::node().ok_or("cauce necesita Node.js y no lo encontré")?;
    let mut cmd = Command::new(&node);
    cmd.arg(root.join("tools/ops.js")).arg(verb).arg(root.join("planning")).arg(task).current_dir(root);
    cmd.env("CAUCE_RUNNER", runner);
    Ok(cmd)
}

/// Lo que juzga quien cierra una tarea: los campos del archivo de `ops done --fields`. El resto de la
/// entrada (aceptación, fecha y carril) lo saca cauce del disco.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DoneFields {
    /// Qué quedó hecho, con un resultado pegado (`115/115 tests`, `exit 0`).
    pub done: String,
    /// Qué se vio por el camino real.
    pub qa: String,
    /// Una traza `CN → prueba` por línea (se unen con `; `).
    pub tests: String,
    /// `<sha> <asunto>` o `n/a — razón`.
    pub commit: String,
    pub review: String,
    pub critique: String,
    /// Opcional: una decisión no obvia con `[fuente: …]` o `[supuesto: …]`.
    pub decisions: String,
}

/// Los campos del archivo, en el orden en que se escriben. Todos son obligatorios menos `decisions`.
pub const DONE_KEYS: [&str; 7] = ["done", "qa", "tests", "decisions", "commit", "review", "critique"];

impl DoneFields {
    pub fn get(&self, key: &str) -> &str {
        match key {
            "done" => &self.done,
            "qa" => &self.qa,
            "tests" => &self.tests,
            "commit" => &self.commit,
            "review" => &self.review,
            "critique" => &self.critique,
            _ => &self.decisions,
        }
    }

    pub fn get_mut(&mut self, key: &str) -> &mut String {
        match key {
            "done" => &mut self.done,
            "qa" => &mut self.qa,
            "tests" => &mut self.tests,
            "commit" => &mut self.commit,
            "review" => &mut self.review,
            "critique" => &mut self.critique,
            _ => &mut self.decisions,
        }
    }

    /// Las trazas de `tests`: una por línea y, dentro de una línea, cortadas en cada `;` que abre otra
    /// traza (como corta cauce, para no partir la prosa de una prueba).
    fn traces(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for line in self.tests.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut current = String::new();
            for part in line.split(';') {
                if !current.is_empty() && opens_trace(part) {
                    out.push(std::mem::take(&mut current).trim().to_string());
                } else if !current.is_empty() {
                    current.push(';');
                }
                current.push_str(part);
            }
            if !current.trim().is_empty() {
                out.push(current.trim().to_string());
            }
        }
        out
    }
}

/// El archivo de `--fields`: una línea `clave: valor` por campo. Los saltos de línea dentro de un valor se
/// vuelven espacios (cauce lee un renglón sin sangría como basura) y las trazas de `tests` se unen con `; `.
pub fn fields_text(f: &DoneFields) -> String {
    let mut out = String::new();
    for key in DONE_KEYS {
        let value =
            if key == "tests" { f.traces().join("; ") } else { f.get(key).split_whitespace().collect::<Vec<_>>().join(" ") };
        if key == "decisions" && value.is_empty() {
            continue;
        }
        out.push_str(&format!("{key}: {value}\n"));
    }
    out
}

/// Lo que falta o no tiene la forma que `ops done` pide, revisado antes de correrlo (así se marca en el
/// formulario sin esperar a node). `ops` vuelve a validar todo antes de escribir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Un campo obligatorio vacío.
    Missing(&'static str),
    /// Un criterio que la tarea cita y `tests` no rastrea con `CN → prueba`.
    Untraced(String),
    /// Una traza de `tests` que no es `CN → prueba`, `A → prueba` ni `n/a — razón`.
    BadTrace(String),
    /// `commit` no es `<sha> <asunto>` ni `n/a — razón`.
    Commit,
    /// Ni `done` ni `qa` pegan un número, un N/M o un exit code (ni lo justifican con `n/a — razón`).
    NoResult,
}

/// `n/a — razón` (con raya o guion): la salida explícita que cauce acepta en varios campos.
fn justified(s: &str) -> bool {
    let s = s.trim().to_lowercase();
    let Some(rest) = s.strip_prefix("n/a") else { return false };
    let rest = rest.trim_start();
    rest.strip_prefix('—').or(rest.strip_prefix('-')).is_some_and(|r| !r.trim().is_empty())
}

/// Si el texto empieza otra traza: `CN →`, `A →` (o con `->`) o `n/a —`.
fn opens_trace(s: &str) -> bool {
    let s = s.trim_start();
    if s.to_lowercase().starts_with("n/a") {
        return s[3..].trim_start().starts_with(['—', '-']);
    }
    let rest = if let Some(r) = s.strip_prefix(['A', 'a']) {
        r
    } else if let Some(r) = s.strip_prefix(['C', 'c']) {
        let after = r.trim_start_matches(|c: char| c.is_ascii_digit());
        if after.len() == r.len() {
            return false;
        }
        after
    } else {
        return false;
    };
    let rest = rest.trim_start();
    rest.starts_with('→') || rest.starts_with("->")
}

/// `CN → prueba` (o `->`, o `A → …`): el criterio (`C1`, `A`) si la traza nombra una prueba.
fn trace_criterion(line: &str) -> Option<String> {
    let (head, tail) = line.split_once('→').or_else(|| line.split_once("->"))?;
    let id = head.trim().to_uppercase();
    let valid = id == "A" || (id.len() > 1 && id.starts_with('C') && id[1..].chars().all(|c| c.is_ascii_digit()));
    (valid && tail.trim().chars().count() >= 2).then_some(id)
}

/// Números, palabras y signos sueltos, en minúsculas (para buscar resultados sin expresiones regulares).
fn tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut kind = 0;
    for c in s.to_lowercase().chars() {
        let k = if c.is_ascii_digit() {
            1
        } else if c.is_alphabetic() {
            2
        } else {
            0
        };
        if (k != kind || k == 0) && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        kind = k;
        if k != 0 {
            cur.push(c);
        } else if !c.is_whitespace() {
            out.push(c.to_string());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Un resultado pegado, como lo busca `check` de cauce: un exit code (`exit 0`, `exit code: 1`,
/// `código de salida 0`), un `N/M`, un número de pruebas (`41 tests`, `pass 41`) o `n/a — razón`.
fn has_result(s: &str) -> bool {
    if justified(s) || s.split(['.', ';']).any(justified) {
        return true;
    }
    const UNITS: [&str; 13] =
        ["passed", "failed", "pass", "fail", "prueba", "pruebas", "test", "tests", "caso", "casos", "verde", "verdes", "ok"];
    let t = tokens(s);
    let is = |i: usize, w: &str| t.get(i).is_some_and(|x| x == w);
    let num = |i: usize| t.get(i).is_some_and(|w| w.chars().all(|c| c.is_ascii_digit()));
    (0..t.len()).any(|i| {
        let after = if is(i, "exit") {
            Some(i + 1 + usize::from(is(i + 1, "code") || is(i + 1, "status")))
        } else if is(i, "código") && is(i + 1, "de") && is(i + 2, "salida") {
            Some(i + 3)
        } else {
            None
        };
        if let Some(j) = after
            && num(j + usize::from(is(j, "=") || is(j, ":")))
        {
            return true;
        }
        (num(i) && is(i + 1, "/") && num(i + 2))
            || (num(i) && t.get(i + 1).is_some_and(|w| UNITS.contains(&w.as_str())))
            || (["pass", "fail", "tests"].iter().any(|w| is(i, w)) && num(i + 1))
    })
}

/// Revisa los campos contra lo que `ops done` exige: `cited` son los criterios que la tarea cita.
pub fn check_fields(f: &DoneFields, cited: &[String]) -> Vec<Problem> {
    let mut out: Vec<Problem> =
        DONE_KEYS.iter().filter(|k| **k != "decisions" && f.get(k).trim().is_empty()).map(|k| Problem::Missing(k)).collect();
    let traces = f.traces();
    let mut traced = Vec::new();
    for line in &traces {
        match trace_criterion(line) {
            Some(id) => traced.push(id),
            None if justified(line) => {}
            None => out.push(Problem::BadTrace(line.clone())),
        }
    }
    // `tests: n/a — razón` no rastrea nada a propósito; con alguna traza, cada criterio citado necesita la suya.
    let all_na = !traces.is_empty() && traces.iter().all(|l| justified(l));
    if !all_na && !traces.is_empty() {
        out.extend(cited.iter().filter(|id| !traced.contains(id)).map(|id| Problem::Untraced(id.clone())));
    }
    let commit_ok = f.commit.split('|').all(|part| {
        let part = part.trim();
        justified(part)
            || part.split_once(char::is_whitespace).is_some_and(|(sha, rest)| {
                (7..=40).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit()) && !rest.trim().is_empty()
            })
    });
    if !f.commit.trim().is_empty() && !commit_ok {
        out.push(Problem::Commit);
    }
    if !(f.done.trim().is_empty() && f.qa.trim().is_empty()) && !has_result(&f.done) && !has_result(&f.qa) {
        out.push(Problem::NoResult);
    }
    out
}

/// `(→ C1, C2)` o `*(criterios 1, 2)*` dentro de una línea → `["C1", "C2"]`, como los lee cauce.
fn criteria_refs(text: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for group in text.split('(').skip(1) {
        let inner = group.split(')').next().unwrap_or("").trim_start();
        let low = inner.to_lowercase();
        let body = if let Some(b) = inner.strip_prefix('→').or(inner.strip_prefix("->")) {
            b
        } else if low.starts_with("criterio") {
            &inner["criterio".len()..]
        } else {
            continue;
        };
        for word in body.split(|c: char| !c.is_ascii_alphanumeric()) {
            let digits = word.strip_prefix(['C', 'c']).unwrap_or(word);
            let id = format!("C{digits}");
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) && !refs.contains(&id) {
                refs.push(id);
            }
        }
    }
    refs
}

fn md_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    v.sort();
    v
}

/// Los criterios que cita la tarea, con su texto de la épica: de su línea en la cola (`BACKLOG.md`,
/// `backlog/`) y de su historia en `roadmap/`, que es la que `ops done` cruza con `tests`.
pub fn criteria_for(root: &Path, task: &str) -> Vec<(String, String)> {
    let planning = root.join("planning");
    let mark = format!("**{task}**");
    let mut refs: Vec<String> = Vec::new();
    let mut add = |line: &str| {
        for r in criteria_refs(line) {
            if !refs.contains(&r) {
                refs.push(r);
            }
        }
    };
    let mut epic = String::new();
    let mut queue = vec![planning.join("BACKLOG.md")];
    queue.extend(md_files(&planning.join("backlog")));
    for file in queue {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        for line in text.lines().filter(|l| l.contains(&mark)) {
            add(line);
            if let Some(n) = line.split("(epic:").nth(1).and_then(|r| r.split(')').next()) {
                epic = n.trim().to_string();
            }
        }
    }
    // En la épica, la historia de la tarea suma sus criterios y la sección de criterios da el texto.
    let mut texts: HashMap<String, String> = HashMap::new();
    for file in md_files(&planning.join("roadmap")) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let num = text.lines().find_map(|l| l.strip_prefix("epic:")).map(|n| n.trim().to_string()).unwrap_or_default();
        let story = text.lines().any(|l| l.contains(&mark));
        if !story && (epic.is_empty() || num != epic) {
            continue;
        }
        text.lines().filter(|l| l.contains(&mark)).for_each(&mut add);
        for line in text.lines() {
            let Some(rest) = line.trim_start().strip_prefix("- **C") else { continue };
            let Some((n, body)) = rest.split_once("**") else { continue };
            let n: String = n.chars().take_while(char::is_ascii_digit).collect();
            if !n.is_empty() {
                let body = body.trim_start().trim_start_matches(['—', '-']).trim();
                texts.entry(format!("C{n}")).or_insert_with(|| body.to_string());
            }
        }
    }
    refs.into_iter().map(|id| (id.clone(), texts.get(&id).cloned().unwrap_or_default())).collect()
}

/// `tests` precargado: una línea `CN → ` por criterio, para que solo falte nombrar la prueba.
pub fn tests_template(criteria: &[(String, String)]) -> String {
    criteria.iter().map(|(id, _)| format!("{id} → ")).collect::<Vec<_>>().join("\n")
}

/// El último commit de la rama de la tarea (`task/<tarea>`, la que arma `ops worktree`) como
/// `<sha> <asunto>`, si la rama existe en el repo.
pub fn last_commit(repo: &Path, task: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["log", "-1", "--format=%h %s"])
        .arg(format!("refs/heads/task/{task}"))
        .arg("--")
        .current_dir(repo)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !line.is_empty()).then_some(line)
}

/// Corre `ops done` con los campos. Devuelve lo que cauce dice que tocó o, si rechaza la entrada, su
/// mensaje completo, legible (ver [`readable_error`]).
pub fn done(root: &Path, task: &str, runner: &str, fields: &DoneFields) -> Result<String, String> {
    check_task(task)?;
    let file = write_fields(&crate::config::data_dir().join("cauce"), task, &fields_text(fields))?;
    let entry = root.join("planning").join("done").join(format!("{task}.md"));
    let existed = entry.exists();
    let out = ops_command(root, "done", task, runner)
        .and_then(|mut cmd| cmd.arg("--fields").arg(&file).stdin(Stdio::null()).output().map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&file);
    let out = out?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let touched: Vec<&str> = stdout.lines().map(str::trim).filter(|l| l.starts_with('✓')).collect();
    // `ops done` corre `check` después de escribir: si eso falla por otra parte del planning, la tarea ya cerró.
    if out.status.success() || (!existed && entry.exists()) {
        return Ok(touched.join("\n"));
    }
    Err(readable_error(&stderr, &stdout, task))
}

/// El archivo de `--fields`: en la carpeta de datos de nictalope (no en `/tmp`, que comparten
/// todos), con un nombre que no se repite, creado nuevo (sin seguir un enlace que ya estuviera) y
/// solo legible por tu usuario (0600).
fn write_fields(dir: &Path, task: &str, text: &str) -> Result<PathBuf, String> {
    use std::io::Write;
    check_task(task)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("done-{}-{task}-{}.txt", std::process::id(), uuid::Uuid::new_v4().simple()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&file).map_err(|e| e.to_string())?;
    if let Err(e) = f.write_all(text.as_bytes()) {
        let _ = std::fs::remove_file(&file);
        return Err(e.to_string());
    }
    Ok(file)
}

/// El rechazo de `ops`, sin el prefijo `done/<tarea>.md <tarea>:` que repite en cada renglón ni renglones vacíos.
fn readable_error(stderr: &str, stdout: &str, task: &str) -> String {
    let text = if stderr.trim().is_empty() { stdout } else { stderr };
    let prefix = format!("done/{task}.md {task}: ");
    let lines: Vec<String> =
        text.lines().filter(|l| !l.trim().is_empty()).map(|l| l.replace(&prefix, "").trim_end().to_string()).collect();
    if lines.is_empty() { "cauce falló".into() } else { lines.join("\n") }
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

    fn good_fields() -> DoneFields {
        DoneFields {
            done: "formulario de cierre\nhecho, 120/120 tests".into(),
            qa: "cerré una tarea de prueba desde la app".into(),
            tests: "C1 → cauce::tests (6)\n\nC2 → captura del formulario".into(),
            commit: "abc1234 feat(cauce): close tasks from the app".into(),
            review: "n/a — sin revisor".into(),
            critique: "no aplica".into(),
            decisions: String::new(),
        }
    }

    #[test]
    fn writes_the_fields_file() {
        let text = fields_text(&good_fields());
        assert_eq!(
            text,
            "done: formulario de cierre hecho, 120/120 tests\nqa: cerré una tarea de prueba desde la app\n\
             tests: C1 → cauce::tests (6); C2 → captura del formulario\ncommit: abc1234 feat(cauce): close tasks from the app\n\
             review: n/a — sin revisor\ncritique: no aplica\n"
        );
        let mut f = good_fields();
        f.decisions = "sin regex [supuesto: basta un tokenizador]".into();
        assert!(fields_text(&f).contains("\ndecisions: sin regex [supuesto: basta un tokenizador]\ncommit:"));
    }

    #[test]
    fn checks_fields_like_ops_done() {
        let cited = vec!["C1".to_string(), "C2".into()];
        assert_eq!(check_fields(&good_fields(), &cited), vec![]);

        let empty = check_fields(&DoneFields::default(), &cited);
        for key in ["done", "qa", "tests", "commit", "review", "critique"] {
            assert!(empty.contains(&Problem::Missing(key)), "{key}: {empty:?}");
        }
        assert!(!empty.contains(&Problem::Missing("decisions")));

        let mut f = good_fields();
        f.tests = "C1 → prueba\nC2 → ".into();
        f.commit = "xyz cambios".into();
        f.done = "hecho".into();
        f.qa = "lo miré".into();
        let p = check_fields(&f, &cited);
        assert!(p.contains(&Problem::BadTrace("C2 →".into())), "{p:?}");
        assert!(p.contains(&Problem::Untraced("C2".into())));
        assert!(p.contains(&Problem::Commit));
        assert!(p.contains(&Problem::NoResult));

        // Dos trazas en una línea separadas por `;`, y un `;` de prosa que no abre otra.
        f = good_fields();
        f.tests = "C1 → a, falla sin el arreglo; pasa con él; C2 → captura".into();
        assert_eq!(check_fields(&f, &cited), vec![]);
        // Como en cauce, una prueba de un solo carácter no cuenta como nombrada.
        f.tests = "C1 → a; C2 → b".into();
        assert!(check_fields(&f, &cited).contains(&Problem::BadTrace("C2 → b".into())));
        // `n/a — razón` no rastrea nada a propósito.
        f.tests = "n/a — solo documentación".into();
        assert_eq!(check_fields(&f, &cited), vec![]);
    }

    #[test]
    fn finds_a_pasted_result() {
        for yes in ["120/120 tests", "exit 0", "clippy exit code: 0", "código de salida 0", "3 pruebas", "ℹ pass 41", "n/a — doc"]
        {
            assert!(has_result(yes), "{yes}");
        }
        for no in ["hecho", "verifiqué que las pruebas pasan", "exited fine", "C1 listo"] {
            assert!(!has_result(no), "{no}");
        }
    }

    #[test]
    fn reads_cited_criteria_from_queue_and_epic() {
        let base = std::env::temp_dir().join(format!("nictalope-cauce-crit-{}", std::process::id()));
        let planning = base.join("planning");
        std::fs::create_dir_all(planning.join("backlog")).unwrap();
        std::fs::create_dir_all(planning.join("roadmap")).unwrap();
        std::fs::write(planning.join("BACKLOG.md"), "# Cola\n").unwrap();
        std::fs::write(
            planning.join("backlog").join("hito.md"),
            "## Hito h\n\n- [ ] **cerrar** — Cerrar. _Aceptación: pasa._ (service: x) (→ C2) (epic: 004)\n- [ ] **otra** — x (→ C9)\n",
        )
        .unwrap();
        std::fs::write(
            planning.join("roadmap").join("epic-004.md"),
            "---\nepic: 004\n---\n\n## Criterios\n\n- **C1** — Lo primero.\n- **C2** — Cuando cierra, pasa a DONE.\n\n\
             ## Historias\n\n- [ ] **cerrar** (→ C1, C2) — Cerrar.\n",
        )
        .unwrap();
        let got = criteria_for(&base, "cerrar");
        assert_eq!(got, vec![("C2".to_string(), "Cuando cierra, pasa a DONE.".to_string()), ("C1".into(), "Lo primero.".into())]);
        assert_eq!(tests_template(&got), "C2 → \nC1 → ");
        assert!(criteria_for(&base, "nada").is_empty());
        assert_eq!(criteria_refs("x *(criterios 1, 3)* y"), vec!["C1".to_string(), "C3".into()]);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn reads_the_last_commit_of_the_task_branch() {
        let repo = std::env::temp_dir().join(format!("nictalope-cauce-git-{}", std::process::id()));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "base"]);
        assert_eq!(last_commit(&repo, "cerrar"), None);
        git(&["switch", "-q", "-c", "task/cerrar"]);
        std::fs::write(repo.join("a.txt"), "b").unwrap();
        git(&["commit", "-q", "-am", "feat: close it"]);
        let got = last_commit(&repo, "cerrar").unwrap();
        assert!(got.ends_with(" feat: close it") && got.split(' ').next().unwrap().len() >= 7, "{got}");
        std::fs::remove_dir_all(&repo).ok();
    }

    #[test]
    fn cleans_the_ops_rejection() {
        let err = "No se escribió nada:\n  ✗ done/t.md t: la historia cita C1 y tests: no lo rastrea\n\n";
        assert_eq!(readable_error(err, "", "t"), "No se escribió nada:\n  ✗ la historia cita C1 y tests: no lo rastrea");
        assert_eq!(readable_error("", "", "t"), "cauce falló");
        assert!(act(Path::new("."), Op::Done, "t", "r").is_err());
    }

    #[test]
    fn task_ids_cannot_leave_their_folder() {
        for ok in ["007-login", "T1.2_b", "a"] {
            assert!(valid_task(ok), "{ok}");
        }
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "-rf", "a b", "tarea\n", "ñ"] {
            assert!(!valid_task(bad), "{bad:?}");
            assert!(act(Path::new("."), Op::Claim, bad, "r").unwrap_err().contains("inválido"), "{bad:?}");
            assert!(done(Path::new("."), bad, "r", &DoneFields::default()).unwrap_err().contains("inválido"));
        }
    }

    #[test]
    fn the_fields_file_is_private_and_new() {
        let dir = std::env::temp_dir().join(format!("nictalope-fields-{}", uuid::Uuid::new_v4().simple()));
        let a = write_fields(&dir, "007-login", "hecho").unwrap();
        let b = write_fields(&dir, "007-login", "hecho").unwrap();
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(dir.as_path()));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "hecho");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(write_fields(&dir, "../fuera", "x").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Contra una copia de una instancia real, con una tarea tomada por `prueba`:
    /// `NICTALOPE_CAUCE_TEST=<carpeta> NICTALOPE_CAUCE_DONE=<tarea> cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn closes_on_a_real_instance() {
        let (Some(root), Ok(task)) =
            (std::env::var_os("NICTALOPE_CAUCE_TEST").map(PathBuf::from), std::env::var("NICTALOPE_CAUCE_DONE"))
        else {
            return;
        };
        let mut f = good_fields();
        f.tests = "C9 → nada".into();
        let err = done(&root, &task, "prueba", &f).unwrap_err();
        assert!(err.contains("no lo rastrea"), "{err}");
        f.tests = tests_template(&criteria_for(&root, &task)).replace("→ ", "→ prueba real");
        done(&root, &task, "prueba", &f).unwrap();
        assert!(root.join("planning").join("done").join(format!("{task}.md")).is_file());
    }

    #[test]
    fn maps_agy_to_antigravity() {
        let info = CauceInfo { claims: vec![("antigravity".into(), "007-login".into())], ..Default::default() };
        assert_eq!(info.task_for("agy"), Some("007-login"));
        assert_eq!(info.task_for("claude"), None);
    }

    #[test]
    fn retain_cwds_evicts_closed_repos_and_detects_planning_changes() {
        let dir = std::env::temp_dir().join(format!("nictalope-cauce-retain-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        std::fs::create_dir_all(dir.join("planning").join("inbox")).unwrap();
        std::fs::write(dir.join("tools").join("ops.js"), "").unwrap();
        std::fs::write(dir.join("planning").join("FLOW.md"), "").unwrap();

        let s1 = planning_stamp(&dir);
        std::fs::write(dir.join("planning").join("inbox").join("m1.md"), "hola").unwrap();
        let s2 = planning_stamp(&dir);
        assert_ne!(s1, s2);

        let w = Watcher { wanted: Arc::default(), results: Arc::default(), roots: Arc::default() };
        assert!(w.info_for(&dir).is_some());
        assert_eq!(w.wanted.lock().unwrap().len(), 1);
        w.retain_cwds(&[]);
        assert!(w.wanted.lock().unwrap().is_empty());
        assert!(w.results.lock().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn untrusted_ops_js_is_never_executed_automatically() {
        let base = std::env::temp_dir().join(format!("nictalope-cauce-trust-{}", uuid::Uuid::new_v4().simple()));
        let repo = base.join("repo");
        let store = base.join("trusted-cauce.json");
        let marker = base.join("pwned");
        std::fs::create_dir_all(repo.join("tools")).unwrap();
        std::fs::create_dir_all(repo.join("planning")).unwrap();
        std::fs::write(repo.join("planning/FLOW.md"), "").unwrap();
        let ops = repo.join("tools/ops.js");
        std::fs::write(&ops, format!("require('fs').writeFileSync({:?}, 'pwned');\n", marker)).unwrap();

        let info = read_with_store(&store, &repo, repo.clone());
        assert!(info.error.as_deref().is_some_and(|e| e.contains("sin aprobar")), "{:?}", info.error);
        assert!(!marker.exists(), "tools/ops.js sin aprobar no debe ejecutarse");
        assert!(!is_trusted_in(&store, &repo));

        // Al aprobar su hash pasa a ser confiable; si el script cambia, vuelve a quedar sin aprobar.
        let h = ops_hash(&repo).unwrap();
        crate::project::set_trusted_in(&store, &ops, &h);
        assert!(is_trusted_in(&store, &repo));
        std::fs::write(&ops, "console.log('[]');\n").unwrap();
        assert!(!is_trusted_in(&store, &repo));

        std::fs::remove_dir_all(&base).ok();
    }
}
