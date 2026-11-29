//! Monitor en segundo plano: qué corre en cada panel, en qué carpeta,
//! qué agente de IA es y cuántos tokens lleva su conversación.

use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::layout::PaneId;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneProc {
    pub cwd: Option<PathBuf>,
    /// Programa en primer plano del PTY, si no es el propio shell.
    pub foreground: Option<String>,
    /// Agente de IA detectado ("claude", "codex", "gemini", "agy"...).
    pub agent: Option<&'static str>,
    pub claude: Option<ClaudeInfo>,
    /// Estado de cauce si la carpeta del panel tiene una instancia.
    pub cauce: Option<crate::cauce::CauceInfo>,
    /// El shell y todos sus descendientes (para ver qué puertos escuchan).
    pub pids: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeInfo {
    /// Tokens de contexto de la última respuesta (input + caché).
    pub context_tokens: Option<u64>,
    pub model: Option<String>,
    /// Id de la conversación (nombre del .jsonl), para `claude --resume`.
    pub session_id: Option<String>,
    /// Tokens totales de la conversación (entrada + salida + caché), sin duplicados.
    pub total_tokens: u64,
}

#[derive(Default)]
pub struct Snapshot {
    pub panes: HashMap<PaneId, PaneProc>,
    pub rss_kb: u64,
}

/// Lo que la UI le pasa al monitor por cada panel.
#[derive(Clone, Debug)]
pub struct Target {
    pub pane: PaneId,
    pub shell_pid: u32,
    pub fg_pgid: Option<u32>,
    pub session_id: Option<String>,
    /// CLAUDE_CONFIG_DIR del panel (perfiles con otra cuenta de Claude).
    pub claude_dir: Option<PathBuf>,
}

pub type Targets = Arc<Mutex<Vec<Target>>>;

/// ¿Cambió algo visible en `next` respecto de la foto anterior? El RSS se muestra redondeado en MB,
/// así que las variaciones menores de KB no justifican despertar y repintar toda la ventana.
fn snapshot_changed(prev: Option<&(HashMap<PaneId, PaneProc>, u64)>, next: &Snapshot) -> bool {
    let next_mb = (next.rss_kb + 512) / 1024;
    prev.is_none_or(|(panes, mb)| *mb != next_mb || *panes != next.panes)
}

pub fn spawn(ctx: egui::Context, cauce: Option<crate::cauce::Watcher>) -> (Targets, Receiver<Snapshot>) {
    let targets: Targets = Arc::default();
    let (tx, rx) = mpsc::channel();
    let t = targets.clone();
    std::thread::Builder::new()
        .name("nictalope-monitor".into())
        .spawn(move || {
            let mut usage = UsageCache::default();
            // Sin acceso a la lista de procesos el monitor no tiene nada que hacer (la terminal sigue andando).
            let Ok(mut sys) = System::new() else { return };
            let mut prev: Option<(HashMap<PaneId, PaneProc>, u64)> = None;
            loop {
                let list = t.lock().map(|l| l.clone()).unwrap_or_default();
                let pane_ids: Vec<PaneId> = list.iter().map(|x| x.pane).collect();
                let mut snap = scan(&mut sys, &list, &mut usage);
                if let Some(w) = &cauce {
                    let active_cwds: Vec<&Path> = snap.panes.values().filter_map(|p| p.cwd.as_deref()).collect();
                    w.retain_cwds(&active_cwds);
                    for p in snap.panes.values_mut() {
                        p.cauce = p.cwd.as_deref().and_then(|c| w.info_for(c));
                    }
                }
                let all_idle = !snap.panes.is_empty() && snap.panes.values().all(|p| p.agent.is_none() && p.foreground.is_none());
                if snapshot_changed(prev.as_ref(), &snap) {
                    let mb = (snap.rss_kb + 512) / 1024;
                    let copy = snap.panes.clone();
                    if tx.send(snap).is_err() {
                        break;
                    }
                    prev = Some((copy, mb));
                    ctx.request_repaint();
                }
                // Con todos los paneles quietos en el prompt del shell, escanear cada 3 s ahorra CPU;
                // si se abre o cierra un panel se corta la espera a los 500 ms.
                let steps = if all_idle { 6 } else { 3 };
                for _ in 0..steps {
                    std::thread::sleep(Duration::from_millis(500));
                    let changed = t
                        .lock()
                        .map(|l| l.len() != pane_ids.len() || l.iter().zip(&pane_ids).any(|(a, &b)| a.pane != b))
                        .unwrap_or(false);
                    if changed {
                        break;
                    }
                }
            }
        })
        .ok();
    (targets, rx)
}

/// Lista de procesos con `sysinfo`: funciona igual en macOS, Linux y Windows,
/// sin lanzar `ps` ni `lsof`.
fn scan(sys: &mut System, targets: &[Target], usage: &mut UsageCache) -> Snapshot {
    let me = Pid::from_u32(std::process::id());
    let kind = ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet).without_tasks();
    if targets.is_empty() {
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[me]), true, ProcessRefreshKind::nothing().with_memory());
        return Snapshot { rss_kb: sys.process(me).map(|p| p.memory() / 1024).unwrap_or(0), ..Default::default() };
    }
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[me]), false, ProcessRefreshKind::nothing().with_memory());
    let mut snap = Snapshot { rss_kb: sys.process(me).map(|p| p.memory() / 1024).unwrap_or(0), ..Default::default() };

    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, p) in sys.processes() {
        if let Some(parent) = p.parent() {
            children.entry(parent).or_default().push(*pid);
        }
    }
    let args_of = |pid: Pid| -> String {
        sys.process(pid)
            .map(|p| p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(&SEP.to_string()))
            .filter(|a| !a.is_empty())
            .or_else(|| sys.process(pid).map(|p| p.name().to_string_lossy().into_owned()))
            .unwrap_or_default()
    };

    let mut per_pane = Vec::new();
    let mut cwd_pids = Vec::new();
    usage.begin_tick();
    for t in targets {
        let shell = Pid::from_u32(t.shell_pid);
        // El agente puede estar varios niveles bajo el shell (p. ej. shell -> node -> claude).
        let mut stack = vec![shell];
        let mut agent: Option<(Pid, &'static str)> = None;
        let mut newest: Option<(u64, Pid)> = None;
        let mut pids = vec![t.shell_pid];
        while let Some(pid) = stack.pop() {
            for &c in children.get(&pid).map(|v| v.as_slice()).unwrap_or(&[]) {
                stack.push(c);
                pids.push(c.as_u32());
                let args = args_of(c);
                if agent.is_none()
                    && let Some(k) = agent_kind(&args)
                {
                    agent = Some((c, k));
                }
                let name = program_name(&args);
                let started = sys.process(c).map(|p| p.start_time()).unwrap_or(0);
                if !matches!(name.as_str(), "conhost" | "openconsole") && newest.is_none_or(|(s, _)| started >= s) {
                    newest = Some((started, c));
                }
            }
        }
        // Primer plano: en Unix, el líder del grupo dueño del TTY (no un MCP hijo);
        // en Windows, el proceso más reciente bajo el shell.
        let fg_pid = match t.fg_pgid {
            Some(g) => Some(Pid::from_u32(g)).filter(|g| *g != shell),
            None => newest.map(|(_, p)| p),
        };
        let foreground = fg_pid.map(&args_of).map(|a| program_name(&a)).filter(|n| !n.is_empty());
        let cwd_pid = agent.map(|(p, _)| p).unwrap_or(shell);
        cwd_pids.push(cwd_pid);
        per_pane.push((t, cwd_pid, foreground, agent.map(|(_, k)| k), pids));
    }

    // La carpeta solo se pide para los procesos que importan.
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&cwd_pids),
        false,
        ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always),
    );
    for (t, cwd_pid, foreground, agent, pids) in per_pane {
        let cwd = sys.process(cwd_pid).and_then(|p| p.cwd()).map(Path::to_path_buf);
        let claude =
            (agent == Some("claude")).then(|| usage.claude(t.claude_dir.as_deref(), cwd.as_deref(), t.session_id.as_deref()));
        snap.panes.insert(t.pane, PaneProc { cwd, foreground, agent, claude, cauce: None, pids });
    }
    usage.evict_stale();
    snap
}

