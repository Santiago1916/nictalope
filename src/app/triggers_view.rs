//! Triggers in the window: the issue poll, the local webhook, the "a task's CI went red" watch,
//! and the sidebar card where each proposal waits for the person. Logic in `triggers.rs`.

use std::collections::HashSet;

use super::tasks_view::Prefill;
use super::*;
use crate::job::Job;
use crate::tasks::IssueRow;
use crate::triggers::{self, Proposal, Store, Webhook};

type Polled = Vec<(PathBuf, Result<Vec<IssueRow>, String>)>;
/// A repo to poll: folder, label and the environment of its profile.
type Watch = (PathBuf, String, Vec<(String, String)>);
/// How long to wait before trying to start a webhook that failed again.
const WEBHOOK_RETRY: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct TriggersSide {
    store: Option<Store>,
    webhook: Option<Webhook>,
    /// (port, `webhook_token` as written) the webhook is for; a change restarts it. Compared raw,
    /// so a `secret:` token is read from the vault once per config change, not every frame.
    webhook_with: Option<(u16, String)>,
    /// The token `webhook_with` resolves to.
    webhook_token: String,
    /// When to try starting the webhook again after it failed (the port may be busy for a moment).
    webhook_retry: Option<Instant>,
    /// Webhook error already shown (once per config).
    webhook_error: bool,
    poll: Option<Job<Polled>>,
    last_poll: Option<Instant>,
    /// (task, PR) whose red CI was already proposed while it stays red.
    ci_seen: HashSet<(u64, u64)>,
    /// Red CI proposals (not saved: they are about the state right now): task, pane, PR, title.
    ci: Vec<(u64, PaneId, u64, String)>,
}

impl App {
    pub(super) fn tick_triggers(&mut self) {
        for id in std::mem::take(&mut self.tasks.created_proposals) {
            self.drop_proposal(id);
        }
        let cfg = self.cfg.triggers.clone();
        if !cfg.enabled {
            self.triggers.webhook = None;
            self.triggers.webhook_with = None;
            self.triggers.webhook_retry = None;
            self.triggers.ci.clear();
            return;
        }
        let path = triggers::store_path();
        let store = self.triggers.store.get_or_insert_with(|| Store::load_from(&path));
        let before = store.pending.len();
        let mut changed = false;

        // The local webhook: started (or restarted) to match the config, and retried while it fails.
        let want = (cfg.webhook_port > 0).then(|| (cfg.webhook_port, cfg.webhook_token.clone()));
        if want != self.triggers.webhook_with {
            // Dropping the old one waits for its thread, so the port is free for the new one.
            self.triggers.webhook = None;
            self.triggers.webhook_with = want.clone();
            self.triggers.webhook_token = if want.is_some() { triggers::token(&cfg) } else { String::new() };
            self.triggers.webhook_retry = None;
            self.triggers.webhook_error = false;
        }
        let due = self.triggers.webhook_retry.is_none_or(|t| Instant::now() >= t);
        if let Some((port, _)) = want
            && self.triggers.webhook.is_none()
            && due
        {
            let wake = self.wake.clone();
            match Webhook::start(port, self.triggers.webhook_token.clone(), move || wake()) {
                Ok(w) => {
                    self.triggers.webhook = Some(w);
                    self.triggers.webhook_retry = None;
                }
                Err(e) => {
                    self.triggers.webhook_retry = Some(Instant::now() + WEBHOOK_RETRY);
                    self.ctx.request_repaint_after(WEBHOOK_RETRY);
                    if !std::mem::replace(&mut self.triggers.webhook_error, true) {
                        self.toast(tf("triggers.webhook_error", &[("e", &e)]));
                    }
                }
            }
        }
        let hooks: Vec<triggers::Hook> = self.triggers.webhook.as_ref().map(|w| w.rx.try_iter().collect()).unwrap_or_default();
        let task_repos = if hooks.is_empty() { Vec::new() } else { self.tasks_repos() };
        let store = self.triggers.store.as_mut().expect("loaded above");
        for h in hooks {
            let repo = h.repo.as_deref().and_then(|r| known_repo(&self.cfg, &task_repos, r));
            changed |=
                store.push(Proposal { id: 0, title: h.title, prompt: h.body, repo, source: "webhook".into(), issue: None });
        }

        // Labelled issues, every `poll_mins`.
        if let Some(polled) = crate::job::take(&mut self.triggers.poll) {
            for (repo, r) in polled {
                match r {
                    Ok(list) => {
                        for i in store.fresh_issues(&repo, list) {
                            let prompt = format!("Issue #{}: {}\n{}\n", i.number, i.title, i.url);
                            store.push(Proposal {
                                id: 0,
                                title: format!("#{} {}", i.number, i.title),
                                prompt,
                                repo: Some(repo.clone()),
                                source: "issue".into(),
                                issue: Some((i.number, i.url.clone())),
                            });
                        }
                        changed = true; // `seen` moved
                    }
                    Err(e) => eprintln!("triggers: {}: {e}", repo.display()),
                }
            }
        }
        let due = self.triggers.last_poll.is_none_or(|t| t.elapsed() >= Duration::from_secs(cfg.poll_mins.max(1) * 60));
        if due && self.triggers.poll.is_none() && !cfg.issues.is_empty() {
            self.triggers.last_poll = Some(Instant::now());
            let watches: Vec<Watch> = cfg
                .issues
                .iter()
                .filter(|w| !w.repo.trim().is_empty() && !w.label.trim().is_empty())
                .map(|w| {
                    let repo = crate::profiles::expand(w.repo.trim());
                    let env = crate::profiles::for_cwd(&self.cfg, Some(&repo))
                        .map(crate::profiles::env)
                        .unwrap_or_default()
                        .into_iter()
                        .collect();
                    (repo, w.label.trim().to_string(), env)
                })
                .collect();
            self.triggers.poll = Some(Job::spawn("nictalope-triggers", &self.ctx, move || {
                watches
                    .into_iter()
                    .map(|(repo, label, env)| {
                        let r = triggers::poll_issues(&repo, &label, &env);
                        (repo, r)
                    })
                    .collect()
            }));
        }

        // A task's PR whose CI went red.
        if cfg.ci_failed {
            let mut red = Vec::new();
            for t in self.tasks_snapshot() {
                let Some(pane) = t.1 else { continue };
                // The watcher's data as is, not what the sidebar's `[sidebar.git]` filter shows.
                if let Some(pr) = self.git_raw(pane).and_then(|g| g.pr.clone()) {
                    let key = (t.0, pr.number);
                    if pr.checks == crate::git_info::Checks::Fail {
                        red.push(key);
                        if self.triggers.ci_seen.insert(key) {
                            self.triggers.ci.push((t.0, pane, pr.number, t.2.clone()));
                        }
                    }
                }
            }
            self.triggers.ci_seen.retain(|k| red.contains(k));
            self.triggers.ci.retain(|(task, _, pr, _)| red.contains(&(*task, *pr)));
        }

        let store = self.triggers.store.as_mut().expect("loaded above");
        let arrived = store.pending.len().saturating_sub(before);
        if changed {
            store.save_to(&path);
        }
        if arrived > 0 {
            self.toast(tf("triggers.arrived", &[("n", &arrived.to_string())]));
        }
    }

