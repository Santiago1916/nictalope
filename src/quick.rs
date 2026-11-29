//! Terminal rápida: un atajo global del sistema (funciona aunque nictalope no tenga el foco) baja
//! una terminal desde el borde superior de la pantalla, encima de todo; el mismo atajo la esconde
//! y le devuelve el foco a la app de antes. Aquí van la config, el atajo y lo propio de cada sistema;
//! la ventana y el panel están en `app/quick_view.rs`.
//!
//! El atajo usa `global-hotkey` (de Tauri): en macOS registra un hotkey de Carbon
//! (`RegisterEventHotKey`), que no pide permisos de accesibilidad; en Windows `RegisterHotKey` y en
//! Linux un grab de X11. En Wayland no hay atajos globales para las apps, así que ahí queda apagada.

use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui;
use egui::{Pos2, Vec2, vec2};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde::Deserialize;

/// `[quick_terminal]` en config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct QuickConfig {
    /// Registrar el atajo global. Apagado de fábrica: un atajo del sistema le gana a los de las
    /// demás apps (⌃` es, por ejemplo, la terminal de VS Code) y eso debe ser una decisión tuya.
    pub enabled: bool,
    /// Combinación global: ctrl, alt (opt), shift, cmd (super) + tecla. `grave` es la tecla `.
    pub hotkey: String,
    /// Alto de la terminal en porcentaje de la pantalla (10 a 100).
    pub height: f32,
    /// Esc la esconde cuando el panel está en el prompt (no corre ningún programa).
    pub hide_on_escape: bool,
    /// Se esconde sola al pasar el foco a otra ventana.
    pub autohide: bool,
}

impl Default for QuickConfig {
    fn default() -> Self {
        Self { enabled: false, hotkey: "ctrl+grave".into(), height: 40.0, hide_on_escape: true, autohide: true }
    }
}

/// Fracción de la pantalla que ocupa (el porcentaje acotado a algo usable).
pub fn height_fraction(pct: f32) -> f32 {
    if pct.is_finite() { pct.clamp(10.0, 100.0) / 100.0 } else { 0.4 }
}

/// Posición y tamaño de la ventana: todo el ancho del área útil, pegada arriba.
/// `area` es el área visible de la pantalla (sin la barra de menú) en puntos.
pub fn frame(area: (Pos2, Vec2), pct: f32) -> (Pos2, Vec2) {
    let (pos, size) = area;
    let h = (size.y * height_fraction(pct)).round().max(120.0).min(size.y.max(120.0));
    (pos, vec2(size.x.max(320.0), h))
}

/// Qué hace el atajo según cómo esté la terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Show,
    Hide,
    /// Está a la vista pero detrás de otra ventana (sin autohide): se trae al frente.
    Focus,
}

pub fn toggle(visible: bool, focused: bool) -> Toggle {
    match (visible, focused) {
        (false, _) => Toggle::Show,
        (true, true) => Toggle::Hide,
        (true, false) => Toggle::Focus,
    }
}

/// Pasa la forma de la config (`ctrl+grave`, `opt+space`, `cmd+shift+t`) a la de `global-hotkey`.
pub fn normalize(s: &str) -> String {
    s.split('+')
        .map(|t| {
            let t = t.trim();
            match t.to_lowercase().as_str() {
                "grave" | "backtick" | "`" => "Backquote".to_string(),
                "opt" | "option" => "alt".to_string(),
                "esc" => "Escape".to_string(),
                "return" => "Enter".to_string(),
                _ => t.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Por qué el atajo no quedó activo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyError {
    /// No se entiende la combinación (tecla desconocida, mal escrita).
    Invalid(String),
    /// Una tecla sola: registrada en todo el sistema dejaría de escribirse en las demás apps.
    NoModifier(String),
    /// Otra app ya registró esa combinación.
    Taken(String),
    /// Wayland no deja que las apps registren atajos globales.
    Wayland,
    /// El sistema no lo aceptó por otro motivo.
    Os(String),
}

/// El atajo de la config, o por qué no sirve. Exige al menos un modificador.
pub fn parse(s: &str) -> Result<HotKey, HotkeyError> {
    let norm = normalize(s);
    if !norm.contains('+') {
        return Err(HotkeyError::NoModifier(s.to_string()));
    }
    norm.parse::<HotKey>().map_err(|_| HotkeyError::Invalid(s.to_string()))
}

/// Por qué el sistema no permite atajos globales (`None` si los permite).
pub fn unsupported() -> Option<HotkeyError> {
    if cfg!(target_os = "linux") {
        let wayland = std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
            || (std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_none());
        if wayland {
            return Some(HotkeyError::Wayland);
        }
    }
    None
}

/// El atajo registrado en el sistema. Avisa por un canal propio y despierta a egui al dispararse.
pub struct Hotkey {
    manager: Option<GlobalHotKeyManager>,
    registered: Option<HotKey>,
    rx: Receiver<()>,
    tx: Option<Sender<()>>,
    ctx: egui::Context,
}

impl Hotkey {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { manager: None, registered: None, rx, tx: Some(tx), ctx: ctx.clone() }
    }

    /// Registra (o cambia, o suelta) el atajo según la config. `Ok(true)` si quedó activo.
    /// Si el atajo nuevo está mal escrito o el sistema no lo acepta, el anterior sigue andando (como el resto de la config).
    pub fn apply(&mut self, cfg: &QuickConfig) -> Result<bool, HotkeyError> {
        let wanted = if cfg.enabled { Some(parse(&cfg.hotkey)?) } else { None };
        if wanted == self.registered {
            return Ok(wanted.is_some());
        }
        let Some(hk) = wanted else {
            if let (Some(old), Some(m)) = (self.registered.take(), self.manager.as_ref()) {
                let _ = m.unregister(old);
            }
            return Ok(false);
        };
        if let Some(why) = unsupported() {
            return Err(why);
        }
        if self.manager.is_none() {
            // El manejador se instala una sola vez por proceso (global-hotkey lo guarda en un OnceCell).
            if let Some(tx) = self.tx.take() {
                let ctx = self.ctx.clone();
                GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                    if e.state == HotKeyState::Pressed {
                        let _ = tx.send(());
                        ctx.request_repaint();
                    }
                }));
            }
            self.manager = Some(GlobalHotKeyManager::new().map_err(|e| HotkeyError::Os(e.to_string()))?);
        }
        let m = self.manager.as_ref().expect("recién creado");
        replace(
            &mut self.registered,
            hk,
            |k| {
                m.register(k).map_err(|e| match e {
                    global_hotkey::Error::AlreadyRegistered(_) => HotkeyError::Taken(cfg.hotkey.clone()),
                    e => HotkeyError::Os(e.to_string()),
                })
            },
            |k| {
                let _ = m.unregister(k);
            },
        )?;
        Ok(true)
    }

    /// Cuántas veces se apretó desde el último cuadro.
    pub fn presses(&self) -> usize {
        self.rx.try_iter().count()
    }
}

