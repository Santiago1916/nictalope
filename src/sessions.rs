//! Monitor en segundo plano: qué corre en cada panel, en qué carpeta,
//! qué agente de IA es y cuántos tokens lleva su conversación.

use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::layout::PaneId;

#[derive(Clone, Debug, Default)]
pub struct PaneProc {
    pub cwd: Option<PathBuf>,
    /// Programa en primer plano del PTY, si no es el propio shell.
    pub foreground: Option<String>,
    /// Agente de IA detectado ("claude", "codex", "gemini", "agy"...).
    pub agent: Option<&'static str>,
    pub claude: Option<ClaudeInfo>,
}

#[derive(Clone, Debug, Default)]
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

pub fn spawn(ctx: egui::Context) -> (Targets, Receiver<Snapshot>) {
    let targets: Targets = Arc::default();
    let (tx, rx) = mpsc::channel();
    let t = targets.clone();
    std::thread::Builder::new()
        .name("nictalope-monitor".into())
        .spawn(move || {
            let mut usage = UsageCache::default();
            loop {
                let list = t.lock().map(|l| l.clone()).unwrap_or_default();
                let snap = scan(&list, &mut usage);
                if tx.send(snap).is_err() {
                    break;
                }
                ctx.request_repaint();
                std::thread::sleep(Duration::from_millis(1500));
            }
        })
        .ok();
    (targets, rx)
}

struct Proc {
    ppid: u32,
    args: String,
}

fn scan(targets: &[Target], usage: &mut UsageCache) -> Snapshot {
    let mut snap = Snapshot { rss_kb: self_rss(), ..Default::default() };
    if targets.is_empty() {
        return snap;
    }
    let procs = list_procs();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, p) in &procs {
        children.entry(p.ppid).or_default().push(*pid);
    }

    let mut cwd_pids = Vec::new();
    let mut per_pane = Vec::new();
    for t in targets {
        // El agente puede estar varios niveles bajo el shell (p. ej. shell -> node -> claude).
        let mut stack = vec![t.shell_pid];
        let mut agent: Option<(u32, &'static str)> = None;
        while let Some(pid) = stack.pop() {
            for &c in children.get(&pid).map(|v| v.as_slice()).unwrap_or(&[]) {
                stack.push(c);
                if agent.is_none()
                    && let Some(kind) = procs.get(&c).and_then(|p| agent_kind(&p.args))
                {
                    agent = Some((c, kind));
                }
            }
        }
        // Primer plano = líder del grupo dueño del TTY (no el último hijo, que suele ser un MCP).
        let foreground = t.fg_pgid.filter(|g| *g != t.shell_pid).and_then(|g| procs.get(&g)).map(|p| program_name(&p.args));
        let cwd_pid = agent.map(|(p, _)| p).unwrap_or(t.shell_pid);
        cwd_pids.push(cwd_pid);
        per_pane.push((t, cwd_pid, foreground, agent.map(|(_, k)| k)));
    }

    let cwds = cwds_of(&cwd_pids);
    for (t, cwd_pid, foreground, agent) in per_pane {
        let cwd = cwds.get(&cwd_pid).cloned();
        let claude =
            (agent == Some("claude")).then(|| usage.claude(t.claude_dir.as_deref(), cwd.as_deref(), t.session_id.as_deref()));
        snap.panes.insert(t.pane, PaneProc { cwd, foreground, agent, claude });
    }
    snap
}

fn list_procs() -> HashMap<u32, Proc> {
    let out = Command::new("ps").args(["-axo", "pid=,ppid=,args="]).output();
    let mut map = HashMap::new();
    if let Ok(out) = out {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut it = line.split_whitespace();
            let (Some(pid), Some(ppid)) = (it.next(), it.next()) else { continue };
            let (Ok(pid), Ok(ppid)) = (pid.parse(), ppid.parse()) else { continue };
            let args = it.collect::<Vec<_>>().join(" ");
            map.insert(pid, Proc { ppid, args });
        }
    }
    map
}

