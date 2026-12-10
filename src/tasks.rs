//! Tasks: one unit of work is a git worktree with its own branch and its agent, made from a name or
//! a GitHub issue, and archived (worktree and local branch removed) when its PR is merged.
//!
//! - **Where:** `<parent>/<repo>-tareas/<slug>` (or `[tasks] dir`), with the branch
//!   `<branch_prefix><slug>` (`feat/123-slug` for an issue) from the base the dialog shows.
//! - **Ready to run:** the files in `[tasks] copy` (`.env`, `.env.local`…) are copied from the repo
//!   into the new worktree if they exist there and not in the worktree, like Orca's
//!   `.worktreeinclude`: a fresh worktree has none of the ignored files.
//! - **Nothing is lost:** the tasks live in `tasks.json` in the data folder (principle 5). The pane
//!   of a task is whichever pane is working inside its folder, so a restored pane is its pane again.
//! - **Every git command** is built as a [`GitCmd`] list first, shown in the dialog, and run after.
//!   Archiving deletes the local branch with `-D` (a squash merge leaves it "unmerged" for git) and
//!   only pre-ticks that once GitHub says a PR of this repo (not a fork) was merged after the task was
//!   made and the local branch is contained in that PR's head; otherwise only when the person ticks it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::attempts::GitCmd;
use crate::review;

/// `[tasks]` in config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TasksConfig {
    pub enabled: bool,
    /// Prefix of the branch of a new task.
    pub branch_prefix: String,
    /// Folder for the worktrees; empty: `<repo>-tareas` next to the repo.
    pub dir: String,
    /// The agent a new task starts with (a command: `claude`, `codex`, `agy`, `opencode`…).
    pub agent: String,
    /// Ignored files copied from the repo into a new worktree (relative paths).
    pub copy: Vec<String>,
    /// Ask GitHub (`gh pr view`) whether a task's PR was merged, to offer archiving it.
    pub watch_merged: bool,
}

impl Default for TasksConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            branch_prefix: "feat/".into(),
            dir: String::new(),
            agent: "claude".into(),
            copy: vec![".env".into(), ".env.local".into()],
            watch_merged: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub url: String,
}

/// The merged PR of a task.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub number: u64,
    pub url: String,
    /// The commit the PR's head was at (`headRefOid`): archiving only pre-ticks deleting the local
    /// branch when the branch is contained in it (nothing unpushed would be lost).
    #[serde(default)]
    pub head: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Task {
    pub id: u64,
    pub title: String,
    /// The main repo (not a worktree).
    pub repo: PathBuf,
    /// The task's worktree.
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
    /// The command its pane runs.
    pub agent: String,
    pub profile: Option<String>,
    pub issue: Option<Issue>,
    /// Unix seconds.
    pub created: i64,
    #[serde(default)]
    pub merged: Option<Merged>,
    /// The merge was already announced (one toast per task, also across restarts).
    #[serde(default)]
    pub announced: bool,
}

const STORE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Store {
    version: u32,
    tasks: Vec<Task>,
}

pub fn store_path() -> PathBuf {
    crate::paths::data_dir().join("tasks.json")
}

/// Saves the tasks (atomic and private: it has paths and issue titles).
pub fn save_to(path: &Path, tasks: &[Task]) {
    let store = Store { version: STORE_VERSION, tasks: tasks.to_vec() };
    if let Ok(json) = serde_json::to_string_pretty(&store) {
        crate::state::write_private(path, &json);
    }
}

/// The saved tasks, and whether the file is there but could not be read (broken or another
/// version): such a file is set aside with [`set_aside`] before anything is saved over it.
pub fn load_from(path: &Path) -> (Vec<Task>, bool) {
    let Ok(text) = std::fs::read_to_string(path) else { return (Vec::new(), path.exists()) };
    match serde_json::from_str::<Store>(&text) {
        Ok(s) if s.version == STORE_VERSION => (s.tasks, false),
        _ => (Vec::new(), true),
    }
}

/// Renames an unreadable store to `<name>.bak-<unix>` so saving does not lose its records.
pub fn set_aside(path: &Path, now: i64) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let to = path.with_file_name(format!("{name}.bak-{now}"));
    std::fs::rename(path, &to).ok().map(|_| to)
}

/// Task ids: increasing and never reused within a run, even when two tasks are made in the same
/// second (the dialog and the API share it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IdCounter(u64);

