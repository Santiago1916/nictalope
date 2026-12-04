//! La bienvenida: un recorrido de cuatro pasos (idioma y lo que hace nictalope, diseño, mascota y
//! empezar) con «Siguiente», «Atrás», «Saltar» y puntitos de progreso. Sale sola la primera vez,
//! con ⌘P › «Mostrar bienvenida» o con `NICTALOPE_WELCOME=1`.
//!
//! Lo elegido se ve en vivo y se guarda al momento, como en Ajustes: el diseño bajo el ratón se
//! previsualiza en la ventana real (`settings_look`), el clic lo escribe en config.toml
//! (`settings::save_look_at`), las mascotas van con `toggle_pet` y el idioma con `set_language`.
//! Esc, «Saltar» o cualquier salida la cierra y marca `welcomed`. La lógica está en welcome.rs.

use super::settings_view::Section;
use super::*;
use crate::settings::{self, DESIGNS, Look};
use crate::ui_kit::{SPACE_L, SPACE_M, SPACE_S, SPACE_XS, TEXT_BODY, TEXT_LEAD, TEXT_SMALL, TEXT_TINY, bold};
use crate::welcome::{self, Agent, FEATURES, Step};

/// Ancho del recorrido (se achica en ventanas chicas).
const WIDTH: f32 = 620.0;
/// Alto mínimo del contenido de cada paso: así el cuadro casi no salta al cambiar de paso.
const BODY_MIN_H: f32 = 260.0;
/// Separación entre tarjetas.
const GAP: f32 = 8.0;
/// Cómo instalar Claude Code si no hay ningún agente.
const INSTALL_CLAUDE: &str = "npm install -g @anthropic-ai/claude-code";

/// El recorrido mientras está abierto.
pub(super) struct Tour {
    step: Step,
    /// Lo que dice config.toml (lo elegido); lo que se ve puede ser `hover`.
    saved: Look,
    /// El diseño bajo el ratón: se ve en la ventana mientras dura.
    hover: Option<Look>,
    /// Los agentes instalados (se buscan al abrir).
    agents: Vec<&'static Agent>,
    /// Gancho de demo: un diseño sostenido sin ratón, y si ya se aplicó.
    dev_hover: Option<Look>,
    dev_applied: bool,
}

/// Lo pedido en el cuadro (se aplica después de dibujar).
enum Do {
    Go(Step),
    Lang(Lang),
    Design(Look),
    Pet(String),
    NoPets,
    Launch(&'static str),
    /// Abre el agente de demostración en una pestaña nueva.
    Demo,
    Settings,
    Close,
}

impl App {
    /// El diseño que se está previsualizando en la bienvenida (va encima de la config al recargar).
    pub(super) fn welcome_look(&self) -> Option<&Look> {
        self.tour.as_ref().and_then(|t| t.hover.as_ref())
    }

    fn new_tour(&self) -> Tour {
        Tour {
            step: Step::Intro,
            saved: Look::current(&self.cfg, self.pet_names()),
            hover: None,
            agents: welcome::installed(),
            dev_hover: None,
            dev_applied: false,
        }
    }

    /// El atajo de `action` tal como está en esta plataforma (y en `[keys]`, si se cambió).
    fn welcome_key(&self, action: &str) -> String {
        welcome::shortcut(action, IS_MAC, &self.cfg.keys, t("settings.key_space")).unwrap_or_default()
    }

