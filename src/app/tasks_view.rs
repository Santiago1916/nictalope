//! Tasks in the window: the "New task" dialog (a name or a GitHub issue), the task cards in the
//! sidebar (agent status, diff, PR and CI, ports) and archiving with a confirmation. The logic is
//! in `tasks.rs`.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::attempts::GitCmd;
use crate::job::{self, Job};
use crate::tasks::{self, IssueRow, Merged, Summary, Task};

/// How often the diff of every task is read again, and how often GitHub is asked about merges.
const SUMMARY_EVERY: Duration = Duration::from_secs(15);
const MERGED_EVERY: Duration = Duration::from_secs(120);
/// Without hooks, how long the agent gets to start before the first prompt is pasted.
const READY_WAIT: Duration = Duration::from_secs(4);
/// With hooks, the wait after its `SessionStart`.
const AFTER_START: Duration = Duration::from_millis(1500);
/// After this long the first prompt goes anyway (to the agent's queue if no agent runs there).
const FIRST_DEADLINE: Duration = Duration::from_secs(30);
/// `worktree remove` tries while the closed panes' processes leave the folder.
const ARCHIVE_TRIES: u32 = 5;
const ARCHIVE_PAUSE: Duration = Duration::from_millis(400);
/// An agent's request shows this long before its buttons answer (a click meant for something else
/// can't land on "always").
const ASK_ARM: Duration = Duration::from_millis(600);
/// A trusted pane makes at most this many tasks per window without asking; then it asks again.
const TRUSTED_MAX: usize = 5;
const TRUSTED_WINDOW: Duration = Duration::from_secs(600);
/// Agents offered (if installed), in this order.
const AGENTS: &[&str] = crate::sessions::LAUNCHABLE;

/// What opening the dialog reads off the UI thread.
struct Prep {
    repo: PathBuf,
    base: String,
    installed: Vec<&'static str>,
    profile: Option<String>,
    env: Vec<(String, String)>,
    gh: bool,
}

struct NewDialog {
    repo: PathBuf,
    base: String,
    from_issue: bool,
    title: String,
    /// The picked issue: number, title, URL.
    issue: Option<(u64, String, String)>,
    filter: String,
    issues: Option<Result<Vec<IssueRow>, String>>,
    /// The first prompt (the issue's title and body), editable; sent when the agent is ready.
    prompt: String,
    send_prompt: bool,
    branch: String,
    branch_typed: bool,
    agent: String,
    installed: Vec<&'static str>,
    profile: Option<String>,
    env: Vec<(String, String)>,
    gh: bool,
    error: Option<String>,
    focus: bool,
    creating: bool,
    /// Which dialog this is: results of jobs started by an earlier one are ignored.
    generation: u64,
    /// The trigger proposal it came from: dropped from the sidebar only once the task exists.
    proposal: Option<u64>,
    /// Slug, path and commands for what the fields say, recomputed only when they change (finding a
    /// free slug runs git).
    preview: Option<(PreviewKey, Preview)>,
}

/// The fields the preview depends on (the branch only once typed: otherwise it is derived).
#[derive(Clone, PartialEq, Eq)]
struct PreviewKey {
    title: String,
    issue: Option<u64>,
    branch: Option<String>,
    base: String,
}

struct Preview {
    path: PathBuf,
    cmds: Vec<String>,
}

impl NewDialog {
    /// Recomputes the preview (and the derived branch) when the fields changed.
    fn refresh_preview(&mut self, cfg: &tasks::TasksConfig) {
        let key = PreviewKey {
            title: self.issue.as_ref().map(|i| i.1.clone()).unwrap_or_else(|| self.title.clone()),
            issue: self.issue.as_ref().map(|i| i.0),
            branch: self.branch_typed.then(|| self.branch.clone()),
            base: self.base.clone(),
        };
        if self.preview.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let slug = self.slug(cfg);
        if !self.branch_typed {
            self.branch = tasks::branch_for(&cfg.branch_prefix, &slug, key.issue);
        }
        let path = tasks::tasks_dir(&self.repo, &cfg.dir).join(&slug);
        let mut cmds: Vec<String> =
            tasks::create_plan(&self.repo, &path, self.branch.trim(), self.base.trim()).iter().map(GitCmd::display).collect();
        for (from, to) in tasks::copies(&self.repo, &path, &cfg.copy) {
            cmds.push(format!(
                "cp {} {}",
                crate::mcp::shell_quote(&from.to_string_lossy()),
                crate::mcp::shell_quote(&to.to_string_lossy())
            ));
        }
        self.preview = Some((key, Preview { path, cmds }));
    }

    fn slug(&self, cfg: &tasks::TasksConfig) -> String {
        let title = self.issue.as_ref().map(|i| i.1.as_str()).unwrap_or(&self.title);
        let base = tasks::slug(title);
        let dir = tasks::tasks_dir(&self.repo, &cfg.dir);
        let prefix = &cfg.branch_prefix;
        let issue = self.issue.as_ref().map(|i| i.0);
        tasks::free_slug(&base, |s| {
            dir.join(s).exists() || crate::attempts::branch_exists(&self.repo, &tasks::branch_for(prefix, s, issue))
        })
    }

    fn task_title(&self) -> String {
        match &self.issue {
            Some((n, title, _)) => format!("#{n} {title}"),
            None => self.title.trim().to_string(),
        }
    }
}

/// The archive confirmation.
struct Archive {
    id: u64,
    /// Read once off the UI thread when it opened.
    prep: tasks::ArchivePrep,
    force: bool,
    delete_branch: bool,
    error: Option<String>,
}

/// One pending first prompt: the pane, the text, when the pane opened and whether it waits for hooks.
struct FirstPrompt {
    pane: PaneId,
    text: String,
    opened: Instant,
    hooks: bool,
}

/// Results of the jobs. `Issues`, `Issue` and `Created` carry the generation of the dialog that
/// started them; `Created` also carries its first prompt, so it can't go to another task.
enum Done {
    Prep(Result<Prep, &'static str>),
    Issues(u64, Result<Vec<IssueRow>, String>),
    Issue(u64, Result<(u64, String, String, String), String>),
    Created(Box<Created>),
    Status(Vec<(u64, Option<Summary>, Option<Merged>)>),
    ArchivePrep(u64, tasks::ArchivePrep),
    Archived(u64, Result<(), String>),
}

/// A finished create job: the task and the files copied, with the first prompt to send.
struct Created {
    origin: Origin,
    result: Result<(Task, Vec<String>), String>,
    prompt: Option<String>,
}

/// Who asked for a task being made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// The "New task" dialog of this generation.
    Dialog(u64),
    /// An agent (`nictalope task new`, `link`: its pane counts as the caller's) or the phone.
    Api { request: u64, caller: PaneId, link: bool },
}

/// An agent's request waiting for the person.
#[derive(Clone)]
struct Ask {
    request: u64,
    caller: PaneId,
    task: ApiTask,
    /// When the modal first showed it (its buttons answer `ASK_ARM` later).
    shown: Option<Instant>,
}

/// What a job was for, so a lost one (its thread died) resets the right state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Other,
    Poll,
    Create(Origin),
    Archive(u64),
}

