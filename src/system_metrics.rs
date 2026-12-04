//! Live system, storage, and session metrics for the day-to-day right-side inspector panel.
//! Samples RAM/CPU via `sysinfo` and disk usage (Níctalope `data_dir` + open project roots and
//! heavy build/cache folders like `target/` or `node_modules/`) on a background thread so the UI
//! never stalls.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::Deserialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::layout::PaneId;

/// Configuration for the right-side system & storage metrics panel (`[system_metrics]`).
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SystemMetricsConfig {
    /// Show the quick toggle button next to Browser and Notes in the status bar.
    pub enabled: bool,
    /// Preferred width of the right-side inspector when this tab is active.
    pub width: f32,
}

impl Default for SystemMetricsConfig {
    fn default() -> Self {
        Self { enabled: true, width: 400.0 }
    }
}

/// Safe, regenerable or temporary items inside `data_dir` that can be cleaned from the UI.
const CLEANABLE_DATA_ITEMS: &[&str] = &["pasted-images", "metrics-index.json", "flight", "voice"];

/// Well-known heavy build/dependency folders checked inside each open project root.
const HEAVY_PROJECT_DIRS: &[&str] = &["target", "node_modules", ".next", "dist", "build", ".venv", ".git"];

/// Maximum directory entries walked per project scan to keep background disk scans snappy.
const MAX_ENTRIES_PER_PROJECT: usize = 250_000;

/// Maximum directory entries walked inside Níctalope's own `data_dir`.
const MAX_ENTRIES_DATA_DIR: usize = 80_000;

/// Snapshot of an open pane sent from the UI thread to the background sampler.
#[derive(Clone, Debug)]
pub struct PaneInput {
    pub pane_id: PaneId,
    pub label: String,
    pub agent: Option<String>,
    pub shell_pid: Option<u32>,
    pub cwd: Option<PathBuf>,
    pub working: bool,
}

/// Live RAM/CPU usage of one open pane (its shell + all descendant processes).
#[derive(Clone, Debug)]
pub struct PaneUsage {
    pub pane_id: PaneId,
    pub label: String,
    pub agent: Option<String>,
    pub pid: Option<u32>,
    pub mem_bytes: u64,
    pub cpu_pct: f32,
    pub process_count: usize,
    pub working: bool,
}

/// One top-level file or folder inside Níctalope's `data_dir`.
#[derive(Clone, Debug)]
pub struct StorageEntry {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub cleanable: bool,
    pub is_dir: bool,
}

/// A heavy build/cache subfolder (e.g. `target`, `node_modules`) inside an open project.
#[derive(Clone, Debug)]
pub struct HeavyFolder {
    pub name: &'static str,
    pub path: PathBuf,
    pub bytes: u64,
}

/// Disk footprint of an open project directory.
#[derive(Clone, Debug)]
pub struct ProjectDisk {
    pub name: String,
    pub path: PathBuf,
    pub total_bytes: u64,
    pub heavy: Vec<HeavyFolder>,
    pub truncated: bool,
    /// The sibling `<project>-intentos` folder with its attempt worktrees, if there is one.
    pub attempts: Option<AttemptsDisk>,
}

/// Size of a project's `<project>-intentos` folder (outside the project, so not in its total).
#[derive(Clone, Debug)]
pub struct AttemptsDisk {
    pub path: PathBuf,
    pub bytes: u64,
    pub truncated: bool,
}

/// The project's attempts folder and its size; a link or a missing folder is none.
fn attempts_disk(root: &Path) -> Option<AttemptsDisk> {
    let path = crate::attempts::attempts_dir(root);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_dir() {
        return None;
    }
    let (bytes, truncated) = dir_size_bounded(&path, MAX_ENTRIES_PER_PROJECT);
    Some(AttemptsDisk { path, bytes, truncated })
}

/// Free/total space on the disk volume hosting `data_dir`.
#[derive(Clone, Copy, Debug)]
pub struct DiskVolume {
    pub available_bytes: u64,
    pub total_bytes: u64,
}

