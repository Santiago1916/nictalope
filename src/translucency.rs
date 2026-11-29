//! Ventana translúcida: `[window] opacity` (0.3–1.0) y `blur`.
//!
//! Solo el fondo deja ver lo que hay detrás: el del terminal con la opacidad pedida y el de la
//! interfaz (sidebar, pestañas, barra de estado) un poco menos transparente para que se lea. El
//! texto, el cursor y las celdas con color de fondo propio quedan opacos.
//!
//! La ventana tiene que nacer transparente (OpenGL y el sistema lo fijan al crearla). En macOS nace
//! siempre así y con `opacity = 1.0` se pinta opaca (ver `ALWAYS_TRANSPARENT`), de modo que todo se
//! aplica en vivo. En Linux y Windows se decide al abrir nictalope: con `opacity = 1.0` y
//! `blur = false` la ventana es la opaca de siempre, y si después la config pide transparencia hay
//! que reiniciar. Una vez transparente, los valores se aplican en caliente al recargar la config.
//!
//! El desenfoque (`blur`) es un `NSVisualEffectView` detrás del contenido en macOS; en Linux y
//! Windows solo hay opacidad.

use eframe::egui::Color32;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::WindowConfig;

/// Opacidad mínima: por debajo el texto se pierde contra lo que haya detrás.
pub const MIN_OPACITY: f32 = 0.3;

/// En macOS la ventana nace siempre transparente (y se pinta opaca con `opacity = 1.0`), para que la
/// transparencia del panel de Ajustes cambie en vivo. Medido en release con un panel imprimiendo sin
/// parar y en reposo, 20 s cada uno: la CPU de nictalope y la de WindowServer no cambian (la
/// diferencia queda dentro del ruido). En Linux y Windows se mantiene el arranque opaco: ahí una
/// ventana transparente depende del compositor y del driver.
pub const ALWAYS_TRANSPARENT: bool = cfg!(target_os = "macos");

/// Si la ventana se creó transparente (se fija una vez, en `main`, antes de crearla).
static WINDOW_TRANSPARENT: AtomicBool = AtomicBool::new(false);

/// Opacidad pedida, acotada a 0.3–1.0 (un valor inválido cuenta como 1.0).
pub fn opacity(w: &WindowConfig) -> f32 {
    if w.opacity.is_finite() { w.opacity.clamp(MIN_OPACITY, 1.0) } else { 1.0 }
}

/// La config pide una ventana transparente.
pub fn wants_transparency(w: &WindowConfig) -> bool {
    opacity(w) < 1.0 || w.blur
}

/// Decide al arrancar si la ventana nace transparente; devuelve lo que se decidió.
pub fn init(w: &WindowConfig) -> bool {
    let t = wants_transparency(w) || ALWAYS_TRANSPARENT;
    WINDOW_TRANSPARENT.store(t, Ordering::Relaxed);
    t
}

pub fn window_transparent() -> bool {
    WINDOW_TRANSPARENT.load(Ordering::Relaxed)
}

/// Opacidad que de verdad se puede pintar: 1.0 si la ventana nació opaca (pintar translúcido sobre
/// una ventana opaca solo mezclaría el fondo del terminal con el de la interfaz).
pub fn effective(w: &WindowConfig, transparent_window: bool) -> f32 {
    if transparent_window { opacity(w) } else { 1.0 }
}

/// Opacidad de la interfaz: a medio camino entre la del terminal y 1.0.
pub fn chrome(opacity: f32) -> f32 {
    opacity + (1.0 - opacity) * 0.5
}

