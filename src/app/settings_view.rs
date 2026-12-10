//! Panel de Ajustes (⚙ en el pie del sidebar, ⌘, o la barra ⌘P): diseños con vista previa,
//! distribución (distribution_view.rs), colores, mascota, ventana, privacidad, claves (vault_view.rs) y
//! horario (unattended_view.rs). La lógica (diseños, % de transparencia y cómo se guarda) está en
//! settings.rs.
//!
//! Lo que se toca se ve en vivo en la ventana real: al pasar el ratón sobre un diseño o un tema se
//! previsualiza, el clic lo elige, «Guardar» lo escribe en config.toml y «Cancelar» (o Esc) deja
//! todo como estaba al abrir. Las claves son la excepción: van al llavero al momento.

use super::distribution_view::LayoutPick;
use super::vault_view::KeysTab;
use super::*;
use crate::config::ColorConfig;
use crate::distribution;
use crate::settings::{self, DESIGNS, Design, Look, MAX_TRANSPARENCY, Options, QUICK_ALTERNATIVE, ScheduleOpts};
use crate::translucency;
use crate::ui_kit::{
    POPUP_RADIUS, SPACE_M, SPACE_S, TEXT_BODY, TEXT_HEADING, TEXT_LEAD, TEXT_SMALL, TEXT_TINY, TOGGLE_INDENT, bold, bold_font,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Design,
    Layout,
    Colors,
    Pet,
    Notify,
    Window,
    Privacy,
    Keys,
    Schedule,
    Plugins,
}

impl Section {
    const ALL: [Section; 10] = [
        Section::Design,
        Section::Layout,
        Section::Colors,
        Section::Pet,
        Section::Notify,
        Section::Window,
        Section::Privacy,
        Section::Keys,
        Section::Schedule,
        Section::Plugins,
    ];

    fn key(self) -> &'static str {
        match self {
            Section::Design => "settings.design",
            Section::Layout => "settings.layout",
            Section::Colors => "settings.colors",
            Section::Pet => "settings.pet",
            Section::Notify => "settings.notify",
            Section::Window => "settings.window",
            Section::Privacy => "settings.privacy",
            Section::Keys => "settings.keys",
            Section::Schedule => "settings.schedule",
            Section::Plugins => "settings.plugins",
        }
    }
}

pub(super) struct SettingsPanel {
    section: Section,
    /// Cómo estaba todo al abrir (para Cancelar).
    before: Look,
    /// Tamaño de letra al abrir (puede venir del zoom con ⌘+/⌘-, no del archivo).
    before_font_size: f32,
    /// Lo elegido hasta ahora (lo que se guarda).
    draft: Look,
    /// Lo que se previsualiza bajo el ratón.
    hover: Option<Look>,
    /// Lo que está aplicado en la ventana en este momento.
    shown: Look,
    /// Privacidad e integraciones (se aplican al guardar, sin vista previa).
    opts: Options,
    /// Esperando que se apriete el atajo nuevo de la terminal rápida.
    capturing: bool,
    /// La sección «Distribución»: sidebar y paneles de la pestaña.
    layout: LayoutPick,
    /// La sección «Claves»: se aplica al momento, fuera del borrador (los valores no quedan aquí).
    keys: KeysTab,
    /// La sección «Horario» (se guarda con lo demás) y cómo estaba en el archivo al abrir.
    sched: ScheduleOpts,
    sched_file: ScheduleOpts,
    error: Option<String>,
    /// Lo pedido que cierra el panel, esperando qué hacer con los cambios sin guardar.
    leave: Option<Leave>,
    /// Gancho de demo: la respuesta a esa pregunta (`leave=save|discard|back`).
    demo_answer: Option<Answer>,
}

/// Lo que se pidió desde Ajustes y para lo que hay que cerrar el panel.
pub(super) enum Leave {
    /// «Abrir Horario».
    Schedule,
    /// Una acción de un plugin (pestaña Plugins).
    Plugin(crate::plugins::Pick),
}

/// La respuesta a «Hay cambios sin guardar».
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Save,
    Discard,
    Back,
}

/// Lo que se pidió en el cuadro (se aplica después de dibujar).
enum Do {
    Save,
    Cancel,
    OpenConfig,
}

const WIDTH: f32 = 468.0;

impl App {
    pub(super) fn toggle_settings(&mut self) {
        if self.settings.is_some() {
            self.cancel_settings();
        } else {
            self.open_settings(Section::Design);
        }
    }

    pub(super) fn open_settings(&mut self, section: Section) {
        if self.palette.open {
            self.palette.toggle();
        }
        self.preview_theme(None);
        let now = Look::from_file(&self.cfg);
        self.settings = Some(SettingsPanel {
            section,
            before: now.clone(),
            before_font_size: self.font_size,
            draft: now.clone(),
            hover: None,
            shown: now,
            opts: Options::from_config(&self.cfg),
            capturing: false,
            layout: self.layout_pick(),
            keys: KeysTab::default(),
            sched: ScheduleOpts::from_config(&self.cfg),
            sched_file: ScheduleOpts::from_config(&self.cfg),
            error: None,
            leave: None,
            demo_answer: None,
        });
    }

    /// Hay algo elegido que todavía no se guardó (las claves no cuentan: ya están en el llavero).
    fn settings_dirty(&self, s: &SettingsPanel) -> bool {
        s.draft != s.before || s.opts != Options::from_config(&self.cfg) || s.sched != s.sched_file || s.layout.touched()
    }

    /// Algo que cierra el panel («Abrir Horario», una acción de un plugin): sin cambios pendientes
    /// lo cierra y sigue; con cambios pregunta antes (Guardar y seguir / Descartar / Volver).
    pub(super) fn settings_leave(&mut self, leave: Leave) {
        let dirty = self.settings.as_ref().is_some_and(|s| self.settings_dirty(s));
        if let Some(s) = self.settings.as_mut().filter(|_| dirty) {
            s.leave = Some(leave);
            return;
        }
        self.cancel_settings();
        self.settings_go(leave);
    }

    /// Lo pedido, con el panel ya cerrado.
    fn settings_go(&mut self, leave: Leave) {
        match leave {
            Leave::Schedule => {
                if !self.schedule_open() {
                    self.toggle_schedule();
                }
            }
            Leave::Plugin(pick) => self.plugin_pick(pick),
        }
    }

