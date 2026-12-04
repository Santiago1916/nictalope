//! Mascotas del sidebar, tarjetas de consejos y aviso de actualizaciones.

use super::*;

impl App {
    pub(super) fn pet_names(&self) -> Vec<String> {
        if let Some(pets) = self.settings_pets() {
            return pets;
        }
        if self.cfg.pet.enabled { self.cfg.pet.kinds.clone() } else { Vec::new() }
    }

    /// Recrea las mascotas conservando las que ya estaban (para no cortar su animación).
    pub(super) fn rebuild_pets(&mut self) {
        let species = pet::resolve(&self.pet_names(), &self.cfg.pet.custom);
        let mut old = std::mem::take(&mut self.pets);
        for (i, sp) in species.into_iter().enumerate() {
            match old.iter().position(|p| p.species.name == sp.name) {
                Some(j) => self.pets.push(old.remove(j)),
                None => self.pets.push(Pet::new(sp, i as u64 + 7)),
            }
        }
    }

    pub(super) fn set_pets(&mut self, names: Vec<String>) -> bool {
        if let Err(e) = crate::settings::save_pets_at(&config::config_path(), &names) {
            self.toast(tf("settings.error", &[("e", &e)]));
            self.reload_config();
            return false;
        }
        self.settings_sync_pets(&names);
        self.reload_config();
        true
    }

    pub(super) fn toggle_pet(&mut self, name: &str) -> bool {
        let mut names = self.pet_names();
        match names.iter().position(|n| n == name) {
            Some(i) => {
                names.remove(i);
            }
            None => names.push(name.to_string()),
        }
        self.set_pets(names)
    }

    pub(super) fn pet_mood(&self, window_focused: bool) -> Mood {
        let statuses: Vec<Status> = self.panes.values().map(|p| p.status).collect();
        if statuses.contains(&Status::Working) {
            Mood::Working
        } else if statuses.contains(&Status::Done) {
            Mood::Done
        } else if !window_focused || self.last_user_input.elapsed() > Duration::from_secs(self.cfg.pet.sleep_after_secs) {
            Mood::Sleeping
        } else if statuses.contains(&Status::Waiting) {
            Mood::Waiting
        } else {
            Mood::Idle
        }
    }

    pub(super) fn pet_summary(&self) -> String {
        let count = |s: Status| self.panes.values().filter(|p| p.status == s).count();
        let (w, d, q) = (count(Status::Working), count(Status::Done), count(Status::Waiting));
        let tokens: u64 = self
            .panes
            .keys()
            .map(|id| {
                self.procs
                    .get(id)
                    .and_then(|p| p.claude.as_ref())
                    .map(|c| c.total_tokens)
                    .filter(|&n| n > 0)
                    .or_else(|| self.panes.get(id).and_then(|p| p.hook.as_ref()).and_then(|h| h.quota.total_tokens))
                    .unwrap_or(0)
            })
            .sum();
        let mut parts = Vec::new();
        if w > 0 {
            parts.push(tf("pet.working", &[("n", &w.to_string())]));
        }
        if d > 0 {
            parts.push(tf("pet.done", &[("n", &d.to_string())]));
        }
        if q > 0 {
            parts.push(tf("pet.waiting", &[("n", &q.to_string())]));
        }
        if tokens > 0 {
            parts.push(tf("pet.tokens", &[("n", &fmt_tokens(tokens))]));
        }
        if parts.is_empty() { t("pet.calm").into() } else { parts.join(" · ") }
    }

    /// Cómo se reparten las mascotas en una franja de ancho `width`.
    pub(super) fn pet_strip(&self, width: f32) -> pet::StripLayout {
        pet::strip_layout(&self.pets.iter().map(|p| p.species.clone()).collect::<Vec<_>>(), width, self.cfg.pet.scale)
    }

