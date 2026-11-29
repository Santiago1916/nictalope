//! Plugins declarativos: una carpeta con `plugin.toml` en `~/.config/nictalope/plugins/<nombre>/`.
//!
//! No hay motor de scripts: todo lo que hace un plugin lo hace con comandos externos.
//! - **Acciones** en la barra de búsqueda (⌘P) que abren un comando en una pestaña o un split.
//! - **Servidores MCP** que se suman a los de `mcp.toml` y se comparten con los agentes.
//! - **Prompts** (`prompts/*.md`) para la biblioteca del compositor.
//! - **Eventos**: un comando cuando un agente termina, edita un archivo o pide permiso (con el
//!   JSON del evento por la entrada estándar).
//! - **Segmentos de la barra de estado**: un comando que se corre cada N segundos.
//!
//! **Confianza:** un plugin nuevo o cambiado (cualquier archivo de su carpeta, salvo `.git`) no
//! hace nada hasta que lo apruebas. Las aprobaciones (nombre → sha256 de la carpeta) se guardan en
//! la carpeta de estado. El formato está documentado en `docs/PLUGINS.md`.

use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mcp::McpServer;

pub const MANIFEST: &str = "plugin.toml";
/// Eventos de plugins corriendo a la vez (lo demás se descarta: un agente que edita 200 archivos
/// no puede dejar 200 procesos colgados).
const MAX_EVENT_PROCS: usize = 8;
/// Largo máximo de un segmento de la barra de estado.
const SEGMENT_MAX: usize = 48;

// ------------------------------------------------------------------ manifiesto

#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub description: String,
    /// Carpeta de prompts dentro del plugin (por defecto `prompts`, si existe).
    pub prompts: Option<String>,
    pub actions: Vec<PluginAction>,
    pub mcp: Vec<McpEntry>,
    pub events: Vec<EventHook>,
    pub status: Vec<StatusSegment>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Open {
    /// Pestaña nueva.
    #[default]
    Tab,
    /// Split a la derecha del panel enfocado.
    Right,
    /// Split debajo del panel enfocado.
    Down,
}

#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct PluginAction {
    pub title: String,
    pub command: String,
    pub open: Open,
    /// Pide confirmación antes de correrlo.
    pub confirm: bool,
}

#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields, default)]
pub struct McpEntry {
    pub name: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub headers: std::collections::HashMap<String, String>,
    pub env: std::collections::HashMap<String, String>,
    /// A qué agentes se pasa (vacío = todos).
    pub agents: Vec<String>,
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum On {
    /// El agente terminó su turno (`Stop`).
    Stop,
    /// El agente editó un archivo (`PostToolUse` con `file_path`).
    FileEdit,
    /// El agente pide permiso (`PermissionRequest`).
    Permission,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct EventHook {
    pub on: On,
    pub command: String,
    #[serde(default = "default_event_timeout")]
    pub timeout_secs: u64,
    /// Solo para `file_edit`: extensiones que cuentan (vacío = todas).
    #[serde(default)]
    pub extensions: Vec<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct StatusSegment {
    pub command: String,
    #[serde(default = "default_interval")]
    pub interval_secs: u64,
    #[serde(default = "default_status_timeout")]
    pub timeout_secs: u64,
}

fn default_event_timeout() -> u64 {
    10
}
fn default_interval() -> u64 {
    30
}
fn default_status_timeout() -> u64 {
    5
}

/// Nombre válido: minúsculas, números, `-` y `_` (es también el nombre de la carpeta).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['-', '.'])
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Lee y valida un manifiesto. `folder`: nombre de la carpeta (tiene que coincidir con `name`).
pub fn parse(text: &str, folder: Option<&str>) -> Result<Manifest, String> {
    let m: Manifest = toml::from_str(text).map_err(|e| format!("{MANIFEST}: {}", e.to_string().trim_end()))?;
    if m.name.trim().is_empty() {
        return Err(format!("{MANIFEST}: falta `name`"));
    }
    if !valid_name(&m.name) {
        return Err(format!("{MANIFEST}: `name = \"{}\"` solo puede tener minúsculas, números, - y _", m.name));
    }
    if let Some(f) = folder
        && f != m.name
    {
        return Err(format!("{MANIFEST}: `name = \"{}\"` no coincide con la carpeta «{f}»", m.name));
    }
    for (i, a) in m.actions.iter().enumerate() {
        if a.title.trim().is_empty() {
            return Err(format!("{MANIFEST}: a la acción {} le falta `title`", i + 1));
        }
        if a.command.trim().is_empty() {
            return Err(format!("{MANIFEST}: a la acción «{}» le falta `command`", a.title));
        }
    }
    for (i, s) in m.mcp.iter().enumerate() {
        if s.name.trim().is_empty() {
            return Err(format!("{MANIFEST}: al servidor MCP {} le falta `name`", i + 1));
        }
        match (&s.command, &s.url) {
            (Some(c), None) if !c.trim().is_empty() => {}
            (None, Some(u)) if !u.trim().is_empty() => {}
            _ => return Err(format!("{MANIFEST}: el servidor MCP «{}» necesita `command` o `url` (uno de los dos)", s.name)),
        }
    }
    for (i, e) in m.events.iter().enumerate() {
        if e.command.trim().is_empty() {
            return Err(format!("{MANIFEST}: al evento {} le falta `command`", i + 1));
        }
        if !(1..=300).contains(&e.timeout_secs) {
            return Err(format!("{MANIFEST}: evento {}: `timeout_secs` va de 1 a 300", i + 1));
        }
    }
    for (i, s) in m.status.iter().enumerate() {
        if s.command.trim().is_empty() {
            return Err(format!("{MANIFEST}: al segmento de estado {} le falta `command`", i + 1));
        }
        if s.interval_secs < 2 {
            return Err(format!("{MANIFEST}: segmento de estado {}: `interval_secs` tiene que ser 2 o más", i + 1));
        }
        if !(1..=60).contains(&s.timeout_secs) {
            return Err(format!("{MANIFEST}: segmento de estado {}: `timeout_secs` va de 1 a 60", i + 1));
        }
    }
    if let Some(p) = &m.prompts {
        let p = Path::new(p);
        if p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err(format!("{MANIFEST}: `prompts` tiene que ser una carpeta dentro del plugin"));
        }
    }
    Ok(m)
}

/// Lo que un plugin puede correr, para mostrarlo antes de aprobarlo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Action,
    Mcp,
    Event(On),
    Status,
}

pub fn commands(m: &Manifest) -> Vec<(CommandKind, String, String)> {
    let mut out = Vec::new();
    for a in &m.actions {
        out.push((CommandKind::Action, a.title.clone(), a.command.clone()));
    }
    for s in &m.mcp {
        let cmd = match (&s.command, &s.url) {
            (Some(c), _) => std::iter::once(c.clone()).chain(s.args.iter().cloned()).collect::<Vec<_>>().join(" "),
            (None, Some(u)) => u.clone(),
            _ => String::new(),
        };
        out.push((CommandKind::Mcp, s.name.clone(), cmd));
    }
    for e in &m.events {
        out.push((CommandKind::Event(e.on), String::new(), e.command.clone()));
    }
    for s in &m.status {
        out.push((CommandKind::Status, format!("{} s", s.interval_secs), s.command.clone()));
    }
    out
}

/// Nombre del evento como se escribe en el manifiesto.
pub fn on_name(on: On) -> &'static str {
    match on {
        On::Stop => "stop",
        On::FileEdit => "file_edit",
        On::Permission => "permission",
    }
}

