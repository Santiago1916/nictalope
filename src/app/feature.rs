//! Features that own their state and reach the rest of the window through a narrow context.
//!
//! A feature implements [`Feature`] and is a field of [`Features`], listed once in
//! [`Features::all`]. The frame loop ticks it, draws its overlays, asks how much of the keyboard
//! it takes and shuts it down on exit, so a new feature does not touch the `App` struct, `new()`,
//! the tick list, the overlay list, the keyboard chain or `on_exit`. Instead of `&mut App` it gets
//! [`Services`]: the config, a waker for the workers it starts, toasts, a read-only view of the
//! panes and [`Request`]s for what only the window can do.

use super::ui_kit_view::kit_for;
use super::*;
use crate::ui_kit::Kit;
use crate::waker::Waker;

/// One self-contained part of the window. Every method has a default, so a feature implements
/// only what it uses.
pub(super) trait Feature {
    /// Every frame, before drawing.
    fn tick(&mut self, _cx: &mut Services) {}
    /// Its windows over everything else (after the main view and the docked panels).
    fn overlay(&mut self, _ui: &mut egui::Ui, _cx: &mut Services) {}
    /// How much of the keyboard it takes this frame.
    fn keys(&self) -> Keys {
        Keys::Pass
    }
    /// When the window closes.
    fn shutdown(&mut self) {}
}

/// How much of the keyboard a feature takes. The window honors the most restrictive one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Keys {
    /// Keys go where they normally go (the terminal or the focused field).
    #[default]
    Pass,
    /// Global shortcuts still run; nothing reaches the terminal (a dialog with its own fields).
    Shortcuts,
    /// Nothing runs and nothing reaches the terminal (a blocking confirmation).
    Block,
}

/// Every feature of the window. Adding one is a field here and a line in `all`.
#[derive(Default)]
pub(super) struct Features {
    /// System, RAM, disk and session metrics (docked panel).
    pub(super) sysmetrics: system_metrics_view::SystemMetrics,
    /// The confirmation when closing the window (keep or discard the session).
    pub(super) close: close_view::Close,
    /// Notes and checklists (docked panel).
    pub(super) notes: notes_view::Notes,
    /// The remote terminal: the phone sees the panes and the pending approvals and acts on them.
    pub(super) remote: remote_view::Remote,
    /// Voice mode: dictation and reading replies and permission requests aloud.
    pub(super) voice: voice_view::Voice,
    /// Commit, push and PR from the review.
    pub(super) ship: ship_view::Ship,
    /// The PR's threads, comments and failing checks, to send to the agent.
    pub(super) prfb: pr_feedback_view::PrFeedback,
}

impl Features {
    /// In tick and overlay order.
    fn all(&mut self) -> [&mut dyn Feature; 7] {
        [
            &mut self.sysmetrics,
            &mut self.close,
            &mut self.notes,
            &mut self.remote,
            &mut self.voice,
            &mut self.ship,
            &mut self.prfb,
        ]
    }

    fn tick(&mut self, cx: &mut Services) {
        // The phone shows the voice setting next to its dictation button.
        self.remote.voice_auto_send = self.voice.auto_send();
        self.all().into_iter().for_each(|f| f.tick(cx));
    }
}

/// What a feature may use of the window.
pub(super) struct Services<'a> {
    pub(super) cfg: &'a Config,
    /// For workers to ask for a frame when they have news.
    pub(super) wake: &'a Waker,
    /// The window's colors.
    pub(super) look: &'a Ui,
    /// The terminal theme (background and ANSI colors).
    pub(super) theme: &'a Theme,
    pub(super) panes: Panes<'a>,
    /// The focused pane of the active tab.
    pub(super) focused: Option<PaneId>,
    /// The interface language (the one picked in the app, or `[ui] language`).
    pub(super) lang: Lang,
    /// Permission requests waiting for an answer, oldest first.
    pub(super) approvals: &'a [Approval],
    /// The tasks (worktrees with their agent).
    pub(super) tasks: &'a tasks_view::Tasks,
    toast: &'a mut Option<(String, Instant, Option<crate::notice::Kind>)>,
    requests: &'a mut Vec<Request>,
}

