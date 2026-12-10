//! The commit dialog of the review: pick the files, write the message, and commit, push and open
//! the pull request, with the exact commands in view before they run. The logic is in `ship.rs`.

use super::feature::{Feature, Keys, Request, Services};
use super::*;
use crate::config::Profile;
use crate::job::Job;
use crate::ship::{self, Cmd, Outcome, Plan, PrSpec, State};

/// What opening the dialog reads off the UI thread.
struct Loaded {
    pane: PaneId,
    state: Result<State, String>,
    env: Vec<(String, String)>,
    existing: Option<(u64, String)>,
    draft: bool,
}

/// What running the commands left, read off the UI thread.
struct Ran {
    out: Outcome,
    /// The commands that ran (the error's index points here).
    cmds: Vec<Cmd>,
    /// The repo read again after a failure that left some commands done.
    state: Option<State>,
}

struct Dialog {
    pane: PaneId,
    st: State,
    /// The pane's profile environment (git identity, `GH_TOKEN`): passed to the commands, never shown.
    env: Vec<(String, String)>,
    /// Which changes go in the commit (same order as `st.changes`).
    on: Vec<bool>,
    message: String,
    new_branch: bool,
    branch: String,
    /// The branch name was typed (stop proposing one from the message).
    branch_typed: bool,
    push: bool,
    pr: bool,
    title: String,
    title_typed: bool,
    body: String,
    base: String,
    draft: bool,
    /// The PR the branch already has (number and URL): no "create PR" then.
    existing: Option<(u64, String)>,
    error: Option<String>,
}

impl Dialog {
    fn new(pane: PaneId, st: State, env: Vec<(String, String)>, existing: Option<(u64, String)>, draft: bool) -> Self {
        let base = st.default_branch.clone().unwrap_or_else(|| "main".into());
        let on_default = st.on_default();
        let has_changes = !st.changes.is_empty();
        Dialog {
            pane,
            on: vec![true; st.changes.len()],
            message: String::new(),
            // On the default branch with changes, or on a detached HEAD (nothing to push to without one).
            new_branch: st.op.is_none() && ((on_default && has_changes) || st.branch.is_none()),
            branch: String::new(),
            branch_typed: false,
            push: st.remote.is_some(),
            pr: st.gh && st.remote.is_some() && existing.is_none() && !on_default && st.branch.is_some(),
            title: String::new(),
            title_typed: false,
            body: st.template.clone().unwrap_or_default(),
            base,
            draft,
            existing,
            error: None,
            env,
            st,
        }
    }

    fn subject(&self) -> &str {
        self.message.lines().next().unwrap_or("").trim()
    }

    /// The new branch to create, if any (none mid-merge: git refuses to switch then).
    fn new_branch(&self) -> Option<String> {
        (self.new_branch && self.st.op.is_none() && !self.branch.trim().is_empty()).then(|| self.branch.trim().to_string())
    }

    /// Push and PR need a branch: the new one, or the current one (none on a detached HEAD).
    fn has_branch(&self) -> bool {
        self.new_branch().is_some() || self.st.branch.is_some()
    }

    /// Mid-merge every tracked change goes in the commit: keep them ticked.
    fn tick_tracked(&mut self) {
        if self.st.op.is_some() {
            for (c, on) in self.st.changes.iter().zip(self.on.iter_mut()) {
                if !c.untracked() {
                    *on = true;
                }
            }
        }
    }

    /// The repo after a run that failed halfway. If the commit went through, what is left was not
    /// chosen for it: nothing ticked and an empty message (the PR title stays). Otherwise each file
    /// keeps its tick, by path.
    fn reload(&mut self, st: State, committed: bool) {
        if committed {
            if !self.title_typed {
                self.title = self.subject().to_string();
                self.title_typed = true;
            }
            self.message.clear();
            self.on = vec![false; st.changes.len()];
        } else {
            let before: HashMap<&str, bool> =
                self.st.changes.iter().map(|c| c.path.as_str()).zip(self.on.iter().copied()).collect();
            self.on = st.changes.iter().map(|c| before.get(c.path.as_str()).copied().unwrap_or(true)).collect();
        }
        self.new_branch = false;
        self.st = st;
        self.tick_tracked();
    }