/// Separa los argumentos de un proceso (una ruta como `C:\\Program Files\\...` lleva espacios).
const SEP: char = '\u{1f}';

fn arg(args: &str, i: usize) -> &str {
    if args.contains(SEP) { args.split(SEP).nth(i).unwrap_or("") } else { args.split_whitespace().nth(i).unwrap_or("") }
}

/// Nombre del programa: último componente de la ruta, sin ".exe" ni el "-" de los shells de login.
fn program_name(args: &str) -> String {
    let first = arg(args, 0);
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let name = name.trim_start_matches('-').to_lowercase();
    name.strip_suffix(".exe").map(str::to_string).unwrap_or(name)
}

/// Reconoce los CLIs de agentes más comunes (binario nativo o lanzado con node/bun/python).
fn agent_kind(args: &str) -> Option<&'static str> {
    let normalized = args.replace('\\', "/");
    if normalized.contains("@anthropic-ai/claude-code") || normalized.contains("claude-code/cli") {
        return Some("claude");
    }
    let name = program_name(args);
    let script = program_name(arg(args, 1));
    // Agentes lanzados por un runtime o por un script envoltorio (`sh ~/bin/claude`).
    let runtime = matches!(name.as_str(), "node" | "bun" | "deno" | "python" | "python3" | "sh" | "bash" | "zsh");
    AGENTS.iter().find(|(bin, _)| name == *bin || (runtime && script == *bin)).map(|(_, kind)| *kind)
}

