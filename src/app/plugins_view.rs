//! Plugins en la app: sus acciones en ⌘P, el diálogo para aprobarlos, la confirmación de las
//! acciones con `confirm = true` y sus segmentos en la barra de estado.

use super::*;
use crate::plugins::{CommandKind, Open, Pick, Trust};

impl App {
    /// Vuelve a leer los plugins y suma sus MCP a los de `mcp.toml` (se llama desde `load_mcp`).
    pub(super) fn reload_plugins(&mut self) {
        self.plugins.reload();
        let old = std::mem::take(&mut self.plugins.merged);
        self.mcp.retain(|s| !old.contains(&s.name));
        self.plugins.merged = crate::plugins::merge_mcp(&mut self.mcp, &self.plugins.list);
    }

    /// Entradas de la barra de búsqueda: las acciones de los plugins aprobados y cada plugin.
    pub(super) fn plugin_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        for p in &self.plugins.list {
            let Some(m) = p.active() else { continue };
            for (i, a) in m.actions.iter().enumerate() {
                items.push(Item {
                    choice: Choice::Plugin(Pick::Action(p.id.clone(), i)),
                    title: a.title.clone(),
                    detail: format!("{} · {}", p.id, if a.is_prompt() { &a.prompt } else { &a.command }),
                    cat: "cat.plugin",
                });
            }
        }
        for p in &self.plugins.list {
            let state = match (&p.manifest, p.trust) {
                (Err(_), _) => t("plugin.state_error"),
                (Ok(_), Trust::Approved) => t("plugin.state_ok"),
                (Ok(_), Trust::New) => t("plugin.state_new"),
                (Ok(_), Trust::Changed) => t("plugin.state_changed"),
            };
            items.push(Item {
                choice: Choice::Plugin(Pick::Review(p.id.clone())),
                title: tf("plugin.item", &[("name", &p.id)]),
                detail: state.into(),
                cat: "cat.plugin",
            });
        }
        items.push(Item {
            choice: Choice::Plugin(Pick::Folder),
            title: t("plugin.folder").into(),
            detail: String::new(),
            cat: "cat.plugin",
        });
        items
    }

    pub(super) fn plugin_pick(&mut self, pick: Pick) {
        match pick {
            Pick::Action(id, i) => {
                let a = self.plugins.get(&id).and_then(|p| p.active()).and_then(|m| m.actions.get(i));
                // Un pedido al agente sin agente en el panel: se avisa antes de preguntar nada.
                if a.is_some_and(|a| a.is_prompt()) && !self.focused_has_agent() {
                    return self.toast(t("plugin.no_agent"));
                }
                match a.map(|a| (a.confirm, !a.ask.trim().is_empty())) {
                    // Primero la pregunta; lo escrito ya es la confirmación.
                    Some((_, true)) => self.plugins.ask = Some((id, i, String::new())),
                    Some((true, false)) => self.plugins.confirm = Some((id, i)),
                    Some((false, false)) => self.run_plugin_action(&id, i, None),
                    None => {}
                }
            }
            Pick::Review(id) => self.plugins.review = Some(id),
            Pick::Folder => {
                let d = crate::plugins::dir();
                let _ = std::fs::create_dir_all(&d);
                platform::open(&d.to_string_lossy());
            }
        }
    }

    /// Abre el comando de la acción en una pestaña nueva o un split, en la carpeta del panel enfocado
    /// (o, si es un `prompt`, se lo manda al agente del panel: plugin_agent_view.rs).
    pub(super) fn run_plugin_action(&mut self, id: &str, i: usize, input: Option<String>) {
        let Some(p) = self.plugins.get(id) else { return };
        let Some(a) = p.active().and_then(|m| m.actions.get(i)) else { return };
        if a.is_prompt() {
            return self.send_plugin_prompt(id, i, input);
        }
        let vars = self.plugin_vars(input.as_deref());
        let Some(p) = self.plugins.get(id) else { return };
        let Some(a) = p.active().and_then(|m| m.actions.get(i)) else { return };
        let (command, open, watch_browser) = (p.expand(&crate::plugins::expand_vars(&a.command, &vars, true)), a.open, a.browser);
        let cwd = self.focused_cwd();
        let target = self.focused_id();
        let dir = match (open, target) {
            (Open::Right, Some(_)) => Dir::Row,
            (Open::Down, Some(_)) => Dir::Column,
            _ => {
                self.new_tab_in(cwd, Some(&command), None);
                if watch_browser && let Some(pane) = self.focused_id() {
                    self.watch_pane_for_browser(pane);
                }
                return;
            }
        };
        let Some(target) = target else { return };
        let a = self.last_area;
        let half = match dir {
            Dir::Row => Rect::from_min_size(a.min, vec2(a.width() / 2.0, a.height())),
            Dir::Column => Rect::from_min_size(a.min, vec2(a.width(), a.height() / 2.0)),
        };
        let size = self.grid_size(half);
        let profile = self.panes.get(&target).and_then(|p| p.profile.clone());
        if let Some(new) = self.spawn_pane(cwd, Some(&command), size, profile) {
            let tab = &mut self.tabs[self.active];
            tab.root.split(target, new, dir);
            tab.focused = new;
            if watch_browser {
                self.watch_pane_for_browser(new);
            }
        }
    }

    /// Una vez por cuadro: recarga si algo cambió, avisa de los pendientes y dibuja los diálogos.
    pub(super) fn plugins_frame(&mut self, ui: &mut egui::Ui) {
        if self.plugins.changed() {
            self.load_mcp();
        }
        self.plugins.set_cwd(self.focused_cwd());
        // Aviso (una vez por cada conjunto distinto) de plugins esperando aprobación o con errores.
        let pending: Vec<&str> = self.plugins.list.iter().filter(|p| p.pending()).map(|p| p.id.as_str()).collect();
        let broken: Vec<&str> = self.plugins.list.iter().filter(|p| p.manifest.is_err()).map(|p| p.id.as_str()).collect();
        let key = format!("{pending:?}{broken:?}");
        if key != self.plugins.announced {
            self.plugins.announced = key;
            let msg = if !pending.is_empty() {
                Some(tf("plugin.pending_toast", &[("n", &pending.len().to_string()), ("names", &pending.join(", "))]))
            } else if !broken.is_empty() {
                Some(tf("plugin.error_toast", &[("names", &broken.join(", "))]))
            } else {
                None
            };
            if let Some(m) = msg {
                self.toast(m);
            }
        }
        self.plugin_demo();
        self.plugin_review_modal(ui);
        self.plugin_confirm_modal(ui);
        self.plugin_agent_frame(ui);
    }

    /// NICTALOPE_DEMO_PLUGIN="review:nombre" abre el diálogo de un plugin, "approve:nombre" lo aprueba
    /// (lo mismo que el botón) y "run:nombre:n" corre su acción n, a los NICTALOPE_DEMO_PLUGIN_MS.
    fn plugin_demo(&mut self) {
        let Some(started) = self.dev.started else { return };
        let ms = std::env::var("NICTALOPE_DEMO_PLUGIN_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2500);
        if self.plugins.demo_done || started.elapsed() < Duration::from_millis(ms) {
            return;
        }
        self.plugins.demo_done = true;
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_PLUGIN") else { return };
        for step in spec.split(',') {
            let mut it = step.splitn(3, ':');
            match (it.next(), it.next(), it.next()) {
                (Some("review"), Some(id), _) => self.plugins.review = Some(id.to_string()),
                (Some("approve"), Some(id), _) => self.approve_plugin(id),
                (Some("run"), Some(id), Some(n)) => {
                    if let Ok(n) = n.parse() {
                        self.plugin_pick(Pick::Action(id.to_string(), n));
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn approve_plugin(&mut self, id: &str) {
        let Some(p) = self.plugins.get(id).filter(|p| p.manifest.is_ok()) else { return };
        crate::plugins::approve(&p.id, &p.hash);
        let id = id.to_string();
        self.load_mcp();
        self.toast(tf("plugin.approved_toast", &[("name", &id)]));
    }

    /// Qué es un comando del plugin, en palabras.
    fn plugin_kind(kind: CommandKind, title: &str) -> String {
        match kind {
            CommandKind::Action => format!("{} «{title}»", t("plugin.kind_action")),
            CommandKind::Prompt => tf("plugin.kind_prompt", &[("title", title)]),
            CommandKind::Mcp => format!("MCP «{title}»"),
            CommandKind::Event(on) => tf("plugin.kind_event", &[("on", crate::plugins::on_name(on))]),
            CommandKind::Status => tf("plugin.kind_status", &[("s", title)]),
            CommandKind::Env => t("plugin.kind_env").into(),
            CommandKind::Output => t("plugin.kind_output").into(),
        }
    }

    /// Lo que un plugin va a poder hacer (comandos, pedidos al agente, entorno, archivos que ofrece
    /// abrir): lo muestran el diálogo de ⌘P y la pestaña Plugins de Ajustes antes de aprobarlo.
    pub(super) fn plugin_commands_ui(&self, ui: &mut egui::Ui, p: &crate::plugins::Plugin, m: &crate::plugins::Manifest) {
        ui.label(ui_kit::bold(t("plugin.commands"), ui_kit::TEXT_SMALL).color(self.ui.text));
        let cmds = crate::plugins::commands(m);
        if cmds.is_empty() {
            ui.label(RichText::new(t("plugin.no_commands")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        }
        for (kind, title, cmd) in &cmds {
            ui.label(RichText::new(Self::plugin_kind(*kind, title)).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            let line = match kind {
                CommandKind::Prompt => format!("  › {cmd}"),
                CommandKind::Output => format!("  ⌕ {cmd}"),
                _ => format!("  $ {cmd}"),
            };
            ui.add(egui::Label::new(RichText::new(line).size(ui_kit::TEXT_SMALL).monospace().color(self.ui.text)).wrap());
        }
        if p.dir.join(m.prompts.as_deref().unwrap_or("prompts")).is_dir() {
            ui.label(RichText::new(t("plugin.prompts")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        }
    }

    /// Diálogo de un plugin: qué es, qué comandos puede correr, y aprobarlo o revocarlo.
    fn plugin_review_modal(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.plugins.review.clone() else { return };
        let Some(p) = self.plugins.get(&id).cloned() else {
            self.plugins.review = None;
            return;
        };
        let danger = self.kit().danger;
        let mut choice = None;
        let frame = self.modal_frame(p.trust != Trust::Approved);
        let resp = egui::Modal::new(Id::unique("plugin-review")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(520.0);
            let version = p.manifest.as_ref().map(|m| m.version.clone()).unwrap_or_default();
            ui.label(ui_kit::bold(format!("{} {version}", p.id), ui_kit::TEXT_HEADING).color(self.ui.text));
            match &p.manifest {
                Err(e) => {
                    ui.add_space(6.0);
                    ui.label(RichText::new(e).size(ui_kit::TEXT_SMALL).monospace().color(danger));
                }
                Ok(m) => {
                    if !m.description.is_empty() {
                        ui.label(RichText::new(&m.description).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
                    }
                    ui.add_space(6.0);
                    let (warn, color) = match p.trust {
                        Trust::Approved => (t("plugin.ok_note"), self.ui.muted),
                        Trust::New => (t("plugin.new_warn"), self.ui.working),
                        Trust::Changed => (t("plugin.changed_warn"), self.ui.working),
                    };
                    ui.label(RichText::new(warn).size(ui_kit::TEXT_SMALL).color(color));
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| self.plugin_commands_ui(ui, &p, m));
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new(short_path(&p.dir)).size(ui_kit::TEXT_TINY).color(self.ui.muted));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let btn = |s: &str| egui::Button::new(RichText::new(s).size(ui_kit::TEXT_BODY)).fill(lift(self.ui.surface, 0.05));
                if p.pending() && ui.add(btn(t("plugin.approve"))).clicked() {
                    choice = Some("approve");
                }
                if p.trust == Trust::Approved && ui.add(btn(t("plugin.revoke"))).clicked() {
                    choice = Some("revoke");
                }
                if ui.button(RichText::new(t("plugin.open_dir")).size(ui_kit::TEXT_BODY)).clicked() {
                    choice = Some("open");
                }
                if ui.button(RichText::new(t("common.cancel")).size(ui_kit::TEXT_BODY)).clicked() {
                    choice = Some("close");
                }
            });
        });
        if resp.should_close() && choice.is_none() {
            choice = Some("close");
        }
        match choice {
            Some("approve") => {
                self.plugins.review = None;
                self.approve_plugin(&id);
            }
            Some("revoke") => {
                self.plugins.review = None;
                crate::plugins::revoke(&id);
                self.load_mcp();
                self.toast(tf("plugin.revoked_toast", &[("name", &id)]));
            }
            Some("open") => platform::open(&p.dir.to_string_lossy()),
            Some(_) => self.plugins.review = None,
            None => {}
        }
    }

    /// Confirmación de una acción con `confirm = true`: muestra el comando y dónde va a correr.
    fn plugin_confirm_modal(&mut self, ui: &mut egui::Ui) {
        let Some((id, i)) = self.plugins.confirm.clone() else { return };
        let Some(a) = self.plugins.get(&id).and_then(|p| p.active()).and_then(|m| m.actions.get(i)).cloned() else {
            self.plugins.confirm = None;
            return;
        };
        let where_ = self.focused_cwd().map(|c| short_path(&c)).unwrap_or_else(|| "~".into());
        let mut choice = None;
        let frame = self.modal_frame(false);
        let resp = egui::Modal::new(Id::unique("plugin-confirm")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.label(ui_kit::bold(tf("plugin.run_title", &[("title", &a.title)]), ui_kit::TEXT_HEADING).color(self.ui.text));
            ui.label(
                RichText::new(tf("plugin.run_body", &[("name", &id), ("where", &where_)]))
                    .size(ui_kit::TEXT_SMALL)
                    .color(self.ui.muted),
            );
            ui.add_space(6.0);
            ui.label(RichText::new(format!("$ {}", a.command)).size(ui_kit::TEXT_SMALL).monospace().color(self.ui.text));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new(t("plugin.run_ok")).size(ui_kit::TEXT_BODY))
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
        if let Some(run) = choice {
            self.plugins.confirm = None;
            if run {
                self.run_plugin_action(&id, i, None);
            }
        }
    }

    /// Segmentos de la barra de estado de los plugins aprobados.
    pub(super) fn plugin_segments(&self, ui: &mut egui::Ui) {
        for (plugin, text) in self.plugins.segments() {
            ui.label(RichText::new(format!("· {text}")).size(ui_kit::TEXT_SMALL).color(self.ui.muted))
                .on_hover_text(tf("plugin.item", &[("name", &plugin)]));
        }
    }
}
