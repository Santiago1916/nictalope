//! Orquestar varios agentes desde la interfaz: difusión a los paneles elegidos (⌘ + clic en el
//! sidebar), cola de prompts que sale con cada `Stop` del agente, y relevo de la última respuesta.

use super::*;
use crate::orchestrate::{self, Outbox, Picked, Queues, Step};
use crate::project::{ProjectLayout, Trust};

/// Estado de la orquestación (un solo campo en `App`).
#[derive(Default)]
pub(super) struct Orch {
    /// Pegados y Enter pendientes (uno o varios paneles a la vez).
    pub(super) outbox: Outbox,
    pub(super) queues: Queues,
    pub(super) picked: Picked,
    broadcast: Option<Broadcast>,
    /// Layout del proyecto esperando que confíes en él.
    pub(super) trust: Option<(ProjectLayout, Trust)>,
    /// Layout encontrado para la carpeta del panel enfocado (para la tarjeta del sidebar).
    pub(super) here: Option<super::project_view::LayoutHere>,
    /// Raíces cuyo aviso de layout cerraste en esta ejecución.
    pub(super) dismissed: Vec<PathBuf>,
    /// Último error de un `.nictalope.toml` (para quitarlo de la barra cuando se arregla).
    pub(super) layout_error: Option<String>,
    dev_step: usize,
}

struct Broadcast {
    text: String,
    confirming: bool,
    focus: bool,
}

/// Lo que se eligió en el menú contextual de una tarjeta (se aplica después de dibujar).
pub(super) enum OrchAct {
    Toggle(PaneId),
    Relay { from: PaneId, to: PaneId },
    Unqueue(PaneId, usize),
    ClearQueue(PaneId),
}

fn mod_key() -> &'static str {
    if IS_MAC { "⌘" } else { "Ctrl" }
}

