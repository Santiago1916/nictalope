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
//! El desenfoque (`blur`) es un `NSVisualEffectView` detrás del contenido en macOS y, en Windows 11
//! (build 22621 o más nueva), el fondo del sistema que pinta DWM (`DWMWA_SYSTEMBACKDROP_TYPE`):
//! Acrylic por defecto o Mica con `[window] backdrop`. En Windows 10, en builds anteriores y en Linux
//! solo hay opacidad, sin error.

use eframe::egui::Color32;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::WindowConfig;

/// Opacidad mínima: por debajo el texto se pierde contra lo que haya detrás.
pub const MIN_OPACITY: f32 = 0.3;

/// En macOS la ventana nace siempre transparente (y se pinta opaca con `opacity = 1.0`), para que la
/// transparencia del panel de Ajustes cambie en vivo. Medido en release con un panel imprimiendo sin
/// parar y en reposo, 20 s cada uno: la CPU de nictalope y la de WindowServer no cambian (la
/// diferencia queda dentro del ruido). En Linux y Windows se mantiene el arranque opaco: ahí una
/// ventana transparente depende del compositor y del driver. En Windows, además, winit la hace
/// transparente con `DwmEnableBlurBehindWindow` y glutin tiene que encontrar un formato OpenGL con
/// alfa, y eso no está medido en equipos reales: si se forzara siempre, cualquier problema del driver
/// (ventana negra, parpadeo al redimensionar) le llegaría a todos los usuarios, no solo a quien pidió
/// transparencia. Por eso en Windows activar `blur` u `opacity < 1` la primera vez sigue pidiendo
/// reiniciar; después el fondo (Acrylic o Mica) y la opacidad cambian en vivo.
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

/// Fondo del sistema en Windows 11 (`[window] backdrop`). En macOS no cuenta: el material es siempre
/// el mismo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// `DWMSBT_TRANSIENTWINDOW`: el más translúcido, deja ver (desenfocado) lo que hay detrás.
    Acrylic,
    /// `DWMSBT_MAINWINDOW`: tiñe con el fondo de escritorio; no deja ver las ventanas de atrás.
    Mica,
    /// Sin fondo del sistema aunque `blur = true` (solo opacidad).
    None,
}

impl Backdrop {
    /// Los que se eligen en Ajustes (`none` es lo mismo que apagar el desenfoque).
    pub const PICKABLE: [Backdrop; 2] = [Backdrop::Acrylic, Backdrop::Mica];

    /// Lo que dice la config; un valor desconocido cuenta como Acrylic (el de fábrica).
    pub fn parse(s: &str) -> Self {
        // Sin reservar memoria: se lee en cada cuadro.
        let s = s.trim();
        if s.eq_ignore_ascii_case("mica") {
            Self::Mica
        } else if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("off") {
            Self::None
        } else {
            Self::Acrylic
        }
    }

    /// Cómo se escribe en `[window] backdrop`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acrylic => "acrylic",
            Self::Mica => "mica",
            Self::None => "none",
        }
    }
}

/// Primera build de Windows 11 (22H2) con `DWMWA_SYSTEMBACKDROP_TYPE`.
pub const BACKDROP_MIN_BUILD: u32 = 22621;

/// Esta build de Windows (`None` fuera de Windows) tiene fondo del sistema.
pub fn backdrop_supported(build: Option<u32>) -> bool {
    build.is_some_and(|b| b >= BACKDROP_MIN_BUILD)
}

/// La lógica de DWM sin llamar a DWM: se compila (y se prueba) en todos los sistemas, pero solo la usa
/// Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub mod dwm {
    use super::{Backdrop, backdrop_supported};

    /// Valores de `DWM_SYSTEMBACKDROP_TYPE` (los de `windows-sys`; en Windows se comprueba al compilar).
    pub const DWMSBT_NONE: i32 = 1;
    pub const DWMSBT_MAINWINDOW: i32 = 2;
    pub const DWMSBT_TRANSIENTWINDOW: i32 = 3;

    /// El valor de `DWMWA_SYSTEMBACKDROP_TYPE` que pide la config, o `None` si esta build no lo tiene (no
    /// se llama a DWM: Windows 10 queda solo con opacidad, sin error).
    pub fn backdrop_value(blur: bool, kind: Backdrop, build: Option<u32>) -> Option<i32> {
        if !backdrop_supported(build) {
            return None;
        }
        Some(match (blur, kind) {
            (false, _) | (true, Backdrop::None) => DWMSBT_NONE,
            (true, Backdrop::Acrylic) => DWMSBT_TRANSIENTWINDOW,
            (true, Backdrop::Mica) => DWMSBT_MAINWINDOW,
        })
    }

    /// Hay que volver a llamar a DWM: `cur` es lo aplicado (fondo y si es oscuro) y `want` lo pedido.
    /// Sin fondo, la variante clara u oscura no importa.
    pub fn changed(cur: (i32, bool), want: (i32, bool)) -> bool {
        if want.0 == DWMSBT_NONE { cur.0 != DWMSBT_NONE } else { cur != want }
    }
}

