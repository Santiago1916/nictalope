//! Visor de navegador local por Chrome DevTools Protocol (CDP), sin ventana externa ni WebView pesado.
//!
//! Sirve dos casos con la misma pieza:
//! - **Agentes con Playwright MCP (`--headless`):** cuando un proceso hijo del panel abre un puerto
//!   CDP en `127.0.0.1`, nictalope lo detecta en segundo plano y muestra la página en vivo en un
//!   panel dividido (`Page.startScreencast`), reenviando clics, rueda y teclado por CDP.
//! - **Uso directo (`Playwright: tests con UI`, `show-report` o `localhost:PUERTO`):** si el panel
//!   todavía no tiene un navegador headless propio, nictalope lanza Chrome/Chromium/Edge del sistema
//!   en modo `--headless=new` con un perfil temporal y lo cierra al cerrar el panel (0 MB en reposo).
//!
//! En el navegador propio los cuadros llegan a la densidad de la pantalla (nítidos en Retina) y el
//! agente de usuario no dice «HeadlessChrome». En el de un agente no se toca nada de la página (ni
//! su tamaño): solo se mira y se le reenvía la entrada.

use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::Message;

use crate::design_pick::{self, Picked, Reply};
use crate::layout::PaneId;
use crate::waker::Waker;

/// Tope de píxeles por cuadro recibido del screencast (defensa ante respuestas corruptas).
const MAX_FRAME_PIXELS: u64 = 4_096 * 4_096;
/// Tamaño de la página (en puntos CSS) que se le pide al navegador propio.
const MIN_VIEWPORT: (u32, u32) = (320, 200);
const MAX_VIEWPORT: (u32, u32) = (1920, 1400);
/// Calidad JPEG del screencast: ~4 veces menos datos que PNG con el texto todavía limpio.
const JPEG_QUALITY: u8 = 80;
/// Sin clics ni teclas en el último segundo, como mucho ~30 cuadros por segundo: cada cuadro repinta
/// la ventana entera. Interactuando, los que mande el navegador.
const IDLE_FRAME_GAP: Duration = Duration::from_millis(33);
const INTERACTION_WINDOW: Duration = Duration::from_secs(1);
/// Lo que espera la lectura del socket cuando no hay nada pendiente.
const READ_WAIT: Duration = Duration::from_millis(35);
/// Dos clics cuentan como doble (y tres como triple) si llegan así de juntos y de cerca.
pub const MULTI_CLICK_TIME: Duration = Duration::from_millis(500);
pub const MULTI_CLICK_DIST: f32 = 5.0;

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct BrowserConfig {
    /// Activa el visor integrado por CDP y la detección de sesiones headless de Playwright.
    pub enabled: bool,
    /// Abre automáticamente el panel lateral cuando un agente levanta un navegador CDP en un panel.
    pub auto_open: bool,
    /// Dónde acoplar el visor: `"right"` o `"bottom"`.
    pub dock: String,
    /// Ancho (o alto si va abajo) inicial del panel dividido.
    pub size: f32,
    /// «Elegir elemento» (⌘⇧C): clic en un elemento de la página y mandárselo al agente con lo que
    /// hay que cambiar. Ver design_pick.rs.
    pub design_mode: bool,
}

impl Default for BrowserConfig {
    fn default() -> Self {
        Self { enabled: true, auto_open: true, dock: "right".into(), size: 540.0, design_mode: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dock {
    Right,
    Bottom,
}

impl Dock {
    pub fn from_cfg(s: &str) -> Self {
        if s.eq_ignore_ascii_case("bottom") { Self::Bottom } else { Self::Right }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Right => Self::Bottom,
            Self::Bottom => Self::Right,
        }
    }
}

/// Pestaña abierta en el navegador remoto (`/json/list`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageTab {
    pub id: String,
    pub title: String,
    pub url: String,
    pub ws_url: String,
}

/// Último cuadro decodificado listo para subir a textura en `egui`.
pub struct Frame {
    pub seq: u64,
    pub w: usize,
    pub h: usize,
    pub css_w: f32,
    pub css_h: f32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct StatusSnap {
    pub port: Option<u16>,
    pub tabs: Vec<PageTab>,
    pub active_tab: Option<String>,
    pub current_url: String,
    pub current_title: String,
    pub connecting: bool,
    pub managed: bool,
    pub error: Option<String>,
}

/// Un `alert`, `confirm`, `prompt` o `beforeunload` de la página: la página queda detenida hasta
/// que se conteste.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsDialog {
    /// Cuenta los diálogos de la sesión: dos `alert` iguales seguidos son dos diálogos.
    pub seq: u64,
    /// `alert`, `confirm`, `prompt` o `beforeunload`.
    pub kind: String,
    pub message: String,
    pub default_prompt: String,
}

pub struct Shared {
    pub status: StatusSnap,
    pub frame: Option<Frame>,
    pub dialog: Option<JsDialog>,
    /// Lo seleccionado en la página tras un ⌘C/⌘X, para el portapapeles.
    pub copied: Option<String>,
    /// El elemento elegido con [`Cmd::PickAt`], o la clave i18n de por qué no se pudo.
    pub picked: Option<Result<Picked, &'static str>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            status: StatusSnap { connecting: true, ..Default::default() },
            frame: None,
            dialog: None,
            copied: None,
            picked: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum MouseKind {
    Moved,
    Pressed,
    Released,
    Wheel { dx: f32, dy: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseBtn {
    None,
    Left,
    Middle,
    Right,
}

impl MouseBtn {
    fn cdp_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }

    /// El bit de `buttons` en CDP (y en `MouseEvent.buttons`).
    pub fn bit(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

/// Cuenta los clics seguidos del mismo botón (doble y triple clic). CDP necesita el mismo
/// `clickCount` al apretar y al soltar: con 1 al apretar y 2 al soltar no hay `dblclick`.
#[derive(Default)]
pub struct ClickCounter {
    last: Option<(Instant, egui::Pos2, MouseBtn)>,
    count: u8,
}

impl ClickCounter {
    /// Un botón apretado en `pos`: cuántos clics seguidos lleva (1, 2, 3…).
    pub fn press(&mut self, now: Instant, pos: egui::Pos2, btn: MouseBtn) -> u8 {
        let again = self.last.is_some_and(|(at, p, b)| {
            b == btn && now.saturating_duration_since(at) <= MULTI_CLICK_TIME && p.distance(pos) <= MULTI_CLICK_DIST
        });
        self.count = if again { self.count.saturating_add(1) } else { 1 };
        self.last = Some((now, pos, btn));
        self.count
    }

    /// El conteo del último apretón, para soltar con el mismo.
    pub fn count(&self) -> u8 {
        self.count.max(1)
    }
}

/// Una tecla para `Input.dispatchKeyEvent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// `KeyboardEvent.key`: el carácter que escribe (`"a"`, `"@"`, `"ñ"`) o el nombre (`"Enter"`).
    pub key: String,
    /// `KeyboardEvent.code`: la tecla física (`"KeyA"`, `"Digit2"`).
    pub code: &'static str,
    pub vk: i32,
    /// El texto que inserta, si inserta algo.
    pub text: Option<String>,
    pub modifiers: i32,
    /// Comandos de edición de macOS (`selectAll`, `undo`…): sin ellos el navegador headless de
    /// macOS no hace ⌘A ni ⌘Z.
    pub commands: Vec<&'static str>,
    pub repeat: bool,
}

/// Lo que el teclado le hace a la página, traducido de los eventos de egui de un cuadro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOp {
    Down(egui::Key, KeyEvent),
    Up(egui::Key, KeyEvent),
    /// Texto sin tecla (un pegado, lo que compuso un método de entrada).
    Text(String),
    /// Copiar lo seleccionado en la página al portapapeles.
    CopySelection,
}

pub enum Cmd {
    Navigate(String),
    Reload,
    Back,
    Forward,
    SelectTab(String),
    NewTab(String),
    CloseTab(String),
    /// Tamaño del panel en puntos.
    Viewport(u32, u32),
    /// `buttons`: los botones que siguen apretados (bits de [`MouseBtn::bit`]).
    Mouse {
        kind: MouseKind,
        x: f32,
        y: f32,
        button: MouseBtn,
        buttons: u8,
        clicks: u8,
        modifiers: i32,
    },
    Key {
        down: bool,
        ev: KeyEvent,
    },
    InsertText(String),
    CopySelection,
    /// Contestar el diálogo abierto (`prompt` lleva el texto).
    Dialog {
        accept: bool,
        prompt: Option<String>,
    },
    /// Modo de elegir un elemento («Design Mode»): el puntero resalta en vez de llegar a la página.
    PickMode(bool),
    /// El puntero en (x, y) de la página (píxeles CSS) con el modo de elegir encendido.
    PickHover(f32, f32),
    /// Elegir el elemento en (x, y): el resultado queda en [`Shared::picked`].
    PickAt(f32, f32),
}

pub enum Source {
    /// Conectarse a un puerto CDP ya abierto (p. ej. `@playwright/mcp --headless`).
    Attach(u16),
    /// Lanzar un navegador headless propio de nictalope apuntando a `url`.
    Managed { initial_url: String },
}

/// Lo que lee el hilo de la página para pasar al portapapeles: el texto seleccionado (o el de la
/// selección de un campo de texto, que `getSelection` no ve). Las contraseñas no se copian.
const SELECTION_JS: &str = "(() => { const a = document.activeElement; \
    if (a && typeof a.selectionStart === 'number' && a.type !== 'password' && (a.tagName === 'TEXTAREA' || a.tagName === 'INPUT')) \
    return a.value.slice(a.selectionStart, a.selectionEnd); \
    return String(getSelection()); })()";

pub struct Session {
    tx: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    pub shared: Arc<Mutex<Shared>>,
    /// The Chromium nictalope launched, once it runs. The session kills it, not its thread: when the
    /// app quits, the process ends before that thread sees `stop`, and Chromium and its profile
    /// would stay behind.
    managed: Arc<Mutex<Option<ManagedProc>>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Killing it and deleting its profile (~100 ms for a used one) runs on a thread of its own,
        // off the UI thread. On quit, `shutdown` does it before returning.
        if let Some(p) = self.take_managed() {
            let _ = std::thread::Builder::new().name("nictalope-cdp-close".into()).spawn(move || drop(p));
        }
    }
}

impl Session {
    /// `scale`: píxeles por punto de la ventana (2 en Retina), para pedir cuadros nítidos.
    pub fn spawn(source: Source, scale: f32, wake: Waker) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let managed = Arc::new(Mutex::new(None));
        let (stop2, shared2, managed2) = (stop.clone(), shared.clone(), managed.clone());
        let scale = normalize_scale(scale);
        let _ = std::thread::Builder::new()
            .name("nictalope-cdp".into())
            .spawn(move || session_loop(source, scale, rx, stop2, shared2, managed2, wake));
        Self { tx, stop, shared, managed }
    }