/// Cambia el atajo registrado por `new`: primero registra el nuevo y recién después suelta el viejo,
/// así, si el sistema no acepta el nuevo (otra app lo tiene), sigue andando el que había.
fn replace<K: PartialEq + Copy, E>(
    current: &mut Option<K>,
    new: K,
    register: impl FnOnce(K) -> Result<(), E>,
    unregister: impl FnOnce(K),
) -> Result<(), E> {
    if *current == Some(new) {
        return Ok(());
    }
    register(new)?;
    if let Some(old) = current.replace(new) {
        unregister(old);
    }
    Ok(())
}

/// Área útil de la pantalla donde está el ratón (sin la barra de menú ni el Dock), en las
/// coordenadas de las ventanas de winit: puntos, origen arriba a la izquierda de la pantalla principal.
#[cfg(target_os = "macos")]
pub fn screen_area() -> Option<(Pos2, Vec2)> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSEvent, NSScreen};
    let mtm = MainThreadMarker::new()?;
    let screens = NSScreen::screens(mtm);
    let primary_h = screens.firstObject()?.frame().size.height;
    let mouse = NSEvent::mouseLocation();
    let mut chosen = None;
    for i in 0..screens.count() {
        let s = screens.objectAtIndex(i);
        let f = s.frame();
        let inside = mouse.x >= f.origin.x
            && mouse.x <= f.origin.x + f.size.width
            && mouse.y >= f.origin.y
            && mouse.y <= f.origin.y + f.size.height;
        if inside || chosen.is_none() {
            chosen = Some(s.visibleFrame());
        }
        if inside {
            break;
        }
    }
    let v = chosen?;
    let top = primary_h - (v.origin.y + v.size.height);
    Some((egui::pos2(v.origin.x as f32, top as f32), vec2(v.size.width as f32, v.size.height as f32)))
}

#[cfg(not(target_os = "macos"))]
pub fn screen_area() -> Option<(Pos2, Vec2)> {
    None
}

/// La app que tiene el foco ahora, si no es nictalope (para devolvérselo al esconder).
#[cfg(target_os = "macos")]
pub fn frontmost_other_app() -> Option<i32> {
    use objc2_app_kit::NSWorkspace;
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    (pid > 0 && pid as u32 != std::process::id()).then_some(pid)
}

#[cfg(not(target_os = "macos"))]
pub fn frontmost_other_app() -> Option<i32> {
    // Windows y X11 le dan el foco a la ventana que queda arriba al cerrar la nuestra.
    None
}