#[derive(Default)]
pub(super) struct Tasks {
    list: Vec<Task>,
    loaded: bool,
    saved: Vec<Task>,
    /// `tasks.json` was there but unreadable: it is set aside before the first save.
    broken_store: bool,
    next_id: tasks::IdCounter,
    dialog: Option<NewDialog>,
    /// The generation of the last dialog opened.
    dialog_generation: u64,
    jobs: Vec<(Kind, Job<Done>)>,
    summaries: HashMap<u64, Summary>,
    last_summary: Option<Instant>,
    last_merged: Option<Instant>,
    polling: bool,
    first: Vec<FirstPrompt>,
    archive: Option<Archive>,
    busy: HashSet<u64>,
    /// The pane each task opened.
    panes: HashMap<PaneId, u64>,
    /// What the next "New task" dialog opens with.
    prefill: Option<Prefill>,
    /// Trigger proposals whose task now exists (the triggers card drops them).
    pub(super) created_proposals: Vec<u64>,
    /// Tasks agents asked for (`nictalope task new`), waiting for the person.
    asks: Vec<Ask>,
    /// Agent tasks being made off the UI thread: (request, caller, title), listed as pending.
    making: Vec<(u64, PaneId, String)>,
    /// The id the next agent request answers with.
    last_request: u64,
    /// Panes the person let make tasks without asking again.
    trusted: HashSet<PaneId>,
    /// When each trusted pane made its recent tasks (the rate limit).
    made: HashMap<PaneId, Vec<Instant>>,
}

/// The fields a "New task" dialog opens with: title, first prompt and issue (number, title, URL).
pub(super) struct Prefill {
    pub(super) title: String,
    pub(super) prompt: String,
    pub(super) issue: Option<(u64, String, String)>,
    /// The trigger proposal it comes from.
    pub(super) proposal: Option<u64>,
}

/// A task an agent asked for through the API.
#[derive(Clone, Debug)]
pub(crate) struct ApiTask {
    pub(crate) title: String,
    pub(crate) base: Option<String>,
    pub(crate) agent: Option<String>,
    pub(crate) prompt: Option<String>,
}

impl App {
    /// "New task": reads the focused pane's repo off the UI thread, then opens the dialog.
    pub(super) fn open_new_task(&mut self) {
        let cwd = self.focused_cwd();
        self.open_new_task_with(cwd, None);
    }

    /// "New task" in the repo of `cwd`, with the fields already filled (a trigger's proposal).
    pub(super) fn open_new_task_with(&mut self, cwd: Option<PathBuf>, prefill: Option<Prefill>) {
        if !self.cfg.tasks.enabled || self.tasks.dialog.is_some() {
            return;
        }
        self.tasks.prefill = prefill;
        let cfg = self.cfg.clone();
        self.tasks.spawn(&self.ctx, Kind::Other, "nictalope-tasks", move || Done::Prep(prep(cwd, &cfg)));
    }

    /// Loads `tasks.json` the first time anything needs the tasks.
    pub(super) fn ensure_tasks_loaded(&mut self) {
        self.tasks.ensure_loaded();
    }

    /// Every frame: finished jobs, the first prompts, the status poll and saving.
    pub(super) fn tick_tasks(&mut self) {
        self.ensure_tasks_loaded();
        let (mut done, mut lost) = (Vec::new(), Vec::new());
        self.tasks.jobs.retain(|(kind, j)| match j.poll() {
            job::Poll::Running => true,
            job::Poll::Done(d) => {
                done.push(d);
                false
            }
            job::Poll::Lost => {
                lost.push(*kind);
                false
            }
        });
        for d in done {
            self.task_done(d);
        }
        for kind in lost {
            self.task_lost(kind);
        }
        self.tick_first_prompts();
        self.poll_tasks();
        if self.tasks.list != self.tasks.saved {
            let path = tasks::store_path();
            let aside =
                !std::mem::take(&mut self.tasks.broken_store) || tasks::set_aside(&path, unix_now()).is_some() || !path.exists();
            if aside {
                tasks::save_to(&path, &self.tasks.list);
            } else {
                // Couldn't move the unreadable file away: better unsaved than overwriting it.
                eprintln!("tasks: {} is unreadable and couldn't be set aside; not saving over it", path.display());
                self.tasks.broken_store = true;
            }
            self.tasks.saved = self.tasks.list.clone();
        }
    }

    /// A job whose thread died without an answer: whatever waited on it stops waiting.
    fn task_lost(&mut self, kind: Kind) {
        match kind {
            Kind::Other => {}
            Kind::Poll => self.tasks.polling = false,
            Kind::Create(Origin::Dialog(generation)) => match self.tasks.dialog.as_mut().filter(|d| d.generation == generation) {
                Some(d) => {
                    d.creating = false;
                    d.error = Some(t("tasks.lost").to_string());
                }
                None => self.toast(t("tasks.lost")),
            },
            Kind::Create(Origin::Api { request, .. }) => {
                self.tasks.making.retain(|m| m.0 != request);
                self.toast(t("tasks.lost"));
            }
            Kind::Archive(id) => {
                self.tasks.busy.remove(&id);
                self.toast(t("tasks.lost"));
            }
        }
    }

    fn task_done(&mut self, d: Done) {
        match d {
            Done::Prep(Err(key)) => self.toast(t(key)),
            Done::Prep(Ok(p)) => {
                self.hints = None;
                self.term_search.close();
                let agent = if p.installed.contains(&self.cfg.tasks.agent.as_str()) {
                    self.cfg.tasks.agent.clone()
                } else {
                    p.installed.first().map(|s| s.to_string()).unwrap_or_else(|| self.cfg.tasks.agent.clone())
                };
                self.tasks.dialog_generation += 1;
                self.tasks.dialog = Some(NewDialog {
                    repo: p.repo,
                    base: p.base,
                    from_issue: false,
                    title: String::new(),
                    issue: None,
                    filter: String::new(),
                    issues: None,
                    prompt: String::new(),
                    send_prompt: true,
                    branch: String::new(),
                    branch_typed: false,
                    agent,
                    installed: p.installed,
                    profile: p.profile,
                    env: p.env,
                    gh: p.gh,
                    error: None,
                    focus: true,
                    creating: false,
                    generation: self.tasks.dialog_generation,
                    proposal: None,
                    preview: None,
                });
                if let (Some(f), Some(d)) = (self.tasks.prefill.take(), self.tasks.dialog.as_mut()) {
                    d.title = f.title;
                    d.prompt = f.prompt;
                    d.proposal = f.proposal;
                    if let Some(issue) = f.issue {
                        // From an issue: load the list (so the tab isn't stuck loading) and the
                        // issue itself, whose body becomes the first prompt like a manual pick.
                        d.from_issue = true;
                        let (n, generation, repo, env) = (issue.0, d.generation, d.repo.clone(), d.env.clone());
                        d.issue = Some(issue);
                        let (repo2, env2) = (repo.clone(), env.clone());
                        self.tasks.spawn(&self.ctx, Kind::Other, "nictalope-tasks", move || {
                            Done::Issues(generation, tasks::list_issues(&repo, &env))
                        });
                        self.tasks.spawn(&self.ctx, Kind::Other, "nictalope-tasks", move || {
                            Done::Issue(
                                generation,
                                tasks::view_issue(&repo2, n, &env2).map(|(title, body, url)| (n, title, body, url)),
                            )
                        });
                    }
                }
            }
            Done::Issues(generation, r) => {
                if let Some(d) = self.tasks.dialog.as_mut().filter(|d| d.generation == generation) {
                    d.issues = Some(r);
                }
            }
            Done::Issue(generation, r) => {
                if let Some(d) = self.tasks.dialog.as_mut().filter(|d| d.generation == generation) {
                    match r {
                        Ok((n, title, body, url)) => {
                            d.prompt = tasks::issue_prompt(n, &title, &body, &url);
                            d.issue = Some((n, title, url));
                            d.error = None;
                        }
                        Err(e) => d.error = Some(e),
                    }
                }
            }
            Done::Created(c) => self.task_created(*c),
            Done::Status(rows) => {
                self.tasks.polling = false;
                for (id, summary, merged) in rows {
                    match summary {
                        Some(s) => {
                            self.tasks.summaries.insert(id, s);
                        }
                        None => {
                            self.tasks.summaries.remove(&id);
                        }
                    }
                    if let Some(m) = merged
                        && let Some(t) = self.tasks.list.iter_mut().find(|t| t.id == id)
                        && t.merged.is_none()
                    {
                        t.merged = Some(m);
                    }
                }
                let mut fresh = Vec::new();
                for t in self.tasks.list.iter_mut().filter(|t| t.merged.is_some() && !t.announced) {
                    t.announced = true;
                    fresh.push(t.title.clone());
                }
                for title in fresh {
                    self.toast(tf("tasks.merged_toast", &[("title", &truncate(&title, 40))]));
                }
            }
            Done::ArchivePrep(id, prep) => {
                if self.tasks.busy.contains(&id) {
                    return;
                }
                // `-D` is only pre-ticked when the merged PR holds everything the branch has.
                let merged = self.tasks.list.iter().find(|t| t.id == id).is_some_and(|t| t.merged.is_some());
                let delete_branch = merged && prep.in_merged_pr;
                self.tasks.archive = Some(Archive { id, prep, force: false, delete_branch, error: None });
            }
            Done::Archived(id, r) => {
                self.tasks.busy.remove(&id);
                match r {
                    Ok(()) => {
                        let title = self.tasks.list.iter().find(|t| t.id == id).map(|t| t.title.clone()).unwrap_or_default();
                        self.tasks.list.retain(|t| t.id != id);
                        self.tasks.summaries.remove(&id);
                        self.toast(tf("tasks.archived", &[("title", &truncate(&title, 40))]));
                    }
                    Err(e) => self.toast(tf("tasks.error", &[("e", &e)])),
                }
            }
        }
    }

