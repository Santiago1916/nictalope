//! Accesibilidad: el texto de cada panel y los nombres de los controles en el árbol de AccessKit.
//!
//! egui arma el árbol solo cuando un lector de pantalla lo pide (o con `[ui] accessibility = "on"`);
//! mientras tanto, acá no se hace nada. Con el árbol activo, cada panel visible publica un nodo de
//! terminal (solo lectura) con su título como nombre, las líneas visibles como valor y una línea
//! por tramo de texto, con el cursor como selección. La foto del panel se rehace solo si cambió.

use super::*;
use crate::a11y::{self, MAX_RUN, Mode, Screen};
use egui::accesskit::{self, Role};

/// Registro de lo que hace la accesibilidad (`NICTALOPE_A11Y_LOG=1`), para comprobar su costo.
fn log_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("NICTALOPE_A11Y_LOG").is_some())
}

/// ¿egui está armando el árbol de accesibilidad en este cuadro?
pub(super) fn a11y_active(ctx: &egui::Context) -> bool {
    ctx.accesskit_node_builder(egui::accesskit_root_id(), |_| ()).is_some()
}

/// Ponerle nombre (y rol) a un control que egui no sabe nombrar: un botón de solo ícono, una
/// pestaña o una tarjeta dibujadas a mano. Con el árbol apagado no se arma ni el nombre.
pub(super) fn name_node(ctx: &egui::Context, id: Id, role: Option<Role>, label: impl FnOnce() -> String, selected: Option<bool>) {
    ctx.accesskit_node_builder(id, |n| {
        if let Some(role) = role {
            n.set_role(role);
        }
        n.set_label(label());
        if let Some(sel) = selected {
            n.set_selected(sel);
        }
    });
}

fn bounds(r: Rect) -> accesskit::Rect {
    accesskit::Rect { x0: r.min.x.into(), y0: r.min.y.into(), x1: r.max.x.into(), y1: r.max.y.into() }
}

impl App {
    /// Antes de que egui empiece el cuadro (desde `raw_input_hook`): aplica `[ui] accessibility`.
    /// Tiene que ser antes, porque egui decide al empezar el cuadro si arma el árbol.
    pub(super) fn a11y_mode(&self, ctx: &egui::Context) {
        match Mode::parse(&self.cfg.ui.accessibility) {
            Mode::Off => ctx.disable_accesskit(),
            Mode::On => ctx.enable_accesskit(),
            Mode::Auto => {}
        }
    }

    /// Al empezar cada cuadro: avisa (con el registro) si el árbol se activó o se apagó.
    pub(super) fn a11y_frame(&mut self, ctx: &egui::Context) {
        let active = a11y_active(ctx);
        if active != self.a11y.was_active {
            self.a11y.was_active = active;
            if log_enabled() {
                eprintln!("a11y: árbol {}", if active { "activado" } else { "apagado" });
            }
        }
        if !active {
            return;
        }
        let panes = &self.panes;
        self.a11y.retain(|id| panes.contains_key(id));
    }

    /// Publica el texto visible de los paneles `(id, rect, inner)`. `focused` es el panel que tiene
    /// el teclado: su nodo toma el id del foco de la terminal, así el lector lo sigue.
    pub(super) fn a11y_panes(&mut self, ui: &mut egui::Ui, panes: &[(PaneId, Rect, Rect)], focused: Option<PaneId>) {
        if !a11y_active(ui.ctx()) {
            return;
        }
        let cell = self.cell;
        for &(id, rect, inner) in panes {
            let title = self.display_name(id);
            let Some(p) = self.panes.get(&id) else { continue };
            let mask = self.cfg.secrets.mask;
            let key = a11y::key(p.changes, &p.term.lock(), mask && self.guard.screen.revealed().is_none());
            let before = self.a11y.rebuilds;
            let guard = &mut self.guard.screen;
            let (screen, stale) = self.a11y.get(id, key, Instant::now(), || {
                let term = p.term.lock();
                a11y::snapshot(&term, &guard.hidden_cells(&term, mask))
            });
            if stale {
                ui.ctx().request_repaint_after(a11y::MIN_REBUILD);
            }
            if log_enabled() && self.a11y.rebuilds != before {
                eprintln!("a11y: panel {id} rehecho ({} líneas, {} reconstrucciones)", screen.rows.len(), self.a11y.rebuilds);
            }
            // El área del panel (la que recibe los clics) lleva su nombre y contiene al texto.
            let area = Id::unique(("pane", id));
            name_node(ui.ctx(), area, Some(Role::Group), || title.clone(), None);
            let builder = egui::UiBuilder::new()
                .max_rect(rect)
                .accessibility_parent(area)
                .accessibility_role(Role::Terminal)
                .accessibility_label(title);
            let builder = if focused == Some(id) {
                builder.scope_id(Id::unique(TERM_ID)).sense(Sense::focusable_noninteractive())
            } else {
                builder.id_salt(("a11y-pane", id))
            };
            ui.scope_builder(builder, |ui| publish(ui, &screen, rect, inner, cell));
        }
    }
}