impl IdCounter {
    /// Starts above every id in `ids` and above `now` (unix seconds).
    pub fn new(ids: impl IntoIterator<Item = u64>, now: u64) -> Self {
        Self(ids.into_iter().max().unwrap_or(0).max(now))
    }

    pub fn next(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
}

/// `canonicalize` without Windows' verbatim prefix (`\\?\C:\x` is `C:\x`), so it compares with
/// the plain paths panes report; the path itself when it can't be resolved.
pub fn canonical(p: &Path) -> PathBuf {
    let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if cfg!(windows) { PathBuf::from(strip_verbatim(&c.to_string_lossy())) } else { c }
}

/// `\\?\C:\x` → `C:\x`, `\\?\UNC\srv\share` → `\\srv\share`; anything else as is.
fn strip_verbatim(s: &str) -> String {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\").filter(|r| r.as_bytes().get(1) == Some(&b':')) {
        rest.to_string()
    } else {
        s.to_string()
    }
}

/// The main repo of `dir`, also from inside a worktree (`--git-common-dir`).
pub fn main_repo(dir: &Path) -> Option<PathBuf> {
    let root = review::repo_root(dir)?;
    let common = review::git(&root, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    let common = PathBuf::from(common.trim());
    match common.file_name() {
        Some(n) if n == ".git" => common.parent().map(Path::to_path_buf),
        _ => Some(root),
    }
}

/// Where the worktrees of `repo`'s tasks go.
pub fn tasks_dir(repo: &Path, cfg_dir: &str) -> PathBuf {
    let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into());
    if cfg_dir.trim().is_empty() {
        repo.parent().unwrap_or(repo).join(format!("{name}-tareas"))
    } else {
        crate::profiles::expand(cfg_dir.trim()).join(name)
    }
}

/// The branch of a new task: `feat/slug`, or `feat/123-slug` from an issue.
pub fn branch_for(prefix: &str, slug: &str, issue: Option<u64>) -> String {
    match issue {
        Some(n) => format!("{prefix}{n}-{slug}"),
        None => format!("{prefix}{slug}"),
    }
}

/// The slug of a title (folder and branch).
pub fn slug(title: &str) -> String {
    if title.chars().any(char::is_alphanumeric) { crate::attempts::slug(title) } else { "tarea".into() }
}

/// A slug whose folder and branch are both free (`x`, `x-2`, `x-3`…).
pub fn free_slug(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..100).map(|n| format!("{base}-{n}")).find(|s| !taken(s)).unwrap_or_else(|| format!("{base}-{}", std::process::id()))
}

/// The base a new task starts from: the remote's default branch if git knows it, else HEAD's branch.
pub fn default_base(repo: &Path) -> String {
    let remote_head = review::git(repo, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).ok();
    if let Some(r) = remote_head.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return r;
    }
    crate::attempts::current_branch(repo).unwrap_or_else(|| "HEAD".into())
}

/// The commands that make the task's worktree (`--` keeps the path and base from being read as options).
pub fn create_plan(repo: &Path, path: &Path, branch: &str, base: &str) -> Vec<GitCmd> {
    vec![GitCmd::new(repo, &["worktree", "add", "-b", branch, "--", &path.to_string_lossy(), base])]
}

/// A base that could only be a revision, not an option or junk (it may come from an agent).
pub fn check_base(base: &str) -> Result<(), String> {
    if base.is_empty() {
        return Err("falta la base de la tarea".into());
    }
    if base.starts_with('-') || base.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("«{base}» no es una base válida (una rama, tag o commit)"));
    }
    Ok(())
}

/// [`check_base`], and that git resolves it to a commit of `repo`.
pub fn verify_base(repo: &Path, base: &str) -> Result<(), String> {
    check_base(base)?;
    review::git(repo, &["rev-parse", "--verify", "--quiet", &format!("{base}^{{commit}}")])
        .map(|_| ())
        .map_err(|_| format!("«{base}» no es una rama, tag o commit de este repo"))
}

/// A sliding-window rate limit: records `now` and says yes while fewer than `max` were recorded in
/// the last `window`.
pub fn within_rate(
    stamps: &mut Vec<std::time::Instant>,
    now: std::time::Instant,
    max: usize,
    window: std::time::Duration,
) -> bool {
    stamps.retain(|t| now.saturating_duration_since(*t) < window);
    if stamps.len() >= max {
        return false;
    }
    stamps.push(now);
    true
}

