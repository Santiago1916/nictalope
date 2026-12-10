//! "From the PR": the unresolved review threads, the comments and the failing checks (with the end
//! of their logs) of the pane's PR, to pick and send to its agent as one prompt. Logic in
//! `pr_feedback.rs`.

use super::feature::{Feature, Keys, Request, Services};
use super::*;
use crate::config::Profile;
use crate::job::Job;
use crate::pr_feedback::{self, Feedback, Item};

struct Dialog {
    pane: PaneId,
    fb: Feedback,
    on: Vec<bool>,
}

#[derive(Default)]
pub(super) struct PrFeedback {
    loading: Option<Job<(PaneId, Result<Feedback, String>)>>,
    dialog: Option<Dialog>,
}

impl PrFeedback {
    pub(super) fn open(&mut self, ctx: &egui::Context, pane: PaneId, root: PathBuf, branch: String, profile: Option<Profile>) {
        if self.loading.is_some() || self.dialog.is_some() {
            return;
        }
        self.loading = Some(Job::spawn("nictalope-pr-feedback", ctx, move || {
            let env: Vec<(String, String)> = profile.as_ref().map(crate::profiles::env).unwrap_or_default().into_iter().collect();
            (pane, pr_feedback::load(&root, &branch, &env))
        }));
    }

    /// Demo hook: the dialog with a sample PR (a thread, a comment and a failing check).
    pub(super) fn demo(&mut self, pane: PaneId) {
        let fb = Feedback {
            number: 42,
            url: "https://github.com/o/r/pull/42".into(),
            items: vec![
                Item::Thread {
                    path: "src/carrito.rs".into(),
                    line: Some(3),
                    outdated: false,
                    comments: vec![("ana".into(), "¿Y si la lista viene vacía? Falta el caso.".into())],
                },
                Item::Comment { author: "bob".into(), body: "¿Lo probaste en Windows?".into() },
                Item::Check {
                    name: "build (linux)".into(),
                    link: "https://github.com/o/r/actions/runs/1/job/2".into(),
                    job: Some(2),
                    log: Some(
                        "running 12 tests\ntest carrito::vacio ... FAILED\nerror: test failed, to rerun pass `--bin tienda`"
                            .into(),
                    ),
                },
            ],
            threads_error: None,
        };
        let on = fb.items.iter().map(|i| !matches!(i, Item::Comment { .. })).collect();
        self.dialog = Some(Dialog { pane, fb, on });
    }

    pub(super) fn loading(&self) -> bool {
        self.loading.is_some()
    }
}

impl Feature for PrFeedback {
    fn tick(&mut self, cx: &mut Services) {
        let Some((pane, r)) = crate::job::take(&mut self.loading) else { return };
        match r {
            Err(e) => cx.toast(tf("prfb.error", &[("e", &e)])),
            // Nothing came, but the threads could not be read: say so instead of "nothing".
            Ok(Feedback { items, threads_error: Some(e), .. }) if items.is_empty() => {
                cx.toast(tf("prfb.threads_failed", &[("e", &e)]))
            }
            Ok(fb) if fb.items.is_empty() => cx.toast(tf("prfb.nothing", &[("n", &fb.number.to_string())])),
            Ok(fb) => {
                // Failing checks and unresolved threads start ticked; plain comments, not.
                let on = fb.items.iter().map(|i| !matches!(i, Item::Comment { .. })).collect();
                self.dialog = Some(Dialog { pane, fb, on });
            }
        }
    }

