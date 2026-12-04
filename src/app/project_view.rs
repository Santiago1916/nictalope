//! Layouts por proyecto en la interfaz: la tarjeta «este repo trae un layout», el diálogo para
//! confiar en el `.nictalope.toml` (con los comandos a la vista) y el armado de pestañas y splits.

use super::*;
use crate::project::{self, PaneSpec, ProjectLayout, Trust};

/// Lo que se sabe del layout de la carpeta del panel enfocado.
pub(super) struct LayoutHere {
    cwd: PathBuf,
    checked: Instant,
    found: Option<Found>,
}

struct Found {
    root: PathBuf,
    name: String,
    panes: usize,
    tabs: usize,
}

impl App {
    /// Abre el layout del proyecto de `cwd`: directo si ya lo confiaste, si no pregunta.
    pub(super) fn open_project_layout(&mut self, cwd: Option<PathBuf>) {
        let Some(file) = cwd.as_deref().and_then(project::find) else {
            self.toast(t("layout.none"));
            return;
        };
        // El error del archivo queda en la barra de estado hasta que lo arregles y lo vuelvas a abrir.
        if self.error.is_some() && self.error == self.orch.layout_error {
            self.error = None;
        }
        match project::load(&file) {
            Ok(l) => match project::trust(&l) {
                Trust::Trusted => self.spawn_layout(&l),
                trust => self.orch.trust = Some((l, trust)),
            },
            Err(e) => {
                self.toast(e.clone());
                self.orch.layout_error = Some(e.clone());
                self.error = Some(e);
            }
        }
    }

    pub(super) fn accept_layout_trust(&mut self) {
        if let Some((l, _)) = self.orch.trust.take() {
            project::set_trusted(&l);
            self.spawn_layout(&l);
        }
    }

    /// Una pestaña por `[[tab]]`, con sus splits; la primera nueva queda activa.
    fn spawn_layout(&mut self, l: &ProjectLayout) {
        let first_new = self.tabs.len();
        let mut opened = 0;
        let area = self.last_area;
        for plan in &l.tabs {
            let mut focus = None;
            // Cada panel arranca con el tamaño de su parte del área (el agente no se redibuja de entrada).
            let root = project::build_tree(plan, area, &mut |s: &PaneSpec, rect: Rect| {
                let cwd = if s.cwd.is_dir() {
                    s.cwd.clone()
                } else {
                    self.toast(tf("layout.missing_cwd", &[("p", &short_path(&s.cwd))]));
                    l.root.clone()
                };
                let id = self.spawn_pane(Some(cwd), s.command.as_deref(), self.grid_size(rect), s.profile.clone())?;
                opened += 1;
                if s.focus {
                    focus = Some(id);
                }
                Some(id)
            });
            if let Some(root) = root {
                let first = leaves(&root)[0];
                self.tabs.push(Tab { root, focused: focus.unwrap_or(first) });
            }
        }
        // Ya abierto: la tarjeta «este repo trae un layout» no hace falta en esta ejecución.
        self.orch.dismissed.push(l.root.clone());
        if self.tabs.len() > first_new {
            self.active = first_new;
            let id = self.tabs[first_new].focused;
            self.focus_pane(id);
            self.toast(tf("layout.opened", &[("n", &opened.to_string())]));
        }
    }

