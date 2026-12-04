//! Kit de interfaz: los tokens (espaciado, tamaños de letra, radios), los colores con nombre y los
//! componentes chicos que comparten las vistas (encabezado con cerrar, tarjeta, chip, interruptor,
//! botones, modal con Confirmar/Cancelar). No depende de `App`: los colores llegan en un [`Kit`]
//! armado con el tema (`App::kit()` en `app/ui_kit_view.rs`), que es `Copy` y se pasa sin pedir
//! prestado a `App`.
//!
//! Cada componente le pone nombre accesible a lo que dibuja (AccessKit está activado), sobre todo a
//! los botones de solo ícono.
//!
//! La negrita es de verdad: egui solo trae Ubuntu Light, así que se embebe Geist SemiBold (licencia
//! SIL OFL 1.1, `assets/fonts/OFL-Geist.txt`, unos 125 KB) como la familia [`BOLD`].

use eframe::egui;
use egui::{
    Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, Response, RichText, Role, Sense,
    Stroke, Ui, WidgetInfo, vec2,
};
use std::sync::Arc;

use crate::i18n::t;

// ── Espaciado ─────────────────────────────────────────────────────────────────────────────────
/// Entre elementos pegados (un título y su detalle).
pub const SPACE_XS: f32 = 2.0;
/// Entre filas de un mismo bloque.
pub const SPACE_S: f32 = 4.0;
/// Entre bloques de una tarjeta o de un formulario.
pub const SPACE_M: f32 = 8.0;
/// Entre secciones de una vista.
pub const SPACE_L: f32 = 14.0;
/// Antes de un bloque aparte (o al pie de una vista larga).
pub const SPACE_XL: f32 = 24.0;

// ── Tamaños de letra ──────────────────────────────────────────────────────────────────────────
/// Ejes de gráficos y rótulos diminutos dentro de un dibujo.
pub const TEXT_MICRO: f32 = 9.5;
/// Categorías, notas al pie y subtítulos de tarjeta.
pub const TEXT_TINY: f32 = 10.5;
/// Texto secundario: ayudas, barra de estado, etiquetas de campo.
pub const TEXT_SMALL: f32 = 11.0;
/// Texto de controles: botones, interruptores, filas de menú.
pub const TEXT_BODY: f32 = 12.0;
/// Títulos de tarjeta y de sección.
pub const TEXT_LEAD: f32 = 12.5;
/// Encabezado de una vista.
pub const TEXT_TITLE: f32 = 14.0;
/// Título de un modal.
pub const TEXT_HEADING: f32 = 15.0;
/// El número grande de una tarjeta de métricas.
pub const TEXT_STAT: f32 = 20.0;
/// Lo que se escribe en la paleta de comandos (más grande que el resto: es lo que se mira).
pub const TEXT_INPUT: f32 = 16.0;

// ── Medidas ───────────────────────────────────────────────────────────────────────────────────
/// Alto del encabezado (y del pie) de una vista de pantalla completa.
pub const BAR_H: f32 = 40.0;
/// Margen interno del encabezado y del pie de una vista.
pub const BAR_MARGIN: Margin = Margin::symmetric(14, 8);
/// Radio de los modales.
pub const MODAL_RADIUS: u8 = 12;
/// Radio de las ventanas flotantes (paleta, ajustes).
pub const POPUP_RADIUS: u8 = 14;
/// Radio mínimo de una tarjeta (con `corner_radius` chico se ven cuadradas).
pub const CARD_MIN_RADIUS: u8 = 8;
/// Ancho del riel de un [`Kit::toggle`] y su separación de la etiqueta.
const TOGGLE_TRACK: egui::Vec2 = vec2(26.0, 15.0);
const TOGGLE_GAP: f32 = 7.0;
/// Sangría que alinea algo debajo de un interruptor con su etiqueta ([`Kit::toggle_hint`]).
pub const TOGGLE_INDENT: f32 = TOGGLE_TRACK.x + TOGGLE_GAP;

