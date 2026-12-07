//! Marcas del shell (OSC 133) en la interfaz: saltar entre prompts, copiar la salida de un
//! comando y avisar cuando termina uno largo. La lógica está en shell_marks.rs.

use super::*;
use crate::notice::Kind as Notice;
use crate::shell_marks::{self, Finished};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};

/// Cuánto se ilumina el prompt al que se saltó.
const FLASH: Duration = Duration::from_millis(700);

#[derive(Default)]
pub(super) struct ShellUi {
    /// Prompt al que se acaba de saltar (panel, línea, cuándo).
    flash: Option<(PaneId, i32, Instant)>,
    /// Línea bajo el clic derecho (para «copiar la salida de este comando»).
    pub(super) menu_at: Option<(PaneId, i32)>,
    /// Demo: menú abierto a mano en esta celda (col, fila de la pantalla).
    demo_menu: Option<(PaneId, f32, f32)>,
}

/// Segundos como «42 s», «3 min 5 s» o «1 h 2 min».
pub(super) fn fmt_secs(secs: f64) -> String {
    let s = secs.round() as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

impl App {
    /// ⌘↑ / ⌘↓: lleva la vista al prompt anterior o al siguiente del panel enfocado.
    pub(super) fn jump_prompt(&mut self, up: bool) {
        let Some(id) = self.focused_id() else { return };
        let Some(p) = self.panes.get(&id) else { return };
        let mut term = p.term.lock();
        let blocks = shell_marks::blocks(&*term);
        if blocks.is_empty() {
            drop(term);
            self.toast(t("marks.none"));
            return;
        }
        let offset = term.grid().display_offset() as i32;
        match shell_marks::jump_target(&blocks, -offset, up) {
            Some(line) => {
                // La línea queda arriba de la vista (o lo más arriba que se pueda).
                let history = term.grid().history_size() as i32;
                let want = (-line).clamp(0, history);
                term.scroll_display(Scroll::Delta(want - offset));
                self.shell_ui.flash = Some((id, line, Instant::now()));
            }
            None if !up => term.scroll_display(Scroll::Bottom),
            None => {}
        }
    }

    /// ⌘⇧G: copia la salida del último comando que terminó.
    pub(super) fn copy_last_output(&mut self) {
        let Some(id) = self.focused_id() else { return };
        let Some(p) = self.panes.get(&id) else { return };
        let term = p.term.lock();
        let blocks = shell_marks::blocks(&*term);
        // El último prompt es el actual (o el del comando que sigue corriendo): la salida que
        // vale es la del anterior.
        let text = blocks
            .len()
            .checked_sub(2)
            .and_then(|i| shell_marks::output_range(&blocks, i, i32::MAX))
            .map(|r| shell_marks::text(&*term, r));
        drop(term);
        self.copy_output(text, blocks.is_empty());
    }

    /// Copia la salida del comando que abarca la línea `line` del panel `id`.
    fn copy_output_at(&mut self, id: PaneId, line: i32) {
        let Some(p) = self.panes.get(&id) else { return };
        let term = p.term.lock();
        let blocks = shell_marks::blocks(&*term);
        let cursor = term.grid().cursor.point.line.0;
        let text = shell_marks::block_at(&blocks, line)
            .and_then(|i| shell_marks::output_range(&blocks, i, cursor))
            .map(|r| shell_marks::text(&*term, r));
        drop(term);
        self.copy_output(text, blocks.is_empty());
    }

    fn copy_output(&mut self, text: Option<String>, no_marks: bool) {
        match text.filter(|s| !s.is_empty()) {
            Some(s) => {
                let n = s.lines().count();
                // Demo: NICTALOPE_DEMO_CLIPBOARD=<archivo> guarda ahí lo copiado (no toca el portapapeles).
                match std::env::var_os("NICTALOPE_DEMO_CLIPBOARD") {
                    Some(path) => drop(std::fs::write(path, &s)),
                    // Con un secreto adentro, la guardia pregunta antes de copiar.
                    None => {
                        if !self.copy_guarded(s) {
                            return;
                        }
                    }
                }
                self.toast(tf("marks.copied", &[("n", &n.to_string())]));
            }
            None if no_marks => self.toast(t("marks.none")),
            None => self.toast(t("marks.empty")),
        }
    }

    /// Lo que se agrega a las marcas de un panel al pintarlo: el prompt al que se saltó, un momento.
    pub(super) fn shell_flash_mark(&self, id: PaneId, cols: usize) -> Option<Mark> {
        let (fid, line, at) = self.shell_ui.flash?;
        if fid != id || at.elapsed() > FLASH {
            return None;
        }
        self.ctx.request_repaint_after(Duration::from_millis(30));
        let k = 1.0 - at.elapsed().as_secs_f32() / FLASH.as_secs_f32();
        let range = Point::new(Line(line), Column(0))..=Point::new(Line(line), Column(cols.saturating_sub(1)));
        Some(Mark { range, bg: Some(self.ui.accent.gamma_multiply(0.35 * k)), fg: None, underline: false })
    }

    /// Los menús del clic derecho de los paneles a la vista (`menus`: los que no tienen el ratón tomado).
    pub(super) fn term_menus(&mut self, menus: Vec<(PaneId, egui::Response)>, pad: f32) {
        for (id, resp) in menus {
            match self.shell_ui.demo_menu.filter(|(d, _, _)| *d == id) {
                Some((_, col, row)) => {
                    let inner = resp.rect.shrink(pad);
                    let pos = inner.min + vec2((col + 0.5) * self.cell.x, (row + 0.5) * self.cell.y);
                    egui::Popup::context_menu(&resp)
                        .at_position(pos)
                        .open_memory(Some(egui::SetOpenCommand::Bool(true)))
                        .show(|ui| self.term_menu(ui, id));
                }
                None => {
                    resp.context_menu(|ui| self.term_menu(ui, id));
                }
            }
        }
    }

    /// NICTALOPE_DEMO_ACTION="menu:col:fila": el menú del clic derecho en esa celda (los eventos de
    /// ratón inyectados no llegan al estado del puntero de egui, así que se abre a mano).
    pub(super) fn demo_term_menu(&mut self, spec: &str) {
        let mut it = spec.split(':').filter_map(|n| n.parse::<f32>().ok());
        let (Some(col), Some(row), Some(id)) = (it.next(), it.next(), self.focused_id()) else { return };
        let Some(p) = self.panes.get(&id) else { return };
        let line = row as i32 - p.display_offset();
        self.shell_ui.menu_at = Some((id, line));
        self.shell_ui.demo_menu = Some((id, col, row));
        // "menu:col:fila:copy": además elige «Copiar la salida de este comando».
        if spec.ends_with(":copy") {
            self.copy_output_at(id, line);
        }
    }

    /// Menú contextual del panel (clic derecho cuando el programa no pidió el ratón).
    pub(super) fn term_menu(&mut self, ui: &mut egui::Ui, id: PaneId) {
        let has_marks = self.panes.get(&id).is_some_and(|p| p.marks.seen());
        let has_sel = self.panes.get(&id).is_some_and(|p| p.selection_text().is_some());
        if has_sel && ui.button(t("marks.copy_selection")).clicked() {
            if let Some(s) = self.panes.get(&id).and_then(|p| p.selection_text()) {
                self.copy_guarded(s);
            }
            ui.close();
        }
        let at = self.shell_ui.menu_at.filter(|(mid, _)| *mid == id).map(|(_, l)| l);
        if ui.add_enabled(has_marks && at.is_some(), egui::Button::new(t("marks.copy_this"))).clicked() {
            if let Some(line) = at {
                self.copy_output_at(id, line);
            }
            ui.close();
        }
        if ui.add_enabled(has_marks, egui::Button::new(t("marks.copy_last"))).clicked() {
            self.focus_pane(id);
            self.copy_last_output();
            ui.close();
        }
        if !has_marks {
            ui.label(RichText::new(t("marks.hint")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
        }
        if let Some(b) = self.budget_menu(ui, id) {
            self.budget_apply(b);
        }
    }

    /// Cada cuadro: avisa de los comandos largos que terminaron.
    pub(super) fn shell_marks_tick(&mut self, window_focused: bool) {
        let min = self.cfg.shell.notify_after_secs;
        let visible = self.tabs.get(self.active).map(|t| leaves(&t.root)).unwrap_or_default();
        let mut done: Vec<(PaneId, Finished)> = Vec::new();
        for (id, p) in &self.panes {
            done.extend(p.marks.take_finished().into_iter().map(|f| (*id, f)));
        }
        for (id, f) in &done {
            self.pet_note_failed(*id, f);
        }
        if min == 0 {
            return;
        }
        for (id, f) in done.into_iter().filter(|(_, f)| f.secs >= min as f64) {
            // El comando puede traer un secreto (`export TOKEN=…`): sale tapado al aviso, al push y al toast.
            let cmd = crate::secrets_guard::redact(&f.cmd.clone().unwrap_or_else(|| self.display_name(id)));
            let code = f.exit.map(|c| c.to_string()).unwrap_or_else(|| "?".into());
            let key = if f.exit == Some(0) { "marks.done_ok" } else { "marks.done_fail" };
            let msg = tf(key, &[("cmd", &truncate(&cmd, 60)), ("t", &fmt_secs(f.secs)), ("code", &code)]);
            if !window_focused {
                let kind = if f.exit == Some(0) { Notice::Done } else { Notice::Error };
                platform::notify(kind, Some(id), "nictalope", &msg);
                if self.cfg.integrations.push.enabled {
                    platform::push(&self.cfg.integrations.push.url, "nictalope", &msg);
                }
            } else if !visible.contains(&id) {
                self.toast(msg);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_read_naturally() {
        assert_eq!(fmt_secs(42.4), "42 s");
        assert_eq!(fmt_secs(185.0), "3 min 5 s");
        assert_eq!(fmt_secs(3720.0), "1 h 2 min");
    }
}
