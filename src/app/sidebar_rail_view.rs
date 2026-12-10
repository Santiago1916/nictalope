//! El riel de solo íconos (`[sidebar] style = "rail"`, la distribución «Compacto», ⌘⌥B): arriba
//! «＋» (nueva sesión) y el botón para expandir al sidebar normal; una fila por panel con el ícono o
//! la inicial del agente en el color de su estado y un punto si algo espera en «Te necesitan»; abajo
//! ⚙ Ajustes. Clic enfoca, clic derecho abre el menú de la tarjeta y ⌘ + clic elige para difusión.
//!
//! También vive acá lo que comparten el riel y las tarjetas del sidebar normal: el contenedor del
//! panel, el menú «Nueva sesión», el subtítulo de la tarjeta, su grupo y su menú contextual. La
//! lógica sin dibujo está en `crate::sidebar_rail`.

use super::*;
use crate::distribution::{MAX_WIDTH, MIN_WIDTH, RAIL_WIDTH, Side};
use crate::sidebar_rail::{RailState, Signals, Tip, glyph};
use budget_view::BudgetAct;
use orchestrate_view::OrchAct;
use share_view::PaneExtra;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use stuck_view::StuckAct;

/// Paso de la demo (`NICTALOPE_DEMO_RAIL`) y el panel al que apunta.
static DEV_STEP: AtomicUsize = AtomicUsize::new(0);
static DEV_TARGET: AtomicUsize = AtomicUsize::new(1);
/// Las respuestas de los permisos simulados (si se soltaran, el pedido se daría por respondido).
static DEV_REPLIES: Mutex<Vec<Receiver<String>>> = Mutex::new(Vec::new());
/// La carpeta de las pestañas que abre la demo (`cd:`).
static DEV_CWD: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Alto de cada fila del riel.
const ROW: f32 = 42.0;
/// Radio del círculo del ícono.
const AVATAR: f32 = 14.0;
/// Margen horizontal del riel (a cada lado).
const RAIL_MARGIN: i8 = 6;

/// Lo que se eligió en el menú contextual de una tarjeta o fila del riel, o en sus filas extra (se
/// aplica después de dibujar).
#[derive(Default)]
pub(super) struct CardActs {
    pub(super) side: Option<Arrange>,
    pub(super) review: Option<PaneId>,
    pub(super) reader: Option<PaneId>,
    pub(super) flight: Option<PaneId>,
    pub(super) checkpoints: Option<PaneId>,
    pub(super) orch: Option<OrchAct>,
    pub(super) extra: Option<PaneExtra>,
    pub(super) compact: Option<PaneId>,
    pub(super) stuck: Option<StuckAct>,
    pub(super) budget: Option<BudgetAct>,
    /// Open the pane's folder and agent with another profile.
    pub(super) profile: Option<(PaneId, String)>,
}

