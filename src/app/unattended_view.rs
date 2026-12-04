//! Agentes sin supervisión: el modo despierto (☕ en la barra de estado) y la vista Horario, con los
//! activadores programados, su próxima ejecución, el último resultado y una franja de 24 h con la
//! jornada y las ventanas de uso de 5 h que quedan abiertas. Ocupa el área del terminal, como las
//! métricas; se abre desde la barra de búsqueda o desde ⚙ Ajustes › Horario (`settings_schedule`,
//! donde el modo despierto y la jornada se guardan en config.toml).

use std::cell::Cell;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::awake::{Keeper, Mode, Reason};
use crate::schedule::{self, PaneRequest, Record, Scheduler};
use crate::ui_kit::{SPACE_M, SPACE_S, TEXT_BODY, TEXT_SMALL, TEXT_TINY};

/// Sin hooks, cuánto se espera a que el agente de un panel nuevo arranque antes de escribirle.
const PANE_READY_WAIT: Duration = Duration::from_secs(6);
/// Con hooks, el margen tras el primer aviso del agente.
const PANE_AFTER_START: Duration = Duration::from_millis(1500);
/// Tope de espera para escribirle a un panel nuevo.
const PANE_GIVE_UP: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Unattended {
    keeper: Option<Keeper>,
    sched: Option<Scheduler>,
    pane_rx: Option<Receiver<PaneRequest>>,
    /// Hay un activador cerca (lo escribe el programador y lo lee el modo despierto).
    upcoming: Arc<AtomicBool>,
    /// El modo del config (`[awake] mode`).
    cfg_mode: Mode,
    /// El modo elegido con el ☕: vale hasta cerrar la app o hasta que cambie `[awake] mode`.
    over: Option<Mode>,
    /// Clic en el ☕ (la barra de estado se dibuja con `&self`).
    click: Cell<bool>,
    pub(super) open: bool,
    /// Día de la franja (lunes = 0); `None` = hoy.
    day: Option<usize>,
    log: Vec<Record>,
    log_version: u64,
    /// Mensajes para paneles recién abiertos: (panel, pedido, abierto, con hooks).
    pending: Vec<(PaneId, PaneRequest, Instant, bool)>,
    /// Los avisos de la config que ya se mostraron (para no repetir el toast en cada recarga).
    warned: Vec<String>,
}

impl App {
    /// Arranca los hilos la primera vez y les pasa la config (también al recargarla).
    pub(super) fn unattended_apply_config(&mut self) {
        let u = &mut self.unattended;
        if u.keeper.is_none() {
            u.keeper = Some(Keeper::start(u.upcoming.clone()));
        }
        match &u.sched {
            Some(s) => s.update(&self.cfg),
            None => {
                let (tx, rx) = mpsc::channel();
                let ctx = self.ctx.clone();
                u.sched = Some(Scheduler::start(&self.cfg, u.upcoming.clone(), tx, Box::new(move || ctx.request_repaint())));
                u.pane_rx = Some(rx);
            }
        }
        let mode = Mode::parse(&self.cfg.awake.mode);
        if mode != u.cfg_mode {
            u.cfg_mode = mode;
            u.over = None;
        }
        // Entradas repetidas de verdad: se avisa al cargar (y al recargar, si cambian).
        let warnings = u.sched.as_ref().map(|s| s.warnings()).unwrap_or_default();
        if warnings != u.warned {
            u.warned = warnings.clone();
            if !warnings.is_empty() {
                self.toast(format!("⚠ {}", warnings.join("\n")));
            }
        }
        self.awake_push();
    }

    fn awake_mode(&self) -> Mode {
        self.unattended.over.unwrap_or(self.unattended.cfg_mode)
    }

    fn awake_push(&self) {
        if let Some(k) = &self.unattended.keeper {
            k.set(self.awake_mode(), self.cfg.awake.display);
        }
    }

    fn awake_set(&mut self, mode: Mode) {
        self.unattended.over = Some(mode);
        self.awake_push();
        self.toast(tf("awake.toast", &[("mode", Self::awake_mode_name(mode))]));
    }