    /// Lo que se está mostrando mientras el panel está abierto (va encima de la config al recargar),
    /// o el diseño bajo el ratón en la bienvenida.
    pub(super) fn settings_look(&self) -> Option<&Look> {
        self.settings.as_ref().map(|s| &s.shown).or_else(|| self.welcome_look())
    }

    /// Al recargar la config: el tema previsualizado (en Ajustes o al pasar el ratón) gana en memoria.
    pub(super) fn settings_theme(&self) -> Option<&str> {
        self.settings_look().map(|l| l.theme.as_str()).or(self.theme_preview.as_deref())
    }

    /// Al recargar la config con el panel abierto: lo que se muestra va encima de lo que dice el archivo.
    pub(super) fn settings_overlay(&self, cfg: &mut Config) {
        if let Some(l) = self.settings_look() {
            l.apply(cfg);
        }
    }

    /// Mascotas con el panel abierto (ganan sobre las de `config.toml` antes de guardar).
    pub(super) fn settings_pets(&self) -> Option<Vec<String>> {
        self.settings_look().map(|l| l.pets.clone())
    }

    /// Si se cambia el tema desde fuera del panel (p. ej. ⌘⌥T), sincroniza el borrador abierto.
    pub(super) fn settings_sync_theme(&mut self, name: &str) {
        if let Some(s) = self.settings.as_mut() {
            s.before.theme = name.to_string();
            s.draft.theme = name.to_string();
            s.shown.theme = name.to_string();
            s.hover = None;
        }
    }

    /// Si se cambian las mascotas desde fuera del panel, sincroniza el borrador abierto.
    pub(super) fn settings_sync_pets(&mut self, pets: &[String]) {
        if let Some(s) = self.settings.as_mut() {
            s.before.pets = pets.to_vec();
            s.draft.pets = pets.to_vec();
            s.shown.pets = pets.to_vec();
            s.hover = None;
        }
    }

    fn cancel_settings(&mut self) {
        let Some(s) = self.settings.take() else { return };
        self.keys_forget();
        if s.shown != s.before {
            self.reload_config();
        }
        self.font_size = s.before_font_size;
        self.layout_cancel(s.layout);
    }

    /// Escribe en config.toml lo que cambió, sin tocar el resto del archivo.
    fn save_settings(&mut self) {
        let Some(s) = self.settings.as_mut() else { return };
        // Un atajo que no sirve no se guarda (el de antes seguiría andando, pero confunde).
        if s.opts.quick_enabled && crate::quick::parse(&s.opts.quick_hotkey).is_err() {
            s.error = Some(tf("quick.invalid", &[("k", &s.opts.quick_hotkey)]));
            s.section = Section::Privacy;
            return;
        }
        if !settings::workday_ok(&s.sched.workday) {
            s.error = Some(tf("settings.workday_bad", &[("v", s.sched.workday.trim())]));
            s.section = Section::Schedule;
            return;
        }
        let path = config::config_path();
        let result = (|| -> Result<bool, String> {
            let file_cfg = config::load(None)?;
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let (file, file_opts) = (Look::from_file(&file_cfg), Options::from_config(&file_cfg));
            let look = settings::write_changes(&text, &s.draft, &file, &s.opts, &file_opts)?;
            // La distribución va sobre lo anterior, con el mismo cuidado por los comentarios.
            let file_layout = distribution::Saved::from_config(&file_cfg);
            let layout = match s.layout.saved(&file_layout) {
                Some(new) => distribution::write_changes(look.as_deref().unwrap_or(&text), &new, &file_layout)?,
                None => None,
            };
            let before = layout.or(look);
            // El horario va al final, sobre todo lo anterior.
            let file_sched = ScheduleOpts::from_config(&file_cfg);
            let sched = settings::write_schedule(before.as_deref().unwrap_or(&text), &s.sched, &file_sched)?;
            match sched.or(before) {
                Some(new) => std::fs::write(&path, new).map(|_| true).map_err(|e| e.to_string()),
                None => Ok(false),
            }
        })();
        match result {
            Ok(wrote) => {
                let draft = s.draft.clone();
                self.settings = None;
                self.keys_forget();
                self.theme_preview = None;
                self.reload_config();
                self.font_size = draft.font_size;
                self.save_state(true);
                self.toast(if wrote { t("settings.saved") } else { t("settings.unchanged") });
            }
            Err(e) => s.error = Some(tf("settings.error", &[("e", &e)])),
        }
    }

    /// Pone en la ventana lo que se muestra ahora. Si solo cambian números (letra, esquinas,
    /// transparencia, mascota) no se relee el archivo: así el deslizador va fluido.
    fn settings_apply(&mut self, prev: &Look) {
        let Some(next) = self.settings_look().cloned() else { return };
        if next.theme != prev.theme {
            self.reload_config();
            return;
        }
        let old_size = self.cfg.font.size;
        next.apply(&mut self.cfg);
        if (self.cfg.font.size - old_size).abs() > f32::EPSILON {
            self.font_size = self.cfg.font.size;
        }
        self.theme = Theme::from_config(&self.cfg);
        self.ui = Ui::from_config(&self.cfg);
        self.apply_visuals();
        self.rebuild_pets();
    }