// ------------------------------------------------------------------ carpeta, hash y aprobación

pub fn dir() -> PathBuf {
    crate::config::config_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")).join("plugins")
}

fn approvals_path() -> PathBuf {
    crate::config::data_dir().join("plugins-approved.json")
}

/// Plugins aprobados: nombre → sha256 de su carpeta al aprobarlo.
#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
pub struct Approvals {
    pub approved: BTreeMap<String, String>,
}

pub fn load_approvals() -> Approvals {
    std::fs::read_to_string(approvals_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_approvals(a: &Approvals) {
    if let Ok(json) = serde_json::to_string_pretty(a) {
        crate::state::write_private(&approvals_path(), &json);
    }
}

pub fn approve(name: &str, hash: &str) {
    let mut a = load_approvals();
    a.approved.insert(name.to_string(), hash.to_string());
    save_approvals(&a);
}

pub fn revoke(name: &str) {
    let mut a = load_approvals();
    if a.approved.remove(name).is_some() {
        save_approvals(&a);
    }
}

/// sha256 de todo lo que hay en la carpeta (rutas y contenido), salvo `.git`. Cambiar el
/// manifiesto o un script que el manifiesto llama obliga a aprobarlo de nuevo.
pub fn hash_dir(root: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut files = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if e.file_name() == ".git" {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < 8 {
                    stack.push((path, depth + 1));
                }
            } else {
                files.push((path, ft.is_symlink()));
            }
        }
    }
    files.sort();
    let mut h = Sha256::new();
    for (path, link) in files.iter().take(5000) {
        let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        h.update(rel.as_bytes());
        h.update([0u8]);
        // Un enlace simbólico cuenta por su destino (no se sigue).
        let data = if *link {
            std::fs::read_link(path).map(|t| t.to_string_lossy().into_owned().into_bytes()).unwrap_or_default()
        } else {
            std::fs::read(path).unwrap_or_default()
        };
        h.update((data.len() as u64).to_le_bytes());
        h.update(&data);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Approved,
    /// Nunca se aprobó.
    New,
    /// Se aprobó, pero la carpeta cambió desde entonces.
    Changed,
}

#[derive(Debug, Clone)]
pub struct Plugin {
    /// Nombre de la carpeta.
    pub id: String,
    pub dir: PathBuf,
    pub manifest: Result<Manifest, String>,
    pub hash: String,
    pub trust: Trust,
}

impl Plugin {
    /// El manifiesto, solo si el plugin está aprobado y no tiene errores.
    pub fn active(&self) -> Option<&Manifest> {
        if self.trust == Trust::Approved { self.manifest.as_ref().ok() } else { None }
    }

    /// Esperando tu aprobación (nuevo o cambiado, y sin errores).
    pub fn pending(&self) -> bool {
        self.trust != Trust::Approved && self.manifest.is_ok()
    }

    pub fn prompts_dir(&self) -> Option<PathBuf> {
        let m = self.active()?;
        let d = self.dir.join(m.prompts.as_deref().unwrap_or("prompts"));
        d.is_dir().then_some(d)
    }

    /// Reemplaza `{plugin}` por la carpeta del plugin (entre comillas para el shell).
    pub fn expand(&self, command: &str) -> String {
        command.replace("{plugin}", &crate::mcp::shell_quote(&self.dir.to_string_lossy()))
    }
}

pub fn load_one(dir: &Path, approvals: &Approvals) -> Plugin {
    let id = dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let manifest = match std::fs::read_to_string(dir.join(MANIFEST)) {
        Ok(text) => parse(&text, Some(&id)),
        Err(_) => Err(format!("falta {MANIFEST} en la carpeta")),
    };
    let hash = hash_dir(dir);
    let trust = match approvals.approved.get(&id) {
        Some(h) if *h == hash => Trust::Approved,
        Some(_) => Trust::Changed,
        None => Trust::New,
    };
    Plugin { id, dir: dir.to_path_buf(), manifest, hash, trust }
}

pub fn load_from(root: &Path, approvals: &Approvals) -> Vec<Plugin> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    dirs.retain(|d| d.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.')));
    dirs.sort();
    dirs.iter().map(|d| load_one(d, approvals)).collect()
}

pub fn load_all() -> Vec<Plugin> {
    load_from(&dir(), &load_approvals())
}

/// Suma los servidores MCP de los plugins aprobados a los de `mcp.toml`. Si ya hay uno con el
/// mismo nombre, gana el tuyo (o el del primer plugin). Devuelve los nombres que sumó.
pub fn merge_mcp(servers: &mut Vec<McpServer>, plugins: &[Plugin]) -> Vec<String> {
    let mut added = Vec::new();
    for p in plugins {
        let Some(m) = p.active() else { continue };
        for s in &m.mcp {
            if servers.iter().any(|x| x.name == s.name) {
                continue;
            }
            let dir = p.dir.to_string_lossy();
            servers.push(McpServer {
                name: s.name.clone(),
                command: s.command.as_ref().map(|c| c.replace("{plugin}", &dir)),
                args: s.args.iter().map(|a| a.replace("{plugin}", &dir)).collect(),
                url: s.url.clone(),
                headers: s.headers.clone(),
                env: s.env.clone(),
                agents: s.agents.clone(),
                ..Default::default()
            });
            added.push(s.name.clone());
        }
    }
    added
}

/// Carpetas de prompts de los plugins aprobados (las lee la biblioteca del compositor).
static PROMPT_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub fn prompt_dirs() -> Vec<PathBuf> {
    PROMPT_DIRS.lock().map(|v| v.clone()).unwrap_or_default()
}

// ------------------------------------------------------------------ correr comandos

/// Corre `command` en el shell del sistema con un tiempo límite; al pasarse se mata el grupo de
/// procesos entero. Devuelve la salida estándar si terminó bien.
pub fn run(
    command: &str,
    cwd: Option<&Path>,
    env: &[(&str, String)],
    stdin: Option<Vec<u8>>,
    timeout: Duration,
) -> Option<String> {
    use std::process::{Command, Stdio};
    let (sh, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
    let mut cmd = Command::new(sh);
    cmd.args([flag, command])
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(d) = cwd.filter(|d| d.is_dir()) {
        cmd.current_dir(d);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().ok()?;
    if let (Some(data), Some(mut si)) = (stdin, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = si.write_all(&data);
        });
    }
    let (tx, rx) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(64 * 1024).read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => break None,
        }
    };
    let Some(status) = status else {
        #[cfg(unix)]
        // Seguro: `kill` con el id del grupo que creamos para este hijo.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let out = rx.recv_timeout(Duration::from_millis(500)).unwrap_or_default();
    status.success().then(|| String::from_utf8_lossy(&out).into_owned())
}

