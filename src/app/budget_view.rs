//! Freno de gasto por panel (interfaz): avisos al 80 % y al 100 %, la marca «presupuesto agotado»
//! en la bandeja «Te necesitan», la fila de la tarjeta del sidebar, la cola retenida y el menú
//! para poner el presupuesto del panel. La lógica (umbrales, rearme) está en `budget.rs`.

use super::*;
use crate::budget::{Alert, Gate, Level, usd};
use crate::notice::Kind as Notice;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Alto extra de la tarjeta con la fila del presupuesto.
pub(super) const BUDGET_ROW: f32 = 18.0;
/// Lo que se suma con un clic (USD).
const STEPS: [f64; 3] = [1.0, 5.0, 10.0];

/// Paso de la demo (`NICTALOPE_DEMO_BUDGET`) y las respuestas de los permisos simulados.
static DEV_STEP: AtomicUsize = AtomicUsize::new(0);
static DEV_REPLIES: Mutex<Vec<(usize, Receiver<String>)>> = Mutex::new(Vec::new());

/// Lo que se eligió en la bandeja, la tarjeta o el menú (se aplica después de dibujar).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BudgetAct {
    /// Subir el presupuesto del panel tantos USD.
    Raise(PaneId, f64),
    /// «Seguir» en esta sesión.
    Release(PaneId),
    /// Presupuesto propio del panel (`None`: el del config).
    Set(PaneId, Option<f64>),
}

fn amount(n: f64) -> String {
    if n.fract() == 0.0 { format!("{n:.0}") } else { format!("{n:.2}") }
}

impl App {
    fn budget_level(&self, id: PaneId) -> Level {
        self.budget.get(&id).map_or(Level::Off, |b| b.level(&self.cfg.budget))
    }

    /// (costo, presupuesto) del panel, si tiene presupuesto y costo conocido.
    fn budget_numbers(&self, id: PaneId) -> Option<(f64, f64)> {
        let b = self.budget.get(&id)?;
        let limit = b.limit(&self.cfg.budget);
        b.cost().filter(|_| limit > 0.0).map(|c| (c, limit))
    }

    /// ¿El panel está retenido por el presupuesto? Toda aprobación (botón, regla o demo) lo consulta.
    pub(super) fn budget_holds(&self, id: PaneId) -> bool {
        self.budget.get(&id).is_some_and(|b| b.holds(&self.cfg.budget))
    }

    /// Llegó el costo de la sesión por el statusLine de Claude: avisa al pasar cada umbral.
    pub(super) fn budget_observe(&mut self, id: PaneId, session: Option<&str>, cost: Option<f64>, window_focused: bool) {
        let Some(cost) = cost else { return };
        let cfg = self.cfg.budget.clone();
        let Some(alert) = self.budget.entry(id).or_default().observe(&cfg, session, cost) else { return };
        let name = self.display_name(id);
        let (key, cost, limit) = match alert {
            Alert::Warn { cost, limit } => ("budget.warn", cost, limit),
            Alert::Exhausted { cost, limit } => ("budget.exhausted", cost, limit),
        };
        let pct = format!("{:.0}", cost / limit * 100.0);
        let msg = tf(key, &[("agent", &name), ("cost", &usd(cost)), ("limit", &usd(limit)), ("p", &pct)]);
        let kind = if matches!(alert, Alert::Exhausted { .. }) { Notice::Error } else { Notice::Info };
        self.toast_kind(kind, msg.clone());
        platform::notify(kind, Some(id), "nictalope", &msg);
        if matches!(alert, Alert::Exhausted { .. }) && !window_focused && self.cfg.integrations.push.enabled {
            platform::push(&self.cfg.integrations.push.url, "nictalope", &msg);
        }
    }

    /// En un relevo o un envío: si el panel está retenido (o su cola espera el costo del turno),
    /// lo que llega va a la cola. Retenido, se anota para seguir cuando se suelte el freno.
    pub(super) fn budget_hold_queue(&mut self, id: PaneId) -> bool {
        let cfg = &self.cfg.budget;
        match self.budget.get_mut(&id) {
            Some(b) if b.holds(cfg) => {
                b.stalled = true;
                true
            }
            Some(b) => b.waiting(),
            None => false,
        }
    }