    /// Con el panel abierto el teclado es suyo: Esc cancela (los atajos globales siguen andando).
    pub(super) fn settings_own_keyboard(&mut self, events: &[egui::Event]) -> bool {
        if self.settings.is_none() || self.palette.open {
            return false;
        }
        if self.settings.as_ref().is_some_and(|s| s.capturing) {
            return true;
        }
        if events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. })) {
            // Con la pregunta de los cambios sin guardar a la vista, Esc es «Volver».
            match self.settings.as_mut() {
                Some(s) if s.leave.is_some() => s.leave = None,
                _ => self.cancel_settings(),
            }
        }
        true
    }

    pub(super) fn settings_ui(&mut self, ctx: &egui::Context) {
        let Some(mut s) = self.settings.take() else { return };
        if s.capturing {
            capture_hotkey(ctx, &mut s);
        }
        let k = self.kit();
        let screen = ctx.content_rect();
        let width = WIDTH.min(screen.width() - 24.0);
        let height = (screen.height() - 36.0 - 24.0 - 16.0).max(240.0);
        let pos = egui::pos2(screen.right() - width - 10.0, screen.top() + 36.0 + 8.0);
        let mut todo = None;
        let mut hover = None;
        let mut layout_click = None;
        let mut key_do = None;
        let mut open_schedule = false;

        egui::Area::new(Id::unique("settings-panel")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
            egui::Frame::new()
                .fill(k.bg)
                .stroke(Stroke::new(1.0, k.muted.gamma_multiply(0.35)))
                .corner_radius(CornerRadius::same(POPUP_RADIUS))
                .inner_margin(Margin::same(14))
                .shadow(egui::epaint::Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(120) })
                .show(ui, |ui| {
                    ui.set_width(width - 28.0);
                    ui.set_height(height - 28.0);
                    a11y_view::name_node(ui.ctx(), ui.unique_id(), Some(Role::Dialog), || t("settings.title").into(), None);
                    ui.horizontal(|ui| {
                        ui.label(bold(format!("⚙ {}", t("settings.title")), TEXT_HEADING).color(k.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if k.close_button(ui, t("settings.cancel")) {
                                todo = Some(Do::Cancel);
                            }
                        });
                    });
                    k.hint(ui, t("settings.subtitle"));
                    ui.add_space(SPACE_M);
                    ui.horizontal_wrapped(|ui| {
                        for sec in Section::ALL {
                            if ui.selectable_label(s.section == sec, RichText::new(t(sec.key())).size(TEXT_LEAD)).clicked() {
                                s.section = sec;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    let footer = 40.0 + if s.error.is_some() { 20.0 } else { 0.0 };
                    egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - footer).show(
                        ui,
                        |ui| match s.section {
                            Section::Design => hover = self.settings_designs(ui, &mut s),
                            Section::Layout => layout_click = self.settings_layouts(ui, &mut s.layout),
                            Section::Colors => hover = self.settings_colors(ui, &mut s),
                            Section::Pet => self.settings_pet(ui, &mut s),
                            Section::Notify => self.settings_notify(ui, &mut s),
                            Section::Window => self.settings_window(ui, &mut s),
                            Section::Privacy => self.settings_privacy(ui, &mut s),
                            Section::Keys => key_do = self.settings_keys(ui, &mut s.keys),
                            Section::Schedule => open_schedule = self.settings_schedule(ui, &mut s.sched),
                            Section::Plugins => self.settings_plugins(ui),
                        },
                    );
                    ui.add_space(6.0);
                    if let Some(e) = &s.error {
                        k.error(ui, e);
                    }
                    ui.horizontal(|ui| {
                        let r = ui.add(k.link_button(t("settings.open_file")));
                        if r.on_hover_text(short_path(&config::config_path())).clicked() {
                            todo = Some(Do::OpenConfig);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(k.primary_button(t("settings.save"))).on_hover_text(t("settings.save_hint")).clicked() {
                                todo = Some(Do::Save);
                            }
                            if ui.add(k.button(t("settings.cancel"))).on_hover_text(t("settings.cancel_hint")).clicked() {
                                todo = Some(Do::Cancel);
                            }
                        });
                    });
                });
        });

        // Hay que cerrar el panel para seguir y quedan cambios sin guardar: se pregunta.
        let mut answer = None;
        if s.leave.is_some() {
            let resp = k.modal(
                ctx,
                Id::unique("settings-leave"),
                false,
                380.0,
                t("settings.leave_title"),
                t("settings.leave_body"),
                |ui| {
                    ui.add_space(SPACE_M);
                    ui.horizontal(|ui| {
                        if ui.add(k.primary_button(t("settings.leave_save"))).clicked() {
                            answer = Some(Answer::Save);
                        }
                        if ui.add(k.danger_button(t("settings.leave_discard"))).clicked() {
                            answer = Some(Answer::Discard);
                        }
                        if ui.add(k.button(t("settings.leave_back"))).clicked() {
                            answer = Some(Answer::Back);
                        }
                    });
                },
            );
            if resp.should_close() && answer.is_none() {
                answer = Some(Answer::Back);
            }
            answer = answer.or_else(|| s.demo_answer.take());
        }
        let go = match answer {
            Some(Answer::Back) => {
                s.leave = None;
                None
            }
            Some(a) => s.leave.take().map(|l| (a, l)),
            None => None,
        };

        // El gancho de demo sostiene una vista previa sin ratón (ver settings_dev_hooks).
        s.hover = hover.or_else(|| self.dev.settings_hover.clone());
        let target = s.hover.clone().unwrap_or_else(|| s.draft.clone());
        let prev = std::mem::replace(&mut s.shown, target);
        let changed = prev != s.shown;
        if s.section != Section::Layout {
            s.layout.left_section();
        }
        let layout_click = layout_click.or_else(|| s.layout.dev_click.take());
        self.layout_frame(&mut s.layout, layout_click);
        if let Some(d) = key_do.or_else(|| self.dev.settings_keys.pop()) {
            self.keys_apply(&mut s.keys, d);
        }
        self.settings = Some(s);
        if changed {
            self.settings_apply(&prev);
        }
        match todo {
            Some(Do::Save) => self.save_settings(),
            Some(Do::Cancel) => self.cancel_settings(),
            Some(Do::OpenConfig) => platform::open_text(&config::config_path()),
            None => {}
        }
        if open_schedule {
            self.settings_leave(Leave::Schedule);
        }
        if let Some((a, leave)) = go {
            if a == Answer::Save {
                self.save_settings();
                // No se pudo guardar: el panel sigue abierto con el error a la vista.
                if self.settings.is_some() {
                    return;
                }
            } else {
                self.cancel_settings();
            }
            self.settings_go(leave);
        }
    }

    // ------------------------------------------------------------ secciones

    /// Galería de diseños. Devuelve el que está bajo el ratón (se mantiene entre tarjetas).
    fn settings_designs(&self, ui: &mut egui::Ui, s: &mut SettingsPanel) -> Option<Look> {
        self.kit().hint(ui, t("settings.design_hint"));
        ui.add_space(6.0);
        let gap = 10.0;
        let w = ((ui.available_width() - gap) / 2.0).floor();
        let mut hovered = None;
        let gallery = ui.vertical(|ui| {
            for row in DESIGNS.chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for d in row {
                        let selected = d.matches(&s.draft);
                        let r = self.design_card(ui, d, w, selected);
                        if r.hovered() {
                            hovered = Some(d.look());
                        }
                        if r.clicked() {
                            s.draft = d.look();
                        }
                    }
                });
                ui.add_space(gap);
            }
        });
        // Entre una tarjeta y otra se sigue viendo la última: así la ventana no parpadea.
        let inside = ui.rect_contains_pointer(gallery.response.rect);
        hovered.or_else(|| if inside { s.hover.clone() } else { None })
    }

    pub(super) fn design_card(&self, ui: &mut egui::Ui, d: &Design, w: f32, selected: bool) -> egui::Response {
        let (text, muted, accent, surface) = (self.ui.text, self.ui.muted, self.ui.accent, self.ui.surface);
        let preview_h = (w * 0.64).round();
        let (rect, resp) = ui.allocate_exact_size(vec2(w, preview_h + 40.0), Sense::click());
        let name = t(d.name_key());
        let desc = t(d.desc_key());
        a11y_view::name_node(ui.ctx(), resp.id, Some(Role::RadioButton), || format!("{name}: {desc}"), Some(selected));
        let colors = themes::preset(d.theme).unwrap_or_default();
        let preview = Rect::from_min_size(rect.min, vec2(w, preview_h));
        // Un fondo de escritorio con manchas de color y la mini ventana encima: así se ven las esquinas
        // y lo que deja pasar la transparencia.
        paint_wallpaper(ui.painter(), preview, surface);
        paint_mini_terminal(ui.painter(), preview.shrink(9.0), &colors, &d.look(), &self.cfg.pet.custom);
        let stroke = if selected {
            Stroke::new(2.0, accent)
        } else if resp.hovered() {
            Stroke::new(1.5, muted)
        } else {
            Stroke::new(1.0, surface)
        };
        ui.painter().rect_stroke(preview, CornerRadius::same(8), stroke, egui::StrokeKind::Outside);
        let p = ui.painter();
        let y = preview.bottom() + 6.0;
        let title = if selected { format!("✓ {name}") } else { name.to_string() };
        let font = bold_font(TEXT_LEAD);
        let title = crate::ui_kit::fit(ui.ctx(), &title, &font, w - 4.0);
        p.text(egui::pos2(rect.left() + 2.0, y), Align2::LEFT_TOP, title, font, if selected { accent } else { text });
        let desc = truncate(desc, (w / 5.6) as usize);
        p.text(egui::pos2(rect.left() + 2.0, y + 17.0), Align2::LEFT_TOP, desc, FontId::proportional(TEXT_TINY), muted);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        resp
    }

    /// Temas con su muestra de colores (el ratón previsualiza, el clic elige).
    fn settings_colors(&self, ui: &mut egui::Ui, s: &mut SettingsPanel) -> Option<Look> {
        let k = self.kit();
        let (text, accent, surface) = (k.text, k.accent, k.surface);
        k.hint(ui, t("settings.colors_hint"));
        ui.add_space(6.0);
        let mut hovered = None;
        let list = ui.vertical(|ui| {
            for name in themes::PRESETS {
                let Some(colors) = themes::preset(name) else { continue };
                let selected = s.draft.theme == *name;
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                a11y_view::name_node(ui.ctx(), resp.id, Some(Role::RadioButton), || name.to_string(), Some(selected));
                let p = ui.painter();
                if resp.hovered() || selected {
                    p.rect_filled(rect, CornerRadius::same(8), lift(surface, 0.03));
                }
                if selected {
                    p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, accent), egui::StrokeKind::Inside);
                }
                // Muestra: el fondo del terminal con los 8 colores y el texto.
                let sw = Rect::from_min_size(rect.min + vec2(8.0, 6.0), vec2(150.0, 22.0));
                p.rect_filled(sw, CornerRadius::same(5), hex(&colors.background));
                for (i, col) in colors.normal.iter().enumerate().skip(1).take(6) {
                    p.circle_filled(sw.left_center() + vec2(36.0 + i as f32 * 15.0, 0.0), 4.5, hex(col));
                }
                p.text(
                    sw.left_center() + vec2(8.0, 0.0),
                    Align2::LEFT_CENTER,
                    "Aa",
                    FontId::monospace(ui_kit::TEXT_SMALL),
                    hex(&colors.foreground),
                );
                p.circle_filled(sw.right_center() - vec2(10.0, 0.0), 4.5, hex(&colors.accent));
                let label = if selected { format!("✓ {name}") } else { name.to_string() };
                p.text(
                    egui::pos2(sw.right() + 12.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(TEXT_LEAD),
                    if selected { accent } else { text },
                );
                if resp.hovered() {
                    hovered = Some(Look { theme: name.to_string(), ..s.draft.clone() });
                }
                if resp.clicked() {
                    s.draft.theme = name.to_string();
                }
                ui.add_space(2.0);
            }
        });
        ui.add_space(6.0);
        ui.label(k.muted(t("settings.colors_custom"), TEXT_TINY));
        let inside = ui.rect_contains_pointer(list.response.rect);
        hovered.or_else(|| if inside { s.hover.clone() } else { None })
    }

    /// Mascotas: clic pone o quita una; «Sin mascota» las apaga.
    fn settings_pet(&self, ui: &mut egui::Ui, s: &mut SettingsPanel) {
        let k = self.kit();
        let (text, accent, surface) = (k.text, k.accent, k.surface);
        k.hint(ui, t("settings.pet_hint"));
        ui.add_space(6.0);
        let custom: Vec<String> = self.cfg.pet.custom.iter().map(|c| c.name.clone()).collect();
        let names: Vec<String> = pet::BUILTIN.iter().map(|s| s.to_string()).chain(custom).collect();
        let tile = vec2(((ui.available_width() - 3.0 * 8.0) / 4.0).floor(), 84.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for name in &names {
                let on = s.draft.pets.contains(name);
                let (rect, resp) = ui.allocate_exact_size(tile, Sense::click());
                a11y_view::name_node(ui.ctx(), resp.id, Some(Role::CheckBox), || name.clone(), Some(on));
                let p = ui.painter();
                p.rect_filled(rect, CornerRadius::same(10), if resp.hovered() { lift(surface, 0.04) } else { surface });
                if on {
                    p.rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.5, accent), egui::StrokeKind::Inside);
                }
                if let Some(sp) = pet::resolve(std::slice::from_ref(name), &self.cfg.pet.custom).into_iter().next() {
                    let scale = (40.0 / sp.size(1.0).y.max(1.0)).clamp(1.0, 3.5).floor();
                    let size = sp.size(scale);
                    sp.paint_still(
                        p,
                        egui::pos2(rect.center().x - size.x / 2.0, rect.top() + 10.0 + (44.0 - size.y) / 2.0),
                        scale,
                    );
                }
                let label = if on { format!("✓ {name}") } else { name.clone() };
                p.text(
                    egui::pos2(rect.center().x, rect.bottom() - 12.0),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(TEXT_SMALL),
                    if on { accent } else { text },
                );
                if resp.clicked() {
                    match s.draft.pets.iter().position(|n| n == name) {
                        Some(i) => {
                            s.draft.pets.remove(i);
                        }
                        None => s.draft.pets.push(name.clone()),
                    }
                }
            }
        });
        ui.add_space(10.0);
        let none = s.draft.pets.is_empty();
        if ui.selectable_label(none, RichText::new(t("settings.pet_none")).size(TEXT_BODY)).clicked() {
            s.draft.pets.clear();
        }
        ui.add_space(6.0);
        ui.label(k.muted(t("settings.pet_custom"), TEXT_TINY));
    }

    /// Avisos: la mascota de las notificaciones (una, la del sidebar o ninguna) y un color por tipo, con
    /// la miniatura que lleva la notificación de cada uno.
    fn settings_notify(&self, ui: &mut egui::Ui, s: &mut SettingsPanel) {
        let k = self.kit();
        let (text, accent, surface) = (k.text, k.accent, k.surface);
        k.hint(ui, t("settings.notify_hint"));
        ui.add_space(SPACE_M);
        k.section_title(ui, t("settings.notify_pet"));
        ui.add_space(SPACE_S);
        let resolve = |name: &str| pet::resolve(&[name.to_string()], &self.cfg.pet.custom).into_iter().next();
        // Lo que se ve con lo elegido ahora (la del sidebar sale del borrador de la sección «Mascota»).
        let sidebar = s.draft.pets.first().and_then(|n| resolve(n));
        let custom = self.cfg.pet.custom.iter().map(|c| c.name.clone());
        let choices: Vec<String> =
            ["", "none"].into_iter().map(String::from).chain(pet::BUILTIN.iter().map(|s| s.to_string())).chain(custom).collect();
        let tile = vec2(((ui.available_width() - 5.0 * 8.0) / 6.0).floor(), 66.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for value in &choices {
                let on = s.opts.notify_pet == *value;
                let label = match value.as_str() {
                    "" => t("settings.notify_pet_sidebar").to_string(),
                    "none" => t("settings.notify_pet_none").to_string(),
                    name => name.to_string(),
                };
                let (rect, resp) = ui.allocate_exact_size(tile, Sense::click());
                a11y_view::name_node(ui.ctx(), resp.id, Some(Role::RadioButton), || label.clone(), Some(on));
                let p = ui.painter();
                p.rect_filled(rect, CornerRadius::same(10), if resp.hovered() { lift(surface, 0.04) } else { surface });
                if on {
                    p.rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.5, accent), egui::StrokeKind::Inside);
                }
                let shown = match value.as_str() {
                    "" => sidebar.clone(),
                    "none" => None,
                    name => resolve(name),
                };
                if let Some(sp) = shown {
                    let scale = (30.0 / sp.size(1.0).y.max(1.0)).clamp(0.5, 2.5);
                    let size = sp.size(scale);
                    sp.paint_still(
                        p,
                        egui::pos2(rect.center().x - size.x / 2.0, rect.top() + 6.0 + (32.0 - size.y) / 2.0),
                        scale,
                    );
                } else {
                    p.text(rect.center() - vec2(0.0, 9.0), Align2::CENTER_CENTER, "—", FontId::proportional(TEXT_LEAD), k.muted);
                }
                p.text(
                    egui::pos2(rect.center().x, rect.bottom() - 11.0),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(TEXT_TINY),
                    if on { accent } else { text },
                );
                if resp.clicked() {
                    s.opts.notify_pet = value.clone();
                }
            }
        });
        let chosen = match s.opts.notify_pet.as_str() {
            "" => sidebar,
            "none" => None,
            name => resolve(name),
        };
        ui.add_space(SPACE_M);
        k.section_title(ui, t("settings.notify_colors"));
        ui.add_space(SPACE_S);
        for (i, kind) in crate::notice::Kind::ALL.into_iter().enumerate() {
            let mut color = hex(&s.opts.notify_colors[i]);
            ui.horizontal(|ui| {
                // La miniatura que lleva la notificación de este tipo.
                let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                let p = ui.painter();
                p.circle_filled(rect.center(), 17.0, color);
                if let Some(sp) = &chosen {
                    let scale = (22.0 / sp.size(1.0).y.max(1.0)).clamp(0.4, 2.0);
                    let size = sp.size(scale);
                    sp.paint_still(p, rect.center() - size / 2.0, scale);
                }
                ui.add_space(6.0);
                let picker = egui::color_picker::color_edit_button_srgba(ui, &mut color, egui::color_picker::Alpha::Opaque);
                if picker.changed() {
                    s.opts.notify_colors[i] = format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new(t(kind.label_key())).size(TEXT_BODY).color(text));
                    ui.label(k.muted(t(kind.hint_key()), TEXT_TINY));
                });
                let default = crate::notice::DEFAULT_COLORS[i];
                if !s.opts.notify_colors[i].eq_ignore_ascii_case(default) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(k.link_button(t("settings.notify_reset"))).clicked() {
                            s.opts.notify_colors[i] = default.to_string();
                        }
                    });
                }
            });
            ui.add_space(SPACE_S);
        }
    }

    /// Transparencia (en %), desenfoque, letra, esquinas y la vista previa de las imágenes pegadas.
    fn settings_window(&self, ui: &mut egui::Ui, s: &mut SettingsPanel) {
        let k = self.kit();
        let head = |ui: &mut egui::Ui, key: &'static str| {
            ui.add_space(SPACE_M);
            k.section_title(ui, t(key));
        };
        ui.spacing_mut().slider_width = (ui.available_width() - 170.0).clamp(120.0, 260.0);
        head(ui, "settings.transparency");
        let mut pct = s.draft.transparency();
        let slider = egui::Slider::new(&mut pct, 0..=MAX_TRANSPARENCY).suffix(" %").text(t("settings.transparency_label"));
        if ui.add(slider).changed() {
            s.draft.set_transparency(pct);
        }
        ui.label(k.muted(t("settings.transparency_hint"), TEXT_TINY));
        // macOS y Windows 11 (22H2+); en Windows 10 y Linux solo hay opacidad.
        let blur = translucency::blur_available();
        if blur {
            ui.add_space(SPACE_S);
            k.toggle(ui, &mut s.draft.blur, t("settings.blur"), None);
            k.toggle_hint(ui, t("settings.blur_hint"));
        }
        if translucency::backdrop_selectable() {
            ui.add_enabled_ui(s.draft.blur, |ui| {
                ui.horizontal(|ui| {
                    ui.label(k.muted(t("settings.backdrop"), TEXT_SMALL));
                    for b in translucency::Backdrop::PICKABLE {
                        let name = t(backdrop_key(b));
                        let on = s.opts.backdrop == b;
                        let r = ui.selectable_label(on, RichText::new(name).size(TEXT_BODY));
                        a11y_view::name_node(
                            ui.ctx(),
                            r.id,
                            Some(Role::RadioButton),
                            || tf("settings.backdrop_a11y", &[("name", name)]),
                            Some(on),
                        );
                        if r.clicked() {
                            s.opts.backdrop = b;
                        }
                    }
                });
                let hint = if s.opts.backdrop == translucency::Backdrop::Mica {
                    "settings.backdrop_mica_hint"
                } else {
                    "settings.backdrop_acrylic_hint"
                };
                k.toggle_hint(ui, t(hint));
            });
        }
        // En Windows y Linux la ventana nace opaca: pedir transparencia o desenfoque la primera vez pide reiniciar.
        if !translucency::window_transparent() && (s.draft.opacity < 1.0 || (blur && s.draft.blur)) {
            ui.label(RichText::new(t("toast.translucency_restart")).size(TEXT_SMALL).color(k.warn));
        }

        head(ui, "settings.font");
        ui.add(egui::Slider::new(&mut s.draft.font_size, 9.0..=24.0).step_by(0.5).text(t("settings.font_size")));
        ui.add(egui::Slider::new(&mut s.draft.line_height, 1.0..=1.8).step_by(0.05).text(t("settings.line_height")));

        head(ui, "settings.corners");
        ui.add(egui::Slider::new(&mut s.draft.corner_radius, 0..=16).suffix(" px").text(t("settings.corner_radius")));

        // No cambia cómo se ve la ventana: va con las opciones y se aplica al guardar.
        head(ui, "settings.images");
        k.toggle(ui, &mut s.opts.image_previews, t("settings.image_previews"), None);
        k.toggle_hint(ui, t("settings.image_previews_hint"));
        ui.add_space(SPACE_S);
        k.toggle(ui, &mut s.opts.image_strip, t("settings.image_strip"), None);
        k.toggle_hint(ui, t("settings.image_strip_hint"));
    }

    /// Terminal rápida, API para agentes y guardia de secretos: cada interruptor con una línea simple.
    fn settings_privacy(&self, ui: &mut egui::Ui, s: &mut SettingsPanel) {
        let k = self.kit();
        let head = |ui: &mut egui::Ui, key: &'static str| {
            ui.add_space(SPACE_M);
            k.section_title(ui, t(key));
        };
        let indented = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            ui.horizontal(|ui| {
                ui.add_space(TOGGLE_INDENT);
                add(ui);
            });
        };
        k.hint(ui, t("settings.privacy_hint"));

        head(ui, "settings.quick");
        k.toggle(ui, &mut s.opts.quick_enabled, t("settings.quick_enabled"), None);
        k.toggle_hint(ui, t("settings.quick_enabled_hint"));
        indented(ui, &mut |ui| {
            ui.label(RichText::new(t("settings.quick_hotkey")).size(TEXT_BODY).color(k.text));
            let label = if s.capturing {
                RichText::new(t("settings.quick_press")).size(TEXT_BODY).color(k.accent)
            } else {
                RichText::new(settings::pretty_hotkey(&s.opts.quick_hotkey, IS_MAC)).size(TEXT_LEAD).monospace()
            };
            let r = ui.add(egui::Button::new(label).selected(s.capturing));
            let hk = s.opts.quick_hotkey.clone();
            a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || tf("settings.quick_hotkey_a11y", &[("k", &hk)]), None);
            if r.on_hover_text(t("settings.quick_change")).clicked() {
                s.capturing = !s.capturing;
            }
            let alt = settings::pretty_hotkey(QUICK_ALTERNATIVE, IS_MAC);
            if s.opts.quick_hotkey != QUICK_ALTERNATIVE
                && ui.add(k.small_button(tf("settings.quick_use", &[("k", &alt)]))).clicked()
            {
                s.opts.quick_hotkey = QUICK_ALTERNATIVE.into();
                s.capturing = false;
            }
        });
        ui.add_space(SPACE_S);
        if s.opts.quick_hotkey.eq_ignore_ascii_case("ctrl+grave") {
            k.toggle_hint(ui, t("settings.quick_vscode"));
        }
        if crate::quick::parse(&s.opts.quick_hotkey).is_err() {
            let bad = tf("quick.invalid", &[("k", &s.opts.quick_hotkey)]);
            indented(ui, &mut |ui| {
                ui.label(RichText::new(bad.as_str()).size(TEXT_TINY).color(k.warn));
            });
        }

        head(ui, "settings.api");
        k.toggle(ui, &mut s.opts.api_enabled, t("settings.api_enabled"), None);
        k.toggle_hint(ui, t("settings.api_enabled_hint"));
        ui.add_enabled_ui(s.opts.api_enabled, |ui| {
            k.toggle(ui, &mut s.opts.api_read_other, t("settings.api_read"), None);
            k.toggle_hint(ui, t("settings.api_read_hint"));
            k.toggle(ui, &mut s.opts.api_send_other, t("settings.api_send"), None);
            k.toggle_hint(ui, t("settings.api_send_hint"));
            k.toggle(ui, &mut s.opts.api_create_tasks, t("settings.api_tasks"), None);
            k.toggle_hint(ui, t("settings.api_tasks_hint"));
            k.toggle(ui, &mut s.opts.api_mcp, t("settings.api_mcp"), None);
            k.toggle_hint(ui, t("settings.api_mcp_hint"));
        });

        head(ui, "settings.secrets");
        k.toggle(ui, &mut s.opts.secrets_mask, t("settings.secrets_mask"), None);
        k.toggle_hint(ui, t("settings.secrets_mask_hint"));
        k.toggle(ui, &mut s.opts.secrets_warn, t("settings.secrets_warn"), None);
        k.toggle_hint(ui, t("settings.secrets_warn_hint"));
    }

    /// Ganchos de demo: `NICTALOPE_DEMO_SETTINGS="design|layout|colors|pet|window|privacy|keys|schedule[:hover=<id>|:pick=<id>|:pct=30]"`
    /// abre el panel en esa sección a los NICTALOPE_DEMO_SETTINGS_MS (2500 por defecto) y, opcional,
    /// previsualiza un diseño (`hover`), lo elige (`pick`), pone la transparencia (`pct`), el atajo de la
    /// terminal rápida (`hotkey=alt+space`) o cambia opciones (`quick`, `nosend`, `nowarn`, `noimages`, `capture`).
    /// En `layout`, `hover` y `pick` son distribuciones (`pick` hace el clic) y `newtabs` marca «Usar en
    /// pestañas nuevas». En `keys`, ver `KeysTab::dev_hook` (`add`, `apply` y `confirm` se aplican a los
    /// NICTALOPE_DEMO_SETTINGS_KEYS_MS, 4000 por defecto). En `schedule`:
    /// `awake=on|auto|off`, `display`, `workday=08.00-17.00` y `open` (pulsa «Abrir Horario»). En todas:
    /// `dirty` deja un cambio sin guardar y `leave=save|discard|back` responde la pregunta al salir.
    /// `NICTALOPE_DEMO_SETTINGS_SAVE_MS` además pulsa «Guardar» a esos milisegundos.
    pub(super) fn settings_dev_hooks(&mut self, t: Duration) {
        let ms = |k: &str, d: u64| Duration::from_millis(std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d));
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_SETTINGS") else { return };
        if !self.dev.settings_opened && t > ms("NICTALOPE_DEMO_SETTINGS_MS", 2500) {
            self.dev.settings_opened = true;
            let mut parts = spec.split(':');
            let section = match parts.next() {
                Some("layout") => Section::Layout,
                Some("colors") => Section::Colors,
                Some("pet") => Section::Pet,
                Some("notify") => Section::Notify,
                Some("window") => Section::Window,
                Some("privacy") => Section::Privacy,
                Some("keys") => Section::Keys,
                Some("schedule") => Section::Schedule,
                Some("plugins") => Section::Plugins,
                _ => Section::Design,
            };
            self.open_settings(section);
            let mut open_schedule = false;
            for p in parts {
                // Para todas las secciones: un cambio sin guardar y la respuesta a la pregunta al salir.
                if let Some(s) = self.settings.as_mut() {
                    if p == "dirty" {
                        s.opts.secrets_warn = !s.opts.secrets_warn;
                        continue;
                    }
                    if let Some(a) = p.strip_prefix("leave=") {
                        s.demo_answer = Some(match a {
                            "save" => Answer::Save,
                            "discard" => Answer::Discard,
                            _ => Answer::Back,
                        });
                        continue;
                    }
                }
                if section == Section::Plugins {
                    self.settings_plugins_demo(p);
                    continue;
                }
                let Some(s) = self.settings.as_mut() else { break };
                let design = |id: &str| DESIGNS.iter().find(|d| d.id == id).map(Design::look);
                if section == Section::Layout {
                    s.layout.dev_hook(p);
                } else if section == Section::Keys {
                    if let Some(d) = s.keys.dev_hook(p) {
                        self.dev.settings_keys_later.push(d);
                    }
                } else if section == Section::Schedule {
                    if let Some(m) = p.strip_prefix("awake=") {
                        s.sched.awake = crate::awake::Mode::parse(m);
                    } else if let Some(w) = p.strip_prefix("workday=") {
                        // Los `:` separan las partes del gancho: la hora va con punto (08.00-17.00).
                        s.sched.workday = w.replace('.', ":");
                    } else if p == "display" {
                        s.sched.display = true;
                    } else if p == "open" {
                        open_schedule = true;
                    }
                } else if let Some(id) = p.strip_prefix("hover=") {
                    s.hover = design(id);
                    self.dev.settings_hover = s.hover.clone();
                } else if let Some(id) = p.strip_prefix("pick=")
                    && let Some(l) = design(id)
                {
                    s.draft = l;
                } else if let Some(n) = p.strip_prefix("pct=").and_then(|n| n.parse().ok()) {
                    s.draft.set_transparency(n);
                } else if let Some(k) = p.strip_prefix("hotkey=") {
                    s.opts.quick_hotkey = k.into();
                } else {
                    match p {
                        "quick" => s.opts.quick_enabled = true,
                        "nosend" => s.opts.api_send_other = false,
                        "nowarn" => s.opts.secrets_warn = false,
                        "noimages" => s.opts.image_previews = false,
                        "capture" => s.capturing = true,
                        _ => {}
                    }
                }
            }
            if open_schedule {
                self.settings_leave(Leave::Schedule);
            }
        }
        // Las acciones de «Claves» van un rato después, para que la captura muestre el antes y el después.
        if !self.dev.settings_keys_later.is_empty() && t > ms("NICTALOPE_DEMO_SETTINGS_KEYS_MS", 4000) {
            let mut later = std::mem::take(&mut self.dev.settings_keys_later);
            later.reverse();
            self.dev.settings_keys = later;
        }
        if !self.dev.settings_saved
            && std::env::var_os("NICTALOPE_DEMO_SETTINGS_SAVE_MS").is_some()
            && t > ms("NICTALOPE_DEMO_SETTINGS_SAVE_MS", 0)
        {
            self.dev.settings_saved = true;
            self.dev.settings_hover = None;
            self.save_settings();
        }
    }
}

