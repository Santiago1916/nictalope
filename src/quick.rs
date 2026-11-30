//! Terminal rápida: un atajo global del sistema (funciona aunque nictalope no tenga el foco) baja
//! una terminal desde el borde superior de la pantalla, encima de todo; el mismo atajo la esconde
//! y le devuelve el foco a la app de antes. Aquí van la config, el atajo y lo propio de cada sistema;
//! la ventana y el panel están en `app/quick_view.rs`.
//!
//! El atajo usa `global-hotkey` (de Tauri): en macOS registra un hotkey de Carbon
//! (`RegisterEventHotKey`), que no pide permisos de accesibilidad; en Windows `RegisterHotKey` y en
//! Linux un grab de X11. En Wayland usa el portal `org.freedesktop.portal.GlobalShortcuts` por D-Bus
//! (GNOME, KDE, Hyprland…); si el escritorio no ofrece ese portal, avisa con `HotkeyError::Wayland`.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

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
    /// Baja y sube deslizándose desde el borde superior. Sin animación si el sistema pide reducir
    /// el movimiento (en macOS, Accesibilidad → Pantalla → Reducir movimiento).
    pub animate: bool,
}

impl Default for QuickConfig {
    fn default() -> Self {
        Self { enabled: false, hotkey: "ctrl+grave".into(), height: 40.0, hide_on_escape: true, autohide: true, animate: true }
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

/// Lo que dura el deslizamiento completo (de escondida a la vista o al revés).
pub const SLIDE: Duration = Duration::from_millis(180);

/// El deslizamiento de la ventana: `0` es escondida sobre el borde superior y `1`, en su lugar.
/// Baja frenando (ease-out) y sube acelerando (ease-in); si se da vuelta a mitad de camino, sigue
/// desde donde estaba, en el tiempo que le falta.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slide {
    /// Hacia dónde va: a la vista (`true`) o a esconderse.
    pub showing: bool,
    from: f32,
    length: Duration,
}

impl Slide {
    /// Arranca hacia `showing` desde `from` (lo que se veía en ese momento, 0 a 1).
    pub fn new(showing: bool, from: f32, full: Duration) -> Self {
        let from = from.clamp(0.0, 1.0);
        let left = if showing { 1.0 - from } else { from };
        Self { showing, from, length: full.mul_f32(left) }
    }

    /// Cuánto se ve a los `elapsed` de empezar (0 a 1).
    pub fn at(&self, elapsed: Duration) -> f32 {
        let t = if self.length.is_zero() { 1.0 } else { (elapsed.as_secs_f32() / self.length.as_secs_f32()).min(1.0) };
        if self.showing {
            let e = 1.0 - (1.0 - t).powi(3);
            self.from + (1.0 - self.from) * e
        } else {
            self.from * (1.0 - t.powi(3))
        }
    }