    /// The repos tasks live in (to resolve a webhook's `repo` by folder name).
    fn tasks_repos(&self) -> Vec<PathBuf> {
        self.tasks_snapshot().into_iter().map(|t| t.3).collect()
    }

    /// The sidebar card: what arrived, each with its action and "Dismiss".
    pub(super) fn triggers_card(&mut self, ui: &mut egui::Ui) {
        if !self.cfg.triggers.enabled {
            return;
        }
        let pending = self.triggers.store.as_ref().map(|s| s.pending.clone()).unwrap_or_default();
        if pending.is_empty() && self.triggers.ci.is_empty() {
            return;
        }
        enum Act {
            Create(Proposal),
            Dismiss(u64),
            Checks(PaneId),
            DismissCi(u64, u64),
        }
        let mut act = None;
        ui.label(RichText::new(t("triggers.section")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        let stroke = self.ui.waiting.gamma_multiply(0.6);
        for (task, pane, pr, title) in self.triggers.ci.clone() {
            self.kit().side_card(stroke).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(ui_kit::bold(tf("triggers.ci_title", &[("n", &pr.to_string())]), 11.5).color(self.kit().danger));
                ui.label(RichText::new(truncate(&title, 40)).size(ui_kit::TEXT_TINY).color(self.ui.muted));
                ui.horizontal(|ui| {
                    if ui.add(self.kit().small_button(t("triggers.send_checks"))).clicked() {
                        act = Some(Act::Checks(pane));
                    }
                    if ui.add(self.kit().link_button(t("triggers.dismiss"))).clicked() {
                        act = Some(Act::DismissCi(task, pr));
                    }
                });
            });
            ui.add_space(6.0);
        }
        for p in pending {
            self.kit().side_card(stroke).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let src = if p.source == "issue" { t("triggers.from_issue") } else { t("triggers.from_webhook") };
                ui.label(ui_kit::bold(truncate(&p.title, 36), 11.5).color(self.ui.text)).on_hover_text(&p.prompt);
                let repo =
                    p.repo.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.label(RichText::new(format!("{src}  {repo}")).size(ui_kit::TEXT_TINY).color(self.ui.muted));
                ui.horizontal(|ui| {
                    if ui.add(self.kit().small_button(t("triggers.create"))).clicked() {
                        act = Some(Act::Create(p.clone()));
                    }
                    if ui.add(self.kit().link_button(t("triggers.dismiss"))).clicked() {
                        act = Some(Act::Dismiss(p.id));
                    }
                });
            });
            ui.add_space(6.0);
        }
        match act {
            Some(Act::Create(p)) => {
                let cwd = p.repo.clone().or_else(|| self.focused_cwd());
                let issue =
                    p.issue.as_ref().map(|(n, url)| (*n, p.title.trim_start_matches(&format!("#{n} ")).to_string(), url.clone()));
                // The proposal stays until its task exists (a cancelled dialog keeps it).
                let prefill = Prefill { title: p.title.clone(), prompt: p.prompt.clone(), issue, proposal: Some(p.id) };
                self.open_new_task_with(cwd, Some(prefill));
            }
            Some(Act::Dismiss(id)) => self.drop_proposal(id),
            Some(Act::Checks(pane)) => {
                self.focus_pane(pane);
                self.open_pr_feedback(pane);
            }
            Some(Act::DismissCi(task, pr)) => self.triggers.ci.retain(|x| !(x.0 == task && x.2 == pr)),
            None => {}
        }
    }

    fn drop_proposal(&mut self, id: u64) {
        if let Some(s) = self.triggers.store.as_mut() {
            s.pending.retain(|p| p.id != id);
            s.save_to(&triggers::store_path());
        }
    }
}

/// A webhook's `repo` ("tienda", or a path) among the repos nictalope knows: the watched ones and
/// those with tasks. An unknown one is dropped (the proposal goes without a repo).
fn known_repo(cfg: &Config, task_repos: &[PathBuf], name: &str) -> Option<PathBuf> {
    let watched = cfg.triggers.issues.iter().map(|w| crate::profiles::expand(w.repo.trim()));
    watched
        .chain(task_repos.iter().cloned())
        .find(|r| r.to_string_lossy() == name || r.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
}
