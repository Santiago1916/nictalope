//! Confirmación al cerrar la ventana principal (conservar o descartar datos de la sesión).
//! Si la app se cierra inesperadamente (crash/kill), `state.json` queda con `clean_exit = false`
//! y al reabrir se recupera automáticamente lo último guardado.

use eframe::egui::{self, Align, Id, Key, Layout, ViewportCommand};

use crate::config::CloseAction;
use crate::i18n::{t, tf};

use super::App;
use super::helpers::leaves;

/// Decisión tomada para el cierre de la ventana principal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExitDecision {
    /// Guardar pestañas/sesiones en `state.json` y mantener paneles en el daemon.
    Keep,
    /// Limpiar pestañas/sesiones en `state.json` y matar paneles en el daemon.
    Discard,
}

#[derive(Default)]
pub(super) struct CloseSide {
    /// El modal de confirmación al cerrar está visible.
    pub(super) prompt_open: bool,
    /// Decisión final confirmada (o decidida automáticamente por config/reinicio).
    pub(super) decision: Option<ExitDecision>,
}

/// Resultado puro de interceptar `close_requested()` en la ventana principal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseIntercept {
    /// Cancelar el cierre por ahora y mostrar el modal de confirmación.
    Prompt,
    /// Permitir el cierre con esta decisión final.
    Allow(ExitDecision),
}

pub(super) fn intercept_close(
    action: CloseAction,
    has_tabs: bool,
    already_decided: Option<ExitDecision>,
    bypass_prompt: bool,
) -> CloseIntercept {
    if let Some(d) = already_decided {
        return CloseIntercept::Allow(d);
    }
    if bypass_prompt {
        return CloseIntercept::Allow(ExitDecision::Keep);
    }
    if !has_tabs {
        return CloseIntercept::Allow(ExitDecision::Discard);
    }
    match action {
        CloseAction::Ask => CloseIntercept::Prompt,
        CloseAction::Keep => CloseIntercept::Allow(ExitDecision::Keep),
        CloseAction::Discard => CloseIntercept::Allow(ExitDecision::Discard),
    }
}

impl App {
    /// Permite cerrar guardando la sesión sin abrir el diálogo (p. ej. al reiniciar por actualización).
    pub(super) fn close_force_keep(&mut self) {
        self.close.prompt_open = false;
        self.close.decision = Some(ExitDecision::Keep);
    }

    /// ¿El diálogo de cierre está abierto y debe capturar el teclado?
    pub(super) fn close_owns_keyboard(&self) -> bool {
        self.close.prompt_open
    }

    /// Decide en `on_exit` si se conserva la sesión guardada y los paneles del daemon.
    pub(super) fn close_keep_on_exit(&self) -> bool {
        match self.close.decision {
            Some(ExitDecision::Keep) => true,
            Some(ExitDecision::Discard) => false,
            // Cierre externo sin pasar por el cuadro (p. ej. SIGTERM / cierre del SO).
            None => self.cfg.terminal.close_action() != CloseAction::Discard && self.cfg.terminal.restore_sessions,
        }
    }

    /// Intercepta `close_requested()` en la ventana principal para preguntar si conservar datos.
    pub(super) fn close_handle_request(&mut self, ui: &egui::Ui) {
        if !ui.input(|i| i.viewport().close_requested()) {
            return;
        }
        let bypass = super::has_demo_env()
            || std::env::var_os("NICTALOPE_SCREENSHOT").is_some()
            || std::env::var_os("NICTALOPE_DEMO_PLUGIN_SHOT").is_some();
        match intercept_close(self.cfg.terminal.close_action(), !self.tabs.is_empty(), self.close.decision, bypass) {
            CloseIntercept::Prompt => {
                ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
                self.close.prompt_open = true;
            }
            CloseIntercept::Allow(decision) => {
                self.close.decision = Some(decision);
                self.close.prompt_open = false;
            }
        }
    }

    /// Modal de confirmación al cerrar la ventana: conservar datos, descartar o cancelar.
    pub(super) fn close_confirm_modal(&mut self, ui: &mut egui::Ui) {
        if !self.close.prompt_open {
            return;
        }
        let tabs = self.tabs.len();
        let panes: usize = self.tabs.iter().map(|t| leaves(&t.root).len()).sum();
        let body_key = if self.cfg.daemon.active() { "close.body_daemon" } else { "close.body" };
        let body = tf(body_key, &[("tabs", &tabs.to_string()), ("panes", &panes.to_string())]);
        let title = t("close.title").to_string();

        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        let kit = self.kit();
        let resp = kit.modal(ui.ctx(), Id::unique("close-confirm-dialog"), false, 450.0, &title, &body, |ui| {
            ui.add_space(12.0);
            let mut pick: Option<Option<ExitDecision>> = None;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ui.add(kit.primary_button(t("close.keep"))).clicked() || enter {
                    pick = Some(Some(ExitDecision::Keep));
                }
                if ui.add(kit.danger_button(t("close.discard"))).clicked() {
                    pick = Some(Some(ExitDecision::Discard));
                }
                if ui.add(kit.button(t("common.cancel"))).clicked() {
                    pick = Some(None);
                }
            });
            pick
        });

        let mut choice = resp.inner;
        if resp.should_close() && choice.is_none() {
            choice = Some(None);
        }
        match choice {
            Some(Some(decision)) => {
                self.close.decision = Some(decision);
                self.close.prompt_open = false;
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            Some(None) => {
                self.close.prompt_open = false;
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CloseIntercept, ExitDecision, intercept_close};
    use crate::config::CloseAction;

    #[test]
    fn ask_with_tabs_prompts_user() {
        assert_eq!(intercept_close(CloseAction::Ask, true, None, false), CloseIntercept::Prompt);
    }

    #[test]
    fn ask_without_tabs_allows_discard_without_prompt() {
        assert_eq!(intercept_close(CloseAction::Ask, false, None, false), CloseIntercept::Allow(ExitDecision::Discard));
    }

    #[test]
    fn keep_and_discard_policies_skip_prompt() {
        assert_eq!(intercept_close(CloseAction::Keep, true, None, false), CloseIntercept::Allow(ExitDecision::Keep));
        assert_eq!(intercept_close(CloseAction::Discard, true, None, false), CloseIntercept::Allow(ExitDecision::Discard));
    }

    #[test]
    fn already_decided_always_allows_closing() {
        assert_eq!(
            intercept_close(CloseAction::Ask, true, Some(ExitDecision::Keep), false),
            CloseIntercept::Allow(ExitDecision::Keep)
        );
        assert_eq!(
            intercept_close(CloseAction::Ask, true, Some(ExitDecision::Discard), false),
            CloseIntercept::Allow(ExitDecision::Discard)
        );
    }

    #[test]
    fn demo_or_screenshot_bypass_never_blocks_close() {
        assert_eq!(intercept_close(CloseAction::Ask, true, None, true), CloseIntercept::Allow(ExitDecision::Keep));
    }
}