/// Primera línea con texto, sin caracteres de control y recortada para la barra de estado.
pub fn one_line(out: &str) -> Option<String> {
    let line = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    let clean: String = line.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return None;
    }
    if clean.chars().count() > SEGMENT_MAX {
        Some(format!("{}…", clean.chars().take(SEGMENT_MAX - 1).collect::<String>()))
    } else {
        Some(clean.to_string())
    }
}

/// El evento de un plugin que corresponde a un evento del puente (y el archivo, si editó uno).
pub fn event_kind(event: &str, payload: &Value) -> Option<(On, Option<String>)> {
    match event {
        "Stop" => Some((On::Stop, None)),
        "PermissionRequest" => Some((On::Permission, None)),
        "PostToolUse" => {
            let input = &payload["tool_input"];
            let file = input["file_path"].as_str().or(input["notebook_path"].as_str())?;
            Some((On::FileEdit, Some(file.to_string())))
        }
        _ => None,
    }
}

fn extension_matches(hook: &EventHook, file: Option<&str>) -> bool {
    if hook.extensions.is_empty() {
        return true;
    }
    let ext = file.and_then(|f| Path::new(f).extension()).map(|e| e.to_string_lossy().to_lowercase());
    ext.is_some_and(|e| hook.extensions.iter().any(|x| x.trim_start_matches('.').eq_ignore_ascii_case(&e)))
}