/// The files of `copy` that exist in the repo and not in the worktree: (from, to). A destination
/// that is, or sits under, a symlink inside the worktree is skipped (a checked-in link would send the
/// copy outside it).
pub fn copies(repo: &Path, path: &Path, copy: &[String]) -> Vec<(PathBuf, PathBuf)> {
    copy.iter()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty() && !Path::new(c).is_absolute() && !c.split(['/', '\\']).any(|p| p == ".."))
        .map(|c| (repo.join(c), path.join(c)))
        .filter(|(from, to)| from.is_file() && std::fs::symlink_metadata(to).is_err() && !through_symlink(path, to))
        .collect()
}

/// Whether `to` or one of its folders below `root` is a symlink.
fn through_symlink(root: &Path, to: &Path) -> bool {
    to.ancestors()
        .take_while(|a| *a != root && a.starts_with(root))
        .any(|a| std::fs::symlink_metadata(a).is_ok_and(|m| m.file_type().is_symlink()))
}

/// Copies `from` to a new file `to` (never over an existing file or through a link put there).
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    std::io::copy(&mut src, &mut dst)?;
    if let Ok(m) = src.metadata() {
        let _ = dst.set_permissions(m.permissions());
    }
    Ok(())
}

/// Makes the worktree and copies the files. If the worktree was made but a copy fails, the task
/// still exists (the error says which file).
pub fn create(repo: &Path, path: &Path, branch: &str, base: &str, copy: &[String]) -> Result<Vec<String>, String> {
    verify_base(repo, base)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    for c in create_plan(repo, path, branch, base) {
        c.run()?;
    }
    let mut copied = Vec::new();
    for (from, to) in copies(repo, path, copy) {
        if let Some(dir) = to.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if through_symlink(path, &to) {
            continue;
        }
        copy_new(&from, &to).map_err(|e| format!("{}: {e}", from.display()))?;
        copied.push(to.strip_prefix(path).unwrap_or(&to).to_string_lossy().into_owned());
    }
    Ok(copied)
}

/// What the archive confirmation needs from git, read once off the UI thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArchivePrep {
    /// The worktree has uncommitted changes.
    pub dirty: bool,
    pub path_exists: bool,
    pub branch_exists: bool,
    /// The local branch is contained in the merged PR's head (deleting it loses nothing).
    pub in_merged_pr: bool,
}

pub fn archive_prep(t: &Task) -> ArchivePrep {
    let path_exists = t.path.exists();
    let branch_exists = crate::attempts::branch_exists(&t.repo, &t.branch);
    let in_merged_pr = branch_exists
        && t.merged.as_ref().is_some_and(|m| {
            !m.head.is_empty() && review::git(&t.repo, &["merge-base", "--is-ancestor", &t.branch, &m.head]).is_ok()
        });
    ArchivePrep { dirty: t.path.is_dir() && crate::attempts::is_dirty(&t.path), path_exists, branch_exists, in_merged_pr }
}

/// The commands that archive a task: remove its worktree (`--force` only if asked) and, if asked,
/// its local branch.
pub fn archive_plan(t: &Task, prep: &ArchivePrep, force: bool, delete_branch: bool) -> Vec<GitCmd> {
    let path = t.path.to_string_lossy();
    let mut out = Vec::new();
    if prep.path_exists {
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&path);
        out.push(GitCmd::new(&t.repo, &args));
    } else {
        out.push(GitCmd::new(&t.repo, &["worktree", "prune"]));
    }
    if delete_branch && prep.branch_exists {
        out.push(GitCmd::new(&t.repo, &["branch", "-D", &t.branch]));
    }
    out
}

/// Runs the archive commands; `worktree remove` is tried `tries` times `pause` apart, since the
/// closed pane's process may still be leaving the folder (Windows refuses to remove it meanwhile).
pub fn run_archive(cmds: &[GitCmd], tries: u32, pause: std::time::Duration) -> Result<(), String> {
    for c in cmds {
        let retry = c.args.first().is_some_and(|a| a == "worktree") && c.args.get(1).is_some_and(|a| a == "remove");
        let mut left = if retry { tries.max(1) } else { 1 };
        loop {
            left -= 1;
            match c.run() {
                Ok(_) => break,
                Err(e) if left == 0 => return Err(e),
                Err(_) => std::thread::sleep(pause),
            }
        }
    }
    Ok(())
}

