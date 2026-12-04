//! El enganche del kit de interfaz (`crate::ui_kit`) con el tema de la app.

use super::*;
use crate::ui_kit::{Kit, Palette};

impl App {
    /// Los colores y el radio del tema para los componentes del kit. Es `Copy`: se toma al
    /// empezar a dibujar una vista y se usa sin pedir prestado `self`.
    pub(super) fn kit(&self) -> Kit {
        kit_for(&self.ui, &self.theme, &self.cfg)
    }
}

/// The kit for these colors, theme and corner radius (also what `feature::Services::kit` gives).
pub(super) fn kit_for(u: &Ui, theme: &Theme, cfg: &Config) -> Kit {
    Kit::new(Palette {
        bg: u.bg,
        surface: u.surface,
        text: u.text,
        muted: u.muted,
        accent: u.accent,
        ansi: &theme.ansi,
        radius: cfg.ui.corner_radius,
    })
}