    /// Mira (cuando cambia la carpeta del panel enfocado, o cada pocos segundos) si hay un layout.
    fn refresh_layout_here(&mut self) {
        let Some(cwd) = self.focused_cwd() else {
            self.orch.here = None;
            return;
        };
        let fresh = self.orch.here.as_ref().is_some_and(|h| h.cwd == cwd && h.checked.elapsed() < Duration::from_secs(5));
        if fresh {
            return;
        }
        let found = project::find(&cwd).and_then(|f| project::load(&f).ok()).map(|l| Found {
            name: l.root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| short_path(&l.root)),
            panes: l.tabs.iter().map(|p| p.panes().len()).sum(),
            tabs: l.tabs.len(),
            root: l.root,
        });
        self.orch.here = Some(LayoutHere { cwd, checked: Instant::now(), found });
    }

    /// Tarjeta del sidebar: el repo del panel enfocado trae un layout y se abre con un clic.
    pub(super) fn layout_card(&mut self, ui: &mut egui::Ui) {
        self.refresh_layout_here();
        let Some(f) = self.orch.here.as_ref().and_then(|h| h.found.as_ref()) else { return };
        if self.orch.dismissed.contains(&f.root) {
            return;
        }
        let (title, body, root) = (
            tf("layout.card", &[("name", &f.name)]),
            tf("layout.card_body", &[("n", &f.panes.to_string()), ("tabs", &f.tabs.to_string())]),
            f.root.clone(),
        );
        let (mut open, mut close) = (false, false);
        self.kit().side_card(self.ui.accent.gamma_multiply(0.4)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(ui_kit::bold(format!("▦  {title}"), ui_kit::TEXT_SMALL).color(self.ui.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.kit().dismiss_button(ui, t("a11y.close")) {
                        close = true;
                    }
                });
            });
            ui.label(RichText::new(body).size(ui_kit::TEXT_TINY).color(self.ui.muted));
            ui.add_space(4.0);
            let btn = egui::Button::new(
                RichText::new(t("layout.open")).size(ui_kit::TEXT_BODY).color(crate::ui_kit::ink_on(self.ui.accent)),
            )
            .fill(self.ui.accent)
            .min_size(vec2(ui.available_width(), 22.0));
            if ui.add(btn).clicked() {
                open = true;
            }
        });
        ui.add_space(6.0);
        if close {
            self.orch.dismissed.push(root);
        } else if open {
            let cwd = self.focused_cwd();
            self.open_project_layout(cwd);
        }
    }

    /// Antes de correr comandos que vienen con un repo: cuáles son, en qué carpeta y con qué perfil.
    pub(super) fn layout_trust_ui(&mut self, ui: &mut egui::Ui) {
        let Some((l, trust)) = self.orch.trust.take() else { return };
        let name = l.root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| short_path(&l.root));
        let mut choice = None;
        let frame = self.modal_frame(trust == Trust::Changed);
        let resp = egui::Modal::new(Id::unique("layout-trust")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(520.0);
            ui.label(ui_kit::bold(tf("layout.trust_title", &[("name", &name)]), ui_kit::TEXT_HEADING).color(self.ui.text));
            ui.label(RichText::new(short_path(&l.file)).size(ui_kit::TEXT_SMALL).monospace().color(self.ui.muted));
            ui.add_space(4.0);
            ui.label(RichText::new(t("layout.trust_body")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            if trust == Trust::Changed {
                ui.label(RichText::new(t("layout.changed")).size(ui_kit::TEXT_SMALL).color(self.kit().danger));
            }
            ui.add_space(8.0);
            egui::Frame::new().fill(self.theme.bg).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for (i, plan) in l.tabs.iter().enumerate() {
                            ui.label(
                                RichText::new(tf("layout.tab", &[("n", &(i + 1).to_string())]))
                                    .size(ui_kit::TEXT_SMALL)
                                    .color(self.ui.muted),
                            );
                            for p in plan.panes() {
                                let rel = p
                                    .cwd
                                    .strip_prefix(&l.root)
                                    .ok()
                                    .map(|r| r.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let place = if rel.is_empty() { "./".to_string() } else { format!("./{rel}") };
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(place).monospace().size(ui_kit::TEXT_SMALL).color(self.ui.muted));
                                    let cmd = p
                                        .command
                                        .as_deref()
                                        .map(crate::verify::visible)
                                        .unwrap_or_else(|| format!("({})", t("broadcast.shell")));
                                    ui.label(
                                        RichText::new(format!("$ {cmd}"))
                                            .monospace()
                                            .size(ui_kit::TEXT_BODY)
                                            .color(self.theme.fg),
                                    );
                                    if let Some(prof) = &p.profile {
                                        ui.label(
                                            RichText::new(format!("· {prof}")).size(ui_kit::TEXT_TINY).color(self.ui.accent),
                                        );
                                    }
                                });
                            }
                            ui.add_space(4.0);
                        }
                        // Confiar en el archivo también deja correr su `[verify]`: que se vea.
                        if let Some(cmd) = &l.verify {
                            ui.label(RichText::new(t("verify.layout_line")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
                            let cmd = crate::verify::visible(cmd);
                            ui.label(RichText::new(format!("$ {cmd}")).monospace().size(ui_kit::TEXT_BODY).color(self.theme.fg));
                        }
                    });
                },
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new(t("layout.trust_ok")).size(ui_kit::TEXT_BODY))
                            .fill(lift(self.ui.surface, 0.05)),
                    )
                    .clicked()
                {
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
            Some(true) => {
                self.orch.trust = Some((l, trust));
                self.accept_layout_trust();
            }
            Some(false) => {}
            None => self.orch.trust = Some((l, trust)),
        }
    }
}