/// Complete snapshot rendered by the right-side System & Storage metrics panel.
#[derive(Clone, Debug, Default)]
pub struct SystemSnapshot {
    pub app_mem_bytes: u64,
    pub app_cpu_pct: f32,
    pub panes_mem_bytes: u64,
    pub panes_cpu_pct: f32,
    pub sys_total_mem_bytes: u64,
    pub sys_used_mem_bytes: u64,
    pub panes: Vec<PaneUsage>,
    pub data_dir: PathBuf,
    pub data_total_bytes: u64,
    pub data_entries: Vec<StorageEntry>,
    pub projects: Vec<ProjectDisk>,
    pub volume: Option<DiskVolume>,
    pub scanning_disk: bool,
    pub updated_at: Option<Instant>,
}

/// Background worker handle that periodically refreshes process and disk stats while the panel is open.
pub struct Monitor {
    inputs: Arc<Mutex<Vec<PaneInput>>>,
    snapshot: Arc<Mutex<SystemSnapshot>>,
    force_disk: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Monitor {
    pub fn start(ctx: egui::Context, initial_inputs: Vec<PaneInput>) -> Self {
        let data_dir = crate::config::data_dir();
        let inputs = Arc::new(Mutex::new(initial_inputs));
        let snapshot =
            Arc::new(Mutex::new(SystemSnapshot { data_dir: data_dir.clone(), scanning_disk: true, ..Default::default() }));
        let force_disk = Arc::new(AtomicBool::new(true));
        let stop = Arc::new(AtomicBool::new(false));

        let inputs_t = inputs.clone();
        let snap_t = snapshot.clone();
        let force_t = force_disk.clone();
        let stop_t = stop.clone();

        let _ = std::thread::Builder::new().name("nictalope-sysmetrics".into()).spawn(move || {
            let mut sys = System::new().ok();
            let mut last_disk: Option<Instant> = None;
            let mut cached_data_total = 0u64;
            let mut cached_data_entries = Vec::new();
            let mut cached_projects = Vec::new();
            let mut cached_volume = None;

            while !stop_t.load(Ordering::Relaxed) {
                let pane_inputs = inputs_t.lock().unwrap_or_else(|e| e.into_inner()).clone();

                // 1. Sample processes & RAM FIRST so the panel populates immediately (< 50 ms).
                let proc_snap = match sys.as_mut() {
                    Some(s) => sample_processes(s, &pane_inputs),
                    None => ProcSample::default(),
                };
                if let Ok(mut s) = snap_t.lock() {
                    s.app_mem_bytes = proc_snap.app_mem_bytes;
                    s.app_cpu_pct = proc_snap.app_cpu_pct;
                    s.panes_mem_bytes = proc_snap.panes_mem_bytes;
                    s.panes_cpu_pct = proc_snap.panes_cpu_pct;
                    s.sys_total_mem_bytes = proc_snap.sys_total_mem_bytes;
                    s.sys_used_mem_bytes = proc_snap.sys_used_mem_bytes;
                    s.panes = proc_snap.panes;
                    s.data_dir = data_dir.clone();
                    s.data_total_bytes = cached_data_total;
                    s.data_entries = cached_data_entries.clone();
                    s.projects = cached_projects.clone();
                    s.volume = cached_volume;
                    s.updated_at = Some(Instant::now());
                }
                ctx.request_repaint();

                // 2. Periodically scan disk: fast data_dir + volume first, then open projects.
                let do_disk =
                    force_t.swap(false, Ordering::Relaxed) || last_disk.is_none_or(|t| t.elapsed() >= Duration::from_secs(30));

                if do_disk && !stop_t.load(Ordering::Relaxed) {
                    if let Ok(mut s) = snap_t.lock() {
                        s.scanning_disk = true;
                    }
                    ctx.request_repaint();

                    let (dt, de) = scan_data_dir(&data_dir);
                    cached_data_total = dt;
                    cached_data_entries = de;
                    cached_volume = query_disk_volume(&data_dir);
                    if let Ok(mut s) = snap_t.lock() {
                        s.data_total_bytes = cached_data_total;
                        s.data_entries = cached_data_entries.clone();
                        s.volume = cached_volume;
                    }
                    ctx.request_repaint();

                    cached_projects = scan_open_projects(&pane_inputs);
                    last_disk = Some(Instant::now());
                    if let Ok(mut s) = snap_t.lock() {
                        s.projects = cached_projects.clone();
                        s.scanning_disk = false;
                        s.updated_at = Some(Instant::now());
                    }
                    ctx.request_repaint();
                }

                // Sleep up to 4 seconds in small increments so stop/refresh reacts immediately.
                for _ in 0..20 {
                    if stop_t.load(Ordering::Relaxed) || force_t.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        });

        Self { inputs, snapshot, force_disk, stop }
    }

    pub fn update_inputs(&self, panes: Vec<PaneInput>) {
        if let Ok(mut lock) = self.inputs.lock() {
            *lock = panes;
        }
    }

    pub fn request_disk_refresh(&self) {
        self.force_disk.store(true, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> SystemSnapshot {
        self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct ProcSample {
    app_mem_bytes: u64,
    app_cpu_pct: f32,
    panes_mem_bytes: u64,
    panes_cpu_pct: f32,
    sys_total_mem_bytes: u64,
    sys_used_mem_bytes: u64,
    panes: Vec<PaneUsage>,
}

fn sample_processes(sys: &mut System, inputs: &[PaneInput]) -> ProcSample {
    let kind = ProcessRefreshKind::nothing().with_memory().with_cpu().without_tasks();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    sys.refresh_memory();

    let me = Pid::from_u32(std::process::id());
    let (app_mem_bytes, app_cpu_pct) = sys.process(me).map(|p| (p.memory(), p.cpu_usage())).unwrap_or((0, 0.0));

    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, p) in sys.processes() {
        if let Some(parent) = p.parent() {
            children.entry(parent).or_default().push(*pid);
        }
    }

    let mut panes = Vec::with_capacity(inputs.len());
    let mut panes_mem_bytes = 0u64;
    let mut panes_cpu_pct = 0.0f32;

    for inp in inputs {
        let mut mem = 0u64;
        let mut cpu = 0.0f32;
        let mut count = 0usize;

        if let Some(root_pid) = inp.shell_pid {
            let mut stack = vec![Pid::from_u32(root_pid)];
            let mut seen = HashSet::new();
            while let Some(pid) = stack.pop() {
                if !seen.insert(pid) {
                    continue;
                }
                if let Some(proc) = sys.process(pid) {
                    mem = mem.saturating_add(proc.memory());
                    cpu += proc.cpu_usage();
                    count += 1;
                }
                if let Some(kids) = children.get(&pid) {
                    stack.extend(kids.iter().copied());
                }
            }
        }

        panes_mem_bytes = panes_mem_bytes.saturating_add(mem);
        panes_cpu_pct += cpu;
        panes.push(PaneUsage {
            pane_id: inp.pane_id,
            label: inp.label.clone(),
            agent: inp.agent.clone(),
            pid: inp.shell_pid,
            mem_bytes: mem,
            cpu_pct: cpu,
            process_count: count,
            working: inp.working,
        });
    }

    panes.sort_by_key(|a| std::cmp::Reverse(a.mem_bytes));

    ProcSample {
        app_mem_bytes,
        app_cpu_pct,
        panes_mem_bytes,
        panes_cpu_pct,
        sys_total_mem_bytes: sys.total_memory(),
        sys_used_mem_bytes: sys.used_memory(),
        panes,
    }
}

/// Scans top-level files and folders inside `data_dir` and marks safe cleanable entries.
pub fn scan_data_dir(data_dir: &Path) -> (u64, Vec<StorageEntry>) {
    let Ok(rd) = std::fs::read_dir(data_dir) else {
        return (0, Vec::new());
    };
    let mut entries = Vec::new();
    let mut total = 0u64;
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let is_dir = meta.is_dir();
        let bytes = if is_dir { dir_size_bounded(&path, MAX_ENTRIES_DATA_DIR).0 } else { meta.len() };
        total = total.saturating_add(bytes);
        let cleanable = CLEANABLE_DATA_ITEMS.contains(&name.as_str()) && bytes > 0;
        entries.push(StorageEntry { name, path, bytes, cleanable, is_dir });
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.bytes));
    (total, entries)
}

/// Scans unique project directories currently open in panes and highlights heavy build/cache folders.
fn scan_open_projects(inputs: &[PaneInput]) -> Vec<ProjectDisk> {
    let home = dirs::home_dir();
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    for inp in inputs {
        let Some(cwd) = inp.cwd.as_ref() else { continue };
        // Avoid scanning the entire $HOME or filesystem root if a shell is just sitting in ~ or /.
        if cwd.parent().is_none() || home.as_deref() == Some(cwd.as_path()) {
            continue;
        }
        let root = git_root_or_cwd(cwd);
        if home.as_deref() == Some(root.as_path()) || root.parent().is_none() {
            continue;
        }
        if seen.insert(root.clone()) {
            roots.push(root);
        }
    }

    let mut out = Vec::new();
    for root in roots.into_iter().take(8) {
        let (total_bytes, truncated) = dir_size_bounded(&root, MAX_ENTRIES_PER_PROJECT);
        let mut heavy = Vec::new();
        for &sub in HEAVY_PROJECT_DIRS {
            let p = root.join(sub);
            if let Ok(meta) = std::fs::symlink_metadata(&p)
                && meta.is_dir()
                && !meta.file_type().is_symlink()
            {
                let (bytes, _) = dir_size_bounded(&p, MAX_ENTRIES_PER_PROJECT / 2);
                if bytes >= 1024 * 1024 {
                    heavy.push(HeavyFolder { name: sub, path: p, bytes });
                }
            }
        }
        heavy.sort_by_key(|a| std::cmp::Reverse(a.bytes));
        let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
        out.push(ProjectDisk { name, attempts: attempts_disk(&root), path: root, total_bytes, heavy, truncated });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.total_bytes));
    out
}

fn git_root_or_cwd(cwd: &Path) -> PathBuf {
    let mut cur = cwd;
    loop {
        if cur.join(".git").exists() {
            return cur.to_path_buf();
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => return cwd.to_path_buf(),
        }
    }
}

/// Recursively sums file sizes under `root`, skipping symlinks and stopping at `max_entries`.
pub fn dir_size_bounded(root: &Path, max_entries: usize) -> (u64, bool) {
    let mut total = 0u64;
    let mut visited = 0usize;
    let mut truncated = false;
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > max_entries {
                truncated = true;
                return (total, truncated);
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(entry.path());
            } else if let Ok(meta) = entry.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    (total, truncated)
}

/// Safely removes a cleanable cache/temp entry inside `data_dir`. Refuses anything outside the allowlist.
pub fn clean_data_entry(data_dir: &Path, entry_path: &Path) -> Result<u64, String> {
    let Some(name) = entry_path.file_name().and_then(|n| n.to_str()) else {
        return Err("invalid path".into());
    };
    if !CLEANABLE_DATA_ITEMS.contains(&name) {
        return Err(format!("refusing to clean protected entry: {name}"));
    }
    let expected = data_dir.join(name);
    if entry_path != expected {
        return Err("path does not match data_dir entry".into());
    }
    let Ok(meta) = std::fs::symlink_metadata(&expected) else {
        return Ok(0);
    };
    if meta.file_type().is_symlink() {
        return Err("refusing to follow symlink".into());
    }
    if meta.is_dir() {
        let (bytes, _) = dir_size_bounded(&expected, MAX_ENTRIES_DATA_DIR);
        std::fs::remove_dir_all(&expected).map_err(|e| e.to_string())?;
        Ok(bytes)
    } else {
        let bytes = meta.len();
        std::fs::remove_file(&expected).map_err(|e| e.to_string())?;
        Ok(bytes)
    }
}

/// Queries available/total space on the volume containing `path` via `df -k` on Unix.
#[cfg(unix)]
fn query_disk_volume(path: &Path) -> Option<DiskVolume> {
    let target = if path.exists() { path } else { path.parent().unwrap_or_else(|| Path::new("/")) };
    let out = std::process::Command::new("df").arg("-k").arg(target).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    // `df -k`: Filesystem 1024-blocks Used Available ...
    let total_kb: u64 = cols[1].parse().ok()?;
    let avail_kb: u64 = cols[3].parse().ok()?;
    Some(DiskVolume { available_bytes: avail_kb.saturating_mul(1024), total_bytes: total_kb.saturating_mul(1024) })
}

#[cfg(not(unix))]
fn query_disk_volume(_path: &Path) -> Option<DiskVolume> {
    None
}

/// Human-readable byte size (`0 B`, `5.7 MB`, `13.1 GB`).
pub fn fmt_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Human-readable elapsed duration (`42 s`, `18 m`, `2 h 14 m`).
pub fn fmt_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} m", secs / 60)
    } else {
        format!("{} h {:02} m", secs / 3600, (secs % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes_and_elapsed() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2 KB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024 + 734_003), "5.7 MB");
        assert_eq!(fmt_bytes(13 * 1024 * 1024 * 1024), "13.0 GB");

        assert_eq!(fmt_elapsed(42), "42 s");
        assert_eq!(fmt_elapsed(125), "2 m");
        assert_eq!(fmt_elapsed(3660), "1 h 01 m");
    }