    pub fn done(&self, elapsed: Duration) -> bool {
        elapsed >= self.length
    }
}

/// El alto de la ventana cuando se ve `shown` (0 a 1). macOS no deja subir una ventana por encima
/// de la barra de menú, así que en vez de moverla se la hace crecer hacia abajo desde el borde
/// superior, con el panel pegado a su borde de abajo: se ve bajar la terminal desde ahí.
pub fn slide_height(full: f32, shown: f32) -> f32 {
    (full * shown.clamp(0.0, 1.0)).round().clamp(1.0, full.max(1.0))
}

/// ¿Se anima? Apagada en la config, o con el sistema pidiendo reducir el movimiento: aparece de una.
pub fn animates(cfg: &QuickConfig) -> bool {
    cfg.animate && !reduce_motion()
}

/// El sistema pide reducir el movimiento (macOS: Accesibilidad → Pantalla → Reducir movimiento).
#[cfg(target_os = "macos")]
pub fn reduce_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// En los demás sistemas manda la opción `animate` de la config.
#[cfg(not(target_os = "macos"))]
pub fn reduce_motion() -> bool {
    false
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

/// Convierte el atajo de la config (`ctrl+grave`, `opt+space`, `cmd+shift+t`) al formato de la
/// especificación XDG Shortcuts (`CTRL+grave`, `ALT+space`, `LOGO+SHIFT+t`) para `GlobalShortcuts`.
pub fn portal_trigger(s: &str) -> Result<String, HotkeyError> {
    let _ = parse(s)?;
    let parts: Vec<&str> = s.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return Err(HotkeyError::NoModifier(s.to_string()));
    }
    let mut mods = Vec::new();
    for m in &parts[..parts.len() - 1] {
        let up = match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "CTRL",
            "alt" | "opt" | "option" => "ALT",
            "shift" => "SHIFT",
            "cmd" | "super" | "meta" | "win" | "logo" => "LOGO",
            _ => return Err(HotkeyError::Invalid(s.to_string())),
        };
        if !mods.contains(&up) {
            mods.push(up);
        }
    }
    let raw_key = parts[parts.len() - 1];
    let lower = raw_key.to_ascii_lowercase();
    let key = match lower.as_str() {
        "grave" | "backtick" | "`" | "backquote" => "grave".to_string(),
        "space" => "space".to_string(),
        "enter" | "return" => "Return".to_string(),
        "esc" | "escape" => "Escape".to_string(),
        "tab" => "Tab".to_string(),
        "backspace" => "BackSpace".to_string(),
        "delete" => "Delete".to_string(),
        "insert" => "Insert".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" => "Prior".to_string(),
        "pagedown" => "Next".to_string(),
        "up" | "arrowup" => "Up".to_string(),
        "down" | "arrowdown" => "Down".to_string(),
        "left" | "arrowleft" => "Left".to_string(),
        "right" | "arrowright" => "Right".to_string(),
        "minus" | "-" => "minus".to_string(),
        "equal" | "=" => "equal".to_string(),
        "slash" | "/" => "slash".to_string(),
        "backslash" | "\\" => "backslash".to_string(),
        "comma" | "," => "comma".to_string(),
        "period" | "." => "period".to_string(),
        "semicolon" | ";" => "semicolon".to_string(),
        "quote" | "apostrophe" | "'" => "apostrophe".to_string(),
        "bracketleft" | "[" => "bracketleft".to_string(),
        "bracketright" | "]" => "bracketright".to_string(),
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.to_string(),
        k if let Some(rest) = k.strip_prefix("key")
            && rest.len() == 1
            && rest.as_bytes()[0].is_ascii_alphabetic() =>
        {
            rest.to_string()
        }
        k if let Some(rest) = k.strip_prefix("digit")
            && rest.len() == 1
            && rest.as_bytes()[0].is_ascii_digit() =>
        {
            rest.to_string()
        }
        k if let Some(num) = k.strip_prefix('f')
            && let Ok(n) = num.parse::<u8>()
            && (1..=24).contains(&n) =>
        {
            format!("F{n}")
        }
        _ => return Err(HotkeyError::Invalid(s.to_string())),
    };
    mods.push(&key);
    Ok(mods.join("+"))
}

/// ¿Estamos en una sesión Wayland en Linux?
pub fn is_wayland() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
            || (std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
                && std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty())))
}

/// Por qué el sistema no permite atajos globales (`None` si los permite).
pub fn unsupported() -> Option<HotkeyError> {
    if is_wayland() && !wayland_portal::available() {
        return Some(HotkeyError::Wayland);
    }
    None
}

/// El atajo registrado en el sistema. Avisa por un canal propio y despierta a egui al dispararse.
pub struct Hotkey {
    manager: Option<GlobalHotKeyManager>,
    registered: Option<HotKey>,
    portal: wayland_portal::PortalHotkey,
    rx: Receiver<()>,
    tx: Sender<()>,
    handler_set: bool,
    ctx: egui::Context,
}