    /// Stops the session and hands over its Chromium. `stop` is set with the slot locked, so a
    /// Chromium that is still being launched is either here already or killed by the launcher.
    fn take_managed(&self) -> Option<ManagedProc> {
        let mut slot = self.managed.lock().unwrap_or_else(|p| p.into_inner());
        self.stop.store(true, Ordering::Relaxed);
        slot.take()
    }

    /// On quit: kills nictalope's Chromium and deletes its profile before returning.
    pub fn shutdown(self) {
        drop(self.take_managed());
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
}

// ------------------------------------------------------------------ detector de puertos CDP

#[derive(Default)]
struct ProbeInbox {
    panes: Vec<(PaneId, Vec<u16>)>,
}

/// Descubre en segundo plano cuáles de los puertos TCP de cada panel hablan CDP (`/json/version`).
pub struct PortProbe {
    inbox: Arc<Mutex<ProbeInbox>>,
    found: Arc<Mutex<HashMap<PaneId, u16>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for PortProbe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl PortProbe {
    pub fn spawn(wake: Waker) -> Self {
        let inbox = Arc::new(Mutex::new(ProbeInbox::default()));
        let found = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (i2, f2, s2) = (inbox.clone(), found.clone(), stop.clone());
        let _ = std::thread::Builder::new().name("nictalope-cdp-probe".into()).spawn(move || probe_loop(i2, f2, s2, wake));
        Self { inbox, found, stop }
    }

    pub fn update(&self, panes: Vec<(PaneId, Vec<u16>)>) {
        if let Ok(mut g) = self.inbox.lock() {
            g.panes = panes;
        }
    }

    pub fn cdp_ports(&self) -> HashMap<PaneId, u16> {
        self.found.lock().map(|m| m.clone()).unwrap_or_default()
    }
}

fn probe_loop(inbox: Arc<Mutex<ProbeInbox>>, found: Arc<Mutex<HashMap<PaneId, u16>>>, stop: Arc<AtomicBool>, wake: Waker) {
    let mut known: HashMap<u16, bool> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let panes = inbox.lock().map(|g| g.panes.clone()).unwrap_or_default();
        let active_ports: HashSet<u16> = panes.iter().flat_map(|(_, ps)| ps.iter().copied()).collect();
        known.retain(|p, _| active_ports.contains(p));
        if known.len() > 512 {
            known.clear();
        }
        for &port in &active_ports {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            known.entry(port).or_insert_with(|| probe_cdp_port(port));
        }
        let mut map = HashMap::new();
        for (pane, ps) in &panes {
            if let Some(&p) = ps.iter().find(|p| known.get(p).copied().unwrap_or(false)) {
                map.insert(*pane, p);
            }
        }
        let changed = found.lock().map(|mut g| {
            let diff = *g != map;
            if diff {
                *g = map;
            }
            diff
        });
        if changed.unwrap_or(false) {
            wake();
        }
        for _ in 0..8 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

pub fn is_cdp_version_json(body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(body) else { return false };
    v.get("webSocketDebuggerUrl").and_then(Value::as_str).is_some_and(|u| u.starts_with("ws://"))
        && v.get("Browser").and_then(Value::as_str).is_some()
}

fn probe_cdp_port(port: u16) -> bool {
    http_get_local(port, "/json/version", Duration::from_millis(180)).is_some_and(|body| is_cdp_version_json(&body))
}

// ------------------------------------------------------------------ navegador gestionado

struct ManagedProc {
    child: Child,
    profile_dir: PathBuf,
}

impl Drop for ManagedProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile_dir);
    }
}

/// Busca un navegador basado en Chromium instalado en el sistema (o en la caché de Playwright).
pub fn find_browser_binary() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("NICTALOPE_BROWSER_BIN") {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let fixed = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ];
        for c in fixed {
            let p = PathBuf::from(c);
            if p.is_file() {
                return Some(p);
            }
        }
        if let Some(home) = dirs::home_dir()
            && let Ok(rd) = std::fs::read_dir(home.join("Library/Caches/ms-playwright"))
        {
            for e in rd.flatten() {
                let p = e.path();
                for sub in [
                    "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
                    "chrome-mac/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
                    "chrome-headless-shell-mac-arm64/chrome-headless-shell",
                ] {
                    let bin = p.join(sub);
                    if bin.is_file() {
                        return Some(bin);
                    }
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
            if let Ok(base) = std::env::var(env_key) {
                let base = PathBuf::from(base);
                for rel in [
                    "Google\\Chrome\\Application\\chrome.exe",
                    "Chromium\\Application\\chrome.exe",
                    "BraveSoftware\\Brave-Browser\\Application\\brave.exe",
                    "Microsoft\\Edge\\Application\\msedge.exe",
                ] {
                    let bin = base.join(rel);
                    if bin.is_file() {
                        return Some(bin);
                    }
                }
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(path_var) = std::env::var("PATH") {
            for name in
                ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "brave-browser", "microsoft-edge"]
            {
                for dir in std::env::split_paths(&path_var) {
                    let bin = dir.join(name);
                    if bin.is_file() {
                        return Some(bin);
                    }
                }
            }
        }
    }
    None
}

pub fn parse_devtools_active_port(contents: &str) -> Option<u16> {
    contents.lines().next()?.trim().parse::<u16>().ok().filter(|p| *p > 0)
}

/// Launches nictalope's own headless Chromium into `slot` and waits for its DevTools port. It
/// starts on a blank page: the first URL loads once the user agent is fixed (see `session_loop`).
fn spawn_managed_browser(scale: f32, stop: &AtomicBool, slot: &Mutex<Option<ManagedProc>>) -> Result<u16, String> {
    let Some(bin) = find_browser_binary() else {
        return Err("browser.err_no_chrome".into());
    };
    let profile_dir = std::env::temp_dir().join(format!("nictalope-cdp-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&profile_dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&profile_dir, std::fs::Permissions::from_mode(0o700));
    }
    let mut cmd = Command::new(&bin);
    cmd.args([
        "--headless=new",
        "--remote-debugging-port=0",
        "--remote-debugging-address=127.0.0.1",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-sync",
        "--window-size=1280,800",
    ])
    // The screencast never comes sharper than the window's own scale; the emulated one alone
    // still gives 1x frames.
    .arg(format!("--force-device-scale-factor={scale}"))
    .arg(format!("--user-data-dir={}", profile_dir.display()))
    .arg("about:blank")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let child = cmd.spawn().map_err(|e| format!("{}: {e}", bin.display()))?;
    let proc = ManagedProc { child, profile_dir: profile_dir.clone() };
    {
        let mut slot = slot.lock().unwrap_or_else(|p| p.into_inner());
        // The session was dropped while this launched: it already took the (empty) slot.
        if stop.load(Ordering::Relaxed) {
            drop(proc);
            return Err("stopped".into());
        }
        *slot = Some(proc);
    }
    let port_file = profile_dir.join("DevToolsActivePort");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        if let Ok(txt) = std::fs::read_to_string(&port_file)
            && let Some(port) = parse_devtools_active_port(&txt)
            && probe_cdp_port(port)
        {
            return Ok(port);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    Err("browser.err_timeout".into())
}

// ------------------------------------------------------------------ bucle CDP

/// Píxeles por punto razonables para pedir cuadros (de 1 a 3, en cuartos: 1.25, 1.5, 2…).
pub fn normalize_scale(scale: f32) -> f32 {
    if scale.is_finite() { ((scale * 4.0).round() / 4.0).clamp(1.0, 3.0) } else { 1.0 }
}

/// El tamaño de página (puntos CSS) que se le pide al navegador propio para un panel de `w`×`h`.
pub fn clamp_viewport(w: u32, h: u32) -> (u32, u32) {
    (w.clamp(MIN_VIEWPORT.0, MAX_VIEWPORT.0), h.clamp(MIN_VIEWPORT.1, MAX_VIEWPORT.1))
}

/// El agente de usuario de `/json/version` sin «Headless» (`HeadlessChrome/…` → `Chrome/…`), o
/// `None` si ya no lo decía.
pub fn headful_user_agent(version_json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(version_json).ok()?;
    let ua = v.get("User-Agent")?.as_str()?;
    ua.contains("Headless").then(|| ua.replace("Headless", ""))
}

/// El texto de un diálogo de la página, sin caracteres de control (salvo saltos de línea) y con tope.
fn dialog_text(s: &str) -> String {
    s.chars().filter(|c| *c == '\n' || !c.is_control()).take(2_000).collect()
}

fn session_loop(
    source: Source,
    scale: f32,
    rx: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    managed: Arc<Mutex<Option<ManagedProc>>>,
    wake: Waker,
) {
    // Whatever Chromium is still in the slot when this thread ends (it gave up, or lost its port).
    let close = || drop(managed.lock().unwrap_or_else(|p| p.into_inner()).take());
    let is_managed = matches!(source, Source::Managed { .. });
    // The first URL of nictalope's own browser loads once the user agent is fixed.
    let (port, mut pending_nav): (u16, Option<String>) = match source {
        Source::Attach(p) => (p, None),
        Source::Managed { initial_url } => match spawn_managed_browser(scale, &stop, &managed) {
            Ok(p) => (p, Some(normalize_url(&initial_url)).filter(|u| u != "about:blank")),
            Err(e) => {
                close();
                if let Ok(mut s) = shared.lock() {
                    s.status.connecting = false;
                    s.status.managed = true;
                    s.status.error = Some(e);
                }
                wake();
                return;
            }
        },
    };
    // Only nictalope's own browser: an agent's page is left exactly as the agent set it up.
    let user_agent = if is_managed {
        http_get_local(port, "/json/version", Duration::from_millis(400)).and_then(|b| headful_user_agent(&b))
    } else {
        None
    };
    if let Ok(mut s) = shared.lock() {
        s.status.port = Some(port);
        s.status.managed = is_managed;
    }
    wake();

    let mut ws: Option<tungstenite::WebSocket<TcpStream>> = None;
    let mut connected_tab: Option<String> = None;
    let mut desired_tab: Option<String> = None;
    let mut viewport: (u32, u32) = (1280, 800);
    let mut applied_viewport: Option<(u32, u32)> = None;
    let mut next_id: u64 = 1;
    let mut frame_seq: u64 = 0;
    let mut last_list = Instant::now() - Duration::from_secs(5);
    let mut last_input = Instant::now() - INTERACTION_WINDOW;
    // The ack of the last frame, held back while nobody interacts (Chrome sends the next frame
    // only after it): this is what caps an idle animation at ~30 frames per second.
    let mut pending_ack: Option<(i64, Instant)> = None;
    let mut copy_req: Option<u64> = None;
    // Elegir un elemento: el modo pedido y la secuencia de CDP en curso.
    let mut pick = design_pick::Flow::default();
    let mut pick_mode = false;
    let set_picked = |r: Result<Picked, &'static str>| {
        if let Ok(mut s) = shared.lock() {
            s.picked = Some(r);
        }
        wake();
    };
    let mut dialog_seq: u64 = 0;
    let set_dialog = |d: Option<JsDialog>| {
        if let Ok(mut s) = shared.lock()
            && s.dialog != d
        {
            s.dialog = d;
            drop(s);
            wake();
        }
    };

    while !stop.load(Ordering::Relaxed) {
        while let Ok(cmd) = rx.try_recv() {
            if matches!(cmd, Cmd::Mouse { .. } | Cmd::Key { .. } | Cmd::InsertText(_)) {
                last_input = Instant::now();
            }
            match cmd {
                Cmd::SelectTab(id) => {
                    if connected_tab.as_deref() != Some(id.as_str()) {
                        desired_tab = Some(id);
                        ws = None;
                        connected_tab = None;
                    }
                }
                Cmd::NewTab(url) => {
                    let target_url = normalize_url(&url);
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Target.createTarget", json!({ "url": target_url }));
                    } else {
                        let _ = http_put_or_get_new(port, &target_url);
                    }
                    last_list = Instant::now() - Duration::from_secs(5);
                }
                Cmd::CloseTab(id) => {
                    if valid_target_id(&id) {
                        let _ = http_get_local(port, &format!("/json/close/{id}"), Duration::from_millis(300));
                    }
                    if connected_tab.as_deref() == Some(id.as_str()) {
                        ws = None;
                        connected_tab = None;
                        desired_tab = None;
                    }
                    last_list = Instant::now() - Duration::from_secs(5);
                }
                Cmd::Navigate(raw) => {
                    let url = normalize_url(&raw);
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Page.navigate", json!({ "url": url }));
                    } else {
                        pending_nav = Some(url);
                    }
                }
                Cmd::Reload => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Page.reload", json!({}));
                    }
                }
                Cmd::Back => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Runtime.evaluate", json!({ "expression": "history.back()" }));
                    }
                }
                Cmd::Forward => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Runtime.evaluate", json!({ "expression": "history.forward()" }));
                    }
                }
                Cmd::Viewport(w, h) => viewport = clamp_viewport(w, h),
                Cmd::Mouse { kind, x, y, button, buttons, clicks, modifiers } => {
                    if let Some(sock) = ws.as_mut() {
                        let params = match kind {
                            MouseKind::Moved => json!({
                                "type": "mouseMoved",
                                "x": x,
                                "y": y,
                                "button": button.cdp_name(),
                                "buttons": buttons,
                                "modifiers": modifiers,
                            }),
                            MouseKind::Pressed | MouseKind::Released => json!({
                                "type": if matches!(kind, MouseKind::Pressed) { "mousePressed" } else { "mouseReleased" },
                                "x": x,
                                "y": y,
                                "button": button.cdp_name(),
                                "buttons": buttons,
                                "clickCount": clicks.max(1),
                                "modifiers": modifiers,
                            }),
                            MouseKind::Wheel { dx, dy } => json!({
                                "type": "mouseWheel",
                                "x": x,
                                "y": y,
                                "deltaX": dx,
                                "deltaY": dy,
                                "modifiers": modifiers,
                            }),
                        };
                        send_cdp(sock, &mut next_id, "Input.dispatchMouseEvent", params);
                    }
                }
                Cmd::Key { down, ev } => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Input.dispatchKeyEvent", key_event_params(down, &ev));
                    }
                }
                Cmd::InsertText(text) => {
                    if let Some(sock) = ws.as_mut() {
                        send_cdp(sock, &mut next_id, "Input.insertText", json!({ "text": text }));
                    }
                }
                Cmd::CopySelection => {
                    if let Some(sock) = ws.as_mut() {
                        copy_req = Some(send_cdp(
                            sock,
                            &mut next_id,
                            "Runtime.evaluate",
                            json!({ "expression": SELECTION_JS, "returnByValue": true }),
                        ));
                    }
                }
                Cmd::Dialog { accept, prompt } => {
                    if let Some(sock) = ws.as_mut() {
                        let mut params = json!({ "accept": accept });
                        if let Some(p) = prompt {
                            params["promptText"] = Value::String(p);
                        }
                        send_cdp(sock, &mut next_id, "Page.handleJavaScriptDialog", params);
                    }
                    set_dialog(None);
                }
                Cmd::PickMode(on) => {
                    pick_mode = on;
                    if let Some(sock) = ws.as_mut() {
                        let mut send = |m: &str, p: Value| send_cdp(sock, &mut next_id, m, p);
                        if on {
                            pick.begin(&mut send);
                        } else {
                            pick.end(&mut send);
                        }
                    }
                }
                Cmd::PickHover(x, y) => {
                    if let Some(sock) = ws.as_mut() {
                        pick.hover(x, y, &mut |m: &str, p: Value| send_cdp(sock, &mut next_id, m, p));
                    }
                }
                Cmd::PickAt(x, y) => {
                    pick_mode = false;
                    match ws.as_mut() {
                        Some(sock) => pick.pick_at(x, y, &mut |m: &str, p: Value| send_cdp(sock, &mut next_id, m, p)),
                        None => set_picked(Err("browser.pick_failed")),
                    }
                }
            }
        }

        // Refresca la lista de pestañas del navegador remoto cada 1.2 s o cuando no hay conexión activa.
        if ws.is_none() || last_list.elapsed() >= Duration::from_millis(1200) {
            last_list = Instant::now();
            match http_get_local(port, "/json/list", Duration::from_millis(350)).map(|b| parse_targets(&b)) {
                Some(tabs) => {
                    let chosen = desired_tab
                        .as_ref()
                        .and_then(|id| tabs.iter().find(|t| &t.id == id))
                        .or_else(|| connected_tab.as_ref().and_then(|id| tabs.iter().find(|t| &t.id == id)))
                        .or_else(|| tabs.iter().find(|t| t.url != "about:blank"))
                        .or_else(|| tabs.first())
                        .cloned();

                    if let Some(tab) = &chosen
                        && connected_tab.as_deref() != Some(tab.id.as_str())
                    {
                        ws = connect_ws(&tab.ws_url);
                        pending_ack = None;
                        copy_req = None;
                        set_dialog(None);
                        if pick.reset() {
                            set_picked(Err("browser.pick_failed"));
                        }
                        if let Some(sock) = ws.as_mut() {
                            connected_tab = Some(tab.id.clone());
                            desired_tab = Some(tab.id.clone());
                            send_cdp(sock, &mut next_id, "Page.enable", json!({}));
                            if pick_mode {
                                pick.begin(&mut |m: &str, p: Value| send_cdp(sock, &mut next_id, m, p));
                            }
                            // Una pestaña tapada por otra no manda cuadros. Solo en el navegador propio:
                            // al de un agente no se le cambia la pestaña visible.
                            if is_managed {
                                send_cdp(sock, &mut next_id, "Page.bringToFront", json!({}));
                            }
                            if let Some(ua) = &user_agent {
                                send_cdp(sock, &mut next_id, "Emulation.setUserAgentOverride", json!({ "userAgent": ua }));
                            }
                            apply_screencast(sock, &mut next_id, viewport, scale, is_managed);
                            applied_viewport = Some(viewport);
                            if let Some(url) = pending_nav.take() {
                                send_cdp(sock, &mut next_id, "Page.navigate", json!({ "url": url }));
                            }
                        }
                    }

                    if let Ok(mut s) = shared.lock() {
                        s.status.connecting = ws.is_none() && tabs.is_empty();
                        s.status.error = None;
                        if let Some(active) =
                            tabs.iter().find(|t| Some(t.id.as_str()) == connected_tab.as_deref()).or(chosen.as_ref())
                        {
                            s.status.active_tab = Some(active.id.clone());
                            s.status.current_url = active.url.clone();
                            s.status.current_title = active.title.clone();
                        }
                        s.status.tabs = tabs;
                    }
                    wake();
                }
                None => {
                    ws = None;
                    connected_tab = None;
                    pending_ack = None;
                    set_dialog(None);
                    if pick.reset() {
                        set_picked(Err("browser.pick_failed"));
                    }
                    if let Ok(mut s) = shared.lock() {
                        s.status.connecting = true;
                    }
                }
            }
        }

        if let Some(sock) = ws.as_mut() {
            if applied_viewport != Some(viewport) {
                apply_screencast(sock, &mut next_id, viewport, scale, is_managed);
                applied_viewport = Some(viewport);
            }
            if let Some((sid, due)) = pending_ack
                && Instant::now() >= due
            {
                send_cdp(sock, &mut next_id, "Page.screencastFrameAck", json!({ "sessionId": sid }));
                pending_ack = None;
            }
            // With an ack waiting, read only until it is due.
            let wait = pending_ack.map_or(READ_WAIT, |(_, due)| {
                due.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), READ_WAIT)
            });
            let _ = sock.get_ref().set_read_timeout(Some(wait));
            let mut broken = false;
            for _ in 0..8 {
                match sock.read() {
                    Ok(Message::Text(txt)) => {
                        let Ok(v) = serde_json::from_str::<Value>(txt.as_str()) else { continue };
                        if copy_req.is_some() && v.get("id").and_then(Value::as_u64) == copy_req {
                            copy_req = None;
                            if let Some(sel) = v.pointer("/result/result/value").and_then(Value::as_str)
                                && !sel.is_empty()
                                && let Ok(mut s) = shared.lock()
                            {
                                s.copied = Some(sel.to_string());
                                drop(s);
                                wake();
                            }
                            continue;
                        }
                        if let Some(id) = v.get("id").and_then(Value::as_u64) {
                            let mut send = |m: &str, p: Value| send_cdp(sock, &mut next_id, m, p);
                            if let Reply::Done(r) = pick.on_reply(id, &v, &mut send, &design_pick::save_shot) {
                                set_picked(r);
                                // La captura con `clip` mueve la vista un momento y el screencast se queda
                                // con ese cuadro: se reinicia para que llegue uno nuevo.
                                applied_viewport = None;
                            }
                            // Una respuesta no trae `method`: no hay nada más que mirar.
                            continue;
                        }
                        match v.get("method").and_then(Value::as_str) {
                            Some("Page.screencastFrame") => {
                                let sid = v.pointer("/params/sessionId").and_then(Value::as_i64);
                                if let Some(b64) = v.pointer("/params/data").and_then(Value::as_str)
                                    && let Some(bytes) = decode_base64(b64)
                                    && let Some((w, h, rgba)) = decode_frame(&bytes)
                                {
                                    let css = |key: &str, px: u32| {
                                        v.pointer(&format!("/params/metadata/{key}"))
                                            .and_then(Value::as_f64)
                                            .map(|x| x as f32)
                                            .filter(|x| *x > 1.0)
                                            .unwrap_or(px as f32)
                                    };
                                    let (css_w, css_h) = (css("deviceWidth", w), css("deviceHeight", h));
                                    frame_seq = frame_seq.wrapping_add(1);
                                    if let Ok(mut s) = shared.lock() {
                                        s.status.connecting = false;
                                        s.frame =
                                            Some(Frame { seq: frame_seq, w: w as usize, h: h as usize, css_w, css_h, rgba });
                                    }
                                    wake();
                                }
                                if let Some(sid) = sid {
                                    // Never leave a frame unacknowledged (Chrome would stop sending).
                                    if let Some((old, _)) = pending_ack.take() {
                                        send_cdp(sock, &mut next_id, "Page.screencastFrameAck", json!({ "sessionId": old }));
                                    }
                                    if last_input.elapsed() < INTERACTION_WINDOW {
                                        send_cdp(sock, &mut next_id, "Page.screencastFrameAck", json!({ "sessionId": sid }));
                                    } else {
                                        pending_ack = Some((sid, Instant::now() + IDLE_FRAME_GAP));
                                        break;
                                    }
                                }
                            }
                            Some("Page.frameNavigated") => {
                                if v.pointer("/params/frame/parentId").is_none()
                                    && let Some(u) = v.pointer("/params/frame/url").and_then(Value::as_str)
                                {
                                    if let Ok(mut s) = shared.lock() {
                                        s.status.current_url = u.to_string();
                                    }
                                    wake();
                                }
                            }
                            Some("Page.javascriptDialogOpening") => {
                                let p = |k: &str| v.pointer(&format!("/params/{k}")).and_then(Value::as_str).unwrap_or("");
                                dialog_seq += 1;
                                set_dialog(Some(JsDialog {
                                    seq: dialog_seq,
                                    kind: p("type").to_string(),
                                    message: dialog_text(p("message")),
                                    default_prompt: dialog_text(p("defaultPrompt")),
                                }));
                            }
                            Some("Page.javascriptDialogClosed") => set_dialog(None),
                            _ => {}
                        }
                    }
                    Ok(Message::Ping(p)) => {
                        let _ = sock.send(Message::Pong(p));
                    }
                    Ok(Message::Close(_)) => {
                        broken = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(ref e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                        break;
                    }
                    Err(_) => {
                        broken = true;
                        break;
                    }
                }
            }
            if broken {
                ws = None;
                connected_tab = None;
                pending_ack = None;
                set_dialog(None);
                if pick.reset() {
                    set_picked(Err("browser.pick_failed"));
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(80));
        }
    }
    close();
}

