//! Modo despierto: que el equipo no se duerma mientras los agentes trabajan solos (o hay un
//! activador programado cerca). Evita el reposo del sistema; la pantalla, solo si se pide.
//!
//! - macOS: una aserción de IOKit (`PreventUserIdleSystemSleep`, y `PreventUserIdleDisplaySleep`
//!   con `display`). Es del proceso: si nictalope muere, el sistema la suelta solo. Se ve con
//!   `pmset -g assertions`.
//! - Windows: `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` en un hilo propio que
//!   vive lo que la app (el estado es del hilo y se va con el proceso).
//! - Linux: `systemd-inhibit --what=idle:sleep --mode=block … sh -c 'read _'`, con la entrada del
//!   `sh` por una tubería de nictalope: al soltar el bloqueo (o si la app muere) se cierra la tubería,
//!   el `read` termina y `systemd-inhibit` con él; no queda nada huérfano. `idle` frena el reposo por
//!   inactividad de logind y `sleep` el reposo en sí, venga de donde venga (GNOME/KDE lo piden por
//!   logind): el menú de suspender avisa que nictalope lo impide (se puede forzar). Si logind no deja
//!   bloquear `sleep` (polkit), se cae a solo `idle`. Si `systemd-inhibit` muere al arrancar (sin
//!   logind, busybox) o después, el indicador no se muestra activo y se ve el error.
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
    holder: holder::Holder,
}

/// Un proceso que vive mientras nictalope le tenga abierta la entrada (una tubería): al cerrarla, o
/// si nictalope muere, el proceso lee el fin de archivo y termina. Lo usa el inhibidor de Linux.
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod holder {
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::time::{Duration, Instant};

    /// Cuánto se mira, al arrancar, que no muera de una (sin logind, sin permiso).
    const STARTUP_CHECK: Duration = Duration::from_millis(300);

    pub struct Holder {
        child: Child,
        stdin: Option<ChildStdin>,
    }

    pub fn spawn(program: &str, args: &[String]) -> Result<Holder, String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        let stdin = child.stdin.take();
        let until = Instant::now() + STARTUP_CHECK;
        while Instant::now() < until {
            if let Ok(Some(status)) = child.try_wait() {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                let err = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
                return Err(format!("{program} terminó al arrancar ({status}) {err}").trim().to_string());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Lo que escriba después no se lee: se cierra para que no se llene la tubería.
        drop(child.stderr.take());
        Ok(Holder { child, stdin })
    }

    impl Holder {
        pub fn alive(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(None))
        }

        #[cfg(test)]
        pub fn id(&self) -> u32 {
            self.child.id()
        }
    }

    impl Drop for Holder {
        fn drop(&mut self) {
            // Fin de archivo: el `read` termina y el proceso sale solo.
            drop(self.stdin.take());
            let until = Instant::now() + Duration::from_secs(1);
            while Instant::now() < until {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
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
            // `idle` cubre el reposo automático (y en la mayoría de los escritorios, el apagado de
            // pantalla); `sleep`, el reposo pedido por el escritorio. Ver la nota del módulo.
            let _ = display;
            let args = |what: &str| -> Vec<String> {
                [&format!("--what={what}"), "--who=nictalope", &format!("--why={WHY}"), "--mode=block", "sh", "-c", "read _"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            };
            let holder = holder::spawn("systemd-inhibit", &args("idle:sleep"))
                .or_else(|_| holder::spawn("systemd-inhibit", &args("idle")))?;
            Ok(Inhibitor { holder })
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
        // Linux: soltar el `Holder` cierra la tubería y espera al proceso.
    }
}

impl Inhibitor {
    /// Sigue en pie (en Linux, `systemd-inhibit` puede morir: logind reiniciado, alguien lo mató).
    pub fn alive(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.holder.alive()
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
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
        if held.as_mut().is_some_and(|(i, _)| !i.alive()) {
            held = None;
            failed_for = Some((c.mode, display));
            *inner.error.lock().unwrap_or_else(|e| e.into_inner()) = Some("el bloqueo del reposo se cerró solo".into());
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

    /// El mecanismo del inhibidor de Linux: vive mientras la tubería esté abierta, muere al soltarlo
    /// (sin huérfanos) y, si muere al arrancar, es un error (el indicador no se muestra activo).
    #[cfg(unix)]
    #[test]
    fn holder_lives_while_the_pipe_is_open() {
        let args = |s: &str| vec!["-c".to_string(), s.to_string()];
        let mut h = holder::spawn("sh", &args("read _")).unwrap();
        assert!(h.alive());
        let pid = h.id() as i32;
        drop(h);
        // Seguro: solo pregunta si el proceso existe.
        let gone = unsafe { libc::kill(pid, 0) } != 0;
        assert!(gone, "el proceso sigue vivo tras soltar el bloqueo");
        let err = holder::spawn("sh", &args("echo 'sin logind' >&2; exit 3")).err().unwrap();
        assert!(err.contains("sin logind"), "{err}");
    }

    #[test]
    fn config_defaults() {
        let c: AwakeConfig = toml::from_str("").unwrap();
        assert_eq!(c, AwakeConfig::default());
        assert_eq!(Mode::parse(&c.mode), Mode::Off);
    }
}