/// `c` con opacidad `alpha` (el mismo color si es 1.0).
pub fn tint(c: Color32, alpha: f32) -> Color32 {
    if alpha >= 1.0 {
        return c;
    }
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Fondo del terminal con la opacidad de la config.
pub fn terminal_fill(bg: Color32, w: &WindowConfig) -> Color32 {
    tint(bg, effective(w, window_transparent()))
}

/// Fondo de la interfaz (sidebar, pestañas, barra de estado) con la opacidad de la config.
pub fn chrome_fill(bg: Color32, w: &WindowConfig) -> Color32 {
    let o = effective(w, window_transparent());
    if o >= 1.0 { bg } else { tint(bg, chrome(o)) }
}

/// Color con el que se limpia la ventana en cada cuadro: transparente solo si la ventana lo es y la
/// config pide transparencia (con opacidad 1.0 se pinta opaca aunque la ventana sea transparente).
pub fn clear_color(ui_bg: Color32, w: &WindowConfig) -> [f32; 4] {
    if window_transparent() && wants_transparency(w) { [0.0; 4] } else { ui_bg.to_normalized_gamma_f32() }
}

/// Al recargar: la config nueva pide transparencia (y antes no), pero la ventana nació opaca.
pub fn needs_restart(old: &WindowConfig, new: &WindowConfig, transparent_window: bool) -> bool {
    !transparent_window && wants_transparency(new) && !wants_transparency(old)
}

/// Pone o quita el desenfoque detrás de la ventana. `dark` elige la variante oscura o clara del
/// material según el tema. Es barato llamarla en cada cuadro: solo actúa cuando algo cambió.
#[cfg(target_os = "macos")]
pub fn set_blur(win: &impl raw_window_handle::HasWindowHandle, on: bool, dark: bool) {
    mac::set_blur(win, on, dark);
}

#[cfg(not(target_os = "macos"))]
pub fn set_blur(_win: &impl raw_window_handle::HasWindowHandle, _on: bool, _dark: bool) {}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions,
        NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
        NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::RefCell;

    thread_local! {
        /// La vista de desenfoque puesta y si es la variante oscura.
        static BLUR: RefCell<Option<(Retained<NSVisualEffectView>, bool)>> = const { RefCell::new(None) };
    }

    fn set_appearance(view: &NSVisualEffectView, dark: bool) {
        let name = unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
        view.setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }

    pub fn set_blur(win: &impl HasWindowHandle, on: bool, dark: bool) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        BLUR.with_borrow_mut(|slot| match slot {
            None if !on => {}
            Some(_) if !on => {
                if let Some((v, _)) = slot.take() {
                    v.removeFromSuperview();
                }
            }
            Some((v, d)) => {
                if *d != dark {
                    set_appearance(v, dark);
                    *d = dark;
                }
            }
            None => {
                let Ok(handle) = win.window_handle() else { return };
                let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
                // SAFETY: winit da un puntero válido a su NSView mientras la ventana exista, y aquí
                // estamos en el hilo principal (MainThreadMarker).
                let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
                // Como hermana por debajo de la vista de winit (no como hija: una subvista se dibuja
                // encima de lo que pinta OpenGL en su vista madre y taparía todo).
                // SAFETY: la vista está en una ventana viva y se consulta desde el hilo principal.
                let Some(parent) = (unsafe { view.superview() }) else { return };
                let fx = NSVisualEffectView::initWithFrame(mtm.alloc(), view.frame());
                fx.setAutoresizingMask(
                    NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
                );
                fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                // HUD: el material que más color deja pasar (los de fondo de ventana tiñen casi todo).
                fx.setMaterial(NSVisualEffectMaterial::HUDWindow);
                // Activo siempre: si sigue al foco de la ventana, al perderlo se vuelve un gris opaco.
                fx.setState(NSVisualEffectState::Active);
                set_appearance(&fx, dark);
                parent.addSubview_positioned_relativeTo(&fx, NSWindowOrderingMode::Below, Some(view));
                *slot = Some((fx, dark));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(opacity: f32, blur: bool) -> WindowConfig {
        WindowConfig { opacity, blur, ..WindowConfig::default() }
    }

    #[test]
    fn opacity_is_clamped() {
        assert_eq!(opacity(&win(0.1, false)), MIN_OPACITY);
        assert_eq!(opacity(&win(1.7, false)), 1.0);
        assert_eq!(opacity(&win(f32::NAN, false)), 1.0);
        assert_eq!(opacity(&win(0.8, false)), 0.8);
    }

    #[test]
    fn defaults_keep_the_window_opaque() {
        let d = WindowConfig::default();
        assert!(!wants_transparency(&d));
        assert_eq!(effective(&d, false), 1.0);
        let bg = Color32::from_rgb(10, 10, 10);
        assert_eq!(tint(bg, effective(&d, true)), bg);
    }

    #[test]
    fn blur_alone_asks_for_a_transparent_window() {
        assert!(wants_transparency(&win(1.0, true)));
        assert!(wants_transparency(&win(0.9, false)));
    }

    #[test]
    fn opaque_window_never_paints_translucent() {
        assert_eq!(effective(&win(0.5, false), false), 1.0);
        assert_eq!(effective(&win(0.5, false), true), 0.5);
    }

    #[test]
    fn chrome_is_less_transparent_than_the_terminal() {
        for o in [0.3, 0.5, 0.8, 1.0] {
            let c = chrome(o);
            assert!(c >= o && c <= 1.0);
        }
        assert_eq!(chrome(1.0), 1.0);
        assert!((chrome(0.8) - 0.9).abs() < 1e-6);
    }

    #[test]
    fn tint_keeps_the_color_and_lowers_alpha() {
        let c = tint(Color32::from_rgb(200, 100, 50), 0.5);
        assert_eq!(c.a(), 128);
        let back = c.to_srgba_unmultiplied();
        assert!((back[0] as i32 - 200).abs() <= 2 && (back[1] as i32 - 100).abs() <= 2);
    }

    #[test]
    fn restart_only_when_turning_transparency_on() {
        let opaque = win(1.0, false);
        let glass = win(0.8, false);
        assert!(needs_restart(&opaque, &glass, false));
        assert!(!needs_restart(&opaque, &glass, true));
        assert!(!needs_restart(&glass, &win(0.7, true), false));
        assert!(!needs_restart(&glass, &opaque, false));
    }
}
