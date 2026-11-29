//! Modo despierto: que el equipo no se duerma mientras los agentes trabajan solos (o hay un
//! activador programado cerca). Evita el reposo del sistema; la pantalla, solo si se pide.
//!
//! - macOS: una aserción de IOKit (`PreventUserIdleSystemSleep`, y `PreventUserIdleDisplaySleep`
//!   con `display`). Es del proceso: si nictalope muere, el sistema la suelta solo. Se ve con
//!   `pmset -g assertions`.
//! - Windows: `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` en un hilo propio que
//!   vive lo que la app (el estado es del hilo y se va con el proceso).
//! - Linux: `systemd-inhibit --what=idle … tail --pid=<nictalope>`: el hijo muere con la app.
//!
//! Con la tapa cerrada, un portátil macOS duerme igual (salvo con corriente y monitor externo), y
//! despertar del reposo a una hora (`sudo pmset repeat wakeorpoweron …`) pide sudo: nictalope no lo hace.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::Deserialize;

/// `[awake]` del config.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AwakeConfig {
    /// "off", "on" (siempre) o "auto" (mientras un agente trabaja o hay un activador cerca).
    pub mode: String,
    /// Mantener también la pantalla encendida.
    pub display: bool,
    /// En `auto`: horas hacia adelante en las que un activador programado mantiene el equipo despierto.
    pub auto_hours: f32,
}

impl Default for AwakeConfig {
    fn default() -> Self {
        Self { mode: "off".into(), display: false, auto_hours: 8.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Off,
    On,
    Auto,
}

impl Mode {
    pub fn parse(s: &str) -> Mode {
        match s.trim().to_lowercase().as_str() {
            "on" | "always" | "siempre" | "true" | "sempre" => Mode::On,
            "auto" | "automatico" | "automático" => Mode::Auto,
            _ => Mode::Off,
        }
    }

    /// El siguiente al hacer clic en el indicador: apagado → siempre → auto → apagado.
    pub fn cycle(self) -> Mode {
        match self {
            Mode::Off => Mode::On,
            Mode::On => Mode::Auto,
            Mode::Auto => Mode::Off,
        }
    }
}

/// Si hay que mantener el equipo despierto.
pub fn wanted(mode: Mode, busy: bool, upcoming: bool) -> bool {
    match mode {
        Mode::Off => false,
        Mode::On => true,
        Mode::Auto => busy || upcoming,
    }
}

/// Por qué está despierto (para el indicador y la vista).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Always,
    Agents,
    Schedule,
}

pub fn reason(mode: Mode, busy: bool, upcoming: bool) -> Option<Reason> {
    match mode {
        Mode::Off => None,
        Mode::On => Some(Reason::Always),
        Mode::Auto if busy => Some(Reason::Agents),
        Mode::Auto if upcoming => Some(Reason::Schedule),
        Mode::Auto => None,
    }
}

// ---------------------------------------------------------------- inhibidores

/// Mientras existe, el sistema no entra en reposo por inactividad. Al soltarlo, vuelve a lo normal.
pub struct Inhibitor {
    #[cfg(target_os = "macos")]
    ids: Vec<u32>,
    #[cfg(target_os = "linux")]
    child: std::process::Child,
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CString, c_char, c_void};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(kind: *const c_void, level: u32, name: *const c_void, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> *const c_void;
        fn CFRelease(p: *const c_void);
    }

    const UTF8: u32 = 0x0800_0100;
    const LEVEL_ON: u32 = 255;

    fn cfstr(s: &str) -> Option<*const c_void> {
        let c = CString::new(s).ok()?;
        // Seguro: cadena C válida; el resultado se libera con CFRelease.
        let p = unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) };
        (!p.is_null()).then_some(p)
    }

    pub fn create(kind: &str, name: &str) -> Result<u32, String> {
        let (k, n) = (cfstr(kind).ok_or("CFString")?, cfstr(name).ok_or("CFString")?);
        let mut id = 0u32;
        // Seguro: CFStrings válidos y un puntero a u32.
        let r = unsafe { IOPMAssertionCreateWithName(k, LEVEL_ON, n, &mut id) };
        unsafe {
            CFRelease(k);
            CFRelease(n);
        }
        if r == 0 { Ok(id) } else { Err(format!("IOPMAssertionCreateWithName: {r:#x}")) }
    }

    pub fn release(id: u32) {
        // Seguro: id devuelto por IOPMAssertionCreateWithName.
        unsafe { IOPMAssertionRelease(id) };
    }
}

#[cfg(windows)]
mod win {
    pub const ES_CONTINUOUS: u32 = 0x8000_0000;
    pub const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
    pub const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;

    unsafe extern "system" {
        pub fn SetThreadExecutionState(flags: u32) -> u32;
    }
}

/// Nombre con el que aparece en `pmset -g assertions` / `systemd-inhibit --list`.
/// En ASCII: `pmset` no muestra bien las tildes.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub const WHY: &str = "nictalope: modo despierto (agentes de IA en automatico)";

