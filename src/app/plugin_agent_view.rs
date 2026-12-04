//! Lo que los plugins le piden al agente del panel (acciones con `prompt`; con `ask`, primero la
//! pregunta) y el aviso con botón cuando el agente deja un archivo nuevo (`[[outputs]]`, como el
//! «Abrir diagrama» de Archify). La lógica está en plugins.rs y plugin_files.rs.

use super::*;
use crate::plugins::Pick;

impl App {
    /// Variables para las acciones: `{agent}` (el agente del panel enfocado), `{cwd}`, `{branch}`,
    /// `{base}` (la rama base probable) e `{input}` (lo que se respondió a `ask`).
    pub(super) fn plugin_vars(&self, input: Option<&str>) -> Vec<(&'static str, String)> {
        let proc_ = self.focused_id().and_then(|id| self.procs.get(&id));
        let agent = proc_.and_then(|p| p.agent).unwrap_or_default().to_string();
        let cwd = proc_.and_then(|p| p.cwd.clone());
        let (branch, base) = cwd.as_deref().map(crate::plugins::branch_and_base).unwrap_or_default();
        let base = if base.is_empty() { t("plugin.base_unknown").to_string() } else { base };
        let cwd = cwd.map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
        vec![("agent", agent), ("cwd", cwd), ("branch", branch), ("base", base), ("input", input.unwrap_or_default().to_string())]
    }

    /// El panel enfocado tiene un agente corriendo (los pedidos solo van a un agente, nunca a un shell).
    pub(super) fn focused_has_agent(&self) -> bool {
        self.focused_id().and_then(|id| self.procs.get(&id)).is_some_and(|p| p.agent.is_some())
    }

    /// Le manda el `prompt` de la acción al agente del panel enfocado, como el compositor: se pega y
    /// el Enter va aparte; si trae un secreto, la guardia pregunta antes.
    pub(super) fn send_plugin_prompt(&mut self, id: &str, i: usize, input: Option<String>) {
        let Some(a) = self.plugins.get(id).and_then(|p| p.active()).and_then(|m| m.actions.get(i)).cloned() else {
            return;
        };
        let Some(target) = self.focused_id() else { return };
        if !self.focused_has_agent() {
            self.toast(t("plugin.no_agent"));
            return;
        }
        let vars = self.plugin_vars(input.as_deref());
        let text = crate::plugins::expand_vars(a.prompt.trim(), &vars, false);
        if self.hold_send(vec![target], &text, None) {
            return;
        }
        let name = self.display_name(target);
        if let Some(p) = self.panes.get_mut(&target) {
            p.paste(&text);
            self.orch.outbox.enter_at(target, Instant::now() + crate::orchestrate::ENTER_DELAY);
            self.toast(tf("plugin.sent", &[("title", &a.title), ("agent", &name)]));
            self.focus_pane(target);
        }
    }

    /// Una vez por cuadro (desde `plugins_frame`): la acción elegida en Ajustes, la pregunta de las
    /// acciones con `ask`, las carpetas que se miran y el aviso de archivo nuevo.
    pub(super) fn plugin_agent_frame(&mut self, ui: &mut egui::Ui) {
        if let Some(pick) = self.plugins.run_next.take() {
            // Correr la acción cierra Ajustes: con cambios sin guardar, antes se pregunta.
            self.settings_leave(super::settings_view::Leave::Plugin(pick));
        }
        let roots = self.panes.keys().filter_map(|id| self.procs.get(id)).filter_map(|p| p.cwd.clone()).collect();
        self.plugins.files.set_roots(roots);
        if let Some(f) = self.plugins.files.poll().pop() {
            self.plugins.found = Some((f, Instant::now()));
        }
        self.plugin_ask_modal(ui);
        self.plugin_found_card(ui);
        self.plugin_agent_demo();
    }

