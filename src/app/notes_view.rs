//! Panel lateral de Notas: procesos, checklists interactivos (`- [ ]`) y bloques de comandos listos
//! para pegar en el panel activo, guardados como archivos `.md` locales (por proyecto o generales).
//!
//! Es un `Feature`: no toca `App`. Pega, copia, devuelve el foco al terminal y trae su pestaña al
//! frente con `Request`s; si comparte el panel con otro, `App::toggle_notes` (en
//! `workspace_view.rs`) decide si traerla al frente o cerrarla.

use std::path::Path;

use super::feature::{Feature, Request, Services};
use super::*;
use crate::dock::Panel;
use crate::notes::{self, NoteMeta, NoteScope};

#[derive(Default)]
pub(super) struct Notes {
    open: bool,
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

impl Feature for Notes {
    fn shutdown(&mut self) {
        self.flush();
    }
}

/// Las entradas de notas de la paleta (`⌘P`): crear una de proyecto o general, y abrir cada nota.
pub(super) fn palette_items(cfg: &Config, cwd: Option<&Path>) -> Vec<Item> {
    if !cfg.notes.enabled {
        return Vec::new();
    }
    let mut items = vec![
        Item {
            choice: Choice::NoteNew(true),
            title: t("notes.new_project").into(),
            detail: cwd.map(short_path).unwrap_or_default(),
            cat: "cat.notes",
        },
        Item {
            choice: Choice::NoteNew(false),
            title: t("notes.new_global").into(),
            detail: short_path(&notes::global_notes_dir()),
            cat: "cat.notes",
        },
    ];
    for n in notes::list_notes(cwd) {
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

impl Notes {
    pub(super) fn shown(&self, cfg: &Config) -> bool {
        cfg.notes.enabled && self.open
    }

    pub(super) fn toggle(&mut self, cx: &mut Services) {
        if !cx.cfg.notes.enabled {
            return;
        }
        if self.open {
            self.flush();
            self.open = false;
            self.creating = None;
            cx.request(Request::FocusTerminal);
        } else {
            self.open(cx, None);
        }
    }

    pub(super) fn open(&mut self, cx: &mut Services, target: Option<PathBuf>) {
        if !cx.cfg.notes.enabled {
            return;
        }
        self.open = true;
        cx.request(Request::DockFront(Panel::Notes));
        self.refresh_list(cx.focused_cwd().as_deref(), true);
        if let Some(p) = target {
            self.select(&p);
        } else if self.selected.is_none()
            && let Some(first) = self.list.first().map(|n| n.path.clone())
        {
            self.select(&first);
        }
    }

    pub(super) fn start_new(&mut self, cx: &mut Services, project: bool) {
        if !cx.cfg.notes.enabled {
            return;
        }
        self.open = true;
        cx.request(Request::DockFront(Panel::Notes));
        self.refresh_list(cx.focused_cwd().as_deref(), true);
        self.creating = Some((if project { NoteScope::Project } else { NoteScope::Global }, String::new(), true));
    }

    fn flush(&mut self) {
        if self.dirty_since.take().is_some()
            && let Some(path) = &self.selected
        {
            let _ = notes::save_note(path, &self.content);
        }
    }

    fn select(&mut self, path: &Path) {
        if self.selected.as_deref() != Some(path) {
            self.flush();
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        self.selected = Some(path.to_path_buf());
        self.content = text;
        self.dirty_since = None;
        self.confirm_delete = false;
    }

    fn refresh_list(&mut self, cwd: Option<&Path>, force: bool) {
        let cwd_changed = cwd != self.last_cwd.as_deref();
        let due = force || cwd_changed || self.last_scan.is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
        if !due {
            return;
        }
        self.last_cwd = cwd.map(Path::to_path_buf);
        self.last_scan = Some(Instant::now());
        self.list = notes::list_notes(cwd);
        if let Some(sel) = &self.selected
            && !sel.is_file()
        {
            self.selected = self.list.first().map(|n| n.path.clone());
            if let Some(first) = self.selected.clone() {
                self.content = std::fs::read_to_string(first).unwrap_or_default();
            } else {
                self.content.clear();
            }
        }
    }

    pub(super) fn body(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        let cwd = cx.focused_cwd();
        let cwd = cwd.as_deref();
        self.refresh_list(cwd, false);
        if self.dirty_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(400)) {
            self.flush();
            self.refresh_list(cwd, true);
        } else if self.dirty_since.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(420));
        }

        let (text_col, muted, accent, surface) = (cx.look.text, cx.look.muted, cx.look.accent, cx.look.surface);
        let danger = cx.kit().danger;
        let radius = CornerRadius::same(cx.cfg.ui.corner_radius);
        let (chrome, page_bg) = (cx.look.chrome, cx.theme.bg);

        let mut close_panel = false;
        let mut pick_path: Option<PathBuf> = None;
        let mut create_req: Option<(NoteScope, String)> = None;
        let mut delete_selected = false;
        let mut paste_cmd: Option<String> = None;
        let mut copy_cmd: Option<String> = None;
        let mut toggle_line: Option<usize> = None;

        // Cabecera del panel de Notas.
        egui::Frame::new().fill(chrome).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(ui_kit::bold(t("notes.title"), ui_kit::TEXT_TITLE).color(text_col));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(RichText::new("×").size(13.0).color(muted)).on_hover_text(t("review.close")).clicked() {
                        close_panel = true;
                    }
                    let mode_label = if self.editing { t("notes.view_mode") } else { t("notes.edit_mode") };
                    if self.selected.is_some() && ui.button(RichText::new(mode_label).size(ui_kit::TEXT_BODY)).clicked() {
                        self.editing = !self.editing;
                        if !self.editing {
                            self.flush();
                            self.refresh_list(cwd, true);
                        }
                    }
                    if ui.button(RichText::new(t("notes.add_global")).size(ui_kit::TEXT_BODY)).clicked() {
                        self.creating = Some((NoteScope::Global, String::new(), true));
                    }
                    if ui.button(RichText::new(t("notes.add_project")).size(ui_kit::TEXT_BODY)).clicked() {
                        self.creating = Some((NoteScope::Project, String::new(), true));
                    }
                });
            });

            // Cuadro rápido para crear una nota nueva (pide el foco una única vez al abrirse).
            if let Some((scope, mut name, mut focus_once)) = self.creating.clone() {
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
                    self.creating = None;
                } else if submit {
                    self.creating = None;
                    create_req = Some((scope, name));
                } else {
                    self.creating = Some((scope, name, focus_once));
                }
            }

            // Filtro y pestañas de notas disponibles.
            if self.list.len() > 3 || !self.filter.is_empty() {
                ui.add_space(5.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .desired_width(ui.available_width())
                        .font(FontId::proportional(ui_kit::TEXT_SMALL))
                        .hint_text(t("notes.search_hint")),
                );
            }
            if !self.list.is_empty() {
                ui.add_space(5.0);
                let q = self.filter.trim().to_lowercase();
                egui::ScrollArea::horizontal().id_salt("notes-chips").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for n in &self.list {
                            if !q.is_empty() && !n.title.to_lowercase().contains(&q) && !n.preview.to_lowercase().contains(&q) {
                                continue;
                            }
                            let active = self.selected.as_ref() == Some(&n.path);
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
        egui::CentralPanel::default().frame(egui::Frame::new().fill(page_bg).inner_margin(Margin::symmetric(12, 10))).show(
            ui,
            |ui| {
                let Some(sel_path) = self.selected.clone() else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(36.0);
                        ui.label(RichText::new(t("notes.empty")).size(ui_kit::TEXT_LEAD).color(muted));
                    });
                    return;
                };

                if self.editing {
                    egui::ScrollArea::vertical().id_salt("notes-editor").auto_shrink([false, false]).show(ui, |ui| {
                        let edit = egui::TextEdit::multiline(&mut self.content)
                            .id(Id::unique("notes-body-editor"))
                            .font(FontId::monospace(ui_kit::TEXT_BODY))
                            .desired_width(ui.available_width())
                            .desired_rows(22)
                            .frame(egui::Frame::NONE);
                        if ui.add(edit).changed() {
                            self.dirty_since = Some(Instant::now());
                        }
                    });
                } else {
                    let tasks = notes::extract_tasks(&self.content);
                    let blocks = notes::extract_code_blocks(&self.content);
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
                        egui_commonmark::CommonMarkViewer::new()
                            .default_implicit_uri_scheme("https://")
                            // egui_commonmark 0.27 deja las columnas de las tablas pegadas (0): el hueco de siempre.
                            .table_column_spacing(ui.spacing().item_spacing.x)
                            .show(ui, &mut self.cache, &self.content);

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
                            if !self.confirm_delete {
                                if ui.button(RichText::new(t("notes.delete")).size(ui_kit::TEXT_SMALL).color(muted)).clicked() {
                                    self.confirm_delete = true;
                                }
                            } else {
                                if ui
                                    .button(RichText::new(t("notes.delete_confirm")).size(ui_kit::TEXT_SMALL).color(danger))
                                    .clicked()
                                {
                                    delete_selected = true;
                                }
                                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_SMALL)).clicked() {
                                    self.confirm_delete = false;
                                }
                            }
                        });
                    });
                }
            },
        );

        if let Some(line_idx) = toggle_line
            && let Some(updated) = notes::toggle_task_line(&self.content, line_idx)
        {
            self.content = updated;
            self.dirty_since = Some(Instant::now());
            self.flush();
        }
        if let Some((scope, title)) = create_req {
            match notes::create_note(&title, scope, cwd) {
                Ok(path) => {
                    self.refresh_list(cwd, true);
                    self.select(&path);
                    self.editing = true;
                }
                Err(e) => cx.toast(e),
            }
        }
        if let Some(p) = pick_path {
            self.select(&p);
        }
        if delete_selected && let Some(p) = self.selected.take() {
            let _ = std::fs::remove_file(p);
            self.confirm_delete = false;
            self.refresh_list(cwd, true);
            if let Some(next) = self.list.first().map(|n| n.path.clone()) {
                self.select(&next);
            } else {
                self.content.clear();
            }
        }
        if let Some(code) = paste_cmd
            && let Some(id) = cx.focused
        {
            let is_shell = cx.panes.get(id).is_some_and(|p| !p.mode().contains(TermMode::BRACKETED_PASTE));
            let shell_lines = cx.cfg.security.confirm_multiline_paste && is_shell && code.contains('\n');
            cx.request(Request::Paste { pane: id, text: code, shell_lines });
            cx.request(Request::FocusTerminal);
        }
        if let Some(code) = copy_cmd {
            cx.request(Request::Copy(code));
        }
        if close_panel {
            self.flush();
            self.open = false;
            self.creating = None;
            cx.request(Request::FocusTerminal);
        }
    }
}
