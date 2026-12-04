//! Eventos del bridge de Claude, cuotas, aprobaciones y sesiones en segundo plano.

use super::*;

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
            self.flight_event(&ev);
            let (pane, at) = (ev.pane, ev.at);
            self.handle_bridge(ev, window_focused);
            self.flight_sample(pane, at);
        }
        // Los pedidos que Claude ya dejó de esperar se quitan (Claude muestra su propio prompt).
        // Los de agy siguen hasta que agy avise otro estado.
        self.approvals.retain(|a| {
            (a.reply.is_none() || a.at.elapsed() < crate::bridge::PERMISSION_WAIT) && self.panes.contains_key(&a.pane)
        });
    }

    pub(super) fn handle_bridge(&mut self, ev: crate::bridge::BridgeEvent, window_focused: bool) {
        self.plugins.on_event(&ev.event, &ev.payload);
        let pay = &ev.payload;
        if ev.event == "SessionStart" {
            self.images_session(ev.pane, pay["session_id"].as_str(), pay["source"].as_str());
        } else if ev.event == "UserPromptSubmit" {
            self.images_submitted(ev.pane);
        }
        let name = if self.panes.contains_key(&ev.pane) { self.display_name(ev.pane) } else { String::new() };
        let Some(p) = self.panes.get_mut(&ev.pane) else {
            if let Some(r) = ev.reply {
                let _ = r.send(String::new());
            }
            return;
        };
        let stopped = ev.event == "Stop";
        let stop_cwd = pay["cwd"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from);
        let h = p.hook.get_or_insert_with(Default::default);
        if let Some(tp) = pay["transcript_path"].as_str().filter(|s| !s.is_empty()) {
            let tp_path = PathBuf::from(tp);
            if p.claude_dir.is_none()
                && let Some(dir) = crate::sessions::claude_dir_from_transcript(&tp_path)
            {
                p.claude_dir = Some(dir);
            }
            h.transcript = Some(tp_path);
        }
        // Cualquier evento de Claude trae el `session_id` vigente (también tras `/resume` o `/clear`):
        // mantenerlo al día en el panel y en `procs` evita guardar una conversación vieja al cerrar.
        if ev.event != "AgentUsage"
            && let Some(sid) = pay["session_id"].as_str().filter(|s| !s.is_empty())
        {
            p.session_id = Some(sid.to_string());
            if let Some(c) = self.procs.get_mut(&ev.pane).and_then(|pr| pr.claude.as_mut()) {
                c.session_id = Some(sid.to_string());
            }
        }
        match ev.event.as_str() {
            "SessionStart" => {
                h.working = false;
                // La base de la revisión: el commit que había cuando arrancó (no cambia al retomar).
                // Two `git` calls per session run off the UI thread: restoring 20+ sessions used to
                // freeze the window (see `poll_review_bases`).
                if h.base.is_none()
                    && let Some(cwd) = pay["cwd"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from)
                    && !self.review_bases.iter().any(|(id, _)| *id == ev.pane)
                {
                    let job = Job::spawn("nictalope-review-base", &self.ctx, move || {
                        let root = crate::review::repo_root(&cwd)?;
                        let sha = crate::review::head(&root);
                        Some((root, sha))
                    });
                    self.review_bases.push((ev.pane, job));
                }
            }
            "UserPromptSubmit" => {
                h.working = true;
                h.needs_permission = false;
            }
            "Stop" => {
                h.working = false;
                h.needs_permission = false;
                h.subagents.clear();
                h.last_message = pay["last_assistant_message"].as_str().map(str::to_string);
            }
            "Notification" => match pay["notification_type"].as_str() {
                Some("permission_prompt") => h.needs_permission = true,
                Some("idle_prompt") | Some("agent_completed") => h.working = false,
                _ => {}
            },
            "SubagentStart" => h.subagents.push(pay["agent_type"].as_str().unwrap_or("subagente").to_string()),
            "SubagentStop" => {
                let kind = pay["agent_type"].as_str().unwrap_or("");
                if let Some(i) =
                    h.subagents.iter().position(|a| a == kind).or(if h.subagents.is_empty() { None } else { Some(0) })
                {
                    h.subagents.remove(i);
                }
            }
            "TaskCreated" => {
                let id = pay["task_id"].as_str().unwrap_or("").to_string();
                let subject = pay["task_subject"].as_str().unwrap_or("").to_string();
                h.tasks.retain(|(t, _, _)| *t != id);
                h.tasks.push((id, subject, false));
            }
            "TaskCompleted" => {
                let id = pay["task_id"].as_str().unwrap_or("");
                if let Some(t) = h.tasks.iter_mut().find(|(t, _, _)| t == id) {
                    t.2 = true;
                }
            }
            "PreCompact" => h.compacting = true,
            "PostCompact" => h.compacting = false,
            "PostToolUse" => {
                let file =
                    pay["tool_input"]["file_path"].as_str().or(pay["tool_input"]["notebook_path"].as_str()).map(str::to_string);
                if let Some(f) = file {
                    if !h.files.contains(&f) {
                        h.files.push(f.clone());
                        if h.files.len() > 300 {
                            h.files.remove(0);
                        }
                    }
                    // Choque: otro agente ya editó ese mismo archivo en esta ejecución.
                    let me = ev.pane;
                    let other = self
                        .panes
                        .iter()
                        .find(|(id, o)| **id != me && o.hook.as_ref().is_some_and(|oh| oh.files.contains(&f)))
                        .map(|(id, _)| *id);
                    if let Some(o) = other {
                        let other_name = self.display_name(o);
                        let short =
                            std::path::Path::new(&f).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or(f.clone());
                        self.toast(tf("clash.toast", &[("a", &name), ("b", &other_name), ("file", &short)]));
                    }
                }
            }
            "PermissionRequest" => {
                h.needs_permission = true;
                let tool = pay["tool_name"].as_str().unwrap_or("?").to_string();
                let input = &pay["tool_input"];
                let summary = input["command"]
                    .as_str()
                    .or(input["file_path"].as_str())
                    .or(input["url"].as_str())
                    .or(input["pattern"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| input.to_string());
                // Rutas cortas: relativas a la carpeta del agente o con ~ (más fáciles de leer).
                let cwd = pay["cwd"].as_str().map(str::to_string);
                let summary = match &cwd {
                    Some(c) if summary.starts_with(&format!("{c}/")) => summary[c.len() + 1..].to_string(),
                    _ => short_path(std::path::Path::new(&summary)),
                };
                let approvals_on = self.cfg.integrations.claude.approvals;
                // Sin presupuesto, el pedido espera en la bandeja aunque la bandeja o el IDE lo soltarían.
                let held = self.budget_holds(ev.pane);
                match ev.reply {
                    Some(reply) if held || (approvals_on && !self.ide_takes_edit(ev.pane, &tool)) => {
                        if !window_focused {
                            let key = if held { "budget.held_notify" } else { "approvals.notify" };
                            let msg = tf(key, &[("agent", &name), ("tool", &tool)]);
                            platform::notify("nictalope", &msg);
                            if self.cfg.integrations.push.enabled {
                                platform::push(&self.cfg.integrations.push.url, "nictalope", &msg);
                            }
                        }
                        self.voice_on_approval(ev.pane, &name, &tool, &summary);
                        self.approvals.push(Approval {
                            pane: ev.pane,
                            tool,
                            summary: summary.chars().take(300).collect(),
                            suggestions: pay["permission_suggestions"].clone(),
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
            "StatusLine" => {
                let q = &mut h.quota;
                q.model = pay["model"]["display_name"].as_str().map(str::to_string);
                q.cost_usd = pay["cost"]["total_cost_usd"].as_f64();
                let cost = q.cost_usd;
                q.context_pct = pay["context_window"]["used_percentage"].as_f64();
                let window = |w: &str| -> Option<(f64, i64)> {
                    let r = &pay["rate_limits"][w];
                    Some((r["used_percentage"].as_f64()?, r["resets_at"].as_i64().unwrap_or(0)))
                };
                q.five_hour = window("five_hour");
                q.seven_day = window("seven_day");
                let (five, seven) = (q.five_hour, q.seven_day);
                self.warn_rate_limits(window_focused, five, seven);
                self.budget_observe(ev.pane, pay["session_id"].as_str(), cost, window_focused);
            }
            "AgentUsage" => {
                let sid = pay["session_id"].as_str();
                if h.usage.ensure_session(sid) {
                    h.quota = crate::pane::Quota::default();
                    if let Some(s) = sid {
                        p.session_id = Some(s.to_string());
                    }
                }
                let parse_tok = |v: &serde_json::Value| crate::metrics::Tokens {
                    input: v["input"].as_u64().unwrap_or(0),
                    cache_read: v["cache_read"].as_u64().unwrap_or(0),
                    cache_write: v["cache_write"].as_u64().unwrap_or(0),
                    cache_write_1h: 0,
                    output: v["output"].as_u64().unwrap_or(0),
                    messages: 1,
                };
                match pay["mode"].as_str() {
                    Some("delta") => {
                        let key = pay["key"].as_str().unwrap_or("");
                        if key.is_empty() || (h.usage.seen.len() < 4096 && h.usage.seen.insert(key.to_string())) {
                            h.usage.deltas.add(&parse_tok(&pay["tokens"]));
                        }
                    }
                    _ => {
                        if pay["tokens"].is_object() {
                            let snap = parse_tok(&pay["tokens"]);
                            if h.usage.seen.is_empty() && h.usage.base.total() == 0 {
                                h.usage.base = snap;
                            }
                            h.usage.snapshot = snap;
                        }
                    }
                }
                let q = &mut h.quota;
                if let Some(m) = pay["model"].as_str().filter(|m| !m.is_empty()) {
                    q.model = Some(m.to_string());
                }
                let eff = h.usage.effective();
                if let Some(tot) =
                    pay["total_tokens"].as_u64().map(|t| t.max(eff.total())).or_else(|| (eff.total() > 0).then_some(eff.total()))
                {
                    q.total_tokens = Some(q.total_tokens.unwrap_or(0).max(tot));
                }
                if let Some(ctx) = pay["context_tokens"].as_u64() {
                    q.context_tokens = Some(ctx);
                    if let Some(win) = pay["context_window"].as_u64().filter(|&w| w > 0) {
                        q.context_pct = Some(ctx as f64 / win as f64 * 100.0);
                    }
                }
                if let Some(c) = pay["cost_usd"].as_f64() {
                    q.cost_usd = Some(c);
                } else if eff.total() > 0
                    && let Some(price) = q.model.as_deref().and_then(|m| crate::metrics::price_for(m, &self.cfg.metrics.prices))
                {
                    q.cost_usd = Some(eff.cost(&price));
                }
                let window = |w: &str| -> Option<(f64, i64)> {
                    Some((pay[w]["used_percentage"].as_f64()?, pay[w]["resets_at"].as_i64().unwrap_or(0)))
                };
                if let Some(w) = window("five_hour") {
                    q.five_hour = Some(w);
                }
                if let Some(w) = window("seven_day") {
                    q.seven_day = Some(w);
                }
                let (cost, five, seven) = (q.cost_usd, q.five_hour, q.seven_day);
                self.warn_rate_limits(window_focused, five, seven);
                self.budget_observe(ev.pane, sid, cost, window_focused);
            }
            _ => {}
        }
        // Empezó un turno: punto de control del árbol de trabajo (en un hilo).
        if ev.event == "UserPromptSubmit" {
            self.checkpoint_turn(ev.pane, &ev.payload);
        }
        // Cola «cuando termines, haz X»: sale lo siguiente.
        if stopped {
            if let Some(msg) = pay["last_assistant_message"].as_str().filter(|s| !s.trim().is_empty()) {
                self.voice_on_agent_reply(ev.pane, msg);
            }
            self.on_agent_stop(ev.pane);
            self.attempts_on_stop(ev.pane);
            self.verify_on_stop(ev.pane, stop_cwd);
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
                self.toast(msg.clone());
                if !window_focused {
                    platform::notify("nictalope", &msg);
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
            return;
        }
        let mut answer = None;
        let mut jump = None;
        let mut budget_act = None;
        self.kit().side_card(self.ui.working.gamma_multiply(0.7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                ui_kit::bold(format!("⚠ {}", tf("approvals.title", &[("n", &self.approvals.len().to_string())])), 12.0)
                    .color(self.ui.working),
            );
            for (i, a) in self.approvals.iter().enumerate() {
                ui.add_space(6.0);
                let who = self.panes.get(&a.pane).map(|_| self.display_name(a.pane)).unwrap_or_default();
                if ui
                    .add(
                        egui::Label::new(RichText::new(truncate(&who, 34)).size(10.5).color(self.ui.muted)).sense(Sense::click()),
                    )
                    .clicked()
                {
                    jump = Some(a.pane);
                }
                ui.label(
                    RichText::new(format!("{} · {}", a.tool, truncate(&a.summary, 70)))
                        .monospace()
                        .size(11.0)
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
                                egui::Button::new(RichText::new(t("approvals.allow")).size(11.0))
                                    .fill(lift(self.ui.surface, 0.06)),
                            )
                            .clicked()
                        {
                            answer = Some((i, "allow"));
                        }
                        if ui.add(egui::Button::new(RichText::new(t("approvals.session")).size(11.0)).frame(false)).clicked() {
                            answer = Some((i, "session"));
                        }
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new(t("approvals.deny")).size(11.0).color(self.kit().danger))
                                .frame(false),
                        )
                        .clicked()
                    {
                        answer = Some((i, "deny"));
                    }
                });
            }
        });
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
        ui.label(RichText::new(t("bg.title")).size(11.0).color(self.ui.muted));
        let mut open = None;
        for s in &list {
            ui.horizontal(|ui| {
                let color = match s.state.as_str() {
                    "working" => self.ui.working,
                    "blocked" => self.kit().warn,
                    "done" => self.ui.done,
                    _ => self.ui.muted,
                };
                ui.label(RichText::new("●").size(10.0).color(color));
                ui.label(
                    RichText::new(truncate(if s.name.is_empty() { &s.id } else { &s.name }, 22)).size(11.5).color(self.ui.text),
                )
                .on_hover_text(format!("{} · {}", s.state, s.cwd));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(t("bg.attach")).size(10.5)).frame(false)).clicked() {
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