/// Something only the window can do; it runs right after the feature returns.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Request {
    /// Focus that pane (and its tab).
    FocusPane(PaneId),
    /// Open or close the usage and cost view (`⌘⇧U`).
    ToggleUsageMetrics,
    /// Give the keyboard back to the terminal.
    FocusTerminal,
    /// Show this docked panel's tab in front when it shares a slot.
    DockFront(crate::dock::Panel),
    /// Paste into a pane through the secrets guard (`shell_lines`: confirm a multi-line paste
    /// into a shell first).
    Paste { pane: PaneId, text: String, shell_lines: bool },
    /// Copy through the secrets guard; a "copied" toast when it went straight to the clipboard.
    Copy(String),
    /// Answer the pending permission request at `index` (`allow`, `session` or `deny`).
    AnswerApproval { index: usize, decision: String },
    /// Send text to the agent in a pane as a prompt (pasted, then Enter, through the outbox that
    /// waits for the TUI); empty text only presses Enter.
    Submit { pane: PaneId, text: String },
    /// Paste text into a pane as is, without Enter or the secrets guard.
    PasteRaw { pane: PaneId, text: String },
    /// Write raw bytes to a pane's terminal (keystrokes).
    Write { pane: PaneId, bytes: Vec<u8> },
    /// Split the focused pane side by side.
    Split,
    /// Open a tab in `cwd` (the focused pane's folder when `None`), running `command` if given.
    NewTab { cwd: Option<PathBuf>, command: Option<String> },
    /// Offer to remove the old attempt worktrees of the repo at that path (with a confirmation).
    SweepAttempts(PathBuf),
    /// Look at the branches and PRs again now (after a commit, push or new PR).
    RefreshGit,
    /// Read the review's diff again if it is open on this pane.
    ReloadReview(PaneId),
    /// Send a prompt to the agent in a pane through the secrets guard (pasted, then Enter).
    SendPrompt { pane: PaneId, text: String },
    /// Make a task in the repo of `pane` (from the phone), with `prompt` as its first message.
    NewTask { pane: PaneId, title: String, prompt: String },
}

impl Services<'_> {
    pub(super) fn toast(&mut self, msg: impl Into<String>) {
        *self.toast = Some((msg.into(), Instant::now(), None));
    }

    pub(super) fn request(&mut self, r: Request) {
        self.requests.push(r);
    }

    /// The working folder of the focused pane.
    pub(super) fn focused_cwd(&self) -> Option<PathBuf> {
        self.focused.and_then(|id| self.panes.proc(id)).and_then(|p| p.cwd.clone())
    }

    /// The UI kit with the window's colors (the same one `App::kit` gives).
    pub(super) fn kit(&self) -> Kit {
        kit_for(self.look, self.theme, self.cfg)
    }
}

/// A read-only view of the open panes.
#[derive(Clone, Copy)]
pub(super) struct Panes<'a> {
    tabs: &'a [Tab],
    panes: &'a HashMap<PaneId, Pane>,
    procs: &'a HashMap<PaneId, PaneProc>,
    git: &'a git_info_view::GitSide,
}

impl<'a> Panes<'a> {
    pub(super) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Pane ids in tab order, then layout order.
    pub(super) fn ordered(&self) -> Vec<PaneId> {
        self.tabs.iter().flat_map(|t| leaves(&t.root)).collect()
    }

    /// Each tab's index with its pane ids in layout order.
    pub(super) fn by_tab(&self) -> impl Iterator<Item = (usize, Vec<PaneId>)> + 'a {
        self.tabs.iter().enumerate().map(|(i, t)| (i, leaves(&t.root)))
    }

    pub(super) fn get(&self, id: PaneId) -> Option<&'a Pane> {
        self.panes.get(&id)
    }

    pub(super) fn proc(&self, id: PaneId) -> Option<&'a PaneProc> {
        self.procs.get(&id)
    }

    pub(super) fn any_working(&self) -> bool {
        self.panes.values().any(|p| p.status == Status::Working)
    }

    /// The git branch of the pane's folder, if it is a repository.
    pub(super) fn branch(&self, id: PaneId) -> Option<String> {
        self.git.branch(id)
    }

    /// The name a pane goes by: the agent's title, the foreground program, the terminal title or
    /// the folder, in that order.
    pub(super) fn display_name(&self, id: PaneId) -> String {
        // Un cuadro o aviso puede seguir mostrando un panel que ya se cerró: nunca debe tumbar la app.
        let Some(p) = self.panes.get(&id) else { return tf("pane.closed", &[("n", &id.to_string())]) };
        let proc = self.procs.get(&id);
        let title = clean_title(&p.title);
        if proc.and_then(|x| x.agent).is_some() && !title.is_empty() {
            return title;
        }
        if let Some(fg) = proc.and_then(|x| x.foreground.clone())
            && !is_shell(&fg)
        {
            return fg;
        }
        if !title.is_empty() {
            return title;
        }
        proc.and_then(|x| x.cwd.as_ref()).map(|c| folder_name(c)).unwrap_or_else(|| "shell".into())
    }
}