pub const AGENTS: &[(&str, &str)] = &[
    ("claude", "claude"),
    ("codex", "codex"),
    ("gemini", "gemini"),
    ("agy", "agy"),
    ("antigravity", "agy"),
    ("opencode", "opencode"),
    ("aider", "aider"),
    ("cursor-agent", "cursor"),
    ("copilot", "copilot"),
];

// ------------------------------------------------------------------ transcripts

const STALE_TICKS: u64 = 40;

pub fn default_claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
}

/// Estado de lectura incremental de un transcript.
#[derive(Default)]
struct FileUsage {
    offset: u64,
    total: u64,
    seen: HashSet<u64>,
    last: Option<(u64, Option<String>)>,
    last_tick: u64,
}

#[derive(Default)]
pub struct UsageCache {
    files: HashMap<PathBuf, FileUsage>,
    tick: u64,
}

impl UsageCache {
    fn begin_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    fn evict_stale(&mut self) {
        let now = self.tick;
        self.files.retain(|_, f| now.saturating_sub(f.last_tick) <= STALE_TICKS);
    }

    /// Claude Code guarda cada conversación en ~/.claude/projects/<cwd con / y . como ->/<id>.jsonl.
    fn claude(&mut self, claude_dir: Option<&Path>, cwd: Option<&Path>, session_id: Option<&str>) -> ClaudeInfo {
        let root = claude_dir.map(Path::to_path_buf).or_else(default_claude_dir);
        let Some(projects) = root.map(|r| r.join("projects")) else { return ClaudeInfo::default() };
        let file = match (session_id, cwd) {
            (Some(id), Some(cwd)) => {
                let f = projects.join(slug(cwd)).join(format!("{id}.jsonl"));
                if f.exists() { Some(f) } else { find_session(&projects, id) }
            }
            (Some(id), None) => find_session(&projects, id),
            (None, Some(cwd)) => newest_jsonl(&projects.join(slug(cwd))),
            (None, None) => None,
        };
        let Some(file) = file else {
            return ClaudeInfo { session_id: session_id.map(str::to_string), ..Default::default() };
        };
        let sid = file.file_stem().map(|s| s.to_string_lossy().into_owned());
        let tick = self.tick;
        let u = self.files.entry(file.clone()).or_default();
        u.last_tick = tick;
        read_incremental(&file, u);
        ClaudeInfo {
            context_tokens: u.last.as_ref().map(|(c, _)| *c),
            model: u.last.as_ref().and_then(|(_, m)| m.clone()),
            session_id: sid,
            total_tokens: u.total,
        }
    }
}

