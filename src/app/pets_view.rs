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
    /// Dónde está la tarjeta «Te necesitan» (la mascota la mira cuando alguien pide permiso).
    pub(super) attention: Option<egui::Pos2>,
    /// Comandos que fallaron desde el último cuadro: panel, comando y código.
    pub(super) failed: Vec<(PaneId, String, i32)>,
    /// El último estado del CI de cada PR (por URL), para avisar cuando cambia.
    ci: HashMap<String, crate::git_info::Checks>,
    /// Paneles cuyo contexto ya avisó que se llena (se rearma al compactar).
    context_warned: HashSet<PaneId>,
    /// Silenciada desde el menú: sin globos ni saltos del Dock hasta entonces.
    muted_until: Option<Instant>,
    /// La mascota del menú contextual abierto.
    menu_pet: usize,
    /// La línea «Hoy: …» de la tarjeta y cuándo se calculó.
    today: Option<(Instant, Option<String>)>,
    /// El índice de uso que lee la tarjeta (se arranca la primera vez que le pasas el cursor).
    indexer: Option<std::sync::Arc<crate::metrics::Indexer>>,
}

/// Lo mínimo que tiene que durar un comando para que la mascota avise que falló (los errores de
/// tipeo al instante no cuentan).
const FAILED_MIN_SECS: f64 = 3.0;