    fn plan(&self) -> Plan {
        let files: Vec<String> =
            self.st.changes.iter().zip(&self.on).filter(|(_, on)| **on).map(|(c, _)| c.path.clone()).collect();
        let committing = !files.is_empty() && !self.subject().is_empty();
        let new_branch = self.new_branch();
        let can_push = self.st.remote.is_some() && self.has_branch();
        let push = self.push && can_push;
        let pr = (self.pr && push && self.existing.is_none() && self.st.gh && !self.title.trim().is_empty()).then(|| PrSpec {
            title: self.title.trim().to_string(),
            body: self.body.clone(),
            base: self.base.trim().to_string(),
            draft: self.draft,
        });
        Plan { new_branch, files: if committing { files } else { Vec::new() }, message: self.message.clone(), push, pr }
    }
}

#[derive(Default)]
pub(super) struct Ship {
    loading: Option<Job<Loaded>>,
    dialog: Option<Dialog>,
    running: Option<Job<Ran>>,
}

impl Ship {
    /// Reads the repo at `root` and opens the dialog for `pane` (with its profile's environment).
    pub(super) fn open(
        &mut self,
        ctx: &egui::Context,
        pane: PaneId,
        root: PathBuf,
        profile: Option<Profile>,
        existing: Option<(u64, String)>,
        draft: bool,
    ) {
        if self.loading.is_some() || self.dialog.is_some() {
            return;
        }
        self.loading = Some(Job::spawn("nictalope-ship", ctx, move || {
            let env: Vec<(String, String)> = profile.as_ref().map(crate::profiles::env).unwrap_or_default().into_iter().collect();
            let state = ship::read_state(&root);
            Loaded { pane, state, env, existing, draft }
        }));
    }
}

impl Feature for Ship {
    fn tick(&mut self, cx: &mut Services) {
        if let Some(l) = crate::job::take(&mut self.loading) {
            match l.state {
                Err(e) => cx.toast(tf("ship.error", &[("e", &e)])),
                Ok(st) => {
                    let existing = l.existing;
                    let nothing = st.changes.is_empty()
                        && (st.remote.is_none() || (st.upstream.is_some() && st.ahead == 0))
                        && (existing.is_some() || !st.gh || st.upstream.is_none());
                    if nothing {
                        cx.toast(t("ship.nothing"));
                        return;
                    }
                    self.dialog = Some(Dialog::new(l.pane, st, l.env, existing, l.draft));
                }
            }
        }
        if let Some(Ran { out, cmds, state }) = crate::job::take(&mut self.running) {
            let Some(d) = self.dialog.as_mut() else { return };
            cx.request(Request::RefreshGit);
            cx.request(Request::ReloadReview(d.pane));
            match out.error {
                Some((i, e)) => {
                    let cmd = cmds.get(i).map(Cmd::display).unwrap_or_default();
                    d.error = Some(format!("{}\n$ {cmd}\n{e}", t("ship.failed")));
                    // What already ran is done: the next try starts from the repo as it is now.
                    if let Some(st) = state {
                        let committed = cmds[..i.min(cmds.len())].iter().any(|c| c.git_sub() == Some("commit"));
                        d.reload(st, committed);
                    }
                }
                None => {
                    match &out.pr_url {
                        Some(url) => {
                            cx.toast(tf("ship.pr_opened", &[("url", url)]));
                            platform::open(url);
                        }
                        None => cx.toast(t("ship.done")),
                    }
                    self.dialog = None;
                }
            }
        }
    }