    /// A create job ended: on success the dialog that started it closes and the task opens with its
    /// first prompt; on failure the error goes to that dialog or, if it is gone, to a toast. An
    /// agent's task opens without taking the focus, as a pane of the caller when linked.
    fn task_created(&mut self, c: Created) {
        let Created { origin, result, prompt } = c;
        let generation = match origin {
            Origin::Dialog(g) => Some(g),
            Origin::Api { request, .. } => {
                self.tasks.making.retain(|m| m.0 != request);
                None
            }
        };
        let (task, copied) = match result {
            Ok(r) => r,
            Err(e) => {
                let msg = tf("tasks.error", &[("e", &e)]);
                match self.tasks.dialog.as_mut().filter(|d| Some(d.generation) == generation) {
                    Some(d) => {
                        d.creating = false;
                        d.error = Some(msg);
                    }
                    None => self.toast(msg),
                }
                return;
            }
        };
        if let Some(d) = self.tasks.dialog.take_if(|d| Some(d.generation) == generation)
            && let Some(id) = d.proposal
        {
            self.tasks.created_proposals.push(id);
        }
        let msg = if copied.is_empty() {
            tf("tasks.created", &[("branch", &task.branch)])
        } else {
            tf("tasks.created_copied", &[("branch", &task.branch), ("files", &copied.join(", "))])
        };
        self.toast(msg);
        let (id, agent) = (task.id, task.agent.clone());
        self.tasks.list.push(task);
        let pane = match origin {
            Origin::Dialog(_) => self.open_task_pane(id),
            Origin::Api { caller, link, .. } => {
                // The caller keeps the focus: the task opens in its own tab without taking it.
                let active = self.active;
                let focused = self.focused_id();
                let pane = self.open_task_pane(id);
                self.active = active.min(self.tabs.len().saturating_sub(1));
                if let Some(f) = focused {
                    self.focus_pane(f);
                }
                if link
                    && self.panes.contains_key(&caller)
                    && let Some(pp) = pane.and_then(|p| self.panes.get_mut(&p))
                {
                    pp.opened_by = Some(caller);
                }
                pane
            }
        };
        if let Some(pane) = pane
            && let Some(text) = prompt
        {
            self.queue_first_prompt(pane, text, &agent);
        }
    }

    /// Demo hook: makes a task called `title` in the focused pane's repo right away (no dialog).
    pub(super) fn demo_task(&mut self, title: &str) {
        self.ensure_tasks_loaded();
        let Ok(p) = prep(self.focused_cwd(), &self.cfg) else { return };
        let slug = tasks::slug(title);
        let path = tasks::tasks_dir(&p.repo, &self.cfg.tasks.dir).join(&slug);
        let branch = tasks::branch_for(&self.cfg.tasks.branch_prefix, &slug, None);
        if let Err(e) = tasks::create(&p.repo, &path, &branch, &p.base, &self.cfg.tasks.copy) {
            eprintln!("demo task: {e}");
            return;
        }
        let task = Task {
            id: self.tasks.take_id(),
            title: title.to_string(),
            repo: p.repo,
            path: tasks::canonical(&path),
            branch,
            base: p.base,
            agent: "sh".into(),
            profile: p.profile,
            issue: None,
            created: unix_now(),
            merged: None,
            announced: false,
        };
        let id = task.id;
        self.tasks.list.push(task);
        self.open_task_pane(id);
    }

    /// Opens a tab in the task's folder with its agent and profile; the pane id.
    fn open_task_pane(&mut self, id: TaskId) -> Option<PaneId> {
        let t = self.tasks.list.iter().find(|t| t.id == id)?.clone();
        if !t.path.is_dir() {
            self.toast(tf("tasks.missing", &[("path", &short_path(&t.path))]));
            return None;
        }
        let before: HashSet<PaneId> = self.panes.keys().copied().collect();
        self.new_tab_in(Some(t.path.clone()), Some(&t.agent), t.profile.clone());
        let pane = self.panes.keys().copied().find(|p| !before.contains(p))?;
        self.tasks.panes.insert(pane, id);
        self.focus_pane(pane);
        Some(pane)
    }