    /// Pinta las mascotas en `strip` y devuelve true si alguna fue tocada.
    pub(super) fn paint_pets(&mut self, painter: &egui::Painter, strip: Rect, mood: Mood, click: Option<egui::Pos2>) {
        let now = self.ctx.input(|i| i.time);
        let layout = self.pet_strip(strip.width());
        let text = self.ui.text;
        let summary = click.is_some().then(|| self.pet_summary());
        for (i, p) in self.pets.iter_mut().enumerate() {
            // Cada mascota tiene su carril para no encimarse (si no entran, se achican o van en dos filas).
            let lane = layout.lane(strip, i);
            let body = p.update_and_paint(painter, lane, layout.scale, mood, now, text);
            if let (Some(pos), Some(msg)) = (click, &summary)
                && body.expand(4.0).contains(pos)
            {
                p.say(msg.clone(), now);
            }
        }
    }

    // ---------------------------------------------------------------- sugerencias

    pub(super) fn run_tip(&mut self, action: TipAction) {
        match action {
            TipAction::Theme(t) => self.set_theme(t),
            TipAction::Pet(p) => {
                let ok = self.pet_names().iter().any(|n| n == p) || self.toggle_pet(p);
                if ok {
                    self.toast(tf("toast.pet_arrived", &[("p", p)]));
                }
            }
            TipAction::Launch(cmd) => self.new_tab(Some(cmd)),
            TipAction::SplitRight => self.split(Dir::Row),
            TipAction::OpenConfig => self.run_action(Action::OpenConfig),
            TipAction::Palette => self.palette.toggle(),
            TipAction::Search => self.run_action(Action::Search),
            TipAction::QuickSelect => self.run_action(Action::QuickSelect),
            TipAction::Review => self.run_action(Action::Review),
            TipAction::Compose => self.run_action(Action::Compose),
            TipAction::Reader => self.run_action(Action::Reader),
            TipAction::Settings => self.run_action(Action::Settings),
            TipAction::None => {}
        }
    }