impl App {
    /// El contenedor del sidebar: el normal se arrastra entre `MIN_WIDTH` y `MAX_WIDTH`; el riel
    /// tiene ancho fijo. El id lleva lado, estilo y época: así un ancho elegido en Distribución se
    /// ve (egui recuerda el anterior por id).
    pub(super) fn sidebar_panel(&self, fill: Color32) -> egui::Panel {
        let place = self.sidebar_place;
        let id = ("sidebar", place.side, place.rail, place.epoch);
        let panel = if self.sidebar_on_right() { egui::Panel::right(id) } else { egui::Panel::left(id) };
        let panel = panel.show_separator_line(false);
        if place.rail {
            panel
                .resizable(false)
                .exact_size(RAIL_WIDTH)
                .frame(egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(RAIL_MARGIN, 6)))
        } else {
            panel
                .resizable(true)
                .default_size(place.width)
                .size_range(MIN_WIDTH..=MAX_WIDTH)
                .frame(egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(10, 6)))
        }
    }

    /// ⌘⌥B: riel de solo íconos o sidebar normal (y, si estaba oculto, lo muestra).
    pub(super) fn toggle_rail(&mut self) {
        let rail = !self.sidebar_place.rail;
        self.sidebar_place.set_rail(rail);
        self.sidebar_visible = true;
    }

    /// Al abrir: el riel guardado en el estado gana sobre `[sidebar] style`, como el ⌘B.
    pub(super) fn restore_rail(&mut self, saved: Option<bool>) {
        if let Some(rail) = saved {
            self.sidebar_place.set_rail(rail);
        }
    }

    /// Espacio antes de la primera pestaña: en macOS, lo que tapan los botones de la ventana cuando
    /// no hay sidebar a la izquierda o el de la izquierda es el riel (más angosto que los botones).
    /// `None`: no hace falta.
    pub(super) fn tabs_lead(&self) -> Option<f32> {
        let mac = |w: f32| if IS_MAC { w } else { 0.0 };
        if !self.sidebar_visible || self.sidebar_on_right() {
            Some(mac(72.0))
        } else if self.sidebar_place.rail && IS_MAC {
            Some((78.0 - RAIL_WIDTH).max(0.0))
        } else {
            None
        }
    }

    /// El menú «Nueva sesión»: los lanzadores del config y, con perfiles, con qué cuenta abrir.
    /// Devuelve el botón y el (comando, perfil) elegido.
    pub(super) fn new_session_menu(
        &self,
        ui: &mut egui::Ui,
        label: impl Into<egui::WidgetText>,
    ) -> (egui::Response, Option<(String, Option<String>)>) {
        let mut launch = None;
        let r = ui.menu_button(label, |ui| {
            for l in &self.cfg.launchers {
                if self.cfg.profiles.is_empty() {
                    if ui.button(&l.name).clicked() {
                        launch = Some((l.command.clone(), None));
                    }
                } else {
                    // Con perfiles, cada lanzador pregunta con qué cuenta abrir.
                    ui.menu_button(&l.name, |ui| {
                        for p in &self.cfg.profiles {
                            if self.profile_entry(ui, p) {
                                launch = Some((l.command.clone(), Some(p.name.clone())));
                            }
                        }
                    });
                }
            }
        });
        (r.response, launch)
    }

    /// El botón chico que pasa del sidebar normal al riel (a la derecha del «＋ Nueva sesión»).
    pub(super) fn rail_collapse_button(&self, ui: &mut egui::Ui) -> bool {
        let arrow = if self.sidebar_on_right() { "»" } else { "«" };
        let mut clicked = false;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let btn = egui::Button::new(RichText::new(arrow).size(ui_kit::TEXT_BODY).color(self.ui.muted)).frame(false).small();
            let r = ui.add(btn);
            a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || t("rail.collapse").into(), None);
            clicked = r.on_hover_text(t("rail.collapse")).clicked();
        });
        clicked
    }

    /// El grupo (carpeta) de un panel en el sidebar: con cauce, el repo de la instancia; si no, la
    /// carpeta del panel.
    pub(super) fn pane_group(&self, id: PaneId) -> String {
        let proc = self.procs.get(&id);
        proc.and_then(|x| x.cauce.as_ref())
            .and_then(|c| c.repo.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                proc.and_then(|x| x.cwd.as_ref())
                    .and_then(|c| c.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "~".into())
            })
    }

    /// El subtítulo de la tarjeta: estado (o el programa en primer plano), tareas, subagentes, cola,
    /// verificación y, con un agente, su nombre y la tarea de cauce que tiene tomada.
    pub(super) fn card_sub(&self, id: PaneId) -> String {
        let Some(p) = self.panes.get(&id) else { return String::new() };
        let proc = self.procs.get(&id);
        let agent = proc.and_then(|x| x.agent);
        let sub = match p.status {
            Status::Working => t("status.working").to_string(),
            Status::Done => t("status.done").to_string(),
            Status::Waiting => t("status.waiting").to_string(),
            Status::Idle => {
                proc.and_then(|x| x.foreground.clone()).filter(|f| !is_shell(f)).unwrap_or_else(|| t("status.idle").into())
            }
        };
        // Con cauce, la tarea que tiene tomada el runner de este agente.
        let task = agent.and_then(|a| proc.and_then(|x| x.cauce.as_ref()).and_then(|c| c.task_for(a)).map(str::to_string));
        let sub = match &p.hook {
            Some(h) if h.needs_permission => t("status.permission").to_string(),
            Some(h) => {
                let mut s = sub;
                let done = h.tasks.iter().filter(|x| x.2).count();
                if !h.tasks.is_empty() {
                    s = format!(
                        "{s} · {}",
                        tf("status.tasks", &[("done", &done.to_string()), ("all", &h.tasks.len().to_string())])
                    );
                }
                if !h.subagents.is_empty() {
                    s = format!("{s} · {}", tf("status.subagents", &[("n", &h.subagents.len().to_string())]));
                }
                if h.compacting {
                    s = format!("{s} · {}", t("status.compacting"));
                }
                s
            }
            None => sub,
        };
        let sub = match self.queued(id) {
            0 => sub,
            n => format!("{sub} · {}", tf("queue.count", &[("n", &n.to_string())])),
        };
        let sub = match self.verify_badge(id) {
            Some(b) => format!("{sub} · {b}"),
            None => sub,
        };
        let sub = if self.ide_pending(id) { t("ide.pending_sub").to_string() } else { sub };
        match (agent, &task) {
            (Some(a), Some(t)) => format!("{a} · {sub} · {t}"),
            (Some(a), None) => format!("{a} · {sub}"),
            (None, _) => sub,
        }
    }

    /// El menú contextual de la tarjeta de un panel (el mismo en el riel).
    pub(super) fn card_menu(&self, ui: &mut egui::Ui, id: PaneId, acts: &mut CardActs) {
        self.stuck_menu(ui, id, &mut acts.stuck);
        ui.label(RichText::new(t("menu.split_view")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        for (label, z) in [("a la derecha", Zone::Right), ("abajo", Zone::Bottom)] {
            if ui.button(label).clicked() {
                acts.side = Some(Arrange::Attach(DragItem::Pane(id), z));
                ui.close();
            }
        }
        ui.separator();
        if ui.button(t("menu.to_new_tab")).clicked() {
            acts.side = Some(Arrange::Detach(id));
            ui.close();
        }
        for (key, slot) in [
            ("menu.review", &mut acts.review),
            ("menu.reader", &mut acts.reader),
            ("menu.flight", &mut acts.flight),
            ("menu.checkpoints", &mut acts.checkpoints),
        ] {
            if ui.button(t(key)).clicked() {
                *slot = Some(id);
                ui.close();
            }
        }
        if let Some(a) = self.orch_menu(ui, id) {
            acts.orch = Some(a);
        }
        self.pane_menu_extras(ui, id, &mut acts.extra);
        if let Some(x) = self.switch_profile_menu(ui, id) {
            acts.profile = Some(x);
        }
        if let Some(b) = self.budget_menu(ui, id) {
            acts.budget = Some(b);
        }
        if self.context_menu_compact(ui, id) {
            acts.compact = Some(id);
        }
    }

    pub(super) fn apply_card_acts(&mut self, a: CardActs) {
        if let Some(x) = a.side {
            self.apply_arrange(x);
        }
        if let Some(id) = a.review {
            self.open_review(id);
        }
        if let Some(id) = a.reader {
            self.open_reader(id);
        }
        if let Some(id) = a.flight {
            self.open_flight(id);
        }
        if let Some(id) = a.checkpoints {
            self.open_checkpoints(id);
        }
        if let Some(x) = a.orch {
            self.apply_orch(x);
        }
        if let Some(e) = a.extra {
            self.apply_pane_extra(e);
        }
        if let Some(id) = a.compact {
            self.send_compact(id);
        }
        if let Some(x) = a.stuck {
            self.apply_stuck(x);
        }
        if let Some(b) = a.budget {
            self.budget_apply(b);
        }
        if let Some((id, profile)) = a.profile {
            self.open_with_profile(id, profile);
        }
    }

    // ------------------------------------------------------------ el riel

    fn rail_color(&self, s: RailState) -> Color32 {
        let k = self.kit();
        match s {
            RailState::Permission => k.danger,
            RailState::Stuck => k.stuck,
            RailState::Waiting => self.ui.waiting,
            RailState::Done => self.ui.done,
            RailState::ContextHigh => k.warn,
            RailState::Working => self.ui.working,
            RailState::Idle => self.status_color(Status::Idle),
        }
    }

    /// Pedidos de permiso del panel en «Te necesitan».
    fn needs_you(&self, id: PaneId) -> usize {
        self.approvals.iter().filter(|a| a.pane == id).count()
    }

    /// Estado, tooltip y el porcentaje de contexto si pasó el umbral.
    fn rail_row(&self, id: PaneId) -> (RailState, Tip, Option<u8>) {
        let p = self.panes.get(&id);
        let ctx = self.context_warn(id);
        let stuck = self.stuck_card(id);
        let needs = self.needs_you(id);
        let signals = Signals {
            permission: needs > 0 || p.and_then(|p| p.hook.as_ref()).is_some_and(|h| h.needs_permission),
            stuck: stuck.is_some(),
            context_high: ctx.is_some(),
        };
        let state = RailState::of(p.map_or(Status::Idle, |p| p.status), signals);
        let git = self.git_of(id);
        let branch = git.as_ref().and_then(|g| g.repo.as_ref()).map(|r| {
            let name = r.branch.clone().unwrap_or_else(|| r.head.clone());
            if r.worktree { format!("{name} ⧉") } else { name }
        });
        let cost = git.as_ref().and_then(|g| match &g.pr_cost {
            Some(s) if g.pr.is_some() => Some(format!("Σ {}", crate::share::fmt_cost(s.cost))),
            _ => g.cost.map(|(c, _)| crate::share::fmt_cost(c)),
        });
        let mut notes = Vec::new();
        if let Some((label, _)) = stuck {
            notes.push(label);
        }
        if let Some(pct) = ctx {
            notes.push(tf("ctx.warn", &[("p", &pct.to_string())]));
        }
        if needs > 0 {
            notes.push(tf("rail.needs", &[("n", &needs.to_string())]));
        }
        if self.is_picked(id) {
            notes.push(t("rail.picked").into());
        }
        let tip = Tip {
            name: self.display_name(id),
            state: t(state.label_key()).into(),
            sub: self.card_sub(id),
            branch,
            cost,
            profile: p.and_then(|p| p.profile.clone()),
            notes,
        };
        (state, tip, ctx)
    }

    /// El sidebar como riel de solo íconos.
    pub(super) fn sidebar_rail(&mut self, ui: &mut egui::Ui) {
        self.git_sync();
        // En macOS el contenido va debajo de los botones de la ventana.
        ui.add_space(if IS_MAC { 30.0 } else { 4.0 });
        let mut launch = None;
        let mut expand = false;
        ui.vertical_centered(|ui| {
            let (r, l) = self.new_session_menu(ui, RichText::new("＋").size(16.0).color(self.ui.text));
            a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || t("rail.new").into(), None);
            r.on_hover_text(t("rail.new"));
            launch = l;
            let arrow = if self.sidebar_on_right() { "«" } else { "»" };
            let r = ui.add(egui::Button::new(RichText::new(arrow).size(ui_kit::TEXT_TITLE).color(self.ui.muted)).frame(false));
            a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || t("rail.expand").into(), None);
            expand = r.on_hover_text(t("rail.expand")).clicked();
        });
        if let Some((cmd, profile)) = launch {
            self.new_tab_with(Some(&cmd), profile);
        }
        ui.add_space(4.0);
        let line = ui.available_rect_before_wrap();
        ui.painter().hline(line.x_range().shrink(6.0), line.top(), Stroke::new(1.0, self.ui.muted.gamma_multiply(0.2)));
        ui.add_space(6.0);

        let ids: Vec<PaneId> = self.tabs.iter().flat_map(|t| leaves(&t.root)).filter(|id| self.panes.contains_key(id)).collect();
        let focused = self.focused_id();
        let mut acts = CardActs::default();
        let mut clicked = None;
        let footer = 40.0;
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - footer).max(ROW)).show(
            ui,
            |ui| {
                a11y_view::name_node(ui.ctx(), ui.unique_id(), Some(Role::List), || t("rail.list").into(), None);
                let mut last_group: Option<String> = None;
                for &id in &ids {
                    // Una raya fina entre carpetas (en el normal son los encabezados de grupo).
                    let group = self.pane_group(id);
                    if last_group.as_ref().is_some_and(|g| *g != group) {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7.0), Sense::hover());
                        ui.painter().hline(
                            r.x_range().shrink(10.0),
                            r.center().y,
                            Stroke::new(1.0, self.ui.muted.gamma_multiply(0.18)),
                        );
                    }
                    last_group = Some(group);
                    if let Some(c) = self.paint_rail_row(ui, id, Some(id) == focused, &mut acts) {
                        clicked = Some(c);
                    }
                }
            },
        );
        if let Some(id) = clicked {
            self.focus_pane(id);
        }
        self.apply_card_acts(acts);

        let mut open_settings = false;
        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.add_space(4.0);
            let on = self.settings.is_some();
            let r = ui.selectable_label(on, RichText::new("⚙").size(16.0).color(if on { self.ui.accent } else { self.ui.muted }));
            a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || t("footer.settings").into(), Some(on));
            if r.on_hover_text(format!("{}\n{}", t("footer.settings"), t("footer.settings_hint"))).clicked() {
                open_settings = true;
            }
        });
        if open_settings {
            self.toggle_settings();
        }
        if expand {
            self.toggle_rail();
        }
    }

    /// Una fila del riel. Devuelve el panel si se hizo clic para enfocarlo.
    fn paint_rail_row(&self, ui: &mut egui::Ui, id: PaneId, selected: bool, acts: &mut CardActs) -> Option<PaneId> {
        let (state, tip, ctx) = self.rail_row(id);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
        a11y_view::name_node(ui.ctx(), resp.id, Some(Role::Button), || tip.a11y(), Some(selected));
        resp.dnd_set_drag_payload(DragItem::Pane(id));
        resp.context_menu(|ui| self.card_menu(ui, id, acts));

        let painter = ui.painter();
        let radius = CornerRadius::same(self.cfg.ui.corner_radius);
        let hover = ui.ctx().animate_bool(Id::unique(("rail-hover", id)), resp.hovered() || selected);
        if hover > 0.0 {
            painter.rect_filled(rect, radius, self.ui.surface.gamma_multiply(hover));
        }
        // La barrita del enfocado, del lado de afuera (pegada al borde de la ventana).
        if selected {
            let x = match self.sidebar_place.side {
                Side::Left => rect.left() - RAIL_MARGIN as f32 + 1.0,
                Side::Right => rect.right() + RAIL_MARGIN as f32 - 3.0,
            };
            let bar = Rect::from_min_size(egui::pos2(x, rect.top() + 9.0), vec2(2.0, ROW - 18.0));
            painter.rect_filled(bar, CornerRadius::same(1), self.ui.accent);
        }
        let color = self.rail_color(state);
        let pulse = self.pulse(if state == RailState::Working { Status::Working } else { Status::Idle });
        let c = rect.center();
        painter.circle_filled(c, AVATAR, color.gamma_multiply(0.16 * pulse));
        match ctx.filter(|_| state == RailState::ContextHigh) {
            // Contexto alto: el anillo es un arco con el porcentaje usado (así no se confunde con
            // el ámbar de atascado).
            Some(pct) => {
                painter.circle_stroke(c, AVATAR, Stroke::new(1.5, self.ui.muted.gamma_multiply(0.35)));
                let n = 40;
                let end = f32::from(pct.min(100)) / 100.0 * std::f32::consts::TAU;
                let points = (0..=n)
                    .map(|i| {
                        let a = -std::f32::consts::FRAC_PI_2 + end * i as f32 / n as f32;
                        c + vec2(a.cos(), a.sin()) * AVATAR
                    })
                    .collect();
                painter.add(egui::Shape::line(points, Stroke::new(2.0, color)));
            }
            None => {
                painter.circle_stroke(c, AVATAR, Stroke::new(1.5, color.gamma_multiply(pulse)));
            }
        }
        let agent = self.procs.get(&id).and_then(|x| x.agent);
        let g = glyph(agent, &tip.name);
        let size = if g == "✻" { 16.0 + 2.0 * (1.0 - pulse) } else { 13.0 };
        let font = if g == "✻" { FontId::proportional(size) } else { ui_kit::bold_font(size) };
        painter.text(c, Align2::CENTER_CENTER, &g, font, color);
        // El punto de «Te necesitan», con un anillo del fondo para que se separe del círculo.
        if self.needs_you(id) > 0 {
            let dot = c + vec2(AVATAR * 0.72, -AVATAR * 0.72);
            painter.circle_filled(dot, 4.5, self.ui.chrome);
            painter.circle_filled(dot, 3.2, self.kit().danger);
        }
        if self.is_recording(id) {
            self.paint_rec_dot(painter, c + vec2(AVATAR * 0.72, AVATAR * 0.72), 3.0);
        }
        if self.is_picked(id) {
            painter.rect_stroke(rect.shrink(0.5), radius, Stroke::new(1.2, self.ui.accent), egui::StrokeKind::Inside);
            let m = c + vec2(-AVATAR * 0.75, AVATAR * 0.75);
            painter.circle_filled(m, 5.0, self.ui.accent);
            painter.text(m, Align2::CENTER_CENTER, "✓", FontId::proportional(8.0), crate::ui_kit::ink_on(self.ui.accent));
        }

        let resp = resp.on_hover_ui(|ui| {
            ui.set_max_width(280.0);
            ui.label(ui_kit::bold(&tip.name, ui_kit::TEXT_LEAD).color(self.ui.text));
            for (i, line) in tip.lines().into_iter().enumerate() {
                let c = if i == 0 { color } else { self.ui.muted };
                ui.label(RichText::new(line).size(ui_kit::TEXT_SMALL).color(c));
            }
        });
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        // ⌘ + clic (Ctrl + clic fuera de macOS) elige el panel para la difusión.
        if resp.clicked() {
            if ui.input(|i| i.modifiers.command) {
                acts.orch = Some(OrchAct::Toggle(id));
            } else {
                return Some(id);
            }
        }
        None
    }
}

