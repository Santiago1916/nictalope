//! Eventos del bridge de Claude, cuotas, aprobaciones y sesiones en segundo plano.

use super::*;
use crate::notice::Kind as Notice;
use std::path::Path;

use crate::bridge::{BridgeEvent, Effect, Hook, HookEvent};

impl App {
    pub(super) fn drain_bridge(&mut self, window_focused: bool) {
        self.poll_review_bases();
        let Some(rx) = &self.bridge_rx else { return };
        let events: Vec<_> = rx.try_iter().collect();
        if !events.is_empty() {
            // Hooks change the card's status, tasks, subagents and permission prompt.
            self.sidebar_dirty();
        }
        for ev in events {
            // Pedidos de `nictalope split|send|read-screen|notify|list` (ver api_view.rs).
            if ev.event == crate::api::EVENT {
                self.handle_api(ev);
                continue;
            }
            let hook = Hook::parse(&ev.event, &ev.payload);
            let (pane, at) = (ev.pane, ev.at);
            self.flight_event(pane, &hook, at);
            self.handle_hook(ev, &hook, window_focused);
            self.flight_sample(pane, at);
        }
        // Los pedidos que Claude ya dejó de esperar se quitan (Claude muestra su propio prompt).
        // Los de agy siguen hasta que agy avise otro estado.
        self.approvals.retain(|a| {
            (a.reply.is_none() || a.at.elapsed() < crate::bridge::PERMISSION_WAIT) && self.panes.contains_key(&a.pane)
        });
    }

    /// Handles one bridge event that has not been parsed yet (demos and tests build them by hand).
    pub(super) fn handle_bridge(&mut self, ev: BridgeEvent, window_focused: bool) {
        let hook = Hook::parse(&ev.event, &ev.payload);
        self.handle_hook(ev, &hook, window_focused);
    }

    /// One hook event: plugins, the pane's state machine (`HookState::apply`, which decides) and
    /// the effects it returns (run here, in order).
    fn handle_hook(&mut self, ev: BridgeEvent, hook: &Hook, window_focused: bool) {
        self.plugins.on_event(&ev.event, &ev.payload);
        match &hook.event {
            HookEvent::SessionStart { source } => self.images_session(ev.pane, hook.session_id.as_deref(), source.as_deref()),
            HookEvent::UserPromptSubmit => self.images_submitted(ev.pane),
            _ => {}
        }
        let pane = ev.pane;
        // The name as it was before this event (toasts and notifications use it).
        let name = if self.panes.contains_key(&pane) { self.display_name(pane) } else { String::new() };
        let Some(p) = self.panes.get_mut(&pane) else {
            if let Some(r) = ev.reply {
                let _ = r.send(String::new());
            }
            return;
        };
        if p.rec.active()
            && let Some(label) = rec_marker(hook, &ev.payload)
        {
            p.rec.mark(&label);
        }
        if let Some(tp) = &hook.transcript
            && p.claude_dir.is_none()
            && let Some(dir) = crate::sessions::claude_dir_from_transcript(tp)
        {
            p.claude_dir = Some(dir);
        }
        // Keep the current session id in the pane and in `procs`, so closing never saves an old one.
        if let Some(sid) = hook.live_session() {
            p.session_id = Some(sid.to_string());
            if let Some(c) = self.procs.get_mut(&pane).and_then(|pr| pr.claude.as_mut()) {
                c.session_id = Some(sid.to_string());
            }
        }
        let effects = p.hook.get_or_insert_with(Default::default).apply(hook, &self.cfg.metrics.prices);
        let mut reply = ev.reply;
        for effect in effects {
            match effect {
                Effect::CaptureReviewBase { cwd } => {
                    // Two `git` calls per session run off the UI thread: restoring 20+ sessions used
                    // to freeze the window (see `poll_review_bases`).
                    if !cwd.is_empty() && !self.review_bases.iter().any(|(id, _)| *id == pane) {
                        let cwd = PathBuf::from(cwd);
                        let job = Job::spawn("nictalope-review-base", &self.ctx, move || {
                            let root = crate::review::repo_root(&cwd)?;
                            let sha = crate::review::head(&root);
                            Some((root, sha))
                        });
                        self.review_bases.push((pane, job));
                    }
                }
                Effect::AdoptSession(sid) => {
                    if let Some(p) = self.panes.get_mut(&pane) {
                        p.session_id = Some(sid);
                    }
                }
                Effect::FileEdited(file) => {
                    if let Some(b) = &self.bridge {
                        b.claims.set_name(pane, &name);
                    }
                    self.warn_file_clash(pane, &name, &file);
                }
                Effect::PermissionRequested(req) => {
                    let summary = hook
                        .relative_to_cwd(&req.summary)
                        .map(str::to_string)
                        .unwrap_or_else(|| short_path(Path::new(&req.summary)));
                    self.request_permission(pane, &name, req, summary, reply.take(), window_focused);
                }
                Effect::QuotaObserved { session, cost, five_hour, seven_day } => {
                    self.warn_rate_limits(window_focused, five_hour, seven_day);
                    self.budget_observe(pane, session.as_deref(), cost, window_focused);
                }
                // A turn started: checkpoint of the worktree (in a thread).
                Effect::TurnStarted => self.checkpoint_turn(pane, &ev.payload),
                Effect::AgentReplied(msg) => self.voice_on_agent_reply(pane, &msg),
                // The "when you finish, do X" queue goes on, then attempts and verification.
                Effect::AgentStopped { cwd } => {
                    self.on_agent_stop(pane);
                    self.attempts_on_stop(pane);
                    self.verify_on_stop(pane, cwd);
                }
            }
        }
    }