    fn overlay(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        let Some(d) = self.dialog.as_mut() else { return };
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            self.dialog = None;
            return;
        }
        let kit = cx.kit();
        let (text_c, muted) = (cx.look.text, cx.look.muted);
        let mut send = false;
        let mut close = false;
        egui::Modal::new(Id::unique("pr-feedback")).frame(kit.modal_frame(false)).show(ui.ctx(), |ui| {
            ui.set_width(680.0);
            ui.horizontal(|ui| {
                ui.label(ui_kit::bold(tf("prfb.title", &[("n", &d.fb.number.to_string())]), ui_kit::TEXT_HEADING).color(text_c));
                if ui.add(kit.link_button(t("ship.pr_view"))).clicked() {
                    platform::open(&d.fb.url);
                }
            });
            kit.hint(ui, t("prfb.body"));
            if let Some(e) = &d.fb.threads_error {
                kit.error(ui, tf("prfb.threads_failed", &[("e", e)]));
            }
            ui.add_space(ui_kit::SPACE_S);
            egui::ScrollArea::vertical().id_salt("prfb-items").max_height(380.0).show(ui, |ui| {
                for (item, on) in d.fb.items.iter().zip(d.on.iter_mut()) {
                    let (head, body) = match item {
                        Item::Thread { path, line, outdated, comments } => {
                            let mut h = match line {
                                Some(l) => format!("✎ {path}:{l}"),
                                None => format!("✎ {path}"),
                            };
                            if *outdated {
                                h.push_str(&format!("  ·  {}", t("prfb.outdated")));
                            }
                            let b = comments.iter().map(|(w, b)| format!("@{w}: {b}")).collect::<Vec<_>>().join("\n");
                            (h, b)
                        }
                        Item::Comment { author, body } => (format!("💬 @{author}"), body.clone()),
                        Item::Check { name, log, .. } => {
                            let b = match log {
                                Some(l) => {
                                    l.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
                                }
                                None => t("prfb.no_log").to_string(),
                            };
                            (format!("✗ {}", tf("prfb.check", &[("name", name)])), b)
                        }
                    };
                    ui.checkbox(on, ui_kit::bold(head, ui_kit::TEXT_BODY).color(text_c));
                    let shown = crate::secrets_guard::redact(&truncate(&body, 600));
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        let mono = matches!(item, Item::Check { .. });
                        let mut rt = RichText::new(shown).size(ui_kit::TEXT_SMALL).color(muted);
                        if mono {
                            rt = rt.monospace();
                        }
                        ui.add(egui::Label::new(rt).wrap());
                    });
                    ui.add_space(ui_kit::SPACE_S);
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let n = d.on.iter().filter(|x| **x).count();
                if ui.add_enabled(n > 0, kit.primary_button(tf("prfb.send", &[("n", &n.to_string())]))).clicked() {
                    send = true;
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    close = true;
                }
            });
        });
        if send {
            let chosen: Vec<&Item> = d.fb.items.iter().zip(&d.on).filter(|(_, on)| **on).map(|(i, _)| i).collect();
            let text = pr_feedback::prompt(&d.fb, &chosen, t("prfb.intro"));
            cx.request(Request::SendPrompt { pane: d.pane, text });
            close = true;
        }
        if close {
            self.dialog = None;
        }
    }

    fn keys(&self) -> Keys {
        if self.dialog.is_some() { Keys::Shortcuts } else { Keys::Pass }
    }
}

impl App {
    /// Reads the PR of the pane's branch and opens "From the PR".
    pub(super) fn open_pr_feedback(&mut self, id: PaneId) {
        if self.features.prfb.loading() {
            return;
        }
        let Some(root) = self.procs.get(&id).and_then(|x| x.cwd.as_deref()).and_then(crate::review::repo_root) else {
            self.toast(t("review.no_repo"));
            return;
        };
        let pr = self.git_of(id).and_then(|g| g.pr.clone());
        let branch = pr.map(|p| p.head).or_else(|| crate::attempts::current_branch(&root));
        let Some(branch) = branch else {
            self.toast(t("prfb.no_branch"));
            return;
        };
        let profile = self
            .panes
            .get(&id)
            .and_then(|p| p.profile.as_deref())
            .and_then(|name| crate::profiles::by_name(&self.cfg, name))
            .cloned();
        self.toast(t("prfb.loading"));
        let ctx = self.ctx.clone();
        self.features.prfb.open(&ctx, id, root, branch, profile);
    }

    /// Sends a prompt to the agent of `pane` through the secrets guard (pasted, Enter after).
    pub(super) fn send_prompt_guarded(&mut self, pane: PaneId, text: &str) {
        if self.hold_send(vec![pane], text, None) {
            return;
        }
        if let Some(p) = self.panes.get_mut(&pane) {
            p.paste(text);
            self.orch.outbox.enter_at(pane, Instant::now() + crate::orchestrate::ENTER_DELAY);
            let name = self.display_name(pane);
            self.toast(tf("review.sent", &[("agent", &name)]));
            self.focus_pane(pane);
        }
    }
}