// ── Colores intencionales (no salen del tema) ─────────────────────────────────────────────────
/// El punto de grabación: rojo en cualquier tema, como en toda grabadora.
pub const REC_RED: Color32 = Color32::from_rgb(235, 72, 72);
/// Agente atascado: ámbar, que no se confunda con «trabajando» de ningún tema. Para dibujar se usa
/// [`Kit::stuck`], que lo oscurece en temas claros.
pub const STUCK_AMBER: Color32 = Color32::from_rgb(245, 170, 60);
/// Avisos (cuota o contexto casi llenos). Para dibujar se usa [`Kit::warn`], legible en temas claros.
pub const WARN_ORANGE: Color32 = Color32::from_rgb(255, 170, 90);

/// Nombre de la familia de letra negrita (`FontFamily::Name`).
pub const BOLD: &str = "bold";
const BOLD_TTF: &[u8] = include_bytes!("../assets/fonts/Geist-SemiBold.ttf");

/// La familia negrita, para `RichText::family` o `FontId::new`.
pub fn bold_family() -> FontFamily {
    FontFamily::Name(BOLD.into())
}

/// Letra negrita del tamaño `size`, para lo que se dibuja con el painter.
pub fn bold_font(size: f32) -> FontId {
    FontId::new(size, bold_family())
}

/// Texto en negrita (sin color: lo pone quien lo usa o el estilo).
pub fn bold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text.into()).size(size).family(bold_family())
}