impl App {
    /// Runs `f` with the features and the services they may use, then carries out their requests.
    pub(super) fn with_features<R>(&mut self, f: impl FnOnce(&mut Features, &mut Services) -> R) -> R {
        // The phone's state lists the tasks: load them first if nothing else did yet.
        self.ensure_tasks_loaded();
        let mut requests = Vec::new();
        let out = {
            let App {
                cfg,
                wake,
                ui,
                theme,
                tabs,
                active,
                panes,
                procs,
                git,
                approvals,
                lang_override,
                toast,
                features,
                tasks,
                ..
            } = self;
            let focused = tabs.get(*active).map(|t| t.focused);
            let lang = i18n::resolve(lang_override.as_deref().unwrap_or(&cfg.ui.language));
            let mut cx = Services {
                cfg,
                wake,
                look: ui,
                theme,
                panes: Panes { tabs, panes, procs, git },
                focused,
                lang,
                approvals,
                tasks,
                toast,
                requests: &mut requests,
            };
            f(features, &mut cx)
        };
        for r in requests {
            match r {
                Request::FocusPane(id) => self.focus_pane(id),
                Request::ToggleUsageMetrics => self.toggle_metrics(),
                Request::FocusTerminal => self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID))),
                Request::DockFront(panel) => self.inspector_tab = panel,
                Request::Paste { pane, text, shell_lines } => self.paste_guarded(pane, text, shell_lines),
                Request::Copy(text) => {
                    if self.copy_guarded(text) {
                        self.toast(t("reader.copied"));
                    }
                }
                Request::AnswerApproval { index, decision } => self.answer_approval(index, &decision),
                Request::Submit { pane, text } => {
                    let now = Instant::now();
                    if text.is_empty() {
                        self.orch.outbox.enter_at(pane, now);
                    } else {
                        self.orch.outbox.paste_at(pane, text, now);
                    }
                    self.tick_outbox();
                }
                Request::PasteRaw { pane, text } => {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.paste(&text);
                    }
                }
                Request::Write { pane, bytes } => {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.write(bytes);
                    }
                }
                Request::Split => self.split(Dir::Row),
                Request::NewTab { cwd, command } => {
                    let cwd = cwd.or_else(|| self.focused_cwd());
                    self.new_tab_in(cwd, command.as_deref(), None);
                }
                Request::SweepAttempts(repo) => self.ask_sweep(Some(&repo)),
                Request::RefreshGit => self.git.kick(),
                Request::SendPrompt { pane, text } => self.send_prompt_guarded(pane, &text),
                Request::NewTask { pane, title, prompt } => self.remote_new_task(pane, title, prompt),
                Request::ReloadReview(pane) => {
                    if let Some(r) = self.review.as_mut().filter(|r| r.pane == pane) {
                        match r.reload() {
                            Ok(()) if r.files.is_empty() => self.review = None,
                            Ok(()) => {}
                            Err(e) => self.toast(tf("review.error", &[("e", &e)])),
                        }
                    }
                }
            }
        }
        out
    }

    /// The same read-only view of the panes the features get.
    pub(super) fn panes_view(&self) -> Panes<'_> {
        Panes { tabs: &self.tabs, panes: &self.panes, procs: &self.procs, git: &self.git }
    }

    pub(super) fn features_tick(&mut self) {
        self.with_features(|fs, cx| fs.tick(cx));
    }

    pub(super) fn features_overlay(&mut self, ui: &mut egui::Ui) {
        self.with_features(|fs, cx| fs.all().into_iter().for_each(|f| f.overlay(ui, cx)));
    }

    pub(super) fn features_keys(&mut self) -> Keys {
        self.features.all().iter().map(|f| f.keys()).max().unwrap_or_default()
    }

    pub(super) fn features_shutdown(&mut self) {
        self.features.all().into_iter().for_each(|f| f.shutdown());
    }
}