    /// Every pane of the task: the one it opened and any working inside its folder.
    fn task_panes(&self, t: &Task) -> Vec<PaneId> {
        let mut out: Vec<PaneId> =
            self.tasks.panes.iter().filter(|(p, id)| **id == t.id && self.panes.contains_key(p)).map(|(p, _)| *p).collect();
        for id in self.tabs.iter().flat_map(|tab| leaves(&tab.root)) {
            let inside = self.procs.get(&id).and_then(|p| p.cwd.as_deref()).is_some_and(|c| c.starts_with(&t.path));
            if inside && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// Waits for the agent of `pane` to be ready before pasting `text` (see `tick_first_prompts`).
    fn queue_first_prompt(&mut self, pane: PaneId, text: String, agent: &str) {
        let hooks = self.cfg.integrations.claude.hooks && self.bridge.is_some() && crate::mcp::agent_of(agent) == Some("claude");
        self.tasks.first.push(FirstPrompt { pane, text, opened: Instant::now(), hooks });
    }

    /// The pane working in the task's folder (the one it opened, or one restored there).
    fn task_pane(&self, t: &Task) -> Option<PaneId> {
        let opened = self.tasks.panes.iter().find(|(p, id)| **id == t.id && self.panes.contains_key(p)).map(|(p, _)| *p);
        opened.or_else(|| {
            self.tabs
                .iter()
                .flat_map(|tab| leaves(&tab.root))
                .find(|id| self.procs.get(id).and_then(|p| p.cwd.as_deref()).is_some_and(|c| c.starts_with(&t.path)))
        })
    }

    /// Pastes each first prompt once its agent is ready (after `SessionStart` with hooks; without,
    /// once an agent runs there and isn't asking anything), or after `FIRST_DEADLINE` anyway. It goes
    /// as a queued paste: if no agent runs in the pane by then, it waits in its queue, never in a shell.
    fn tick_first_prompts(&mut self) {
        if self.tasks.first.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut due = Vec::new();
        self.tasks.first.retain(|f| {
            let Some(p) = self.panes.get(&f.pane) else { return false };
            let waited = f.opened.elapsed();
            let agent = self.procs.get(&f.pane).and_then(|x| x.agent).is_some();
            let ready = if f.hooks { p.hook.is_some() } else { waited >= READY_WAIT && agent && p.status != Status::Waiting };
            let late = !ready && waited >= FIRST_DEADLINE;
            if ready || late {
                due.push((f.pane, f.text.clone(), if ready && f.hooks { now + AFTER_START } else { now }, late));
            }
            !(ready || late)
        });
        for (pane, text, at, late) in due {
            if late {
                self.toast(tf("tasks.prompt_late", &[("agent", &self.display_name(pane))]));
            }
            self.orch.outbox.paste_queued_at(pane, text, at);
        }
        if !self.tasks.first.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Reads every task's diff now and then, and asks GitHub about merges less often.
    fn poll_tasks(&mut self) {
        if self.tasks.polling || self.tasks.list.is_empty() {
            return;
        }
        let now = Instant::now();
        if self.tasks.last_summary.is_some_and(|at| now.duration_since(at) < SUMMARY_EVERY) {
            return;
        }
        self.tasks.last_summary = Some(now);
        let ask_merged =
            self.cfg.tasks.watch_merged && self.tasks.last_merged.is_none_or(|at| now.duration_since(at) >= MERGED_EVERY);
        if ask_merged {
            self.tasks.last_merged = Some(now);
        }
        let list: Vec<(Task, Option<crate::config::Profile>)> = self
            .tasks
            .list
            .iter()
            .map(|t| (t.clone(), t.profile.as_deref().and_then(|n| crate::profiles::by_name(&self.cfg, n)).cloned()))
            .collect();
        self.tasks.polling = true;
        self.tasks.spawn(&self.ctx, Kind::Poll, "nictalope-tasks-poll", move || {
            let gh = ask_merged && crate::ship::gh_bin().is_some();
            Done::Status(
                list.into_iter()
                    .map(|(t, profile)| {
                        let merged = (gh && t.merged.is_none()).then(|| {
                            let env: Vec<(String, String)> =
                                profile.as_ref().map(crate::profiles::env).unwrap_or_default().into_iter().collect();
                            tasks::merged_pr(&t.repo, &t.branch, t.created, &env)
                        });
                        (t.id, tasks::summary(&t), merged.flatten())
                    })
                    .collect(),
            )
        });
    }

    /// Reads what the archive confirmation needs (uncommitted changes, the branch, whether the
    /// merged PR holds it) off the UI thread, then shows it.
    fn ask_archive(&mut self, id: u64) {
        let Some(t) = self.tasks.list.iter().find(|t| t.id == id).cloned() else { return };
        self.tasks.spawn(&self.ctx, Kind::Other, "nictalope-tasks", move || Done::ArchivePrep(id, tasks::archive_prep(&t)));
    }

    /// The sidebar cards, one per task.
    pub(super) fn tasks_card(&mut self, ui: &mut egui::Ui) {
        if !self.cfg.tasks.enabled || self.tasks.list.is_empty() {
            return;
        }
        enum Act {
            Open(u64),
            Focus(PaneId),
            Review(PaneId),
            Ship(PaneId),
            FromPr(PaneId),
            Archive(u64),
            Url(String),
            Port(u16),
        }
        let mut act = None;
        let q = self.search.to_lowercase();
        let rows: Vec<(Task, Option<PaneId>)> = self
            .tasks
            .list
            .iter()
            .filter(|t| q.is_empty() || t.title.to_lowercase().contains(&q) || t.branch.to_lowercase().contains(&q))
            .map(|t| (t.clone(), self.task_pane(t)))
            .collect();
        ui.label(RichText::new(t("tasks.section")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        for (task, pane) in rows {
            let status = pane.and_then(|p| self.panes.get(&p)).map(|p| p.status);
            let git = pane.and_then(|p| self.git_of(p));
            let color = match status {
                Some(Status::Working) => self.ui.working,
                Some(Status::Waiting | Status::Done) => self.ui.waiting,
                Some(Status::Idle) => self.ui.muted,
                None => self.ui.muted.gamma_multiply(0.5),
            };
            let stroke = if task.merged.is_some() { self.ui.done } else { color.gamma_multiply(0.6) };
            let busy = self.tasks.busy.contains(&task.id);
            self.kit().side_card(stroke).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.5, color);
                    let title = ui
                        .add(
                            egui::Label::new(ui_kit::bold(truncate(&task.title, 34), 11.5).color(self.ui.text))
                                .sense(Sense::click()),
                        )
                        .on_hover_text(format!("{}\n{}", task.title, short_path(&task.path)));
                    if title.clicked() {
                        act = Some(match pane {
                            Some(p) => Act::Focus(p),
                            None => Act::Open(task.id),
                        });
                    }
                });
                let mut line = format!("⑂ {}", task.branch);
                if let Some(s) = self.tasks.summaries.get(&task.id)
                    && s.files > 0
                {
                    line.push_str(&format!(
                        "  ·  +{} −{}  ·  {}",
                        s.added,
                        s.removed,
                        tf("tasks.files", &[("n", &s.files.to_string())])
                    ));
                }
                ui.label(RichText::new(line).size(ui_kit::TEXT_TINY).color(self.ui.muted));
                let ports = git.as_ref().map(|g| g.ports.clone()).unwrap_or_default();
                let has_pr = task.merged.is_some() || git.as_ref().is_some_and(|g| g.pr.is_some());
                if has_pr || !ports.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(m) = &task.merged {
                            let r = ui.add(
                                egui::Button::new(
                                    RichText::new(tf("tasks.merged", &[("n", &m.number.to_string())]))
                                        .size(ui_kit::TEXT_TINY)
                                        .color(self.ui.done),
                                )
                                .frame(false),
                            );
                            if r.clicked() {
                                act = Some(Act::Url(m.url.clone()));
                            }
                        } else if let Some(pr) = git.as_ref().and_then(|g| g.pr.clone()) {
                            let (mark, c) = match pr.checks {
                                crate::git_info::Checks::Pass => (" ✓", self.ui.done),
                                crate::git_info::Checks::Fail => (" ✗", self.kit().danger),
                                crate::git_info::Checks::Pending => (" ●", self.ui.working),
                                crate::git_info::Checks::None => ("", self.ui.accent),
                            };
                            let r = ui.add(
                                egui::Button::new(
                                    RichText::new(format!("#{}{mark}", pr.number)).size(ui_kit::TEXT_TINY).color(c),
                                )
                                .frame(false),
                            );
                            if r.on_hover_text(&pr.title).clicked() {
                                act = Some(Act::Url(pr.url.clone()));
                            }
                        }
                        for port in ports {
                            let r = ui.add(
                                egui::Button::new(
                                    RichText::new(format!(":{port}")).size(ui_kit::TEXT_TINY).color(self.ui.accent),
                                )
                                .frame(false),
                            );
                            if r.on_hover_text(t("tasks.port_hint")).clicked() {
                                act = Some(Act::Port(port));
                            }
                        }
                    });
                }
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        if task.merged.is_some() {
                            let b = egui::Button::new(
                                RichText::new(t("tasks.archive"))
                                    .size(ui_kit::TEXT_SMALL)
                                    .color(crate::ui_kit::ink_on(self.ui.done)),
                            )
                            .fill(self.ui.done);
                            if ui.add(b).clicked() {
                                act = Some(Act::Archive(task.id));
                            }
                        }
                        match pane {
                            Some(p) => {
                                if ui
                                    .add(self.kit().small_button(t("tasks.review")))
                                    .on_hover_text(t("tasks.review_hint"))
                                    .clicked()
                                {
                                    act = Some(Act::Review(p));
                                }
                                if self.cfg.review.ship && ui.add(self.kit().small_button(t("ship.open"))).clicked() {
                                    act = Some(Act::Ship(p));
                                }
                                if git.as_ref().is_some_and(|g| g.pr.is_some())
                                    && ui
                                        .add(self.kit().small_button(t("prfb.open")))
                                        .on_hover_text(t("prfb.open_hint"))
                                        .clicked()
                                {
                                    act = Some(Act::FromPr(p));
                                }
                            }
                            None => {
                                if ui.add(self.kit().small_button(t("tasks.open"))).on_hover_text(t("tasks.open_hint")).clicked()
                                {
                                    act = Some(Act::Open(task.id));
                                }
                            }
                        }
                        if task.merged.is_none()
                            && ui
                                .add(self.kit().link_button(t("tasks.archive_dots")))
                                .on_hover_text(t("tasks.archive_hint"))
                                .clicked()
                        {
                            act = Some(Act::Archive(task.id));
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
        match act {
            Some(Act::Open(id)) => {
                self.open_task_pane(id);
            }
            Some(Act::Focus(p)) => self.focus_pane(p),
            Some(Act::Review(p)) => {
                self.focus_pane(p);
                self.open_review(p);
            }
            Some(Act::Ship(p)) => self.open_ship(p),
            Some(Act::FromPr(p)) => self.open_pr_feedback(p),
            Some(Act::Archive(id)) => self.ask_archive(id),
            Some(Act::Url(u)) => platform::open(&u),
            Some(Act::Port(port)) => self.open_browser_url(&format!("http://127.0.0.1:{port}")),
            None => {}
        }
    }

    /// With the dialog or the archive confirmation open, the keyboard is theirs (Esc closes).
    pub(super) fn tasks_own_keyboard(&mut self, events: &[egui::Event]) -> bool {
        if self.tasks.dialog.is_none() && self.tasks.archive.is_none() && self.tasks.asks.is_empty() {
            return false;
        }
        let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
        if esc && !self.palette.open {
            if self.tasks.archive.is_some() {
                self.tasks.archive = None;
            } else if let Some(d) = &self.tasks.dialog {
                // While creating, the dialog stays: the result (and its first prompt) is its own.
                if !d.creating {
                    self.tasks.dialog = None;
                }
            } else if !self.tasks.asks.is_empty() {
                self.tasks.asks.remove(0);
            }
        }
        true
    }

    /// The dialogs: "New task", the archive confirmation and an agent's request.
    pub(super) fn tasks_ui(&mut self, ui: &mut egui::Ui) {
        self.new_task_dialog(ui);
        self.archive_dialog(ui);
        self.api_ask_dialog(ui);
    }

    /// `nictalope task new`: started right away for a trusted pane (within its rate limit), otherwise
    /// asked to the person. Either way it answers at once with a request id; `task list` shows it as
    /// pending until the task exists (git runs off the UI thread).
    pub(super) fn api_task_new(&mut self, caller: PaneId, req: ApiTask) -> Result<serde_json::Value, String> {
        self.ensure_tasks_loaded();
        if req.title.trim().is_empty() {
            return Err("la tarea necesita un título".into());
        }
        if !self.cfg.tasks.enabled {
            return Err("las tareas están apagadas en el config ([tasks] enabled = false)".into());
        }
        if let Some(b) = req.base.as_deref().filter(|b| !b.trim().is_empty()) {
            tasks::check_base(b.trim())?;
        }
        let trusted = self.tasks.trusted.contains(&caller)
            && tasks::within_rate(self.tasks.made.entry(caller).or_default(), Instant::now(), TRUSTED_MAX, TRUSTED_WINDOW);
        if !trusted && self.tasks.asks.len() >= 8 {
            return Err("ya hay varias tareas esperando que la persona las confirme".into());
        }
        self.tasks.last_request += 1;
        let request = self.tasks.last_request;
        if !trusted {
            self.tasks.asks.push(Ask { request, caller, task: req, shown: None });
            return Ok(serde_json::json!({
                "pending": "nictalope le pidió confirmación a la persona: mira `nictalope task list` en un rato",
                "request": request,
            }));
        }
        self.start_api_task(caller, request, req, true);
        Ok(serde_json::json!({"pending": "creando la tarea: mira `nictalope task list` en un rato", "request": request}))
    }

    /// Makes an agent's (or the phone's) task off the UI thread: the repo, base, agent and slug are
    /// read and the worktree made in a job; `task_created` opens its pane.
    fn start_api_task(&mut self, caller: PaneId, request: u64, req: ApiTask, link: bool) {
        let cwd = self.procs.get(&caller).and_then(|p| p.cwd.clone());
        let cfg = self.cfg.clone();
        let id = self.tasks.take_id();
        let prompt = req.prompt.clone().filter(|t| !t.trim().is_empty());
        self.tasks.making.push((request, caller, req.title.trim().to_string()));
        let origin = Origin::Api { request, caller, link };
        self.tasks.spawn(&self.ctx, Kind::Create(origin), "nictalope-tasks-create", move || {
            let result = api_create(cwd, &cfg, &req, id);
            Done::Created(Box::new(Created { origin, result, prompt }))
        });
    }

    /// (id, pane, title, repo) of every task.
    pub(super) fn tasks_snapshot(&self) -> Vec<(u64, Option<PaneId>, String, PathBuf)> {
        self.tasks.list.iter().map(|t| (t.id, self.task_pane(t), t.title.clone(), t.repo.clone())).collect()
    }

    /// A task made from the phone, in the repo of `pane` (the person is the one asking: no confirmation).
    pub(super) fn remote_new_task(&mut self, pane: PaneId, title: String, prompt: String) {
        if !self.cfg.tasks.enabled || !self.panes.contains_key(&pane) {
            return;
        }
        self.ensure_tasks_loaded();
        let req = ApiTask { title, base: None, agent: None, prompt: Some(prompt).filter(|p| !p.trim().is_empty()) };
        self.tasks.last_request += 1;
        let request = self.tasks.last_request;
        self.start_api_task(pane, request, req, false);
    }

    /// `nictalope task list`: the tasks of the caller's repo and those whose pane it opened (every
    /// repo's with `--all`, only if `[api] read_other_panes`), with how they go.
    pub(super) fn api_task_list(&mut self, caller: PaneId, all: bool) -> Vec<serde_json::Value> {
        self.ensure_tasks_loaded();
        let all = all && self.cfg.api.read_other_panes;
        let repo = self.procs.get(&caller).and_then(|p| p.cwd.as_deref()).and_then(tasks::main_repo);
        let canon = |p: &std::path::Path| tasks::canonical(p);
        let repo = repo.map(|r| canon(&r));
        let mut out: Vec<serde_json::Value> = self
            .tasks
            .list
            .iter()
            .map(|t| (t, self.task_pane(t)))
            .filter(|(t, pane)| {
                let opened = pane.and_then(|p| self.panes.get(&p)).is_some_and(|p| p.opened_by == Some(caller));
                all || opened || repo.as_ref().is_some_and(|r| canon(&t.repo) == *r)
            })
            .map(|(t, pane)| {
                let status = pane.and_then(|p| self.panes.get(&p)).map(|p| match p.status {
                    Status::Idle => "idle",
                    Status::Working => "working",
                    Status::Done => "done",
                    Status::Waiting => "waiting",
                });
                let s = self.tasks.summaries.get(&t.id).copied().unwrap_or_default();
                serde_json::json!({
                    "id": t.id, "title": t.title, "branch": t.branch, "path": t.path, "agent": t.agent,
                    "pane": pane, "status": status, "files": s.files, "added": s.added, "removed": s.removed,
                    "merged": t.merged.as_ref().map(|m| m.number),
                })
            })
            .collect();
        for a in self.tasks.asks.iter().filter(|a| a.caller == caller) {
            out.push(serde_json::json!({"request": a.request, "title": a.task.title, "status": "pending"}));
        }
        for (request, _, title) in self.tasks.making.iter().filter(|m| m.1 == caller) {
            out.push(serde_json::json!({"request": request, "title": title, "status": "pending"}));
        }
        out
    }

    fn api_ask_dialog(&mut self, ui: &mut egui::Ui) {
        if self.tasks.dialog.is_some() || self.tasks.archive.is_some() {
            return;
        }
        let Some(ask) = self.tasks.asks.first_mut() else { return };
        let shown = *ask.shown.get_or_insert_with(Instant::now);
        let Ask { request, caller, task: req, .. } = ask.clone();
        if !self.panes.contains_key(&caller) {
            self.tasks.asks.remove(0);
            return;
        }
        let armed = shown.elapsed() >= ASK_ARM;
        if !armed {
            ui.ctx().request_repaint_after(ASK_ARM.saturating_sub(shown.elapsed()));
        }
        ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_) | egui::Event::Paste(_))));
        let name = self.display_name(caller);
        let base = req.base.clone().filter(|b| !b.trim().is_empty()).unwrap_or_else(|| t("tasks.ask_default_base").into());
        let agent = req.agent.clone().filter(|a| !a.trim().is_empty()).unwrap_or_else(|| self.cfg.tasks.agent.clone());
        let kit = self.kit();
        let (text_c, muted) = (self.ui.text, self.ui.muted);
        let mut choice: Option<(bool, bool)> = None;
        egui::Modal::new(Id::unique("tasks-api-ask")).frame(self.modal_frame(false)).show(ui.ctx(), |ui| {
            ui.set_width(560.0);
            ui.label(
                ui_kit::bold(tf("tasks.ask_title", &[("pane", &caller.to_string()), ("name", &name)]), ui_kit::TEXT_HEADING)
                    .color(text_c),
            );
            ui.add_space(4.0);
            ui.label(RichText::new(format!("«{}»", req.title)).size(ui_kit::TEXT_LEAD).color(text_c));
            if let Some(p) = req.prompt.as_deref().filter(|p| !p.trim().is_empty()) {
                ui.label(RichText::new(t("tasks.ask_prompt")).size(ui_kit::TEXT_SMALL).color(muted));
                egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(crate::secrets_guard::redact(p)).monospace().size(ui_kit::TEXT_SMALL))
                            .wrap(),
                    );
                });
            }
            ui.add_space(4.0);
            egui::Grid::new("tasks-ask-grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new(t("tasks.base")).size(ui_kit::TEXT_SMALL).color(muted));
                ui.label(RichText::new(&base).monospace().size(ui_kit::TEXT_SMALL).color(text_c));
                ui.end_row();
                ui.label(RichText::new(t("tasks.agent")).size(ui_kit::TEXT_SMALL).color(muted));
                ui.label(RichText::new(&agent).monospace().size(ui_kit::TEXT_SMALL).color(text_c));
                ui.end_row();
            });
            kit.hint(ui, t("tasks.ask_body"));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(armed, kit.primary_button(t("tasks.ask_ok"))).clicked() {
                    choice = Some((true, false));
                }
                if ui.add_enabled(armed, kit.button(t("tasks.ask_always"))).clicked() {
                    choice = Some((true, true));
                }
                if ui.add_enabled(armed, egui::Button::new(RichText::new(t("tasks.ask_no")).size(ui_kit::TEXT_BODY))).clicked() {
                    choice = Some((false, false));
                }
            });
        });
        let Some((yes, always)) = choice else { return };
        self.tasks.asks.remove(0);
        if always {
            self.tasks.trusted.insert(caller);
        }
        if yes {
            self.start_api_task(caller, request, req, true);
        }
    }

    fn new_task_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut d) = self.tasks.dialog.take() else { return };
        let cfg = self.cfg.tasks.clone();
        let kit = self.kit();
        let (text_c, muted) = (self.ui.text, self.ui.muted);
        let creating = d.creating;
        d.refresh_preview(&cfg);
        let (path, cmds) = match &d.preview {
            Some((_, p)) => (p.path.clone(), p.cmds.clone()),
            None => (PathBuf::new(), Vec::new()),
        };
        let mut create = false;
        let mut close = false;
        let mut load_issues = false;
        let mut pick_issue = None;
        let frame = self.modal_frame(false);
        let repo_name = d.repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        egui::Modal::new(Id::unique("tasks-new")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(620.0);
            ui.label(ui_kit::bold(tf("tasks.new_title", &[("repo", &repo_name)]), ui_kit::TEXT_HEADING).color(text_c));
            kit.hint(ui, t("tasks.new_body"));
            ui.add_space(ui_kit::SPACE_S);
            ui.horizontal(|ui| {
                if ui.selectable_label(!d.from_issue, t("tasks.from_name")).clicked() {
                    d.from_issue = false;
                    d.issue = None;
                    d.prompt.clear();
                }
                let issue_tab = ui.add_enabled(d.gh, egui::Button::selectable(d.from_issue, t("tasks.from_issue")));
                let issue_tab = if d.gh { issue_tab } else { issue_tab.on_disabled_hover_text(t("tasks.no_gh")) };
                if issue_tab.clicked() && !d.from_issue {
                    d.from_issue = true;
                    if d.issues.is_none() {
                        load_issues = true;
                    }
                }
            });
            ui.add_space(ui_kit::SPACE_S);
            if d.from_issue {
                match &d.issues {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            kit.hint(ui, t("tasks.loading_issues"));
                        });
                    }
                    Some(Err(e)) => {
                        kit.error(ui, tf("tasks.issues_error", &[("e", e)]));
                    }
                    Some(Ok(list)) if list.is_empty() => {
                        kit.hint(ui, t("tasks.no_issues"));
                    }
                    Some(Ok(list)) => {
                        ui.add(
                            egui::TextEdit::singleline(&mut d.filter).hint_text(t("tasks.filter")).desired_width(f32::INFINITY),
                        );
                        let q = d.filter.to_lowercase();
                        egui::ScrollArea::vertical().id_salt("tasks-issues").max_height(150.0).show(ui, |ui| {
                            for i in list.iter().filter(|i| {
                                q.is_empty() || i.title.to_lowercase().contains(&q) || i.number.to_string().contains(&q)
                            }) {
                                let on = d.issue.as_ref().is_some_and(|x| x.0 == i.number);
                                let label = RichText::new(format!("#{}  {}", i.number, i.title)).size(ui_kit::TEXT_BODY);
                                if ui.selectable_label(on, label).clicked() && !on {
                                    pick_issue = Some(i.number);
                                }
                            }
                        });
                    }
                }
                if d.issue.is_some() {
                    ui.add_space(ui_kit::SPACE_S);
                    ui.checkbox(&mut d.send_prompt, RichText::new(t("tasks.send_prompt")).size(ui_kit::TEXT_BODY).color(text_c));
                    egui::ScrollArea::vertical().id_salt("tasks-prompt").max_height(140.0).show(ui, |ui| {
                        ui.add_enabled(
                            d.send_prompt,
                            egui::TextEdit::multiline(&mut d.prompt).desired_rows(4).desired_width(f32::INFINITY),
                        );
                    });
                }
            } else {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut d.title)
                        .id(Id::unique("tasks-title"))
                        .hint_text(t("tasks.title_hint"))
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut d.focus) {
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !d.title.trim().is_empty() {
                    create = true;
                }
                ui.add_space(ui_kit::SPACE_S);
                ui.label(RichText::new(t("tasks.first_prompt")).size(ui_kit::TEXT_SMALL).color(muted));
                egui::ScrollArea::vertical().id_salt("tasks-prompt-name").max_height(120.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut d.prompt)
                            .hint_text(t("tasks.first_prompt_hint"))
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                });
            }
            ui.add_space(ui_kit::SPACE_M);
            egui::Grid::new("tasks-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label(RichText::new(t("tasks.branch")).size(ui_kit::TEXT_SMALL).color(muted));
                if ui.add(egui::TextEdit::singleline(&mut d.branch).desired_width(300.0)).changed() {
                    d.branch_typed = true;
                }
                ui.end_row();
                ui.label(RichText::new(t("tasks.base")).size(ui_kit::TEXT_SMALL).color(muted));
                ui.add(egui::TextEdit::singleline(&mut d.base).desired_width(300.0));
                ui.end_row();
                ui.label(RichText::new(t("tasks.agent")).size(ui_kit::TEXT_SMALL).color(muted));
                ui.horizontal(|ui| {
                    for a in d.installed.clone() {
                        if ui.selectable_label(d.agent == a, a).clicked() {
                            d.agent = a.to_string();
                        }
                    }
                });
                ui.end_row();
                ui.label(RichText::new(t("tasks.profile")).size(ui_kit::TEXT_SMALL).color(muted));
                ui.label(
                    RichText::new(d.profile.clone().unwrap_or_else(|| t("tasks.no_profile").into()))
                        .size(ui_kit::TEXT_SMALL)
                        .color(text_c),
                );
                ui.end_row();
            });
            ui.add_space(ui_kit::SPACE_M);
            ui.label(RichText::new(t("ship.commands")).size(ui_kit::TEXT_SMALL).color(muted));
            egui::Frame::new().fill(self.theme.bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    for c in &cmds {
                        ui.add(
                            egui::Label::new(RichText::new(c).monospace().size(ui_kit::TEXT_SMALL).color(self.theme.fg)).wrap(),
                        );
                    }
                },
            );
            if let Some(e) = &d.error {
                ui.add_space(ui_kit::SPACE_S);
                ui.add(egui::Label::new(RichText::new(e).size(ui_kit::TEXT_SMALL).color(kit.danger)).wrap());
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if creating {
                    ui.spinner();
                    return;
                }
                let ready =
                    !d.branch.trim().is_empty() && if d.from_issue { d.issue.is_some() } else { !d.title.trim().is_empty() };
                if ui.add_enabled(ready, kit.primary_button(t("tasks.create"))).clicked() {
                    create = true;
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    close = true;
                }
            });
        });
        let generation = d.generation;
        if load_issues {
            let (repo, env) = (d.repo.clone(), d.env.clone());
            self.tasks.spawn(&self.ctx, Kind::Other, "nictalope-tasks", move || {
                Done::Issues(generation, tasks::list_issues(&repo, &env))
            });
        }
        if let Some(n) = pick_issue {
            let (repo, env) = (d.repo.clone(), d.env.clone());
            self.tasks.spawn(&self.ctx, Kind::Other, "nictalope-tasks", move || {
                Done::Issue(generation, tasks::view_issue(&repo, n, &env).map(|(title, body, url)| (n, title, body, url)))
            });
        }
        if close && !creating {
            return;
        }
        if create && !creating {
            let id = self.tasks.take_id();
            let task = Task {
                id,
                title: d.task_title(),
                repo: d.repo.clone(),
                path: path.clone(),
                branch: d.branch.trim().to_string(),
                base: d.base.trim().to_string(),
                agent: d.agent.clone(),
                profile: d.profile.clone(),
                issue: d.issue.as_ref().map(|(n, title, url)| tasks::Issue {
                    number: *n,
                    title: title.clone(),
                    url: url.clone(),
                }),
                created: unix_now(),
                merged: None,
                announced: false,
            };
            let copy = cfg.copy.clone();
            let prompt = (d.send_prompt && !d.prompt.trim().is_empty()).then(|| d.prompt.clone());
            d.error = None;
            d.creating = true;
            let origin = Origin::Dialog(generation);
            self.tasks.spawn(&self.ctx, Kind::Create(origin), "nictalope-tasks-create", move || {
                let r = tasks::create(&task.repo, &task.path, &task.branch, &task.base, &copy);
                let result = r.map(|copied| {
                    let mut task = task;
                    task.path = tasks::canonical(&task.path);
                    (task, copied)
                });
                Done::Created(Box::new(Created { origin, result, prompt }))
            });
        }
        self.tasks.dialog = Some(d);
    }

    fn archive_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut a) = self.tasks.archive.take() else { return };
        let Some(task) = self.tasks.list.iter().find(|t| t.id == a.id).cloned() else { return };
        ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_) | egui::Event::Paste(_))));
        let kit = self.kit();
        let (text_c, muted) = (self.ui.text, self.ui.muted);
        let cmds = tasks::archive_plan(&task, &a.prep, a.force, a.delete_branch);
        let panes = self.task_panes(&task);
        let mut go = None;
        egui::Modal::new(Id::unique("tasks-archive")).frame(self.modal_frame(true)).show(ui.ctx(), |ui| {
            ui.set_width(600.0);
            ui.label(
                ui_kit::bold(tf("tasks.archive_title", &[("title", &truncate(&task.title, 50))]), ui_kit::TEXT_HEADING)
                    .color(text_c),
            );
            let body = match &task.merged {
                Some(m) => tf("tasks.archive_merged", &[("n", &m.number.to_string())]),
                None => t("tasks.archive_unmerged").to_string(),
            };
            ui.label(RichText::new(body).size(ui_kit::TEXT_SMALL).color(muted));
            ui.add_space(6.0);
            ui.checkbox(
                &mut a.delete_branch,
                RichText::new(tf("tasks.delete_branch", &[("branch", &task.branch)])).size(ui_kit::TEXT_BODY),
            );
            if task.merged.is_some() && a.prep.branch_exists && !a.prep.in_merged_pr {
                kit.hint(ui, t("tasks.branch_not_in_pr"));
            }
            if a.prep.dirty {
                ui.checkbox(&mut a.force, RichText::new(t("tasks.force")).size(ui_kit::TEXT_SMALL).color(kit.danger));
            }
            if !panes.is_empty() {
                kit.hint(ui, t("tasks.closes_pane"));
            }
            ui.add_space(6.0);
            egui::Frame::new().fill(self.theme.bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    for c in &cmds {
                        ui.add(
                            egui::Label::new(
                                RichText::new(c.display()).monospace().size(ui_kit::TEXT_SMALL).color(self.theme.fg),
                            )
                            .wrap(),
                        );
                    }
                },
            );
            if let Some(e) = &a.error {
                kit.error(ui, e.as_str());
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let blocked = a.prep.dirty && !a.force;
                if ui.add_enabled(!blocked, kit.danger_button(t("tasks.archive_ok"))).clicked() {
                    go = Some(true);
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    go = Some(false);
                }
                if blocked {
                    kit.hint(ui, t("tasks.dirty"));
                }
            });
        });
        match go {
            Some(true) => {
                // The panes go first: git refuses to remove a worktree a process is still in on
                // Windows, and they may take a moment to exit (`run_archive` retries).
                for p in panes {
                    self.close_pane(p);
                }
                self.tasks.panes.retain(|_, id| *id != task.id);
                let id = task.id;
                self.tasks.busy.insert(id);
                self.tasks.spawn(&self.ctx, Kind::Archive(id), "nictalope-tasks-archive", move || {
                    Done::Archived(id, tasks::run_archive(&cmds, ARCHIVE_TRIES, ARCHIVE_PAUSE))
                });
            }
            Some(false) => {}
            None => self.tasks.archive = Some(a),
        }
    }
}