    fn overlay(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        let Some(d) = self.dialog.as_mut() else { return };
        let kit = cx.kit();
        let running = self.running.is_some();
        if !running && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.dialog = None;
            return;
        }
        // Propose a branch name and a PR title from the message until they are typed.
        if !d.branch_typed {
            d.branch = if d.subject().is_empty() { String::new() } else { ship::branch_from_subject(d.subject()) };
        }
        if !d.title_typed {
            d.title = d.subject().to_string();
        }
        let (text_c, muted) = (cx.look.text, cx.look.muted);
        let (bg, fg) = (cx.theme.bg, cx.theme.fg);
        let mut go = false;
        let mut cancel = false;
        egui::Modal::new(Id::unique("ship-dialog")).frame(kit.modal_frame(false)).show(ui.ctx(), |ui| {
            ui.set_width(640.0);
            ui.add_enabled_ui(!running, |ui| {
                ui.label(ui_kit::bold(t("ship.title"), ui_kit::TEXT_HEADING).color(text_c));
                // Branch line: where this goes.
                let branch = d.st.branch.clone().unwrap_or_else(|| t("ship.detached").to_string());
                let mut line = tf("ship.on_branch", &[("branch", &branch)]);
                if let Some(u) = &d.st.upstream {
                    line.push_str(&format!("  →  {u}"));
                    if d.st.ahead > 0 {
                        line.push_str(&format!("  ↑{}", d.st.ahead));
                    }
                    if d.st.behind > 0 {
                        line.push_str(&format!("  ↓{}", d.st.behind));
                    }
                }
                ui.label(RichText::new(line).size(ui_kit::TEXT_SMALL).monospace().color(muted));
                if d.st.behind > 0 {
                    kit.hint(ui, t("ship.behind"));
                }
                match d.st.op {
                    Some(ship::Op::Rebase) => {
                        kit.error(ui, t("ship.in_rebase"));
                    }
                    Some(_) => {
                        kit.hint(ui, t("ship.in_merge"));
                    }
                    None => {}
                }
                d.tick_tracked();
                ui.add_space(ui_kit::SPACE_M);

                if !d.st.changes.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(ui_kit::bold(t("ship.files"), ui_kit::TEXT_BODY).color(text_c));
                        let all = d.on.iter().all(|x| *x);
                        if ui.add(kit.link_button(if all { t("ship.none") } else { t("ship.all") })).clicked() {
                            d.on.iter_mut().for_each(|x| *x = !all);
                        }
                    });
                    let locked = d.st.op.is_some();
                    egui::ScrollArea::vertical().id_salt("ship-files").max_height(150.0).show(ui, |ui| {
                        for (c, on) in d.st.changes.iter().zip(d.on.iter_mut()) {
                            let label = match &c.orig {
                                Some(o) => format!("{}  {o} → {}", c.code, c.path),
                                None => format!("{}  {}", c.code, c.path),
                            };
                            let text = RichText::new(label).monospace().size(ui_kit::TEXT_SMALL).color(text_c);
                            ui.add_enabled(!(locked && !c.untracked()), egui::Checkbox::new(on, text));
                        }
                    });
                    ui.add_space(ui_kit::SPACE_S);
                    ui.label(ui_kit::bold(t("ship.message"), ui_kit::TEXT_BODY).color(text_c));
                    ui.add(
                        egui::TextEdit::multiline(&mut d.message)
                            .id(Id::unique("ship-message"))
                            .hint_text(t("ship.message_hint"))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                    let n = d.subject().chars().count();
                    if n > ship::SUBJECT_MAX {
                        kit.error(ui, tf("ship.subject_long", &[("n", &n.to_string()), ("max", &ship::SUBJECT_MAX.to_string())]));
                    }
                } else {
                    kit.hint(ui, t("ship.no_changes"));
                }
                // A new branch: proposed on the default branch, needed on a detached HEAD to push.
                let detached = d.st.branch.is_none();
                let offer = d.st.op.is_none() && ((d.st.on_default() && !d.st.changes.is_empty()) || detached);
                if offer {
                    ui.add_space(ui_kit::SPACE_S);
                    let hint = if detached { t("ship.need_branch") } else { t("ship.new_branch_hint") };
                    kit.toggle(ui, &mut d.new_branch, t("ship.new_branch"), Some(hint));
                    if d.new_branch {
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut d.branch)
                                .id(Id::unique("ship-branch"))
                                .hint_text("feat/…")
                                .desired_width(320.0),
                        );
                        if r.changed() {
                            d.branch_typed = true;
                        }
                    }
                }