// ------------------------------------------------------------------ en la app

/// Qué eligió la persona en la barra de búsqueda.
#[derive(Clone, Debug)]
pub enum Pick {
    /// Correr la acción `n` de un plugin.
    Action(String, usize),
    /// Ver un plugin (aprobarlo o revocarlo).
    Review(String),
    /// Abrir la carpeta de plugins.
    Folder,
}

/// (plugin, texto) de cada segmento de la barra de estado.
type Segments = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// Plugins cargados y lo que corre en segundo plano (segmentos de estado, eventos).
pub struct Runtime {
    pub list: Vec<Plugin>,
    ctx: eframe::egui::Context,
    /// (plugin, texto) de cada segmento de la barra de estado, en orden.
    segments: Segments,
    /// Sube en cada recarga: los hilos de una generación anterior terminan solos.
    generation: Arc<AtomicU64>,
    /// Carpeta del panel enfocado (los segmentos de estado corren ahí).
    cwd: Arc<Mutex<Option<PathBuf>>>,
    running_events: Arc<AtomicUsize>,
    _watcher: Option<notify::RecommendedWatcher>,
    rx: Receiver<()>,
    /// Plugin abierto en el diálogo de revisión.
    pub review: Option<String>,
    /// Acción con `confirm = true` esperando el sí.
    pub confirm: Option<(String, usize)>,
    /// Pendientes ya avisados (para no repetir el aviso).
    pub announced: String,
    /// Servidores MCP que vinieron de plugins (se sacan antes de volver a sumarlos).
    pub merged: Vec<String>,
    pub demo_done: bool,
}