/// El transcript de una conversación de Claude (para el lector).
pub fn transcript_path(claude_dir: Option<&Path>, cwd: Option<&Path>, session_id: &str) -> Option<PathBuf> {
    let root = claude_dir.map(Path::to_path_buf).or_else(default_claude_dir)?;
    let projects = root.join("projects");
    if let Some(cwd) = cwd {
        let f = projects.join(slug(cwd)).join(format!("{session_id}.jsonl"));
        if f.exists() {
            return Some(f);
        }
    }
    find_session(&projects, session_id)
}

pub fn slug(cwd: &Path) -> String {
    cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

fn find_session(projects: &Path, id: &str) -> Option<PathBuf> {
    std::fs::read_dir(projects).ok()?.filter_map(|e| e.ok()).map(|e| e.path().join(format!("{id}.jsonl"))).find(|p| p.exists())
}

fn newest_jsonl(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok().and_then(|rd| {
        rd.filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .max_by_key(|(t, _): &(SystemTime, PathBuf)| *t)
            .map(|(_, p)| p)
    })
}

/// ¿Trae una propiedad JSON `"usage":` sin escapar? Evita validar UTF-8 y parsear resultados de herramientas enormes.
pub(crate) fn has_usage_field(bytes: &[u8]) -> bool {
    const NEEDLE: &[u8] = b"\"usage\"";
    let mut i = 0;
    while i + NEEDLE.len() < bytes.len() {
        let Some(rel) = bytes[i..].windows(NEEDLE.len()).position(|w| w == NEEDLE) else {
            return false;
        };
        let pos = i + rel;
        let escaped = pos > 0 && bytes[pos - 1] == b'\\';
        let after = &bytes[pos + NEEDLE.len()..];
        let rest = after.iter().copied().find(|b| !b.is_ascii_whitespace());
        if !escaped && rest == Some(b':') {
            return true;
        }
        i = pos + NEEDLE.len();
    }
    false
}

/// Lee solo lo nuevo desde la última vez, hasta el último salto de línea completo.
fn read_incremental(file: &Path, u: &mut FileUsage) {
    let Ok(mut f) = std::fs::File::open(file) else { return };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len < u.offset {
        *u = FileUsage { last_tick: u.last_tick, ..Default::default() }; // el archivo se truncó o se reemplazó
    }
    if len == u.offset || f.seek(SeekFrom::Start(u.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::new(f.by_ref().take(len - u.offset));
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 || buf.last() != Some(&b'\n') {
            break; // línea a medio escribir: se relee en el próximo ciclo
        }
        u.offset += n as u64;
        if !has_usage_field(&buf) {
            continue;
        }
        if let Some(usage) = parse_usage(&String::from_utf8_lossy(&buf)) {
            if u.seen.insert(crate::metrics::fnv(&usage.key)) {
                u.total += usage.total;
            }
            u.last = Some((usage.context, usage.model));
        }
    }
}

pub struct LineUsage {
    /// message.id + requestId: Claude repite la misma respuesta en varias líneas.
    pub key: String,
    pub total: u64,
    pub context: u64,
    pub model: Option<String>,
}

#[derive(serde::Deserialize)]
struct UsageLine {
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<UsageMessage>,
}

#[derive(serde::Deserialize)]
struct UsageMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<UsageCounts>,
}

#[derive(serde::Deserialize)]
struct UsageCounts {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
}

pub fn parse_usage(line: &str) -> Option<LineUsage> {
    if !has_usage_field(line.as_bytes()) {
        return None;
    }
    let v: UsageLine = serde_json::from_str(line).ok()?;
    let msg = v.message?;
    let u = msg.usage?;
    let context = u.input_tokens + u.cache_creation_input_tokens + u.cache_read_input_tokens;
    let key = format!("{}:{}", msg.id.as_deref().unwrap_or(""), v.request_id.as_deref().unwrap_or(""));
    Some(LineUsage { key, total: context + u.output_tokens, context, model: msg.model })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupes_repeated_responses_and_skips_partial_lines() {
        let dir = std::env::temp_dir().join(format!("nictalope-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("s.jsonl");
        let line = r#"{"requestId":"r1","message":{"id":"m1","model":"x","usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100}}}"#;
        std::fs::write(&f, format!("{line}\n{line}\n{{\"partial\"")).unwrap();
        let mut u = FileUsage::default();
        read_incremental(&f, &mut u);
        assert_eq!(u.total, 115);
        assert_eq!(u.last.as_ref().unwrap().0, 110);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detects_agents_on_every_os() {
        assert_eq!(agent_kind("/usr/local/bin/claude --model haiku"), Some("claude"));
        assert_eq!(agent_kind("node /Users/x/.nvm/versions/node/v24/bin/claude"), Some("claude"));
        let win = [
            "C:\\Program Files\\nodejs\\node.exe",
            "C:\\Users\\x\\AppData\\Roaming\\npm\\node_modules\\@openai\\codex\\bin\\codex",
        ]
        .join(&SEP.to_string());
        assert_eq!(agent_kind(&win), Some("codex"));
        let claude_win =
            ["C:\\Program Files\\nodejs\\node.exe", "C:\\Users\\x\\npm\\node_modules\\@anthropic-ai\\claude-code\\cli.js"]
                .join(&SEP.to_string());
        assert_eq!(agent_kind(&claude_win), Some("claude"));
        assert_eq!(agent_kind("Claude.exe"), Some("claude"));
        assert_eq!(agent_kind("-zsh"), None);
        assert_eq!(agent_kind(&["/bin/sh", "/Users/x/bin/claude"].join(&SEP.to_string())), Some("claude"));
        assert_eq!(agent_kind(&["zsh", "-l", "-i", "-c", "claude; exec zsh -l"].join(&SEP.to_string())), None);
        assert_eq!(program_name("-zsh"), "zsh");
    }

    #[test]
    fn slug_matches_claude() {
        assert_eq!(slug(Path::new("/Users/a.b/Documents/x_y")), "-Users-a-b-Documents-x-y");
    }

    #[test]
    fn snapshot_change_ignores_sub_mb_rss_jitter_and_skips_escaped_usage() {
        let panes = HashMap::new();
        let prev = (panes.clone(), 100);
        assert!(!snapshot_changed(Some(&prev), &Snapshot { panes: panes.clone(), rss_kb: 100 * 1024 + 200 }));
        assert!(snapshot_changed(Some(&prev), &Snapshot { panes, rss_kb: 102 * 1024 }));
        assert!(!has_usage_field(br#"{"type":"user","message":{"content":"let s = \"usage\": 1;"}}"#));
        assert!(has_usage_field(br#"{"message":{"usage": {"input_tokens":5}}}"#));
    }

    #[test]
    fn read_incremental_survives_invalid_utf8_and_evicts_stale_files() {
        let dir = std::env::temp_dir().join(format!("nictalope-utf8-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("bad.jsonl");
        let ok1 = br#"{"requestId":"r1","message":{"id":"m1","model":"x","usage":{"input_tokens":10,"output_tokens":5}}}"#;
        let ok2 = br#"{"requestId":"r2","message":{"id":"m2","model":"x","usage":{"input_tokens":20,"output_tokens":7}}}"#;
        let mut raw = Vec::new();
        raw.extend_from_slice(ok1);
        raw.push(b'\n');
        raw.extend_from_slice(b"{\"bad\":\"\xff\"}\n");
        raw.extend_from_slice(ok2);
        raw.push(b'\n');
        std::fs::write(&f, &raw).unwrap();
        let mut u = FileUsage::default();
        read_incremental(&f, &mut u);
        assert_eq!(u.total, 42);
        assert_eq!(u.offset, raw.len() as u64);

        let mut cache = UsageCache::default();
        cache.begin_tick();
        cache.files.insert(f.clone(), FileUsage { last_tick: cache.tick, ..Default::default() });
        for _ in 0..=STALE_TICKS + 1 {
            cache.begin_tick();
        }
        cache.evict_stale();
        assert!(cache.files.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