                ui.add_space(ui_kit::SPACE_M);
                ui.add_enabled_ui(d.st.remote.is_some() && d.has_branch(), |ui| {
                    kit.toggle(ui, &mut d.push, t("ship.push"), None);
                });
                if d.st.remote.is_none() {
                    kit.hint(ui, t("ship.no_remote"));
                }
                if d.st.remote.is_some() {
                    match &d.existing {
                        Some((n, url)) => {
                            ui.horizontal(|ui| {
                                kit.hint(ui, tf("ship.pr_exists", &[("n", &n.to_string())]));
                                if ui.add(kit.link_button(t("ship.pr_view"))).clicked() {
                                    platform::open(url);
                                }
                            });
                        }
                        None if !d.st.gh => {
                            kit.hint(ui, t("ship.no_gh"));
                        }
                        None => {
                            let can_push = d.push && d.has_branch();
                            ui.add_enabled_ui(can_push, |ui| {
                                kit.toggle(ui, &mut d.pr, t("ship.pr"), None);
                            });
                            if d.pr && can_push {
                                egui::Grid::new("ship-pr").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                                    ui.label(RichText::new(t("ship.pr_title")).size(ui_kit::TEXT_SMALL).color(muted));
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut d.title)
                                                .id(Id::unique("ship-title"))
                                                .desired_width(480.0),
                                        )
                                        .changed()
                                    {
                                        d.title_typed = true;
                                    }
                                    ui.end_row();
                                    ui.label(RichText::new(t("ship.pr_base")).size(ui_kit::TEXT_SMALL).color(muted));
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut d.base)
                                                .id(Id::unique("ship-base"))
                                                .desired_width(180.0),
                                        );
                                        ui.checkbox(&mut d.draft, RichText::new(t("ship.pr_draft")).size(ui_kit::TEXT_SMALL));
                                    });
                                    ui.end_row();
                                });
                                ui.label(RichText::new(t("ship.pr_body")).size(ui_kit::TEXT_SMALL).color(muted));
                                egui::ScrollArea::vertical().id_salt("ship-body").max_height(140.0).show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::multiline(&mut d.body)
                                            .id(Id::unique("ship-body-edit"))
                                            .desired_rows(4)
                                            .desired_width(f32::INFINITY),
                                    );
                                });
                            }
                        }
                    }
                }
            });

            // The exact commands.
            let plan = d.plan();
            let cmds = ship::commands(&d.st, &plan);
            ui.add_space(ui_kit::SPACE_M);
            ui.label(RichText::new(t("ship.commands")).size(ui_kit::TEXT_SMALL).color(muted));
            egui::Frame::new().fill(bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if cmds.is_empty() {
                    ui.label(RichText::new("—").monospace().size(ui_kit::TEXT_SMALL).color(fg));
                }
                for c in &cmds {
                    ui.add(egui::Label::new(RichText::new(c.display()).monospace().size(ui_kit::TEXT_SMALL).color(fg)).wrap());
                }
            });
            if let Some(e) = &d.error {
                ui.add_space(ui_kit::SPACE_S);
                ui.add(egui::Label::new(RichText::new(e).monospace().size(ui_kit::TEXT_SMALL).color(kit.danger)).wrap());
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if running {
                    ui.spinner();
                    kit.hint(ui, t("ship.running"));
                    return;
                }
                let label = match (!plan.files.is_empty(), plan.push, plan.pr.is_some()) {
                    (true, false, _) => t("ship.go_commit"),
                    (true, true, false) => t("ship.go_commit_push"),
                    (true, true, true) => t("ship.go_all"),
                    (false, true, false) => t("ship.go_push"),
                    (false, true, true) => t("ship.go_push_pr"),
                    (false, false, _) => t("ship.go_commit"),
                };
                // Files ticked without a message: the commit is missing, not optional.
                let needs_message = d.on.iter().any(|x| *x) && d.subject().is_empty();
                let needs_branch = d.new_branch && d.st.op.is_none() && d.branch.trim().is_empty();
                let ready = !cmds.is_empty() && !needs_message && !needs_branch;
                if ui.add_enabled(ready, kit.primary_button(label)).clicked() {
                    go = true;
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    cancel = true;
                }
            });
        });
        if cancel {
            self.dialog = None;
            return;
        }
        if go {
            let cmds = ship::commands(&d.st, &d.plan());
            let env = d.env.clone();
            let root = d.st.root.clone();
            d.error = None;
            self.running = Some(Job::spawn("nictalope-ship-run", ui.ctx(), move || {
                let out = ship::run_all(&cmds, &env);
                // Part of it ran: read the repo again here, not on the UI thread.
                let state = (out.error.is_some() && out.done > 0).then(|| ship::read_state(&root).ok()).flatten();
                Ran { out, cmds, state }
            }));
        }
    }

    fn keys(&self) -> Keys {
        if self.dialog.is_some() { Keys::Shortcuts } else { Keys::Pass }
    }
}