fn connect_ws(ws_url: &str) -> Option<tungstenite::WebSocket<TcpStream>> {
    let rest = ws_url.strip_prefix("ws://")?;
    let host_port = rest.split('/').next()?;
    let addr: SocketAddr = host_port.parse().ok()?;
    if !addr.ip().is_loopback() {
        return None;
    }
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    let (sock, _) = tungstenite::client(ws_url, stream).ok()?;
    let _ = sock.get_ref().set_read_timeout(Some(READ_WAIT));
    Some(sock)
}

/// Manda un comando CDP y devuelve su id (para reconocer la respuesta).
fn send_cdp(sock: &mut tungstenite::WebSocket<TcpStream>, next_id: &mut u64, method: &str, params: Value) -> u64 {
    let id = *next_id;
    *next_id += 1;
    let msg = json!({ "id": id, "method": method, "params": params }).to_string();
    let _ = sock.send(Message::Text(msg.into()));
    id
}

/// Los parámetros de `Input.dispatchKeyEvent` para apretar (`down`) o soltar una tecla.
pub fn key_event_params(down: bool, ev: &KeyEvent) -> Value {
    let kind = match (down, &ev.text) {
        (false, _) => "keyUp",
        (true, Some(_)) => "keyDown",
        (true, None) => "rawKeyDown",
    };
    let mut p = json!({
        "type": kind,
        "key": ev.key,
        "code": ev.code,
        "windowsVirtualKeyCode": ev.vk,
        "modifiers": ev.modifiers,
    });
    // En macOS, con `nativeVirtualKeyCode` el Chrome headless toma Esc, las flechas, Inicio/Fin,
    // RePág/AvPág y las F como atajos del navegador y abre `chrome://settings/help` al frente: la página
    // deja de mandar cuadros. Sin él la edición funciona igual (probado con Chrome 158).
    if !cfg!(target_os = "macos") {
        p["nativeVirtualKeyCode"] = json!(ev.vk);
    }
    if down {
        if let Some(t) = &ev.text {
            p["text"] = Value::String(t.clone());
            p["unmodifiedText"] = Value::String(t.clone());
        }
        if ev.repeat {
            p["autoRepeat"] = Value::Bool(true);
        }
        if !ev.commands.is_empty() {
            p["commands"] = json!(ev.commands);
        }
    }
    p
}