/// El nodo de terminal del `ui` actual con su valor, y un tramo de texto por línea (o por pedazo
/// de `MAX_RUN` caracteres), con el cursor como selección vacía.
fn publish(ui: &mut egui::Ui, screen: &Screen, rect: Rect, inner: Rect, cell: Vec2) {
    ui.expand_to_include_rect(rect);
    let ctx = ui.ctx().clone();
    let last = screen.rows.len().saturating_sub(1);
    let mut caret = None;
    for (r, row) in screen.rows.iter().enumerate() {
        let chunks = row.chunks();
        let mut ids = Vec::with_capacity(chunks.len());
        for (k, chars) in chunks.iter().enumerate() {
            let x0 = row.cols.get(chars.start).map_or(0.0, |&c| c as f32 * cell.x);
            let x1 = chars
                .end
                .checked_sub(1)
                .and_then(|i| Some((row.cols.get(i)?, row.widths.get(i)?)))
                .map_or(x0, |(&c, &w)| (c as f32 + w as f32) * cell.x);
            let y = inner.top() + r as f32 * cell.y;
            let run_rect = Rect::from_min_max(egui::pos2(inner.left() + x0, y), egui::pos2(inner.left() + x1, y + cell.y));
            let run_id = ui
                .scope_builder(
                    egui::UiBuilder::new().id_salt(("run", r, k)).max_rect(run_rect).accessibility_role(Role::TextRun),
                    |ui| ui.unique_id(),
                )
                .inner;
            let bytes = row.byte_range(chars);
            let mut value = row.text[bytes].to_string();
            let mut lens = row.lens[chars.clone()].to_vec();
            let mut positions: Vec<f32> = row.cols[chars.clone()].iter().map(|&c| c as f32 * cell.x - x0).collect();
            let mut widths: Vec<f32> = row.widths[chars.clone()].iter().map(|&w| w as f32 * cell.x).collect();
            // Cada línea termina en un salto, como en un área de texto (la última no).
            if k + 1 == chunks.len() && r < last && lens.len() < MAX_RUN {
                value.push('\n');
                lens.push(1);
                positions.push(x1 - x0);
                widths.push(0.0);
            }
            let words = a11y::word_starts(&value);
            ctx.accesskit_node_builder(run_id, |n| {
                n.set_role(Role::TextRun);
                n.set_text_direction(accesskit::TextDirection::LeftToRight);
                n.set_bounds(bounds(run_rect));
                n.set_value(value);
                n.set_character_lengths(lens);
                n.set_character_positions(positions);
                n.set_character_widths(widths);
                n.set_word_starts(words);
            });
            if let Some((cr, cc)) = screen.cursor
                && cr == r
                && (chars.contains(&cc) || (k + 1 == chunks.len() && cc >= chars.end))
            {
                caret = Some(accesskit::TextPosition { node: run_id.accesskit_id(), character_index: cc - chars.start });
            }
            ids.push(run_id);
        }
        // Las líneas partidas en pedazos se encadenan para que el lector las lea como una.
        for (k, id) in ids.iter().enumerate() {
            let prev = k.checked_sub(1).and_then(|i| ids.get(i)).copied();
            let next = ids.get(k + 1).copied();
            if prev.is_some() || next.is_some() {
                ctx.accesskit_node_builder(*id, |n| {
                    if let Some(p) = prev {
                        n.set_previous_on_line(p.accesskit_id());
                    }
                    if let Some(x) = next {
                        n.set_next_on_line(x.accesskit_id());
                    }
                });
            }
        }
    }
    let text = screen.text().to_string();
    ctx.accesskit_node_builder(ui.unique_id(), |n| {
        n.set_read_only();
        n.set_bounds(bounds(rect));
        n.set_value(text);
        if let Some(pos) = caret {
            n.set_text_selection(accesskit::TextSelection { anchor: pos, focus: pos });
        }
    });
}