impl App {
    /// Opens the commit dialog for the pane `id` (its repo, its profile and the PR it already has).
    pub(super) fn open_ship(&mut self, id: PaneId) {
        if !self.cfg.review.ship {
            return;
        }
        let root = self
            .review
            .as_ref()
            .filter(|r| r.pane == id)
            .map(|r| r.root.clone())
            .or_else(|| self.procs.get(&id).and_then(|x| x.cwd.as_deref()).and_then(crate::review::repo_root));
        let Some(root) = root else {
            self.toast(t("review.no_repo"));
            return;
        };
        let profile = self
            .panes
            .get(&id)
            .and_then(|p| p.profile.as_deref())
            .and_then(|name| crate::profiles::by_name(&self.cfg, name))
            .cloned();
        let existing = self.git_of(id).and_then(|g| g.pr.as_ref().map(|p| (p.number, p.url.clone())));
        let draft = self.cfg.review.pr_draft;
        let ctx = self.ctx.clone();
        self.features.ship.open(&ctx, id, root, profile, existing, draft);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ship::Change;

    fn change(path: &str, code: &str) -> Change {
        Change { path: path.into(), orig: None, code: code.into() }
    }

    fn state(changes: Vec<Change>) -> State {
        State {
            root: PathBuf::from("/r"),
            branch: Some("feat/x".into()),
            upstream: Some("origin/feat/x".into()),
            remote: Some("origin".into()),
            default_branch: Some("main".into()),
            gh: true,
            changes,
            ..Default::default()
        }
    }

    #[test]
    fn a_retry_after_the_commit_does_not_retick_what_was_left_out() {
        let mut d = Dialog::new(1, state(vec![change("a", " M"), change("b", " M"), change("c", "??")]), vec![], None, false);
        d.on = vec![true, false, true];
        d.message = "feat: a".into();
        // The commit went through and the push failed: only `b` is left, and it was not chosen.
        d.reload(state(vec![change("b", " M")]), true);
        assert_eq!(d.on, vec![false]);
        assert!(d.message.is_empty());
        assert_eq!((d.title.as_str(), d.title_typed), ("feat: a", true));
        assert!(d.plan().files.is_empty());
    }

    #[test]
    fn a_retry_before_the_commit_keeps_each_tick_by_path() {
        let mut d = Dialog::new(1, state(vec![change("a", " M"), change("b", " M")]), vec![], None, false);
        d.on = vec![false, true];
        d.message = "feat: b".into();
        d.reload(state(vec![change("new", "??"), change("b", " M"), change("a", " M")]), false);
        assert_eq!(d.on, vec![true, true, false]);
        assert_eq!(d.message, "feat: b");
    }

    #[test]
    fn a_detached_head_needs_a_branch_to_push() {
        let mut st = state(vec![change("a", " M")]);
        st.branch = None;
        st.upstream = None;
        let mut d = Dialog::new(1, st, vec![], None, false);
        assert!(d.new_branch && !d.pr);
        d.message = "feat: a".into();
        let plan = d.plan();
        assert!(!plan.push && plan.new_branch.is_none() && !plan.files.is_empty());
        d.branch = "feat/a".into();
        let plan = d.plan();
        assert!(plan.push);
        assert_eq!(plan.new_branch.as_deref(), Some("feat/a"));
    }

    #[test]
    fn mid_merge_tracked_files_stay_ticked_and_no_branch_is_created() {
        let mut st = state(vec![change("a", "UU"), change("junk", "??")]);
        st.op = Some(ship::Op::Merge);
        st.branch = Some("main".into());
        let mut d = Dialog::new(1, st, vec![], None, false);
        assert!(!d.new_branch);
        d.on = vec![false, false];
        d.tick_tracked();
        assert_eq!(d.on, vec![true, false]);
        d.new_branch = true;
        d.branch = "feat/y".into();
        assert_eq!(d.plan().new_branch, None);
    }
}