/// Agrega la familia [`BOLD`] a `defs`. Lo que Geist no trae (⌘, ✓, ▸…) cae en las letras de la
/// familia proporcional, en el mismo orden. Llamarla después de cargar las letras de respaldo.
pub fn install_bold(defs: &mut FontDefinitions) {
    defs.font_data.insert(BOLD.into(), Arc::new(FontData::from_static(BOLD_TTF)));
    let mut list = vec![BOLD.to_string()];
    list.extend(defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    defs.families.insert(bold_family(), list);
}

/// Aclara (o oscurece, si `k` < 0) un color de forma uniforme.
pub fn lift(c: Color32, k: f32) -> Color32 {
    let f = |v: u8| (v as f32 + 255.0 * k).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// Luminancia relativa (WCAG) de un color.
fn rel_luminance(c: Color32) -> f32 {
    let ch = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
}

/// Contraste WCAG entre dos colores (de 1 a 21).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (rel_luminance(a), rel_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// De las opciones, la que mejor se lee sobre `bg`.
fn best_on(bg: Color32, options: &[Color32]) -> Color32 {
    options.iter().copied().max_by(|a, b| contrast(*a, bg).total_cmp(&contrast(*b, bg))).unwrap_or(Color32::RED)
}

/// Contraste mínimo de texto (WCAG AA para letra chica).
pub const MIN_TEXT_CONTRAST: f32 = 4.5;

/// `c` oscurecido (sobre fondos claros) o aclarado (sobre oscuros) lo justo para llegar a `min` de
/// contraste con todos los `bgs`. Si ya se lee, queda igual: los temas oscuros no cambian.
pub fn readable_on(c: Color32, bgs: &[Color32], min: f32) -> Color32 {
    let Some(&first) = bgs.first() else { return c };
    let worst = |c: Color32| bgs.iter().map(|bg| contrast(c, *bg)).fold(f32::INFINITY, f32::min);
    let step = if contrast(Color32::WHITE, first) >= contrast(Color32::BLACK, first) { 0.02 } else { -0.02 };
    let mut out = c;
    for _ in 0..50 {
        if worst(out) >= min {
            break;
        }
        out = lift(out, step);
    }
    out
}

/// El texto que mejor se lee sobre un relleno de color (un botón de acento o de peligro).
pub fn ink_on(fill: Color32) -> Color32 {
    best_on(fill, &[Color32::WHITE, Color32::from_rgb(14, 16, 18)])
}

/// Recorta `text` (con «…») para que entre en `max_w` puntos con la letra `font`. Mide de verdad,
/// así sirve para la negrita, que es más ancha que la letra normal.
pub fn fit(ctx: &egui::Context, text: &str, font: &FontId, max_w: f32) -> String {
    let width = |s: String| ctx.fonts_mut(|f| f.layout_no_wrap(s, font.clone(), Color32::WHITE).size().x);
    if width(text.to_string()) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    // Búsqueda binaria del largo más grande que entra.
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let s: String = chars[..mid].iter().collect::<String>() + "…";
        if width(s) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

/// Lo que devuelve [`Kit::header`].
pub struct Header {
    /// Se tocó el botón de cerrar.
    pub close: bool,
    /// El título, por si se le quiere poner una ayuda (`on_hover_text`).
    pub title: Response,
}

/// Los colores y el radio del tema, listos para los componentes. Se arma con `App::kit()`.
#[derive(Clone, Copy, Debug)]
pub struct Kit {
    pub bg: Color32,
    pub surface: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    /// Rojo del tema (el de la paleta ANSI que mejor se lee sobre el fondo de la interfaz).
    pub danger: Color32,
    /// Naranja de aviso, legible sobre el fondo.
    pub warn: Color32,
    /// Verde de «bien» o «agregado» (de la paleta ANSI), legible sobre el fondo.
    pub ok: Color32,
    /// Ámbar de agente atascado ([`STUCK_AMBER`]), oscurecido en temas claros para que se lea.
    pub stuck: Color32,
    /// Texto sobre un relleno de acento (botón principal).
    pub on_accent: Color32,
    /// `[ui] corner_radius`.
    pub radius: u8,
    /// El fondo de la interfaz es claro.
    pub light: bool,
}

/// Los colores de la interfaz de los que sale un [`Kit`].
pub struct Palette<'a> {
    pub bg: Color32,
    pub surface: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    /// Los 16 colores del terminal (de ahí sale el rojo de peligro).
    pub ansi: &'a [Color32; 16],
    pub radius: u8,
}

impl Kit {
    pub fn new(p: Palette) -> Self {
        let light = rel_luminance(p.bg) > 0.4;
        // Se leen sobre el fondo y sobre las tarjetas (`surface`), que en los temas claros es más oscura.
        let grounds = [p.bg, p.surface];
        let readable = |c: Color32| readable_on(c, &grounds, MIN_TEXT_CONTRAST);
        Self {
            bg: p.bg,
            surface: p.surface,
            text: p.text,
            muted: p.muted,
            accent: p.accent,
            danger: readable(best_on(p.bg, &[p.ansi[1], p.ansi[9]])),
            warn: readable(WARN_ORANGE),
            ok: readable(best_on(p.bg, &[p.ansi[2], p.ansi[10]])),
            stuck: readable(STUCK_AMBER),
            on_accent: ink_on(p.accent),
            radius: p.radius,
            light,
        }
    }

    /// Radio de los controles.
    pub fn corner(&self) -> CornerRadius {
        CornerRadius::same(self.radius)
    }

    /// Radio de las tarjetas (nunca menos de [`CARD_MIN_RADIUS`]).
    pub fn card_corner(&self) -> CornerRadius {
        CornerRadius::same(self.radius.max(CARD_MIN_RADIUS))
    }

    /// Un fondo apenas distinto de la superficie (botones sobre una tarjeta).
    pub fn raised(&self) -> Color32 {
        lift(self.surface, if self.light { -0.04 } else { 0.05 })
    }

    // ── Texto ─────────────────────────────────────────────────────────────────────────────────

    /// Título de una vista: negrita, [`TEXT_TITLE`].
    pub fn title(&self, text: impl Into<String>) -> RichText {
        bold(text, TEXT_TITLE).color(self.text)
    }

    /// Título de un modal: negrita, [`TEXT_HEADING`].
    pub fn heading(&self, text: impl Into<String>) -> RichText {
        bold(text, TEXT_HEADING).color(self.text)
    }

    /// Título de tarjeta o de sección: negrita, [`TEXT_LEAD`].
    pub fn lead(&self, text: impl Into<String>) -> RichText {
        bold(text, TEXT_LEAD).color(self.text)
    }

    /// Texto apagado de tamaño `size`.
    pub fn muted(&self, text: impl Into<String>, size: f32) -> RichText {
        RichText::new(text.into()).size(size).color(self.muted)
    }

    /// Título de sección con su espacio debajo.
    pub fn section_title(&self, ui: &mut Ui, text: &str) -> Response {
        let r = ui.label(self.lead(text));
        ui.add_space(SPACE_S);
        r
    }

    /// Texto secundario (ayuda, explicación): apagado, [`TEXT_SMALL`].
    pub fn hint(&self, ui: &mut Ui, text: impl Into<String>) -> Response {
        ui.label(self.muted(text, TEXT_SMALL))
    }

    /// Un error en una línea, con el rojo del tema.
    pub fn error(&self, ui: &mut Ui, text: impl Into<String>) -> Response {
        ui.label(RichText::new(text.into()).size(TEXT_SMALL).color(self.danger))
    }

    // ── Botones ───────────────────────────────────────────────────────────────────────────────

    /// Botón de solo ícono con borde: `name` es la ayuda al pasar y su nombre accesible.
    pub fn icon_button(&self, ui: &mut Ui, icon: &str, name: &str) -> Response {
        ui.button(RichText::new(icon).size(13.0)).on_hover_text(name).accessible_name(name)
    }

    /// El ✕ de un encabezado. `name` es la ayuda y el nombre accesible («Cerrar», «Ocultar»…).
    pub fn close_button(&self, ui: &mut Ui, name: &str) -> bool {
        self.icon_button(ui, "✕", name).clicked()
    }

    /// El ✕ sin borde de una tarjeta o un aviso (descartarlo).
    pub fn dismiss_button(&self, ui: &mut Ui, name: &str) -> bool {
        ui.add(egui::Button::new(RichText::new("✕").size(TEXT_SMALL).color(self.muted)).frame(false))
            .on_hover_text(name)
            .accessible_name(name)
            .clicked()
    }

    /// La acción principal: fondo de acento.
    pub fn primary_button(&self, text: impl Into<String>) -> egui::Button<'static> {
        egui::Button::new(RichText::new(text.into()).size(TEXT_BODY).color(self.on_accent)).fill(self.accent)
    }

    /// Una acción normal con fondo suave (Guardar, Aceptar en un modal).
    pub fn button(&self, text: impl Into<String>) -> egui::Button<'static> {
        egui::Button::new(RichText::new(text.into()).size(TEXT_BODY)).fill(self.raised())
    }

    /// Como [`Kit::button`], en chico (tarjetas del sidebar).
    pub fn small_button(&self, text: impl Into<String>) -> egui::Button<'static> {
        egui::Button::new(RichText::new(text.into()).size(TEXT_SMALL)).fill(self.raised())
    }

    /// Una acción destructiva (Borrar, Descartar): texto y borde en el rojo del tema.
    pub fn danger_button(&self, text: impl Into<String>) -> egui::Button<'static> {
        egui::Button::new(RichText::new(text.into()).size(TEXT_BODY).color(self.danger))
            .fill(self.danger.gamma_multiply(0.12))
            .stroke(Stroke::new(1.0, self.danger.gamma_multiply(0.5)))
    }

    /// Un enlace sin borde y apagado («Siguiente», «Omitir»).
    pub fn link_button(&self, text: impl Into<String>) -> egui::Button<'static> {
        egui::Button::new(RichText::new(text.into()).size(TEXT_SMALL).color(self.muted)).frame(false)
    }

    // ── Piezas ────────────────────────────────────────────────────────────────────────────────

    /// Una etiqueta chica con fondo del color `color` (estado, cantidad, perfil).
    pub fn chip(&self, ui: &mut Ui, text: &str, color: Color32) -> Response {
        let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(TEXT_TINY), color);
        let pad = vec2(7.0, 2.0);
        let (rect, resp) = ui.allocate_exact_size(galley.size() + 2.0 * pad, Sense::hover());
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same((rect.height() / 2.0) as u8), color.gamma_multiply(0.16));
            p.galley(rect.min + pad, galley, color);
        }
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
        resp
    }

    /// Interruptor con su etiqueta (y una ayuda al pasar, si hay). Toda la fila responde al clic,
    /// como una casilla, y AccessKit lo ve como casilla marcada o no.
    pub fn toggle(&self, ui: &mut Ui, on: &mut bool, label: &str, help: Option<&str>) -> Response {
        let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(TEXT_BODY), self.text);
        let (track, gap) = (TOGGLE_TRACK, TOGGLE_GAP);
        let h = track.y.max(galley.size().y);
        let (rect, mut resp) = ui.allocate_exact_size(vec2(track.x + gap + galley.size().x, h), Sense::click());
        if resp.clicked() {
            *on = !*on;
            resp.mark_changed();
        }
        let (state, enabled) = (*on, ui.is_enabled());
        resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, state, label));
        if ui.is_rect_visible(rect) {
            let k = ui.ctx().animate_bool(resp.id, state);
            let t_rect = egui::Rect::from_min_size(rect.left_center() - vec2(0.0, track.y / 2.0), track);
            let round = CornerRadius::same((track.y / 2.0) as u8);
            let off = lift(self.surface, if self.light { -0.12 } else { 0.12 });
            let p = ui.painter();
            p.rect_filled(t_rect, round, lerp_color(off, self.accent, k));
            if resp.hovered() {
                p.rect_stroke(t_rect, round, Stroke::new(1.0, self.accent.gamma_multiply(0.6)), egui::StrokeKind::Outside);
            }
            let r = track.y / 2.0 - 2.0;
            let x = egui::lerp(t_rect.left() + r + 2.0..=t_rect.right() - r - 2.0, k);
            let knob = if state { self.bg } else { self.text.gamma_multiply(0.85) };
            p.circle_filled(egui::pos2(x, t_rect.center().y), r, knob);
            let color = if enabled { self.text } else { self.muted };
            p.galley(egui::pos2(t_rect.right() + gap, rect.center().y - galley.size().y / 2.0), galley, color);
        }
        match help {
            Some(h) => resp.on_hover_text(h),
            None => resp,
        }
    }

    /// La explicación de un interruptor: apagada, chica y alineada con su etiqueta.
    pub fn toggle_hint(&self, ui: &mut Ui, text: impl Into<String>) {
        // Con un margen (y no un espacio en una fila) el texto largo se parte en renglones.
        let indent = Margin { left: TOGGLE_INDENT as i8, ..Margin::ZERO };
        egui::Frame::new().inner_margin(indent).show(ui, |ui| ui.label(self.muted(text, TEXT_TINY)));
        ui.add_space(SPACE_S);
    }

    /// El marco de una tarjeta; con `selected`, borde de acento.
    pub fn card_frame(&self, selected: bool) -> egui::Frame {
        let stroke = if selected { Stroke::new(1.0, self.accent.gamma_multiply(0.7)) } else { Stroke::NONE };
        egui::Frame::new().fill(self.surface).stroke(stroke).corner_radius(self.card_corner()).inner_margin(Margin::same(12))
    }

    /// El marco de una tarjeta del sidebar (sugerencia, actualización, aprobaciones, intentos…):
    /// superficie con un borde del color `stroke`, que dice de qué se trata.
    pub fn side_card(&self, stroke: Color32) -> egui::Frame {
        egui::Frame::new()
            .fill(self.surface)
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(CornerRadius::same(self.radius.saturating_add(2)))
            .inner_margin(Margin::same(10))
    }

    /// Una tarjeta con su contenido.
    pub fn card<R>(&self, ui: &mut Ui, selected: bool, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
        self.card_frame(selected).show(ui, add)
    }

    /// Tarjeta de un número (métricas, grabadora de vuelo): título apagado con un punto de color
    /// opcional, el número grande en negrita y un detalle debajo.
    pub fn stat_card(&self, ui: &mut Ui, width: f32, dot: Option<Color32>, title: &str, big: &str, sub: &str) {
        self.card(ui, false, |ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    if let Some(color) = dot {
                        let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, color);
                    }
                    ui.label(self.muted(title, TEXT_SMALL));
                });
                ui.label(bold(big, TEXT_STAT).color(self.text));
                ui.label(self.muted(sub, TEXT_TINY));
            });
        });
    }

    // ── Vistas ────────────────────────────────────────────────────────────────────────────────

    fn bar_frame(&self) -> egui::Frame {
        egui::Frame::new().fill(self.bg).inner_margin(BAR_MARGIN)
    }

    /// Encabezado de una vista de pantalla completa: título en negrita, lo que agregue `left`
    /// junto al título, y a la derecha el ✕ (con `close_name` como ayuda y nombre accesible) y lo
    /// que agregue `right` (de derecha a izquierda).
    pub fn header(
        &self,
        ui: &mut Ui,
        id: &'static str,
        title: &str,
        close_name: &str,
        left: impl FnOnce(&mut Ui),
        right: impl FnOnce(&mut Ui),
    ) -> Header {
        egui::Panel::top(id)
            .exact_size(BAR_H)
            .show_separator_line(false)
            .frame(self.bar_frame())
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let title = ui.label(self.title(title));
                    left(ui);
                    let close = ui
                        .with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let close = self.close_button(ui, close_name);
                            right(ui);
                            close
                        })
                        .inner;
                    Header { close, title }
                })
                .inner
            })
            .inner
    }

    /// Pie de una vista: `left` de izquierda a derecha y `right` desde el borde derecho.
    pub fn footer(&self, ui: &mut Ui, id: &'static str, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
        egui::Panel::bottom(id).exact_size(BAR_H).show_separator_line(false).frame(self.bar_frame()).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                left(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), right);
            });
        });
    }

    // ── Modales ───────────────────────────────────────────────────────────────────────────────

    /// El marco de un modal; con `danger`, borde rojo (la acción no se puede deshacer).
    pub fn modal_frame(&self, danger: bool) -> egui::Frame {
        let stroke = if danger { self.danger } else { self.accent.gamma_multiply(0.5) };
        egui::Frame::new()
            .fill(self.bg)
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(CornerRadius::same(MODAL_RADIUS))
            .inner_margin(Margin::same(18))
    }

    /// Un modal de ancho `width` con título y texto (si `body` no está vacío). AccessKit lo ve como
    /// diálogo con el título de nombre. `add` dibuja el resto (campos y [`Kit::modal_actions`]).
    #[allow(clippy::too_many_arguments)]
    pub fn modal<R>(
        &self,
        ctx: &egui::Context,
        id: egui::Id,
        danger: bool,
        width: f32,
        title: &str,
        body: &str,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> egui::ModalResponse<R> {
        egui::Modal::new(id).frame(self.modal_frame(danger)).show(ctx, |ui| {
            ui.set_width(width);
            let name = title.to_string();
            ui.ctx().accesskit_node_builder(ui.unique_id(), |n| {
                n.set_role(Role::Dialog);
                n.set_label(name);
            });
            ui.label(self.heading(title));
            if !body.is_empty() {
                ui.label(self.muted(body, 11.5));
            }
            add(ui)
        })
    }

    /// La fila de Confirmar/Cancelar de un modal: `Some(true)` si se confirmó, `Some(false)` si se
    /// canceló. Con `danger`, el botón de confirmar es rojo.
    pub fn modal_actions(&self, ui: &mut Ui, ok: &str, danger: bool) -> Option<bool> {
        let mut choice = None;
        ui.horizontal(|ui| {
            let ok_btn = if danger { self.danger_button(ok) } else { self.button(ok) };
            if ui.add(ok_btn).clicked() {
                choice = Some(true);
            }
            if ui.button(RichText::new(t("common.cancel")).size(TEXT_BODY)).clicked() {
                choice = Some(false);
            }
        });
        choice
    }
}

