//! Confirmación al cerrar la ventana principal (conservar o descartar datos de la sesión).
//! Si la app se cierra inesperadamente (crash/kill), `state.json` queda con `clean_exit = false`
//! y al reabrir se recupera automáticamente lo último guardado.

use eframe::egui::{self, Align, Id, Key, Layout, ViewportCommand};

use crate::config::{CloseAction, Config};
use crate::i18n::{t, tf};

use super::feature::{Feature, Keys, Services};

/// Decisión tomada para el cierre de la ventana principal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExitDecision {
    /// Guardar pestañas/sesiones en `state.json` y mantener paneles en el daemon.
    Keep,
    /// Limpiar pestañas/sesiones en `state.json` y matar paneles en el daemon.
    Discard,
}

#[derive(Default)]
pub(super) struct Close {
    /// El modal de confirmación al cerrar está visible.
    prompt_open: bool,
    /// Decisión final confirmada (o decidida automáticamente por config/reinicio).
    decision: Option<ExitDecision>,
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

impl Feature for Close {
    fn overlay(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        self.handle_request(ui, cx);
        self.confirm_modal(ui, cx);
    }

    /// Con el diálogo de cierre abierto no corre ningún atajo ni llega nada al terminal.
    fn keys(&self) -> Keys {
        if self.prompt_open { Keys::Block } else { Keys::Pass }
    }
}

impl Close {
    /// Permite cerrar guardando la sesión sin abrir el diálogo (p. ej. al reiniciar por actualización).
    pub(super) fn force_keep(&mut self) {
        self.prompt_open = false;
        self.decision = Some(ExitDecision::Keep);
    }

    /// Decide en `on_exit` si se conserva la sesión guardada y los paneles del daemon.
    pub(super) fn keep_on_exit(&self, cfg: &Config) -> bool {
        match self.decision {
            Some(ExitDecision::Keep) => true,
            Some(ExitDecision::Discard) => false,
            // Cierre externo sin pasar por el cuadro (p. ej. SIGTERM / cierre del SO).
            None => cfg.terminal.close_action() != CloseAction::Discard && cfg.terminal.restore_sessions,
        }
    }

    /// Intercepta `close_requested()` en la ventana principal para preguntar si conservar datos.
    fn handle_request(&mut self, ui: &egui::Ui, cx: &Services) {
        if !ui.input(|i| i.viewport().close_requested()) {
            return;
        }
        let bypass = super::has_demo_env()
            || std::env::var_os("NICTALOPE_SCREENSHOT").is_some()
            || std::env::var_os("NICTALOPE_DEMO_PLUGIN_SHOT").is_some();
        match intercept_close(cx.cfg.terminal.close_action(), cx.panes.tab_count() > 0, self.decision, bypass) {
            CloseIntercept::Prompt => {
                ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
                self.prompt_open = true;
            }
            CloseIntercept::Allow(decision) => {
                self.decision = Some(decision);
                self.prompt_open = false;
            }
        }
    }

    /// Modal de confirmación al cerrar la ventana: conservar datos, descartar o cancelar.
    fn confirm_modal(&mut self, ui: &mut egui::Ui, cx: &Services) {
        if !self.prompt_open {
            return;
        }
        let tabs = cx.panes.tab_count();
        let panes = cx.panes.ordered().len();
        let body_key = if cx.cfg.daemon.active() { "close.body_daemon" } else { "close.body" };
        let body = tf(body_key, &[("tabs", &tabs.to_string()), ("panes", &panes.to_string())]);
        let title = t("close.title").to_string();

        let enter = ui.input(|i| i.key_pressed(Key::Enter));
        let kit = cx.kit();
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
                self.decision = Some(decision);
                self.prompt_open = false;
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            Some(None) => {
                self.prompt_open = false;
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Close, CloseIntercept, ExitDecision, intercept_close};
    use crate::app::feature::{Feature, Keys};
    use crate::config::{CloseAction, Config};

    #[test]
    fn the_open_dialog_blocks_every_key() {
        let mut close = Close::default();
        assert_eq!(close.keys(), Keys::Pass);
        close.prompt_open = true;
        assert_eq!(close.keys(), Keys::Block);
        close.force_keep();
        assert_eq!(close.keys(), Keys::Pass);
        assert!(close.keep_on_exit(&Config::default()));
    }

    #[test]
    fn a_discard_decision_wins_over_the_config() {
        let close = Close { prompt_open: false, decision: Some(ExitDecision::Discard) };
        assert!(!close.keep_on_exit(&Config::default()));
    }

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