/// (Re)arranca el screencast para un panel de `w`×`h` puntos. Solo en el navegador propio se fija
/// el tamaño de la página y su densidad; en el de un agente se pide el cuadro escalado al panel.
fn apply_screencast(
    sock: &mut tungstenite::WebSocket<TcpStream>,
    next_id: &mut u64,
    (w, h): (u32, u32),
    scale: f32,
    emulate: bool,
) {
    send_cdp(sock, next_id, "Page.stopScreencast", json!({}));
    if emulate {
        send_cdp(
            sock,
            next_id,
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": w,
                "height": h,
                "deviceScaleFactor": scale,
                "mobile": false,
            }),
        );
    }
    send_cdp(
        sock,
        next_id,
        "Page.startScreencast",
        json!({
            "format": "jpeg",
            "quality": JPEG_QUALITY,
            "maxWidth": (w as f32 * scale).round() as u32,
            "maxHeight": (h as f32 * scale).round() as u32,
            "everyNthFrame": 1,
        }),
    );
}

// ------------------------------------------------------------------ utilidades HTTP / JSON / imagen

/// Un id de pestaña CDP solo puede llevar caracteres seguros de segmento de ruta (sin `/` ni `..`
/// ni saltos de línea que inyecten otra petición HTTP).
fn valid_target_id(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn http_get_local(port: u16, path: &str, timeout: Duration) -> Option<String> {
    http_req_local("GET", port, path, timeout)
}

fn http_put_or_get_new(port: u16, url: &str) -> Option<String> {
    let path = format!("/json/new?{}", percent_encode_query(url));
    http_req_local("PUT", port, &path, Duration::from_millis(400))
        .or_else(|| http_req_local("GET", port, &path, Duration::from_millis(400)))
}

fn http_req_local(method: &str, port: u16, path: &str, timeout: Duration) -> Option<String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout).ok()?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    let _ = (&mut stream).take(256 * 1024).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return None;
    }
    Some(body.to_string())
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn parse_targets(json_body: &str) -> Vec<PageTab> {
    let Ok(v) = serde_json::from_str::<Value>(json_body) else { return Vec::new() };
    let Some(arr) = v.as_array() else { return Vec::new() };
    arr.iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("page"))
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            let ws_url = item.get("webSocketDebuggerUrl")?.as_str()?.to_string();
            if !ws_url.starts_with("ws://127.0.0.1:") && !ws_url.starts_with("ws://localhost:") {
                return None;
            }
            let ws_url = ws_url.replacen("ws://localhost:", "ws://127.0.0.1:", 1);
            let title = item.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            let url = item.get("url").and_then(Value::as_str).unwrap_or("").to_string();
            Some(PageTab { id, title, url, ws_url })
        })
        .collect()
}