fn lerp_color(a: Color32, b: Color32, k: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::hex;

    fn kit(bg: &str) -> Kit {
        let mut ansi = [Color32::BLACK; 16];
        ansi[1] = hex("#cf222e");
        ansi[9] = hex("#ff7b86");
        let g = hex("#888888");
        Kit::new(Palette { bg: hex(bg), surface: hex(bg), text: g, muted: g, accent: hex("#0969da"), ansi: &ansi, radius: 6 })
    }

    #[test]
    fn el_rojo_de_peligro_se_lee_sobre_el_fondo() {
        // Sobre blanco gana el rojo oscuro; sobre casi negro, el claro.
        assert_eq!(kit("#ffffff").danger, hex("#cf222e"));
        assert_eq!(kit("#0d0d10").danger, hex("#ff7b86"));
        assert!(kit("#ffffff").light && !kit("#0d0d10").light);
    }

    #[test]
    fn el_aviso_se_oscurece_en_temas_claros() {
        let (claro, oscuro) = (kit("#ffffff"), kit("#141418"));
        assert_eq!(oscuro.warn, WARN_ORANGE);
        assert!(contrast(claro.warn, claro.bg) > contrast(WARN_ORANGE, claro.bg));
    }

    #[test]
    fn readable_on_solo_corrige_lo_que_no_se_lee() {
        let (blanco, casi_negro) = (hex("#ffffff"), hex("#101014"));
        // Ya se lee: no cambia.
        assert_eq!(readable_on(hex("#cf222e"), &[blanco], MIN_TEXT_CONTRAST), hex("#cf222e"));
        assert_eq!(readable_on(WARN_ORANGE, &[casi_negro], MIN_TEXT_CONTRAST), WARN_ORANGE);
        // No se lee: se oscurece sobre blanco y se aclara sobre negro, hasta llegar al mínimo.
        let sobre_blanco = readable_on(STUCK_AMBER, &[blanco], MIN_TEXT_CONTRAST);
        assert!(contrast(sobre_blanco, blanco) >= MIN_TEXT_CONTRAST);
        assert!(rel_luminance(sobre_blanco) < rel_luminance(STUCK_AMBER));
        let sobre_negro = readable_on(hex("#3b3b44"), &[casi_negro], MIN_TEXT_CONTRAST);
        assert!(contrast(sobre_negro, casi_negro) >= MIN_TEXT_CONTRAST);
        // Con dos fondos, vale el peor.
        let dos = readable_on(WARN_ORANGE, &[blanco, hex("#eaeef2")], MIN_TEXT_CONTRAST);
        assert!(contrast(dos, hex("#eaeef2")) >= MIN_TEXT_CONTRAST);
    }

    /// En cada tema incluido, los colores de estado y el texto sobre el acento se leen sobre el
    /// fondo y sobre las tarjetas. Antes el ámbar, el naranja y el salmón quedaban en ~2:1 en
    /// github-light («Papel»).
    #[test]
    fn los_colores_de_estado_se_leen_en_todos_los_temas() {
        for name in crate::themes::PRESETS {
            let c = crate::themes::preset(name).unwrap();
            let mut ansi = [Color32::BLACK; 16];
            for (i, h) in c.normal.iter().chain(c.bright.iter()).enumerate() {
                ansi[i] = hex(h);
            }
            let (bg, surface) = (hex(&c.ui_background), hex(&c.ui_surface));
            let k = Kit::new(Palette {
                bg,
                surface,
                text: hex(&c.ui_text),
                muted: hex(&c.ui_muted),
                accent: hex(&c.accent),
                ansi: &ansi,
                radius: 6,
            });
            for (what, color) in [("danger", k.danger), ("warn", k.warn), ("ok", k.ok), ("stuck", k.stuck)] {
                for ground in [bg, surface] {
                    let ratio = contrast(color, ground);
                    assert!(ratio >= MIN_TEXT_CONTRAST, "{name}: {what} {color:?} sobre {ground:?} = {ratio:.2}");
                }
            }
            let muted = readable_on(hex(&c.ui_muted), &[bg, surface], MIN_TEXT_CONTRAST);
            assert!(contrast(muted, surface) >= MIN_TEXT_CONTRAST, "{name}: muted");
            let on_accent = contrast(k.on_accent, k.accent);
            assert!(on_accent >= MIN_TEXT_CONTRAST, "{name}: texto sobre el acento = {on_accent:.2}");
        }
    }

    #[test]
    fn contraste_de_los_extremos() {
        assert!((contrast(Color32::WHITE, Color32::BLACK) - 21.0).abs() < 0.1);
        assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 0.01);
    }

    #[test]
    fn la_negrita_cae_en_la_proporcional() {
        let mut defs = FontDefinitions::default();
        install_bold(&mut defs);
        let list = &defs.families[&bold_family()];
        assert_eq!(list[0], BOLD);
        assert_eq!(&list[1..], &defs.families[&FontFamily::Proportional][..]);
        assert!(defs.font_data.contains_key(BOLD));
    }

    #[test]
    fn fit_recorta_con_puntos_suspensivos() {
        let ctx = egui::Context::default();
        let mut defs = FontDefinitions::default();
        install_bold(&mut defs);
        ctx.set_fonts(defs);
        // Las letras se cargan al empezar un cuadro: se mide adentro de uno.
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let font = bold_font(12.5);
            assert_eq!(fit(ui.ctx(), "corto", &font, 500.0), "corto");
            let cut = fit(ui.ctx(), "un nombre bastante largo para la tarjeta", &font, 80.0);
            assert!(cut.ends_with('…') && cut.chars().count() < 20, "{cut}");
        });
        out.textures_delta.clear();
    }
}