/// Build de Windows (p. ej. 22631), o `None` en macOS y Linux.
pub fn windows_build() -> Option<u32> {
    #[cfg(windows)]
    {
        win::build()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// El desenfoque se puede usar aquí: macOS siempre, Windows 11 desde la build 22621, Linux nunca.
pub fn blur_available() -> bool {
    cfg!(target_os = "macos") || backdrop_supported(windows_build())
}

/// Este sistema deja elegir el fondo (Acrylic o Mica): solo Windows 11.
pub fn backdrop_selectable() -> bool {
    cfg!(windows) && blur_available()
}

/// Pone o quita el desenfoque detrás de la ventana. `dark` elige la variante oscura o clara del
/// material según el tema; `backdrop` solo cuenta en Windows. Es barato llamarla en cada cuadro: solo
/// actúa cuando algo cambió.
#[cfg(target_os = "macos")]
pub fn set_blur(win: &impl raw_window_handle::HasWindowHandle, on: bool, _backdrop: Backdrop, dark: bool) {
    mac::set_blur(win, on, dark);
}

#[cfg(windows)]
pub fn set_blur(win: &impl raw_window_handle::HasWindowHandle, on: bool, backdrop: Backdrop, dark: bool) {
    if let Some(value) = dwm::backdrop_value(on, backdrop, windows_build()) {
        win::set_backdrop(win, value, dark);
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn set_blur(_win: &impl raw_window_handle::HasWindowHandle, _on: bool, _backdrop: Backdrop, _dark: bool) {}

#[cfg(windows)]
mod win {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::Cell;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    use windows_sys::core::BOOL;

    // Los valores propios (que se prueban en cualquier sistema) son los de la API.
    const _: () = {
        use windows_sys::Win32::Graphics::Dwm as api;
        assert!(super::dwm::DWMSBT_NONE == api::DWMSBT_NONE);
        assert!(super::dwm::DWMSBT_MAINWINDOW == api::DWMSBT_MAINWINDOW);
        assert!(super::dwm::DWMSBT_TRANSIENTWINDOW == api::DWMSBT_TRANSIENTWINDOW);
    };

    thread_local! {
        /// Lo aplicado a la ventana: fondo y si es la variante oscura (nace sin fondo).
        static APPLIED: Cell<(i32, bool)> = const { Cell::new((super::dwm::DWMSBT_NONE, false)) };
    }

    /// La build real de Windows. `GetVersionExW` miente sin manifiesto (dice Windows 8), así que se le
    /// pregunta a `RtlGetVersion` de ntdll, que está cargada en todo proceso.
    pub fn build() -> Option<u32> {
        static BUILD: OnceLock<Option<u32>> = OnceLock::new();
        *BUILD.get_or_init(|| {
            let name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
            // SAFETY: nombre UTF-16 terminado en NUL.
            let ntdll = unsafe { GetModuleHandleW(name.as_ptr()) };
            if ntdll.is_null() {
                return None;
            }
            // SAFETY: módulo válido y nombre ASCII terminado en NUL.
            let proc = unsafe { GetProcAddress(ntdll, c"RtlGetVersion".as_ptr().cast()) }?;
            type RtlGetVersion = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
            // SAFETY: es la firma de `NTSTATUS RtlGetVersion(PRTL_OSVERSIONINFOW)`.
            let rtl_get_version: RtlGetVersion = unsafe { std::mem::transmute(proc) };
            let mut info = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
            // SAFETY: la estructura lleva su tamaño, como pide la API.
            let status = unsafe { rtl_get_version(&mut info) };
            (status == 0 && info.dwMajorVersion >= 10).then_some(info.dwBuildNumber)
        })
    }

    /// Pone el fondo del sistema `value` (`DWMSBT_*`). Con fondo, la variante oscura sigue al tema.
    pub fn set_backdrop(win: &impl HasWindowHandle, value: i32, dark: bool) {
        if !super::dwm::changed(APPLIED.get(), (value, dark)) {
            return;
        }
        let Ok(handle) = win.window_handle() else { return };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get() as HWND;
        if value != super::dwm::DWMSBT_NONE {
            let flag: BOOL = dark.into();
            // SAFETY: HWND vivo de winit; puntero y tamaño de un BOOL.
            unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                    (&raw const flag).cast(),
                    size_of::<BOOL>() as u32,
                );
            }
        }
        // SAFETY: HWND vivo de winit; puntero y tamaño de un DWM_SYSTEMBACKDROP_TYPE (i32). Si falla no
        // se reintenta en cada cuadro: queda solo la opacidad.
        unsafe {
            DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE as u32, (&raw const value).cast(), size_of::<i32>() as u32);
        }
        APPLIED.set((value, dark));
    }
}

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
    fn backdrop_parses_leniently() {
        assert_eq!(Backdrop::parse("mica"), Backdrop::Mica);
        assert_eq!(Backdrop::parse(" Mica "), Backdrop::Mica);
        assert_eq!(Backdrop::parse("none"), Backdrop::None);
        assert_eq!(Backdrop::parse("acrylic"), Backdrop::Acrylic);
        assert_eq!(Backdrop::parse("tabbed"), Backdrop::Acrylic);
        assert_eq!(Backdrop::parse(""), Backdrop::Acrylic);
        for b in [Backdrop::Acrylic, Backdrop::Mica, Backdrop::None] {
            assert_eq!(Backdrop::parse(b.as_str()), b);
        }
        assert_eq!(Backdrop::parse(&WindowConfig::default().backdrop), Backdrop::Acrylic);
    }

    #[test]
    fn backdrop_needs_windows_11_22h2() {
        assert!(!backdrop_supported(None));
        assert!(!backdrop_supported(Some(19045))); // Windows 10 22H2
        assert!(!backdrop_supported(Some(22000))); // Windows 11 21H2
        assert!(backdrop_supported(Some(22621)));
        assert!(backdrop_supported(Some(26100)));
        assert_eq!(dwm::backdrop_value(true, Backdrop::Acrylic, Some(19045)), None);
        assert_eq!(dwm::backdrop_value(false, Backdrop::Acrylic, Some(22000)), None);
        assert_eq!(dwm::backdrop_value(true, Backdrop::Mica, None), None);
    }

    #[test]
    fn backdrop_follows_blur_and_kind() {
        let b = Some(22631);
        assert_eq!(dwm::backdrop_value(true, Backdrop::Acrylic, b), Some(dwm::DWMSBT_TRANSIENTWINDOW));
        assert_eq!(dwm::backdrop_value(true, Backdrop::Mica, b), Some(dwm::DWMSBT_MAINWINDOW));
        assert_eq!(dwm::backdrop_value(true, Backdrop::None, b), Some(dwm::DWMSBT_NONE));
        assert_eq!(dwm::backdrop_value(false, Backdrop::Mica, b), Some(dwm::DWMSBT_NONE));
    }

    #[test]
    fn backdrop_only_calls_dwm_when_something_changed() {
        let none = (dwm::DWMSBT_NONE, false);
        assert!(!dwm::changed(none, (dwm::DWMSBT_NONE, true)));
        assert!(dwm::changed(none, (dwm::DWMSBT_TRANSIENTWINDOW, true)));
        assert!(!dwm::changed((dwm::DWMSBT_TRANSIENTWINDOW, true), (dwm::DWMSBT_TRANSIENTWINDOW, true)));
        assert!(dwm::changed((dwm::DWMSBT_TRANSIENTWINDOW, true), (dwm::DWMSBT_TRANSIENTWINDOW, false)));
        assert!(dwm::changed((dwm::DWMSBT_TRANSIENTWINDOW, true), (dwm::DWMSBT_MAINWINDOW, true)));
        assert!(dwm::changed((dwm::DWMSBT_MAINWINDOW, false), (dwm::DWMSBT_NONE, false)));
    }

    #[test]
    fn blur_availability_per_system() {
        if cfg!(target_os = "linux") {
            assert!(!blur_available() && !backdrop_selectable());
        }
        if cfg!(target_os = "macos") {
            assert!(blur_available() && !backdrop_selectable());
        }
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
