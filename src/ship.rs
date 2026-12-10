//! Commit, push and pull request from the review (`[review] ship`).
//!
//! [`read_state`] reads what the dialog needs (branch, upstream, changed files, the repo's default
//! branch and PR template) off the UI thread, and [`commands`] turns what the person chose into the
//! exact list of `git` and `gh` commands, shown in the dialog before anything runs. [`run_all`]
//! runs them in order and stops at the first failure.
//!
//! Git commands that take paths run with `--literal-pathspecs` (shown in the preview), so a file
//! named `[x].rs`, `*.md` or `:foo` is that file and not a pattern.
//!
//! The commands run with the pane's profile environment (git identity and `GH_TOKEN`, principle 11),
//! passed at run time and never shown. `GIT_TERMINAL_PROMPT=0` and `GH_PROMPT_DISABLED=1` keep a
//! missing credential from hanging the thread: it fails with git's own message instead.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

/// `[review]` in config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ReviewConfig {
    /// Commit, push and PR buttons in the review.
    pub ship: bool,
    /// New PRs start as drafts.
    pub pr_draft: bool,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self { ship: true, pr_draft: false }
    }
}

/// How long one command may take (a `pre-push` hook can run the tests).
const TIMEOUT: Duration = Duration::from_secs(300);
/// Recommended limit for the first line of a commit message.
pub const SUBJECT_MAX: usize = 72;

/// Which program a [`Cmd`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prog {
    Git,
    Gh,
}

/// One command with the folder it runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub prog: Prog,
    pub dir: PathBuf,
    pub args: Vec<String>,
}

/// Global git option that turns off pathspec magic (`*`, `?`, `[…]`, a leading `:`).
const LITERAL: &str = "--literal-pathspecs";

impl Cmd {
    fn git(dir: &Path, args: &[&str]) -> Self {
        Self { prog: Prog::Git, dir: dir.to_path_buf(), args: args.iter().map(|s| s.to_string()).collect() }
    }

    /// A git command that takes paths: they are taken literally.
    fn git_paths(dir: &Path, args: &[&str]) -> Self {
        let mut c = Self::git(dir, args);
        c.args.insert(0, LITERAL.to_string());
        c
    }

    /// The git subcommand (`commit`, `push`…), after any global option.
    pub fn git_sub(&self) -> Option<&str> {
        (self.prog == Prog::Git).then(|| self.args.iter().map(String::as_str).find(|a| !a.starts_with("--")))?
    }

    fn gh(dir: &Path, args: Vec<String>) -> Self {
        Self { prog: Prog::Gh, dir: dir.to_path_buf(), args }
    }

    /// As it would be typed in a terminal (`gh` runs in the repo folder).
    pub fn display(&self) -> String {
        let mut out = match self.prog {
            Prog::Git => format!("git -C {}", quote(&self.dir.to_string_lossy())),
            Prog::Gh => "gh".to_string(),
        };
        for a in &self.args {
            out.push(' ');
            // A long PR body would take over the dialog: its first line is enough to see what goes.
            if a.contains('\n') && a.len() > 160 {
                let first = a.lines().next().unwrap_or("");
                out.push_str(&quote(&format!("{first} …")));
            } else {
                out.push_str(&quote(a));
            }
        }
        out
    }
}

fn quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@+".contains(c)) {
        s.to_string()
    } else {
        crate::mcp::shell_quote(s)
    }
}

/// A changed file, from `git status --porcelain`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// The old path of a rename.
    pub orig: Option<String>,
    /// The two status letters (`M `, ` M`, `??`, `R `…).
    pub code: String,
}

impl Change {
    pub fn untracked(&self) -> bool {
        self.code == "??"
    }
}

/// A git operation stopped halfway, in which a partial `commit -- <paths>` is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Merge,
    CherryPick,
    Revert,
    /// Nothing is committed or pushed from the dialog: the rebase is finished in the terminal.
    Rebase,
}

/// The operation in progress in the git dir `git_dir` (the worktree's own, where these files live).
pub fn op_in(git_dir: &Path) -> Option<Op> {
    if git_dir.join("rebase-merge").is_dir() || git_dir.join("rebase-apply").is_dir() {
        return Some(Op::Rebase);
    }
    [("MERGE_HEAD", Op::Merge), ("CHERRY_PICK_HEAD", Op::CherryPick), ("REVERT_HEAD", Op::Revert)]
        .into_iter()
        .find(|(f, _)| git_dir.join(f).is_file())
        .map(|(_, op)| op)
}

/// A repo on a git host, from a remote URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRepo {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl HostRepo {
    /// `owner/name`, or `host/owner/name` off github.com (what `gh --repo` takes).
    pub fn slug(&self) -> String {
        if self.host == "github.com" {
            format!("{}/{}", self.owner, self.name)
        } else {
            format!("{}/{}/{}", self.host, self.owner, self.name)
        }
    }
}