    pub(super) fn tip_card(&mut self, ui: &mut egui::Ui) {
        if self.window_focus
            && self.last_user_input.elapsed() < Duration::from_secs(15)
            && self.tip_since.elapsed() > Duration::from_secs(45)
        {
            self.tip_idx = (self.tip_idx + 1) % TIPS.len();
            self.tip_since = Instant::now();
        }
        let tip = &TIPS[self.tip_idx];
        // Aparece con un fundido cada vez que cambia.
        let fade = if self.cfg.ui.animations { (self.tip_since.elapsed().as_secs_f32() / 0.35).min(1.0) } else { 1.0 };
        if fade < 1.0 {
            self.ctx.request_repaint();
        }
        let mut next = false;
        let mut close = false;
        let mut run = None;
        let kit = self.kit();
        self.kit().side_card(lift(self.ui.surface, 0.04).gamma_multiply(fade)).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(ui_kit::bold(format!("✦ {}", t(tip.title)), 12.0).color(self.ui.accent.gamma_multiply(fade)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit.dismiss_button(ui, t("a11y.close_tip")) {
                            close = true;
                        }
                    });
                });
                ui.label(RichText::new(t(tip.body)).size(11.0).color(self.ui.text.gamma_multiply(0.85 * fade)));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if let Some(label) = tip.button
                        && ui.add(kit.small_button(t(label))).clicked()
                    {
                        run = Some(tip.action);
                    }
                    if ui.add(kit.link_button(t("tip.next"))).clicked() {
                        next = true;
                    }
                });
            });
        });
        if next {
            self.tip_idx = (self.tip_idx + 1) % TIPS.len();
            self.tip_since = Instant::now();
        }
        if close {
            self.tips_hidden = true;
        }
        if let Some(a) = run {
            self.run_tip(a);
        }
    }

    pub(super) fn check_updates_now(&mut self) {
        if self.update_check_rx.is_some()
            || matches!(
                self.update_state,
                Some(InstallProgress::Downloading | InstallProgress::Verifying | InstallProgress::Installing)
            )
        {
            return;
        }
        self.update_check_rx = Some(updates::spawn_check_now(self.wake.clone()));
        self.toast(t("update.checking"));
    }

    pub(super) fn update_card(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self.update.clone() else { return };
        enum UpdateAction {
            Install,
            ViewRelease,
            Skip,
            Restart(PathBuf),
        }
        let mut action = None;
        let kit = self.kit();
        let state = self.update_state.clone();
        self.kit().side_card(self.ui.done.gamma_multiply(0.6)).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.label(ui_kit::bold(tf("update.available", &[("v", &r.version)]), 12.0).color(self.ui.done));
                ui.label(RichText::new(tf("update.current", &[("v", updates::CURRENT)])).size(11.0).color(self.ui.muted));
                if state.is_none() && !r.notes.is_empty() {
                    ui.label(RichText::new(&r.notes).size(11.0).color(self.ui.text.gamma_multiply(0.85)));
                }
                ui.add_space(4.0);
                match &state {
                    None => {
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(kit.small_button(tf("update.install", &[("v", &r.version)]))).clicked() {
                                action = Some(UpdateAction::Install);
                            }
                            if ui
                                .add(egui::Button::new(RichText::new(t("update.view_release")).size(11.0)).frame(false))
                                .clicked()
                            {
                                action = Some(UpdateAction::ViewRelease);
                            }
                            if ui.add(kit.link_button(t("update.skip"))).clicked() {
                                action = Some(UpdateAction::Skip);
                            }
                        });
                    }
                    Some(InstallProgress::Downloading) => {
                        ui.label(RichText::new(t("update.downloading")).size(11.0).color(self.ui.accent));
                    }
                    Some(InstallProgress::Verifying) => {
                        ui.label(RichText::new(t("update.verifying")).size(11.0).color(self.ui.accent));
                    }
                    Some(InstallProgress::Installing) => {
                        ui.label(RichText::new(t("update.installing")).size(11.0).color(self.ui.accent));
                    }
                    Some(InstallProgress::ReadyToRestart { version, relaunch_target }) => {
                        ui.label(RichText::new(tf("update.ready", &[("v", version)])).size(11.0).color(self.ui.done));
                        ui.add_space(2.0);
                        if ui.add(kit.small_button(t("update.restart"))).clicked() {
                            action = Some(UpdateAction::Restart(relaunch_target.clone()));
                        }
                    }
                    Some(InstallProgress::Failed(err)) => {
                        ui.label(RichText::new(err).size(11.0).color(self.ui.waiting));
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(kit.small_button(t("update.retry"))).clicked() {
                                action = Some(UpdateAction::Install);
                            }
                            if ui
                                .add(egui::Button::new(RichText::new(t("update.view_release")).size(11.0)).frame(false))
                                .clicked()
                            {
                                action = Some(UpdateAction::ViewRelease);
                            }
                            if ui.add(kit.link_button(t("update.skip"))).clicked() {
                                action = Some(UpdateAction::Skip);
                            }
                        });
                    }
                }
            });
        });
        match action {
            Some(UpdateAction::Install) => {
                self.update_state = Some(InstallProgress::Downloading);
                self.update_install_rx = Some(updates::spawn_install(r, self.wake.clone()));
            }
            Some(UpdateAction::ViewRelease) => {
                platform::open(&r.url);
            }
            Some(UpdateAction::Skip) => {
                updates::skip(&r.version);
                self.update = None;
                self.update_state = None;
                self.update_install_rx = None;
            }
            Some(UpdateAction::Restart(target)) => {
                self.features.close.force_keep();
                self.save_state(true);
                match updates::relaunch(&target) {
                    Ok(()) => self.ctx.send_viewport_cmd(ViewportCommand::Close),
                    Err(e) => self.toast(tf("update.relaunch_failed", &[("e", &e)])),
                }
            }
            None => {}
        }
    }
}