    /// Apagado → siempre → auto → apagado (el ☕ y la acción de la barra de búsqueda).
    pub(super) fn awake_cycle(&mut self) {
        self.awake_set(self.awake_mode().cycle());
    }

    fn awake_mode_name(m: Mode) -> &'static str {
        match m {
            Mode::Off => t("awake.off"),
            Mode::On => t("awake.on"),
            Mode::Auto => t("awake.auto"),
        }
    }

    fn awake_reason_text(r: Reason) -> &'static str {
        match r {
            Reason::Always => t("awake.why_always"),
            Reason::Agents => t("awake.why_agents"),
            Reason::Schedule => t("awake.why_schedule"),
        }
    }

    pub(super) fn unattended_shutdown(&mut self) {
        if let Some(s) = &self.unattended.sched {
            s.shutdown();
        }
        if let Some(mut k) = self.unattended.keeper.take() {
            k.shutdown();
        }
    }

    /// En cada cuadro: el clic del ☕, si hay agentes trabajando y los pedidos de los activadores `pane`.
    pub(super) fn unattended_has_pending(&self) -> bool {
        !self.unattended.pending.is_empty()
    }

    pub(super) fn unattended_tick(&mut self) {
        if self.unattended.click.take() {
            self.awake_cycle();
        }
        let busy =
            self.panes.iter().any(|(id, p)| p.status == Status::Working && self.procs.get(id).is_some_and(|x| x.agent.is_some()));
        if let Some(k) = &self.unattended.keeper {
            k.set_busy(busy);
        }
        let reqs: Vec<PaneRequest> = self.unattended.pane_rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for r in reqs {
            self.schedule_to_pane(r);
        }
        self.schedule_pending();
        if self.unattended.open {
            let secs = if self.unattended.pending.is_empty() { 15 } else { 1 };
            self.ctx.request_repaint_after(Duration::from_secs(secs));
        }
    }

    /// Un activador `pane`: siempre en un panel nuevo de esa carpeta, con ese agente y perfil.
    ///
    /// No se reusa un panel abierto: uno «libre» puede estar esperando un permiso (sin salida, así
    /// que no cuenta como trabajando) o tener un borrador escrito, y el Enter de las 04:00 aprobaría la
    /// opción resaltada o mandaría ese borrador. Un panel nuevo cuesta una pestaña y no toca nada tuyo.
    /// La pestaña nueva no se adueña del teclado: sigues en la que estabas.
    fn schedule_to_pane(&mut self, req: PaneRequest) {
        let e = &req.entry;
        let cwd = profiles::expand(if e.cwd.trim().is_empty() { "~" } else { e.cwd.trim() });
        let command = if e.command.trim().is_empty() { e.agent.trim().to_string() } else { e.command.trim().to_string() };
        let profile = Some(e.profile.trim().to_string()).filter(|p| !p.is_empty());
        let (before, active) = (self.tabs.len(), self.active);
        self.new_tab_in(Some(cwd), Some(&command), profile);
        if self.tabs.len() > before
            && let Some(id) = self.tabs.last().map(|t| t.focused)
        {
            self.active = active.min(self.tabs.len() - 1);
            let hooks = self.cfg.integrations.claude.hooks && crate::mcp::agent_of(&command) == Some("claude");
            self.unattended.pending.push((id, req, Instant::now(), hooks));
        } else if let Some(s) = &self.unattended.sched {
            s.note(&req, false, tf("sched.spawn_failed", &[("cmd", &command), ("e", "-")]));
        }
    }

    /// Escribe el mensaje en los paneles nuevos cuando su agente ya arrancó. Con hooks, si el agente
    /// no avisa que arrancó (p. ej. pide confianza en la carpeta) o pide un permiso, no se escribe:
    /// el Enter respondería ese diálogo.
    fn schedule_pending(&mut self) {
        if self.unattended.pending.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut keep = Vec::new();
        let mut notes = Vec::new();
        for (id, req, opened, hooks) in std::mem::take(&mut self.unattended.pending) {
            let Some(p) = self.panes.get(&id) else {
                notes.push((req, false, t("sched.pane_closed").to_string()));
                continue;
            };
            let asking = p.hook.as_ref().is_some_and(|h| h.needs_permission);
            let ready = if hooks { p.hook.is_some() } else { opened.elapsed() >= PANE_READY_WAIT };
            if ready && !asking {
                let msg =
                    if req.entry.message.trim().is_empty() { "hola".to_string() } else { req.entry.message.trim().to_string() };
                self.orch.outbox.paste_at(id, msg, if hooks { now + PANE_AFTER_START } else { now });
                notes.push((req, true, t("sched.sent_to_pane").to_string()));
            } else if opened.elapsed() >= PANE_GIVE_UP {
                let why = if asking { t("sched.pane_busy") } else { t("sched.pane_not_ready") };
                notes.push((req, false, why.to_string()));
            } else {
                keep.push((id, req, opened, hooks));
            }
        }
        if let Some(s) = &self.unattended.sched {
            for (req, ok, out) in notes {
                s.note(&req, ok, out);
            }
        }
        if !keep.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.unattended.pending = keep;
    }

    /// ☕ en la barra de estado: encendido (acento), en espera (auto) o apagado; clic = cambiar.
    pub(super) fn awake_indicator(&self, ui: &mut egui::Ui) {
        let Some(k) = &self.unattended.keeper else { return };
        let mode = self.awake_mode();
        let active = k.active();
        // Activo: pastilla con el acento y la palabra, para verlo de un vistazo. Si no, el ☕ solo
        // (más grande que el texto de la barra, para que se encuentre).
        let (text, color) = match (mode, active) {
            (_, true) => {
                let word = t("awake.badge");
                (if mode == Mode::Auto { format!("☕ {word} · auto") } else { format!("☕ {word}") }, self.ui.accent)
            }
            (Mode::Auto, false) => ("☕ auto".to_string(), self.ui.muted),
            (_, false) => ("☕".to_string(), self.ui.muted.gamma_multiply(0.8)),
        };
        let mut hover = if active {
            let why = k.reason().map(Self::awake_reason_text).unwrap_or("");
            tf("awake.hover_on", &[("why", why)])
        } else {
            tf("awake.hover_off", &[("mode", Self::awake_mode_name(mode))])
        };
        if let Some(e) = k.error() {
            hover = format!("{hover}\n⚠ {e}");
        }
        hover = format!("{hover}\n{}", t("awake.hover_click"));
        let size = if active { 12.5 } else { 14.5 };
        let galley = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(size), color);
        let pad = vec2(8.0, 3.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 2.0 * pad.x, 22.0), Sense::click());
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            if active {
                p.rect_filled(rect, CornerRadius::same(5), color.gamma_multiply(0.18));
                p.rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.0, color.gamma_multiply(0.6)), egui::StrokeKind::Inside);
            } else {
                let fill = if resp.hovered() { lift(self.ui.surface, 0.10) } else { lift(self.ui.surface, 0.04) };
                p.rect_filled(rect, CornerRadius::same(5), fill);
                p.rect_stroke(
                    rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0, self.ui.muted.gamma_multiply(0.22)),
                    egui::StrokeKind::Inside,
                );
            }
            let text_pos = egui::pos2(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5);
            p.galley(text_pos, galley, color);
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t("awake.title")));
        let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hover);
        if resp.clicked() {
            self.unattended.click.set(true);
        }
    }

    pub(super) fn schedule_open(&self) -> bool {
        self.unattended.open
    }

    pub(super) fn toggle_schedule(&mut self) {
        if self.unattended.open {
            self.close_schedule();
        } else {
            self.review = None;
            self.reader = None;
            self.metrics = None;
            self.flight = None;
            self.hints = None;
            self.term_search.close();
            self.unattended.open = true;
            self.unattended.log_version = 0;
        }
    }

    pub(super) fn close_schedule(&mut self) {
        self.unattended.open = false;
        if let Some(id) = self.focused_id() {
            self.focus_pane(id);
        }
    }

    pub(super) fn schedule_ui(&mut self, ui: &mut egui::Ui) {
        let Some(sched) = &self.unattended.sched else { return };
        let entries = sched.entries();
        let version = sched.version();
        if version != self.unattended.log_version {
            self.unattended.log = schedule::read_log(12);
            self.unattended.log_version = version;
        }
        let k = self.kit();
        let mut run_now: Option<String> = None;
        let mut set_mode: Option<Mode> = None;
        let mut open_config = false;

        let head = k.header(
            ui,
            "schedule-head",
            t("sched.title"),
            t("sched.close"),
            |_| {},
            |ui| {
                if ui.add(k.small_button(t("sched.open_log"))).clicked() {
                    platform::open_text(&schedule::log_path());
                }
            },
        );
        let close = head.close;

        egui::CentralPanel::default().frame(egui::Frame::new().fill(self.theme.bg).inner_margin(Margin::same(16))).show(
            ui,
            |ui| {
                egui::ScrollArea::vertical().id_salt("schedule-body").auto_shrink([false, false]).show(ui, |ui| {
                    // Tope de lectura cómoda, pero nunca más ancho que la ventana (si no, el texto se corta).
                    ui.set_max_width(ui.available_width().min(980.0));
                    self.awake_section(ui, &mut set_mode);
                    ui.add_space(18.0);
                    self.schedule_section(ui, &entries, &mut run_now, &mut open_config);
                    ui.add_space(18.0);
                    self.day_strip_section(ui, &entries);
                    ui.add_space(18.0);
                    self.schedule_log_section(ui);
                });
            },
        );

        if let Some(m) = set_mode {
            self.awake_set(m);
        }
        if let Some(id) = run_now
            && let Some(s) = &self.unattended.sched
        {
            s.run_now(&id);
            let name = entries.iter().find(|v| v.id == id).map(|v| v.entry.key()).unwrap_or(id);
            self.toast(tf("sched.running", &[("name", &name)]));
        }
        if open_config {
            self.run_action(Action::OpenConfig);
        }
        if close {
            self.close_schedule();
        }
    }

    fn awake_section(&self, ui: &mut egui::Ui, set_mode: &mut Option<Mode>) {
        let Some(k) = &self.unattended.keeper else { return };
        let kit = self.kit();
        let (text, muted, accent) = (kit.text, kit.muted, kit.accent);
        kit.section_title(ui, t("awake.title"));
        kit.card(ui, false, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let mode = self.awake_mode();
                for m in [Mode::Off, Mode::On, Mode::Auto] {
                    if ui.selectable_label(mode == m, RichText::new(Self::awake_mode_name(m)).size(TEXT_BODY)).clicked()
                        && mode != m
                    {
                        *set_mode = Some(m);
                    }
                }
                ui.add_space(10.0);
                let line = if k.active() {
                    let why = k.reason().map(Self::awake_reason_text).unwrap_or("");
                    let display = if self.cfg.awake.display { t("awake.with_display") } else { "" };
                    RichText::new(format!("☕ {}{display}", tf("awake.active", &[("why", why)]))).color(accent)
                } else {
                    RichText::new(t("awake.inactive")).color(muted)
                };
                ui.label(line.size(TEXT_BODY));
            });
            if let Some(e) = k.error() {
                kit.error(ui, format!("⚠ {e}"));
            }
            ui.add_space(SPACE_S);
            let hours = format!("{}", self.cfg.awake.auto_hours);
            ui.label(RichText::new(tf("awake.explain", &[("h", &hours)])).size(TEXT_SMALL).color(text));
            ui.label(kit.muted(t("awake.lid_note"), TEXT_TINY));
        });
    }

    fn schedule_section(
        &self,
        ui: &mut egui::Ui,
        entries: &[schedule::EntryView],
        run_now: &mut Option<String>,
        open_config: &mut bool,
    ) {
        let kit = self.kit();
        let (text, muted, accent, red) = (kit.text, kit.muted, kit.accent, kit.danger);
        kit.section_title(ui, t("sched.triggers"));
        let hours = format!("{}", self.cfg.schedule_view.window_hours);
        ui.label(RichText::new(tf("sched.explain", &[("h", &hours)])).size(TEXT_SMALL).color(text));
        for w in &self.unattended.warned {
            kit.error(ui, format!("⚠ {w}"));
        }
        if !self.unattended.sched.as_ref().is_none_or(|s| s.is_leader()) {
            kit.hint(ui, t("sched.follower"));
        }
        ui.add_space(SPACE_M);
        if entries.is_empty() {
            kit.card(ui, false, |ui| {
                ui.set_width(ui.available_width());
                kit.hint(ui, t("sched.empty"));
                if ui.add(kit.button(t("sched.open_config"))).clicked() {
                    *open_config = true;
                }
            });
            return;
        }
        let now = schedule::now();
        for v in entries {
            let e = &v.entry;
            kit.card(ui, false, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let dot = if e.enabled && v.plan.is_ok() { accent } else { muted };
                    ui.label(RichText::new("●").size(TEXT_SMALL).color(dot));
                    ui.label(kit.lead(e.key()));
                    let mut meta = format!("{} · {} · {} · {}", e.days, e.at, e.who(), e.mode);
                    if !e.profile.trim().is_empty() {
                        meta.push_str(&format!(" · {}", e.profile.trim()));
                    }
                    ui.label(kit.muted(meta, TEXT_SMALL));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if v.running {
                            ui.add(egui::Spinner::new().size(12.0).color(muted));
                            ui.label(kit.muted(t("sched.running_now"), TEXT_SMALL));
                        } else if ui.add_enabled(v.plan.is_ok(), kit.small_button(t("sched.run_now"))).clicked() {
                            *run_now = Some(v.id.clone());
                        }
                    });
                });
                match (&v.plan, v.next) {
                    (Err(err), _) => {
                        ui.label(RichText::new(format!("✗ {err}")).size(ui_kit::TEXT_SMALL).color(red));
                    }
                    (Ok(_), _) if !e.enabled => {
                        ui.label(RichText::new(t("sched.disabled")).size(ui_kit::TEXT_SMALL).color(muted));
                    }
                    (Ok(_), Some(n)) => {
                        let when = schedule::fmt_when(n, now);
                        let rel = schedule::fmt_span(n - now);
                        ui.label(
                            RichText::new(tf("sched.next", &[("when", &when), ("in", &rel)]))
                                .size(ui_kit::TEXT_SMALL)
                                .color(text),
                        );
                    }
                    (Ok(_), None) => {}
                }
                if let Some(r) = &v.last {
                    let color = match (r.kind.as_str(), r.ok) {
                        ("skipped", _) => self.ui.working,
                        (_, true) => muted,
                        (_, false) => red,
                    };
                    ui.label(
                        RichText::new(tf("sched.last", &[("r", &schedule::record_line(r))]))
                            .size(ui_kit::TEXT_SMALL)
                            .color(color),
                    );
                    // En las saltadas el porqué ya va en la línea de arriba.
                    if let Some(first) = r.out.lines().rev().find(|l| !l.trim().is_empty()).filter(|_| r.kind != "skipped") {
                        ui.label(RichText::new(first).size(ui_kit::TEXT_TINY).monospace().color(muted));
                    }
                }
            });
            ui.add_space(6.0);
        }
    }

    /// La franja de 24 h del día elegido: jornada, activadores y ventanas de uso.
    fn day_strip_section(&mut self, ui: &mut egui::Ui, entries: &[schedule::EntryView]) {
        let now = schedule::now();
        let today = schedule::weekday(schedule::local_day(now, &schedule::offset));
        // NICTALOPE_DEMO_SCHEDULE_DAY=0..6: el día que muestra la franja al abrir (para las capturas).
        let demo_day = std::env::var("NICTALOPE_DEMO_SCHEDULE_DAY").ok().and_then(|d| d.parse::<usize>().ok()).filter(|d| *d < 7);
        let day = self.unattended.day.or(demo_day).unwrap_or(today);
        let kit = self.kit();
        let (text, muted, accent, working) = (kit.text, kit.muted, kit.accent, self.ui.working);
        ui.horizontal(|ui| {
            ui.label(kit.lead(t("sched.strip_title")));
            ui.add_space(10.0);
            for (i, key) in schedule::DAY_KEYS.iter().enumerate() {
                let label = if i == today { format!("{} ·", t(key)) } else { t(key).to_string() };
                if ui.selectable_label(day == i, RichText::new(label).size(ui_kit::TEXT_SMALL)).clicked() {
                    self.unattended.day = Some(i);
                }
            }
        });
        ui.add_space(6.0);
        let triggers: Vec<(u32, String)> = entries
            .iter()
            .filter(|v| v.entry.enabled)
            .filter_map(|v| v.plan.as_ref().ok().filter(|p| p.days[day]).map(|p| (p.at, v.entry.key())))
            .collect();
        let view = &self.cfg.schedule_view;
        let workday = view.workday();
        let len = view.window_secs();
        let wins = schedule::day_windows(&triggers.iter().map(|(a, _)| *a).collect::<Vec<_>>(), workday, len);

        let width = ui.available_width().min(980.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 132.0), Sense::hover());
        let painter = ui.painter_at(rect.expand(2.0));
        let gutter = 74.0;
        let x0 = rect.left() + gutter;
        let x1 = rect.right() - 8.0;
        let xs = |secs: i64| x0 + (x1 - x0) * (secs.clamp(0, 86_400) as f32 / 86_400.0);
        let font = FontId::proportional(ui_kit::TEXT_TINY);
        let (row_hours, row_work, row_trig, row_win) =
            (rect.top() + 2.0, rect.top() + 22.0, rect.top() + 48.0, rect.top() + 90.0);
        let (row_h, trig_h) = (22.0, 36.0);
        // Rótulos de los carriles.
        for (y, h, key) in [
            (row_work, row_h, "sched.lane_workday"),
            (row_trig, trig_h, "sched.lane_triggers"),
            (row_win, row_h, "sched.lane_windows"),
        ] {
            painter.text(egui::pos2(rect.left(), y + h / 2.0), Align2::LEFT_CENTER, t(key), font.clone(), muted);
        }
        // Horas.
        for h in (0..=24).step_by(3) {
            let x = xs(h * 3600);
            painter.text(egui::pos2(x, row_hours), Align2::CENTER_TOP, format!("{h}"), font.clone(), muted);
            painter.line_segment(
                [egui::pos2(x, row_work - 2.0), egui::pos2(x, row_win + row_h + 2.0)],
                Stroke::new(1.0, muted.gamma_multiply(0.18)),
            );
        }
        for (y, h) in [(row_work, row_h), (row_trig, trig_h), (row_win, row_h)] {
            let track = Rect::from_min_max(egui::pos2(x0, y), egui::pos2(x1, y + h));
            painter.rect_filled(track, CornerRadius::same(4), muted.gamma_multiply(0.08));
        }
        // Jornada.
        if let Some((ws, we)) = workday {
            let r = Rect::from_min_max(egui::pos2(xs(ws as i64), row_work), egui::pos2(xs(we as i64), row_work + row_h));
            painter.rect_filled(r, CornerRadius::same(4), accent.gamma_multiply(0.22));
            let label = format!("{}–{}", hm(ws as i64), hm(we as i64));
            painter.text(r.center(), Align2::CENTER_CENTER, label, font.clone(), text);
        }
        // Activadores: si dos rótulos se pisan, el segundo baja un renglón.
        let mut sorted = triggers.clone();
        sorted.sort_by_key(|(at, _)| *at);
        let mut ends = [f32::MIN; 2];
        for (at, name) in &sorted {
            let x = xs(*at as i64);
            painter.line_segment(
                [egui::pos2(x, row_trig), egui::pos2(x, row_win + row_h)],
                Stroke::new(1.5, working.gamma_multiply(0.85)),
            );
            let galley = painter.layout_no_wrap(format!("{} {}", hm(*at as i64), name), font.clone(), text);
            let level = ends.iter().position(|e| *e < x).unwrap_or(0);
            let y = row_trig + 10.0 + level as f32 * 16.0;
            ends[level] = x + 7.0 + galley.size().x + 6.0;
            painter.circle_filled(egui::pos2(x, y), 4.0, working);
            painter.galley(egui::pos2(x + 7.0, y - galley.size().y / 2.0), galley, text);
        }
        // Ventanas de 5 h (las de los activadores, llenas; las que abriría tu trabajo, solo el borde).
        let mut hovered = None;
        for (i, w) in wins.iter().enumerate() {
            let r = Rect::from_min_max(
                egui::pos2(xs(w.start) + 1.0, row_win + 2.0),
                egui::pos2(xs(w.end) - 1.0, row_win + row_h - 2.0),
            );
            if w.by_trigger {
                painter.rect_filled(r, CornerRadius::same(4), working.gamma_multiply(0.55));
            } else {
                painter.rect_filled(r, CornerRadius::same(4), muted.gamma_multiply(0.12));
                painter.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, muted), egui::StrokeKind::Inside);
            }
            let label = format!("{}–{}", hm(w.start), hm(w.end));
            if r.width() > 54.0 {
                painter.text(r.center(), Align2::CENTER_CENTER, label, font.clone(), text);
            }
            if resp.hover_pos().is_some_and(|p| r.contains(p)) {
                hovered = Some(i);
            }
        }
        // Ahora.
        if day == today {
            let x = xs(schedule::local_secs(now, &schedule::offset));
            painter.line_segment(
                [egui::pos2(x, row_work - 4.0), egui::pos2(x, row_win + row_h + 4.0)],
                Stroke::new(1.5, kit.danger),
            );
        }
        if let Some(i) = hovered {
            let w = wins[i];
            let who = if w.by_trigger { t("sched.win_by_trigger") } else { t("sched.win_by_work") };
            resp.on_hover_text(format!("{}–{} · {who}", hm(w.start), hm(w.end)));
        }
        ui.add_space(4.0);
        let summary = match (wins.iter().filter(|w| w.by_trigger).count(), workday) {
            (0, _) => t("sched.strip_none").to_string(),
            (_, Some((ws, _))) => {
                // La ventana con la que arranca tu jornada y cuándo se renueva.
                match wins.iter().find(|w| w.start <= ws as i64 && w.end > ws as i64) {
                    Some(w) => tf("sched.strip_workday", &[("start", &hm(ws as i64)), ("end", &hm(w.end))]),
                    None => t("sched.strip_fresh").to_string(),
                }
            }
            _ => String::new(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("■").size(ui_kit::TEXT_SMALL).color(working.gamma_multiply(0.7)));
            ui.label(RichText::new(t("sched.win_by_trigger")).size(ui_kit::TEXT_TINY).color(muted));
            ui.add_space(8.0);
            ui.label(RichText::new("□").size(ui_kit::TEXT_SMALL).color(muted));
            ui.label(RichText::new(t("sched.win_by_work")).size(ui_kit::TEXT_TINY).color(muted));
            ui.add_space(8.0);
            ui.label(RichText::new(summary).size(ui_kit::TEXT_TINY).color(text));
        });
    }

    /// La sección «Horario» de ⚙ Ajustes: el modo despierto y la jornada (van al borrador y se
    /// guardan con «Guardar») y los activadores con su próxima ejecución. Devuelve `true` si se pidió
    /// «Abrir Horario».
    pub(super) fn settings_schedule(&self, ui: &mut egui::Ui, o: &mut crate::settings::ScheduleOpts) -> bool {
        let kit = self.kit();
        let (text, muted, accent, warn) = (kit.text, kit.muted, kit.accent, kit.warn);
        let head = |ui: &mut egui::Ui, title: &str| {
            ui.add_space(SPACE_M);
            kit.section_title(ui, title);
        };
        kit.hint(ui, t("settings.sched_hint"));

        head(ui, t("awake.title"));
        ui.horizontal(|ui| {
            for m in [Mode::Off, Mode::On, Mode::Auto] {
                let r = ui.selectable_label(o.awake == m, RichText::new(Self::awake_mode_name(m)).size(TEXT_BODY));
                let name = Self::awake_mode_name(m);
                a11y_view::name_node(
                    ui.ctx(),
                    r.id,
                    Some(Role::RadioButton),
                    || tf("settings.awake_a11y", &[("mode", name)]),
                    Some(o.awake == m),
                );
                if r.clicked() {
                    o.awake = m;
                }
            }
        });
        let hint = match o.awake {
            Mode::Off => t("settings.awake_off_hint").to_string(),
            Mode::On => t("settings.awake_on_hint").to_string(),
            Mode::Auto => tf("settings.awake_auto_hint", &[("h", &format!("{}", self.cfg.awake.auto_hours))]),
        };
        ui.label(kit.muted(hint, TEXT_TINY));
        ui.add_space(SPACE_S);
        ui.add_enabled_ui(o.awake != Mode::Off, |ui| {
            kit.toggle(ui, &mut o.display, t("settings.awake_display"), None);
        });
        if let Some(over) = self.unattended.over.filter(|m| *m != o.awake) {
            let line = tf("settings.awake_override", &[("mode", Self::awake_mode_name(over))]);
            ui.label(RichText::new(format!("☕ {line}")).size(TEXT_TINY).color(warn));
        }
        if let Some(e) = self.unattended.keeper.as_ref().and_then(|k| k.error()) {
            kit.error(ui, format!("⚠ {e}"));
        }

        head(ui, t("settings.workday"));
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut o.workday).hint_text("09:00-18:00").desired_width(120.0));
            a11y_view::name_node(ui.ctx(), r.id, None, || t("settings.workday_a11y").into(), None);
            ui.label(kit.muted(t("settings.workday_hint"), TEXT_TINY));
        });
        if !crate::settings::workday_ok(&o.workday) {
            ui.label(RichText::new(tf("settings.workday_bad", &[("v", o.workday.trim())])).size(TEXT_TINY).color(warn));
        }

        head(ui, t("sched.triggers"));
        let entries = self.unattended.sched.as_ref().map(|s| s.entries()).unwrap_or_default();
        if entries.is_empty() {
            kit.hint(ui, t("sched.empty"));
        }
        let now = schedule::now();
        for v in &entries {
            let e = &v.entry;
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let on = e.enabled && v.plan.is_ok();
                ui.label(RichText::new("●").size(TEXT_TINY).color(if on { accent } else { muted }));
                ui.label(RichText::new(e.key()).size(TEXT_BODY).color(text));
                ui.label(kit.muted(format!("{} · {} · {}", e.days, e.at, e.who()), TEXT_TINY));
            });
            let line = match (&v.plan, v.next) {
                (Err(err), _) => format!("✗ {err}"),
                (Ok(_), _) if !e.enabled => t("sched.disabled").to_string(),
                (Ok(_), Some(n)) => {
                    tf("sched.next", &[("when", &schedule::fmt_when(n, now)), ("in", &schedule::fmt_span(n - now))])
                }
                (Ok(_), None) => String::new(),
            };
            if !line.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(kit.muted(line, TEXT_TINY));
                });
            }
        }
        ui.add_space(SPACE_S);
        ui.label(kit.muted(t("settings.sched_edit"), TEXT_TINY));
        ui.add_space(SPACE_M);
        ui.add(kit.button(format!("🕓 {}", t("settings.open_schedule")))).clicked()
    }

    fn schedule_log_section(&self, ui: &mut egui::Ui) {
        let kit = self.kit();
        let (text, muted) = (kit.text, kit.muted);
        kit.section_title(ui, t("sched.log"));
        if self.unattended.log.is_empty() {
            kit.hint(ui, t("sched.log_empty"));
            return;
        }
        egui::Grid::new("schedule-log").num_columns(3).spacing([14.0, 4.0]).show(ui, |ui| {
            for r in self.unattended.log.iter().rev() {
                ui.label(RichText::new(&r.name).size(ui_kit::TEXT_SMALL).color(text));
                ui.label(RichText::new(schedule::record_line(r)).size(ui_kit::TEXT_SMALL).color(muted));
                let first = r.out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
                let first: String = first.chars().take(90).collect();
                ui.label(RichText::new(first).size(ui_kit::TEXT_TINY).monospace().color(muted));
                ui.end_row();
            }
        });
    }
}

/// Segundos desde la medianoche a "H:MM" (más allá de 24 h da la vuelta).
fn hm(secs: i64) -> String {
    let s = secs.rem_euclid(86_400);
    format!("{}:{:02}", s / 3600, s % 3600 / 60)
}