impl Runtime {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let (watcher, rx) = watch(ctx.clone());
        Self {
            list: Vec::new(),
            ctx,
            segments: Arc::default(),
            generation: Arc::default(),
            cwd: Arc::default(),
            running_events: Arc::default(),
            _watcher: watcher,
            rx,
            review: None,
            confirm: None,
            announced: String::new(),
            merged: Vec::new(),
            demo_done: false,
        }
    }

    /// La carpeta de plugins o las aprobaciones cambiaron.
    pub fn changed(&self) -> bool {
        let mut any = false;
        while self.rx.try_recv().is_ok() {
            any = true;
        }
        any
    }

    pub fn get(&self, id: &str) -> Option<&Plugin> {
        self.list.iter().find(|p| p.id == id)
    }

    /// Vuelve a leer los plugins y reinicia los segmentos de estado.
    pub fn reload(&mut self) {
        self.list = load_all();
        if let Ok(mut d) = PROMPT_DIRS.lock() {
            *d = self.list.iter().filter_map(Plugin::prompts_dir).collect();
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let mut slots = Vec::new();
        for p in &self.list {
            let Some(m) = p.active() else { continue };
            for s in &m.status {
                slots.push((p.clone(), s.clone()));
            }
        }
        if let Ok(mut seg) = self.segments.lock() {
            *seg = slots.iter().map(|(p, _)| (p.id.clone(), None)).collect();
        }
        for (slot, (plugin, seg)) in slots.into_iter().enumerate() {
            let (segments, gen_now, cwd, ctx) =
                (self.segments.clone(), self.generation.clone(), self.cwd.clone(), self.ctx.clone());
            let _ = std::thread::Builder::new().name(format!("plugin-{}", plugin.id)).spawn(move || {
                let command = plugin.expand(&seg.command);
                let env = plugin_env(&plugin, "status");
                while gen_now.load(Ordering::SeqCst) == generation {
                    let dir = cwd.lock().ok().and_then(|c| c.clone());
                    let out = run(&command, dir.as_deref(), &env, None, Duration::from_secs(seg.timeout_secs))
                        .and_then(|o| one_line(&o));
                    if gen_now.load(Ordering::SeqCst) != generation {
                        break;
                    }
                    if let Ok(mut s) = segments.lock()
                        && let Some(entry) = s.get_mut(slot)
                        && entry.1 != out
                    {
                        entry.1 = out;
                        ctx.request_repaint();
                    }
                    // Se duerme en tramos cortos para terminar enseguida al recargar.
                    let until = Instant::now() + Duration::from_secs(seg.interval_secs);
                    while Instant::now() < until && gen_now.load(Ordering::SeqCst) == generation {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            });
        }
    }

    pub fn set_cwd(&self, cwd: Option<PathBuf>) {
        if let Ok(mut c) = self.cwd.lock()
            && *c != cwd
        {
            *c = cwd;
        }
    }

    /// (plugin, texto) de los segmentos que ya tienen algo que mostrar.
    pub fn segments(&self) -> Vec<(String, String)> {
        self.segments
            .lock()
            .map(|s| s.iter().filter_map(|(p, t)| t.clone().map(|t| (p.clone(), t))).collect())
            .unwrap_or_default()
    }

    /// Un evento del puente: corre los comandos de los plugins aprobados que lo escuchan, cada uno
    /// en su hilo, con el JSON del evento por la entrada estándar.
    pub fn on_event(&self, event: &str, payload: &Value) {
        let Some((kind, file)) = event_kind(event, payload) else { return };
        let cwd = payload["cwd"].as_str().map(PathBuf::from);
        for p in &self.list {
            let Some(m) = p.active() else { continue };
            for hook in m.events.iter().filter(|h| h.on == kind && extension_matches(h, file.as_deref())) {
                if self.running_events.load(Ordering::SeqCst) >= MAX_EVENT_PROCS {
                    return;
                }
                self.running_events.fetch_add(1, Ordering::SeqCst);
                let command = p.expand(&hook.command);
                let mut env = plugin_env(p, on_name(kind));
                if let Some(f) = &file {
                    env.push(("NICTALOPE_FILE", f.clone()));
                }
                let input = payload.to_string().into_bytes();
                let (cwd, timeout, counter) = (cwd.clone(), Duration::from_secs(hook.timeout_secs), self.running_events.clone());
                let _ = std::thread::Builder::new().name(format!("plugin-ev-{}", p.id)).spawn(move || {
                    let _ = run(&command, cwd.as_deref(), &env, Some(input), timeout);
                    counter.fetch_sub(1, Ordering::SeqCst);
                });
            }
        }
    }
}

fn plugin_env(p: &Plugin, event: &str) -> Vec<(&'static str, String)> {
    vec![
        ("NICTALOPE_PLUGIN", p.id.clone()),
        ("NICTALOPE_PLUGIN_DIR", p.dir.to_string_lossy().into_owned()),
        ("NICTALOPE_EVENT", event.to_string()),
    ]
}

/// Observa la carpeta de plugins (recursiva) y el archivo de aprobaciones.
fn watch(ctx: eframe::egui::Context) -> (Option<notify::RecommendedWatcher>, Receiver<()>) {
    use notify::{RecursiveMode, Watcher};
    let (tx, rx) = mpsc::channel();
    let plugins = dir();
    let _ = std::fs::create_dir_all(&plugins);
    let approvals = approvals_path();
    let (p2, a2) = (plugins.clone(), approvals.clone());
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && ev.paths.iter().any(|p| p.starts_with(&p2) || p.file_name() == a2.file_name())
        {
            let _ = tx.send(());
            ctx.request_repaint();
        }
    });
    let watcher = match watcher {
        Ok(mut w) => {
            let _ = w.watch(&plugins, RecursiveMode::Recursive);
            if let Some(d) = approvals.parent() {
                let _ = std::fs::create_dir_all(d);
                let _ = w.watch(d, RecursiveMode::NonRecursive);
            }
            Some(w)
        }
        Err(_) => None,
    };
    (watcher, rx)
}

// ------------------------------------------------------------------ CLI

fn kind_label(k: CommandKind) -> String {
    match k {
        CommandKind::Action => "acción".into(),
        CommandKind::Mcp => "MCP".into(),
        CommandKind::Event(on) => format!("evento {}", on_name(on)),
        CommandKind::Status => "barra de estado".into(),
    }
}

fn print_summary(m: &Manifest) {
    let version = if m.version.is_empty() { String::new() } else { format!(" {}", m.version) };
    println!("{}{version}", m.name);
    if !m.description.is_empty() {
        println!("  {}", m.description);
    }
    let cmds = commands(m);
    if cmds.is_empty() {
        println!("  (no corre ningún comando)");
    } else {
        println!("\nComandos que podrá correr:");
        for (k, title, cmd) in cmds {
            let title = if title.is_empty() { String::new() } else { format!(" «{title}»") };
            println!("  · {}{title}: {cmd}", kind_label(k));
        }
    }
}

