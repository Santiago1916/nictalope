//! Flujos guardados en la barra ⌘P: el cuadro que pide los parámetros, el de guardar un comando
//! como flujo y la escritura en el panel enfocado.

use super::*;
use crate::workflows::{self, RunDialog, SaveDialog, Source, Workflow};

impl App {
    /// Los flujos (del repo del panel y tuyos) y sus acciones, para la barra.
    pub(super) fn workflow_items(&mut self, items: &mut Vec<Item>) {
        let cwd = self.focused_cwd();
        for w in self.workflows.list(cwd.as_deref()) {
            let mut detail = if w.description.is_empty() { w.template() } else { w.description.clone() };
            if w.source == Source::Project {
                detail = format!("{} · {detail}", t("wf.repo"));
            }
            let title = if w.tags.is_empty() { w.name.clone() } else { format!("{} #{}", w.name, w.tags.join(" #")) };
            items.push(Item { choice: Choice::Workflow(Box::new(w.clone())), title, detail, cat: "cat.workflow" });
        }
        items.push(Item {
            choice: Choice::SaveWorkflow,
            title: t("act.save_workflow").into(),
            detail: String::new(),
            cat: "cat.action",
        });
        items.push(Item {
            choice: Choice::OpenWorkflows,
            title: t("act.open_workflows").into(),
            detail: short_path(&workflows::user_dir()),
            cat: "cat.action",
        });
    }

    /// Eligió un flujo: si tiene parámetros se piden; si no, se escribe directo.
    pub(super) fn start_workflow(&mut self, w: Workflow) {
        let Some(pane) = self.focused_id() else { return };
        let dialog = RunDialog::new(w, pane);
        if dialog.values.is_empty() {
            let text = dialog.rendered();
            self.type_workflow(pane, &text, dialog.workflow.confirm);
        } else {
            self.workflows.run = Some(dialog);
        }
    }

    /// Escribe el comando en el panel (pegado, para que un salto de línea no lo ejecute) y, si el
    /// flujo no pide confirmación, manda el Enter aparte.
    /// Si trae un secreto, antes pregunta (la guardia de secretos).
    pub(super) fn type_workflow(&mut self, pane: PaneId, text: &str, confirm: bool) {
        if !self.panes.contains_key(&pane) {
            return;
        }
        let held = if confirm { self.hold_paste(pane, text) } else { self.hold_send(vec![pane], text, None) };
        if held {
            self.focus_pane(pane);
            return;
        }
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.paste(text);
        if !confirm {
            self.orch.outbox.enter_at(pane, Instant::now() + Duration::from_millis(150));
        }
        self.focus_pane(pane);
    }