type TaskId = u64;

impl Tasks {
    pub(super) fn get(&self, id: u64) -> Option<&Task> {
        self.list.iter().find(|t| t.id == id)
    }

    /// Reads `tasks.json` once; the id counter starts above every saved id.
    pub(super) fn ensure_loaded(&mut self) {
        if std::mem::replace(&mut self.loaded, true) {
            return;
        }
        let (list, broken) = tasks::load_from(&tasks::store_path());
        self.next_id = tasks::IdCounter::new(list.iter().map(|t| t.id), unix_now().max(0) as u64);
        self.broken_store = broken;
        self.saved = list.clone();
        self.list = list;
    }

    /// A fresh task id.
    fn take_id(&mut self) -> u64 {
        self.ensure_loaded();
        self.next_id.next()
    }

    fn spawn(&mut self, ctx: &egui::Context, kind: Kind, name: &str, work: impl FnOnce() -> Done + Send + 'static) {
        self.jobs.push((kind, Job::spawn(name, ctx, work)));
    }

    /// The tasks for the phone: title, branch, the agent's status, the diff size and the merged PR.
    pub(super) fn remote_json(&self, panes: &super::feature::Panes) -> Vec<serde_json::Value> {
        self.list
            .iter()
            .map(|t| {
                let opened = self.panes.iter().find(|(p, id)| **id == t.id && panes.get(**p).is_some()).map(|(p, _)| *p);
                let pane = opened.or_else(|| {
                    panes
                        .ordered()
                        .into_iter()
                        .find(|id| panes.proc(*id).and_then(|p| p.cwd.as_deref()).is_some_and(|c| c.starts_with(&t.path)))
                });
                let status = pane.and_then(|p| panes.get(p)).map(|p| match p.status {
                    Status::Idle => "idle",
                    Status::Working => "working",
                    Status::Done => "done",
                    Status::Waiting => "waiting",
                });
                let s = self.summaries.get(&t.id).copied().unwrap_or_default();
                serde_json::json!({
                    "id": t.id, "title": t.title, "branch": t.branch, "agent": t.agent, "pane": pane, "status": status,
                    "files": s.files, "added": s.added, "removed": s.removed,
                    "merged": t.merged.as_ref().map(|m| m.number),
                    "repo": t.repo.file_name().map(|n| n.to_string_lossy().into_owned()),
                })
            })
            .collect()
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// An agent's task, made in a job: the repo of `cwd`, the requested base (checked) or the default,
/// the requested agent if installed, a free slug, then the worktree.
fn api_create(cwd: Option<PathBuf>, cfg: &Config, req: &ApiTask, id: u64) -> Result<(Task, Vec<String>), String> {
    let p = prep(cwd, cfg).map_err(|k| t(k).to_string())?;
    let tc = &cfg.tasks;
    let base = req.base.as_deref().map(str::trim).filter(|b| !b.is_empty()).map(str::to_string).unwrap_or(p.base);
    tasks::verify_base(&p.repo, &base)?;
    let agent =
        req.agent.clone().filter(|a| p.installed.contains(&a.as_str())).unwrap_or_else(|| {
            if p.installed.contains(&tc.agent.as_str()) { tc.agent.clone() } else { p.installed[0].to_string() }
        });
    let dir = tasks::tasks_dir(&p.repo, &tc.dir);
    let slug = tasks::free_slug(&tasks::slug(&req.title), |s| {
        dir.join(s).exists() || crate::attempts::branch_exists(&p.repo, &tasks::branch_for(&tc.branch_prefix, s, None))
    });
    let path = dir.join(&slug);
    let branch = tasks::branch_for(&tc.branch_prefix, &slug, None);
    let copied = tasks::create(&p.repo, &path, &branch, &base, &tc.copy)?;
    let task = Task {
        id,
        title: req.title.trim().to_string(),
        repo: p.repo,
        path: tasks::canonical(&path),
        branch,
        base,
        agent,
        profile: p.profile,
        issue: None,
        created: unix_now(),
        merged: None,
        announced: false,
    };
    Ok((task, copied))
}

/// The repo of `cwd` (its main repo, also from inside a worktree), with what the dialog shows.
fn prep(cwd: Option<PathBuf>, cfg: &Config) -> Result<Prep, &'static str> {
    let repo = cwd.as_deref().and_then(tasks::main_repo).ok_or("tasks.no_repo")?;
    if crate::review::git(&repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return Err("attempts.no_commits");
    }
    let installed: Vec<&'static str> = AGENTS.iter().copied().filter(|a| platform::which(a).is_some()).collect();
    let dir = tasks::tasks_dir(&repo, &cfg.tasks.dir);
    // The profile the task's folder gets (its `paths`), as any pane opened there.
    let profile = crate::profiles::for_cwd(cfg, Some(&dir.join("x"))).cloned();
    let env: Vec<(String, String)> = profile.as_ref().map(crate::profiles::env).unwrap_or_default().into_iter().collect();
    Ok(Prep {
        base: tasks::default_base(&repo),
        installed: if installed.is_empty() { vec!["claude"] } else { installed },
        profile: profile.map(|p| p.name),
        env,
        gh: crate::ship::gh_bin().is_some(),
        repo,
    })
}