fn ask(question: &str) -> bool {
    print!("{question} [s/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_lowercase().as_str(), "s" | "si" | "sí" | "y" | "yes")
}

fn is_git_url(s: &str) -> bool {
    ["https://", "http://", "git@", "ssh://", "git://", "file://"].iter().any(|p| s.starts_with(p))
        || (s.ends_with(".git") && !Path::new(s).exists())
}

/// Copia la carpeta del plugin (sin `.git` ni enlaces simbólicos).
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let ft = e.file_type()?;
        if e.file_name() == ".git" || ft.is_symlink() {
            continue;
        }
        let dest = to.join(e.file_name());
        if ft.is_dir() {
            copy_dir(&e.path(), &dest)?;
        } else {
            std::fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

pub fn cli(args: &[String]) -> i32 {
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let rest: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--yes" && *a != "-y").collect();
    match (rest.first().copied(), rest.get(1).copied()) {
        (Some("list"), _) => cli_list(),
        (Some("add"), Some(src)) => cli_add(src, yes),
        (Some("approve"), Some(name)) => cli_approve(name, yes),
        (Some("revoke"), Some(name)) => {
            revoke(name);
            println!("✓ {name}: aprobación revocada (no hace nada hasta que lo apruebes de nuevo)");
            0
        }
        (Some("remove"), Some(name)) => cli_remove(name),
        _ => {
            eprintln!(
                "uso: nictalope plugin list\n     nictalope plugin add <ruta|url de git> [--yes]\n     nictalope plugin approve <nombre> [--yes]\n     nictalope plugin revoke <nombre>\n     nictalope plugin remove <nombre>"
            );
            2
        }
    }
}

fn cli_list() -> i32 {
    let root = dir();
    let list = load_all();
    println!("Plugins en {}", root.display());
    if list.is_empty() {
        println!("  (ninguno: nictalope plugin add <ruta|url>)");
    }
    for p in &list {
        let (version, desc) = match &p.manifest {
            Ok(m) => (m.version.clone(), m.description.clone()),
            Err(_) => (String::new(), String::new()),
        };
        let state = match (&p.manifest, p.trust) {
            (Err(e), _) => format!("error: {e}"),
            (Ok(_), Trust::Approved) => "aprobado".into(),
            (Ok(_), Trust::New) => format!("sin aprobar (nictalope plugin approve {})", p.id),
            (Ok(_), Trust::Changed) => format!("cambió desde que lo aprobaste (nictalope plugin approve {})", p.id),
        };
        let version = if version.is_empty() { "-".into() } else { version };
        let state = state.replace('\n', &format!("\n  {:<29}", ""));
        println!("  {:<20} {:<8} {state}", p.id, version);
        if !desc.is_empty() {
            println!("  {:<20} {desc}", "");
        }
    }
    0
}

fn cli_add(src: &str, yes: bool) -> i32 {
    let mut cloned = None;
    let source = if is_git_url(src) {
        let tmp = crate::config::data_dir().join("plugins-tmp").join(uuid::Uuid::new_v4().simple().to_string());
        let _ = std::fs::create_dir_all(tmp.parent().unwrap_or(&tmp));
        println!("Clonando {src}…");
        let ok = std::process::Command::new("git")
            .args(["clone", "--depth", "1", "--", src])
            .arg(&tmp)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("✗ no se pudo clonar {src}");
            let _ = std::fs::remove_dir_all(&tmp);
            let _ = tmp.parent().map(std::fs::remove_dir);
            return 1;
        }
        cloned = Some(tmp.clone());
        tmp
    } else {
        let p = PathBuf::from(src);
        if p.file_name().is_some_and(|n| n == MANIFEST) { p.parent().map(Path::to_path_buf).unwrap_or(p) } else { p }
    };
    let code = install_from(&source, yes);
    if let Some(tmp) = cloned {
        let _ = std::fs::remove_dir_all(&tmp);
        // La carpeta de clones se borra si quedó vacía.
        let _ = tmp.parent().map(std::fs::remove_dir);
    }
    code
}

fn install_from(source: &Path, yes: bool) -> i32 {
    let text = match std::fs::read_to_string(source.join(MANIFEST)) {
        Ok(t) => t,
        Err(_) => {
            eprintln!("✗ no hay {MANIFEST} en {}", source.display());
            return 1;
        }
    };
    let m = match parse(&text, None) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("✗ {e}");
            return 1;
        }
    };
    print_summary(&m);
    let dest = dir().join(&m.name);
    println!("\nSe instala en {}{}", dest.display(), if dest.exists() { " (reemplaza la versión instalada)" } else { "" });
    if !yes && !ask("¿Instalar y aprobar este plugin?") {
        println!("Cancelado: no se instaló nada.");
        return 1;
    }
    let staging = dir().join(format!(".{}-nuevo", m.name));
    let _ = std::fs::remove_dir_all(&staging);
    if let Err(e) = copy_dir(source, &staging) {
        eprintln!("✗ no se pudo copiar: {e}");
        let _ = std::fs::remove_dir_all(&staging);
        return 1;
    }
    if dest.exists()
        && let Err(e) = std::fs::remove_dir_all(&dest)
    {
        eprintln!("✗ no se pudo reemplazar {}: {e}", dest.display());
        let _ = std::fs::remove_dir_all(&staging);
        return 1;
    }
    if let Err(e) = std::fs::rename(&staging, &dest) {
        eprintln!("✗ no se pudo instalar: {e}");
        return 1;
    }
    approve(&m.name, &hash_dir(&dest));
    println!("✓ {} instalado y aprobado. Sus acciones están en ⌘P.", m.name);
    0
}