    /// El único paso para escribirle a un panel desde afuera (API `send`, difusión, verificación):
    /// si está retenido por el presupuesto, el texto va a su cola en vez de teclearse. Devuelve
    /// `true` si lo retuvo (el que llama no escribe nada).
    pub(super) fn budget_gate_send(&mut self, id: PaneId, text: &str) -> bool {
        if !self.budget_hold_queue(id) {
            return false;
        }
        if !text.trim().is_empty() {
            self.orch.queues.push(id, text.to_string());
        }
        let n = self.queued(id).to_string();
        self.toast(tf("budget.send_held", &[("agent", &self.display_name(id)), ("n", &n)]));
        true
    }

    /// En el `Stop`: ¿la cola despacha, espera el costo del turno o queda retenida?
    pub(super) fn budget_stop_gate(&mut self, id: PaneId) -> Gate {
        let cfg = self.cfg.budget.clone();
        self.budget.get_mut(&id).map_or(Gate::Go, |b| b.on_stop(&cfg, Instant::now()))
    }

    /// Cada cuadro: olvida los paneles cerrados y, si se soltó el freno (subiste el presupuesto,
    /// «Seguir», sesión nueva o cambió el config), la cola que quedó parada sale.
    pub(super) fn budget_tick(&mut self) {
        if self.budget.is_empty() {
            return;
        }
        let panes = &self.panes;
        self.budget.retain(|id, _| panes.contains_key(id));
        let cfg = self.cfg.budget.clone();
        let now = Instant::now();
        // Colas que esperan el costo del turno: deciden con el statusLine que llegó o pasado SETTLE.
        let mut go = Vec::new();
        let mut held = Vec::new();
        for (id, b) in self.budget.iter_mut().filter(|(_, b)| b.waiting()) {
            match b.settle(&cfg, now) {
                Gate::Go => go.push(*id),
                Gate::Hold => held.push(*id),
                Gate::Wait => self.ctx.request_repaint_after(Duration::from_millis(250)),
            }
        }
        for id in held {
            self.budget_queue_toast(id);
        }
        // Y las que quedaron paradas por el freno y ya se soltaron.
        for (id, b) in self.budget.iter_mut() {
            if b.stalled && !b.holds(&cfg) {
                b.stalled = false;
                go.push(*id);
            }
        }
        for id in go {
            if !self.is_busy(id) {
                self.queue_dispatch(id);
            }
        }
    }

    pub(super) fn budget_apply(&mut self, act: BudgetAct) {
        let cfg = self.cfg.budget.clone();
        let name = |s: &Self, id| s.display_name(id);
        match act {
            BudgetAct::Raise(id, add) => {
                let b = self.budget.entry(id).or_default();
                b.raise(&cfg, add);
                let limit = usd(b.limit(&cfg));
                self.toast(tf("budget.raised", &[("agent", &name(self, id)), ("limit", &limit)]));
            }
            BudgetAct::Release(id) => {
                self.budget.entry(id).or_default().release();
                self.toast(tf("budget.released", &[("agent", &name(self, id))]));
            }
            BudgetAct::Set(id, v) => self.budget.entry(id).or_default().set_custom(v),
        }
        self.budget_tick();
    }

    /// Cuando un `Stop` no despachó la cola por el freno.
    pub(super) fn budget_queue_toast(&mut self, id: PaneId) {
        let n = self.queued(id);
        if n > 0 {
            self.toast(tf("budget.queue_held", &[("agent", &self.display_name(id)), ("n", &n.to_string())]));
        }
    }

    // ------------------------------------------------------------ bandeja «Te necesitan»

    /// La marca «presupuesto agotado» de un pedido retenido.
    pub(super) fn budget_tray_tag(&self, ui: &mut egui::Ui, pane: PaneId) {
        let Some((cost, limit)) = self.budget_numbers(pane) else { return };
        ui.label(RichText::new(t("budget.held_tag")).size(ui_kit::TEXT_TINY).strong().color(self.kit().danger)).on_hover_text(
            format!("{}\n{}", tf("budget.held_hint", &[("cost", &usd(cost)), ("limit", &usd(limit))]), t("budget.turn_note")),
        );
    }

    /// En vez de «Permitir» y «En la sesión»: subir el presupuesto o seguir.
    pub(super) fn budget_tray_buttons(&self, ui: &mut egui::Ui, pane: PaneId) -> Option<BudgetAct> {
        let mut act = None;
        for n in &STEPS[..2] {
            let label = tf("budget.raise", &[("n", &amount(*n))]);
            if ui
                .add(egui::Button::new(RichText::new(label).size(ui_kit::TEXT_SMALL)).fill(lift(self.ui.surface, 0.06)))
                .clicked()
            {
                act = Some(BudgetAct::Raise(pane, *n));
            }
        }
        let cont = ui.add(egui::Button::new(RichText::new(t("budget.continue")).size(ui_kit::TEXT_SMALL)).frame(false));
        if cont.on_hover_text(t("budget.continue_hint")).clicked() {
            act = Some(BudgetAct::Release(pane));
        }
        act
    }

