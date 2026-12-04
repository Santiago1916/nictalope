//! Mascotas del sidebar, tarjetas de consejos y aviso de actualizaciones.

use super::*;
use std::collections::{HashSet, VecDeque};

/// Lo que la mascota recuerda entre cuadros para contar lo que cambió.
#[derive(Default)]
pub(super) struct PetWatch {
    /// Estado y pedido de permiso de cada panel en el cuadro anterior.
    prev: HashMap<PaneId, (Status, bool)>,
    /// Cuándo avisó que terminó cada panel (para no repetirlo si el estado parpadea).
    finished_at: HashMap<PaneId, Instant>,
    /// Los episodios de «trabado» que ya contó.
    stuck_seen: HashSet<u64>,
    /// Avisos que esperan a que termine el globo de antes.
    queue: VecDeque<(pet::Tone, String)>,
    greeted: bool,
    /// Turnos para hablar cuando hay varias mascotas.
    next_speaker: usize,
}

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

    /// Lo que siente la mascota. Un pedido de permiso gana a todo (también la despierta): es lo
    /// único que frena a un agente hasta que respondas.
    pub(super) fn pet_mood(&self, window_focused: bool) -> Mood {
        let statuses: Vec<Status> = self.panes.values().map(|p| p.status).collect();
        if self.pet_asking().is_some() {
            Mood::Asking
        } else if self.panes.keys().any(|id| self.stuck_of(*id).is_some()) {
            Mood::Worried
        } else if statuses.contains(&Status::Working) {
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

    /// El primer panel que pide permiso (en el orden de las pestañas).
    fn pet_asking(&self) -> Option<PaneId> {
        self.tabs.iter().flat_map(|t| leaves(&t.root)).find(|id| {
            self.panes.get(id).and_then(|p| p.hook.as_ref()).is_some_and(|h| h.needs_permission)
                || self.approvals.iter().any(|a| a.pane == *id && a.reply.is_some())
        })
    }

    /// Adónde lleva tocar la mascota: al que pide permiso, si no al que terminó sin que lo vieras.
    fn pet_target(&self) -> Option<PaneId> {
        self.pet_asking().or_else(|| {
            self.tabs.iter().flat_map(|t| leaves(&t.root)).find(|id| self.panes.get(id).is_some_and(|p| p.status == Status::Done))
        })
    }

    /// Los colores del tema para los globos y adornos.
    fn pet_look(&self) -> pet::Look {
        let k = self.kit();
        pet::Look {
            text: k.text,
            surface: lift(k.surface, 0.03),
            accent: k.accent,
            alert: k.warn,
            ok: k.ok,
            dark: !k.light,
            // Con la ventana atrás, el globo sale entero de una vez: macOS puede dejar de pintar una
            // ventana tapada y el aviso quedaría congelado a medio aparecer.
            animate: self.cfg.ui.animations && self.ctx.input(|i| i.viewport().focused.unwrap_or(true)),
        }
    }

    /// Una vez por cuadro: qué cambió en los agentes desde el anterior, para que la mascota lo
    /// cuente (y, con la ventana atrás, que el ícono del Dock salte cuando alguien pide permiso).
    pub(super) fn pet_tick(&mut self, window_focused: bool) {
        let mut said: Vec<(pet::Tone, String)> = Vec::new();
        let mut alert = false;
        let mut prev = std::mem::take(&mut self.pet_watch.prev);
        let ids: Vec<PaneId> = self.panes.keys().copied().collect();
        for id in ids {
            let Some(p) = self.panes.get(&id) else { continue };
            let asking = p.hook.as_ref().is_some_and(|h| h.needs_permission);
            let status = p.status;
            let hooked = p.hook.is_some();
            let (was, was_asking) = prev.remove(&id).unwrap_or((status, asking));
            self.pet_watch.prev.insert(id, (status, asking));
            let agent = self.procs.get(&id).and_then(|x| x.agent).is_some() || hooked;
            if !agent {
                continue;
            }
            if asking && !was_asking {
                alert = true;
                let name = self.display_name(id);
                let tool = self.approvals.iter().rev().find(|a| a.pane == id).map(|a| a.tool.clone());
                let text = match tool {
                    Some(tool) => tf("pet.asking_tool", &[("agent", &name), ("tool", &tool)]),
                    None => tf("pet.asking", &[("agent", &name)]),
                };
                said.push((pet::Tone::Alert, text));
            } else if was == Status::Working
                && (status == Status::Done || (hooked && status == Status::Waiting && !asking))
                && self.pet_watch.finished_at.get(&id).is_none_or(|t| t.elapsed() > Duration::from_secs(20))
            {
                self.pet_watch.finished_at.insert(id, Instant::now());
                said.push((pet::Tone::Cheer, tf("pet.finished", &[("agent", &self.display_name(id))])));
            }
        }
        // Los que se trabaron (cada episodio una vez).
        let episodes = self.stuck_episodes();
        self.pet_watch.stuck_seen.retain(|k| episodes.iter().any(|(_, key, _)| key == k));
        for (id, key, why) in episodes {
            if self.pet_watch.stuck_seen.insert(key) {
                said.push((pet::Tone::Alert, tf("pet.stuck", &[("agent", &self.display_name(id)), ("why", &why)])));
            }
        }
        if alert && !window_focused && self.cfg.pet.alerts {
            self.ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        if self.pets.is_empty() || !self.cfg.pet.talk {
            self.pet_watch.queue.clear();
            return;
        }
        // Al abrir, un saludo según la hora.
        let now = self.ctx.input(|i| i.time);
        if !self.pet_watch.greeted && window_focused && now > 1.5 {
            self.pet_watch.greeted = true;
            let ts = crate::metrics::now();
            let hour = (ts + crate::metrics::local_offset(ts)).rem_euclid(86_400) / 3600;
            let key = match hour {
                5..=11 => "pet.morning",
                12..=18 => "pet.afternoon",
                0..=4 => "pet.late",
                _ => "pet.evening",
            };
            self.pet_watch.queue.push_back((pet::Tone::Chat, t(key).to_string()));
        }
        for m in said {
            // Un aviso nuevo del mismo tipo reemplaza al viejo que no se llegó a mostrar.
            if self.pet_watch.queue.len() >= 3 {
                self.pet_watch.queue.pop_front();
            }
            self.pet_watch.queue.push_back(m);
        }
        if self.pets.iter().any(|p| p.is_talking(now)) {
            return;
        }
        if let Some((tone, text)) = self.pet_watch.queue.pop_front() {
            let i = self.pet_watch.next_speaker % self.pets.len();
            self.pet_watch.next_speaker = self.pet_watch.next_speaker.wrapping_add(1);
            self.pets[i].announce(tone, text, now);
            self.ctx.request_repaint();
            // Sin animaciones nadie repinta al vencer el globo: que se vaya a su hora.
            self.ctx.request_repaint_after(Duration::from_secs(10));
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

    /// Pinta las mascotas en `strip`. Tocar una te lleva al agente que pide permiso (o al que
    /// terminó sin que lo vieras); si nadie te espera, cuenta cómo van las sesiones.
    pub(super) fn paint_pets(
        &mut self,
        painter: &egui::Painter,
        overlay: &egui::Painter,
        strip: Rect,
        mood: Mood,
        click: Option<egui::Pos2>,
    ) {
        let now = self.ctx.input(|i| i.time);
        let layout = self.pet_strip(strip.width());
        let look = self.pet_look();
        let target = click.and_then(|_| self.pet_target());
        let msg = click.map(|_| match target {
            Some(id) => (pet::Tone::Alert, tf("pet.go", &[("agent", &self.display_name(id))])),
            None => (pet::Tone::Chat, self.pet_summary()),
        });
        let mut touched = false;
        for (i, p) in self.pets.iter_mut().enumerate() {
            // Cada mascota tiene su carril para no encimarse (si no entran, se achican o van en dos filas).
            let lane = layout.lane(strip, i);
            let body = p.update_and_paint(painter, overlay, lane, strip, layout.scale, mood, now, &look);
            if let (Some(pos), Some((tone, text))) = (click, &msg)
                && body.expand(4.0).contains(pos)
            {
                touched = true;
                match tone {
                    pet::Tone::Chat => p.say(text.clone(), now),
                    _ => p.announce(*tone, text.clone(), now),
                }
            }
        }
        if touched && let Some(id) = target {
            self.focus_pane(id);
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
                    // El título se corta con «…» antes del ×, en vez de pasarle por encima.
                    let title =
                        ui_kit::bold(format!("✦ {}", t(tip.title)), ui_kit::TEXT_BODY).color(self.ui.accent.gamma_multiply(fade));
                    let room = (ui.available_width() - 24.0).max(40.0);
                    ui.allocate_ui(vec2(room, 18.0), |ui| ui.add(egui::Label::new(title).truncate()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit.dismiss_button(ui, t("a11y.close_tip")) {
                            close = true;
                        }
                    });
                });
                ui.label(RichText::new(t(tip.body)).size(ui_kit::TEXT_SMALL).color(self.ui.text.gamma_multiply(0.85 * fade)));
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
                ui.label(ui_kit::bold(tf("update.available", &[("v", &r.version)]), ui_kit::TEXT_BODY).color(self.ui.done));
                ui.label(
                    RichText::new(tf("update.current", &[("v", updates::CURRENT)])).size(ui_kit::TEXT_SMALL).color(self.ui.muted),
                );
                if state.is_none() && !r.notes.is_empty() {
                    ui.label(RichText::new(&r.notes).size(ui_kit::TEXT_SMALL).color(self.ui.text.gamma_multiply(0.85)));
                }
                ui.add_space(4.0);
                match &state {
                    None => {
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(kit.small_button(tf("update.install", &[("v", &r.version)]))).clicked() {
                                action = Some(UpdateAction::Install);
                            }
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(t("update.view_release")).size(ui_kit::TEXT_SMALL))
                                        .frame(false),
                                )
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
                        ui.label(RichText::new(t("update.downloading")).size(ui_kit::TEXT_SMALL).color(self.ui.accent));
                    }
                    Some(InstallProgress::Verifying) => {
                        ui.label(RichText::new(t("update.verifying")).size(ui_kit::TEXT_SMALL).color(self.ui.accent));
                    }
                    Some(InstallProgress::Installing) => {
                        ui.label(RichText::new(t("update.installing")).size(ui_kit::TEXT_SMALL).color(self.ui.accent));
                    }
                    Some(InstallProgress::ReadyToRestart { version, relaunch_target }) => {
                        ui.label(
                            RichText::new(tf("update.ready", &[("v", version)])).size(ui_kit::TEXT_SMALL).color(self.ui.done),
                        );
                        ui.add_space(2.0);
                        if ui.add(kit.small_button(t("update.restart"))).clicked() {
                            action = Some(UpdateAction::Restart(relaunch_target.clone()));
                        }
                    }
                    Some(InstallProgress::Failed(err)) => {
                        ui.label(RichText::new(err).size(ui_kit::TEXT_SMALL).color(self.ui.waiting));
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui.add(kit.small_button(t("update.retry"))).clicked() {
                                action = Some(UpdateAction::Install);
                            }
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(t("update.view_release")).size(ui_kit::TEXT_SMALL))
                                        .frame(false),
                                )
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