    pub(super) fn welcome(&mut self, ui: &mut egui::Ui) {
        if self.welcomed {
            self.tour = None;
            return;
        }
        let mut tour = self.tour.take().unwrap_or_else(|| self.new_tour());
        let k = self.kit();
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let width = WIDTH.min(screen.width() - 64.0).max(280.0);
        // Lo que queda para el contenido: el alto de la ventana menos título, pie y márgenes.
        let body_h = (screen.height() - 230.0).max(160.0);
        let mut todo = None;
        let mut hover = None;
        let step = tour.step;
        let total = Step::ALL.len();
        let resp = egui::Modal::new(Id::unique("welcome-tour")).frame(k.modal_frame(false)).show(&ctx, |ui| {
            ui.set_width(width);
            let title = t(step.title_key());
            let n = (step.index() + 1).to_string();
            a11y_view::name_node(
                ui.ctx(),
                ui.unique_id(),
                Some(Role::Dialog),
                || tf("welcome.a11y", &[("title", title), ("n", &n), ("total", &total.to_string())]),
                None,
            );
            let head = if step == Step::Intro { bold(title, 20.0).color(k.accent) } else { k.heading(title) };
            ui.label(head);
            ui.label(k.muted(t(step.hint_key()), ui_kit::TEXT_BODY));
            ui.add_space(SPACE_L);
            egui::ScrollArea::vertical().max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_min_height(BODY_MIN_H.min(body_h));
                match step {
                    Step::Intro => todo = self.welcome_intro(ui),
                    Step::Design => {
                        let (h, d) = self.welcome_designs(ui, &tour);
                        hover = h;
                        todo = d;
                    }
                    Step::Pet => todo = self.welcome_pets(ui),
                    Step::Start => todo = self.welcome_start(ui, &tour),
                }
            });
            ui.add_space(SPACE_L);
            ui.horizontal(|ui| {
                if let Some(s) = progress_dots(ui, &k, step) {
                    todo = Some(Do::Go(s));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !step.is_last() && ui.add(k.primary_button(t("welcome.next"))).clicked() {
                        todo = Some(Do::Go(step.next()));
                    }
                    if !step.is_first() && ui.add(k.button(t("welcome.back"))).clicked() {
                        todo = Some(Do::Go(step.prev()));
                    }
                    if !step.is_last() && ui.add(k.link_button(t("welcome.skip"))).clicked() {
                        todo = Some(Do::Close);
                    }
                });
            });
        });
        if resp.should_close() && todo.is_none() {
            todo = Some(Do::Close);
        }

        // Lo que se ve en la ventana: el diseño bajo el ratón (solo en su paso).
        let new_hover = if tour.step == Step::Design { hover.or_else(|| tour.dev_hover.clone()) } else { None };
        let changed = new_hover != tour.hover;
        tour.hover = new_hover;
        self.tour = Some(tour);
        if changed {
            self.reload_config();
        }
        if step == Step::Pet {
            // Parpadeo y respiración de las mascotas.
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        if let Some(d) = todo {
            self.welcome_do(d);
        }
    }

    /// Abre el agente de demostración (`nictalope demo-agent`) en una pestaña nueva.
    pub(super) fn open_demo_agent(&mut self) {
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "nictalope".into());
        let cmd = crate::pane::program_line(&crate::pane::configured_shell(&self.cfg), &exe, crate::demo_agent::COMMAND);
        self.new_tab(Some(&cmd));
    }

    fn welcome_do(&mut self, d: Do) {
        match d {
            Do::Go(s) => {
                let leaving = self.tour.as_mut().map(|t| {
                    t.step = s;
                    let had = t.hover.take().is_some();
                    t.dev_hover = None;
                    had
                });
                if leaving == Some(true) {
                    self.reload_config();
                }
            }
            Do::Lang(l) => self.set_language(l),
            Do::Design(look) => match settings::save_look_at(&config::config_path(), &look) {
                Ok(_) => {
                    if let Some(t) = self.tour.as_mut() {
                        t.saved = look;
                    }
                    self.reload_config();
                }
                Err(e) => self.toast(tf("settings.error", &[("e", &e)])),
            },
            Do::Pet(name) => {
                self.toggle_pet(&name);
                self.welcome_sync_pets();
            }
            Do::NoPets => {
                self.set_pets(Vec::new());
                self.welcome_sync_pets();
            }
            Do::Launch(cmd) => {
                self.welcome_close();
                self.new_tab(Some(cmd));
            }
            Do::Demo => {
                self.welcome_close();
                self.open_demo_agent();
            }
            Do::Settings => {
                self.welcome_close();
                self.open_settings(Section::Design);
            }
            Do::Close => self.welcome_close(),
        }
    }

    fn welcome_sync_pets(&mut self) {
        let pets = self.pet_names();
        if let Some(t) = self.tour.as_mut() {
            t.saved.pets = pets;
        }
    }

    fn welcome_close(&mut self) {
        let previewing = self.tour.take().is_some_and(|t| t.hover.is_some());
        self.welcomed = true;
        if previewing {
            self.reload_config();
        }
        self.save_state(true);
    }

    // ------------------------------------------------------------ pasos

    /// Paso 1: el idioma y lo que hace nictalope, cada punto con su atajo.
    fn welcome_intro(&self, ui: &mut egui::Ui) -> Option<Do> {
        let k = self.kit();
        let mut todo = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(t("welcome.lang")).size(TEXT_BODY).color(k.text));
            ui.add_space(SPACE_S);
            for l in Lang::ALL {
                if ui.selectable_label(i18n::current() == l, RichText::new(l.native_name()).size(TEXT_SMALL)).clicked() {
                    todo = Some(Do::Lang(l));
                }
            }
        });
        ui.add_space(SPACE_L);
        let cols = if ui.available_width() >= 460.0 { 2 } else { 1 };
        let gap = 18.0;
        let col_w = ((ui.available_width() - gap * (cols - 1) as f32) / cols as f32).floor();
        for row in FEATURES.chunks(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for f in row {
                    ui.allocate_ui_with_layout(vec2(col_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(col_w);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = SPACE_S;
                            ui.label(bold(format!("✦ {}", t(f.title)), TEXT_LEAD).color(k.text));
                            for a in f.actions {
                                let key = self.welcome_key(a);
                                if !key.is_empty() {
                                    k.chip(ui, &key, k.accent);
                                }
                            }
                        });
                        ui.add_space(SPACE_XS);
                        ui.label(k.muted(t(f.body), TEXT_SMALL));
                    });
                }
            });
            ui.add_space(SPACE_M + 2.0);
        }
        todo
    }

    /// Paso 2: las tarjetas de diseño de Ajustes, 4 por fila. Devuelve la que está bajo el ratón.
    fn welcome_designs(&self, ui: &mut egui::Ui, tour: &Tour) -> (Option<Look>, Option<Do>) {
        let k = self.kit();
        let cols = if ui.available_width() >= 440.0 { 4 } else { 2 };
        let w = ((ui.available_width() - GAP * (cols - 1) as f32) / cols as f32).floor();
        let mut hovered = None;
        let mut todo = None;
        let gallery = ui.vertical(|ui| {
            for row in DESIGNS.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for d in row {
                        let r = self.design_card(ui, d, w, d.matches(&tour.saved));
                        if r.hovered() {
                            hovered = Some(d.look());
                        }
                        if r.clicked() {
                            todo = Some(Do::Design(d.look()));
                        }
                    }
                });
                ui.add_space(GAP);
            }
        });
        ui.label(k.muted(tf("welcome.design.more", &[("k", &self.welcome_key("settings"))]), TEXT_TINY));
        // Entre una tarjeta y otra se sigue viendo la última: así la ventana no parpadea.
        let inside = ui.rect_contains_pointer(gallery.response.rect);
        (hovered.or_else(|| if inside { tour.hover.clone() } else { None }), todo)
    }

    /// Paso 3: las mascotas dibujadas, con su nombre y su parpadeo; clic pone o quita una.
    fn welcome_pets(&self, ui: &mut egui::Ui) -> Option<Do> {
        let k = self.kit();
        let mut todo = None;
        let chosen = self.pet_names();
        let custom: Vec<String> = self.cfg.pet.custom.iter().map(|c| c.name.clone()).collect();
        let names: Vec<String> = pet::BUILTIN.iter().map(|s| s.to_string()).chain(custom).collect();
        let avail = ui.available_width();
        // Las filas lo más parejas posible (13 mascotas: 7 y 6, no 6, 6 y 1).
        let fit = ((avail + GAP) / (72.0 + GAP)).floor().max(3.0);
        let rows = (names.len() as f32 / fit).ceil().max(1.0);
        let cols = (names.len() as f32 / rows).ceil().max(3.0);
        let tile = vec2(((avail - GAP * (cols - 1.0)) / cols).floor(), 82.0);
        let now = ui.input(|i| i.time);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            for (i, name) in names.iter().enumerate() {
                let on = chosen.contains(name);
                let (rect, resp) = ui.allocate_exact_size(tile, Sense::click());
                a11y_view::name_node(ui.ctx(), resp.id, Some(Role::CheckBox), || name.clone(), Some(on));
                let p = ui.painter();
                p.rect_filled(rect, k.card_corner(), if resp.hovered() { k.raised() } else { k.surface });
                if on {
                    p.rect_stroke(rect, k.card_corner(), Stroke::new(1.5, k.accent), egui::StrokeKind::Inside);
                }
                if let Some(sp) = pet::resolve(std::slice::from_ref(name), &self.cfg.pet.custom).into_iter().next() {
                    let scale = (40.0 / sp.size(1.0).y.max(1.0)).clamp(1.0, 3.5).floor();
                    let size = sp.size(scale);
                    // Cada una parpadea a su ritmo; bajo el ratón da saltitos.
                    let phase = now + i as f64 * 0.83;
                    let blink = phase.rem_euclid(3.4) < 0.15;
                    let dy =
                        if resp.hovered() { -((now * 9.0).sin().abs() * 4.0) as f32 } else { ((phase * 2.0).sin() * 0.8) as f32 };
                    let origin = egui::pos2(rect.center().x - size.x / 2.0, rect.top() + 8.0 + (44.0 - size.y) / 2.0 + dy);
                    sp.paint_pose(p, origin.round(), scale, blink);
                }
                let label = if on { format!("✓ {name}") } else { name.clone() };
                p.text(
                    egui::pos2(rect.center().x, rect.bottom() - 12.0),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(TEXT_SMALL),
                    if on { k.accent } else { k.text },
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    todo = Some(Do::Pet(name.clone()));
                }
            }
        });
        ui.add_space(SPACE_M);
        if ui.selectable_label(chosen.is_empty(), RichText::new(t("welcome.pet.none")).size(TEXT_BODY)).clicked() {
            todo = Some(Do::NoPets);
        }
        todo
    }

    /// Paso 4: un botón por agente instalado, un shell o Ajustes.
    fn welcome_start(&self, ui: &mut egui::Ui, tour: &Tour) -> Option<Do> {
        let k = self.kit();
        let mut todo = None;
        // Primero lo que muestra el valor en 30 segundos, sin instalar ni configurar nada.
        if ui.add(k.primary_button(t("welcome.demo"))).clicked() {
            todo = Some(Do::Demo);
        }
        ui.add_space(SPACE_XS);
        ui.label(k.muted(t("welcome.demo_hint"), TEXT_SMALL));
        ui.add_space(SPACE_L);
        if tour.agents.is_empty() {
            ui.label(k.muted(t("welcome.no_agents"), TEXT_SMALL));
            ui.add_space(SPACE_S);
            ui.add(egui::Label::new(RichText::new(INSTALL_CLAUDE).monospace().size(TEXT_BODY).color(k.text)).selectable(true));
        } else {
            ui.label(k.lead(t("welcome.agents")));
            ui.add_space(SPACE_S);
            ui.horizontal_wrapped(|ui| {
                for a in &tour.agents {
                    let text = tf("welcome.open", &[("name", a.name)]);
                    if ui.add(k.button(text)).on_hover_text(a.command).clicked() {
                        todo = Some(Do::Launch(a.command));
                    }
                }
            });
        }
        ui.add_space(SPACE_L);
        ui.horizontal_wrapped(|ui| {
            if ui.add(k.button(t("welcome.shell"))).clicked() {
                todo = Some(Do::Close);
            }
            let settings = tf("welcome.settings", &[("k", &self.welcome_key("settings"))]);
            if ui.add(k.link_button(settings)).clicked() {
                todo = Some(Do::Settings);
            }
        });
        ui.add_space(SPACE_L);
        ui.label(k.muted(tf("welcome.again", &[("k", &self.welcome_key("palette")), ("a", t("act.show_welcome"))]), TEXT_TINY));
        todo
    }

    /// Ganchos de demo: `NICTALOPE_DEMO_WELCOME="intro|design|pet|start[:hover=<diseño>][:noagents]"`
    /// pone la bienvenida (abierta con `NICTALOPE_WELCOME=1`) en ese paso a los 1200 ms y, opcional,
    /// previsualiza un diseño o hace como si no hubiera agentes instalados. `pick=<diseño>`,
    /// `pet=<mascota>`, `lang=<es|en|pt>` y `close` hacen lo mismo que el clic (para probar que se guarda).
    pub(super) fn welcome_dev_hooks(&mut self, elapsed: Duration) {
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_WELCOME") else { return };
        let Some(tour) = self.tour.as_mut().filter(|t| !t.dev_applied && elapsed > Duration::from_millis(1200)) else {
            return;
        };
        tour.dev_applied = true;
        let design = |id: &str| DESIGNS.iter().find(|d| d.id == id).map(|d| d.look());
        let mut todo = Vec::new();
        for part in spec.split(':') {
            match part {
                "intro" => tour.step = Step::Intro,
                "design" => tour.step = Step::Design,
                "pet" => tour.step = Step::Pet,
                "start" => tour.step = Step::Start,
                "noagents" => tour.agents.clear(),
                "close" => todo.push(Do::Close),
                "demo" => todo.push(Do::Demo),
                p => {
                    if let Some(id) = p.strip_prefix("hover=") {
                        tour.dev_hover = design(id);
                    } else if let Some(l) = p.strip_prefix("pick=").and_then(design) {
                        todo.push(Do::Design(l));
                    } else if let Some(name) = p.strip_prefix("pet=") {
                        todo.push(Do::Pet(name.to_string()));
                    } else if let Some(l) = p.strip_prefix("lang=").and_then(Lang::from_code) {
                        todo.push(Do::Lang(l));
                    }
                }
            }
        }
        for d in todo {
            self.welcome_do(d);
        }
    }
}

/// Los puntitos de progreso; clic en uno salta a ese paso.
fn progress_dots(ui: &mut egui::Ui, k: &crate::ui_kit::Kit, step: Step) -> Option<Step> {
    let mut go = None;
    let total = Step::ALL.len().to_string();
    ui.spacing_mut().item_spacing.x = 6.0;
    for s in Step::ALL {
        let current = s == step;
        let size = if current { vec2(18.0, 8.0) } else { vec2(8.0, 8.0) };
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let n = (s.index() + 1).to_string();
        a11y_view::name_node(
            ui.ctx(),
            resp.id,
            Some(Role::Button),
            || tf("welcome.step", &[("n", &n), ("total", &total)]),
            Some(current),
        );
        let color = if current {
            k.accent
        } else if resp.hovered() {
            k.muted
        } else {
            k.muted.gamma_multiply(0.45)
        };
        ui.painter().rect_filled(rect, CornerRadius::same(4), color);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() && !current {
            go = Some(s);
        }
    }
    go
}