/// Toma el próximo atajo apretado (con al menos un modificador) y saca esas teclas del cuadro, para
/// que no lleguen al terminal ni disparen los atajos de la app. Esc cancela.
fn capture_hotkey(ctx: &egui::Context, s: &mut SettingsPanel) {
    ctx.input_mut(|i| {
        for ev in &i.events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                if *key == Key::Escape {
                    s.capturing = false;
                } else if let Some(hk) = settings::hotkey_from_keys(*key, *modifiers) {
                    s.opts.quick_hotkey = hk;
                    s.capturing = false;
                }
            }
        }
        i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
    });
}

/// Clave de i18n del nombre de un fondo de Windows 11.
fn backdrop_key(b: translucency::Backdrop) -> &'static str {
    match b {
        translucency::Backdrop::Mica => "settings.backdrop_mica",
        _ => "settings.backdrop_acrylic",
    }
}

/// Radio de las esquinas de la mini ventana según `[ui] corner_radius`.
fn mini_radius(r: u8) -> CornerRadius {
    CornerRadius::same((r as f32 * 0.8).round().clamp(2.0, 14.0) as u8)
}

/// Las manchas del fondo de escritorio de las tarjetas: fijas, como un fondo de pantalla de verdad
/// (no dependen del tema que se está mirando).
const WALL_RED: Color32 = Color32::from_rgb(232, 72, 96);
const WALL_BLUE: Color32 = Color32::from_rgb(52, 150, 240);
const WALL_YELLOW: Color32 = Color32::from_rgb(245, 190, 50);