/// `git@github.com:o/r.git`, `https://github.com/o/r`, `ssh://git@host:22/o/r.git` → host, owner and
/// name. A local path or `file://` URL is not a hosted repo.
pub fn parse_remote_url(url: &str) -> Option<HostRepo> {
    let url = url.trim();
    let (host, path) = match url.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, rest)) => {
            let (auth, path) = rest.split_once('/')?;
            let host = auth.rsplit('@').next()?;
            (host.split(':').next()?, path)
        }
        None => {
            // scp-like `[user@]host:path`; `/tmp/x`, `./x` and `C:\x` are local.
            let (auth, path) = url.split_once(':')?;
            if auth.contains(['/', '\\']) || path.starts_with('\\') {
                return None;
            }
            (auth.rsplit('@').next()?, path)
        }
    };
    if host.len() < 2 || path.contains('\\') {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let [.., owner, name] = segs[..] else { return None };
    Some(HostRepo { host: host.to_string(), owner: owner.to_string(), name: name.to_string() })
}

/// A push to a fork whose PR goes to another repo: `gh pr create --repo <base> --head <owner>:<branch>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fork {
    /// The owner of the repo pushed to.
    pub owner: String,
    /// The repo the PR goes to (`owner/name`).
    pub base: String,
}

/// The fork setup, if the push remote and the `upstream` remote are the same repo name under
/// different owners on the same host (the layout `gh repo fork` leaves).
pub fn fork_of(remotes: &[(String, String)], push: &str) -> Option<Fork> {
    let url = |name: &str| remotes.iter().find(|(n, _)| n == name).map(|(_, u)| u.as_str());
    if push == "upstream" {
        return None;
    }
    let head = parse_remote_url(url(push)?)?;
    let base = parse_remote_url(url("upstream")?)?;
    (head.host == base.host && head.owner != base.owner).then(|| Fork { owner: head.owner, base: base.slug() })
}

/// `git remote -v` → (name, push URL).
fn parse_remotes(out: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    for l in out.lines() {
        let mut it = l.split_whitespace();
        if let (Some(name), Some(url)) = (it.next(), it.next())
            && (l.ends_with("(push)") || !v.iter().any(|(n, _)| n == name))
        {
            v.retain(|(n, _)| n != name);
            v.push((name.to_string(), url.to_string()));
        }
    }
    v
}

/// What the commit dialog needs to know about the repo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub root: PathBuf,
    /// `None` on a detached HEAD.
    pub branch: Option<String>,
    /// `origin/feat/x`, if the branch tracks one.
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub changes: Vec<Change>,
    /// The remote to push to: the upstream's, or `origin`, or the only one.
    pub remote: Option<String>,
    /// The remote's default branch (`develop`, `main`…): the PR base and the branch not to commit on.
    pub default_branch: Option<String>,
    /// The repo's pull request template.
    pub template: Option<String>,
    /// `gh` found (otherwise there is no PR button).
    pub gh: bool,
    /// A merge, cherry-pick, revert or rebase stopped halfway.
    pub op: Option<Op>,
    /// The push remote is a fork of the `upstream` remote.
    pub fork: Option<Fork>,
}

impl State {
    /// Committing on the default branch: the dialog proposes a new branch.
    pub fn on_default(&self) -> bool {
        self.branch.is_some() && self.branch == self.default_branch
    }
}

/// Reads the state of the repo at `root` (runs `git`; call it off the UI thread).
pub fn read_state(root: &Path) -> Result<State, String> {
    let out = git_out(root, &["status", "--porcelain=v1", "-z", "--branch", "--untracked-files=all"])?;
    let mut st = parse_status(&out);
    st.root = root.to_path_buf();
    st.op = git_out(root, &["rev-parse", "--absolute-git-dir"]).ok().and_then(|d| op_in(Path::new(d.trim())));
    let urls = parse_remotes(&git_out(root, &["remote", "-v"]).unwrap_or_default());
    let remotes: Vec<String> = urls.iter().map(|(n, _)| n.clone()).collect();
    let from_upstream = st.upstream.as_deref().and_then(|u| remotes.iter().find(|r| u.starts_with(&format!("{r}/"))).cloned());
    st.remote = from_upstream
        .or_else(|| remotes.iter().find(|r| *r == "origin").cloned())
        .or_else(|| (remotes.len() == 1).then(|| remotes[0].clone()));
    st.fork = st.remote.as_deref().and_then(|r| fork_of(&urls, r));
    st.default_branch = st.remote.as_deref().and_then(|r| default_branch(root, r));
    st.template = pr_template(root);
    st.gh = gh_bin().is_some();
    Ok(st)
}

