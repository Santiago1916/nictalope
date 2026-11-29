//! El lector: las respuestas del agente del panel, en markdown y con botón de copiar en cada bloque.

use super::*;
use crate::reader::Reader;

impl App {
    /// Abre el lector del panel `id` en su última respuesta.
    pub(super) fn open_reader(&mut self, id: PaneId) {
        let Some(p) = self.panes.get(&id) else { return };
        let hook = p.hook.as_ref();
        let cwd = self.procs.get(&id).and_then(|x| x.cwd.clone());
        // NICTALOPE_DEMO_READER=<transcript.jsonl>: para probar el lector con un transcript dado.
        let transcript = std::env::var_os("NICTALOPE_DEMO_READER").map(PathBuf::from).or_else(|| {
            hook.and_then(|h| h.transcript.clone()).or_else(|| {
                p.session_id.as_deref().and_then(|sid| sessions::transcript_path(p.claude_dir.as_deref(), cwd.as_deref(), sid))
            })
        });
        let r = Reader::new(id, transcript, hook.and_then(|h| h.last_message.clone()));
        if r.turns.is_empty() {
            self.toast(t("reader.empty"));
            return;
        }
        self.review = None;
        self.hints = None;
        self.term_search.close();
        self.reader = Some(r);
    }

    pub(super) fn reader_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut r) = self.reader.take() else { return };
        if !self.panes.contains_key(&r.pane) {
            return;
        }
        if r.refresh() {
            self.ctx.request_repaint();
        }
        // Mientras el agente trabaja, se revisa seguido si hay respuesta nueva.
        self.ctx.request_repaint_after(Duration::from_millis(700));
        let name = self.display_name(r.pane);
        let (text, muted, accent, surface, bg) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface, self.ui.bg);
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);
        let (mut close, mut copy) = (false, false);
        let n = r.turns.len();

        // ← y → cambian de respuesta (si no se está escribiendo en otro lado).
        let typing = ui.memory(|m| m.focused().is_some_and(|f| f != Id::unique(TERM_ID)));
        if !typing {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft) && r.index > 0 {
                    r.index -= 1;
                    r.scroll_to_top = true;
                }
                if i.consume_key(egui::Modifiers::NONE, Key::ArrowRight) && r.index + 1 < n {
                    r.index += 1;
                    r.scroll_to_top = true;
                }
            });
        }

        egui::Panel::top("reader-head")
            .exact_size(40.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::symmetric(14, 8)))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(RichText::new(tf("reader.title", &[("agent", &name)])).size(14.0).strong().color(text));
                    if ui
                        .add_enabled(r.index > 0, egui::Button::new("‹"))
                        .on_hover_text(t("reader.prev"))
                        .accessible_name(t("reader.prev"))
                        .clicked()
                    {
                        r.index -= 1;
                        r.scroll_to_top = true;
                    }
                    ui.label(RichText::new(format!("{}/{n}", r.index + 1)).size(11.5).monospace().color(muted));
                    if ui
                        .add_enabled(r.index + 1 < n, egui::Button::new("›"))
                        .on_hover_text(t("reader.next"))
                        .accessible_name(t("reader.next"))
                        .clicked()
                    {
                        r.index += 1;
                        r.scroll_to_top = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(RichText::new("✕").size(13.0)).on_hover_text(t("review.close")).clicked() {
                            close = true;
                        }
                        if ui.button(RichText::new(t("reader.copy")).size(12.0)).clicked() {
                            copy = true;
                        }
                    });
                });
            });

        let turn = r.current().cloned().unwrap_or_default();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg)).show(ui, |ui| {
            let mut area = egui::ScrollArea::vertical().id_salt(("reader", r.index)).auto_shrink([false, false]);
            if std::mem::take(&mut r.scroll_to_top) {
                area = area.vertical_scroll_offset(0.0);
            }
            area.show(ui, |ui| {
                // Columna de lectura centrada, de ancho cómodo.
                let full = ui.available_width();
                let w = full.min(860.0);
                let side = ((full - w) / 2.0).max(16.0);
                ui.horizontal(|ui| {
                    ui.add_space(side);
                    ui.vertical(|ui| {
                        ui.set_width(w - 32.0);
                        ui.add_space(18.0);
                        if !turn.prompt.is_empty() {
                            let prompt: String = turn.prompt.lines().take(8).collect::<Vec<_>>().join("\n");
                            let more = turn.prompt.lines().count() > 8;
                            egui::Frame::new().fill(surface).corner_radius(radius).inner_margin(Margin::symmetric(12, 8)).show(
                                ui,
                                |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(RichText::new(t("reader.you")).size(10.5).color(accent));
                                    let r = ui.label(
                                        RichText::new(if more { format!("{prompt}\n…") } else { prompt }).size(12.5).color(muted),
                                    );
                                    if more {
                                        r.on_hover_text(&turn.prompt);
                                    }
                                },
                            );
                            ui.add_space(14.0);
                        }
                        let style = ui.style_mut();
                        style.override_font_id = None;
                        for f in style.text_styles.values_mut() {
                            if f.family == FontFamily::Proportional {
                                f.size = (f.size * 1.08).round();
                            }
                        }
                        ui.visuals_mut().override_text_color = Some(text);
                        egui_commonmark::CommonMarkViewer::new().default_implicit_uri_scheme("https://").show(
                            ui,
                            &mut r.cache,
                            &turn.answer,
                        );
                        ui.add_space(40.0);
                    });
                });
            });
        });

        if copy && self.copy_guarded(turn.answer.clone()) {
            self.toast(t("reader.copied"));
        }
        if close {
            let pane = r.pane;
            if self.tabs.iter().any(|tab| leaves(&tab.root).contains(&pane)) {
                self.focus_pane(pane);
            }
        } else {
            self.reader = Some(r);
        }
    }
}
