//! Pestaña «Plugins» de ⚙ Ajustes: los instalados y los que vienen con la app (Playwright,
//! Archify), cada uno con su estado y los botones Instalar, Aprobar, Activar/Desactivar y Quitar,
//! y un acceso rápido a sus acciones. Lo que se hace aquí se aplica al momento (no espera a
//! «Guardar»). La lógica está en plugins.rs; aprobar y correr acciones es lo mismo que en ⌘P
//! (plugins_view.rs).

use super::*;
use crate::plugins::{Entry, State, TabOp};

/// Lo pedido en la pestaña (se aplica después de dibujar).
enum Todo {
    Ask(String, TabOp),
    Cancel,
    Install(String),
    Approve(String),
    Enable(String, bool),
    Remove(String),
    Run(String, usize),
    Details(String),
    Folder,
}

impl App {
    pub(super) fn settings_plugins(&mut self, ui: &mut egui::Ui) {
        let muted = self.ui.muted;
        ui.label(RichText::new(t("settings.plugins_hint")).size(11.0).color(muted));
        ui.add_space(6.0);
        let entries = crate::plugins::catalog(&self.plugins.list);
        let mut todo = None;
        if entries.is_empty() {
            ui.label(RichText::new(t("plugin.empty")).size(11.5).color(muted));
        }
        for e in &entries {
            self.plugin_card(ui, e, &mut todo);
            ui.add_space(8.0);
        }
        let r = ui.add(egui::Button::new(RichText::new(t("plugin.folder")).size(11.0).color(muted)).frame(false));
        if r.on_hover_text(short_path(&crate::plugins::dir())).clicked() {
            todo = Some(Todo::Folder);
        }
        ui.label(RichText::new(t("settings.plugins_cli")).size(10.5).color(muted));
        if let Some(todo) = todo {
            self.plugin_tab_do(todo);
        }
    }

