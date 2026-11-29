//! Pestaña «Plugins» de ⚙ Ajustes: los instalados y los que vienen con la app (Playwright,
//! Archify), cada uno con su estado y los botones Instalar, Aprobar, Activar/Desactivar y Quitar,
//! y un acceso rápido a sus acciones. Lo que se hace aquí se aplica al momento (no espera a
//! «Guardar»). La lógica está en plugins.rs; aprobar y correr acciones es lo mismo que en ⌘P
//! (plugins_view.rs).

use super::*;
use crate::plugins::{Entry, State, TabOp};
use crate::ui_kit::{SPACE_M, SPACE_S, TEXT_SMALL, TEXT_TINY};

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
        let k = self.kit();
        k.hint(ui, t("settings.plugins_hint"));
        ui.add_space(6.0);
        let entries = crate::plugins::catalog(&self.plugins.list);
        let mut todo = None;
        if entries.is_empty() {
            k.hint(ui, t("plugin.empty"));
        }
        for e in &entries {
            self.plugin_card(ui, e, &mut todo);
            ui.add_space(SPACE_M);
        }
        let r = ui.add(k.link_button(t("plugin.folder")));
        if r.on_hover_text(short_path(&crate::plugins::dir())).clicked() {
            todo = Some(Todo::Folder);
        }
        ui.label(k.muted(t("settings.plugins_cli"), TEXT_TINY));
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
        let k = self.kit();
        let (muted, accent, warn, danger) = (k.muted, k.accent, k.warn, k.danger);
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
        k.card_frame(false).stroke(Stroke::new(1.0, stroke)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let state = Self::plugin_state_label(e.state);
            let version = manifest.as_ref().map(|m| m.version.clone()).unwrap_or_default();
            let summary = format!("{} {version}: {state}", e.id);
            a11y_view::name_node(ui.ctx(), ui.unique_id(), Some(Role::Group), || summary, None);
            ui.horizontal(|ui| {
                ui.label(k.lead(&e.id));
                if !version.is_empty() {
                    ui.label(k.muted(&version, TEXT_TINY));
                }
                if e.bundled {
                    k.chip(ui, t("plugin.bundled"), muted);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    k.chip(ui, state, state_color);
                });
            });
            if !e.description.is_empty() {
                ui.add(egui::Label::new(k.muted(&e.description, TEXT_SMALL)).truncate()).on_hover_text(&e.description);
            }
            if let (State::Broken, Err(err)) = (e.state, &manifest) {
                ui.add(egui::Label::new(RichText::new(err).size(TEXT_TINY).monospace().color(danger)).wrap());
            }
            ui.add_space(SPACE_S);
            // Lo que espera confirmación: lo que va a poder hacer, y el sí.
            if let Some(op) = confirm {
                self.plugin_confirm_box(ui, e, op, &manifest, todo);
                return;
            }
            ui.horizontal_wrapped(|ui| {
                let btn = |s: &str| k.button(s);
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
                    let r = ui.add(k.link_button(format!("{arrow} {}", t("plugin.details"))));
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
                ui.add_space(SPACE_S);
                ui.label(k.muted(t("plugin.actions"), TEXT_TINY));
                ui.horizontal_wrapped(|ui| {
                    for (i, a) in m.actions.iter().enumerate() {
                        let title = a.title.split_once(": ").map(|(_, rest)| rest).unwrap_or(&a.title);
                        let r = ui.add(k.small_button(title));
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
                ui.label(k.muted(short_path(&p.dir), TEXT_TINY));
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
        let k = self.kit();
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
        ui.add(egui::Label::new(RichText::new(note).size(TEXT_SMALL).color(k.warn)).wrap());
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
            let ok_btn = if op == TabOp::Remove { k.danger_button(ok) } else { k.primary_button(ok) };
            if ui.add(ok_btn).clicked() {
                *todo = Some(match op {
                    TabOp::Install => Todo::Install(e.id.clone()),
                    TabOp::Approve => Todo::Approve(e.id.clone()),
                    TabOp::Remove => Todo::Remove(e.id.clone()),
                });
            }
            if ui.add(k.button(t("common.cancel"))).clicked() {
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
    /// confirmación, `do=<install|approve|enable|disable|remove>,<nombre>` hace el clic del sí y
    /// `run=<nombre>,<n>` pulsa su acción `n` (como el acceso rápido de la ficha).
    pub(super) fn settings_plugins_demo(&mut self, part: &str) {
        if let Some(rest) = part.strip_prefix("run=")
            && let Some((id, i)) = rest.split_once(',')
            && let Ok(i) = i.parse()
        {
            self.plugin_tab_do(Todo::Run(id.to_string(), i));
        } else if let Some(id) = part.strip_prefix("open=") {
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