/// The remote's default branch: its `HEAD` if git knows it, else `main` or `master` if they exist.
fn default_branch(root: &Path, remote: &str) -> Option<String> {
    if let Ok(s) = git_out(root, &["symbolic-ref", "--short", &format!("refs/remotes/{remote}/HEAD")]) {
        let s = s.trim();
        if let Some(b) = s.strip_prefix(&format!("{remote}/")) {
            return Some(b.to_string());
        }
    }
    ["main", "master"]
        .into_iter()
        .find(|b| git_out(root, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}/{b}")]).is_ok())
        .map(str::to_string)
}

/// Where GitHub looks for the template, in its order.
const TEMPLATES: &[&str] = &[
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "pull_request_template.md",
    "PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "docs/PULL_REQUEST_TEMPLATE.md",
];

fn pr_template(root: &Path) -> Option<String> {
    TEMPLATES.iter().find_map(|t| std::fs::read_to_string(root.join(t)).ok()).filter(|s| s.len() < 64 * 1024)
}

/// Parses `git status --porcelain=v1 -z --branch`.
pub fn parse_status(out: &str) -> State {
    let mut st = State::default();
    let mut parts = out.split('\0').filter(|s| !s.is_empty());
    while let Some(entry) = parts.next() {
        if let Some(head) = entry.strip_prefix("## ") {
            parse_branch_line(head, &mut st);
            continue;
        }
        if entry.len() < 4 {
            continue;
        }
        let code = entry[..2].to_string();
        let path = entry[3..].to_string();
        // A rename or copy (staged, or in the worktree: ` R`) carries the old path as the next entry.
        let orig = if code.contains(['R', 'C']) { parts.next().map(str::to_string) } else { None };
        st.changes.push(Change { path, orig, code });
    }
    st
}

/// `main...origin/main [ahead 1, behind 2]`, `No commits yet on main`, `HEAD (no branch)`.
fn parse_branch_line(head: &str, st: &mut State) {
    if head.starts_with("HEAD (no branch)") {
        return;
    }
    let head = head.strip_prefix("No commits yet on ").or_else(|| head.strip_prefix("Initial commit on ")).unwrap_or(head);
    let (names, counts) = match head.find(" [") {
        Some(i) => (&head[..i], &head[i + 2..head.len().saturating_sub(1)]),
        None => (head, ""),
    };
    match names.split_once("...") {
        Some((b, u)) => {
            st.branch = Some(b.to_string());
            st.upstream = Some(u.to_string());
        }
        None => st.branch = Some(names.to_string()),
    }
    for c in counts.split(", ") {
        if let Some(n) = c.strip_prefix("ahead ") {
            st.ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = c.strip_prefix("behind ") {
            st.behind = n.parse().unwrap_or(0);
        }
    }
}

/// What the person chose in the dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Create and switch to this branch first (keeps the changes).
    pub new_branch: Option<String>,
    /// The files to commit (paths from [`Change`]); empty means no commit.
    pub files: Vec<String>,
    pub message: String,
    pub push: bool,
    pub pr: Option<PrSpec>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrSpec {
    pub title: String,
    pub body: String,
    pub base: String,
    pub draft: bool,
}

/// The commands for `plan`, in the order they run.
///
/// During a merge, cherry-pick or revert git refuses `commit -- <paths>` and switching branches:
/// the commit then stages the chosen files and commits the whole index, and only if every tracked
/// change is chosen (otherwise something staged would sneak in unseen). During a rebase, nothing.
pub fn commands(st: &State, plan: &Plan) -> Vec<Cmd> {
    let root = st.root.as_path();
    let mut out = Vec::new();
    if st.op == Some(Op::Rebase) {
        return out;
    }
    let concluding = st.op.is_some();
    let new_branch = plan.new_branch.as_deref().filter(|_| !concluding);
    if let Some(b) = new_branch {
        out.push(Cmd::git(root, &["switch", "-c", b]));
    }
    if !plan.files.is_empty() && !plan.message.trim().is_empty() {
        let chosen: Vec<&Change> = st.changes.iter().filter(|c| plan.files.contains(&c.path)).collect();
        let msg = plan.message.trim();
        if concluding {
            if all_tracked_chosen(st, &plan.files) {
                let mut args = vec!["add", "--"];
                for c in &chosen {
                    if let Some(o) = &c.orig {
                        args.push(o);
                    }
                    args.push(&c.path);
                }
                out.push(Cmd::git_paths(root, &args));
                out.push(Cmd::git(root, &["commit", "-m", msg]));
            }
        } else {
            let new: Vec<&str> = chosen.iter().filter(|c| c.untracked()).map(|c| c.path.as_str()).collect();
            if !new.is_empty() {
                let mut args = vec!["add", "--"];
                args.extend(new);
                out.push(Cmd::git_paths(root, &args));
            }
            // `commit -- <paths>` commits exactly these files as they are on disk, and leaves whatever
            // else is staged out of this commit and still staged.
            let mut args = vec!["commit", "-m", msg, "--"];
            for c in &chosen {
                if let Some(o) = &c.orig {
                    args.push(o);
                }
                args.push(&c.path);
            }
            out.push(Cmd::git_paths(root, &args));
        }
    }
    let branch = new_branch.or(st.branch.as_deref());
    if plan.push
        && let (Some(remote), Some(b)) = (st.remote.as_deref(), branch)
    {
        out.push(push_cmd(root, remote, b, st.upstream.as_deref().filter(|_| new_branch.is_none())));
    }
    if let (Some(pr), Some(b)) = (&plan.pr, branch) {
        let head = match &st.fork {
            Some(f) => format!("{}:{b}", f.owner),
            None => b.to_string(),
        };
        let mut args: Vec<String> = vec!["pr".into(), "create".into()];
        if let Some(f) = &st.fork {
            args.extend(["--repo".into(), f.base.clone()]);
        }
        args.extend(
            ["--base", &pr.base, "--head", &head, "--title", pr.title.trim(), "--body", &pr.body].iter().map(|s| s.to_string()),
        );
        if pr.draft {
            args.push("--draft".into());
        }
        out.push(Cmd::gh(root, args));
    }
    out
}

/// During a merge, every tracked change has to go in the commit.
pub fn all_tracked_chosen(st: &State, files: &[String]) -> bool {
    st.changes.iter().filter(|c| !c.untracked()).all(|c| files.contains(&c.path))
}

/// A bare `git push` only when the branch tracks its namesake on `remote`: with another upstream
/// (`origin/main` for `feat/x`) it would fail or push to that branch, so the target is spelled out.
fn push_cmd(root: &Path, remote: &str, branch: &str, upstream: Option<&str>) -> Cmd {
    match upstream {
        Some(u) if u == format!("{remote}/{branch}") => Cmd::git(root, &["push"]),
        Some(_) => Cmd::git(root, &["push", "-u", remote, &format!("HEAD:refs/heads/{branch}")]),
        None => Cmd::git(root, &["push", "-u", remote, branch]),
    }
}

/// A branch name from the commit subject: `feat(x): add the thing` → `feat/add-the-thing`.
pub fn branch_from_subject(subject: &str) -> String {
    let subject = subject.lines().next().unwrap_or("").trim();
    let (kind, rest) = match subject.split_once(':') {
        Some((k, r)) => {
            let k = k.split('(').next().unwrap_or(k).trim_end_matches('!').trim();
            let ok = !k.is_empty() && k.chars().all(|c| c.is_ascii_lowercase());
            (if ok { k } else { "feat" }, if ok { r } else { subject })
        }
        None => ("feat", subject),
    };
    let slug = if rest.chars().any(char::is_alphanumeric) { crate::attempts::slug(rest) } else { "cambios".to_string() };
    format!("{kind}/{slug}")
}

/// What running the commands left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The first failed command and its message.
    pub error: Option<(usize, String)>,
    /// The PR's URL (the last line `gh pr create` prints).
    pub pr_url: Option<String>,
    /// How many commands ran fine.
    pub done: usize,
}

/// Runs `cmds` in order with the pane's environment `env`, stopping at the first failure.
pub fn run_all(cmds: &[Cmd], env: &[(String, String)]) -> Outcome {
    let mut out = Outcome::default();
    for (i, c) in cmds.iter().enumerate() {
        match run(c, env) {
            Ok(stdout) => {
                if c.prog == Prog::Gh {
                    out.pr_url = stdout.lines().rev().map(str::trim).find(|l| l.starts_with("https://")).map(str::to_string);
                }
                out.done += 1;
            }
            Err(e) => {
                out.error = Some((i, e));
                break;
            }
        }
    }
    out
}

/// Runs `gh` in `dir` with the pane's environment and returns its stdout.
pub fn gh(dir: &Path, args: &[&str], env: &[(String, String)]) -> Result<String, String> {
    run(&Cmd::gh(dir, args.iter().map(|s| s.to_string()).collect()), env)
}

pub fn gh_bin() -> Option<&'static str> {
    crate::platform::gh_candidates().iter().copied().find(|p| !Path::new(p).is_absolute() || Path::new(p).exists())
}