fn cli_approve(name: &str, yes: bool) -> i32 {
    let p = dir().join(name);
    if !valid_name(name) || !p.is_dir() {
        eprintln!("✗ no hay un plugin «{name}» en {}", dir().display());
        return 1;
    }
    let plugin = load_one(&p, &load_approvals());
    let m = match &plugin.manifest {
        Ok(m) => m,
        Err(e) => {
            eprintln!("✗ {e}");
            return 1;
        }
    };
    if plugin.trust == Trust::Approved {
        println!("✓ {name} ya está aprobado");
        return 0;
    }
    print_summary(m);
    if !yes && !ask("\n¿Aprobar este plugin?") {
        println!("Cancelado.");
        return 1;
    }
    approve(name, &plugin.hash);
    println!("✓ {name} aprobado");
    0
}

fn cli_remove(name: &str) -> i32 {
    let p = dir().join(name);
    if !valid_name(name) || !p.is_dir() {
        eprintln!("✗ no hay un plugin «{name}» en {}", dir().display());
        return 1;
    }
    if let Err(e) = std::fs::remove_dir_all(&p) {
        eprintln!("✗ no se pudo borrar {}: {e}", p.display());
        return 1;
    }
    revoke(name);
    println!("✓ {name} quitado");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYWRIGHT: &str = include_str!("../plugins/playwright/plugin.toml");

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nictalope-plugins-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_plugin(root: &Path, name: &str, body: &str) -> PathBuf {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(MANIFEST), body).unwrap();
        d
    }

    #[test]
    fn the_playwright_example_parses() {
        let m = parse(PLAYWRIGHT, Some("playwright")).unwrap();
        assert_eq!(m.name, "playwright");
        let titles: Vec<&str> = m.actions.iter().map(|a| a.command.as_str()).collect();
        assert!(titles.contains(&"npx playwright test --ui"), "{titles:?}");
        assert!(titles.contains(&"npx playwright codegen"));
        assert!(titles.contains(&"npx playwright show-report"));
        assert_eq!(m.mcp[0].command.as_deref(), Some("npx"));
        assert_eq!(m.mcp[0].args, vec!["@playwright/mcp@latest"]);
        assert!(Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/playwright/prompts/Valida en el navegador.md").is_file());
    }

    #[test]
    fn errors_are_clear() {
        let e = parse("name = \"x\"\n[[actions]]\ntitle = \"a\"\ncomand = \"ls\"\n", None).unwrap_err();
        assert!(e.contains("comand"), "{e}");
        let e = parse("version = \"1\"", None).unwrap_err();
        assert!(e.contains("falta `name`"), "{e}");
        let e = parse("name = \"Mi Plugin\"", None).unwrap_err();
        assert!(e.contains("minúsculas"), "{e}");
        let e = parse("name = \"x\"", Some("y")).unwrap_err();
        assert!(e.contains("no coincide"), "{e}");
        let e = parse("name = \"x\"\n[[actions]]\ntitle = \"a\"\ncommand = \"ls\"\nopen = \"window\"\n", None).unwrap_err();
        assert!(e.contains("window"), "{e}");
        let e = parse("name = \"x\"\n[[mcp]]\nname = \"m\"\n", None).unwrap_err();
        assert!(e.contains("`command` o `url`"), "{e}");
        let e = parse("name = \"x\"\n[[events]]\non = \"start\"\ncommand = \"ls\"\n", None).unwrap_err();
        assert!(e.contains("start"), "{e}");
        let e = parse("name = \"x\"\n[[status]]\ncommand = \"date\"\ninterval_secs = 1\n", None).unwrap_err();
        assert!(e.contains("interval_secs"), "{e}");
        let e = parse("name = \"x\"\nprompts = \"../fuera\"\n", None).unwrap_err();
        assert!(e.contains("prompts"), "{e}");
        // Lo mínimo es solo el nombre.
        assert!(parse("name = \"x\"", Some("x")).is_ok());
    }

    #[test]
    fn approval_follows_the_hash_of_the_folder() {
        let root = tmp("trust");
        let d = write_plugin(&root, "demo", "name = \"demo\"\n[[actions]]\ntitle = \"Hola\"\ncommand = \"echo hola\"\n");
        let mut approvals = Approvals::default();
        let p = load_one(&d, &approvals);
        assert_eq!(p.trust, Trust::New);
        assert!(p.pending() && p.active().is_none());
        approvals.approved.insert("demo".into(), p.hash.clone());
        let p = load_one(&d, &approvals);
        assert_eq!(p.trust, Trust::Approved);
        assert_eq!(p.active().unwrap().actions.len(), 1);
        // Cambiar un script de la carpeta (no solo el manifiesto) pide aprobarlo otra vez.
        std::fs::write(d.join("script.sh"), "echo otro").unwrap();
        assert_eq!(load_one(&d, &approvals).trust, Trust::Changed);
        // .git no cuenta.
        let before = hash_dir(&d);
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join(".git/HEAD"), "ref").unwrap();
        assert_eq!(hash_dir(&d), before);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_unapproved_plugin_contributes_nothing() {
        let root = tmp("none");
        write_plugin(
            &root,
            "pw",
            "name = \"pw\"\nprompts = \"p\"\n[[mcp]]\nname = \"playwright\"\ncommand = \"npx\"\n[[status]]\ncommand = \"date\"\n",
        );
        std::fs::create_dir_all(root.join("pw/p")).unwrap();
        let list = load_from(&root, &Approvals::default());
        assert_eq!(list.len(), 1);
        let mut servers = Vec::new();
        merge_mcp(&mut servers, &list);
        assert!(servers.is_empty());
        assert!(list[0].prompts_dir().is_none());
        assert!(list[0].active().is_none());
        // Uno con errores tampoco, aunque estuviera aprobado.
        write_plugin(&root, "roto", "name = \"otro\"");
        let mut a = Approvals::default();
        let roto = load_one(&root.join("roto"), &a);
        a.approved.insert("roto".into(), roto.hash);
        let roto = load_one(&root.join("roto"), &a);
        assert!(roto.active().is_none() && !roto.pending());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn mcp_merges_and_yours_wins() {
        let root = tmp("mcp");
        let d = write_plugin(
            &root,
            "pw",
            "name = \"pw\"\n[[mcp]]\nname = \"playwright\"\ncommand = \"npx\"\nargs = [\"@playwright/mcp@latest\"]\n[[mcp]]\nname = \"local\"\ncommand = \"{plugin}/srv\"\n",
        );
        let mut a = Approvals::default();
        a.approved.insert("pw".into(), hash_dir(&d));
        let list = load_from(&root, &a);
        let mine = McpServer { name: "local".into(), command: Some("mio".into()), ..Default::default() };
        let mut servers = vec![mine];
        merge_mcp(&mut servers, &list);
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].command.as_deref(), Some("mio"), "el de mcp.toml gana");
        assert_eq!(servers[1].name, "playwright");
        assert_eq!(servers[1].args, vec!["@playwright/mcp@latest"]);
        // Y llega al agente como cualquier otro servidor.
        let inj = crate::mcp::inject("codex", &servers, None);
        assert!(inj.servers.contains(&"playwright".to_string()), "{:?}", inj.servers);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn approved_prompts_reach_the_composer_library() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/playwright/prompts");
        *PROMPT_DIRS.lock().unwrap() = vec![dir];
        let lib = crate::composer::library(None);
        *PROMPT_DIRS.lock().unwrap() = Vec::new();
        let s = lib.iter().find(|s| s.name == "Valida en el navegador").expect("el prompt del plugin");
        assert_eq!(s.source, crate::composer::Source::Plugin);
        assert!(s.insertion().contains("MCP de Playwright"));
        assert!(!s.description.is_empty());
    }

    #[test]
    fn events_map_from_the_bridge() {
        let edit = serde_json::json!({"tool_input": {"file_path": "/x/a.ts"}});
        assert_eq!(event_kind("PostToolUse", &edit), Some((On::FileEdit, Some("/x/a.ts".into()))));
        assert_eq!(event_kind("PostToolUse", &serde_json::json!({})), None);
        assert_eq!(event_kind("Stop", &Value::Null), Some((On::Stop, None)));
        assert_eq!(event_kind("SessionStart", &Value::Null), None);
        let hook = EventHook { on: On::FileEdit, command: "x".into(), timeout_secs: 5, extensions: vec![".ts".into()] };
        assert!(extension_matches(&hook, Some("/x/a.TS")));
        assert!(!extension_matches(&hook, Some("/x/a.rs")));
        assert_eq!(one_line("\n  rama main \x1b\nsegunda").as_deref(), Some("rama main"));
        assert_eq!(one_line(&"x".repeat(100)).unwrap().chars().count(), SEGMENT_MAX);
    }

    #[cfg(unix)]
    #[test]
    fn commands_get_stdin_and_a_time_limit() {
        let out = run("cat", None, &[("A", "1".into())], Some(b"{\"ok\":1}".to_vec()), Duration::from_secs(5));
        assert_eq!(out.as_deref(), Some("{\"ok\":1}"));
        assert_eq!(run("echo $A", None, &[("A", "hola".into())], None, Duration::from_secs(5)).as_deref(), Some("hola\n"));
        let t = Instant::now();
        assert_eq!(run("sleep 5; echo tarde", None, &[], None, Duration::from_millis(300)), None);
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(run("exit 3", None, &[], None, Duration::from_secs(5)), None);
    }
}