    /// Clash: another agent already edited the same file in this run.
    fn warn_file_clash(&mut self, me: PaneId, name: &str, file: &str) {
        let other = self
            .panes
            .iter()
            .find(|(id, o)| **id != me && o.hook.as_ref().is_some_and(|oh| oh.files.iter().any(|f| f == file)))
            .map(|(id, _)| *id);
        if let Some(o) = other {
            let other_name = self.display_name(o);
            let short = Path::new(file).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| file.to_string());
            self.toast(tf("clash.toast", &[("a", name), ("b", &other_name), ("file", &short)]));
        }
    }

    /// A permission request: to the approvals tray (with a notification if the window is not
    /// focused), or straight back to the agent so it shows its own prompt.
    fn request_permission(
        &mut self,
        pane: PaneId,
        name: &str,
        req: crate::bridge::Permission,
        summary: String,
        reply: Option<Sender<String>>,
        window_focused: bool,
    ) {
        let approvals_on = self.cfg.integrations.claude.approvals;
        // Out of budget, the request waits in the tray even if the tray or the IDE would let it go.
        let held = self.budget_holds(pane);
        match reply {
            Some(reply) if held || (approvals_on && !self.ide_takes_edit(pane, &req.tool)) => {
                if !window_focused {
                    let key = if held { "budget.held_notify" } else { "approvals.notify" };
                    let msg = tf(key, &[("agent", name), ("tool", &req.tool)]);
                    platform::notify(Notice::Approval, Some(pane), "nictalope", &msg);
                    if self.cfg.integrations.push.enabled {
                        platform::push(&self.cfg.integrations.push.url, "nictalope", &msg);
                    }
                }
                self.voice_on_approval(pane, name, &req.tool, &summary);
                self.approvals.push(Approval {
                    pane,
                    tool: req.tool,
                    summary: summary.chars().take(300).collect(),
                    suggestions: req.suggestions,
                    reply: Some(reply),
                    at: Instant::now(),
                });
            }
            Some(reply) => {
                let _ = reply.send(String::new());
            }
            None => {}
        }
    }

    pub(super) fn warn_rate_limits(&mut self, window_focused: bool, five: Option<(f64, i64)>, seven: Option<(f64, i64)>) {
        // Aviso una vez por ventana al pasar el 80 %.
        let now_s = crate::flight::now_ms() / 1000;
        self.quota_warned.retain(|&(_, r)| r == 0 || r >= now_s);
        for (key, label, value) in [("5h", "quota.window5", five), ("7d", "quota.window7", seven)] {
            if let Some((pct, reset)) = value
                && pct >= 80.0
                && !self.quota_warned.contains(&(key, reset))
            {
                self.quota_warned.push((key, reset));
                let msg = tf("quota.warn", &[("p", &format!("{pct:.0}")), ("w", t(label)), ("t", &until(reset))]);
                self.toast_kind(Notice::Info, msg.clone());
                if !window_focused {
                    platform::notify(Notice::Info, None, "nictalope", &msg);
                }
            }
        }
    }

    pub(super) fn answer_approval(&mut self, index: usize, decision: &str) {
        if index >= self.approvals.len() {
            return;
        }
        // Retenido por el presupuesto: solo se puede denegar (ninguna regla ni atajo lo aprueba).
        if decision != "deny" && self.budget_holds(self.approvals[index].pane) {
            self.toast(t("budget.locked"));
            return;
        }
        let a = self.approvals.remove(index);
        let Some(reply) = a.reply else {
            self.answer_agy(a.pane, &a.summary, decision);
            return;
        };
        let json = match decision {
            "allow" => crate::bridge::allow(),
            "session" => crate::bridge::allow_for_session(&a.suggestions),
            _ => crate::bridge::deny(t("approvals.denied_msg")),
        };
        let _ = reply.send(json);
        if let Some(h) = self.panes.get_mut(&a.pane).and_then(|p| p.hook.as_mut()) {
            h.needs_permission = false;
        }
    }

    /// Tarjeta «Te necesitan»: los pedidos de permiso de los agentes, para responder sin buscar la pestaña.
    pub(super) fn approvals_card(&mut self, ui: &mut egui::Ui) {
        if self.approvals.is_empty() {
            self.pet_watch.attention = None;
            return;
        }
        let mut answer = None;
        let mut jump = None;
        let mut budget_act = None;
        let card = self.kit().side_card(self.ui.working.gamma_multiply(0.7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                ui_kit::bold(
                    format!("⚠ {}", tf("approvals.title", &[("n", &self.approvals.len().to_string())])),
                    ui_kit::TEXT_BODY,
                )
                .color(self.ui.working),
            );
            for (i, a) in self.approvals.iter().enumerate() {
                ui.add_space(6.0);
                let who = self.panes.get(&a.pane).map(|_| self.display_name(a.pane)).unwrap_or_default();
                if ui
                    .add(
                        egui::Label::new(RichText::new(truncate(&who, 34)).size(ui_kit::TEXT_TINY).color(self.ui.muted))
                            .sense(Sense::click()),
                    )
                    .clicked()
                {
                    jump = Some(a.pane);
                }
                ui.label(
                    RichText::new(format!("{} · {}", a.tool, truncate(&a.summary, 70)))
                        .monospace()
                        .size(ui_kit::TEXT_SMALL)
                        .color(self.ui.text),
                );
                // Panel sin presupuesto: el permiso queda retenido (ver budget_view.rs).
                let held = self.budget_holds(a.pane);
                if held {
                    self.budget_tray_tag(ui, a.pane);
                }
                ui.horizontal(|ui| {
                    if held {
                        if let Some(b) = self.budget_tray_buttons(ui, a.pane) {
                            budget_act = Some(b);
                        }
                    } else {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t("approvals.allow")).size(ui_kit::TEXT_SMALL))
                                    .fill(lift(self.ui.surface, 0.06)),
                            )
                            .clicked()
                        {
                            answer = Some((i, "allow"));
                        }
                        if ui
                            .add(egui::Button::new(RichText::new(t("approvals.session")).size(ui_kit::TEXT_SMALL)).frame(false))
                            .clicked()
                        {
                            answer = Some((i, "session"));
                        }
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t("approvals.deny")).size(ui_kit::TEXT_SMALL).color(self.kit().danger),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        answer = Some((i, "deny"));
                    }
                });
            }
        });
        // La mascota mira hacia acá mientras alguien pide permiso.
        self.pet_watch.attention = Some(card.response.rect.center());
        ui.add_space(8.0);
        if let Some(b) = budget_act {
            self.budget_apply(b);
        }
        if let Some((i, d)) = answer {
            self.answer_approval(i, d);
        }
        if let Some(id) = jump {
            self.focus_pane(id);
        }
    }

    /// Sesiones en segundo plano de Claude, con un clic para abrirlas en una pestaña.
    pub(super) fn background_section(&mut self, ui: &mut egui::Ui) {
        let list = self.bg_sessions.lock().map(|l| l.clone()).unwrap_or_default();
        if list.is_empty() {
            return;
        }
        ui.label(RichText::new(t("bg.title")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        let mut open = None;
        for s in &list {
            ui.horizontal(|ui| {
                let color = match s.state.as_str() {
                    "working" => self.ui.working,
                    "blocked" => self.kit().warn,
                    "done" => self.ui.done,
                    _ => self.ui.muted,
                };
                ui.label(RichText::new("●").size(ui_kit::TEXT_TINY).color(color));
                ui.label(
                    RichText::new(truncate(if s.name.is_empty() { &s.id } else { &s.name }, 22))
                        .size(ui_kit::TEXT_SMALL)
                        .color(self.ui.text),
                )
                .on_hover_text(format!("{} · {}", s.state, s.cwd));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(t("bg.attach")).size(ui_kit::TEXT_TINY)).frame(false)).clicked() {
                        open = Some(s.clone());
                    }
                });
            });
        }
        ui.add_space(8.0);
        if let Some(s) = open {
            let cwd = Some(PathBuf::from(&s.cwd)).filter(|p| p.is_dir());
            self.new_tab_in(cwd, Some(&format!("claude attach {}", s.id)), None);
        }
    }

    /// The review bases found off the UI thread for a `SessionStart` (the first one wins).
    fn poll_review_bases(&mut self) {
        let panes = &mut self.panes;
        self.review_bases.retain(|(id, job)| match job.poll() {
            Poll::Running => true,
            Poll::Done(base) => {
                if let Some(h) = panes.get_mut(id).and_then(|p| p.hook.as_mut())
                    && h.base.is_none()
                {
                    h.base = base;
                }
                false
            }
            Poll::Lost => false,
        });
    }
}

/// The marker a recording gets for a hook event (a chapter in the player), if it is worth one.
fn rec_marker(hook: &Hook, payload: &serde_json::Value) -> Option<String> {
    use crate::record::marker_label;
    let with = |key: &'static str, what: &str| tf(key, &[("x", &marker_label(what, 60))]);
    Some(match &hook.event {
        HookEvent::SessionStart { source } => with("rec.mark.session", source.as_deref().unwrap_or("startup")),
        HookEvent::UserPromptSubmit => with("rec.mark.prompt", payload["prompt"].as_str().unwrap_or("")),
        HookEvent::PermissionRequest(req) => with("rec.mark.permission", &format!("{} {}", req.tool, req.summary)),
        HookEvent::SubagentStart { agent_type } => with("rec.mark.subagent", agent_type.as_deref().unwrap_or("?")),
        HookEvent::PreCompact => t("rec.mark.compact").to_string(),
        HookEvent::Stop { .. } => t("rec.mark.stop").to_string(),
        _ => return None,
    })
}