/// Códigos de salida que no son un fallo: Ctrl-C (130) y Ctrl-Z (148).
fn is_failure(code: i32) -> bool {
    !matches!(code, 0 | 130 | 148)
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
        said.extend(self.pet_news());
        let muted = self.pet_muted();
        if muted {
            said.clear();
        }
        if alert && !muted && !window_focused && self.cfg.pet.alerts {
            self.ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        if self.pets.is_empty() || !self.cfg.pet.talk {
            self.pet_watch.queue.clear();
            return;
        }
        // Al abrir, un saludo según la hora.
        let now = self.ctx.input(|i| i.time);
        if !self.pet_watch.greeted && !muted && window_focused && now > 1.5 {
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

    /// ¿Está silenciada desde el menú?
    fn pet_muted(&self) -> bool {
        self.pet_watch.muted_until.is_some_and(|t| Instant::now() < t)
    }

    /// Lo que la mascota cuenta además de los agentes: un comando que falló, el CI de un PR que se
    /// puso en rojo (o en verde después de correr) y un contexto que se llena.
    fn pet_news(&mut self) -> Vec<(pet::Tone, String)> {
        let mut news = Vec::new();
        for (id, cmd, code) in std::mem::take(&mut self.pet_watch.failed) {
            let agent = self.display_name(id);
            news.push((pet::Tone::Alert, tf("pet.failed", &[("cmd", &cmd), ("agent", &agent), ("code", &code.to_string())])));
        }
        let ids: Vec<PaneId> = self.tabs.iter().flat_map(|t| leaves(&t.root)).collect();
        let mut prs: Vec<crate::git_info::Pr> = Vec::new();
        for &id in &ids {
            if let Some(pr) = self.git_of(id).and_then(|g| g.pr.clone())
                && !prs.iter().any(|p| p.url == pr.url)
            {
                prs.push(pr);
            }
        }
        use crate::git_info::Checks;
        for pr in prs {
            // La primera vez que se ve un PR no avisa: solo los cambios mientras la app está abierta.
            match self.pet_watch.ci.insert(pr.url.clone(), pr.checks) {
                Some(before) if before != pr.checks && pr.checks == Checks::Fail => {
                    news.push((pet::Tone::Alert, tf("pet.ci_red", &[("n", &pr.number.to_string())])));
                }
                Some(Checks::Pending) if pr.checks == Checks::Pass => {
                    news.push((pet::Tone::Cheer, tf("pet.ci_green", &[("n", &pr.number.to_string())])));
                }
                _ => {}
            }
        }
        // Un contexto que pasa el umbral avisa una vez; al bajar (compactó) se rearma.
        let full: HashMap<PaneId, u8> = ids.iter().filter_map(|&id| Some((id, self.context_warn(id)?))).collect();
        self.pet_watch.context_warned.retain(|id| full.contains_key(id));
        for &id in &ids {
            if let Some(&pct) = full.get(&id)
                && self.pet_watch.context_warned.insert(id)
            {
                let agent = self.display_name(id);
                news.push((pet::Tone::Alert, tf("pet.context", &[("agent", &agent), ("pct", &pct.to_string())])));
            }
        }
        news
    }

    /// Anota los comandos que fallaron para que la mascota los cuente (los llama el aviso de
    /// comandos largos con lo que acaba de terminar).
    pub(super) fn pet_note_failed(&mut self, id: PaneId, f: &crate::shell_marks::Finished) {
        let Some(code) = f.exit.filter(|c| is_failure(*c)) else { return };
        if f.secs < FAILED_MIN_SECS || self.pets.is_empty() {
            return;
        }
        // El comando puede traer un secreto (`export TOKEN=…`): sale tapado.
        let cmd = crate::secrets_guard::redact(&f.cmd.clone().unwrap_or_else(|| self.display_name(id)));
        self.pet_watch.failed.push((id, truncate(&cmd, 40), code));
    }

    /// Pinta las mascotas en `strip`. Tocar una te lleva al agente que pide permiso (o al que
    /// terminó sin que lo vieras); si nadie te espera, cuenta cómo van las sesiones. Con el cursor
    /// encima muestra una tarjeta con el resumen, y el clic derecho abre su menú.
    pub(super) fn paint_pets(
        &mut self,
        painter: &egui::Painter,
        overlay: &egui::Painter,
        strip: Rect,
        mood: Mood,
        resp: &egui::Response,
    ) {
        let now = self.ctx.input(|i| i.time);
        let layout = self.pet_strip(strip.width());
        let look = self.pet_look();
        let click = resp.clicked().then(|| resp.interact_pointer_pos()).flatten();
        // Los ojos siguen al cursor; si alguien pide permiso, miran la tarjeta «Te necesitan».
        let pointer = self.ctx.input(|i| {
            let inside = i.pointer.has_pointer() && i.viewport().focused.unwrap_or(true);
            i.pointer.latest_pos().filter(|_| inside)
        });
        let gaze = if mood == Mood::Asking { self.pet_watch.attention.or(pointer) } else { pointer };
        let cues = pet::Cues { gaze, pointer };
        let target = click.and_then(|_| self.pet_target());
        let msg = click.map(|_| match target {
            Some(id) => (pet::Tone::Alert, tf("pet.go", &[("agent", &self.display_name(id))])),
            None => (pet::Tone::Chat, self.pet_summary()),
        });
        let mut touched = false;
        for (i, p) in self.pets.iter_mut().enumerate() {
            // Cada mascota tiene su carril para no encimarse (si no entran, se achican o van en dos filas).
            let lane = layout.lane(strip, i);
            let body = p.update_and_paint(painter, overlay, lane, strip, layout.scale, mood, now, &look, &cues);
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
        // La mascota bajo el cursor (o la más cercana, para el menú).
        let near = |pets: &[Pet], pos: egui::Pos2| {
            pets.iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (a.body().center().x - pos.x).abs().total_cmp(&(b.body().center().x - pos.x).abs()))
                .map(|(i, _)| i)
        };
        let hovered = resp.hover_pos().and_then(|pos| self.pets.iter().position(|p| p.body().expand(4.0).contains(pos)));
        if resp.secondary_clicked()
            && let Some(i) = resp.interact_pointer_pos().and_then(|pos| near(&self.pets, pos))
        {
            self.pet_watch.menu_pet = i;
        }
        resp.context_menu(|ui| self.pet_menu(ui));
        if let Some(i) = hovered {
            self.ctx.set_cursor_icon(CursorIcon::PointingHand);
            resp.clone().on_hover_ui_at_pointer(|ui| self.pet_card(ui, i, mood));
        } else if std::env::var_os("NICTALOPE_DEMO_PET_CARD").is_some()
            && let Some(body) = self.pets.first().map(|p| p.body())
            && body.is_positive()
        {
            // Para las capturas: la tarjeta de la primera mascota, como si tuviera el cursor encima.
            let ctx = self.ctx.clone();
            egui::Area::new(Id::unique("pet-card-demo"))
                .order(egui::Order::Tooltip)
                .pivot(Align2::LEFT_BOTTOM)
                .fixed_pos(egui::pos2(body.right() + 8.0, body.top() - 8.0))
                .show(&ctx, |ui| egui::Frame::popup(ui.style()).show(ui, |ui| self.pet_card(ui, 0, mood)));
        }
    }

    /// La tarjeta al pasarle el cursor: cómo está, cómo van las sesiones, lo gastado hoy, el
    /// contexto más lleno y los PR con el CI en rojo.
    fn pet_card(&mut self, ui: &mut egui::Ui, i: usize, mood: Mood) {
        let muted_color = self.ui.muted;
        ui.set_max_width(280.0);
        let name = self.pets.get(i).map(|p| p.species.name.clone()).unwrap_or_default();
        let feel = t(match mood {
            Mood::Sleeping => "pet.mood.sleeping",
            Mood::Idle => "pet.mood.idle",
            Mood::Working => "pet.mood.working",
            Mood::Waiting => "pet.mood.waiting",
            Mood::Asking => "pet.mood.asking",
            Mood::Worried => "pet.mood.worried",
            Mood::Done => "pet.mood.done",
        });
        ui.label(ui_kit::bold(format!("{name} · {feel}"), ui_kit::TEXT_BODY));
        ui.label(RichText::new(self.pet_summary()).size(ui_kit::TEXT_SMALL));
        if let Some(today) = self.pet_today() {
            ui.label(RichText::new(today).size(ui_kit::TEXT_SMALL));
        }
        let ids: Vec<PaneId> = self.tabs.iter().flat_map(|t| leaves(&t.root)).collect();
        if let Some((id, pct)) = ids.iter().filter_map(|&id| Some((id, self.context_warn(id)?))).max_by_key(|(_, p)| *p) {
            let line = tf("pet.card.context", &[("agent", &self.display_name(id)), ("pct", &pct.to_string())]);
            ui.label(RichText::new(line).size(ui_kit::TEXT_SMALL).color(self.ui.working));
        }
        let mut red: Vec<crate::git_info::Pr> = Vec::new();
        for &id in &ids {
            if let Some(pr) = self.git_of(id).and_then(|g| g.pr.clone())
                && pr.checks == crate::git_info::Checks::Fail
                && !red.iter().any(|p| p.url == pr.url)
            {
                red.push(pr);
            }
        }
        for pr in red.iter().take(2) {
            let line = tf("pet.card.ci", &[("n", &pr.number.to_string()), ("title", &truncate(&pr.title, 36))]);
            ui.label(RichText::new(line).size(ui_kit::TEXT_SMALL).color(self.kit().danger));
        }
        if let Some(until) = self.pet_watch.muted_until.filter(|t| Instant::now() < *t) {
            let ts = crate::metrics::now() + until.saturating_duration_since(Instant::now()).as_secs() as i64;
            let local = (ts + crate::metrics::local_offset(ts)).rem_euclid(86_400);
            let hhmm = format!("{:02}:{:02}", local / 3600, local % 3600 / 60);
            ui.label(RichText::new(tf("pet.card.muted", &[("t", &hhmm)])).size(ui_kit::TEXT_SMALL).color(muted_color));
        }
        ui.add_space(4.0);
        ui.label(RichText::new(t("pet.hint")).size(ui_kit::TEXT_TINY).color(muted_color));
    }

    /// «Hoy: 1,2 M tokens · $3.40», de todas las sesiones de Claude del día (con el índice de uso;
    /// se recalcula cada 15 s como mucho).
    fn pet_today(&mut self) -> Option<String> {
        let fresh = self.pet_watch.today.as_ref().is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(15));
        if !fresh {
            let indexer =
                self.pet_watch.indexer.get_or_insert_with(|| crate::metrics::shared_indexer(&self.cfg, &self.wake)).clone();
            let snap = indexer.shared.lock().map(|s| s.snapshot.clone()).ok();
            let line = snap.and_then(|snap| {
                let (tokens, cost) =
                    crate::metrics::today(&snap, crate::metrics::now(), &self.cfg.metrics.prices, &crate::metrics::local_offset);
                (tokens.total() > 0).then(|| {
                    tf("pet.card.today", &[("tokens", &fmt_tokens(tokens.total())), ("cost", &crate::budget::usd(cost))])
                })
            });
            self.pet_watch.today = Some((Instant::now(), line));
        }
        self.pet_watch.today.as_ref().and_then(|(_, line)| line.clone())
    }

    /// El menú del clic derecho: ir a quien te necesita, silenciarla una hora, cambiarla por otra
    /// especie o quitarla (si hay más de una).
    fn pet_menu(&mut self, ui: &mut egui::Ui) {
        let i = self.pet_watch.menu_pet.min(self.pets.len().saturating_sub(1));
        let Some(current) = self.pets.get(i).map(|p| p.species.name.clone()) else { return };
        if let Some(id) = self.pet_target()
            && ui.button(tf("pet.menu.go", &[("agent", &self.display_name(id))])).clicked()
        {
            self.focus_pane(id);
            ui.close();
        }
        let muted = self.pet_muted();
        if ui.button(t(if muted { "pet.menu.unmute" } else { "pet.menu.mute" })).clicked() {
            self.pet_watch.muted_until = (!muted).then(|| Instant::now() + Duration::from_secs(3600));
            self.pet_watch.queue.clear();
            ui.close();
        }
        let mut swap = None;
        ui.menu_button(t("pet.menu.change"), |ui| {
            for name in pet::BUILTIN {
                if ui.selectable_label(*name == current, *name).clicked() {
                    swap = Some(name.to_string());
                    ui.close();
                }
            }
        });
        let mut remove = false;
        if self.pets.len() > 1 && ui.button(t("pet.menu.remove")).clicked() {
            remove = true;
            ui.close();
        }
        let mut names = self.pet_names();
        if let Some(new) = swap.filter(|n| *n != current) {
            names.retain(|n| *n != new);
            match names.iter().position(|n| *n == current) {
                Some(at) => names[at] = new,
                None => names.push(new),
            }
            self.set_pets(names);
        } else if remove {
            names.retain(|n| *n != current);
            self.set_pets(names);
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
            TipAction::Ship => self.run_action(Action::Ship),
            TipAction::NewTask => self.run_action(Action::NewTask),
            TipAction::PrFeedback => self.run_action(Action::PrFeedback),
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