    // ------------------------------------------------------------ tarjeta del sidebar

    /// Alto extra de la tarjeta: la fila aparece desde el aviso.
    pub(super) fn budget_row_h(&self, id: PaneId) -> f32 {
        match self.budget_level(id) {
            Level::Warn | Level::Held | Level::Released => BUDGET_ROW,
            Level::Off | Level::Under => 0.0,
        }
    }

    /// La fila del presupuesto, `below` px por encima del borde de abajo de la tarjeta.
    pub(super) fn paint_budget_row(&self, ui: &mut egui::Ui, rect: Rect, id: PaneId, below: f32) -> Option<BudgetAct> {
        let level = self.budget_level(id);
        let (cost, limit) = self.budget_numbers(id)?;
        let painter = ui.painter().clone();
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);
        let (glyph, key, color) = match level {
            Level::Warn => ("◔", "budget.row", self.kit().warn),
            Level::Held => ("⛔", "budget.row", self.kit().danger),
            Level::Released => ("○", "budget.row_released", self.ui.muted),
            Level::Off | Level::Under => return None,
        };
        if level == Level::Held {
            painter.rect_stroke(
                rect.shrink(0.5),
                radius,
                Stroke::new(1.0, self.kit().danger.gamma_multiply(0.7)),
                egui::StrokeKind::Inside,
            );
        }
        let y = rect.bottom() - below - BUDGET_ROW + 1.0;
        let text = tf(key, &[("cost", &usd(cost)), ("limit", &usd(limit))]);
        let r = painter.text(
            egui::pos2(rect.left() + 24.0, y),
            Align2::LEFT_TOP,
            format!("{glyph} {text}"),
            FontId::proportional(ui_kit::TEXT_TINY),
            color,
        );
        let hint = match level {
            Level::Held => tf("budget.held_hint", &[("cost", &usd(cost)), ("limit", &usd(limit))]),
            _ => tf(
                "budget.warn",
                &[
                    ("agent", &self.display_name(id)),
                    ("cost", &usd(cost)),
                    ("limit", &usd(limit)),
                    ("p", &format!("{:.0}", cost / limit * 100.0)),
                ],
            ),
        };
        // El freno no corta el turno en curso: que se lea en la tarjeta.
        let hint = format!("{hint}\n{}", t("budget.turn_note"));
        ui.interact(r, Id::unique(("budget-row", id)), Sense::hover()).on_hover_text(hint);
        if level != Level::Held {
            return None;
        }
        // Botones a la derecha: «Seguir» y «+1 USD».
        let mut act = None;
        let mut right = rect.right() - 8.0;
        let buttons = [
            (t("budget.continue").to_string(), BudgetAct::Release(id), t("budget.continue_hint").to_string()),
            (tf("budget.raise", &[("n", &amount(STEPS[0]))]), BudgetAct::Raise(id, STEPS[0]), String::new()),
        ];
        // Texto de los botones: el que se lea sobre el rojo del tema (blanco en los claros).
        let ink = crate::ui_kit::ink_on(self.kit().danger);
        for (i, (label, a, tip)) in buttons.into_iter().enumerate() {
            let galley = painter.layout_no_wrap(label, FontId::proportional(ui_kit::TEXT_TINY), ink);
            let size = galley.size() + vec2(12.0, 2.0);
            let btn = Rect::from_min_size(egui::pos2(right - size.x, y - 1.0), size);
            right = btn.left() - 4.0;
            let resp = ui.interact(btn, Id::unique(("budget-btn", id, i)), Sense::click());
            let fill = if resp.hovered() { self.kit().danger } else { self.kit().danger.gamma_multiply(0.8) };
            painter.rect_filled(btn, CornerRadius::same(4), fill);
            painter.galley(btn.center() - galley.size() / 2.0, galley, ink);
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            let resp = if tip.is_empty() { resp } else { resp.on_hover_text(tip) };
            if resp.clicked() {
                act = Some(a);
            }
        }
        act
    }

    /// Costo de la barra de estado: con el presupuesto al lado si hay uno.
    pub(super) fn budget_cost_text(&self, id: PaneId, cost: f64) -> RichText {
        let level = self.budget_level(id);
        let text = match self.budget_numbers(id) {
            Some((_, limit)) => format!("{} / {} ·", usd(cost), usd(limit)),
            None => format!("${cost:.2} ·"),
        };
        let color = match level {
            Level::Held => self.kit().danger,
            Level::Warn => self.kit().warn,
            _ => self.ui.muted,
        };
        RichText::new(text).size(ui_kit::TEXT_SMALL).color(color)
    }

    // ------------------------------------------------------------ menú contextual

    /// Presupuesto del panel en el menú contextual (tarjeta y panel). Solo en paneles de Claude.
    pub(super) fn budget_menu(&self, ui: &mut egui::Ui, id: PaneId) -> Option<BudgetAct> {
        let b = self.budget.get(&id).cloned().unwrap_or_default();
        let agent = self.procs.get(&id).and_then(|x| x.agent);
        if b.cost().is_none() {
            match agent {
                None => return None,
                Some(a) if !matches!(a, "claude" | "codex" | "opencode" | "agy") => {
                    ui.separator();
                    ui.label(RichText::new(t("budget.not_claude")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
                    return None;
                }
                _ => {}
            }
        }
        let cfg = &self.cfg.budget;
        let mut act = None;
        ui.separator();
        ui.label(RichText::new(t("budget.menu")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        let limit = b.limit(cfg);
        let cost = usd(b.cost().unwrap_or(0.0));
        if limit > 0.0 {
            ui.label(RichText::new(tf("budget.menu_now", &[("limit", &usd(limit)), ("cost", &cost)])).size(ui_kit::TEXT_SMALL));
        } else {
            ui.label(RichText::new(t("budget.menu_off")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("budget.menu_pane")).size(ui_kit::TEXT_SMALL));
            let mut v = b.custom.unwrap_or(limit);
            let drag = egui::DragValue::new(&mut v).speed(0.1).range(0.0..=100_000.0).prefix("$").fixed_decimals(2);
            if ui.add(drag).changed() {
                act = Some(BudgetAct::Set(id, Some(v)));
            }
        });
        ui.horizontal(|ui| {
            for n in STEPS {
                if ui.small_button(tf("budget.raise", &[("n", &amount(n))])).clicked() {
                    act = Some(BudgetAct::Raise(id, n));
                    ui.close();
                }
            }
        });
        if b.holds(cfg) && ui.button(t("budget.continue")).on_hover_text(t("budget.continue_hint")).clicked() {
            act = Some(BudgetAct::Release(id));
            ui.close();
        }
        if b.custom.is_some() {
            let label = if cfg.session_usd > 0.0 {
                tf("budget.menu_config", &[("limit", &usd(cfg.session_usd))])
            } else {
                t("budget.menu_config_off").to_string()
            };
            if ui.button(label).clicked() {
                act = Some(BudgetAct::Set(id, None));
                ui.close();
            }
        }
        act
    }

    // ------------------------------------------------------------ demo

    /// NICTALOPE_DEMO_BUDGET="paso|paso|…": un paso cada NICTALOPE_DEMO_BUDGET_STEP_MS (1500) desde
    /// NICTALOPE_DEMO_BUDGET_MS (2500), sobre el panel enfocado y por el mismo camino que el puente
    /// (`handle_bridge`). Pasos: `cost:N` (el statusLine informa N USD; `cost:N:sesion` con otra
    /// sesión), `perm` (pedido de permiso de Bash que espera respuesta), `stop` (el agente terminó el
    /// turno), `busy` (empezó uno), `queue:texto` (encola un prompt), `race:A:B` (ver abajo), `api:texto` / `apipaste:texto` (`nictalope send` con o
    /// sin `--enter` desde el mismo panel), `allow` (aprueba el primer
    /// pedido como lo haría una regla), `raise:N`, `release`, `set:N` y `shot:/ruta.bmp`. Cada paso
    /// imprime el estado del freno en stderr.
    pub(super) fn dev_budget(&mut self, elapsed: Duration) {
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_BUDGET") else { return };
        if let Ok(list) = DEV_REPLIES.lock() {
            for (n, rx) in list.iter() {
                if let Ok(answer) = rx.try_recv() {
                    eprintln!(
                        "demo budget: respuesta al permiso {n}: {}",
                        if answer.is_empty() { "(vacía: Claude pregunta)" } else { &answer }
                    );
                }
            }
        }
        let ms = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (start, step) = (ms("NICTALOPE_DEMO_BUDGET_MS", 2500), ms("NICTALOPE_DEMO_BUDGET_STEP_MS", 1500));
        let steps: Vec<&str> = spec.split('|').collect();
        let i = DEV_STEP.load(Ordering::Relaxed);
        if i >= steps.len() {
            if elapsed < Duration::from_millis(start + step * (i as u64 + 4)) {
                self.ctx.request_repaint_after(Duration::from_millis(200));
            }
            return;
        }
        if elapsed < Duration::from_millis(start + step * i as u64) {
            self.ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        DEV_STEP.store(i + 1, Ordering::Relaxed);
        let Some(id) = self.focused_id() else { return };
        let s = steps[i];
        let event = |event: &str, payload: serde_json::Value, reply: Option<Sender<String>>| crate::bridge::BridgeEvent {
            pane: id,
            event: event.to_string(),
            payload,
            reply,
            at: crate::flight::now_ms(),
        };
        let (cmd, arg) = s.split_once(':').unwrap_or((s, ""));
        match cmd {
            "cost" => {
                let (n, session) = arg.split_once(':').unwrap_or((arg, "demo"));
                let cost: f64 = n.parse().unwrap_or(0.0);
                let pay = serde_json::json!({"session_id": session, "cost": {"total_cost_usd": cost}, "model": {"display_name": "demo"}});
                self.handle_bridge(event("StatusLine", pay, None), true);
            }
            "perm" => {
                let (tx, rx) = mpsc::channel();
                let n = DEV_REPLIES.lock().map(|mut l| {
                    let n = l.len() + 1;
                    l.push((n, rx));
                    n
                });
                let pay = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": format!("echo permiso {}", n.unwrap_or(0))}});
                self.handle_bridge(event("PermissionRequest", pay, Some(tx)), true);
            }
            "stop" => self.handle_bridge(event("Stop", serde_json::json!({"last_assistant_message": "listo"}), None), true),
            "busy" => self.handle_bridge(event("UserPromptSubmit", serde_json::json!({}), None), true),
            "queue" => self.enqueue(id, arg.to_string()),
            // `race:A:B`: el costo A suelta la cola (sale lo siguiente, con su demora) y enseguida el
            // statusLine B cruza el límite, antes de que el outbox lo pegue.
            "race" => {
                let (a, b) = arg.split_once(':').unwrap_or((arg, arg));
                for (i, n) in [a, b].into_iter().enumerate() {
                    let cost: f64 = n.parse().unwrap_or(0.0);
                    let pay = serde_json::json!({"session_id": "demo", "cost": {"total_cost_usd": cost}});
                    self.handle_bridge(event("StatusLine", pay, None), true);
                    if i == 0 {
                        self.budget_tick();
                        eprintln!("demo budget: race -> cola tras soltarse {}", self.queued(id));
                    }
                }
            }
            "api" | "apipaste" => {
                let request = crate::api::Request::Send { target: None, text: arg.to_string(), enter: cmd == "api" };
                let call = crate::api::Call { caller: id, request };
                let (tx, rx) = mpsc::channel();
                self.handle_api(event(crate::api::EVENT, call.to_payload(), Some(tx)));
                eprintln!("demo budget: respuesta de la API: {}", rx.try_recv().unwrap_or_default());
            }
            "allow" if !self.approvals.is_empty() => self.answer_approval(0, "allow"),
            "raise" => self.budget_apply(BudgetAct::Raise(id, arg.parse().unwrap_or(1.0))),
            "release" => self.budget_apply(BudgetAct::Release(id)),
            "set" => self.budget_apply(BudgetAct::Set(id, arg.parse().ok())),
            "shot" => {
                let path = PathBuf::from(arg);
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                })));
            }
            _ => {}
        }
        let b = self.budget.get(&id);
        eprintln!(
            "demo budget: {s} -> nivel {:?}, retenido {}, costo {:?}, presupuesto {}, permisos en bandeja {}, cola {}",
            self.budget_level(id),
            self.budget_holds(id),
            b.and_then(|b| b.cost()),
            b.map_or(self.cfg.budget.session_usd, |b| b.limit(&self.cfg.budget)),
            self.approvals.iter().filter(|a| a.pane == id).count(),
            self.queued(id),
        );
        self.ctx.request_repaint();
    }
}