    /// Abre la carpeta de tus flujos (la crea con un ejemplo si no existe).
    pub(super) fn open_workflows_dir(&mut self) {
        let dir = workflows::user_dir();
        if !dir.exists() {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("ejemplo.toml"), EXAMPLE);
        }
        self.workflows.invalidate();
        platform::open(&dir.to_string_lossy());
    }

    /// «Guardar como flujo»: con lo seleccionado en el panel o el último comando del historial.
    pub(super) fn open_save_workflow(&mut self) {
        let selected = self.focused_id().and_then(|id| self.panes.get(&id)).and_then(|p| p.selection_text());
        let command = selected
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(workflows::last_history_command)
            .unwrap_or_default();
        let repo = self.focused_cwd().as_deref().and_then(crate::review::repo_root);
        self.workflows.save = Some(SaveDialog { command, repo, focus: true, ..Default::default() });
    }

    pub(super) fn workflow_modals(&mut self, ui: &mut egui::Ui) {
        self.run_modal(ui);
        self.save_modal(ui);
    }

    fn run_modal(&mut self, ui: &mut egui::Ui) {
        let Some(mut d) = self.workflows.run.take() else { return };
        let mut done = None;
        let frame = self.modal_frame(false);
        let (text, muted, accent) = (self.ui.text, self.ui.muted, self.ui.accent);
        let resp = egui::Modal::new(Id::unique("workflow-run")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(480.0);
            ui.label(ui_kit::bold(format!("▶ {}", d.workflow.name), ui_kit::TEXT_HEADING).color(text));
            if !d.workflow.description.is_empty() {
                ui.label(RichText::new(&d.workflow.description).size(ui_kit::TEXT_SMALL).color(muted));
            }
            ui.add_space(8.0);
            let focus = std::mem::take(&mut d.focus);
            for (i, (param, value)) in d.values.iter_mut().enumerate() {
                let label = if param.description.is_empty() {
                    param.name.clone()
                } else {
                    format!("{} · {}", param.name, param.description)
                };
                ui.label(RichText::new(label).size(ui_kit::TEXT_SMALL).color(muted));
                let r = ui.add(egui::TextEdit::singleline(value).hint_text(&param.name).desired_width(f32::INFINITY));
                if focus && i == 0 {
                    r.request_focus();
                }
            }
            ui.add_space(8.0);
            ui.label(RichText::new(t("wf.preview")).size(ui_kit::TEXT_TINY).color(muted));
            egui::Frame::new().fill(self.theme.bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(d.rendered()).monospace().size(ui_kit::TEXT_BODY).color(self.theme.fg));
                },
            );
            ui.add_space(4.0);
            let hint = if d.workflow.confirm { t("wf.hint_confirm") } else { t("wf.hint_run") };
            ui.label(RichText::new(hint).size(ui_kit::TEXT_TINY).color(muted));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ok = if d.workflow.confirm { t("wf.write") } else { t("wf.run") };
                let btn = egui::Button::new(RichText::new(ok).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(accent)))
                    .fill(accent);
                // Enter se consume: si no, también llegaría al panel, que recupera el foco en este cuadro.
                let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                if ui.add(btn).clicked() || enter {
                    done = Some(true);
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    done = Some(false);
                }
            });
        });
        if resp.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => {
                let text = d.rendered();
                self.type_workflow(d.pane, &text, d.workflow.confirm);
            }
            Some(false) => {}
            None => self.workflows.run = Some(d),
        }
    }

    fn save_modal(&mut self, ui: &mut egui::Ui) {
        let Some(mut d) = self.workflows.save.take() else { return };
        let mut done = None;
        let frame = self.modal_frame(false);
        let (text, muted) = (self.ui.text, self.ui.muted);
        let resp = egui::Modal::new(Id::unique("workflow-save")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(480.0);
            ui.label(ui_kit::bold(format!("+ {}", t("wf.save_title")), ui_kit::TEXT_HEADING).color(text));
            ui.label(RichText::new(t("wf.save_body")).size(ui_kit::TEXT_SMALL).color(muted));
            ui.add_space(8.0);
            ui.label(RichText::new(t("wf.name")).size(ui_kit::TEXT_SMALL).color(muted));
            let r = ui.add(egui::TextEdit::singleline(&mut d.name).hint_text(t("wf.name_hint")).desired_width(f32::INFINITY));
            if std::mem::take(&mut d.focus) {
                r.request_focus();
            }
            ui.label(RichText::new(t("wf.description")).size(ui_kit::TEXT_SMALL).color(muted));
            ui.add(egui::TextEdit::singleline(&mut d.description).desired_width(f32::INFINITY));
            ui.label(RichText::new(t("wf.command")).size(ui_kit::TEXT_SMALL).color(muted));
            ui.add(
                egui::TextEdit::multiline(&mut d.command)
                    .font(FontId::monospace(ui_kit::TEXT_BODY))
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            let params = workflows::params_in(&d.command);
            if !params.is_empty() {
                ui.label(
                    RichText::new(tf("wf.params", &[("names", &params.join(", "))]))
                        .size(ui_kit::TEXT_TINY)
                        .color(self.ui.accent),
                );
            }
            if d.repo.is_some() {
                self.kit().toggle(ui, &mut d.in_repo, t("wf.in_repo"), None);
            }
            if let Some(e) = &d.error {
                self.kit().error(ui, e);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new(t("wf.save")).size(ui_kit::TEXT_BODY)).fill(lift(self.ui.surface, 0.05)))
                    .clicked()
                {
                    done = Some(true);
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    done = Some(false);
                }
            });
        });
        if resp.should_close() && done.is_none() {
            done = Some(false);
        }
        match done {
            Some(true) => {
                let dir = match (&d.repo, d.in_repo) {
                    (Some(repo), true) => repo.join(".nictalope/workflows"),
                    _ => workflows::user_dir(),
                };
                match workflows::save(&dir, &d.name, &d.description, &d.command) {
                    Ok(path) => {
                        self.workflows.invalidate();
                        self.toast(tf("wf.saved", &[("path", &short_path(&path))]));
                    }
                    Err(e) => {
                        d.error = Some(tf("wf.error", &[("e", &e)]));
                        self.workflows.save = Some(d);
                    }
                }
            }
            Some(false) => {}
            None => self.workflows.save = Some(d),
        }
    }
}

/// Lo que se escribe la primera vez que abres la carpeta de flujos.
const EXAMPLE: &str = r#"# Un flujo por archivo (o varios con [[workflows]]). Formato completo en docs/WORKFLOWS.md.
name = "Nueva rama desde develop"
description = "Trae develop y crea la rama"
steps = ["git fetch origin", "git switch -c {{rama}} origin/develop"]
# true: se escribe en el panel y lo ejecutas tú con Enter. false: se ejecuta solo.
confirm = true
tags = ["git"]

[[arguments]]
name = "rama"
description = "Nombre de la rama"
default = "feat/"
"#;
