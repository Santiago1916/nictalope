//! El lector: las respuestas del agente del panel, o un archivo `.md`, en markdown y con botón de
//! copiar en cada bloque.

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

    /// Abre un archivo markdown con formato (⌘ + clic en su ruta en el panel `id`). `false` si no se
    /// pudo leer: quien llama lo abre como antes.
    pub(super) fn open_markdown(&mut self, id: PaneId, path: PathBuf) -> bool {
        let Some(r) = Reader::from_file(id, path) else { return false };
        self.review = None;
        self.hints = None;
        self.term_search.close();
        self.reader = Some(r);
        true
    }

    pub(super) fn reader_ui(&mut self, ui: &mut egui::Ui) {
        let Some(mut r) = self.reader.take() else { return };
        if !self.panes.contains_key(&r.pane) {
            return;
        }
        if r.refresh() {
            self.ctx.request_repaint();
        }
        // Mientras el agente trabaja se revisa seguido; en reposo basta cada pocos segundos.
        let busy = self.panes.get(&r.pane).is_some_and(|p| p.status == Status::Working);
        self.ctx.request_repaint_after(Duration::from_millis(if busy { 700 } else { 3000 }));
        let name = self.display_name(r.pane);
        let file_mode = r.file.is_some();
        let title = match &r.file {
            Some(f) => f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            None => tf("reader.title", &[("agent", &name)]),
        };
        let mut open_editor = false;
        let mut go_back = false;
        let (text, muted, accent, surface) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface);
        let link = self.theme.ansi[12];
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);
        let mut copy = false;
        let n = r.turns.len();

        // ← y → cambian de respuesta (si no se está escribiendo en otro lado).
        let typing = ui.memory(|m| m.focused().is_some_and(|f| f != Id::unique(TERM_ID)));
        if !typing && !file_mode {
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

        let kit = self.kit();
        let head = kit.header(
            ui,
            "reader-head",
            &title,
            t("review.close"),
            |ui| {
                if file_mode {
                    if !r.back.is_empty()
                        && ui
                            .button(RichText::new(t("reader.back")).size(ui_kit::TEXT_BODY))
                            .on_hover_text(t("reader.back_hint"))
                            .clicked()
                    {
                        go_back = true;
                    }
                    if let Some(f) = &r.file {
                        ui.label(RichText::new(short_path(f)).size(ui_kit::TEXT_SMALL).color(muted));
                    }
                    return;
                }
                if ui
                    .add_enabled(r.index > 0, egui::Button::new("‹"))
                    .on_hover_text(t("reader.prev"))
                    .accessible_name(t("reader.prev"))
                    .clicked()
                {
                    r.index -= 1;
                    r.scroll_to_top = true;
                }
                ui.label(RichText::new(format!("{}/{n}", r.index + 1)).size(ui_kit::TEXT_SMALL).monospace().color(muted));
                if ui
                    .add_enabled(r.index + 1 < n, egui::Button::new("›"))
                    .on_hover_text(t("reader.next"))
                    .accessible_name(t("reader.next"))
                    .clicked()
                {
                    r.index += 1;
                    r.scroll_to_top = true;
                }
            },
            |ui| {
                if ui.button(RichText::new(t("reader.copy")).size(ui_kit::TEXT_BODY)).clicked() {
                    copy = true;
                }
                if file_mode && ui.button(RichText::new(t("reader.open_editor")).size(ui_kit::TEXT_BODY)).clicked() {
                    open_editor = true;
                }
            },
        );
        let close = head.close;

        let idx = r.index;
        let scroll_top = std::mem::take(&mut r.scroll_to_top);
        let base = match &r.file {
            Some(f) => f.parent().map(std::path::Path::to_path_buf),
            None => self.procs.get(&r.pane).and_then(|x| x.cwd.clone()),
        };
        let mut followed: Option<PathBuf> = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg)).show(ui, |ui| {
            let (turns, cache) = (&r.turns, &mut r.cache);
            let empty_turn = crate::reader::Turn::default();
            let turn = turns.get(idx).unwrap_or(&empty_turn);
            let mut area = egui::ScrollArea::vertical().id_salt(("reader", idx)).auto_shrink([false, false]);
            if scroll_top {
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
                                    ui.label(RichText::new(t("reader.you")).size(ui_kit::TEXT_TINY).color(accent));
                                    let r = ui.label(
                                        RichText::new(if more { format!("{prompt}\n…") } else { prompt })
                                            .size(ui_kit::TEXT_LEAD)
                                            .color(muted),
                                    );
                                    if more {
                                        r.on_hover_text(&turn.prompt);
                                    }
                                },
                            );
                            ui.add_space(ui_kit::SPACE_L);
                        }
                        let style = ui.style_mut();
                        style.override_font_id = None;
                        for f in style.text_styles.values_mut() {
                            if f.family == FontFamily::Proportional {
                                f.size = (f.size * 1.08).round();
                            }
                        }
                        // Colores de un visor de markdown: el texto en el color de la interfaz, títulos y
                        // negritas en el de acento y los enlaces en el azul claro del tema (se nota qué se
                        // puede clicar). Con `override_text_color` todo saldría del mismo color.
                        let v = ui.visuals_mut();
                        v.override_text_color = None;
                        v.widgets.noninteractive.fg_stroke.color = text;
                        v.widgets.inactive.fg_stroke.color = text;
                        v.widgets.active.fg_stroke.color = accent;
                        v.hyperlink_color = link;
                        egui_commonmark::CommonMarkViewer::new()
                            .default_implicit_uri_scheme("https://")
                            // egui_commonmark 0.27 deja las columnas de las tablas pegadas (0): el hueco de siempre.
                            .table_column_spacing(ui.spacing().item_spacing.x)
                            .show(ui, cache, &turn.answer);
                        // Un enlace a un archivo (`docs/IDEAS.md`) no va al navegador: se resuelve desde la
                        // carpeta del archivo (o la del panel) y un .md se abre aquí mismo.
                        ui.ctx().output_mut(|o| {
                            o.commands.retain(|c| match c {
                                egui::OutputCommand::OpenUrl(u) => match crate::reader::link_target(&u.url, base.as_deref()) {
                                    Some(path) => {
                                        followed = Some(path);
                                        false
                                    }
                                    None => true,
                                },
                                _ => true,
                            })
                        });
                        ui.add_space(40.0);
                    });
                });
            });
        });

        if copy
            && let Some(ans) = r.current().map(|t| t.answer.clone())
            && self.copy_guarded(ans)
        {
            self.toast(t("reader.copied"));
        }
        if go_back {
            r.go_back();
        }
        if let Some(path) = followed {
            if crate::reader::is_markdown(&path) && path.is_file() {
                let from = r.file.clone();
                if r.load_file(path).is_some()
                    && let Some(from) = from
                {
                    r.back.push(from);
                }
            } else if path.exists() {
                platform::open_at(&path, None, None, self.cfg.terminal.editor.as_deref());
            } else {
                self.toast(tf("link.missing", &[("p", &path.to_string_lossy())]));
            }
        }
        if open_editor && let Some(f) = &r.file {
            platform::open_at(f, None, None, self.cfg.terminal.editor.as_deref());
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
