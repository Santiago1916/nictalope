//! Panel lateral de Notas: procesos, checklists interactivos (`- [ ]`) y bloques de comandos listos
//! para pegar en el panel activo, guardados como archivos `.md` locales (por proyecto o generales).

use super::*;
use crate::notes::{self, NoteMeta, NoteScope};

#[derive(Default)]
pub(super) struct NotesSide {
    pub(super) open: bool,
    list: Vec<NoteMeta>,
    selected: Option<PathBuf>,
    content: String,
    dirty_since: Option<Instant>,
    editing: bool,
    filter: String,
    /// `(alcance, título, pedir_foco_una_sola_vez)`.
    creating: Option<(NoteScope, String, bool)>,
    confirm_delete: bool,
    last_cwd: Option<PathBuf>,
    last_scan: Option<Instant>,
    cache: egui_commonmark::CommonMarkCache,
}

impl App {
    pub(super) fn notes_visible(&self) -> bool {
        self.cfg.notes.enabled && self.notes.open
    }

    pub(super) fn toggle_notes(&mut self) {
        if !self.cfg.notes.enabled {
            return;
        }
        if self.notes.open {
            // Si comparte el panel derecho con otro inspector y no estaba activo, pasa a Notas.
            if self.other_right_inspector_open(InspectorTab::Notes) && self.inspector_tab != InspectorTab::Notes {
                self.inspector_tab = InspectorTab::Notes;
                return;
            }
            self.flush_note();
            self.notes.open = false;
            self.notes.creating = None;
            self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
        } else {
            self.open_notes(None);
        }
    }

    pub(super) fn open_notes(&mut self, target: Option<PathBuf>) {
        if !self.cfg.notes.enabled {
            return;
        }
        self.notes.open = true;
        self.inspector_tab = InspectorTab::Notes;
        self.refresh_notes_list(true);
        if let Some(p) = target {
            self.select_note(&p);
        } else if self.notes.selected.is_none()
            && let Some(first) = self.notes.list.first().map(|n| n.path.clone())
        {
            self.select_note(&first);
        }
    }

    pub(super) fn notes_shutdown(&mut self) {
        self.flush_note();
    }

    pub(super) fn note_palette_items(&self) -> Vec<Item> {
        if !self.cfg.notes.enabled {
            return Vec::new();
        }
        let cwd = self.focused_cwd();
        let mut items = vec![
            Item {
                choice: Choice::NoteNew(true),
                title: t("notes.new_project").into(),
                detail: cwd.as_deref().map(short_path).unwrap_or_default(),
                cat: "cat.notes",
            },
            Item {
                choice: Choice::NoteNew(false),
                title: t("notes.new_global").into(),
                detail: short_path(&notes::global_notes_dir()),
                cat: "cat.notes",
            },
        ];
        for n in notes::list_notes(cwd.as_deref()) {
            let scope = match n.scope {
                NoteScope::Project => t("notes.scope_project"),
                NoteScope::RepoShared => t("notes.scope_repo"),
                NoteScope::Global => t("notes.scope_global"),
            };
            items.push(Item {
                choice: Choice::NoteOpen(n.path),
                title: n.title,
                detail: if n.preview.is_empty() { scope.into() } else { format!("{scope} · {}", n.preview) },
                cat: "cat.notes",
            });
        }
        items
    }

    pub(super) fn start_new_note(&mut self, project: bool) {
        if !self.cfg.notes.enabled {
            return;
        }
        self.notes.open = true;
        self.inspector_tab = InspectorTab::Notes;
        self.refresh_notes_list(true);
        self.notes.creating = Some((if project { NoteScope::Project } else { NoteScope::Global }, String::new(), true));
    }

    pub(super) fn flush_note(&mut self) {
        if self.notes.dirty_since.take().is_some()
            && let Some(path) = &self.notes.selected
        {
            let _ = notes::save_note(path, &self.notes.content);
        }
    }