pub fn normalize_url(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return "about:blank".into();
    }
    if let Some(port_rest) = s.strip_prefix(':') {
        return format!("http://127.0.0.1:{port_rest}");
    }
    if s.starts_with("http://")
        || s.starts_with("https://")
        || s.starts_with("about:")
        || s.starts_with("data:")
        || s.starts_with("file://")
    {
        return s.to_string();
    }
    if s.starts_with("localhost") || s.starts_with("127.0.0.1") || s.starts_with("[::1]") {
        return format!("http://{s}");
    }
    let host_part = s.split('/').next().unwrap_or(s);
    if !s.contains(char::is_whitespace) && (host_part.contains('.') || host_part.contains(':')) {
        return format!("https://{s}");
    }
    format!("https://www.google.com/search?q={}", percent_encode_query(s))
}

pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk.len() > 2 && chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk.len() > 3 && chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

/// Un cuadro del screencast a RGBA: JPEG (lo que se pide) o PNG.
pub fn decode_frame(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.starts_with(&[0xFF, 0xD8]) { decode_jpeg_rgba(data) } else { decode_png_rgba(data) }
}

pub fn decode_jpeg_rgba(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA).set_max_width(4_096).set_max_height(4_096);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), opts);
    let rgba = dec.decode().ok()?;
    let info = dec.info()?;
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_FRAME_PIXELS {
        return None;
    }
    (rgba.len() == (w as usize) * (h as usize) * 4).then_some((w, h, rgba))
}

pub fn decode_png_rgba(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let limits = png::Limits { bytes: 64 * 1024 * 1024 };
    let mut dec = png::Decoder::new_with_limits(io::Cursor::new(data), limits);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let (w, h) = reader.info().size();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_FRAME_PIXELS {
        return None;
    }
    let size = reader.output_buffer_size()?;
    let mut buf = vec![0; size];
    let frame = reader.next_frame(&mut buf).ok()?;
    buf.truncate(frame.buffer_size());
    let px = (w as usize) * (h as usize);
    let rgba = match frame.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    (rgba.len() >= px * 4).then(|| {
        let mut out = rgba;
        out.truncate(px * 4);
        (w, h, out)
    })
}

/// Una tecla de `egui` en CDP: `(key, code, windowsVirtualKeyCode)`. `key` es el nombre de la
/// tecla o, si escribe, el carácter que escribe en un teclado de EE. UU. (sin Mayús).
pub fn egui_key_to_cdp(key: egui::Key) -> Option<(&'static str, &'static str, i32)> {
    use egui::Key as K;
    const LETTERS: [(&str, &str); 26] = [
        ("a", "KeyA"),
        ("b", "KeyB"),
        ("c", "KeyC"),
        ("d", "KeyD"),
        ("e", "KeyE"),
        ("f", "KeyF"),
        ("g", "KeyG"),
        ("h", "KeyH"),
        ("i", "KeyI"),
        ("j", "KeyJ"),
        ("k", "KeyK"),
        ("l", "KeyL"),
        ("m", "KeyM"),
        ("n", "KeyN"),
        ("o", "KeyO"),
        ("p", "KeyP"),
        ("q", "KeyQ"),
        ("r", "KeyR"),
        ("s", "KeyS"),
        ("t", "KeyT"),
        ("u", "KeyU"),
        ("v", "KeyV"),
        ("w", "KeyW"),
        ("x", "KeyX"),
        ("y", "KeyY"),
        ("z", "KeyZ"),
    ];
    const LETTER_KEYS: [egui::Key; 26] = [
        K::A,
        K::B,
        K::C,
        K::D,
        K::E,
        K::F,
        K::G,
        K::H,
        K::I,
        K::J,
        K::K,
        K::L,
        K::M,
        K::N,
        K::O,
        K::P,
        K::Q,
        K::R,
        K::S,
        K::T,
        K::U,
        K::V,
        K::W,
        K::X,
        K::Y,
        K::Z,
    ];
    const DIGITS: [(&str, &str); 10] = [
        ("0", "Digit0"),
        ("1", "Digit1"),
        ("2", "Digit2"),
        ("3", "Digit3"),
        ("4", "Digit4"),
        ("5", "Digit5"),
        ("6", "Digit6"),
        ("7", "Digit7"),
        ("8", "Digit8"),
        ("9", "Digit9"),
    ];
    const DIGIT_KEYS: [egui::Key; 10] =
        [K::Num0, K::Num1, K::Num2, K::Num3, K::Num4, K::Num5, K::Num6, K::Num7, K::Num8, K::Num9];
    const F_KEYS: [egui::Key; 24] = [
        K::F1,
        K::F2,
        K::F3,
        K::F4,
        K::F5,
        K::F6,
        K::F7,
        K::F8,
        K::F9,
        K::F10,
        K::F11,
        K::F12,
        K::F13,
        K::F14,
        K::F15,
        K::F16,
        K::F17,
        K::F18,
        K::F19,
        K::F20,
        K::F21,
        K::F22,
        K::F23,
        K::F24,
    ];
    const F_NAMES: [&str; 24] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18",
        "F19", "F20", "F21", "F22", "F23", "F24",
    ];
    if let Some(i) = LETTER_KEYS.iter().position(|k| *k == key) {
        return Some((LETTERS[i].0, LETTERS[i].1, 65 + i as i32));
    }
    if let Some(i) = DIGIT_KEYS.iter().position(|k| *k == key) {
        return Some((DIGITS[i].0, DIGITS[i].1, 48 + i as i32));
    }
    if let Some(i) = F_KEYS.iter().position(|k| *k == key) {
        return Some((F_NAMES[i], F_NAMES[i], 112 + i as i32));
    }
    Some(match key {
        K::Enter => ("Enter", "Enter", 13),
        K::Tab => ("Tab", "Tab", 9),
        K::Backspace => ("Backspace", "Backspace", 8),
        K::Delete => ("Delete", "Delete", 46),
        K::Insert => ("Insert", "Insert", 45),
        K::Escape => ("Escape", "Escape", 27),
        K::Space => (" ", "Space", 32),
        K::ArrowLeft => ("ArrowLeft", "ArrowLeft", 37),
        K::ArrowUp => ("ArrowUp", "ArrowUp", 38),
        K::ArrowRight => ("ArrowRight", "ArrowRight", 39),
        K::ArrowDown => ("ArrowDown", "ArrowDown", 40),
        K::Home => ("Home", "Home", 36),
        K::End => ("End", "End", 35),
        K::PageUp => ("PageUp", "PageUp", 33),
        K::PageDown => ("PageDown", "PageDown", 34),
        K::Minus => ("-", "Minus", 189),
        K::Equals => ("=", "Equal", 187),
        K::Plus => ("+", "Equal", 187),
        K::Comma => (",", "Comma", 188),
        K::Period => (".", "Period", 190),
        K::Slash => ("/", "Slash", 191),
        K::Questionmark => ("?", "Slash", 191),
        K::Backslash => ("\\", "Backslash", 220),
        K::Pipe => ("|", "Backslash", 220),
        K::Semicolon => (";", "Semicolon", 186),
        K::Colon => (":", "Semicolon", 186),
        K::Quote => ("'", "Quote", 222),
        K::OpenBracket => ("[", "BracketLeft", 219),
        K::OpenCurlyBracket => ("{", "BracketLeft", 219),
        K::CloseBracket => ("]", "BracketRight", 221),
        K::CloseCurlyBracket => ("}", "BracketRight", 221),
        K::Backtick => ("`", "Backquote", 192),
        K::Exclamationmark => ("!", "Digit1", 49),
        _ => return None,
    })
}

