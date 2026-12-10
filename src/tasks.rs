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
//!   only offers that once GitHub says the PR was merged, or when the person ticks it.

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

/// The saved tasks; a missing, broken or other-version file has none.
pub fn load_from(path: &Path) -> Vec<Task> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Store>(&s).ok())
        .filter(|s| s.version == STORE_VERSION)
        .map(|s| s.tasks)
        .unwrap_or_default()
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

/// The commands that make the task's worktree.
pub fn create_plan(repo: &Path, path: &Path, branch: &str, base: &str) -> Vec<GitCmd> {
    vec![GitCmd::new(repo, &["worktree", "add", "-b", branch, &path.to_string_lossy(), base])]
}

/// The files of `copy` that exist in the repo and not in the worktree: (from, to).
pub fn copies(repo: &Path, path: &Path, copy: &[String]) -> Vec<(PathBuf, PathBuf)> {
    copy.iter()
        .map(|c| c.trim())
        .filter(|c| !c.is_empty() && !Path::new(c).is_absolute() && !c.split(['/', '\\']).any(|p| p == ".."))
        .map(|c| (repo.join(c), path.join(c)))
        .filter(|(from, to)| from.is_file() && !to.exists())
        .collect()
}

/// Makes the worktree and copies the files. If the worktree was made but a copy fails, the task
/// still exists (the error says which file).
pub fn create(repo: &Path, path: &Path, branch: &str, base: &str, copy: &[String]) -> Result<Vec<String>, String> {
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
        std::fs::copy(&from, &to).map_err(|e| format!("{}: {e}", from.display()))?;
        copied.push(to.strip_prefix(path).unwrap_or(&to).to_string_lossy().into_owned());
    }
    Ok(copied)
}

/// The commands that archive a task: remove its worktree (`--force` only if asked) and, if asked,
/// its local branch.
pub fn archive_plan(t: &Task, force: bool, delete_branch: bool) -> Vec<GitCmd> {
    let path = t.path.to_string_lossy();
    let mut out = Vec::new();
    if t.path.exists() {
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&path);
        out.push(GitCmd::new(&t.repo, &args));
    } else {
        out.push(GitCmd::new(&t.repo, &["worktree", "prune"]));
    }
    if delete_branch && crate::attempts::branch_exists(&t.repo, &t.branch) {
        out.push(GitCmd::new(&t.repo, &["branch", "-D", &t.branch]));
    }
    out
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

/// The PR of a branch if it was merged (`gh pr view <branch>`).
pub fn merged_pr(repo: &Path, branch: &str, env: &[(String, String)]) -> Option<Merged> {
    let out = crate::ship::gh(repo, &["pr", "view", branch, "--json", "state,number,url"], env).ok()?;
    parse_merged(&out)
}

fn parse_merged(json: &str) -> Option<Merged> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    (v["state"].as_str() == Some("MERGED"))
        .then(|| Merged { number: v["number"].as_u64().unwrap_or(0), url: v["url"].as_str().unwrap_or("").to_string() })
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
        let shown: Vec<String> = archive_plan(&t, true, false).iter().map(GitCmd::display).collect();
        // The path is quoted the way the platform needs (Windows paths carry `\`).
        let remove = GitCmd::new(Path::new("/r"), &["worktree", "remove", "--force", &dir.to_string_lossy()]);
        assert_eq!(shown, vec![remove.display()]);
        let gone = task(Path::new("/r"), Path::new("/no/existe"));
        assert_eq!(archive_plan(&gone, false, false)[0].display(), "git -C /r worktree prune");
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

    #[test]
    fn issue_prompt_and_merged_state() {
        assert_eq!(issue_prompt(7, "Falla", "  paso a paso \n", "https://x/7"), "Issue #7: Falla\nhttps://x/7\n\npaso a paso\n");
        assert_eq!(issue_prompt(7, "Falla", "", "u"), "Issue #7: Falla\nu\n");
        assert_eq!(
            parse_merged(r#"{"state":"MERGED","number":12,"url":"https://x/pull/12"}"#),
            Some(Merged { number: 12, url: "https://x/pull/12".into() })
        );
        assert_eq!(parse_merged(r#"{"state":"OPEN","number":12,"url":"u"}"#), None);
        assert_eq!(parse_numstat("3\t1\ta.rs\n-\t-\tb.png\n", 2), Summary { files: 4, added: 3, removed: 1 });
    }

    #[test]
    fn store_round_trips() {
        let p = std::env::temp_dir().join(format!("nictalope-tasks-{}.json", std::process::id()));
        let t = task(Path::new("/r"), Path::new("/r-tareas/x"));
        save_to(&p, std::slice::from_ref(&t));
        let back = load_from(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(back, vec![t]);
        assert!(load_from(Path::new("/no/existe.json")).is_empty());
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
        let copied = create(&repo, &path, "feat/carrito", "main", &[".env".into()]).unwrap();
        assert_eq!(copied, vec![".env".to_string()]);
        assert_eq!(main_repo(&path).map(|p| canon(&p)), Some(repo_c.clone()));
        std::fs::write(path.join("a.rs"), "fn a() {}\n").unwrap();
        let t = Task { path: path.clone(), branch: "feat/carrito".into(), ..task(&repo, &path) };
        assert_eq!(summary(&t), Some(Summary { files: 1, added: 0, removed: 0 }));
        // Dirty: a plain remove fails, --force works; the branch goes only when asked.
        assert!(crate::attempts::run_all(&archive_plan(&t, false, true)).is_err());
        crate::attempts::run_all(&archive_plan(&t, true, true)).unwrap();
        let branch_left = crate::attempts::branch_exists(&repo, "feat/carrito");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(!path.exists());
        assert!(!branch_left);
    }
}