    fn plugin_state_label(state: State) -> &'static str {
        match state {
            State::Available => t("plugin.st_available"),
            State::Broken => t("plugin.st_broken"),
            State::New => t("plugin.st_new"),
            State::Changed => t("plugin.st_changed"),
            State::Disabled => t("plugin.st_disabled"),
            State::Active => t("plugin.st_active"),
        }
    }

    fn plugin_card(&self, ui: &mut egui::Ui, e: &Entry, todo: &mut Option<Todo>) {
        let (text, muted, accent, surface, warn) =
            (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface, self.ui.working);
        let danger = Color32::from_rgb(229, 112, 122);
        let (state_color, attention) = match e.state {
            State::Active => (accent, false),
            State::New | State::Changed => (warn, true),
            State::Broken => (danger, true),
            State::Available | State::Disabled => (muted, false),
        };
        let confirm = self.plugins.tab_confirm.as_ref().filter(|(id, _)| *id == e.id).map(|(_, op)| *op);
        let open = self.plugins.tab_open.as_deref() == Some(e.id.as_str());
        let manifest = match &e.installed {
            Some(p) => p.manifest.clone(),
            None => crate::plugins::bundled(&e.id).map(|b| b.manifest()).unwrap_or_else(|| Err(String::new())),
        };
        let stroke = if attention { warn.gamma_multiply(0.6) } else { muted.gamma_multiply(0.25) };
        egui::Frame::new()
            .fill(lift(surface, 0.02))
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let state = Self::plugin_state_label(e.state);
                let version = manifest.as_ref().map(|m| m.version.clone()).unwrap_or_default();
                let summary = format!("{} {version}: {state}", e.id);
                a11y_view::name_node(ui.ctx(), ui.unique_id(), Some(Role::Group), || summary, None);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&e.id).size(13.0).strong().color(text));
                    if !version.is_empty() {
                        ui.label(RichText::new(&version).size(10.5).color(muted));
                    }
                    if e.bundled {
                        ui.label(RichText::new(t("plugin.bundled")).size(10.0).color(muted));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(state).size(11.0).color(state_color));
                    });
                });
                if !e.description.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&e.description).size(11.0).color(muted)).truncate())
                        .on_hover_text(&e.description);
                }
                if let (State::Broken, Err(err)) = (e.state, &manifest) {
                    ui.add(egui::Label::new(RichText::new(err).size(10.5).monospace().color(danger)).wrap());
                }
                ui.add_space(4.0);
                // Lo que espera confirmación: lo que va a poder hacer, y el sí.
                if let Some(op) = confirm {
                    self.plugin_confirm_box(ui, e, op, &manifest, todo);
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    let btn = |s: &str| egui::Button::new(RichText::new(s).size(11.5)).fill(lift(surface, 0.06));
                    match e.state {
                        State::Available => {
                            if ui.add(btn(t("plugin.install"))).clicked() {
                                *todo = Some(Todo::Ask(e.id.clone(), TabOp::Install));
                            }
                        }
                        State::New | State::Changed => {
                            if ui.add(btn(t("plugin.approve_dots"))).clicked() {
                                *todo = Some(Todo::Ask(e.id.clone(), TabOp::Approve));
                            }
                        }
                        State::Active => {
                            if ui.add(btn(t("plugin.disable"))).clicked() {
                                *todo = Some(Todo::Enable(e.id.clone(), false));
                            }
                        }
                        State::Disabled => {
                            if ui.add(btn(t("plugin.enable"))).clicked() {
                                *todo = Some(Todo::Enable(e.id.clone(), true));
                            }
                        }
                        State::Broken => {}
                    }
                    if e.update && ui.add(btn(t("plugin.update"))).on_hover_text(t("plugin.update_hint")).clicked() {
                        *todo = Some(Todo::Ask(e.id.clone(), TabOp::Install));
                    }
                    if e.installed.is_some() && ui.add(btn(t("plugin.remove"))).clicked() {
                        *todo = Some(Todo::Ask(e.id.clone(), TabOp::Remove));
                    }
                    if manifest.is_ok() {
                        let arrow = if open { "▾" } else { "▸" };
                        let r = ui.add(
                            egui::Button::new(RichText::new(format!("{arrow} {}", t("plugin.details"))).size(11.0).color(muted))
                                .frame(false),
                        );
                        a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || t("plugin.details").into(), Some(open));
                        if r.clicked() {
                            *todo = Some(Todo::Details(e.id.clone()));
                        }
                    }
                });
                // Acceso rápido a sus acciones (las mismas de ⌘P).
                if let (State::Active, Ok(m)) = (e.state, &manifest)
                    && !m.actions.is_empty()
                {
                    ui.add_space(4.0);
                    ui.label(RichText::new(t("plugin.actions")).size(10.5).color(muted));
                    ui.horizontal_wrapped(|ui| {
                        for (i, a) in m.actions.iter().enumerate() {
                            let title = a.title.split_once(": ").map(|(_, rest)| rest).unwrap_or(&a.title);
                            let r = ui.add(egui::Button::new(RichText::new(title).size(11.0)).fill(lift(surface, 0.04)));
                            let detail = if a.is_prompt() { &a.prompt } else { &a.command };
                            if r.on_hover_text(detail).clicked() {
                                *todo = Some(Todo::Run(e.id.clone(), i));
                            }
                        }
                    });
                }
                if open && let (Some(p), Ok(m)) = (&e.installed, &manifest) {
                    ui.add_space(6.0);
                    self.plugin_commands_ui(ui, p, m);
                    ui.label(RichText::new(short_path(&p.dir)).size(10.0).color(muted));
                } else if open && let Ok(m) = &manifest {
                    ui.add_space(6.0);
                    self.plugin_bundled_commands(ui, m);
                }
            });
    }

    /// Lo que va a poder hacer un plugin que todavía no está instalado (no tiene carpeta).
    fn plugin_bundled_commands(&self, ui: &mut egui::Ui, m: &crate::plugins::Manifest) {
        let p = crate::plugins::Plugin {
            id: m.name.clone(),
            dir: crate::plugins::dir().join(&m.name),
            manifest: Ok(m.clone()),
            hash: String::new(),
            trust: crate::plugins::Trust::New,
            enabled: true,
        };
        self.plugin_commands_ui(ui, &p, m);
    }

    fn plugin_confirm_box(
        &self,
        ui: &mut egui::Ui,
        e: &Entry,
        op: TabOp,
        manifest: &Result<crate::plugins::Manifest, String>,
        todo: &mut Option<Todo>,
    ) {
        let (warn, accent, bg, surface) = (self.ui.working, self.ui.accent, self.ui.bg, self.ui.surface);
        let (note, ok) = match op {
            TabOp::Install => (t("plugin.install_warn").to_string(), t("plugin.confirm_install")),
            TabOp::Approve => (
                if e.state == State::Changed { t("plugin.changed_warn") } else { t("plugin.new_warn") }.to_string(),
                t("plugin.approve"),
            ),
            TabOp::Remove => {
                let dir = e.installed.as_ref().map(|p| short_path(&p.dir)).unwrap_or_default();
                (tf("plugin.remove_warn", &[("dir", &dir)]), t("plugin.confirm_remove"))
            }
        };
        ui.add(egui::Label::new(RichText::new(note).size(11.0).color(warn)).wrap());
        if op != TabOp::Remove
            && let Ok(m) = manifest
        {
            ui.add_space(4.0);
            match &e.installed {
                Some(p) if op == TabOp::Approve => self.plugin_commands_ui(ui, p, m),
                _ => self.plugin_bundled_commands(ui, m),
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let fill = if op == TabOp::Remove { Color32::from_rgb(229, 112, 122) } else { accent };
            if ui.add(egui::Button::new(RichText::new(ok).size(12.0).color(bg)).fill(fill)).clicked() {
                *todo = Some(match op {
                    TabOp::Install => Todo::Install(e.id.clone()),
                    TabOp::Approve => Todo::Approve(e.id.clone()),
                    TabOp::Remove => Todo::Remove(e.id.clone()),
                });
            }
            if ui.add(egui::Button::new(RichText::new(t("common.cancel")).size(12.0)).fill(surface)).clicked() {
                *todo = Some(Todo::Cancel);
            }
        });
    }

    fn plugin_tab_do(&mut self, todo: Todo) {
        let done = |s: &mut Self| s.plugins.tab_confirm = None;
        match todo {
            Todo::Ask(id, op) => self.plugins.tab_confirm = Some((id, op)),
            Todo::Cancel => done(self),
            Todo::Details(id) => {
                self.plugins.tab_open = if self.plugins.tab_open.as_deref() == Some(id.as_str()) { None } else { Some(id) };
            }
            Todo::Install(id) => {
                done(self);
                let Some(b) = crate::plugins::bundled(&id) else { return };
                match crate::plugins::install_bundled(b) {
                    Ok(_) => {
                        self.load_mcp();
                        self.toast(tf("plugin.installed_toast", &[("name", &id)]));
                    }
                    Err(e) => self.toast(tf("plugin.op_error", &[("e", &e)])),
                }
            }
            Todo::Approve(id) => {
                done(self);
                self.approve_plugin(&id);
            }
            Todo::Enable(id, on) => {
                crate::plugins::set_enabled(&id, on);
                self.load_mcp();
                let key = if on { "plugin.enabled_toast" } else { "plugin.disabled_toast" };
                self.toast(tf(key, &[("name", &id)]));
            }
            Todo::Remove(id) => {
                done(self);
                match crate::plugins::remove(&id) {
                    Ok(()) => {
                        self.load_mcp();
                        self.toast(tf("plugin.removed_toast", &[("name", &id)]));
                    }
                    Err(e) => self.toast(tf("plugin.op_error", &[("e", &e)])),
                }
            }
            Todo::Run(id, i) => self.plugin_run_later(&id, i),
            Todo::Folder => {
                let d = crate::plugins::dir();
                let _ = std::fs::create_dir_all(&d);
                platform::open(&d.to_string_lossy());
            }
        }
    }

    /// Gancho de demo de la pestaña (`NICTALOPE_DEMO_SETTINGS=plugins:open=archify:confirm=install,archify`):
    /// `open=<nombre>` despliega su ficha, `confirm=<install|approve|remove>,<nombre>` muestra la
    /// confirmación, `do=<install|approve|enable|disable|remove>,<nombre>` hace el clic del sí.
    pub(super) fn settings_plugins_demo(&mut self, part: &str) {
        if let Some(id) = part.strip_prefix("open=") {
            self.plugins.tab_open = Some(id.to_string());
        } else if let Some(rest) = part.strip_prefix("confirm=")
            && let Some((op, id)) = rest.split_once(',')
        {
            let op = match op {
                "install" => TabOp::Install,
                "approve" => TabOp::Approve,
                _ => TabOp::Remove,
            };
            self.plugins.tab_confirm = Some((id.to_string(), op));
        } else if let Some(rest) = part.strip_prefix("do=")
            && let Some((op, id)) = rest.split_once(',')
        {
            let id = id.to_string();
            self.plugin_tab_do(match op {
                "install" => Todo::Install(id),
                "approve" => Todo::Approve(id),
                "enable" => Todo::Enable(id, true),
                "disable" => Todo::Enable(id, false),
                _ => Todo::Remove(id),
            });
        }
    }
}