pub fn cdp_modifiers(m: egui::Modifiers) -> i32 {
    let mut bits = 0;
    if m.alt {
        bits |= 1;
    }
    if m.ctrl {
        bits |= 2;
    }
    if m.mac_cmd {
        bits |= 4;
    }
    if m.shift {
        bits |= 8;
    }
    bits
}

/// Los comandos de edición de macOS para una tecla con sus modificadores (los de AppKit). El
/// navegador headless de macOS no los saca solo: sin `selectAll` ⌘A no selecciona nada. Las teclas
/// sin modificadores que ya funcionan solas (Backspace, flechas) no llevan.
pub fn mac_commands(key: egui::Key, m: egui::Modifiers) -> Vec<&'static str> {
    use egui::Key as K;
    let (shift, alt, cmd) = (m.shift, m.alt, m.mac_cmd || m.command);
    if m.ctrl {
        return Vec::new();
    }
    let one = |c: &'static str| vec![c];
    match (key, cmd, alt, shift) {
        (K::A, true, false, false) => one("selectAll"),
        (K::C, true, false, false) => one("copy"),
        (K::X, true, false, false) => one("cut"),
        (K::V, true, false, false) => one("paste"),
        (K::Z, true, false, false) => one("undo"),
        (K::Z, true, false, true) => one("redo"),
        (K::Backspace, false, true, false) => one("deleteWordBackward"),
        (K::Backspace, true, false, false) => one("deleteToBeginningOfLine"),
        (K::Delete, false, true, false) => one("deleteWordForward"),
        (K::Delete, true, false, false) => one("deleteToEndOfLine"),
        (K::ArrowLeft, false, false, true) => one("moveLeftAndModifySelection"),
        (K::ArrowLeft, false, true, false) => one("moveWordLeft"),
        (K::ArrowLeft, false, true, true) => one("moveWordLeftAndModifySelection"),
        (K::ArrowLeft, true, false, false) => one("moveToLeftEndOfLine"),
        (K::ArrowLeft, true, false, true) => one("moveToLeftEndOfLineAndModifySelection"),
        (K::ArrowRight, false, false, true) => one("moveRightAndModifySelection"),
        (K::ArrowRight, false, true, false) => one("moveWordRight"),
        (K::ArrowRight, false, true, true) => one("moveWordRightAndModifySelection"),
        (K::ArrowRight, true, false, false) => one("moveToRightEndOfLine"),
        (K::ArrowRight, true, false, true) => one("moveToRightEndOfLineAndModifySelection"),
        (K::ArrowUp, false, false, true) => one("moveUpAndModifySelection"),
        (K::ArrowUp, false, true, false) => vec!["moveBackward", "moveToBeginningOfParagraph"],
        (K::ArrowUp, true, false, false) => one("moveToBeginningOfDocument"),
        (K::ArrowUp, true, false, true) => one("moveToBeginningOfDocumentAndModifySelection"),
        (K::ArrowDown, false, false, true) => one("moveDownAndModifySelection"),
        (K::ArrowDown, false, true, false) => vec!["moveForward", "moveToEndOfParagraph"],
        (K::ArrowDown, true, false, false) => one("moveToEndOfDocument"),
        (K::ArrowDown, true, false, true) => one("moveToEndOfDocumentAndModifySelection"),
        (K::Home, false, false, true) => one("moveToBeginningOfDocumentAndModifySelection"),
        (K::End, false, false, true) => one("moveToEndOfDocumentAndModifySelection"),
        _ => Vec::new(),
    }
}

/// Una tecla de egui (más el texto que escribió, si escribió) como evento CDP.
fn key_event(
    key: egui::Key,
    physical: Option<egui::Key>,
    text: Option<String>,
    m: egui::Modifiers,
    repeat: bool,
    is_mac: bool,
) -> Option<KeyEvent> {
    let (name, code, vk) = egui_key_to_cdp(key)?;
    // La tecla física da `code` (en un teclado español, «ñ» está donde «;» en uno de EE. UU.).
    let (code, vk) = physical.and_then(egui_key_to_cdp).map_or((code, vk), |(_, c, v)| (c, v));
    let key_name = match &text {
        Some(t) if !t.is_empty() && t != "\r" => t.clone(),
        _ if name.len() == 1 && m.shift => name.to_uppercase(),
        _ => name.to_string(),
    };
    let commands = if is_mac { mac_commands(key, m) } else { Vec::new() };
    Some(KeyEvent { key: key_name, code, vk, text, modifiers: cdp_modifiers(m), commands, repeat })
}