    #[test]
    fn measures_the_attempts_folder_next_to_a_project() {
        let tmp = std::env::temp_dir().join(format!("nictalope-sysmetrics-attempts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("web");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(attempts_disk(&repo).is_none());
        std::fs::create_dir_all(tmp.join("web-intentos/x-1/src")).unwrap();
        std::fs::write(tmp.join("web-intentos/x-1/src/a.rs"), vec![0u8; 3000]).unwrap();
        std::fs::write(tmp.join("web-intentos/x-1/b.txt"), vec![0u8; 100]).unwrap();
        let a = attempts_disk(&repo).unwrap();
        assert_eq!((a.path.as_path(), a.bytes, a.truncated), (tmp.join("web-intentos").as_path(), 3100, false));
        // A file with that name is not an attempts folder.
        let other = tmp.join("api");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(tmp.join("api-intentos"), b"x").unwrap();
        assert!(attempts_disk(&other).is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn clean_data_entry_only_allows_safe_items() {
        let dir = std::env::temp_dir().join(format!("nictalope-sysmetrics-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("pasted-images")).unwrap();
        std::fs::write(dir.join("pasted-images").join("a.png"), vec![0u8; 4096]).unwrap();
        std::fs::write(dir.join("state.json"), b"{}").unwrap();

        // Protected file must be refused.
        assert!(clean_data_entry(&dir, &dir.join("state.json")).is_err());
        assert!(dir.join("state.json").exists());

        // Safe cache directory is cleaned and reports freed bytes.
        let freed = clean_data_entry(&dir, &dir.join("pasted-images")).unwrap();
        assert_eq!(freed, 4096);
        assert!(!dir.join("pasted-images").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_data_dir_sorts_by_size_and_marks_cleanable() {
        let dir = std::env::temp_dir().join(format!("nictalope-sysmetrics-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("pasted-images")).unwrap();
        std::fs::write(dir.join("pasted-images").join("img.png"), vec![0u8; 2048]).unwrap();
        std::fs::write(dir.join("state.json"), vec![0u8; 512]).unwrap();

        let (total, entries) = scan_data_dir(&dir);
        assert_eq!(total, 2560);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "pasted-images");
        assert!(entries[0].cleanable);
        assert_eq!(entries[1].name, "state.json");
        assert!(!entries[1].cleanable);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