fn run(c: &Cmd, env: &[(String, String)]) -> Result<String, String> {
    let mut cmd = match c.prog {
        Prog::Git => {
            // `-c core.quotepath=false` only changes how git prints paths; it is not in the preview.
            let mut cmd = Command::new("git");
            cmd.arg("-C").arg(&c.dir).args(["-c", "core.quotepath=false"]);
            cmd
        }
        Prog::Gh => {
            let mut cmd = Command::new(gh_bin().ok_or("gh")?);
            cmd.current_dir(&c.dir);
            cmd
        }
    };
    cmd.args(&c.args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1");
    run_capture(cmd, TIMEOUT)
}

fn git_out(root: &Path, args: &[&str]) -> Result<String, String> {
    crate::review::git(root, args)
}

/// Runs `cmd` with a timeout and returns its stdout, or stderr (or stdout) as the error.
fn run_capture(mut cmd: Command, timeout: Duration) -> Result<String, String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let (mut so, mut se) = (child.stdout.take().ok_or("stdout")?, child.stderr.take().ok_or("stderr")?);
    let r_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let r_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timeout ({} s)", timeout.as_secs()));
            }
        }
    };
    let out = String::from_utf8_lossy(&r_out.join().unwrap_or_default()).into_owned();
    let err = String::from_utf8_lossy(&r_err.join().unwrap_or_default()).trim().to_string();
    if status.success() {
        Ok(out)
    } else if err.is_empty() {
        Err(out.trim().to_string())
    } else {
        Err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_with_branch_renames_and_untracked() {
        let out = "## feat/x...origin/feat/x [ahead 2, behind 1]\0 M src/a.rs\0R  nuevo.rs\0viejo.rs\0?? docs/b.md\0A  c.rs\0";
        let st = parse_status(out);
        assert_eq!(st.branch.as_deref(), Some("feat/x"));
        assert_eq!(st.upstream.as_deref(), Some("origin/feat/x"));
        assert_eq!((st.ahead, st.behind), (2, 1));
        assert_eq!(st.changes.len(), 4);
        assert_eq!(st.changes[1], Change { path: "nuevo.rs".into(), orig: Some("viejo.rs".into()), code: "R ".into() });
        assert!(st.changes[2].untracked());
    }

    #[test]
    fn parses_branch_without_upstream_or_commits() {
        assert_eq!(parse_status("## main\0").branch.as_deref(), Some("main"));
        let st = parse_status("## No commits yet on main\0?? a\0");
        assert_eq!((st.branch.as_deref(), st.upstream.as_deref()), (Some("main"), None));
        assert_eq!(parse_status("## HEAD (no branch)\0").branch, None);
        let st = parse_status("## dev...origin/dev [behind 3]\0");
        assert_eq!((st.ahead, st.behind), (0, 3));
    }

    fn state() -> State {
        State {
            root: PathBuf::from("/r"),
            branch: Some("develop".into()),
            upstream: Some("origin/develop".into()),
            remote: Some("origin".into()),
            default_branch: Some("develop".into()),
            changes: vec![
                Change { path: "a.rs".into(), orig: None, code: " M".into() },
                Change { path: "n.rs".into(), orig: Some("o.rs".into()), code: "R ".into() },
                Change { path: "new.md".into(), orig: None, code: "??".into() },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn plans_branch_commit_push_and_pr() {
        let st = state();
        assert!(st.on_default());
        let plan = Plan {
            new_branch: Some("feat/x".into()),
            files: vec!["n.rs".into(), "new.md".into()],
            message: "feat: x\n\nbody\n".into(),
            push: true,
            pr: Some(PrSpec { title: "feat: x".into(), body: "b".into(), base: "develop".into(), draft: true }),
        };
        let shown: Vec<String> = commands(&st, &plan).iter().map(Cmd::display).collect();
        assert_eq!(
            shown,
            vec![
                "git -C /r switch -c feat/x",
                "git -C /r --literal-pathspecs add -- new.md",
                "git -C /r --literal-pathspecs commit -m 'feat: x\n\nbody' -- o.rs n.rs new.md",
                "git -C /r push -u origin feat/x",
                "gh pr create --base develop --head feat/x --title 'feat: x' --body b --draft",
            ]
        );
    }

    #[test]
    fn plain_push_when_tracking_and_nothing_without_a_message() {
        let mut st = state();
        st.branch = Some("feat/y".into());
        st.upstream = Some("origin/feat/y".into());
        let plan = Plan { files: vec!["a.rs".into()], message: "  ".into(), push: true, ..Default::default() };
        let shown: Vec<String> = commands(&st, &plan).iter().map(Cmd::display).collect();
        assert_eq!(shown, vec!["git -C /r push"]);
        st.remote = None;
        assert!(commands(&st, &plan).is_empty());
    }

    #[test]
    fn parses_a_rename_in_the_worktree() {
        // `git add -N` of a moved file: the rename is on the worktree side, with the old path after.
        let st = parse_status("## main\0 R src/nuevo_largo.rs\0src/viejo_largo.rs\0?? z\0");
        assert_eq!(
            st.changes,
            vec![
                Change { path: "src/nuevo_largo.rs".into(), orig: Some("src/viejo_largo.rs".into()), code: " R".into() },
                Change { path: "z".into(), orig: None, code: "??".into() },
            ]
        );
    }

    #[test]
    fn pushes_to_the_namesake_when_the_upstream_is_another_branch() {
        let mut st = state();
        st.branch = Some("feat/x".into());
        let plan = Plan { push: true, ..Default::default() };
        let push = |st: &State| commands(st, &plan).iter().map(Cmd::display).collect::<Vec<_>>();
        // Created with `git switch -c feat/x origin/develop`: tracks develop.
        st.upstream = Some("origin/develop".into());
        assert_eq!(push(&st), vec!["git -C /r push -u origin HEAD:refs/heads/feat/x"]);
        st.upstream = Some("origin/feat/x".into());
        assert_eq!(push(&st), vec!["git -C /r push"]);
        // Same name on another remote is not the namesake on this one.
        st.upstream = Some("fork/feat/x".into());
        assert_eq!(push(&st), vec!["git -C /r push -u origin HEAD:refs/heads/feat/x"]);
        st.upstream = None;
        assert_eq!(push(&st), vec!["git -C /r push -u origin feat/x"]);
        // Detached HEAD without a new branch: nothing to push to.
        st.branch = None;
        assert!(push(&st).is_empty());
    }

    #[test]
    fn paths_are_literal_and_shown_quoted() {
        let mut st = state();
        st.branch = Some("feat/x".into());
        st.changes = vec![
            Change { path: "[id].tsx".into(), orig: None, code: "??".into() },
            Change { path: ":magic".into(), orig: None, code: " M".into() },
        ];
        let plan = Plan { files: vec!["[id].tsx".into(), ":magic".into()], message: "fix: x".into(), ..Default::default() };
        let cmds = commands(&st, &plan);
        assert!(cmds.iter().all(|c| c.args[0] == "--literal-pathspecs"));
        assert_eq!(cmds[1].git_sub(), Some("commit"));
        let shown: Vec<String> = cmds.iter().map(Cmd::display).collect();
        assert_eq!(
            shown,
            vec![
                "git -C /r --literal-pathspecs add -- '[id].tsx'",
                "git -C /r --literal-pathspecs commit -m 'fix: x' -- '[id].tsx' :magic",
            ]
        );
    }

    #[test]
    fn a_merge_in_progress_commits_the_whole_index_with_every_tracked_file() {
        let mut st = state();
        st.branch = Some("feat/x".into());
        st.op = Some(Op::Merge);
        let plan = |files: &[&str]| Plan {
            new_branch: Some("feat/other".into()),
            files: files.iter().map(|f| f.to_string()).collect(),
            message: "Merge develop".into(),
            ..Default::default()
        };
        let shown = |st: &State, p: &Plan| commands(st, p).iter().map(Cmd::display).collect::<Vec<_>>();
        // Every tracked change, an untracked file left out; no branch switch (git refuses it mid-merge).
        assert_eq!(
            shown(&st, &plan(&["a.rs", "n.rs"])),
            vec!["git -C /r --literal-pathspecs add -- a.rs o.rs n.rs", "git -C /r commit -m 'Merge develop'"]
        );
        // A tracked change left out: no commit at all.
        assert!(shown(&st, &plan(&["a.rs", "new.md"])).is_empty());
        assert!(!all_tracked_chosen(&st, &["a.rs".into()]));
        st.op = Some(Op::Rebase);
        assert!(shown(&st, &Plan { push: true, ..plan(&["a.rs", "n.rs"]) }).is_empty());
    }

    #[test]
    fn detects_operations_in_progress() {
        let dir = std::env::temp_dir().join(format!("nictalope-ship-op-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(op_in(&dir), None);
        for (f, op) in [("MERGE_HEAD", Op::Merge), ("CHERRY_PICK_HEAD", Op::CherryPick), ("REVERT_HEAD", Op::Revert)] {
            std::fs::write(dir.join(f), "x\n").unwrap();
            assert_eq!(op_in(&dir), Some(op));
            std::fs::remove_file(dir.join(f)).unwrap();
        }
        std::fs::create_dir_all(dir.join("rebase-merge")).unwrap();
        std::fs::write(dir.join("CHERRY_PICK_HEAD"), "x\n").unwrap();
        assert_eq!(op_in(&dir), Some(Op::Rebase));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_remote_urls() {
        let r = |o: &str, n: &str| Some(HostRepo { host: "github.com".into(), owner: o.into(), name: n.into() });
        assert_eq!(parse_remote_url("git@github.com:ana/tienda.git"), r("ana", "tienda"));
        assert_eq!(parse_remote_url("https://github.com/ana/tienda"), r("ana", "tienda"));
        assert_eq!(parse_remote_url("https://x-token@github.com/ana/tienda.git/"), r("ana", "tienda"));
        assert_eq!(parse_remote_url("ssh://git@github.com:22/ana/tienda.git"), r("ana", "tienda"));
        let ghe = parse_remote_url("https://ghe.corp/team/app.git").unwrap();
        assert_eq!(ghe.slug(), "ghe.corp/team/app");
        assert_eq!(parse_remote_url("/tmp/remote.git"), None);
        assert_eq!(parse_remote_url("../remote.git"), None);
        assert_eq!(parse_remote_url("file:///tmp/a/b.git"), None);
        assert_eq!(parse_remote_url("C:/repos/a/b.git"), None);
        assert_eq!(parse_remote_url("C:\\repos\\a\\b.git"), None);
    }

    #[test]
    fn a_fork_opens_the_pr_on_upstream_with_an_owner_prefixed_head() {
        let remotes = parse_remotes(
            "origin\tgit@github.com:ana/tienda.git (fetch)\norigin\tgit@github.com:ana/tienda.git (push)\n\
             upstream\thttps://github.com/acme/tienda.git (fetch)\nupstream\thttps://github.com/acme/tienda.git (push)\n",
        );
        assert_eq!(remotes.len(), 2);
        let fork = fork_of(&remotes, "origin");
        assert_eq!(fork, Some(Fork { owner: "ana".into(), base: "acme/tienda".into() }));
        assert_eq!(fork_of(&remotes, "upstream"), None);
        assert_eq!(fork_of(&remotes[..1], "origin"), None);
        let mut st = state();
        st.branch = Some("feat/x".into());
        st.upstream = Some("origin/feat/x".into());
        st.fork = fork;
        let plan = Plan {
            push: true,
            pr: Some(PrSpec { title: "feat: x".into(), body: "b".into(), base: "main".into(), draft: false }),
            ..Default::default()
        };
        let shown: Vec<String> = commands(&st, &plan).iter().map(Cmd::display).collect();
        assert_eq!(
            shown,
            vec!["git -C /r push", "gh pr create --repo acme/tienda --base main --head ana:feat/x --title 'feat: x' --body b"]
        );
    }

    #[test]
    fn branch_names_from_subjects() {
        assert_eq!(branch_from_subject("feat(review): add commit and push"), "feat/add-commit-and-push");
        assert_eq!(branch_from_subject("fix!: broken thing"), "fix/broken-thing");
        assert_eq!(branch_from_subject("Arreglar el sidebar"), "feat/arreglar-el-sidebar");
        assert_eq!(branch_from_subject(""), "feat/cambios");
    }

    fn test_env() -> Vec<(String, String)> {
        [
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@t"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@t"),
            ("GIT_CONFIG_COUNT", "2"),
            ("GIT_CONFIG_KEY_0", "commit.gpgsign"),
            ("GIT_CONFIG_VALUE_0", "false"),
            ("GIT_CONFIG_KEY_1", "core.hooksPath"),
            ("GIT_CONFIG_VALUE_1", "/dev/null"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    #[test]
    fn commits_only_the_chosen_files_in_a_real_repo() {
        let dir = std::env::temp_dir().join(format!("nictalope-ship-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if git_out(&dir, &["init", "-q", "-b", "main"]).is_err() {
            return; // no git on the test machine
        }
        let env = test_env();
        std::fs::write(dir.join("a.txt"), "1\n").unwrap();
        let first = Cmd::git(&dir, &["add", "a.txt"]);
        let base = Cmd::git(&dir, &["commit", "-q", "-m", "base"]);
        assert_eq!(run_all(&[first, base], &env).error, None);
        std::fs::write(dir.join("a.txt"), "2\n").unwrap();
        std::fs::write(dir.join("b.txt"), "nuevo\n").unwrap();
        std::fs::write(dir.join("c.txt"), "fuera\n").unwrap();
        let st = State { root: dir.clone(), ..read_state(&dir).unwrap() };
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.changes.len(), 3);
        let plan = Plan {
            new_branch: Some("feat/b".into()),
            files: vec!["a.txt".into(), "b.txt".into()],
            message: "feat: b".into(),
            ..Default::default()
        };
        let res = run_all(&commands(&st, &plan), &env);
        let after = read_state(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(res.error, None);
        assert_eq!(after.branch.as_deref(), Some("feat/b"));
        assert_eq!(after.changes, vec![Change { path: "c.txt".into(), orig: None, code: "??".into() }]);
    }

    #[test]
    fn concludes_a_merge_in_a_real_repo() {
        let dir = std::env::temp_dir().join(format!("nictalope-ship-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if git_out(&dir, &["init", "-q", "-b", "main"]).is_err() {
            return;
        }
        let env = test_env();
        std::fs::write(dir.join("a.txt"), "1\n").unwrap();
        let setup = [
            Cmd::git(&dir, &["add", "a.txt"]),
            Cmd::git(&dir, &["commit", "-q", "-m", "base"]),
            Cmd::git(&dir, &["switch", "-q", "-c", "side"]),
            Cmd::git(&dir, &["commit", "-q", "--allow-empty", "-m", "side"]),
            Cmd::git(&dir, &["switch", "-q", "main"]),
            Cmd::git(&dir, &["merge", "-q", "--no-ff", "--no-commit", "side"]),
        ];
        assert_eq!(run_all(&setup, &env).error, None);
        std::fs::write(dir.join("a.txt"), "2\n").unwrap();
        std::fs::write(dir.join("[a].txt"), "glob\n").unwrap();
        let st = read_state(&dir).unwrap();
        assert_eq!(st.op, Some(Op::Merge));
        let plan = Plan { files: vec!["a.txt".into(), "[a].txt".into()], message: "Merge side".into(), ..Default::default() };
        let res = run_all(&commands(&st, &plan), &env);
        let after = read_state(&dir).unwrap();
        let parents = git_out(&dir, &["rev-list", "--parents", "-n1", "HEAD"]).unwrap_or_default();
        let files = git_out(&dir, &["ls-files"]).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(res.error, None);
        assert_eq!((after.op, after.changes.len()), (None, 0));
        assert_eq!(parents.split_whitespace().count(), 3, "a merge commit");
        assert_eq!(files.lines().collect::<Vec<_>>(), vec!["[a].txt", "a.txt"]);
    }

    #[test]
    fn pushes_a_new_branch_to_a_local_remote() {
        let tmp = std::env::temp_dir().join(format!("nictalope-ship-push-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (remote, dir) = (tmp.join("remote.git"), tmp.join("repo"));
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        if git_out(&remote, &["init", "-q", "--bare", "-b", "main"]).is_err() {
            return;
        }
        let env = test_env();
        let setup = [
            Cmd::git(&dir, &["init", "-q", "-b", "main"]),
            Cmd::git(&dir, &["remote", "add", "origin", &remote.to_string_lossy()]),
            Cmd::git(&dir, &["commit", "-q", "--allow-empty", "-m", "base"]),
            Cmd::git(&dir, &["push", "-q", "-u", "origin", "main"]),
            Cmd::git(&dir, &["remote", "set-head", "origin", "main"]),
        ];
        assert_eq!(run_all(&setup, &env).error, None);
        std::fs::write(dir.join("x.txt"), "x\n").unwrap();
        let st = read_state(&dir).unwrap();
        assert_eq!((st.remote.as_deref(), st.default_branch.as_deref()), (Some("origin"), Some("main")));
        assert!(st.on_default());
        let plan = Plan {
            new_branch: Some(branch_from_subject("feat: add x")),
            files: vec!["x.txt".into()],
            message: "feat: add x".into(),
            push: true,
            pr: None,
        };
        let res = run_all(&commands(&st, &plan), &env);
        let pushed = git_out(&remote, &["log", "--format=%s", "feat/add-x"]);
        let after = read_state(&dir).unwrap();
        // A branch that tracks `origin/main` goes to its own name, and main stays where it was.
        let tracking = [
            Cmd::git(&dir, &["switch", "-q", "-c", "feat/z", "--track", "origin/main"]),
            Cmd::git(&dir, &["commit", "-q", "--allow-empty", "-m", "z"]),
        ];
        let tracked = run_all(&tracking, &env);
        let z = read_state(&dir).unwrap();
        let z_push = run_all(&commands(&z, &Plan { push: true, ..Default::default() }), &env);
        let main = git_out(&remote, &["log", "--format=%s", "-n1", "main"]);
        let z_after = read_state(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(res, Outcome { error: None, pr_url: None, done: 4 });
        assert_eq!(pushed.unwrap().lines().next(), Some("feat: add x"));
        assert_eq!(after.upstream.as_deref(), Some("origin/feat/add-x"));
        assert_eq!(after.ahead, 0);
        assert_eq!(tracked.error, None);
        assert_eq!(z.upstream.as_deref(), Some("origin/main"));
        assert_eq!(z_push.error, None);
        assert_eq!(main.unwrap().trim(), "base");
        assert_eq!(z_after.upstream.as_deref(), Some("origin/feat/z"));
    }
}