impl Hotkey {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            manager: None,
            registered: None,
            portal: wayland_portal::PortalHotkey::new(),
            rx,
            tx,
            handler_set: false,
            ctx: ctx.clone(),
        }
    }

    /// Registra (o cambia, o suelta) el atajo según la config. `Ok(true)` si quedó activo.
    /// Si el atajo nuevo está mal escrito o el sistema no lo acepta, el anterior sigue andando (como el resto de la config).
    pub fn apply(&mut self, cfg: &QuickConfig) -> Result<bool, HotkeyError> {
        let wanted = if cfg.enabled { Some(parse(&cfg.hotkey)?) } else { None };
        if is_wayland() {
            let Some(_) = wanted else {
                self.portal.stop();
                return Ok(false);
            };
            let trigger = portal_trigger(&cfg.hotkey)?;
            let desc = crate::i18n::t("act.quick_terminal").to_string();
            self.portal.bind(&trigger, &desc, self.tx.clone(), self.ctx.clone())?;
            return Ok(true);
        }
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
            if !self.handler_set {
                self.handler_set = true;
                let tx = self.tx.clone();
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

#[cfg(target_os = "linux")]
mod wayland_portal {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex};

    use eframe::egui;
    use zbus::MatchRule;
    use zbus::blocking::{Connection, MessageIterator};
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    use super::HotkeyError;

    const DEST: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
    const REQ_IFACE: &str = "org.freedesktop.portal.Request";
    const SESS_IFACE: &str = "org.freedesktop.portal.Session";
    const SHORTCUT_ID: &str = "quick-terminal";

    static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

    fn next_token(prefix: &str) -> String {
        let n = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
        format!("nictalope_{prefix}_{}_{n}", std::process::id())
    }

    fn connect_portal() -> Result<Connection, HotkeyError> {
        let conn = Connection::session().map_err(|_| HotkeyError::Wayland)?;
        let reply = conn
            .call_method(Some(DEST), PATH, Some("org.freedesktop.DBus.Properties"), "Get", &(IFACE, "version"))
            .map_err(|_| HotkeyError::Wayland)?;
        let ver: OwnedValue = reply.body().deserialize().map_err(|_| HotkeyError::Wayland)?;
        if u32::try_from(ver).unwrap_or(0) == 0 {
            return Err(HotkeyError::Wayland);
        }
        Ok(conn)
    }

    pub fn available() -> bool {
        connect_portal().is_ok()
    }

    #[derive(Default)]
    pub struct PortalHotkey {
        trigger: Option<String>,
        generation: Arc<AtomicU64>,
        session: Arc<Mutex<Option<(Connection, String)>>>,
    }

    impl PortalHotkey {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn stop(&mut self) {
            self.trigger = None;
            self.generation.fetch_add(1, Ordering::SeqCst);
            if let Some((conn, path)) = self.session.lock().ok().and_then(|mut s| s.take()) {
                let _ = conn.call_method(Some(DEST), path.as_str(), Some(SESS_IFACE), "Close", &());
            }
        }

        pub fn bind(&mut self, trigger: &str, description: &str, tx: Sender<()>, ctx: egui::Context) -> Result<(), HotkeyError> {
            if self.trigger.as_deref() == Some(trigger) {
                return Ok(());
            }
            let conn = connect_portal()?;
            self.stop();
            let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            self.trigger = Some(trigger.to_string());
            let trigger = trigger.to_string();
            let description = description.to_string();
            let generation = self.generation.clone();
            let slot = self.session.clone();
            std::thread::Builder::new()
                .name("nictalope-wayland-hotkey".into())
                .spawn(move || {
                    let _ = run_session(conn, &trigger, &description, my_gen, &generation, &slot, &tx, &ctx);
                })
                .map_err(|e| HotkeyError::Os(e.to_string()))?;
            Ok(())
        }
    }

    impl Drop for PortalHotkey {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn wait_response(iter: &mut MessageIterator, expected_path: &str) -> Option<(u32, HashMap<String, OwnedValue>)> {
        for msg in iter.by_ref() {
            let msg = msg.ok()?;
            if msg.header().path().map(|p| p.as_str()) != Some(expected_path) {
                continue;
            }
            return msg.body().deserialize().ok();
        }
        None
    }

    fn extract_session_path(val: &OwnedValue) -> Option<String> {
        if let Ok(s) = <&str>::try_from(val) {
            return Some(s.to_string());
        }
        OwnedObjectPath::try_from(val.clone()).ok().map(|p| p.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    fn run_session(
        conn: Connection,
        trigger: &str,
        description: &str,
        my_gen: u64,
        generation: &Arc<AtomicU64>,
        slot: &Arc<Mutex<Option<(Connection, String)>>>,
        tx: &Sender<()>,
        ctx: &egui::Context,
    ) -> Option<()> {
        let resp_rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(DEST)
            .ok()?
            .interface(REQ_IFACE)
            .ok()?
            .member("Response")
            .ok()?
            .build();
        let mut resp_iter = MessageIterator::for_match_rule(resp_rule, &conn, Some(16)).ok()?;

        // 1. CreateSession
        let req_tok = next_token("req");
        let sess_tok = next_token("sess");
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(req_tok.as_str()));
        opts.insert("session_handle_token", Value::from(sess_tok.as_str()));
        let create_reply = conn.call_method(Some(DEST), PATH, Some(IFACE), "CreateSession", &(opts,)).ok()?;
        let create_req: OwnedObjectPath = create_reply.body().deserialize().ok()?;
        let (code, results) = wait_response(&mut resp_iter, create_req.as_str())?;
        if code != 0 {
            return None;
        }
        let session_path = results.get("session_handle").and_then(extract_session_path)?;
        if generation.load(Ordering::SeqCst) != my_gen {
            let _ = conn.call_method(Some(DEST), session_path.as_str(), Some(SESS_IFACE), "Close", &());
            return None;
        }
        if let Ok(mut s) = slot.lock() {
            *s = Some((conn.clone(), session_path.clone()));
        }

        // Suscribirse a señales antes de BindShortcuts para no perder ninguna activación temprana.
        let sig_rule = MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(DEST).ok()?.build();
        let sig_iter = MessageIterator::for_match_rule(sig_rule, &conn, Some(64)).ok()?;

        // 2. BindShortcuts
        let sess_obj = ObjectPath::try_from(session_path.as_str()).ok()?;
        let mut info: HashMap<&str, Value<'_>> = HashMap::new();
        info.insert("description", Value::from(description));
        info.insert("preferred_trigger", Value::from(trigger));
        let shortcuts = vec![(SHORTCUT_ID, info)];
        let bind_tok = next_token("bind");
        let mut bopts: HashMap<&str, Value<'_>> = HashMap::new();
        bopts.insert("handle_token", Value::from(bind_tok.as_str()));
        let bind_reply =
            conn.call_method(Some(DEST), PATH, Some(IFACE), "BindShortcuts", &(sess_obj, shortcuts, "", bopts)).ok()?;
        let bind_req: OwnedObjectPath = bind_reply.body().deserialize().ok()?;
        let (bcode, _) = wait_response(&mut resp_iter, bind_req.as_str())?;
        drop(resp_iter);
        if bcode != 0 {
            let _ = conn.call_method(Some(DEST), session_path.as_str(), Some(SESS_IFACE), "Close", &());
            return None;
        }

        // 3. Escuchar `Activated` hasta que se cierre la sesión o cambie la config.
        for msg in sig_iter {
            let Ok(msg) = msg else { break };
            if generation.load(Ordering::SeqCst) != my_gen {
                break;
            }
            let hdr = msg.header();
            let iface = hdr.interface().map(|i| i.as_str());
            let member = hdr.member().map(|m| m.as_str());
            if iface == Some(SESS_IFACE)
                && member == Some("Closed")
                && hdr.path().map(|p| p.as_str()) == Some(session_path.as_str())
            {
                break;
            }
            if iface == Some(IFACE) && member == Some("Activated") {
                let Ok((sess, id, _ts, _opts)) =
                    msg.body().deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
                else {
                    continue;
                };
                if sess.as_str() == session_path && id == SHORTCUT_ID {
                    let _ = tx.send(());
                    ctx.request_repaint();
                }
            }
        }
        None
    }
}

#[cfg(not(target_os = "linux"))]
mod wayland_portal {
    use std::sync::mpsc::Sender;

    use eframe::egui;

    use super::HotkeyError;

    pub fn available() -> bool {
        false
    }

    pub struct PortalHotkey;

    impl PortalHotkey {
        pub fn new() -> Self {
            Self
        }

        pub fn stop(&mut self) {}
        pub fn bind(&mut self, _: &str, _: &str, _: Sender<()>, _: egui::Context) -> Result<(), HotkeyError> {
            Err(HotkeyError::Wayland)
        }
    }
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
    fn slides_down_and_back_up() {
        let full = Duration::from_millis(180);
        let show = Slide::new(true, 0.0, full);
        assert_eq!(show.at(Duration::ZERO), 0.0);
        assert_eq!(show.at(full), 1.0);
        assert!(show.done(full) && !show.done(Duration::from_millis(90)));
        // Baja frenando: a mitad de tiempo ya hizo casi todo el camino; nunca se pasa.
        let mid = show.at(Duration::from_millis(90));
        assert!(mid > 0.8 && mid < 1.0, "{mid}");
        assert_eq!(show.at(Duration::from_secs(5)), 1.0);
        // Sube acelerando: a mitad de tiempo todavía se ve casi toda.
        let hide = Slide::new(false, 1.0, full);
        let mid = hide.at(Duration::from_millis(90));
        assert!(mid > 0.8 && mid < 1.0, "{mid}");
        assert_eq!(hide.at(full), 0.0);
        // Se da vuelta a mitad de camino: sigue desde ahí, en lo que le falta.
        let back = Slide::new(false, 0.5, full);
        assert_eq!(back.at(Duration::ZERO), 0.5);
        assert!(back.done(Duration::from_millis(90)));
        assert_eq!(back.at(Duration::from_millis(90)), 0.0);
        // Ya en su lugar: no hay nada que animar.
        assert!(Slide::new(true, 1.0, full).done(Duration::ZERO));
        assert_eq!(Slide::new(true, 1.0, full).at(Duration::ZERO), 1.0);
    }

    #[test]
    fn the_slide_grows_from_the_top_edge() {
        assert_eq!(slide_height(380.0, 0.0), 1.0);
        assert_eq!(slide_height(380.0, 0.5), 190.0);
        assert_eq!(slide_height(380.0, 1.0), 380.0);
        assert_eq!(slide_height(380.0, 7.0), 380.0);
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
        assert!(c.animate);
        assert!(!toml::from_str::<QuickConfig>("animate = false").unwrap().animate);
    }

    #[test]
    fn converts_hotkeys_to_xdg_portal_triggers() {
        assert_eq!(portal_trigger("ctrl+grave").unwrap(), "CTRL+grave");
        assert_eq!(portal_trigger("opt + space").unwrap(), "ALT+space");
        assert_eq!(portal_trigger("cmd+shift+t").unwrap(), "LOGO+SHIFT+t");
        assert_eq!(portal_trigger("ctrl+alt+F12").unwrap(), "CTRL+ALT+F12");
        assert_eq!(portal_trigger("super+return").unwrap(), "LOGO+Return");
        assert_eq!(portal_trigger("grave"), Err(HotkeyError::NoModifier("grave".into())));
        assert_eq!(portal_trigger("ctrl+nada"), Err(HotkeyError::Invalid("ctrl+nada".into())));
    }
}