/// The first prompt of a task made from an issue.
pub fn issue_prompt(number: u64, title: &str, body: &str, url: &str) -> String {
    let body = body.trim();
    let mut out = format!("Issue #{number}: {title}\n{url}\n");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    out
}

/// One open issue for the picker.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct IssueRow {
    pub number: u64,
    pub title: String,
    pub url: String,
}

/// The open issues of the repo (`gh issue list`), with the pane profile's environment.
pub fn list_issues(repo: &Path, env: &[(String, String)]) -> Result<Vec<IssueRow>, String> {
    let out = crate::ship::gh(repo, &["issue", "list", "--state", "open", "--limit", "100", "--json", "number,title,url"], env)?;
    serde_json::from_str(&out).map_err(|e| e.to_string())
}

/// Title, body and URL of an issue (`gh issue view`).
pub fn view_issue(repo: &Path, number: u64, env: &[(String, String)]) -> Result<(String, String, String), String> {
    let n = number.to_string();
    let out = crate::ship::gh(repo, &["issue", "view", &n, "--json", "title,body,url"], env)?;
    let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Ok((s("title"), s("body"), s("url")))
}

/// The PR of a branch if it was merged (`gh pr view <branch>`) and it is the task's: from this repo
/// (not a fork with a branch of the same name) and merged after the task was made (not an old PR of a
/// reused branch name).
pub fn merged_pr(repo: &Path, branch: &str, created: i64, env: &[(String, String)]) -> Option<Merged> {
    let fields = "state,number,url,mergedAt,headRefOid,isCrossRepository";
    let out = crate::ship::gh(repo, &["pr", "view", branch, "--json", fields], env).ok()?;
    parse_merged(&out, created)
}

fn parse_merged(json: &str, created: i64) -> Option<Merged> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let merged_at = v["mergedAt"].as_str().and_then(crate::metrics::parse_ts)?;
    let ours = v["state"].as_str() == Some("MERGED") && v["isCrossRepository"].as_bool() == Some(false);
    (ours && merged_at > created).then(|| Merged {
        number: v["number"].as_u64().unwrap_or(0),
        url: v["url"].as_str().unwrap_or("").to_string(),
        head: v["headRefOid"].as_str().unwrap_or("").to_string(),
    })
}

/// Most of a diff the phone gets (a regenerated lockfile would not fit a screen anyway).
const PHONE_DIFF_MAX: usize = 200 * 1024;

/// The task's diff for the phone: recent commits, the diff against where it branched off (committed
/// and not), and the new files; secrets masked when `mask`.
pub fn phone_diff(t: &Task, mask: bool) -> serde_json::Value {
    let clean = |s: String| if mask { crate::secrets_guard::redact(&s) } else { s };
    if !t.path.is_dir() {
        return serde_json::json!({"type": "task_diff", "task": t.id, "error": "la carpeta de la tarea ya no está"});
    }
    let base = review::git(&t.path, &["merge-base", &t.base, "HEAD"]).ok().map(|s| s.trim().to_string());
    let base = base.filter(|s| !s.is_empty()).unwrap_or_else(|| "HEAD".into());
    let commits: Vec<String> = review::git(&t.path, &["log", "--oneline", "-n", "20", &format!("{base}..HEAD")])
        .unwrap_or_default()
        .lines()
        .map(|l| clean(l.to_string()))
        .collect();
    let mut diff = review::git(&t.path, &["diff", "--no-color", &base]).unwrap_or_default();
    let truncated = diff.len() > PHONE_DIFF_MAX;
    if truncated {
        let mut cut = PHONE_DIFF_MAX;
        while !diff.is_char_boundary(cut) {
            cut -= 1;
        }
        diff.truncate(cut);
    }
    let new: Vec<String> = review::git(&t.path, &["ls-files", "--others", "--exclude-standard"])
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    serde_json::json!({
        "type": "task_diff", "task": t.id, "title": t.title, "branch": t.branch,
        "commits": commits, "diff": clean(diff), "truncated": truncated, "untracked": new,
    })
}

/// The task's diff against where it branched off: files, lines added and removed (committed and not).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

pub fn summary(t: &Task) -> Option<Summary> {
    if !t.path.is_dir() {
        return None;
    }
    let base = review::git(&t.path, &["merge-base", &t.base, "HEAD"]).ok().map(|s| s.trim().to_string());
    let base = base.filter(|s| !s.is_empty()).unwrap_or_else(|| "HEAD".into());
    let numstat = review::git(&t.path, &["diff", "--numstat", &base]).ok()?;
    let untracked = review::git(&t.path, &["ls-files", "--others", "--exclude-standard"]).ok()?;
    Some(parse_numstat(&numstat, untracked.lines().filter(|l| !l.is_empty()).count()))
}