/// Traduce el teclado de un cuadro de egui a lo que recibe la página, en orden.
///
/// - Cada tecla va con `keyDown` y `keyUp` (la página ve `keydown`, `keypress`, `input` y `keyup`); el
///   texto que egui manda después de la tecla viaja con ella.
/// - egui convierte ⌘C/⌘X (Ctrl+C/Ctrl+X fuera de macOS) en `Copy`/`Cut`: se copia la selección
///   de la página y la combinación igual llega a la página.
/// - Texto suelto (un pegado, lo que compuso un método de entrada) se inserta tal cual.
/// - `skip`: las combinaciones que son atajos de nictalope no van a la página.
pub fn translate_keys(events: &[egui::Event], is_mac: bool, skip: impl Fn(egui::Key, &egui::Modifiers) -> bool) -> Vec<KeyOp> {
    // Con un método de entrada, el texto llega dos veces (`Text` y `Ime::Commit`): vale el segundo.
    let had_ime = events.iter().any(|e| matches!(e, egui::Event::Ime(egui::ImeEvent::Commit(_))));
    let mut ops = Vec::new();
    let mut i = 0;
    while i < events.len() {
        let ev = &events[i];
        i += 1;
        match ev {
            egui::Event::Key { key, physical_key, pressed, repeat, modifiers } => {
                let next_text = match events.get(i) {
                    Some(egui::Event::Text(t)) if *pressed => Some(t.clone()),
                    _ => None,
                };
                if skip(*key, modifiers) {
                    // Lo que haya escrito un atajo de nictalope tampoco va.
                    i += usize::from(next_text.is_some());
                    continue;
                }
                let text = match (&next_text, key) {
                    (Some(t), _) if !had_ime => Some(t.clone()),
                    (_, egui::Key::Enter) if *pressed && !modifiers.mac_cmd && !modifiers.ctrl => Some("\r".to_string()),
                    _ => None,
                };
                // Una tecla que CDP no conoce no va; su texto, si trae, va como texto suelto.
                if let Some(k) = key_event(*key, *physical_key, text, *modifiers, *repeat, is_mac) {
                    i += usize::from(next_text.is_some());
                    ops.push(if *pressed { KeyOp::Down(*key, k) } else { KeyOp::Up(*key, k) });
                }
            }
            egui::Event::Text(t) if !had_ime && !t.is_empty() => ops.push(KeyOp::Text(t.clone())),
            egui::Event::Ime(egui::ImeEvent::Commit(t)) if !t.is_empty() => ops.push(KeyOp::Text(t.clone())),
            egui::Event::Paste(t) if !t.is_empty() => ops.push(KeyOp::Text(t.clone())),
            egui::Event::Copy | egui::Event::Cut => {
                ops.push(KeyOp::CopySelection);
                let key = if matches!(ev, egui::Event::Copy) { egui::Key::C } else { egui::Key::X };
                let m = if is_mac { egui::Modifiers::MAC_CMD } else { egui::Modifiers::CTRL };
                if let Some(k) = key_event(key, None, None, m, false, is_mac) {
                    ops.push(KeyOp::Down(key, k.clone()));
                    ops.push(KeyOp::Up(key, k));
                }
            }
            _ => {}
        }
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session that owns a stand-in for Chromium (`sleep`) and a profile folder.
    #[cfg(unix)]
    fn session_with_a_browser() -> (Session, i32, PathBuf) {
        let dir = std::env::temp_dir().join(format!("nictalope-cdp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        std::fs::write(dir.join("Default").join("Preferences"), "{}").unwrap();
        let child = Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id() as i32;
        let (tx, _rx) = mpsc::channel();
        let managed = Arc::new(Mutex::new(Some(ManagedProc { child, profile_dir: dir.clone() })));
        let session = Session { tx, stop: Arc::new(AtomicBool::new(false)), shared: Arc::default(), managed };
        (session, pid, dir)
    }

    #[cfg(unix)]
    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// «Elegir elemento» contra un navegador de verdad: `cargo test -- --ignored picks_an_element`.
    #[cfg(unix)]
    #[test]
    #[ignore = "necesita Chrome, Chromium, Brave o Edge"]
    fn picks_an_element_in_a_real_browser() {
        let dir = std::env::temp_dir().join(format!("nictalope-pick-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("p.html");
        let html = "<!doctype html><style>body { margin: 0 } #b { position: absolute; left: 20px; top: 30px; \
                    width: 120px; height: 40px; color: rgb(255, 0, 0) }</style><button id=b>Enviar</button>";
        std::fs::write(&page, html).unwrap();
        let s = Session::spawn(Source::Managed { initial_url: format!("file://{}", page.display()) }, 1.0, crate::waker::noop());
        let wait = |what: &str, done: &dyn Fn(&Shared) -> bool| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(20) {
                if s.shared.lock().is_ok_and(|g| done(&g)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("timed out waiting for {what}");
        };
        wait("the page", &|g| g.frame.is_some() && g.status.current_url.starts_with("file:"));
        std::thread::sleep(Duration::from_millis(500));
        s.send(Cmd::PickMode(true));
        s.send(Cmd::PickHover(60.0, 50.0));
        s.send(Cmd::PickAt(60.0, 50.0));
        wait("the element", &|g| g.picked.is_some());
        let picked = s.shared.lock().unwrap().picked.take().unwrap().expect("an element");
        s.shutdown();
        assert_eq!((picked.selector.as_str(), picked.tag.as_str(), picked.text.as_str()), ("#b", "button", "Enviar"));
        assert_eq!((picked.rect.w, picked.rect.h), (120.0, 40.0));
        assert!(picked.styles.iter().any(|(k, v)| k == "color" && v == "rgb(255, 0, 0)"), "{:?}", picked.styles);
        let shot = picked.shot.expect("a screenshot");
        let png = std::fs::read(&shot).unwrap();
        let _ = std::fs::remove_file(&shot);
        let _ = std::fs::remove_dir_all(&dir);
        let (w, h, _) = decode_png_rgba(&png).unwrap();
        assert_eq!((w, h), (136, 56), "the button with an 8 px margin");
    }

    #[cfg(unix)]
    #[test]
    fn quitting_kills_the_browser_and_deletes_its_profile_before_returning() {
        let (session, pid, dir) = session_with_a_browser();
        let stop = session.stop.clone();
        session.shutdown();
        assert!(stop.load(Ordering::Relaxed), "the session thread is told to stop");
        assert!(!alive(pid), "the browser is dead (and reaped) when shutdown returns");
        assert!(!dir.exists(), "its profile is gone when shutdown returns");
    }

    #[cfg(unix)]
    #[test]
    fn closing_the_browser_kills_it_and_deletes_its_profile_off_the_caller_thread() {
        let (session, pid, dir) = session_with_a_browser();
        drop(session);
        let start = Instant::now();
        while (alive(pid) || dir.exists()) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(pid) && !dir.exists(), "dropping the session cleans up on its own thread");
    }

    #[test]
    fn normalize_url_handles_ports_localhost_and_domains() {
        assert_eq!(normalize_url(""), "about:blank");
        assert_eq!(normalize_url(":3000"), "http://127.0.0.1:3000");
        assert_eq!(normalize_url(":5173/login"), "http://127.0.0.1:5173/login");
        assert_eq!(normalize_url("localhost:8080/app"), "http://localhost:8080/app");
        assert_eq!(normalize_url("127.0.0.1:9323"), "http://127.0.0.1:9323");
        assert_eq!(normalize_url("example.com"), "https://example.com");
        assert_eq!(normalize_url("https://roax.ai"), "https://roax.ai");
        assert_eq!(normalize_url("google"), "https://www.google.com/search?q=google");
        assert_eq!(normalize_url("rust egui"), "https://www.google.com/search?q=rust%20egui");
    }

    #[test]
    fn base64_decodes_standard_vectors() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("SG9sYSBOaWN0YWxvcGU=").unwrap(), b"Hola Nictalope");
    }

    #[test]
    fn parses_cdp_version_and_page_targets() {
        let ver = r#"{"Browser":"Chrome/136.0","webSocketDebuggerUrl":"ws://127.0.0.1:61585/devtools/browser/abc"}"#;
        assert!(is_cdp_version_json(ver));
        assert!(!is_cdp_version_json(r#"{"status":"ok"}"#));

        let list = r#"[
            {"id":"1","type":"page","title":"App","url":"http://localhost:3000","webSocketDebuggerUrl":"ws://127.0.0.1:61585/devtools/page/1"},
            {"id":"2","type":"browser_ui","title":"Omnibox","url":"chrome://omnibox","webSocketDebuggerUrl":"ws://127.0.0.1:61585/devtools/page/2"},
            {"id":"3","type":"page","title":"Remoto","url":"https://evil","webSocketDebuggerUrl":"ws://10.0.0.2:9222/devtools/page/3"}
        ]"#;
        let tabs = parse_targets(list);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, "1");
        assert_eq!(tabs[0].title, "App");
    }

    #[test]
    fn parses_devtools_active_port_file() {
        assert_eq!(parse_devtools_active_port("61551\n/devtools/browser/uuid\n"), Some(61551));
        assert_eq!(parse_devtools_active_port(""), None);
    }

    #[test]
    fn validates_close_tab_target_id() {
        for ok in ["1", "A1B2C3D4", "page-1_2.3"] {
            assert!(valid_target_id(ok), "{ok}");
        }
        for bad in ["", ".", "..", "../version", "a/b", "a?x=1", "1 HTTP/1.1\r\nHost: evil", "a b"] {
            assert!(!valid_target_id(bad), "no debería aceptar {bad:?}");
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn counts_double_and_triple_clicks_and_releases_with_the_same_count() {
        let mut c = ClickCounter::default();
        assert_eq!(c.count(), 1, "sin clics previos, se suelta con 1");
        let t0 = Instant::now();
        let p = egui::pos2(40.0, 60.0);
        assert_eq!(c.press(t0, p, MouseBtn::Left), 1);
        assert_eq!(c.count(), 1);
        assert_eq!(c.press(t0 + ms(200), p + egui::vec2(2.0, 1.0), MouseBtn::Left), 2, "doble clic");
        assert_eq!(c.count(), 2, "el soltar lleva el mismo clickCount que el apretar");
        assert_eq!(c.press(t0 + ms(380), p, MouseBtn::Left), 3, "triple clic");
        let late = t0 + ms(380) + MULTI_CLICK_TIME + ms(1);
        assert_eq!(c.press(late, p, MouseBtn::Left), 1, "demasiado tarde: vuelve a empezar");
        let far = p + egui::vec2(MULTI_CLICK_DIST + 1.0, 0.0);
        assert_eq!(c.press(late + ms(100), far, MouseBtn::Left), 1, "demasiado lejos: vuelve a empezar");
        assert_eq!(c.press(late + ms(150), far, MouseBtn::Right), 1, "otro botón: vuelve a empezar");
    }

    fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers }
    }

    fn text(t: &str) -> egui::Event {
        egui::Event::Text(t.into())
    }

    fn no_skip(_: egui::Key, _: &egui::Modifiers) -> bool {
        false
    }

    fn down(op: &KeyOp) -> &KeyEvent {
        match op {
            KeyOp::Down(_, k) => k,
            other => panic!("esperaba una tecla apretada, llegó {other:?}"),
        }
    }

    #[test]
    fn a_letter_goes_as_keydown_with_its_text_and_then_keyup() {
        use egui::{Key as K, Modifiers as M};
        let ops = translate_keys(&[key(K::A, true, M::NONE), text("a"), key(K::A, false, M::NONE)], true, no_skip);
        assert_eq!(ops.len(), 2, "{ops:?}");
        let d = down(&ops[0]);
        assert_eq!((d.key.as_str(), d.code, d.vk, d.text.as_deref()), ("a", "KeyA", 65, Some("a")));
        assert!(d.commands.is_empty());
        let p = key_event_params(true, d);
        assert_eq!(
            (p["type"].as_str(), p["text"].as_str(), p["unmodifiedText"].as_str()),
            (Some("keyDown"), Some("a"), Some("a"))
        );
        let KeyOp::Up(K::A, u) = &ops[1] else { panic!("{ops:?}") };
        let p = key_event_params(false, u);
        assert_eq!(p["type"], "keyUp");
        assert!(p.get("text").is_none() && p.get("commands").is_none(), "el soltar no escribe: {p}");
    }

    #[test]
    fn shifted_and_composed_characters_keep_their_text_and_physical_key() {
        use egui::{Key as K, Modifiers as M};
        let shift = M { shift: true, ..M::NONE };
        let ops = translate_keys(&[key(K::A, true, shift), text("A")], true, no_skip);
        let d = down(&ops[0]);
        assert_eq!((d.key.as_str(), d.modifiers), ("A", 8));
        // Teclado español: la «ñ» está donde el «;» de EE. UU. y egui da esa tecla física.
        let ops = translate_keys(&[key(K::Semicolon, true, M::NONE), text("ñ")], true, no_skip);
        let d = down(&ops[0]);
        assert_eq!((d.key.as_str(), d.code, d.vk, d.text.as_deref()), ("ñ", "Semicolon", 186, Some("ñ")));
        // ⌥2 escribe «@» en un Mac español: va el carácter y ningún comando de edición.
        let alt = M { alt: true, ..M::NONE };
        let ops = translate_keys(&[key(K::Num2, true, alt), text("@")], true, no_skip);
        let d = down(&ops[0]);
        assert_eq!((d.key.as_str(), d.code, d.modifiers, d.text.as_deref()), ("@", "Digit2", 1, Some("@")));
        assert!(d.commands.is_empty());
        // Autorrepetición al dejar la tecla apretada.
        let rep = egui::Event::Key { key: K::B, physical_key: Some(K::B), pressed: true, repeat: true, modifiers: M::NONE };
        let ops = translate_keys(&[rep, text("b")], true, no_skip);
        assert_eq!(key_event_params(true, down(&ops[0]))["autoRepeat"], true);
    }

    #[test]
    fn named_keys_go_raw_and_enter_writes_a_return() {
        use egui::{Key as K, Modifiers as M};
        for (k, name, code, vk) in [
            (K::Tab, "Tab", "Tab", 9),
            (K::Backspace, "Backspace", "Backspace", 8),
            (K::ArrowLeft, "ArrowLeft", "ArrowLeft", 37),
            (K::ArrowDown, "ArrowDown", "ArrowDown", 40),
            (K::Escape, "Escape", "Escape", 27),
        ] {
            let ops = translate_keys(&[key(k, true, M::NONE)], true, no_skip);
            let d = down(&ops[0]);
            assert_eq!((d.key.as_str(), d.code, d.vk, d.text.as_deref()), (name, code, vk, None), "{k:?}");
            assert!(d.commands.is_empty(), "{k:?} funciona sin comandos");
            assert_eq!(key_event_params(true, d)["type"], "rawKeyDown");
        }
        let esc = key_event_params(true, down(&translate_keys(&[key(K::Escape, true, M::NONE)], true, no_skip)[0]));
        assert_eq!(esc["windowsVirtualKeyCode"], 27);
        assert_eq!(esc.get("nativeVirtualKeyCode").is_some(), !cfg!(target_os = "macos"), "en macOS abre chrome://settings/help");
        let ops = translate_keys(&[key(K::Enter, true, M::NONE)], true, no_skip);
        let d = down(&ops[0]);
        assert_eq!((d.key.as_str(), d.text.as_deref()), ("Enter", Some("\r")));
        assert_eq!(key_event_params(true, d)["type"], "keyDown");
        let ops = translate_keys(&[key(K::Enter, true, M::MAC_CMD)], true, no_skip);
        assert_eq!(down(&ops[0]).text, None, "⌘Enter no escribe un salto de línea");
    }

    #[test]
    fn mac_shortcuts_carry_their_editing_commands() {
        use egui::{Key as K, Modifiers as M};
        let cmd = M { mac_cmd: true, command: true, ..M::NONE };
        let shift_cmd = M { shift: true, ..cmd };
        for (k, m, want) in [
            (K::A, cmd, vec!["selectAll"]),
            (K::Z, cmd, vec!["undo"]),
            (K::Z, shift_cmd, vec!["redo"]),
            (K::ArrowLeft, M { shift: true, ..M::NONE }, vec!["moveLeftAndModifySelection"]),
            (K::ArrowRight, M { alt: true, ..M::NONE }, vec!["moveWordRight"]),
            (K::Backspace, M { alt: true, ..M::NONE }, vec!["deleteWordBackward"]),
            (K::ArrowUp, cmd, vec!["moveToBeginningOfDocument"]),
            (K::ArrowDown, cmd, vec!["moveToEndOfDocument"]),
        ] {
            let ops = translate_keys(&[key(k, true, m)], true, no_skip);
            let d = down(&ops[0]);
            assert_eq!(d.commands, want, "{k:?} {m:?}");
            assert_eq!(key_event_params(true, d)["commands"], json!(want));
        }
        assert_eq!(down(&translate_keys(&[key(K::A, true, cmd)], true, no_skip)[0]).modifiers, 4);
        // Fuera de macOS Ctrl+A ya selecciona todo solo: sin comandos.
        let ctrl = M { ctrl: true, command: true, ..M::NONE };
        let ops = translate_keys(&[key(K::A, true, ctrl)], false, no_skip);
        let d = down(&ops[0]);
        assert_eq!((d.modifiers, d.commands.len()), (2, 0));
    }

    #[test]
    fn copy_and_cut_copy_the_page_selection_and_still_reach_the_page() {
        use egui::Key as K;
        let ops = translate_keys(&[egui::Event::Copy], true, no_skip);
        assert_eq!(ops.len(), 3, "{ops:?}");
        assert_eq!(ops[0], KeyOp::CopySelection);
        let d = down(&ops[1]);
        assert_eq!((d.key.as_str(), d.code, d.modifiers, d.commands.clone()), ("c", "KeyC", 4, vec!["copy"]));
        assert!(matches!(&ops[2], KeyOp::Up(K::C, _)));
        let ops = translate_keys(&[egui::Event::Cut], false, no_skip);
        assert_eq!(ops[0], KeyOp::CopySelection);
        let d = down(&ops[1]);
        assert_eq!((d.code, d.modifiers, d.commands.len()), ("KeyX", 2, 0), "Ctrl+X fuera de macOS");
    }

    #[test]
    fn pastes_and_input_methods_insert_text_once() {
        use egui::{Key as K, Modifiers as M};
        assert_eq!(translate_keys(&[egui::Event::Paste("hola".into())], true, no_skip), vec![KeyOp::Text("hola".into())]);
        // Un método de entrada manda el texto dos veces (`Text` y `Commit`): va una sola.
        let ime = [text("é"), egui::Event::Ime(egui::ImeEvent::Commit("é".into()))];
        assert_eq!(translate_keys(&ime, true, no_skip), vec![KeyOp::Text("é".into())]);
        // Con método de entrada, la tecla va sin texto: el texto lo pone el `Commit`.
        let ime = [key(K::E, true, M::NONE), text("é"), egui::Event::Ime(egui::ImeEvent::Commit("é".into()))];
        let ops = translate_keys(&ime, true, no_skip);
        assert_eq!(down(&ops[0]).text, None);
        assert_eq!(ops[1..], [KeyOp::Text("é".into())]);
    }

    #[test]
    fn nictalope_shortcuts_and_what_they_type_stay_out_of_the_page() {
        use egui::{Key as K, Modifiers as M};
        let cmd = M { mac_cmd: true, command: true, ..M::NONE };
        let skip = |k: egui::Key, m: &egui::Modifiers| k == K::K && m.mac_cmd;
        let ops = translate_keys(&[key(K::K, true, cmd), key(K::K, false, cmd), key(K::B, true, M::NONE), text("b")], true, skip);
        assert_eq!(ops.len(), 1, "{ops:?}");
        assert_eq!(down(&ops[0]).key, "b");
        let alt = M { alt: true, ..M::NONE };
        let skip_alt_a = |k: egui::Key, m: &egui::Modifiers| k == K::A && m.alt;
        assert!(translate_keys(&[key(K::A, true, alt), text("å")], true, skip_alt_a).is_empty());
    }

    #[test]
    fn own_browser_drops_headless_from_its_user_agent() {
        let v = r#"{"Browser":"HeadlessChrome/158.0.0.0","User-Agent":"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/158.0.0.0 Safari/537.36"}"#;
        let ua = headful_user_agent(v).unwrap();
        assert_eq!(
            ua,
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
        );
        assert_eq!(headful_user_agent(r#"{"User-Agent":"Mozilla/5.0 Chrome/158.0.0.0"}"#), None, "ya no decía Headless");
        assert_eq!(headful_user_agent("{}"), None);
        assert_eq!(headful_user_agent("no es json"), None);
    }

    #[test]
    fn page_size_and_density_stay_in_range() {
        assert_eq!(clamp_viewport(540, 700), (540, 700));
        assert_eq!(clamp_viewport(200, 90), (320, 200), "un panel angosto pide 320 y la imagen se achica");
        assert_eq!(clamp_viewport(5000, 5000), (1920, 1400));
        assert_eq!(normalize_scale(2.0), 2.0);
        assert_eq!(normalize_scale(1.0), 1.0);
        assert_eq!(normalize_scale(1.3), 1.25);
        assert_eq!(normalize_scale(0.5), 1.0);
        assert_eq!(normalize_scale(4.0), 3.0);
        assert_eq!(normalize_scale(f32::NAN), 1.0);
    }

    #[test]
    fn dialog_text_drops_control_characters_and_has_a_cap() {
        assert_eq!(dialog_text("hola\nmundo\u{7}\u{1b}[31m"), "hola\nmundo[31m");
        assert_eq!(dialog_text(&"x".repeat(5_000)).len(), 2_000);
    }

    #[test]
    fn decodes_jpeg_frames_to_rgba() {
        // 4×2: dos columnas rojas y dos azules (JPEG de 90 % sin metadatos).
        let jpeg = decode_base64(TINY_JPEG).unwrap();
        let (w, h, rgba) = decode_frame(&jpeg).unwrap();
        assert_eq!((w, h, rgba.len()), (4, 2, 4 * 2 * 4));
        let (left, right) = (&rgba[0..4], &rgba[12..16]);
        assert!(left[0] > 200 && left[2] < 60 && left[3] == 255, "rojo: {left:?}");
        assert!(right[2] > 200 && right[0] < 60, "azul: {right:?}");
        assert!(decode_jpeg_rgba(&jpeg[..jpeg.len() / 2]).is_none_or(|(w, h, px)| px.len() == (w * h * 4) as usize));
        assert!(decode_frame(b"\xFF\xD8no es un jpeg").is_none());
    }

    const TINY_JPEG: &str = concat!(
        "/9j/wAARCAACAAQDASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQA",
        "AAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVW",
        "V1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ",
        "2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQA",
        "AQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RV",
        "VldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX",
        "2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9sAQwACAgICAgIDAgIDBQMDAwUGBQUFBQYIBgYGBgYICggICAgICAoKCgoKCgoKDAwM",
        "DAwMDg4ODg4PDw8PDw8PDw8P/9sAQwECAwMEBAQHBAQHEAsJCxAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ",
        "EBAQEBAQEBAQEBAQEBAQ/90ABAAB/9oADAMBAAIRAxEAPwD8ovHn/I133/bL/wBFLXIV1/jz/ka77/tl/wCilrkK/wBaeBP+",
        "SWyr/sHo/wDpuJ9hxn/yUmZ/9f6v/pyR/9k=",
    );
}