fn program_name(args: &str) -> String {
    let first = args.split_whitespace().next().unwrap_or("");
    let name = first.rsplit('/').next().unwrap_or(first);
    name.trim_start_matches('-').to_string()
}

/// Reconoce los CLIs de agentes más comunes (binario nativo o lanzado con node/bun/python).
fn agent_kind(args: &str) -> Option<&'static str> {
    if args.contains("@anthropic-ai/claude-code") || args.contains("claude-code/cli") {
        return Some("claude");
    }
    let name = program_name(args);
    let script = args.split_whitespace().nth(1).map(program_name).unwrap_or_default();
    let runtime = matches!(name.as_str(), "node" | "bun" | "python" | "python3");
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

fn cwds_of(pids: &[u32]) -> HashMap<u32, PathBuf> {
    let mut map = HashMap::new();
    if pids.is_empty() {
        return map;
    }
    let list = pids.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",");
    let Ok(out) = Command::new("lsof").args(["-a", "-d", "cwd", "-Fn", "-p", &list]).output() else { return map };
    let mut current = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(pid) = line.strip_prefix('p') {
            current = pid.parse::<u32>().ok();
        } else if let (Some(path), Some(pid)) = (line.strip_prefix('n'), current) {
            map.insert(pid, PathBuf::from(path));
        }
    }
    map
}

fn self_rss() -> u64 {
    let pid = std::process::id().to_string();
    Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0)
}

// ------------------------------------------------------------------ transcripts

/// Estado de lectura incremental de un transcript.
#[derive(Default)]
struct FileUsage {
    offset: u64,
    total: u64,
    seen: HashSet<String>,
    last: Option<(u64, Option<String>)>,
}

#[derive(Default)]
pub struct UsageCache {
    files: HashMap<PathBuf, FileUsage>,
}

impl UsageCache {
    /// Claude Code guarda cada conversación en ~/.claude/projects/<cwd con / y . como ->/<id>.jsonl.
    fn claude(&mut self, claude_dir: Option<&Path>, cwd: Option<&Path>, session_id: Option<&str>) -> ClaudeInfo {
        let root = claude_dir.map(Path::to_path_buf).or_else(|| dirs::home_dir().map(|h| h.join(".claude")));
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
        let u = self.files.entry(file.clone()).or_default();
        read_incremental(&file, u);
        ClaudeInfo {
            context_tokens: u.last.as_ref().map(|(c, _)| *c),
            model: u.last.as_ref().and_then(|(_, m)| m.clone()),
            session_id: sid,
            total_tokens: u.total,
        }
    }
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

/// Lee solo lo nuevo desde la última vez, hasta el último salto de línea completo.
fn read_incremental(file: &Path, u: &mut FileUsage) {
    let Ok(mut f) = std::fs::File::open(file) else { return };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len < u.offset {
        *u = FileUsage::default(); // el archivo se truncó o se reemplazó
    }
    if len == u.offset || f.seek(SeekFrom::Start(u.offset)).is_err() {
        return;
    }
    let mut reader = BufReader::new(f.by_ref().take(len - u.offset));
    let mut line = String::new();
    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else { break };
        if n == 0 || !line.ends_with('\n') {
            break; // línea a medio escribir: se relee en el próximo ciclo
        }
        u.offset += n as u64;
        if let Some(usage) = parse_usage(&line) {
            if u.seen.insert(usage.key) {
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

pub fn parse_usage(line: &str) -> Option<LineUsage> {
    if !line.contains("\"usage\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let msg = &v["message"];
    let u = &msg["usage"];
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let context = n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens");
    let key = format!("{}:{}", msg["id"].as_str().unwrap_or(""), v["requestId"].as_str().unwrap_or(""));
    Some(LineUsage { key, total: context + n("output_tokens"), context, model: msg["model"].as_str().map(str::to_string) })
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
    fn slug_matches_claude() {
        assert_eq!(slug(Path::new("/Users/a.b/Documents/x_y")), "-Users-a-b-Documents-x-y");
    }
}