impl App {
    /// NICTALOPE_DEMO_RAIL="paso|paso|…": un paso cada NICTALOPE_DEMO_RAIL_STEP_MS (1500) desde
    /// NICTALOPE_DEMO_RAIL_MS (1500), para ver el riel con paneles en estados distintos. Pasos:
    /// `cd:/carpeta` (las pestañas que siguen se abren ahí), `tab:comando` (pestaña nueva con ese
    /// comando), `pane:N` (los pasos que siguen van al panel N, contando de arriba abajo), `busy` /
    /// `stop` / `perm` (como los hooks de Claude: empezó un turno, terminó, pide permiso), `ctx:N`
    /// (N % de contexto), `stuck:/transcript.jsonl` (el detector de atascos mira ese transcript),
    /// `focus:N`, `rail` / `full`, `left` / `right` y `shot:/ruta.bmp`.
    pub(super) fn dev_rail(&mut self, elapsed: Duration) {
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_RAIL") else { return };
        let ms = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (start, step) = (ms("NICTALOPE_DEMO_RAIL_MS", 1500), ms("NICTALOPE_DEMO_RAIL_STEP_MS", 1500));
        let steps: Vec<&str> = spec.split('|').collect();
        let i = DEV_STEP.load(Ordering::Relaxed);
        if i >= steps.len() {
            return;
        }
        if elapsed < Duration::from_millis(start + step * i as u64) {
            self.ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        DEV_STEP.store(i + 1, Ordering::Relaxed);
        let s = steps[i];
        eprintln!("demo rail: {s}");
        let ids: Vec<PaneId> = self.tabs.iter().flat_map(|t| leaves(&t.root)).collect();
        let nth = |n: usize| ids.get(n.saturating_sub(1)).copied();
        let target = nth(DEV_TARGET.load(Ordering::Relaxed));
        let (cmd, arg) = s.split_once(':').unwrap_or((s, ""));
        let event = |app: &mut App, name: &str, payload: serde_json::Value, reply: Option<Sender<String>>| {
            if let Some(pane) = target {
                let ev = crate::bridge::BridgeEvent { pane, event: name.into(), payload, reply, at: crate::flight::now_ms() };
                app.handle_bridge(ev, true);
            }
        };
        match cmd {
            "cd" => {
                if let Ok(mut c) = DEV_CWD.lock() {
                    *c = Some(PathBuf::from(arg));
                }
            }
            "tab" => {
                let cwd = DEV_CWD.lock().ok().and_then(|c| c.clone());
                self.new_tab_in(cwd, Some(arg), None);
            }
            "pane" => DEV_TARGET.store(arg.parse().unwrap_or(1), Ordering::Relaxed),
            "busy" => event(self, "UserPromptSubmit", serde_json::json!({}), None),
            "stop" => event(self, "Stop", serde_json::json!({"last_assistant_message": "listo"}), None),
            "perm" => {
                let (tx, rx) = mpsc::channel();
                if let Ok(mut l) = DEV_REPLIES.lock() {
                    l.push(rx);
                }
                let pay = serde_json::json!({"tool_name": "Bash", "tool_input": {"command": "cargo test -p cupones"}});
                event(self, "PermissionRequest", pay, Some(tx));
            }
            "ctx" => {
                if let (Some(p), Ok(n)) = (target.and_then(|id| self.panes.get_mut(&id)), arg.parse::<f64>()) {
                    p.hook.get_or_insert_with(Default::default).quota.context_pct = Some(n);
                }
            }
            "stuck" => {
                if let Some(p) = target.and_then(|id| self.panes.get_mut(&id)) {
                    p.hook.get_or_insert_with(Default::default).transcript = Some(PathBuf::from(arg));
                }
            }
            "focus" => {
                if let Some(id) = arg.parse().ok().and_then(nth) {
                    self.focus_pane(id);
                }
            }
            "rail" | "full" => {
                self.sidebar_place.set_rail(cmd == "rail");
            }
            "left" | "right" => {
                let side = if cmd == "right" { Side::Right } else { Side::Left };
                self.sidebar_place.set(side, self.sidebar_place.width);
            }
            "shot" => {
                let path = PathBuf::from(arg);
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                })));
            }
            _ => {}
        }
        self.ctx.request_repaint();
    }
}