    /// La pregunta de una acción con `ask`: lo escrito reemplaza `{input}`.
    fn plugin_ask_modal(&mut self, ui: &mut egui::Ui) {
        let Some((id, i, mut text)) = self.plugins.ask.take() else { return };
        let Some(a) = self.plugins.get(&id).and_then(|p| p.active()).and_then(|m| m.actions.get(i)).cloned() else {
            return;
        };
        let target = self.focused_id().map(|t| self.display_name(t)).unwrap_or_default();
        let mut choice = None;
        let frame = self.modal_frame(false);
        let resp = egui::Modal::new(Id::unique("plugin-ask")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(480.0);
            ui.label(RichText::new(&a.title).size(ui_kit::TEXT_HEADING).strong().color(self.ui.text));
            ui.label(RichText::new(&a.ask).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            ui.add_space(6.0);
            let edit = egui::TextEdit::multiline(&mut text).desired_rows(3).desired_width(f32::INFINITY);
            let r = ui.add(edit);
            let question = a.ask.clone();
            a11y_view::name_node(ui.ctx(), r.id, None, || question, None);
            if !r.has_focus() && text.is_empty() {
                r.request_focus();
            }
            // Enter manda; Mayús+Enter es un salto de línea.
            let enter = ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
            if r.has_focus() && enter {
                text = text.trim_end_matches('\n').to_string();
                choice = Some(true);
            }
            ui.label(RichText::new(tf("plugin.ask_to", &[("agent", &target)])).size(ui_kit::TEXT_TINY).color(self.ui.muted));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let send = egui::Button::new(RichText::new(t("plugin.ask_send")).size(ui_kit::TEXT_BODY))
                    .fill(lift(self.ui.surface, 0.05));
                if ui.add_enabled(!text.trim().is_empty(), send).clicked() {
                    choice = Some(true);
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    choice = Some(false);
                }
            });
        });
        if resp.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) if !text.trim().is_empty() => self.run_plugin_action(&id, i, Some(text.trim().to_string())),
            Some(_) => {}
            None => self.plugins.ask = Some((id, i, text)),
        }
    }

    /// El aviso de archivo nuevo, abajo a la derecha: el nombre, de qué plugin y el botón para abrirlo.
    /// Queda hasta que lo abres o lo cierras (el agente pudo terminar mientras no mirabas), o hasta
    /// que llega otro.
    fn plugin_found_card(&mut self, ui: &mut egui::Ui) {
        let Some((f, _)) = self.plugins.found.clone() else { return };
        if !f.path.exists() {
            self.plugins.found = None;
            return;
        }
        let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = f.path.parent().map(short_path).unwrap_or_default();
        let label = if f.label.trim().is_empty() { t("plugin.output_open").to_string() } else { f.label.clone() };
        let screen = ui.ctx().content_rect();
        let width = 340.0_f32.min(screen.width() - 24.0);
        let (text, muted, accent) = (self.ui.text, self.ui.muted, self.ui.accent);
        let mut open = false;
        let mut close = false;
        egui::Area::new(Id::unique("plugin-found"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -40.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(self.ui.surface)
                    .stroke(Stroke::new(1.0, accent.gamma_multiply(0.6)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(width - 24.0);
                        let summary = tf("plugin.output_ready", &[("file", &name)]);
                        a11y_view::name_node(ui.ctx(), ui.unique_id(), Some(Role::Alert), || summary.clone(), None);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&summary).size(ui_kit::TEXT_LEAD).strong().color(text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let r = ui.add(
                                    egui::Button::new(RichText::new("✕").size(ui_kit::TEXT_SMALL).color(muted)).frame(false),
                                );
                                a11y_view::name_node(
                                    ui.ctx(),
                                    r.id,
                                    Some(Role::Button),
                                    || t("plugin.output_dismiss").into(),
                                    None,
                                );
                                if r.on_hover_text(t("plugin.output_dismiss")).clicked() {
                                    close = true;
                                }
                            });
                        });
                        let from = tf("plugin.output_from", &[("plugin", &f.plugin), ("dir", &folder)]);
                        ui.add(egui::Label::new(RichText::new(from).size(ui_kit::TEXT_TINY).color(muted)).truncate());
                        ui.add_space(6.0);
                        let btn =
                            egui::Button::new(RichText::new(&label).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(accent)))
                                .fill(accent);
                        if ui.add(btn).on_hover_text(f.path.to_string_lossy()).clicked() {
                            open = true;
                        }
                    });
            });
        if open {
            platform::open(&f.path.to_string_lossy());
            self.plugins.found = None;
        } else if close {
            self.plugins.found = None;
        }
    }

    /// Ganchos de demo: `NICTALOPE_DEMO_PLUGIN_INPUT` escribe la respuesta de una acción con `ask` y
    /// la manda; `NICTALOPE_DEMO_PLUGIN_FOUND=<ruta>` muestra el aviso de archivo nuevo de esa ruta;
    /// `NICTALOPE_DEMO_PLUGIN_SHOT=<ruta.bmp>` captura la ventana (y la cierra) cuando el aviso de un
    /// archivo nuevo lleva 2 s a la vista, para probar una corrida real sin saber cuánto tarda.
    fn plugin_agent_demo(&mut self) {
        static SHOT_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Some((_, at)) = &self.plugins.found
            && let Some(path) = std::env::var_os("NICTALOPE_DEMO_PLUGIN_SHOT").map(PathBuf::from)
        {
            if at.elapsed() > Duration::from_secs(2) && !SHOT_DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let ctx = self.ctx.clone();
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                })));
            }
            self.ctx.request_repaint_after(Duration::from_millis(200));
        }
        use std::sync::atomic::{AtomicBool, Ordering};
        static INPUT_DONE: AtomicBool = AtomicBool::new(false);
        static FOUND_DONE: AtomicBool = AtomicBool::new(false);
        let Some(started) = self.dev.started else { return };
        if !INPUT_DONE.load(Ordering::Relaxed)
            && let Ok(input) = std::env::var("NICTALOPE_DEMO_PLUGIN_INPUT")
            && let Some((id, i, _)) = self.plugins.ask.take()
        {
            INPUT_DONE.store(true, Ordering::Relaxed);
            self.run_plugin_action(&id, i, Some(input));
        }
        let ms = std::env::var("NICTALOPE_DEMO_PLUGIN_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2500);
        if !FOUND_DONE.load(Ordering::Relaxed)
            && started.elapsed() > Duration::from_millis(ms)
            && let Ok(path) = std::env::var("NICTALOPE_DEMO_PLUGIN_FOUND")
        {
            FOUND_DONE.store(true, Ordering::Relaxed);
            let f = crate::plugin_files::Found { plugin: "archify".into(), label: String::new(), path: path.into() };
            self.plugins.found = Some((f, Instant::now()));
        }
    }

    /// Para la pestaña de Ajustes: corre una acción en el cuadro siguiente (con Ajustes ya cerrado).
    pub(super) fn plugin_run_later(&mut self, id: &str, i: usize) {
        self.plugins.run_next = Some(Pick::Action(id.to_string(), i));
    }
}