/// Fondo de escritorio de las tarjetas: neutro, con tres manchas de color lejos de las esquinas.
fn paint_wallpaper(painter: &egui::Painter, rect: Rect, base: Color32) {
    let p = painter.with_clip_rect(rect);
    p.rect_filled(rect, CornerRadius::same(8), base);
    let (w, h) = (rect.width(), rect.height());
    for (x, y, r, col) in [(0.22, 0.4, 0.3, WALL_RED), (0.62, 0.72, 0.34, WALL_BLUE), (0.84, 0.24, 0.2, WALL_YELLOW)] {
        p.circle_filled(rect.min + vec2(w * x, h * y), h * r, col);
    }
}

/// Una mini terminal con los colores, la letra, las esquinas, la transparencia y la mascota de `look`:
/// sidebar con dos tarjetas, una pestaña y un prompt con unas líneas de ejemplo.
fn paint_mini_terminal(painter: &egui::Painter, rect: Rect, c: &ColorConfig, look: &Look, custom: &[crate::config::CustomPet]) {
    let p = painter.with_clip_rect(rect);
    let radius = mini_radius(look.corner_radius);
    let k = rect.width() / 330.0;
    let opacity = translucency::opacity(&config::WindowConfig { opacity: look.opacity, ..Default::default() });
    // Con desenfoque, lo de atrás se ve lavado (como el material del sistema).
    if opacity < 1.0 && look.blur {
        p.rect_filled(rect, radius, Color32::from_white_alpha(40));
    }
    let chrome = translucency::tint(hex(&c.ui_background), translucency::chrome(opacity));
    let term_bg = translucency::tint(hex(&c.background), opacity);
    p.rect_filled(rect, radius, chrome);

    // Sidebar: dos tarjetas de agente y la mascota abajo.
    let side = Rect::from_min_max(rect.min, egui::pos2(rect.left() + rect.width() * 0.3, rect.bottom()));
    let surface = hex(&c.ui_surface);
    let card_r = CornerRadius::same((look.corner_radius as f32 * 0.6).round() as u8);
    for (i, status) in [&c.working, &c.done].into_iter().enumerate() {
        let top = side.top() + 16.0 * k + i as f32 * 30.0 * k;
        let card = Rect::from_min_size(egui::pos2(side.left() + 6.0 * k, top), vec2(side.width() - 12.0 * k, 24.0 * k));
        p.rect_filled(card, card_r, surface);
        p.circle_filled(card.left_center() + vec2(7.0 * k, 0.0), 2.6 * k, hex(status));
        let bar = Rect::from_min_size(card.left_center() + vec2(14.0 * k, -2.0 * k), vec2(card.width() * 0.55, 4.0 * k));
        p.rect_filled(bar, 2.0, hex(&c.ui_muted).gamma_multiply(0.8));
    }
    let species = pet::resolve(&look.pets, custom);
    let mut x = side.left() + 8.0 * k;
    for sp in species.iter().take(2) {
        let scale = (1.6 * k).max(1.0);
        let size = sp.size(scale);
        sp.paint_still(&p, egui::pos2(x, side.bottom() - size.y - 8.0 * k), scale);
        x += size.x + 6.0 * k;
    }

    // Pestaña y terminal.
    let tabs = Rect::from_min_max(egui::pos2(side.right(), rect.top()), egui::pos2(rect.right(), rect.top() + 18.0 * k));
    let tab = Rect::from_min_size(tabs.min + vec2(4.0 * k, 4.0 * k), vec2(70.0 * k, 12.0 * k));
    p.rect_filled(tab, card_r, surface);
    let term = Rect::from_min_max(egui::pos2(side.right(), tabs.bottom()), rect.max);
    p.rect_filled(term, CornerRadius { nw: 0, ne: 0, sw: 0, se: radius.se }, term_bg);

    let fs = (look.font_size * 0.62 * k).max(5.0);
    let lh = fs * look.line_height.clamp(1.0, 2.0);
    let font = FontId::monospace(fs);
    let fg = hex(&c.foreground);
    let (blue, green, red, dim) = (hex(&c.normal[4]), hex(&c.normal[2]), hex(&c.normal[1]), hex(&c.bright[0]));
    let accent = hex(&c.accent);
    let lines: [&[(&str, Color32)]; 6] = [
        &[("~/demo ", blue), ("❯ ", accent), ("cargo test", fg)],
        &[("   Compiling demo v0.1.0", dim)],
        &[("test parser::tokens ... ", fg), ("ok", green)],
        &[("- let n = old();", red)],
        &[("+ let n = parse(input)?;", green)],
        &[("~/demo ", blue), ("❯ ", accent)],
    ];
    let mut y = term.top() + 6.0 * k;
    let left = term.left() + 7.0 * k;
    let mut end = left;
    for line in lines {
        let mut x = left;
        for (s, col) in line {
            let r = p.text(egui::pos2(x, y), Align2::LEFT_TOP, *s, font.clone(), *col);
            x = r.right();
        }
        end = x;
        y += lh;
    }
    // Cursor al final del último prompt.
    let cur = Rect::from_min_size(egui::pos2(end, y - lh), vec2(fs * 0.6, fs * 1.15));
    p.rect_filled(cur, 0.0, hex(&c.cursor));
}