/// Le devuelve el foco a la app que lo tenía antes de mostrar la terminal.
#[cfg(target_os = "macos")]
pub fn activate_app(pid: i32) {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

#[cfg(not(target_os = "macos"))]
pub fn activate_app(_pid: i32) {}

/// nictalope está escondida (⌘H): ninguna de sus ventanas se ve, ni una nueva, hasta que vuelva.
#[cfg(target_os = "macos")]
pub fn app_hidden() -> bool {
    objc2_app_kit::NSRunningApplication::currentApplication().isHidden()
}

#[cfg(not(target_os = "macos"))]
pub fn app_hidden() -> bool {
    false
}

/// Deja de esconder nictalope (sin activarla: el foco lo pide la ventana de la terminal).
#[cfg(target_os = "macos")]
pub fn unhide_app() {
    objc2_app_kit::NSRunningApplication::currentApplication().unhide();
}

#[cfg(not(target_os = "macos"))]
pub fn unhide_app() {}

/// La ventana de la terminal rápida se crea dentro del cuadro de la principal. Con la principal
/// minimizada o la app escondida, eframe corre ese cuadro sin el bucle de eventos a mano y no puede
/// crear ventanas (egui entra en pánico): hasta que la principal vuelva, se espera.
pub fn can_open_window(already_open: bool, root_minimized: bool, app_hidden: bool) -> bool {
    already_open || !(root_minimized || app_hidden)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn normalizes_config_names() {
        assert_eq!(normalize("ctrl+grave"), "ctrl+Backquote");
        assert_eq!(normalize("opt + space"), "alt+space");
        assert_eq!(normalize("cmd+shift+t"), "cmd+shift+t");
    }

    #[test]
    fn parses_hotkeys() {
        assert!(parse("ctrl+grave").is_ok());
        assert!(parse("ctrl+`").is_ok());
        assert!(parse("alt+space").is_ok());
        assert!(parse("cmd+shift+F12").is_ok());
        // Sin modificador o con una tecla que no existe: error legible.
        assert_eq!(parse("grave"), Err(HotkeyError::NoModifier("grave".into())));
        assert_eq!(parse("ctrl+nada"), Err(HotkeyError::Invalid("ctrl+nada".into())));
        assert!(parse("").is_err());
    }

    #[test]
    fn same_hotkey_same_id() {
        assert_eq!(parse("ctrl+grave").unwrap(), parse("control+`").unwrap());
    }

    #[test]
    fn height_is_clamped() {
        assert_eq!(height_fraction(40.0), 0.4);
        assert_eq!(height_fraction(0.0), 0.1);
        assert_eq!(height_fraction(250.0), 1.0);
        assert_eq!(height_fraction(f32::NAN), 0.4);
    }

    #[test]
    fn frame_hugs_the_top() {
        let area = (pos2(0.0, 33.0), vec2(1512.0, 949.0));
        let (pos, size) = frame(area, 40.0);
        assert_eq!(pos, pos2(0.0, 33.0));
        assert_eq!(size, vec2(1512.0, 380.0));
        // Nunca más alta que la pantalla ni tan baja que no quepa una línea.
        assert_eq!(frame(area, 100.0).1.y, 949.0);
        assert_eq!(frame((pos2(0.0, 0.0), vec2(800.0, 600.0)), 10.0).1.y, 120.0);
    }

    #[test]
    fn toggle_cycles() {
        assert_eq!(toggle(false, false), Toggle::Show);
        assert_eq!(toggle(true, true), Toggle::Hide);
        assert_eq!(toggle(true, false), Toggle::Focus);
    }

    #[test]
    fn the_window_waits_for_the_main_one() {
        // La principal a la vista o tapada por otra app (ni minimizada ni escondida): se crea.
        assert!(can_open_window(false, false, false));
        assert!(!can_open_window(false, true, false));
        assert!(!can_open_window(false, false, true));
        // Ya creada, sigue dibujándose aunque la principal se minimice.
        assert!(can_open_window(true, true, true));
    }

    #[test]
    fn a_rejected_hotkey_keeps_the_old_one() {
        let mut log = Vec::new();
        let mut current = Some(1);
        // El nuevo lo tiene otra app: el viejo sigue registrado.
        let r: Result<(), &str> = replace(&mut current, 2, |_| Err("tomado"), |k| log.push(("suelta", k)));
        assert_eq!(r, Err("tomado"));
        assert_eq!(current, Some(1));
        assert!(log.is_empty());
        // Ahora sí: se registra el nuevo y recién después se suelta el viejo.
        let mut log = Vec::new();
        let r: Result<(), &str> = replace(&mut current, 3, |_| Ok(()), |k| log.push(k));
        assert_eq!(r, Ok(()));
        assert_eq!(current, Some(3));
        assert_eq!(log, vec![1]);
        // El mismo atajo: no se toca nada.
        let r: Result<(), &str> = replace(&mut current, 3, |_| panic!("no se registra dos veces"), |_| panic!("ni se suelta"));
        assert_eq!(r, Ok(()));
        // Sin atajo previo, solo se registra.
        let mut none = None;
        let r: Result<(), &str> = replace(&mut none, 4, |_| Ok(()), |_| panic!("no había nada que soltar"));
        assert_eq!((r, none), (Ok(()), Some(4)));
    }

    #[test]
    fn defaults_are_off_and_parse() {
        let d = QuickConfig::default();
        assert!(!d.enabled);
        assert!(parse(&d.hotkey).is_ok());
        let c: QuickConfig = toml::from_str("enabled = true\nheight = 55").unwrap();
        assert!(c.enabled);
        assert_eq!(c.height, 55.0);
        assert_eq!(c.hotkey, "ctrl+grave");
    }
}