    fn select_note(&mut self, path: &std::path::Path) {
        if self.notes.selected.as_deref() != Some(path) {
            self.flush_note();
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        self.notes.selected = Some(path.to_path_buf());
        self.notes.content = text;
        self.notes.dirty_since = None;
        self.notes.confirm_delete = false;
    }

    pub(super) fn refresh_notes_list(&mut self, force: bool) {
        let cwd = self.focused_cwd();
        let cwd_changed = cwd != self.notes.last_cwd;
        let due = force || cwd_changed || self.notes.last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
        if !due {
            return;
        }
        self.notes.last_cwd = cwd.clone();
        self.notes.last_scan = Some(Instant::now());
        self.notes.list = notes::list_notes(cwd.as_deref());
        if let Some(sel) = &self.notes.selected
            && !sel.is_file()
        {
            self.notes.selected = self.notes.list.first().map(|n| n.path.clone());
            if let Some(first) = self.notes.selected.clone() {
                self.notes.content = std::fs::read_to_string(first).unwrap_or_default();
            } else {
                self.notes.content.clear();
            }
        }
    }

    pub(super) fn notes_body(&mut self, ui: &mut egui::Ui) {
        self.refresh_notes_list(false);
        if self.notes.dirty_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(400)) {
            self.flush_note();
            self.refresh_notes_list(true);
        } else if self.notes.dirty_since.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(420));
        }

        let (text_col, muted, accent, surface) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface);
        let danger = self.kit().danger;
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);

        let mut close_panel = false;
        let mut pick_path: Option<PathBuf> = None;
        let mut create_req: Option<(NoteScope, String)> = None;
        let mut delete_selected = false;
        let mut paste_cmd: Option<String> = None;
        let mut copy_cmd: Option<String> = None;
        let mut toggle_line: Option<usize> = None;

        // Cabecera del panel de Notas.
        egui::Frame::new().fill(self.ui.chrome).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(ui_kit::bold(t("notes.title"), ui_kit::TEXT_TITLE).color(text_col));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(RichText::new("×").size(13.0).color(muted)).on_hover_text(t("review.close")).clicked() {
                        close_panel = true;
                    }
                    let mode_label = if self.notes.editing { t("notes.view_mode") } else { t("notes.edit_mode") };
                    if self.notes.selected.is_some() && ui.button(RichText::new(mode_label).size(ui_kit::TEXT_BODY)).clicked() {
                        self.notes.editing = !self.notes.editing;
                        if !self.notes.editing {
                            self.flush_note();
                            self.refresh_notes_list(true);
                        }
                    }
                    if ui.button(RichText::new(t("notes.add_global")).size(ui_kit::TEXT_BODY)).clicked() {
                        self.notes.creating = Some((NoteScope::Global, String::new(), true));
                    }
                    if ui.button(RichText::new(t("notes.add_project")).size(ui_kit::TEXT_BODY)).clicked() {
                        self.notes.creating = Some((NoteScope::Project, String::new(), true));
                    }
                });
            });

            // Cuadro rápido para crear una nota nueva (pide el foco una única vez al abrirse).
            if let Some((scope, mut name, mut focus_once)) = self.notes.creating.clone() {
                ui.add_space(6.0);
                let hint = match scope {
                    NoteScope::Project | NoteScope::RepoShared => t("notes.name_project_hint"),
                    NoteScope::Global => t("notes.name_global_hint"),
                };
                let mut cancel = false;
                let mut submit = false;
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 120.0).max(80.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut name)
                            .id(Id::unique("notes-create-input"))
                            .desired_width(w)
                            .hint_text(hint),
                    );
                    if focus_once {
                        resp.request_focus();
                        focus_once = false;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    if resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        cancel = true;
                    }
                    if ui.button(RichText::new(t("notes.create_ok")).size(ui_kit::TEXT_BODY)).clicked() {
                        submit = true;
                    }
                    if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                        cancel = true;
                    }
                });
                if cancel {
                    self.notes.creating = None;
                } else if submit {
                    self.notes.creating = None;
                    create_req = Some((scope, name));
                } else {
                    self.notes.creating = Some((scope, name, focus_once));
                }
            }

            // Filtro y pestañas de notas disponibles.
            if self.notes.list.len() > 3 || !self.notes.filter.is_empty() {
                ui.add_space(5.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.notes.filter)
                        .desired_width(ui.available_width())
                        .font(FontId::proportional(ui_kit::TEXT_SMALL))
                        .hint_text(t("notes.search_hint")),
                );
            }
            if !self.notes.list.is_empty() {
                ui.add_space(5.0);
                let q = self.notes.filter.trim().to_lowercase();
                egui::ScrollArea::horizontal().id_salt("notes-chips").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for n in &self.notes.list {
                            if !q.is_empty() && !n.title.to_lowercase().contains(&q) && !n.preview.to_lowercase().contains(&q) {
                                continue;
                            }
                            let active = self.notes.selected.as_ref() == Some(&n.path);
                            let tag = match n.scope {
                                NoteScope::Project => "P",
                                NoteScope::RepoShared => "⎇",
                                NoteScope::Global => "G",
                            };
                            let label = format!("[{tag}] {}", truncate(&n.title, 20));
                            let fill = if active { surface } else { Color32::TRANSPARENT };
                            let col = if active { text_col } else { muted };
                            if ui
                                .add(egui::Button::new(RichText::new(label).size(ui_kit::TEXT_SMALL).color(col)).fill(fill))
                                .on_hover_text(short_path(&n.path))
                                .clicked()
                            {
                                pick_path = Some(n.path.clone());
                            }
                        }
                    });
                });
            }
        });

        ui.separator();

        // Cuerpo de la nota seleccionada.
        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg).inner_margin(Margin::symmetric(12, 10))).show(
            ui,
            |ui| {
                let Some(sel_path) = self.notes.selected.clone() else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(36.0);
                        ui.label(RichText::new(t("notes.empty")).size(ui_kit::TEXT_LEAD).color(muted));
                    });
                    return;
                };

                if self.notes.editing {
                    egui::ScrollArea::vertical().id_salt("notes-editor").auto_shrink([false, false]).show(ui, |ui| {
                        let edit = egui::TextEdit::multiline(&mut self.notes.content)
                            .id(Id::unique("notes-body-editor"))
                            .font(FontId::monospace(ui_kit::TEXT_BODY))
                            .desired_width(ui.available_width())
                            .desired_rows(22)
                            .frame(egui::Frame::NONE);
                        if ui.add(edit).changed() {
                            self.notes.dirty_since = Some(Instant::now());
                        }
                    });
                } else {
                    let tasks = notes::extract_tasks(&self.notes.content);
                    let blocks = notes::extract_code_blocks(&self.notes.content);
                    egui::ScrollArea::vertical().id_salt("notes-reader").auto_shrink([false, false]).show(ui, |ui| {
                        // Checklist rápido arriba cuando la nota tiene pasos `- [ ]`.
                        if !tasks.is_empty() {
                            let done = tasks.iter().filter(|t| t.checked).count();
                            egui::Frame::new().fill(surface).corner_radius(radius).inner_margin(Margin::symmetric(10, 8)).show(
                                ui,
                                |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        ui_kit::bold(
                                            tf(
                                                "notes.checklist",
                                                &[("done", &done.to_string()), ("all", &tasks.len().to_string())],
                                            ),
                                            11.0,
                                        )
                                        .color(accent),
                                    );
                                    ui.add_space(4.0);
                                    for item in &tasks {
                                        let mut checked = item.checked;
                                        let text = if checked {
                                            RichText::new(&item.text).size(ui_kit::TEXT_BODY).color(muted).strikethrough()
                                        } else {
                                            RichText::new(&item.text).size(ui_kit::TEXT_BODY).color(text_col)
                                        };
                                        if ui.checkbox(&mut checked, text).changed() {
                                            toggle_line = Some(item.line_idx);
                                        }
                                    }
                                },
                            );
                            ui.add_space(10.0);
                        }

                        ui.visuals_mut().override_text_color = Some(text_col);
                        egui_commonmark::CommonMarkViewer::new().default_implicit_uri_scheme("https://").show(
                            ui,
                            &mut self.notes.cache,
                            &self.notes.content,
                        );

                        // Bloques de comandos listos para pegar en el terminal o copiar.
                        if !blocks.is_empty() {
                            ui.add_space(12.0);
                            ui.separator();
                            ui.add_space(6.0);
                            ui.label(ui_kit::bold(t("notes.commands"), ui_kit::TEXT_SMALL).color(muted));
                            ui.add_space(4.0);
                            for b in &blocks {
                                egui::Frame::new()
                                    .fill(surface)
                                    .corner_radius(radius)
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&b.code).size(ui_kit::TEXT_SMALL).monospace().color(text_col),
                                            )
                                            .wrap(),
                                        );
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            if ui.button(RichText::new(t("notes.paste_pane")).size(ui_kit::TEXT_SMALL)).clicked()
                                            {
                                                paste_cmd = Some(b.code.clone());
                                            }
                                            if ui.button(RichText::new(t("reader.copy")).size(ui_kit::TEXT_SMALL)).clicked() {
                                                copy_cmd = Some(b.code.clone());
                                            }
                                        });
                                    });
                                ui.add_space(6.0);
                            }
                        }

                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new(t("notes.open_file")).size(ui_kit::TEXT_SMALL).color(muted)).clicked() {
                                platform::open(&sel_path.to_string_lossy());
                            }
                            if !self.notes.confirm_delete {
                                if ui.button(RichText::new(t("notes.delete")).size(ui_kit::TEXT_SMALL).color(muted)).clicked() {
                                    self.notes.confirm_delete = true;
                                }
                            } else {
                                if ui
                                    .button(RichText::new(t("notes.delete_confirm")).size(ui_kit::TEXT_SMALL).color(danger))
                                    .clicked()
                                {
                                    delete_selected = true;
                                }
                                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_SMALL)).clicked() {
                                    self.notes.confirm_delete = false;
                                }
                            }
                        });
                    });
                }
            },
        );

        if let Some(line_idx) = toggle_line
            && let Some(updated) = notes::toggle_task_line(&self.notes.content, line_idx)
        {
            self.notes.content = updated;
            self.notes.dirty_since = Some(Instant::now());
            self.flush_note();
        }
        if let Some((scope, title)) = create_req {
            let cwd = self.focused_cwd();
            match notes::create_note(&title, scope, cwd.as_deref()) {
                Ok(path) => {
                    self.refresh_notes_list(true);
                    self.select_note(&path);
                    self.notes.editing = true;
                }
                Err(e) => self.toast(e),
            }
        }
        if let Some(p) = pick_path {
            self.select_note(&p);
        }
        if delete_selected && let Some(p) = self.notes.selected.take() {
            let _ = std::fs::remove_file(p);
            self.notes.confirm_delete = false;
            self.refresh_notes_list(true);
            if let Some(next) = self.notes.list.first().map(|n| n.path.clone()) {
                self.select_note(&next);
            } else {
                self.notes.content.clear();
            }
        }
        if let Some(code) = paste_cmd
            && let Some(id) = self.focused_id()
        {
            let is_shell = self.panes.get(&id).is_some_and(|p| !p.mode().contains(TermMode::BRACKETED_PASTE));
            let shell_lines = self.cfg.security.confirm_multiline_paste && is_shell && code.contains('\n');
            self.paste_guarded(id, code, shell_lines);
            self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
        }
        if let Some(code) = copy_cmd
            && self.copy_guarded(code)
        {
            self.toast(t("reader.copied"));
        }
        if close_panel {
            self.flush_note();
            self.notes.open = false;
            self.notes.creating = None;
            self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
        }
    }
}