impl Inhibitor {
    pub fn acquire(display: bool) -> Result<Inhibitor, String> {
        #[cfg(target_os = "macos")]
        {
            let mut ids = vec![mac::create("PreventUserIdleSystemSleep", WHY)?];
            if display {
                match mac::create("PreventUserIdleDisplaySleep", WHY) {
                    Ok(id) => ids.push(id),
                    Err(e) => {
                        ids.into_iter().for_each(mac::release);
                        return Err(e);
                    }
                }
            }
            Ok(Inhibitor { ids })
        }
        #[cfg(windows)]
        {
            use win::*;
            let flags = ES_CONTINUOUS | ES_SYSTEM_REQUIRED | if display { ES_DISPLAY_REQUIRED } else { 0 };
            // Seguro: llamada sin punteros; el estado es del hilo que la hace.
            if unsafe { SetThreadExecutionState(flags) } == 0 {
                return Err("SetThreadExecutionState".into());
            }
            Ok(Inhibitor {})
        }
        #[cfg(target_os = "linux")]
        {
            // `idle` cubre el reposo automático (y en la mayoría de los escritorios, el apagado de pantalla).
            let _ = display;
            let pid = std::process::id().to_string();
            let child = std::process::Command::new("systemd-inhibit")
                .args(["--what=idle", "--who=nictalope", &format!("--why={WHY}"), "--mode=block"])
                .args(["tail", &format!("--pid={pid}"), "-f", "/dev/null"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("systemd-inhibit: {e}"))?;
            Ok(Inhibitor { child })
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            let _ = display;
            Err("modo despierto no disponible en este sistema".into())
        }
    }
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        self.ids.drain(..).for_each(mac::release);
        #[cfg(windows)]
        // Seguro: vuelve al estado normal del hilo.
        unsafe {
            win::SetThreadExecutionState(win::ES_CONTINUOUS);
        }
        #[cfg(target_os = "linux")]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

// ---------------------------------------------------------------- el hilo

#[derive(Default)]
struct Ctl {
    mode: Mode,
    display: bool,
    busy: bool,
    quit: bool,
}

#[derive(Default)]
struct Inner {
    ctl: Mutex<Ctl>,
    wake: Condvar,
    active: AtomicBool,
    error: Mutex<Option<String>>,
}

/// Dueño del inhibidor: un hilo que lo toma o lo suelta según el modo, si hay agentes trabajando
/// y si hay activadores cerca (`upcoming`, lo escribe el programador).
pub struct Keeper {
    inner: Arc<Inner>,
    upcoming: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Keeper {
    pub fn start(upcoming: Arc<AtomicBool>) -> Keeper {
        let inner = Arc::new(Inner::default());
        let (i, up) = (inner.clone(), upcoming.clone());
        let thread = std::thread::Builder::new().name("nictalope-awake".into()).spawn(move || run(i, up)).ok();
        Keeper { inner, upcoming, thread }
    }

    pub fn set(&self, mode: Mode, display: bool) {
        let mut c = self.inner.ctl.lock().unwrap_or_else(|e| e.into_inner());
        if c.mode != mode || c.display != display {
            c.mode = mode;
            c.display = display;
            self.inner.wake.notify_all();
        }
    }

    pub fn set_busy(&self, busy: bool) {
        let mut c = self.inner.ctl.lock().unwrap_or_else(|e| e.into_inner());
        if c.busy != busy {
            c.busy = busy;
            self.inner.wake.notify_all();
        }
    }

    pub fn active(&self) -> bool {
        self.inner.active.load(Ordering::Relaxed)
    }

    pub fn reason(&self) -> Option<Reason> {
        let c = self.inner.ctl.lock().unwrap_or_else(|e| e.into_inner());
        reason(c.mode, c.busy, self.upcoming.load(Ordering::Relaxed))
    }

    pub fn error(&self) -> Option<String> {
        self.inner.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Suelta el inhibidor y termina el hilo (al cerrar la app).
    pub fn shutdown(&mut self) {
        self.inner.ctl.lock().unwrap_or_else(|e| e.into_inner()).quit = true;
        self.inner.wake.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(inner: Arc<Inner>, upcoming: Arc<AtomicBool>) {
    let mut held: Option<(Inhibitor, bool)> = None;
    let mut failed_for: Option<(Mode, bool)> = None;
    let mut c = inner.ctl.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if c.quit {
            drop(held.take());
            inner.active.store(false, Ordering::Relaxed);
            return;
        }
        let want = wanted(c.mode, c.busy, upcoming.load(Ordering::Relaxed));
        let display = c.display;
        if !want || held.as_ref().is_some_and(|(_, d)| *d != display) {
            drop(held.take());
        }
        if want && held.is_none() && failed_for != Some((c.mode, display)) {
            match Inhibitor::acquire(display) {
                Ok(i) => {
                    held = Some((i, display));
                    failed_for = None;
                    *inner.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                Err(e) => {
                    // No se reintenta en cada vuelta: solo al cambiar el modo o la pantalla.
                    failed_for = Some((c.mode, display));
                    *inner.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                }
            }
        }
        if !want {
            failed_for = None;
        }
        inner.active.store(held.is_some(), Ordering::Relaxed);
        // Cada 20 s vuelve a mirar si hay activadores cerca; los cambios de modo lo despiertan antes.
        c = inner.wake.wait_timeout(c, Duration::from_secs(20)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_and_reasons() {
        assert_eq!(Mode::parse("ON"), Mode::On);
        assert_eq!(Mode::parse("auto"), Mode::Auto);
        assert_eq!(Mode::parse("nada"), Mode::Off);
        assert_eq!(Mode::Off.cycle().cycle().cycle(), Mode::Off);
        assert!(!wanted(Mode::Off, true, true));
        assert!(wanted(Mode::On, false, false));
        assert!(!wanted(Mode::Auto, false, false));
        assert!(wanted(Mode::Auto, true, false));
        assert!(wanted(Mode::Auto, false, true));
        assert_eq!(reason(Mode::Auto, true, true), Some(Reason::Agents));
        assert_eq!(reason(Mode::Auto, false, true), Some(Reason::Schedule));
        assert_eq!(reason(Mode::On, false, false), Some(Reason::Always));
    }

    #[test]
    fn config_defaults() {
        let c: AwakeConfig = toml::from_str("").unwrap();
        assert_eq!(c, AwakeConfig::default());
        assert_eq!(Mode::parse(&c.mode), Mode::Off);
    }
}