impl App {
    /// Manda lo que venció del outbox: el pegado ahora y su Enter un rato después.
    pub(super) fn tick_outbox(&mut self) {
        let now = Instant::now();
        // Lo que trae un secreto (difusión, relevo, cola) se retiene con su Enter: un aviso por texto.
        let mut held: Vec<(String, Vec<PaneId>)> = Vec::new();
        for (id, step) in self.orch.outbox.due(now) {
            if let Some(text) = step.text() {
                // Lo de la cola, un relevo o la verificación solo va a un agente vivo: si salió y quedó
                // el shell, el pegado y su Enter se ejecutarían como comandos. Vuelve a la cola.
                if matches!(step, Step::Queued(_)) && !self.is_agent(id) {
                    self.orch.outbox.drop_latest_enter(id);
                    self.orch.queues.push_front(id, text.to_string());
                    self.toast(tf("queue.no_agent", &[("agent", &self.display_name(id))]));
                    continue;
                }
                // El freno se mira de nuevo al pegar: pudo quedar retenido desde que se agendó (el
                // statusLine que cruza el límite llegó en el medio). Lo que no se pegó vuelve a la cola.
                if self.budget_hold_queue(id) {
                    self.orch.outbox.drop_latest_enter(id);
                    match step {
                        Step::Queued(_) => self.orch.queues.push_front(id, text.to_string()),
                        _ => self.orch.queues.push(id, text.to_string()),
                    }
                    self.budget_queue_toast(id);
                    continue;
                }
            }
            if let Some(text) = step.text()
                && crate::secrets_guard::contains(text)
                && self.cfg.secrets.warn
            {
                self.orch.outbox.drop_latest_enter(id);
                match held.iter_mut().find(|(t, _)| t == text) {
                    Some((_, ids)) => ids.push(id),
                    None => held.push((text.to_string(), vec![id])),
                }
                continue;
            }
            if let Some(p) = self.panes.get_mut(&id) {
                match step {
                    Step::Paste(text) | Step::Queued(text) => p.paste(&text),
                    Step::Enter => p.write(vec![b'\r']),
                }
            }
        }
        for (text, ids) in held {
            if !self.hold_send(ids.clone(), &text, None) {
                // Ya se había confirmado: sale como siempre.
                let enter = now + orchestrate::ENTER_DELAY;
                for id in ids {
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.paste(&text);
                        self.orch.outbox.enter_at(id, enter);
                    }
                }
            }
        }
        if let Some(at) = self.orch.outbox.next_wake() {
            self.ctx.request_repaint_after(at.saturating_duration_since(now));
        }
    }

    /// El panel se cerró: su cola y sus envíos pendientes se olvidan.
    pub(super) fn orch_forget(&mut self, id: PaneId) {
        self.orch.queues.clear(id);
        self.orch.outbox.forget(id);
        self.orch.picked.retain(|p| p != id);
    }

    /// Con hooks se sabe cuándo termina el agente: entonces vale la pena encolar.
    pub(super) fn is_busy(&self, id: PaneId) -> bool {
        self.panes.get(&id).and_then(|p| p.hook.as_ref()).is_some_and(|h| h.working || h.needs_permission)
    }

    pub(super) fn enqueue(&mut self, id: PaneId, text: String) {
        self.orch.queues.push(id, text);
        let n = self.orch.queues.len(id).to_string();
        self.toast(tf("queue.added", &[("agent", &self.display_name(id)), ("n", &n)]));
    }

    /// «Encolar» del compositor: el prompt sale cuando el agente termine lo que está haciendo.
    pub(super) fn queue_composer(&mut self) {
        let Some(c) = self.composer.take() else { return };
        let text = c.text.trim_end().to_string();
        if text.trim().is_empty() {
            self.composer = Some(c);
            return;
        }
        self.prompt_history.push(&text);
        self.drafts.remove(&c.pane);
        self.enqueue(c.pane, text);
        self.focus_pane(c.pane);
    }

    /// Llegó el `Stop` del agente: sale lo siguiente de su cola.
    pub(super) fn on_agent_stop(&mut self, id: PaneId) {
        // Sin presupuesto, la cola espera a que lo subas o elijas «Seguir»; cerca del límite espera
        // el costo del turno antes de despachar (ver budget.rs y budget_view.rs).
        match self.budget_stop_gate(id) {
            crate::budget::Gate::Go => self.queue_dispatch(id),
            crate::budget::Gate::Hold => self.budget_queue_toast(id),
            crate::budget::Gate::Wait => {}
        }
    }

    /// Sale lo siguiente de la cola del panel (el freno ya decidió que puede).
    pub(super) fn queue_dispatch(&mut self, id: PaneId) {
        if self.queued(id) == 0 {
            return;
        }
        // Sin agente en el panel (salió y quedó el shell) la cola no sale: se ejecutaría como comandos.
        if !self.is_agent(id) {
            self.toast(tf("queue.no_agent", &[("agent", &self.display_name(id))]));
            return;
        }
        let Some(next) = self.orch.queues.pop(id) else { return };
        // `Queued`: al pegarse, el outbox vuelve a mirar el freno y que siga el agente.
        self.orch.outbox.paste_queued_at(id, next, Instant::now() + orchestrate::QUEUE_DELAY);
        let left = self.orch.queues.len(id).to_string();
        self.toast(tf("queue.sent", &[("agent", &self.display_name(id)), ("n", &left)]));
    }

    /// La última respuesta del agente: la que trajo el `Stop`, o la última del transcript.
    fn last_answer(&self, id: PaneId) -> Option<String> {
        let p = self.panes.get(&id)?;
        let hook = p.hook.as_ref();
        if let Some(m) = hook.and_then(|h| h.last_message.clone()).filter(|m| !m.trim().is_empty()) {
            return Some(m);
        }
        let cwd = self.procs.get(&id).and_then(|x| x.cwd.clone());
        let transcript = hook.and_then(|h| h.transcript.clone()).or_else(|| {
            p.session_id.as_deref().and_then(|sid| sessions::transcript_path(p.claude_dir.as_deref(), cwd.as_deref(), sid))
        });
        crate::reader::Reader::new(id, Some(transcript?), None).turns.last().map(|t| t.answer.clone())
    }

    fn is_agent(&self, id: PaneId) -> bool {
        self.procs.get(&id).and_then(|x| x.agent).is_some()
    }

    /// Relevo: la última respuesta de `from` va como prompt a `to` (a su cola, si está trabajando).
    pub(super) fn relay(&mut self, from: PaneId, to: PaneId) {
        let from_name = self.display_name(from);
        let Some(answer) = self.last_answer(from) else {
            self.toast(tf("relay.none", &[("agent", &from_name)]));
            return;
        };
        if !self.panes.contains_key(&to) {
            return;
        }
        let prompt = orchestrate::relay_prompt(&tf("relay.header", &[("agent", &from_name)]), &answer, t("relay.cut"));
        let to_name = self.display_name(to);
        // A un panel retenido por el presupuesto el relevo va a su cola, que espera.
        let held = self.budget_hold_queue(to);
        if self.is_busy(to) || held {
            self.orch.queues.push(to, prompt);
            self.toast(tf("relay.queued", &[("from", &from_name), ("to", &to_name)]));
        } else {
            self.orch.outbox.paste_queued_at(to, prompt, Instant::now());
            self.toast(tf("relay.sent", &[("from", &from_name), ("to", &to_name)]));
        }
    }

    pub(super) fn apply_orch(&mut self, act: OrchAct) {
        match act {
            OrchAct::Toggle(id) => self.orch.picked.toggle(id),
            OrchAct::Relay { from, to } => self.relay(from, to),
            OrchAct::Unqueue(id, i) => self.orch.queues.remove(id, i),
            OrchAct::ClearQueue(id) => self.orch.queues.clear(id),
        }
    }

    pub(super) fn is_picked(&self, id: PaneId) -> bool {
        self.orch.picked.contains(id)
    }

    pub(super) fn queued(&self, id: PaneId) -> usize {
        self.orch.queues.len(id)
    }

    /// Las opciones de orquestación del menú contextual de una tarjeta.
    pub(super) fn orch_menu(&self, ui: &mut egui::Ui, id: PaneId) -> Option<OrchAct> {
        let mut act = None;
        ui.separator();
        let pick = if self.is_picked(id) { t("menu.unpick").to_string() } else { tf("menu.pick", &[("key", mod_key())]) };
        if ui.button(pick).clicked() {
            act = Some(OrchAct::Toggle(id));
        }
        let items = self.orch.queues.items(id);
        if !items.is_empty() {
            ui.menu_button(tf("menu.queue", &[("n", &items.len().to_string())]), |ui| {
                ui.set_max_width(380.0);
                for (i, text) in items.iter().enumerate() {
                    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                    if ui.button(format!("✕  {}", truncate(first, 48))).on_hover_text(t("queue.remove")).clicked() {
                        act = Some(OrchAct::Unqueue(id, i));
                    }
                }
                ui.separator();
                if ui.button(t("queue.clear")).clicked() {
                    act = Some(OrchAct::ClearQueue(id));
                }
            });
        }
        let has_answer =
            self.is_agent(id) || self.panes.get(&id).and_then(|p| p.hook.as_ref()).is_some_and(|h| h.last_message.is_some());
        if has_answer {
            let targets: Vec<PaneId> = self
                .tabs
                .iter()
                .flat_map(|tab| leaves(&tab.root))
                .filter(|o| *o != id && self.panes.contains_key(o) && self.is_agent(*o))
                .collect();
            ui.menu_button(t("menu.relay"), |ui| {
                if targets.is_empty() {
                    ui.label(RichText::new(t("relay.no_targets")).size(ui_kit::TEXT_BODY).color(self.ui.muted));
                }
                for to in targets {
                    if ui.button(self.display_name(to)).clicked() {
                        act = Some(OrchAct::Relay { from: id, to });
                    }
                }
            });
        }
        if act.is_some() {
            ui.close();
        }
        act
    }

    /// Marca de «elegido» sobre la tarjeta del sidebar.
    pub(super) fn paint_picked(&self, painter: &egui::Painter, rect: Rect) {
        let r = CornerRadius::same(self.cfg.ui.corner_radius);
        painter.rect_stroke(rect.shrink(0.5), r, Stroke::new(1.2, self.ui.accent), egui::StrokeKind::Inside);
        let c = rect.left_top() + vec2(12.0, 29.0);
        painter.circle_filled(c, 5.5, self.ui.accent);
        painter.text(c, Align2::CENTER_CENTER, "✓", FontId::proportional(8.5), crate::ui_kit::ink_on(self.ui.accent));
    }

    /// Barra de los paneles elegidos, arriba de la lista del sidebar.
    pub(super) fn picked_bar(&mut self, ui: &mut egui::Ui) {
        self.orch.picked.retain(|id| self.panes.contains_key(&id));
        if self.orch.picked.is_empty() {
            return;
        }
        let n = self.orch.picked.ids().len();
        let (mut send, mut clear) = (false, false);
        self.kit().side_card(self.ui.accent.gamma_multiply(0.6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("✓ {}", tf("broadcast.picked", &[("n", &n.to_string())])))
                        .size(ui_kit::TEXT_SMALL)
                        .color(self.ui.accent),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new(t("broadcast.clear")).size(ui_kit::TEXT_SMALL).color(self.ui.muted))
                                .frame(false),
                        )
                        .clicked()
                    {
                        clear = true;
                    }
                });
            });
            ui.add_space(4.0);
            let btn = egui::Button::new(
                RichText::new(t("broadcast.send_btn")).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(self.ui.accent)),
            )
            .fill(self.ui.accent)
            .min_size(vec2(ui.available_width(), 22.0));
            if ui.add(btn).clicked() {
                send = true;
            }
        });
        ui.add_space(6.0);
        if clear {
            self.orch.picked.clear();
        }
        if send {
            self.open_broadcast(String::new());
        }
    }

    pub(super) fn open_broadcast(&mut self, text: String) {
        self.orch.picked.retain(|id| self.panes.contains_key(&id));
        if self.orch.picked.is_empty() {
            self.toast(tf("broadcast.pick_first", &[("key", mod_key())]));
            return;
        }
        self.orch.broadcast = Some(Broadcast { text, confirming: false, focus: true });
    }

    fn send_broadcast(&mut self, text: &str) {
        let now = Instant::now();
        let ids: Vec<PaneId> = self.orch.picked.ids().iter().copied().filter(|id| self.panes.contains_key(id)).collect();
        for id in &ids {
            // Un panel sin presupuesto no recibe la difusión: va a su cola.
            if !self.budget_gate_send(*id, text) {
                self.orch.outbox.paste_at(*id, text.to_string(), now);
            }
        }
        self.prompt_history.push(text);
        self.toast(tf("broadcast.sent", &[("n", &ids.len().to_string())]));
    }

    /// El cuadro para escribir lo que va a todos, y la confirmación con la lista de destinos.
    pub(super) fn broadcast_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut b) = self.orch.broadcast.take() else { return };
        let targets: Vec<(String, bool)> = self
            .orch
            .picked
            .ids()
            .iter()
            .filter(|id| self.panes.contains_key(id))
            .map(|id| (self.display_name(*id), self.is_agent(*id)))
            .collect();
        if targets.is_empty() {
            return;
        }
        let n = targets.len().to_string();
        let has = !b.text.trim().is_empty();
        // Teclas del diálogo (antes de que el teclado del terminal las vea).
        let (mut next, mut back, mut send, mut cancel) = (false, false, false, false);
        ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::COMMAND, Key::Enter) {
                if b.confirming { send = true } else { next = has }
            }
            if b.confirming {
                if i.consume_key(egui::Modifiers::NONE, Key::Enter) {
                    send = true;
                }
                if i.consume_key(egui::Modifiers::NONE, Key::Escape) {
                    back = true;
                }
                // En la confirmación no hay donde escribir: que nada se cuele al terminal de atrás.
                i.events.retain(|e| !matches!(e, egui::Event::Text(_) | egui::Event::Key { .. } | egui::Event::Paste(_)));
            }
        });
        let frame = self.modal_frame(false);
        let (text_c, muted, accent, surface) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface);
        let resp = egui::Modal::new(Id::unique("broadcast-dialog")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(480.0);
            if !b.confirming {
                ui.label(ui_kit::bold(tf("broadcast.title", &[("n", &n)]), ui_kit::TEXT_HEADING).color(text_c));
                ui.label(RichText::new(t("broadcast.hint")).size(ui_kit::TEXT_SMALL).color(muted));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for (name, _) in &targets {
                        ui.label(RichText::new(format!("✓ {}", truncate(name, 28))).size(ui_kit::TEXT_SMALL).color(accent));
                    }
                });
                ui.add_space(6.0);
                let r = ui.add(
                    egui::TextEdit::multiline(&mut b.text)
                        .id(Id::unique("broadcast-text"))
                        .hint_text("/compact")
                        .font(FontId::monospace(ui_kit::TEXT_BODY))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut b.focus) {
                    r.request_focus();
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let btn = egui::Button::new(RichText::new(format!("{}  ⌘⏎", t("broadcast.next"))).size(ui_kit::TEXT_BODY))
                        .fill(lift(surface, 0.05));
                    if ui.add_enabled(has, btn).clicked() {
                        next = true;
                    }
                    if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                        cancel = true;
                    }
                });
            } else {
                ui.label(ui_kit::bold(tf("broadcast.confirm_title", &[("n", &n)]), ui_kit::TEXT_HEADING).color(text_c));
                ui.add_space(6.0);
                egui::Frame::new().fill(self.theme.bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(
                    ui,
                    |ui| {
                        ui.set_width(ui.available_width());
                        let lines: Vec<&str> = b.text.trim_end().lines().collect();
                        for l in lines.iter().take(8) {
                            ui.label(RichText::new(*l).monospace().size(ui_kit::TEXT_SMALL).color(self.theme.fg));
                        }
                        if lines.len() > 8 {
                            ui.label(
                                RichText::new(tf("paste.more", &[("n", &(lines.len() - 8).to_string())]))
                                    .size(ui_kit::TEXT_SMALL)
                                    .color(muted),
                            );
                        }
                    },
                );
                ui.add_space(8.0);
                ui.label(RichText::new(t("broadcast.to")).size(ui_kit::TEXT_SMALL).color(muted));
                for (name, agent) in &targets {
                    let tag = if *agent { "✻" } else { "$" };
                    let kind = if *agent { String::new() } else { format!("  · {}", t("broadcast.shell")) };
                    ui.label(RichText::new(format!("{tag}  {}{kind}", truncate(name, 48))).size(ui_kit::TEXT_BODY).color(text_c));
                }
                if targets.iter().any(|(_, agent)| !agent) {
                    ui.add_space(4.0);
                    ui.label(RichText::new(t("broadcast.shell_warn")).size(ui_kit::TEXT_SMALL).color(self.ui.working));
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let btn = egui::Button::new(
                        RichText::new(tf("broadcast.ok", &[("n", &n)]))
                            .size(ui_kit::TEXT_BODY)
                            .color(crate::ui_kit::ink_on(accent)),
                    )
                    .fill(accent);
                    if ui.add(btn).clicked() {
                        send = true;
                    }
                    if ui.button(RichText::new(t("broadcast.back")).size(ui_kit::TEXT_BODY)).clicked() {
                        back = true;
                    }
                });
            }
        });
        if resp.should_close() && !b.confirming {
            cancel = true;
        }
        if cancel {
            self.focus_terminal();
            return;
        }
        if send && b.confirming {
            let text = b.text.trim_end().to_string();
            self.send_broadcast(&text);
            self.focus_terminal();
            return;
        }
        if next {
            b.confirming = true;
        }
        if back {
            b.confirming = false;
            b.focus = true;
        }
        self.orch.broadcast = Some(b);
    }

    fn focus_terminal(&self) {
        self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
    }

    /// NICTALOPE_DEMO_ORCH="paso|paso|…": un paso cada NICTALOPE_DEMO_ORCH_STEP_MS (1500) desde
    /// NICTALOPE_DEMO_ORCH_MS (3000). Pasos: `split` (shell a la derecha), `pickall`, `broadcast:texto`
    /// (abre el cuadro ya en la confirmación), `send` (confirma), `queue:texto` (al panel enfocado),
    /// `layout` (abre el layout del proyecto del panel enfocado), `trust` (confía y abre), `focus:N`,
    /// `relay:A:B` (la última respuesta del panel A va al B).
    pub(super) fn dev_orchestrate(&mut self, elapsed: Duration) {
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_ORCH") else { return };
        let ms = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (start, step) = (ms("NICTALOPE_DEMO_ORCH_MS", 3000), ms("NICTALOPE_DEMO_ORCH_STEP_MS", 1500));
        let steps: Vec<&str> = spec.split('|').collect();
        let i = self.orch.dev_step;
        if i >= steps.len() || elapsed < Duration::from_millis(start + step * i as u64) {
            return;
        }
        self.orch.dev_step += 1;
        let s = steps[i];
        eprintln!("demo orch: {s}");
        match s {
            "split" => self.split(Dir::Row),
            "pickall" => {
                for id in self.tabs.iter().flat_map(|t| leaves(&t.root)).collect::<Vec<_>>() {
                    if !self.orch.picked.contains(id) {
                        self.orch.picked.toggle(id);
                    }
                }
            }
            "send" => {
                if let Some(b) = self.orch.broadcast.take() {
                    self.send_broadcast(b.text.trim_end());
                }
            }
            "layout" => self.run_action(Action::ProjectLayout),
            "trust" => self.accept_layout_trust(),
            _ if s.starts_with("broadcast:") => {
                self.open_broadcast(s["broadcast:".len()..].replace("\\n", "\n"));
                if let Some(b) = self.orch.broadcast.as_mut() {
                    b.confirming = true;
                }
            }
            _ if s.starts_with("queue:") => {
                if let Some(id) = self.focused_id() {
                    self.enqueue(id, s["queue:".len()..].to_string());
                }
            }
            _ if s.starts_with("relay:") => {
                let mut it = s["relay:".len()..].split(':').filter_map(|n| n.parse::<PaneId>().ok());
                if let (Some(from), Some(to)) = (it.next(), it.next()) {
                    self.relay(from, to);
                }
            }
            _ if s.starts_with("focus:") => {
                if let Some(id) = s["focus:".len()..].parse().ok().filter(|id| self.panes.contains_key(id)) {
                    self.focus_pane(id);
                }
            }
            _ => {}
        }
    }
}