fn parse_numstat(out: &str, untracked: usize) -> Summary {
    let mut s = Summary { files: untracked, ..Default::default() };
    for l in out.lines() {
        let mut it = l.split('\t');
        let (Some(a), Some(r)) = (it.next(), it.next()) else { continue };
        s.files += 1;
        s.added += a.parse::<usize>().unwrap_or(0);
        s.removed += r.parse::<usize>().unwrap_or(0);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(repo: &Path, path: &Path) -> Task {
        Task {
            id: 1,
            title: "Arreglar el carrito".into(),
            repo: repo.to_path_buf(),
            path: path.to_path_buf(),
            branch: "feat/arreglar-el-carrito".into(),
            base: "main".into(),
            agent: "claude".into(),
            profile: None,
            issue: None,
            created: 0,
            merged: None,
            announced: false,
        }
    }

    #[test]
    fn names_folders_and_branches() {
        let repo = Path::new("/src/tienda");
        assert_eq!(tasks_dir(repo, ""), PathBuf::from("/src/tienda-tareas"));
        assert_eq!(tasks_dir(repo, "/w"), PathBuf::from("/w/tienda"));
        assert_eq!(branch_for("feat/", "carrito", None), "feat/carrito");
        assert_eq!(branch_for("fix/", "carrito", Some(42)), "fix/42-carrito");
        assert_eq!(slug("¡!"), "tarea");
        assert_eq!(free_slug("x", |s| s == "x" || s == "x-2"), "x-3");
    }

    #[test]
    fn archive_plan_force_and_branch_only_when_asked() {
        let dir = std::env::temp_dir();
        let t = task(Path::new("/r"), &dir);
        let here = ArchivePrep { path_exists: true, ..Default::default() };
        let shown: Vec<String> = archive_plan(&t, &here, true, true).iter().map(GitCmd::display).collect();
        // The path is quoted the way the platform needs (Windows paths carry `\`).
        let remove = GitCmd::new(Path::new("/r"), &["worktree", "remove", "--force", &dir.to_string_lossy()]);
        assert_eq!(shown, vec![remove.display()]);
        let gone = task(Path::new("/r"), Path::new("/no/existe"));
        let prep = ArchivePrep { branch_exists: true, ..Default::default() };
        let shown: Vec<String> = archive_plan(&gone, &prep, false, true).iter().map(GitCmd::display).collect();
        assert_eq!(shown, vec!["git -C /r worktree prune".to_string(), "git -C /r branch -D feat/arreglar-el-carrito".into()]);
    }

    #[test]
    fn strips_the_windows_verbatim_prefix() {
        assert_eq!(strip_verbatim(r"\\?\C:\src\tienda"), r"C:\src\tienda");
        assert_eq!(strip_verbatim(r"\\?\UNC\srv\share\x"), r"\\srv\share\x");
        assert_eq!(strip_verbatim(r"\\?\Volume{abc}\x"), r"\\?\Volume{abc}\x");
        assert_eq!(strip_verbatim("/src/tienda"), "/src/tienda");
        let tmp = std::env::temp_dir();
        assert!(!canonical(&tmp).to_string_lossy().starts_with(r"\\?\"));
    }

    #[test]
    fn bases_must_be_revisions() {
        assert!(check_base("main").is_ok() && check_base("origin/main").is_ok() && check_base("v1.2^").is_ok());
        for bad in ["", "--upload-pack=x", "-b", "main dev", "a\nb"] {
            assert!(check_base(bad).is_err(), "{bad:?}");
        }
        let shown: Vec<String> =
            create_plan(Path::new("/r"), Path::new("/w/x"), "feat/x", "main").iter().map(GitCmd::display).collect();
        assert_eq!(shown, vec!["git -C /r worktree add -b feat/x -- /w/x main".to_string()]);
    }

    #[test]
    fn rate_limit_slides() {
        use std::time::{Duration, Instant};
        let (t0, window) = (Instant::now(), Duration::from_secs(600));
        let mut stamps = Vec::new();
        for i in 0..5 {
            assert!(within_rate(&mut stamps, t0 + Duration::from_secs(i), 5, window));
        }
        assert!(!within_rate(&mut stamps, t0 + Duration::from_secs(10), 5, window));
        assert_eq!(stamps.len(), 5, "a refused one isn't counted");
        // Once the first falls out of the window, there is room for one more.
        assert!(within_rate(&mut stamps, t0 + Duration::from_secs(600), 5, window));
        assert!(!within_rate(&mut stamps, t0 + Duration::from_secs(600), 5, window));
    }

    #[test]
    fn ids_never_repeat_in_the_same_second() {
        let mut ids = IdCounter::new([5, 1_000_000_010], 1_000_000_000);
        assert_eq!((ids.next(), ids.next()), (1_000_000_011, 1_000_000_012));
        let mut fresh = IdCounter::new([], 1_000_000_000);
        assert_eq!(fresh.next(), 1_000_000_001);
    }

    #[test]
    fn copies_skip_missing_existing_and_escapes() {
        let tmp = std::env::temp_dir().join(format!("nictalope-tasks-copy-{}", std::process::id()));
        let (repo, wt) = (tmp.join("repo"), tmp.join("wt"));
        std::fs::create_dir_all(repo.join("cfg")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(repo.join(".env"), "A=1").unwrap();
        std::fs::write(repo.join("cfg/local.toml"), "x").unwrap();
        std::fs::write(repo.join(".env.local"), "B=2").unwrap();
        std::fs::write(wt.join(".env.local"), "ya").unwrap();
        let list: Vec<String> =
            [".env", ".env.local", "cfg/local.toml", "falta", "../fuera", "/etc/passwd"].map(String::from).to_vec();
        let got: Vec<PathBuf> = copies(&repo, &wt, &list).into_iter().map(|(_, to)| to).collect();
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(got, vec![wt.join(".env"), wt.join("cfg/local.toml")]);
    }

    #[cfg(unix)]
    #[test]
    fn copies_never_follow_a_symlink_in_the_worktree() {
        let tmp = std::env::temp_dir().join(format!("nictalope-tasks-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (repo, wt, outside) = (tmp.join("repo"), tmp.join("wt"), tmp.join("outside"));
        for d in [repo.join("cfg"), wt.clone(), outside.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        for f in [".env", ".env.local", "cfg/local.toml", "ok"] {
            std::fs::write(repo.join(f), "x").unwrap();
        }
        // A checked-in link as the file itself (dangling) and as a folder on the way.
        std::os::unix::fs::symlink(outside.join("env"), wt.join(".env")).unwrap();
        std::os::unix::fs::symlink(&outside, wt.join("cfg")).unwrap();
        let list: Vec<String> = [".env", "cfg/local.toml", "ok"].map(String::from).to_vec();
        let got: Vec<PathBuf> = copies(&repo, &wt, &list).into_iter().map(|(_, to)| to).collect();
        assert_eq!(got, vec![wt.join("ok")]);
        // Even a link that shows up after the plan is not written through.
        std::fs::write(outside.join("taken"), "mine").unwrap();
        std::os::unix::fs::symlink(outside.join("taken"), wt.join(".env.local")).unwrap();
        assert!(copy_new(&repo.join(".env.local"), &wt.join(".env.local")).is_err());
        let untouched = std::fs::read_to_string(outside.join("taken")).unwrap();
        let leaked = outside.join("env").exists() || outside.join("local.toml").exists();
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(untouched, "mine");
        assert!(!leaked);
    }

    #[test]
    fn issue_prompt_and_merged_state() {
        assert_eq!(issue_prompt(7, "Falla", "  paso a paso \n", "https://x/7"), "Issue #7: Falla\nhttps://x/7\n\npaso a paso\n");
        assert_eq!(issue_prompt(7, "Falla", "", "u"), "Issue #7: Falla\nu\n");
        let pr = |state: &str, at: &str, fork: bool| {
            format!(
                r#"{{"state":"{state}","number":12,"url":"https://x/pull/12","mergedAt":"{at}","headRefOid":"abc","isCrossRepository":{fork}}}"#
            )
        };
        let created = crate::metrics::parse_ts("2026-12-01T10:00:00Z").unwrap();
        assert_eq!(
            parse_merged(&pr("MERGED", "2026-12-02T09:30:00Z", false), created),
            Some(Merged { number: 12, url: "https://x/pull/12".into(), head: "abc".into() })
        );
        // Not merged, from a fork with the same branch name, or an old PR of a reused branch name.
        assert_eq!(parse_merged(&pr("OPEN", "", false), created), None);
        assert_eq!(parse_merged(&pr("MERGED", "2026-12-02T09:30:00Z", true), created), None);
        assert_eq!(parse_merged(&pr("MERGED", "2026-11-30T09:30:00Z", false), created), None);
        assert_eq!(parse_merged(r#"{"state":"MERGED","number":12,"url":"u"}"#, 0), None);
        assert_eq!(parse_numstat("3\t1\ta.rs\n-\t-\tb.png\n", 2), Summary { files: 4, added: 3, removed: 1 });
    }

    #[test]
    fn store_round_trips() {
        let p = std::env::temp_dir().join(format!("nictalope-tasks-{}.json", std::process::id()));
        let t = task(Path::new("/r"), Path::new("/r-tareas/x"));
        save_to(&p, std::slice::from_ref(&t));
        let back = load_from(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(back, (vec![t], false));
        assert_eq!(load_from(Path::new("/no/existe.json")), (Vec::new(), false));
    }

    #[test]
    fn a_broken_store_is_set_aside_not_overwritten() {
        let p = std::env::temp_dir().join(format!("nictalope-tasks-broken-{}.json", std::process::id()));
        std::fs::write(&p, r#"{"version":99,"tasks":[]}"#).unwrap();
        assert_eq!(load_from(&p), (Vec::new(), true));
        let bak = set_aside(&p, 1234).unwrap();
        let kept = std::fs::read_to_string(&bak).unwrap_or_default();
        let _ = std::fs::remove_file(&bak);
        assert!(bak.to_string_lossy().ends_with(".json.bak-1234"));
        assert!(kept.contains("99") && !p.exists());
    }

    #[test]
    fn creates_a_worktree_with_copies_and_archives_it() {
        let tmp = std::env::temp_dir().join(format!("nictalope-tasks-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let repo = tmp.join("tienda");
        std::fs::create_dir_all(&repo).unwrap();
        if review::git(&repo, &["init", "-q", "-b", "main"]).is_err() {
            return;
        }
        std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(repo.join(".env"), "SECRETO=1\n").unwrap();
        let commit =
            ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        review::git(&repo, &["add", ".gitignore"]).unwrap();
        review::git(&repo, &[&commit[..], &["commit", "-q", "-m", "base"]].concat()).unwrap();
        // git prints `C:/…` on Windows and can't take a `\\?\` path: hand it the plain path and
        // compare canonical ones.
        let canon = |p: &Path| p.canonicalize().unwrap();
        let repo_c = canon(&repo);
        assert_eq!(main_repo(&repo).map(|p| canon(&p)), Some(repo_c.clone()));
        let path = tasks_dir(&repo, "").join("carrito");
        assert!(create(&repo, &path, "feat/x", "no-existe", &[]).is_err() && !path.exists());
        assert!(verify_base(&repo, "main").is_ok());
        let copied = create(&repo, &path, "feat/carrito", "main", &[".env".into()]).unwrap();
        assert_eq!(copied, vec![".env".to_string()]);
        assert_eq!(main_repo(&path).map(|p| canon(&p)), Some(repo_c.clone()));
        std::fs::write(path.join("a.rs"), "fn a() {}\n").unwrap();
        let t = Task { path: path.clone(), branch: "feat/carrito".into(), ..task(&repo, &path) };
        assert_eq!(summary(&t), Some(Summary { files: 1, added: 0, removed: 0 }));
        // Dirty: a plain remove fails, --force works; the branch goes only when asked.
        let prep = archive_prep(&t);
        assert!(prep.dirty && prep.branch_exists && !prep.in_merged_pr);
        // Merged with the branch's commit as the PR head: deleting the branch loses nothing.
        let head = review::git(&repo, &["rev-parse", "feat/carrito"]).unwrap().trim().to_string();
        let merged = Merged { number: 1, url: String::new(), head };
        assert!(archive_prep(&Task { merged: Some(merged), ..t.clone() }).in_merged_pr);
        let pause = std::time::Duration::from_millis(1);
        assert!(run_archive(&archive_plan(&t, &prep, false, true), 2, pause).is_err());
        run_archive(&archive_plan(&t, &prep, true, true), 2, pause).unwrap();
        let branch_left = crate::attempts::branch_exists(&repo, "feat/carrito");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(!path.exists());
        assert!(!branch_left);
    }
}