#[cfg(test)]
mod clicks {
    use eframe::egui::{self, Event, PointerButton, Pos2, RawInput};

    /// Corre un cuadro con un botón (con o sin ayuda) y devuelve si hubo clic y dónde quedó.
    fn frame(ctx: &egui::Context, events: Vec<Event>, time: f64, tip: bool) -> (bool, egui::Rect) {
        let input = RawInput { events, time: Some(time), ..Default::default() };
        let mut out = (false, egui::Rect::NOTHING);
        let mut o = ctx.run_ui(input, |ui| {
            let r = ui.button("Guardar");
            out.1 = r.rect;
            out.0 = if tip { r.on_hover_text("ayuda").clicked() } else { r.clicked() };
        });
        o.textures_delta.clear();
        out
    }

    fn press(p: Pos2, down: bool) -> Event {
        Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: down, modifiers: Default::default() }
    }

    fn probe(tip: bool, hover_first: f64, same_frame: bool) -> bool {
        let ctx = egui::Context::default();
        let (_, rect) = frame(&ctx, vec![], 0.0, tip);
        let p = rect.center();
        let mut t = 0.1;
        let mut clicked = false;
        if hover_first > 0.0 {
            frame(&ctx, vec![Event::PointerMoved(p)], t, tip);
            while t < hover_first {
                t += 0.05;
                clicked |= frame(&ctx, vec![], t, tip).0;
            }
            t += 0.016;
            if same_frame {
                clicked |= frame(&ctx, vec![press(p, true), press(p, false)], t, tip).0;
            } else {
                clicked |= frame(&ctx, vec![press(p, true)], t, tip).0;
                clicked |= frame(&ctx, vec![press(p, false)], t + 0.016, tip).0;
            }
        } else if same_frame {
            clicked |= frame(&ctx, vec![Event::PointerMoved(p), press(p, true), press(p, false)], t, tip).0;
        } else {
            clicked |= frame(&ctx, vec![Event::PointerMoved(p), press(p, true)], t, tip).0;
            clicked |= frame(&ctx, vec![press(p, false)], t + 0.016, tip).0;
        }
        for _ in 0..3 {
            t += 0.016;
            clicked |= frame(&ctx, vec![], t, tip).0;
        }
        clicked
    }

    /// `boton.on_hover_text(..).clicked()` no pierde clics: ni el muy rápido (apretar y soltar en el
    /// mismo cuadro, como llegan de winit o de un clic sintético) ni con la ayuda ya a la vista.
    #[test]
    fn la_ayuda_no_se_come_el_clic() {
        for tip in [false, true] {
            for hover in [0.0, 1.5] {
                for same in [true, false] {
                    assert!(probe(tip, hover, same), "ayuda={tip} quieto={hover}s mismo cuadro={same}");
                }
            }
        }
    }

    /// Las vistas usan la escala de tamaños de arriba: un número suelto en `.size(…)` o en
    /// `FontId::…(…)` solo vale para un ícono (un glifo de uno o dos caracteres) o un spinner.
    #[test]
    fn las_vistas_usan_los_tamanos_del_kit() {
        fn literal_size(line: &str) -> bool {
            [".size(", "FontId::proportional(", "FontId::monospace("]
                .iter()
                .any(|p| line.match_indices(p).any(|(i, _)| line[i + p.len()..].starts_with(|c: char| c.is_ascii_digit())))
        }
        // Un ícono: un literal de uno o dos caracteres («×», «⚙», «✻») en la línea o en las dos de arriba.
        fn icon(ctx: &str) -> bool {
            let quotes: Vec<usize> = ctx.match_indices('"').map(|(i, _)| i).collect();
            quotes.chunks(2).any(|q| q.len() == 2 && (1..=2).contains(&ctx[q[0] + 1..q[1]].chars().count()))
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files: Vec<_> = std::fs::read_dir(root.join("app")).unwrap().map(|e| e.unwrap().path()).collect();
        files.push(root.join("palette.rs"));
        let mut loose = Vec::new();
        for f in files {
            // La tarjeta para compartir es una imagen con su propio diseño.
            if f.file_name().is_some_and(|n| n == "share_view.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (n, line) in lines.iter().enumerate() {
                let ctx = lines[n.saturating_sub(2)..=n].join("\n");
                if literal_size(line) && !icon(&ctx) && !line.contains("Spinner") && !line.contains("sp.size(") {
                    loose.push(format!("{}:{}: {}", f.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(loose.is_empty(), "tamaños de letra sueltos (usa ui_kit::TEXT_*):\n{}", loose.join("\n"));
    }
}
