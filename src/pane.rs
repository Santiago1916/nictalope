//! Un panel = un PTY con su shell + el estado del emulador (alacritty_terminal) + su pintado.

use eframe::egui;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::search::Match;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{self, Term, TermMode};
use alacritty_terminal::tty::{self, EventedPty, Shell};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2, pos2, vec2};

use crate::config::{Config, hex};
use crate::layout::PaneId;

#[derive(Clone)]
pub struct Listener {
    id: PaneId,
    tx: Sender<(PaneId, Event)>,
    ctx: egui::Context,
    wake: Arc<Wake>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::Wakeup) {
            // One wakeup in flight per pane: the next frame reads the whole grid anyway, so the
            // rest are dropped until the UI drains this one (see `Wake::drained`).
            if self.wake.pending.swap(true, Ordering::AcqRel) {
                return;
            }
            let _ = self.tx.send((self.id, event));
            repaint_clock().request(&self.ctx, self.wake.visible.load(Ordering::Relaxed));
            return;
        }
        let _ = self.tx.send((self.id, event));
        self.ctx.request_repaint();
    }
}

/// Per-pane repaint state shared between the PTY thread (`Listener`) and the UI.
#[derive(Debug)]
pub struct Wake {
    /// A `Wakeup` is queued and the UI has not drained it yet.
    pending: AtomicBool,
    /// The pane is on screen (active tab, terminals shown, window visible). Kept by the UI.
    visible: AtomicBool,
}

impl Default for Wake {
    fn default() -> Self {
        Self { pending: AtomicBool::new(false), visible: AtomicBool::new(true) }
    }
}

impl Wake {
    /// The UI took the queued `Wakeup`: the next output asks for a frame again.
    pub fn drained(&self) {
        self.pending.store(false, Ordering::Release);
    }

    pub fn set_visible(&self, on: bool) {
        self.visible.store(on, Ordering::Relaxed);
    }
}

/// How often an off-screen pane with output may wake the UI (status, sidebar, notifications).
pub const OFFSCREEN_REPAINT: Duration = Duration::from_millis(300);
/// Minimum gap between frames caused by output: ~60 fps right after user input (typing echo),
/// ~30 fps otherwise (logs, builds, agents streaming).
const OUTPUT_FRAME_INTERACTIVE: u64 = 16;
const OUTPUT_FRAME_IDLE: u64 = 33;
/// How long after the last user input output frames keep the interactive rate.
const INTERACTIVE_WINDOW_MS: u64 = 1000;

/// Shared by every pane: when the UI last painted and last saw user input, to cap the frames
/// that PTY output asks for. One per process (there is one window).
pub struct RepaintClock {
    start: Instant,
    last_frame: AtomicU64,
    last_input: AtomicU64,
}

pub fn repaint_clock() -> &'static RepaintClock {
    static CLOCK: std::sync::OnceLock<RepaintClock> = std::sync::OnceLock::new();
    CLOCK.get_or_init(RepaintClock::new)
}

impl RepaintClock {
    fn new() -> Self {
        Self { start: Instant::now(), last_frame: AtomicU64::new(0), last_input: AtomicU64::new(0) }
    }

    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// The UI is painting a frame now (`input`: it carries user input).
    pub fn frame(&self, input: bool) {
        let now = self.now_ms();
        self.last_frame.store(now, Ordering::Relaxed);
        if input {
            // 0 means "never".
            self.last_input.store(now.max(1), Ordering::Relaxed);
        }
    }

    /// Delay before the frame that new output in a pane should cause.
    pub fn output_delay(&self, visible: bool) -> Duration {
        if !visible {
            return OFFSCREEN_REPAINT;
        }
        let now = self.now_ms();
        let input = self.last_input.load(Ordering::Relaxed);
        let interactive = input > 0 && now.saturating_sub(input) < INTERACTIVE_WINDOW_MS;
        let gap = if interactive { OUTPUT_FRAME_INTERACTIVE } else { OUTPUT_FRAME_IDLE };
        Duration::from_millis(gap.saturating_sub(now.saturating_sub(self.last_frame.load(Ordering::Relaxed))))
    }

    fn request(&self, ctx: &egui::Context, visible: bool) {
        match self.output_delay(visible) {
            Duration::ZERO => ctx.request_repaint(),
            d => ctx.request_repaint_after(d),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Shell esperando comandos.
    Idle,
    /// Hay salida reciente (Claude pensando, un build corriendo...).
    Working,
    /// Claude terminó y no has mirado el panel.
    Done,
    /// Claude esperando tu input (ya visto).
    Waiting,
}

/// Estado exacto de una sesión de agente, según sus hooks y su uso reportado.
#[derive(Clone, Debug, Default)]
pub struct HookState {
    /// Entre `UserPromptSubmit` y `Stop`.
    pub working: bool,
    pub needs_permission: bool,
    /// (id, título, terminada).
    pub tasks: Vec<(String, String, bool)>,
    /// Subagentes corriendo (su tipo).
    pub subagents: Vec<String>,
    /// Archivos que editó en esta sesión.
    pub files: Vec<String>,
    /// Repo y commit al arrancar la sesión: la base de la revisión de cambios.
    pub base: Option<(std::path::PathBuf, String)>,
    /// Transcript de la conversación (para el lector en markdown).
    pub transcript: Option<std::path::PathBuf>,
    pub last_message: Option<String>,
    pub compacting: bool,
    pub quota: Quota,
    pub usage: AgentUsageState,
}

/// Acumulador de tokens de la sesión activa fuera de Claude (`AgentUsage`).
#[derive(Clone, Debug, Default)]
pub struct AgentUsageState {
    pub session_id: Option<String>,
    /// Última foto acumulada leída del transcript o del plugin (`snapshot`).
    pub snapshot: crate::metrics::Tokens,
    /// Foto inicial antes del primer delta en vivo (sesión retomada).
    pub base: crate::metrics::Tokens,
    /// Respuestas ya sumadas por delta en vivo (`response_id` / `request_id`).
    pub seen: std::collections::HashSet<String>,
    pub deltas: crate::metrics::Tokens,
}

impl AgentUsageState {
    /// Reinicia el acumulador cuando empieza otra sesión en el mismo panel.
    pub fn ensure_session(&mut self, sid: Option<&str>) -> bool {
        let Some(s) = sid.filter(|s| !s.is_empty()) else { return false };
        if self.session_id.as_deref() == Some(s) {
            return false;
        }
        *self = Self { session_id: Some(s.to_string()), ..Default::default() };
        true
    }

    pub fn effective(&self) -> crate::metrics::Tokens {
        let mut live = self.base;
        live.add(&self.deltas);
        if live.total() > self.snapshot.total() { live } else { self.snapshot }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Quota {
    pub model: Option<String>,
    pub cost_usd: Option<f64>,
    pub total_tokens: Option<u64>,
    pub context_tokens: Option<u64>,
    pub context_pct: Option<f64>,
    /// (porcentaje usado, reinicio en segundos Unix).
    pub five_hour: Option<(f64, i64)>,
    pub seven_day: Option<(f64, i64)>,
}

/// Resaltado extra sobre la grilla: coincidencias de búsqueda, links bajo el ratón, etiquetas.
pub struct Mark {
    pub range: Match,
    pub bg: Option<Color32>,
    pub fg: Option<Color32>,
    pub underline: bool,
}

pub struct Theme {
    pub fg: Color32,
    pub bg: Color32,
    /// Fondo pintado detrás de la grilla: `bg` con la opacidad de `[window] opacity` (igual a `bg` si es 1.0).
    pub fill: Color32,
    pub cursor: Color32,
    pub selection: Color32,
    pub ansi: [Color32; 16],
}

impl Theme {
    pub fn from_config(cfg: &Config) -> Self {
        let c = &cfg.colors;
        let mut ansi = [Color32::BLACK; 16];
        for i in 0..8 {
            ansi[i] = hex(&c.normal[i]);
            ansi[i + 8] = hex(&c.bright[i]);
        }
        let bg = hex(&c.background);
        let fill = crate::translucency::terminal_fill(bg, &cfg.window);
        Self { fg: hex(&c.foreground), bg, fill, cursor: hex(&c.cursor), selection: hex(&c.selection), ansi }
    }

    fn indexed(&self, i: u8) -> Color32 {
        match i {
            0..=15 => self.ansi[i as usize],
            16..=231 => {
                let i = i - 16;
                let lvl = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                Color32::from_rgb(lvl(i / 36), lvl((i / 6) % 6), lvl(i % 6))
            }
            _ => {
                let v = 8 + (i - 232) * 10;
                Color32::from_rgb(v, v, v)
            }
        }
    }

    fn named(&self, n: NamedColor) -> Color32 {
        let idx = n as usize;
        match n {
            NamedColor::Foreground | NamedColor::BrightForeground => self.fg,
            NamedColor::Background => self.bg,
            NamedColor::Cursor => self.cursor,
            NamedColor::DimForeground => dim(self.fg),
            _ if idx < 16 => self.ansi[idx],
            // Dim*: DimBlack = 259 ... DimWhite = 266
            _ => dim(self.ansi[(idx.saturating_sub(NamedColor::DimBlack as usize)) % 8]),
        }
    }

    /// Color para respuestas OSC 4/10/11/12 (índice 0-255, 256 fg, 257 bg, 258 cursor).
    pub fn color_for_index(&self, i: usize, colors: &Colors) -> Rgb {
        if let Some(c) = colors[i.min(colors_len() - 1)] {
            return c;
        }
        let c = match i {
            256 => self.fg,
            257 => self.bg,
            258 => self.cursor,
            i if i < 256 => self.indexed(i as u8),
            _ => self.fg,
        };
        Rgb { r: c.r(), g: c.g(), b: c.b() }
    }

    fn resolve(&self, color: Color, colors: &Colors, bold: bool) -> Color32 {
        let rgb = |c: Rgb| Color32::from_rgb(c.r, c.g, c.b);
        match color {
            Color::Spec(c) => rgb(c),
            Color::Indexed(i) => {
                let i = if bold && i < 8 { i + 8 } else { i };
                colors[i as usize].map(rgb).unwrap_or_else(|| self.indexed(i))
            }
            Color::Named(n) => {
                let n = if bold && (n as usize) < 8 { n.to_bright() } else { n };
                colors[n].map(rgb).unwrap_or_else(|| self.named(n))
            }
        }
    }
}

/// Glifos que ninguna fuente del sistema trae y que los agentes usan mucho.
fn glyph_fallback(c: char) -> char {
    match c {
        '⏺' => '●',
        '⏵' => '▶',
        '⏴' => '◀',
        _ => c,
    }
}

fn colors_len() -> usize {
    alacritty_terminal::term::color::COUNT
}

fn dim(c: Color32) -> Color32 {
    Color32::from_rgb((c.r() as f32 * 0.66) as u8, (c.g() as f32 * 0.66) as u8, (c.b() as f32 * 0.66) as u8)
}

/// Cómo se pinta un panel en este cuadro.
pub struct View<'a> {
    pub focused: bool,
    pub marks: &'a [Mark],
    /// Celdas que se dibujan tapadas (secretos, ver secrets_guard.rs).
    pub hidden: &'a [crate::secrets_guard::Hidden],
}

pub struct Pane {
    pub id: PaneId,
    pub term: Arc<FairMutex<Term<Listener>>>,
    notifier: Notifier,
    pub shell_pid: u32,
    pgrp_fd: Option<std::fs::File>,
    /// Id del panel en el daemon (`[daemon] enabled`); `None` si el PTY es de la app.
    pub daemon_id: Option<u64>,
    /// Clave del panel en el daemon (sin ella no se reconecta; va en state.json).
    pub daemon_key: Option<String>,
    /// Grupo en primer plano que informa el daemon.
    daemon_fg: Option<Arc<std::sync::atomic::AtomicU32>>,
    /// Comando con el que se abrió (para restaurar la sesión).
    pub command: Option<String>,
    /// Id de la conversación del agente (lo fijamos al lanzar `claude`).
    pub session_id: Option<String>,
    /// Perfil de cuenta con el que se abrió.
    pub profile: Option<String>,
    /// CLAUDE_CONFIG_DIR del perfil (dónde buscar sus transcripts).
    pub claude_dir: Option<PathBuf>,
    /// Servidores MCP que se le pasaron al agente de este panel.
    pub mcp_servers: Vec<String>,
    pub title: String,
    pub created: Instant,
    pub last_activity: Option<Instant>,
    pub last_input: Instant,
    pub status: Status,
    pub bell: bool,
    /// Lo que avisan los hooks del agente (gana sobre la heurística de salida).
    pub hook: Option<HookState>,
    pub cols: usize,
    pub rows: usize,
    selecting: bool,
    /// Botón apretado mientras el programa tiene el ratón (para reportar el arrastre).
    pub mouse_held: Option<u8>,
    /// Última celda reportada (el movimiento se avisa solo al cambiar de celda).
    pub mouse_last: Option<(usize, usize)>,
    /// Shell con el que se abrió (va en el encabezado de las grabaciones).
    pub shell: String,
    /// Grabación asciicast del panel (ver record.rs).
    pub rec: crate::record::Tap,
    /// Comandos del shell según sus marcas OSC 133 (ver shell_marks.rs).
    pub marks: crate::shell_marks::Marks,
    /// Sube con cada salida del programa: el texto para los lectores de pantalla se rehace solo si cambió.
    pub changes: u64,
    /// El panel que lo abrió por la API (`nictalope split`): ese puede leerlo y escribirle aunque
    /// `[api] read_other_panes` y `send_other_panes` estén apagados.
    pub opened_by: Option<PaneId>,
    /// Imágenes del protocolo gráfico de kitty y sixel (ver graphics.rs); `None` si están apagadas.
    pub images: Option<crate::graphics::Images>,
    /// Texturas ya subidas de esas imágenes (versión del almacén con que se revisaron).
    textures: std::sync::Mutex<(u64, HashMap<u64, egui::TextureHandle>)>,
    /// Caché acotada de qué glifos no ASCII miden exactamente una celda (`cell.x`) en la fuente actual.
    mono_glyphs: std::sync::Mutex<MonoGlyphCache>,
    /// Para pasar el tamaño de celda a píxeles de pantalla.
    ctx: egui::Context,
    /// Celda en píxeles de pantalla con que se informó el último tamaño al PTY.
    cell_px: Vec2,
    /// Cursor con histéresis y parpadeo (ver cursor.rs); `paint` toma `&self`.
    cursor: std::sync::Mutex<crate::cursor::Cursor>,
    /// Coalesced wakeups and on-screen flag shared with the PTY thread.
    pub wake: Arc<Wake>,
}

/// Lo que mueve el `EventLoop` de un panel: un PTY propio o uno que vive en el daemon.
enum Opened {
    Local(tty::Pty),
    #[cfg(unix)]
    Remote(crate::daemon::RemotePty),
}

impl Pane {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        id: PaneId,
        cfg: &Config,
        cwd: Option<PathBuf>,
        command: Option<&str>,
        size: (usize, usize),
        profile: Option<&crate::config::Profile>,
        extra_env: HashMap<String, String>,
        tx: Sender<(PaneId, Event)>,
        ctx: egui::Context,
    ) -> anyhow::Result<Self> {
        let (cols, rows) = (size.0.max(2), size.1.max(1));
        let shell = cfg.terminal.shell.clone().filter(|s| !s.is_empty()).unwrap_or_else(default_shell);
        let mut env = HashMap::new();
        env.insert("TERM_PROGRAM".into(), "nictalope".into());
        env.insert("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into());
        env.insert("NICTALOPE_PANE_ID".into(), id.to_string());
        if let Some(p) = profile {
            env.extend(crate::profiles::env(p));
        }
        // agy avisa por OSC 7501 cuándo pide permiso (para la bandeja); nictalope no contesta su
        // consulta, así que se le dice que lo emita igual. Si ya la tenías puesta, gana la tuya.
        if cfg.integrations.agents.agy && std::env::var_os(crate::agy_osc::ENV_VAR).is_none() {
            env.insert(crate::agy_osc::ENV_VAR.into(), "on".into());
        }
        // Secretos de los servidores MCP de este panel (solo en su entorno).
        env.extend(extra_env);
        if cfg!(unix) && std::env::var("LANG").map(|l| l.is_empty()).unwrap_or(true) {
            // Lanzada desde Finder no hay LANG: sin esto zsh pinta mal las tildes y la ñ.
            env.insert("LANG".into(), "es_ES.UTF-8".into());
        }

        // El comando se ejecuta con `-c` (no tecleado), y al terminar queda un shell normal.
        let command = command.map(str::trim).filter(|c| !c.is_empty());
        let (command, session_id) = match command {
            Some(c) => {
                let (c, sid) = prepare_command(c);
                (Some(c), sid)
            }
            None => (None, None),
        };
        let mut args = shell_args(&shell, command.as_deref());
        crate::shell_integration::apply(&cfg.shell, &shell, &mut env, &mut args);
        let shell_name = shell.clone();
        let label = command.as_deref().map(strip_session_flag).unwrap_or_else(|| shell.clone());
        let ws = WindowSize { num_lines: rows as u16, num_cols: cols as u16, cell_width: 8, cell_height: 16 };
        let launch = Launch { shell, args, cwd: cwd.or_else(dirs::home_dir), env, label };
        let opened = open_pty(id, cfg, launch, ws)?;
        let mut pane = Self::start(id, cfg, opened, (cols, rows), tx, ctx)?;
        pane.command = command.map(|c| strip_session_flag(&c));
        pane.profile = profile.map(|p| p.name.clone());
        pane.claude_dir = crate::profiles::claude_dir(profile);
        pane.session_id = session_id;
        pane.shell = shell_name;
        Ok(pane)
    }

    /// Reconecta un panel que siguió vivo en el daemon (`daemon_id`): llega su pantalla reciente y
    /// el proceso sigue donde estaba. El comando, la conversación y el perfil los pone quien llama.
    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    pub fn attach(
        id: PaneId,
        cfg: &Config,
        daemon_id: u64,
        key: &str,
        size: (usize, usize),
        tx: Sender<(PaneId, Event)>,
        ctx: egui::Context,
    ) -> anyhow::Result<Self> {
        let (cols, rows) = (size.0.max(2), size.1.max(1));
        let size = crate::daemon::Size { cols: cols as u16, rows: rows as u16, cell_w: 8, cell_h: 16 };
        let remote = crate::daemon::attach(daemon_id, key, size)?;
        let mut pane = Self::start(id, cfg, Opened::Remote(remote), (cols, rows), tx, ctx)?;
        pane.shell = cfg.terminal.shell.clone().filter(|s| !s.is_empty()).unwrap_or_else(default_shell);
        Ok(pane)
    }

    /// El emulador, el `EventLoop` sobre el PTY y el panel con sus valores de arranque.
    fn start(
        id: PaneId,
        cfg: &Config,
        opened: Opened,
        (cols, rows): (usize, usize),
        tx: Sender<(PaneId, Event)>,
        ctx: egui::Context,
    ) -> anyhow::Result<Self> {
        let wake = Arc::new(Wake::default());
        let listener = Listener { id, tx, ctx: ctx.clone(), wake: wake.clone() };
        let term_cfg = term::Config {
            scrolling_history: cfg.terminal.scrollback,
            kitty_keyboard: cfg.terminal.kitty_keyboard,
            ..Default::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(term_cfg, &TermSize::new(cols, rows), listener.clone())));
        let rec = crate::record::Tap::default();
        let marks = crate::shell_marks::Marks::default();
        let repaint_ctx = ctx.clone();
        let images = cfg
            .images
            .enabled
            .then(|| crate::graphics::Images::new(&cfg.images, Arc::new(move || repaint_ctx.request_repaint())));
        let wrap = Wrap {
            term: term.clone(),
            listener,
            rec: rec.clone(),
            marks: marks.clone(),
            images: images.as_ref().map(|i| i.filter()),
            watch: crate::agy_osc::Watch::new(id, ctx.clone()),
            notify: crate::osc_notify::Watch::new(id, ctx.clone()),
        };
        let (notifier, shell_pid, pgrp_fd, daemon_id, daemon_key, daemon_fg) = match opened {
            Opened::Local(pty) => {
                #[cfg(unix)]
                let shell_pid = pty.child().id();
                #[cfg(windows)]
                let shell_pid = pty.child_watcher().pid().map(|p| p.get()).unwrap_or(0);
                // Copia del fd maestro para preguntar qué proceso está en primer plano (tcgetpgrp).
                #[cfg(unix)]
                let pgrp_fd = pty.file().try_clone().ok();
                #[cfg(not(unix))]
                let pgrp_fd: Option<std::fs::File> = None;
                (wrap.run(pty)?, shell_pid, pgrp_fd, None, None, None)
            }
            #[cfg(unix)]
            Opened::Remote(r) => {
                let (pid, did, key, fg) = (r.pid(), r.id(), r.key().to_string(), r.foreground());
                (wrap.run(r)?, pid, None, Some(did), Some(key), Some(fg))
            }
        };

        Ok(Self {
            id,
            term,
            notifier,
            shell_pid,
            pgrp_fd,
            daemon_id,
            daemon_key,
            daemon_fg,
            command: None,
            profile: None,
            claude_dir: None,
            mcp_servers: Vec::new(),
            session_id: None,
            title: String::new(),
            created: Instant::now(),
            last_activity: None,
            last_input: Instant::now(),
            status: Status::Idle,
            bell: false,
            hook: None,
            cols,
            rows,
            selecting: false,
            mouse_held: None,
            mouse_last: None,
            changes: 0,
            opened_by: None,
            shell: String::new(),
            rec,
            marks,
            images,
            textures: Default::default(),
            mono_glyphs: Default::default(),
            ctx,
            cell_px: Vec2::ZERO,
            cursor: std::sync::Mutex::new(crate::cursor::Cursor::new(cfg.terminal.cursor_blink)),
            wake,
        })
    }

    /// Grupo de procesos en primer plano del PTY (solo Unix; en Windows lo deduce el monitor).
    #[cfg(unix)]
    pub fn foreground_pgid(&self) -> Option<u32> {
        use std::os::fd::AsRawFd;
        // En el daemon lo mira él (tcgetpgrp sobre su maestro) y avisa cuando cambia.
        if let Some(fg) = &self.daemon_fg {
            let pgid = fg.load(std::sync::atomic::Ordering::Relaxed);
            return (pgid > 0).then_some(pgid);
        }
        let fd = self.pgrp_fd.as_ref()?.as_raw_fd();
        let pgid = unsafe { libc::tcgetpgrp(fd) };
        (pgid > 0).then_some(pgid as u32)
    }

    #[cfg(not(unix))]
    pub fn foreground_pgid(&self) -> Option<u32> {
        let _ = (&self.pgrp_fd, &self.daemon_fg);
        None
    }

    /// Cerrar el panel de verdad: con el daemon, su proceso también muere (soltar el panel, en
    /// cambio, solo desconecta: así un cierre de la ventana o una caída de la app no mata nada).
    pub fn end_process(&mut self) {
        #[cfg(unix)]
        if let Some(id) = self.daemon_id.take() {
            crate::daemon::kill_in_background(id);
        }
    }

    pub fn write(&mut self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.last_input = Instant::now();
        let mut term = self.term.lock();
        term.selection = None;
        if term.grid().display_offset() != 0 {
            term.scroll_display(Scroll::Bottom);
        }
        drop(term);
        self.notifier.notify(bytes);
    }

    /// Respuesta del propio terminal (no cuenta como tecleo del usuario).
    pub fn write_raw(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.notifier.notify(bytes);
    }

    pub fn paste(&mut self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            let clean = text.replace('\x1b', "");
            self.write(format!("\x1b[200~{clean}\x1b[201~").into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    /// Salida que no es eco de lo que acabamos de teclear. Los primeros segundos no cuentan:
    /// es el shell arrancando o un agente redibujando una conversación retomada, no trabajo nuevo
    /// (si contaran, cada reapertura terminaría en un "Done" y una notificación falsa).
    pub fn on_output(&mut self) {
        self.changes = self.changes.wrapping_add(1);
        if self.created.elapsed().as_secs() >= 5 && self.last_input.elapsed().as_millis() > 250 {
            self.last_activity = Some(Instant::now());
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize, cell: Vec2) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        // La celda en píxeles de pantalla: con ella el lector pasa las imágenes a celdas.
        let px = cell * self.ctx.pixels_per_point();
        if let Some(img) = &self.images {
            img.geo.set((px.x, px.y), cols, rows);
        }
        // También cuando solo cambia la escala de la pantalla: los programas calculan con los píxeles.
        if cols == self.cols && rows == self.rows && px == self.cell_px {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.cell_px = px;
        self.term.lock().resize(TermSize::new(cols, rows));
        self.notifier.on_resize(WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: px.x.round() as u16,
            cell_height: px.y.round() as u16,
        });
    }

    /// Tamaño para el PTY y `CSI 14 t`, en píxeles de pantalla (como kitty: los programas que
    /// mandan imágenes calculan con él).
    pub fn window_size(&self, cell: Vec2) -> WindowSize {
        let px = cell * self.ctx.pixels_per_point();
        WindowSize {
            num_lines: self.rows as u16,
            num_cols: self.cols as u16,
            cell_width: px.x.round() as u16,
            cell_height: px.y.round() as u16,
        }
    }

    pub fn scroll(&mut self, lines: i32) {
        let mut term = self.term.lock();
        let mode = *term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            drop(term);
            let seq: &[u8] = if lines > 0 { b"\x1bOA" } else { b"\x1bOB" };
            let mut out = Vec::new();
            for _ in 0..lines.unsigned_abs() {
                out.extend_from_slice(seq);
            }
            self.notifier.notify(out);
        } else {
            term.scroll_display(Scroll::Delta(lines));
        }
    }

    pub fn clear(&mut self) {
        let mut term = self.term.lock();
        term.grid_mut().clear_history();
        drop(term);
        self.write(vec![0x0c]); // Ctrl-L: el shell redibuja el prompt arriba
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    pub fn selection_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn point_at(&self, rect: Rect, cell: Vec2, pos: Pos2) -> (Point, Side) {
        let term = self.term.lock();
        let offset = term.grid().display_offset() as i32;
        let x = ((pos.x - rect.left()) / cell.x).max(0.0);
        let y = ((pos.y - rect.top()) / cell.y).max(0.0);
        let col = (x as usize).min(term.columns().saturating_sub(1));
        let row = (y as usize).min(term.screen_lines().saturating_sub(1)) as i32;
        let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
        (Point::new(Line(row - offset), Column(col)), side)
    }

    /// Celda (columna, fila de la pantalla) bajo una posición, para reportarla al programa.
    pub fn mouse_cell(&self, rect: Rect, cell: Vec2, pos: Pos2) -> (usize, usize) {
        let col = (((pos.x - rect.left()) / cell.x).max(0.0) as usize).min(self.cols.saturating_sub(1));
        let row = (((pos.y - rect.top()) / cell.y).max(0.0) as usize).min(self.rows.saturating_sub(1));
        (col, row)
    }

    /// Reporta un evento del ratón al programa que lo pidió (vim, htop, lazygit, las TUIs de los agentes).
    /// `code`: 0 izquierdo, 1 medio, 2 derecho, 64/65 rueda; +32 si es movimiento.
    pub fn mouse_report(&mut self, code: u8, (col, row): (usize, usize), pressed: bool, mods: egui::Modifiers) {
        let mode = self.mode();
        let mods_bits = (mods.shift as u8) * 4 + (mods.alt as u8) * 8 + (mods.ctrl as u8) * 16;
        let bytes = mouse_bytes(code + mods_bits, col, row, pressed, mode.contains(TermMode::SGR_MOUSE));
        if let Some(b) = bytes {
            self.last_input = Instant::now();
            self.notifier.notify(b);
        }
    }

    pub fn mouse_down(&mut self, rect: Rect, cell: Vec2, pos: Pos2, clicks: u32) {
        let (point, side) = self.point_at(rect, cell, pos);
        let ty = match clicks {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.lock().selection = Some(Selection::new(ty, point, side));
        self.selecting = true;
    }

    pub fn mouse_drag(&mut self, rect: Rect, cell: Vec2, pos: Pos2) {
        if !self.selecting {
            return;
        }
        let (point, side) = self.point_at(rect, cell, pos);
        if let Some(sel) = self.term.lock().selection.as_mut() {
            sel.update(point, side);
        }
    }

    pub fn mouse_up(&mut self) {
        self.selecting = false;
        let mut term = self.term.lock();
        if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
            term.selection = None;
        }
    }

    pub fn display_offset(&self) -> i32 {
        self.term.lock().grid().display_offset() as i32
    }

    /// Lleva la vista hasta un punto del historial si no se está viendo.
    pub fn scroll_to(&self, point: Point) {
        self.term.lock().scroll_to_point(point);
    }

    /// `[terminal] cursor_blink` al recargar la config.
    pub fn set_cursor_blink(&self, blink: bool) {
        self.cursor.lock().unwrap_or_else(|e| e.into_inner()).blink = blink;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, painter: &Painter, rect: Rect, cell: Vec2, font: &FontId, glyph_h: f32, theme: &Theme, view: View) {
        // Translúcido: el fondo ya lo pintó el panel central una sola vez (si se apilara, sería más opaco).
        if theme.fill.is_opaque() {
            painter.rect_filled(rect, 0.0, theme.bg);
        }
        let term = self.term.lock();
        let mut mono_cache = self.mono_glyphs.lock().unwrap_or_else(|e| e.into_inner());
        // El cursor que se dibuja sale de lo que pide el programa con histéresis (ver cursor.rs).
        let mut cursor_filter = |raw: crate::cursor::Raw| {
            let now = Instant::now();
            let (look, wake) = self.cursor.lock().unwrap_or_else(|e| e.into_inner()).update(raw, now, self.last_input);
            if let Some(w) = wake {
                painter.ctx().request_repaint_after(w);
            }
            if crate::cursor::debug_enabled() {
                static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
                let t = now.saturating_duration_since(*T0.get_or_init(|| now)).as_millis();
                let drawn =
                    look.map_or("none".to_string(), |l| format!("{:?}/{}", l.shape, if l.focused { "lleno" } else { "hueco" }));
                eprintln!(
                    "cursor-debug t={t} pane={} focused={} show={} shape={:?} drawn={drawn}",
                    self.id, raw.focused, raw.visible, raw.shape
                );
            }
            look
        };
        paint_term(&term, painter, rect, cell, font, glyph_h, theme, view, &mut mono_cache, Some(&mut cursor_filter), || {
            // Las imágenes van encima del texto (sus celdas son espacios) y debajo del cursor.
            self.paint_images(painter, rect, cell, &term);
        });
    }
}

/// Tope de entradas en [`MonoGlyphCache`] para acotar la memoria por panel.
const MAX_MONO_GLYPH_CACHE: usize = 2048;

/// Margen permitido al comparar `glyph_width(font, c)` con `cell.x`: absorbe el redondeo en coma
/// flotante de `epaint`, pero rechaza cualquier símbolo proporcional de las fuentes de respaldo.
const MONO_WIDTH_TOLERANCE: f32 = 0.1;

/// Caché por panel de si un carácter no ASCII avanza exactamente una celda (`cell.x`).
#[derive(Default)]
struct MonoGlyphCache {
    key: (u32, u32, u32),
    by_char: HashMap<char, bool>,
}

impl MonoGlyphCache {
    fn is_cell_width(&mut self, key: (u32, u32, u32), cell_x: f32, c: char, measure: impl FnOnce(char) -> f32) -> bool {
        if self.key != key {
            self.key = key;
            self.by_char.clear();
        }
        if let Some(&ok) = self.by_char.get(&c) {
            return ok;
        }
        let w = measure(c);
        let ok = w > 0.0 && (w - cell_x).abs() <= MONO_WIDTH_TOLERANCE;
        if self.by_char.len() >= MAX_MONO_GLYPH_CACHE {
            self.by_char.clear();
        }
        self.by_char.insert(c, ok);
        ok
    }
}

/// Celda ya resuelta (color, guardia de secretos, cursor, emoji) lista para partir en corridas.
#[derive(Clone, Copy)]
struct PaintCell<'a> {
    line: i32,
    col: usize,
    c: char,
    fg: Color32,
    flags: Flags,
    zerowidth: &'a [char],
    masked: bool,
    at_cursor: bool,
    color_emoji: bool,
}

/// Tramo de texto emitido al pintar una fila: corrida/glifo normal o emoji a color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextPiece<'a> {
    Glyphs { line: i32, col: usize, text: &'a str, fg: Color32 },
    ColorEmoji { line: i32, col: usize, text: &'a str, width_cells: u8, fg: Color32 },
}

/// Agrupa celdas contiguas de ancho 1 y mismo `fg` (ASCII y Unicode monoespaciado: bordes de TUIs,
/// bloques, flechas, tildes) en una sola llamada `painter.text` por tramo, cortando cuando una celda
/// requiere pintado individual.
struct RunGrouper {
    run: String,
    start: (i32, usize),
    color: Color32,
    next_col: usize,
    scratch: String,
}

impl RunGrouper {
    fn new() -> Self {
        Self { run: String::new(), start: (0, 0), color: Color32::TRANSPARENT, next_col: usize::MAX, scratch: String::new() }
    }

    fn flush(&mut self, emit: &mut impl FnMut(TextPiece<'_>)) {
        let trimmed = self.run.trim_end_matches(' ');
        if !trimmed.is_empty() {
            emit(TextPiece::Glyphs { line: self.start.0, col: self.start.1, text: trimmed, fg: self.color });
        }
        self.run.clear();
        self.next_col = usize::MAX;
    }

    fn push(&mut self, cell: PaintCell<'_>, mut is_mono_width: impl FnMut(char) -> bool, emit: &mut impl FnMut(TextPiece<'_>)) {
        let has_zw = !cell.masked && !cell.zerowidth.is_empty();
        let hidden = cell.flags.contains(Flags::HIDDEN);
        let visible = !hidden && ((cell.c != ' ' && cell.c != '\t') || has_zw);

        if !visible {
            if cell.at_cursor || cell.masked || cell.flags.contains(Flags::WIDE_CHAR) {
                self.flush(emit);
            } else if cell.fg == self.color && self.start.0 == cell.line && self.next_col == cell.col && !self.run.is_empty() {
                // Espacios dentro de un bloque del mismo color: se mantienen en el bloque.
                self.run.push(' ');
                self.next_col = cell.col + 1;
            }
            return;
        }

        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        let joinable = !wide
            && !cell.at_cursor
            && !cell.masked
            && !cell.color_emoji
            && !has_zw
            && !cell.c.is_control()
            && (cell.c.is_ascii() || is_mono_width(cell.c));

        if joinable {
            if cell.fg == self.color && self.start.0 == cell.line && self.next_col == cell.col && !self.run.is_empty() {
                self.run.push(cell.c);
                self.next_col = cell.col + 1;
            } else {
                self.flush(emit);
                self.run.push(cell.c);
                self.start = (cell.line, cell.col);
                self.color = cell.fg;
                self.next_col = cell.col + 1;
            }
            return;
        }

        self.flush(emit);
        let mut buf = [0u8; 4];
        let text = if has_zw {
            self.scratch.clear();
            self.scratch.push(if cell.c == '\t' { ' ' } else { cell.c });
            self.scratch.extend(cell.zerowidth.iter().copied());
            self.scratch.as_str()
        } else {
            cell.c.encode_utf8(&mut buf)
        };
        if cell.color_emoji {
            let width_cells = if wide { 2 } else { 1 };
            emit(TextPiece::ColorEmoji { line: cell.line, col: cell.col, text, width_cells, fg: cell.fg });
        } else {
            emit(TextPiece::Glyphs { line: cell.line, col: cell.col, text, fg: cell.fg });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_term<T: EventListener>(
    term: &Term<T>,
    painter: &Painter,
    rect: Rect,
    cell: Vec2,
    font: &FontId,
    glyph_h: f32,
    theme: &Theme,
    view: View,
    mono_cache: &mut MonoGlyphCache,
    // Lo que pide el programa → lo que se dibuja (histéresis por panel). `None` = tal cual (tests).
    cursor_filter: Option<&mut dyn FnMut(crate::cursor::Raw) -> Option<crate::cursor::Look>>,
    paint_overlays: impl FnOnce(),
) {
    let View { focused, marks, hidden } = view;
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let text_dy = ((cell.y - glyph_h) / 2.0).max(0.0);
    let cell_pos = |line: i32, col: usize| pos2(rect.left() + col as f32 * cell.x, rect.top() + line as f32 * cell.y);

    let raw = crate::cursor::Raw {
        visible: content.mode.contains(TermMode::SHOW_CURSOR) && content.cursor.shape != CursorShape::Hidden,
        shape: content.cursor.shape,
        point: content.cursor.point,
        focused,
    };
    let look = match cursor_filter {
        Some(f) => f(raw),
        None => raw.visible.then_some(crate::cursor::Look { shape: raw.shape, point: raw.point, focused: raw.focused }),
    };
    let show_cursor = look.is_some();
    let cursor_line = look.map_or(-1, |l| l.point.line.0 + offset);
    let cursor_col = look.map_or(0, |l| l.point.column.0);
    let mut cursor_char = (' ', theme.bg);
    // Emoji a color (`None` si está apagado): la fuente ya del tamaño que cabe en dos celdas.
    let emoji = crate::glyphs::emoji_font(painter.ctx(), font, cell);
    let cache_key = (font.size.to_bits(), cell.x.to_bits(), glyph_h.to_bits());
    let mut grouper = RunGrouper::new();
    let mut emit = |piece: TextPiece<'_>| match piece {
        TextPiece::Glyphs { line, col, text, fg } => {
            let p = cell_pos(line, col);
            painter.text(pos2(p.x, p.y + text_dy), Align2::LEFT_TOP, text, font.clone(), fg);
        }
        TextPiece::ColorEmoji { line, col, text, width_cells, fg } => {
            if let Some(ef) = emoji.as_ref() {
                let p = cell_pos(line, col);
                paint_color_emoji(painter, text, Rect::from_min_size(p, vec2(cell.x * width_cells as f32, cell.y)), ef, fg);
            }
        }
    };

    for indexed in content.display_iter {
        let cell_ref = indexed.cell;
        let line = indexed.point.line.0 + offset;
        let col = indexed.point.column.0;
        let flags = cell_ref.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let bold = flags.contains(Flags::BOLD);
        let mut fg = theme.resolve(cell_ref.fg, content.colors, bold);
        let mut bg = theme.resolve(cell_ref.bg, content.colors, false);
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if flags.contains(Flags::DIM) {
            fg = dim(fg);
        }
        if content.selection.is_some_and(|s| s.contains(indexed.point)) {
            bg = theme.selection;
        }
        let mut underline = crate::underline::Style::of(flags);
        let mut underline_color = cell_ref.underline_color().map(|c| theme.resolve(c, content.colors, false));
        for m in marks.iter().filter(|m| m.range.contains(&indexed.point)) {
            if let Some(c) = m.bg {
                bg = c;
            }
            if let Some(c) = m.fg {
                fg = c;
            }
            if m.underline {
                // Los links bajo el ratón y las etiquetas: línea simple del color del texto.
                underline = Some(crate::underline::Style::Single);
                underline_color = None;
            }
        }
        let width = if flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
        let p = cell_pos(line, col);
        if bg != theme.bg {
            painter.rect_filled(Rect::from_min_size(p, vec2(cell.x * width, cell.y)), 0.0, bg);
        }
        let masked = hidden.iter().any(|h| h.line == line && h.cols.contains(&col));
        let c = if masked { crate::secrets_guard::DOT } else { glyph_fallback(cell_ref.c) };
        let at_cursor = line == cursor_line && col == cursor_col;
        if at_cursor {
            cursor_char = (if masked { c } else { cell_ref.c }, bg);
        }

        let zw = cell_ref.zerowidth().unwrap_or(&[]);
        let color_emoji = emoji.is_some() && !masked && crate::glyphs::is_emoji_presentation(c);
        grouper.push(
            PaintCell { line, col, c, fg, flags, zerowidth: zw, masked, at_cursor: show_cursor && at_cursor, color_emoji },
            |ch| mono_cache.is_cell_width(cache_key, cell.x, ch, |q| painter.ctx().fonts_mut(|f| f.glyph_width(font, q))),
            &mut emit,
        );

        if let Some(style) = underline {
            let color = underline_color.unwrap_or(fg);
            crate::underline::paint(painter, style, p.x, p.x + cell.x * width, p.y + cell.y, cell.x, rect.left(), color);
        }
        if flags.contains(Flags::STRIKEOUT) {
            let y = p.y + cell.y / 2.0;
            painter.hline(p.x..=p.x + cell.x * width, y, Stroke::new(1.0, fg));
        }
    }
    grouper.flush(&mut emit);
    paint_overlays();

    if let Some(look) = look
        && cursor_line >= 0
        && (cursor_line as usize) < term.screen_lines()
    {
        let p = cell_pos(cursor_line, cursor_col);
        let r = Rect::from_min_size(p, cell);
        match (look.focused, look.shape) {
            (true, CursorShape::Block) => {
                painter.rect_filled(r, 1.0, theme.cursor);
                if cursor_char.0 != ' ' {
                    let mut buf = [0u8; 4];
                    let s = cursor_char.0.encode_utf8(&mut buf);
                    painter.text(pos2(p.x, p.y + text_dy), Align2::LEFT_TOP, &*s, font.clone(), theme.bg);
                }
            }
            (true, CursorShape::Beam) => {
                painter.rect_filled(Rect::from_min_size(p, vec2(2.0, cell.y)), 0.0, theme.cursor);
            }
            (true, CursorShape::Underline) => {
                painter.rect_filled(Rect::from_min_size(pos2(p.x, p.y + cell.y - 2.0), vec2(cell.x, 2.0)), 0.0, theme.cursor);
            }
            _ => {
                painter.rect_stroke(r.shrink(0.5), 1.0, Stroke::new(1.0, theme.cursor), egui::StrokeKind::Inside);
            }
        }
    }
}

impl Pane {
    /// Tapa las celdas ancladas a una imagen con su trozo de textura (ver graphics.rs). Las texturas
    /// se suben acá, en el hilo de la interfaz; el lector solo decodifica.
    fn paint_images(&self, painter: &Painter, rect: Rect, cell: Vec2, term: &Term<Listener>) {
        let Some(images) = &self.images else { return };
        let mut store = images.store.lock();
        crate::graphics::sweep(term, &mut store, Instant::now());
        let draws = crate::graphics::visible(term, &mut store);
        let Ok(mut cache) = self.textures.lock() else { return };
        let (seen, textures) = &mut *cache;
        if *seen != store.version {
            textures.retain(|k, _| store.image(*k).is_some());
            *seen = store.version;
        }
        for d in draws {
            let tex = match textures.get(&d.image) {
                Some(t) => t.clone(),
                None => {
                    // Las que todavía se decodifican no llegan acá (`visible` las salta).
                    let Some((img, rgba)) = store.image(d.image).and_then(|i| Some((i, i.rgba.as_ref()?))) else { continue };
                    let max = painter.ctx().input(|i| i.max_texture_side) as u32;
                    let color = match crate::graphics::fit(img.w, img.h, rgba, max) {
                        Some((w, h, px)) => egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px),
                        None => egui::ColorImage::from_rgba_unmultiplied([img.w as usize, img.h as usize], rgba),
                    };
                    let t = painter.ctx().load_texture(format!("nictalope-img-{}", d.image), color, egui::TextureOptions::LINEAR);
                    textures.insert(d.image, t.clone());
                    t
                }
            };
            let at = |x: f32, y: f32| pos2(rect.left() + x * cell.x, rect.top() + y * cell.y);
            let uv = Rect::from_min_max(pos2(d.uv[0], d.uv[1]), pos2(d.uv[2], d.uv[3]));
            painter.image(tex.id(), Rect::from_min_max(at(d.x0, d.y0), at(d.x1, d.y1)), uv, Color32::WHITE);
        }
    }
}

/// Un emoji a color centrado en sus celdas (dos, si alacritty lo marcó `WIDE_CHAR`). egui no tiñe
/// los glifos a color; `fg` solo cuenta si la fuente a color no trae ese emoji y sale el monocromo.
fn paint_color_emoji(painter: &Painter, s: &str, cells: Rect, font: &FontId, fg: Color32) {
    painter.text(cells.center(), Align2::CENTER_CENTER, s, font.clone(), fg);
}

/// Secuencia de un evento del ratón: SGR (`CSI < b;x;y M/m`) o la clásica X10 (`CSI M` + 3 bytes).
fn mouse_bytes(code: u8, col: usize, row: usize, pressed: bool, sgr: bool) -> Option<Vec<u8>> {
    let (x, y) = (col + 1, row + 1);
    if sgr {
        return Some(format!("\x1b[<{code};{x};{y}{}", if pressed { 'M' } else { 'm' }).into_bytes());
    }
    // X10 no sabe qué botón se soltó (3 = «soltado») y no llega más allá de la columna 223.
    let code = if pressed { code } else { 3 + (code & 0b1_1100) };
    if x > 223 || y > 223 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', 32 + code, 32 + x as u8, 32 + y as u8])
}

/// Con qué se abre el proceso de un panel.
struct Launch {
    shell: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    env: HashMap<String, String>,
    /// Para `nictalope daemon list`.
    label: String,
}

/// El PTY del panel: en el daemon si está prendido (y responde), si no en la app como siempre.
fn open_pty(id: PaneId, cfg: &Config, launch: Launch, ws: WindowSize) -> anyhow::Result<Opened> {
    let Launch { shell, args, cwd, env, label } = launch;
    #[cfg(unix)]
    if cfg.daemon.active() {
        // El daemon pudo nacer de otra ejecución: se le pasa el entorno entero de esta.
        let mut full: HashMap<String, String> = std::env::vars().collect();
        full.extend(env.clone());
        let spec = crate::daemon::SpawnSpec {
            program: shell.clone(),
            args: args.clone(),
            cwd: cwd.clone(),
            env: full,
            size: crate::daemon::Size { cols: ws.num_cols, rows: ws.num_lines, cell_w: ws.cell_width, cell_h: ws.cell_height },
            window_id: id,
            label,
        };
        match crate::daemon::spawn(&cfg.daemon, spec) {
            Ok(remote) => return Ok(Opened::Remote(remote)),
            Err(e) => eprintln!("nictalope: sin daemon ({e}); el panel corre dentro de la app"),
        }
    }
    #[cfg(not(unix))]
    let _ = (cfg, label);
    // En Windows Options tiene además `escape_args`.
    #[allow(clippy::needless_update)]
    let opts = tty::Options {
        shell: Some(Shell::new(shell, args)),
        working_directory: cwd,
        drain_on_exit: false,
        env,
        ..Default::default()
    };
    Ok(Opened::Local(tty::new(&opts, ws, id)?))
}

/// Lo que envuelve al PTY (grabación, avisos de agy, marcas e imágenes) y el emulador que lo lee.
struct Wrap {
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    rec: crate::record::Tap,
    marks: crate::shell_marks::Marks,
    images: Option<crate::graphics::Filter>,
    watch: crate::agy_osc::Watch,
    notify: crate::osc_notify::Watch,
}

impl Wrap {
    /// Arranca el hilo del `EventLoop` sobre `pty` (local o del daemon: lo de arriba es igual).
    fn run<P: EventedPty + OnResize + Send + 'static>(self, pty: P) -> anyhow::Result<Notifier> {
        let mut pty =
            crate::record::RecPty::new(pty, self.rec).with_watch(self.watch).with_notify(self.notify).with_marks(self.marks);
        if let Some(filter) = self.images {
            pty = pty.with_images(filter);
        }
        let event_loop = EventLoop::new(self.term, self.listener, pty, false, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();
        Ok(notifier)
    }
}

/// Shell por defecto: $SHELL en macOS/Linux (zsh o bash si falta) y PowerShell en Windows.
fn default_shell() -> String {
    if cfg!(windows) {
        return "powershell.exe".into();
    }
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if cfg!(target_os = "macos") { "/bin/zsh".into() } else { "/bin/bash".into() })
}

/// Argumentos para abrir el shell, con un comando opcional que corre primero y deja el shell abierto.
pub fn shell_args(shell: &str, command: Option<&str>) -> Vec<String> {
    let name = shell.rsplit(['/', '\\']).next().unwrap_or(shell).to_lowercase();
    let name = name.trim_end_matches(".exe");
    match (name, command) {
        ("powershell" | "pwsh", Some(c)) => vec!["-NoLogo".into(), "-NoExit".into(), "-Command".into(), c.into()],
        ("powershell" | "pwsh", None) => vec!["-NoLogo".into()],
        ("cmd", Some(c)) => vec!["/K".into(), c.into()],
        ("cmd", None) => vec![],
        ("fish" | "nu", Some(c)) => vec!["-l".into(), "-c".into(), format!("{c}; exec {shell} -l")],
        (_, Some(c)) => vec!["-l".into(), "-i".into(), "-c".into(), format!("{c}; exec {shell} -l")],
        (_, None) => vec!["-l".into()],
    }
}

/// A `claude` le asignamos un `--session-id` propio para saber qué transcript es de este panel
/// y poder retomarlo con `--resume` al reabrir nictalope.
pub fn prepare_command(cmd: &str) -> (String, Option<String>) {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    if words.first() != Some(&"claude") {
        return (cmd.to_string(), None);
    }
    let flag_value = |flags: &[&str]| words.windows(2).find(|w| flags.contains(&w[0])).map(|w| w[1].to_string());
    if let Some(id) = flag_value(&["--session-id", "--resume", "-r"]) {
        return (cmd.to_string(), Some(id));
    }
    let takes_over = words.iter().any(|w| matches!(*w, "-c" | "--continue" | "-p" | "--print" | "--resume" | "-r"));
    if takes_over {
        return (cmd.to_string(), None);
    }
    let id = uuid::Uuid::new_v4().to_string();
    (format!("{cmd} --session-id {id}"), Some(id))
}

/// Guardamos el comando sin el `--session-id` generado (el id va aparte).
fn strip_session_flag(cmd: &str) -> String {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let mut out = Vec::new();
    let mut skip = false;
    for w in words {
        if skip {
            skip = false;
            continue;
        }
        if w == "--session-id" {
            skip = true;
            continue;
        }
        out.push(w);
    }
    out.join(" ")
}

impl Drop for Pane {
    fn drop(&mut self) {
        // Cerrar el panel cierra su grabación (y la deja válida) antes de soltar el PTY.
        let _ = self.rec.stop();
        // Con el daemon, esto solo desconecta (ver `end_process`).
        let _ = self.notifier.0.send(Msg::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakeups_are_coalesced_until_the_ui_drains_them() {
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = Arc::new(Wake::default());
        let l = Listener { id: 7, tx, ctx: egui::Context::default(), wake: wake.clone() };
        for _ in 0..5 {
            l.send_event(Event::Wakeup);
        }
        assert_eq!(rx.try_iter().count(), 1, "one wakeup in flight");
        l.send_event(Event::Wakeup);
        assert_eq!(rx.try_iter().count(), 0, "still pending until drained");
        wake.drained();
        l.send_event(Event::Wakeup);
        l.send_event(Event::Wakeup);
        assert_eq!(rx.try_iter().count(), 1);
        // Everything else always goes through (titles, bells, replies to the program).
        l.send_event(Event::Title("a".into()));
        l.send_event(Event::Bell);
        assert_eq!(rx.try_iter().count(), 2);
    }

    #[test]
    fn output_frames_are_capped_and_offscreen_panes_wait() {
        let clock = RepaintClock::new();
        assert_eq!(clock.output_delay(false), OFFSCREEN_REPAINT);
        clock.frame(false);
        let idle = clock.output_delay(true);
        assert!(idle > Duration::from_millis(OUTPUT_FRAME_INTERACTIVE) && idle <= Duration::from_millis(OUTPUT_FRAME_IDLE));
        clock.frame(true);
        let typing = clock.output_delay(true);
        assert!(typing > Duration::ZERO && typing <= Duration::from_millis(OUTPUT_FRAME_INTERACTIVE));
        std::thread::sleep(Duration::from_millis(OUTPUT_FRAME_IDLE + 5));
        assert_eq!(clock.output_delay(true), Duration::ZERO, "a frame long ago: repaint now");
        assert_eq!(clock.output_delay(false), OFFSCREEN_REPAINT);
    }

    #[test]
    fn shell_args_per_platform() {
        assert_eq!(shell_args("/bin/zsh", None), vec!["-l"]);
        assert_eq!(shell_args("/bin/zsh", Some("claude"))[3], "claude; exec /bin/zsh -l");
        assert_eq!(shell_args("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", Some("claude"))[1], "-NoExit");
        assert_eq!(shell_args("cmd.exe", Some("codex")), vec!["/K", "codex"]);
    }

    #[test]
    fn mouse_reports() {
        assert_eq!(mouse_bytes(0, 4, 2, true, true), Some(b"\x1b[<0;5;3M".to_vec()));
        assert_eq!(mouse_bytes(0, 4, 2, false, true), Some(b"\x1b[<0;5;3m".to_vec()));
        assert_eq!(mouse_bytes(64, 0, 0, true, true), Some(b"\x1b[<64;1;1M".to_vec()));
        assert_eq!(mouse_bytes(0, 0, 0, true, false), Some(vec![0x1b, b'[', b'M', 32, 33, 33]));
        assert_eq!(mouse_bytes(16, 0, 0, false, false), Some(vec![0x1b, b'[', b'M', 32 + 3 + 16, 33, 33]));
        assert_eq!(mouse_bytes(0, 300, 0, true, false), None);
    }

    #[test]
    fn claude_gets_its_own_session_id() {
        let (cmd, id) = prepare_command("claude --model haiku");
        assert!(cmd.contains("--session-id") && id.is_some());
        assert_eq!(prepare_command("claude --resume abc").1.as_deref(), Some("abc"));
        assert_eq!(prepare_command("codex").1, None);
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum OwnedPiece {
        Glyphs { line: i32, col: usize, text: String, fg: Color32 },
        ColorEmoji { line: i32, col: usize, text: String, width_cells: u8, fg: Color32 },
    }

    fn plain_cell(line: i32, col: usize, c: char, fg: Color32) -> PaintCell<'static> {
        PaintCell { line, col, c, fg, flags: Flags::empty(), zerowidth: &[], masked: false, at_cursor: false, color_emoji: false }
    }

    fn collect_runs(cells: &[PaintCell<'_>], mut is_mono: impl FnMut(char) -> bool) -> Vec<OwnedPiece> {
        let mut grouper = RunGrouper::new();
        let mut out = Vec::new();
        let mut emit = |piece: TextPiece<'_>| match piece {
            TextPiece::Glyphs { line, col, text, fg } => {
                out.push(OwnedPiece::Glyphs { line, col, text: text.to_string(), fg });
            }
            TextPiece::ColorEmoji { line, col, text, width_cells, fg } => {
                out.push(OwnedPiece::ColorEmoji { line, col, text: text.to_string(), width_cells, fg });
            }
        };
        for &c in cells {
            grouper.push(c, &mut is_mono, &mut emit);
        }
        grouper.flush(&mut emit);
        out
    }

    fn row_cells(line: i32, s: &str, fg: Color32) -> Vec<PaintCell<'static>> {
        s.chars().enumerate().map(|(col, c)| plain_cell(line, col, c, fg)).collect()
    }

    #[test]
    fn tui_unicode_borders_and_text_group_into_single_run_per_row() {
        let fg = Color32::WHITE;
        let rows = ["╭──────┬──────╮", "│ hola │ café │", "│ █▓▒░ │ ←↑→↓ │", "╰──────┴──────╯"];
        let mut all = Vec::new();
        for (line, r) in rows.iter().enumerate() {
            all.extend(row_cells(line as i32, r, fg));
        }
        let pieces = collect_runs(&all, |_| true);
        assert_eq!(
            pieces,
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "╭──────┬──────╮".into(), fg },
                OwnedPiece::Glyphs { line: 1, col: 0, text: "│ hola │ café │".into(), fg },
                OwnedPiece::Glyphs { line: 2, col: 0, text: "│ █▓▒░ │ ←↑→↓ │".into(), fg },
                OwnedPiece::Glyphs { line: 3, col: 0, text: "╰──────┴──────╯".into(), fg },
            ]
        );
    }

    #[test]
    fn run_splits_on_fg_change() {
        let cyan = Color32::from_rgb(0, 200, 220);
        let green = Color32::from_rgb(80, 220, 100);
        let mut cells = row_cells(0, "│███│", cyan);
        for c in &mut cells[1..4] {
            c.fg = green;
        }
        let pieces = collect_runs(&cells, |_| true);
        assert_eq!(
            pieces,
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "│".into(), fg: cyan },
                OwnedPiece::Glyphs { line: 0, col: 1, text: "███".into(), fg: green },
                OwnedPiece::Glyphs { line: 0, col: 4, text: "│".into(), fg: cyan },
            ]
        );
    }

    #[test]
    fn run_splits_on_wide_char() {
        let fg = Color32::WHITE;
        // Col 0..2: "──", Col 2: '漢' (WIDE_CHAR, el espaciador en col 3 se salta antes), Col 4..6: "──"
        let cells = vec![
            plain_cell(0, 0, '─', fg),
            plain_cell(0, 1, '─', fg),
            PaintCell { flags: Flags::WIDE_CHAR, ..plain_cell(0, 2, '漢', fg) },
            plain_cell(0, 4, '─', fg),
            plain_cell(0, 5, '─', fg),
        ];
        let pieces = collect_runs(&cells, |_| true);
        assert_eq!(
            pieces,
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "──".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 2, text: "漢".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 4, text: "──".into(), fg },
            ]
        );
    }

    #[test]
    fn run_splits_on_masked_secret_cells() {
        let fg = Color32::WHITE;
        let dot = crate::secrets_guard::DOT;
        let cells = vec![
            plain_cell(0, 0, 'k', fg),
            plain_cell(0, 1, '=', fg),
            PaintCell { masked: true, ..plain_cell(0, 2, dot, fg) },
            PaintCell { masked: true, ..plain_cell(0, 3, dot, fg) },
            plain_cell(0, 4, 'z', fg),
            plain_cell(0, 5, '9', fg),
        ];
        let pieces = collect_runs(&cells, |_| true);
        assert_eq!(
            pieces,
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "k=".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 2, text: dot.to_string(), fg },
                OwnedPiece::Glyphs { line: 0, col: 3, text: dot.to_string(), fg },
                OwnedPiece::Glyphs { line: 0, col: 4, text: "z9".into(), fg },
            ]
        );
    }

    #[test]
    fn run_splits_on_visible_cursor_and_joins_when_cursor_hidden() {
        let fg = Color32::WHITE;
        // Cursor visible sobre una ligadura/corrida "a->b": corta antes y después de la celda del cursor.
        let mut cells = row_cells(0, "a->b", fg);
        cells[1].at_cursor = true;
        assert_eq!(
            collect_runs(&cells, |_| true),
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "a".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 1, text: "-".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 2, text: ">b".into(), fg },
            ]
        );

        // Cursor oculto (`at_cursor = false`): toda la fila queda en 1 corrida.
        cells[1].at_cursor = false;
        assert_eq!(collect_runs(&cells, |_| true), vec![OwnedPiece::Glyphs { line: 0, col: 0, text: "a->b".into(), fg }]);

        // Cursor visible sobre un espacio intermedio: también vacía la corrida antes del cursor.
        let mut spaced = row_cells(0, "hola mundo", fg);
        spaced[4].at_cursor = true;
        assert_eq!(
            collect_runs(&spaced, |_| true),
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "hola".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 5, text: "mundo".into(), fg },
            ]
        );
    }

    #[test]
    fn run_splits_on_color_emoji_presentation() {
        let fg = Color32::WHITE;
        let cells = vec![
            plain_cell(0, 0, '│', fg),
            PaintCell { flags: Flags::WIDE_CHAR, color_emoji: true, ..plain_cell(0, 1, '🚀', fg) },
            plain_cell(0, 3, '│', fg),
        ];
        assert_eq!(
            collect_runs(&cells, |_| true),
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "│".into(), fg },
                OwnedPiece::ColorEmoji { line: 0, col: 1, text: "🚀".into(), width_cells: 2, fg },
                OwnedPiece::Glyphs { line: 0, col: 3, text: "│".into(), fg },
            ]
        );
    }

    #[test]
    fn run_splits_on_zerowidth_combining_marks_and_control_chars() {
        let fg = Color32::WHITE;
        let acute = ['\u{0301}'];
        let cells = vec![
            plain_cell(0, 0, 'c', fg),
            plain_cell(0, 1, 'a', fg),
            plain_cell(0, 2, 'f', fg),
            PaintCell { zerowidth: &acute, ..plain_cell(0, 3, 'e', fg) },
            plain_cell(0, 4, '!', fg),
            plain_cell(0, 5, '\x01', fg),
            plain_cell(0, 6, 'x', fg),
        ];
        assert_eq!(
            collect_runs(&cells, |_| true),
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "caf".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 3, text: "e\u{0301}".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 4, text: "!".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 5, text: "\x01".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 6, text: "x".into(), fg },
            ]
        );
    }

    #[test]
    fn run_splits_when_fallback_glyph_width_differs_from_cell_x() {
        let fg = Color32::WHITE;
        let cells = row_cells(0, "──✻──", fg);
        // '✻' viene de una fuente proporcional cuyo avance no coincide con `cell.x`.
        let pieces = collect_runs(&cells, |c| c != '✻');
        assert_eq!(
            pieces,
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "──".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 2, text: "✻".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 3, text: "──".into(), fg },
            ]
        );
    }

    #[test]
    fn spaces_keep_active_run_without_starting_or_trailing() {
        let fg = Color32::WHITE;
        let other = Color32::RED;
        // Espacios iniciales no abren corrida; los intermedios se conservan; los finales se recortan.
        let cells = row_cells(0, "   │ hola   café │    ", fg);
        assert_eq!(
            collect_runs(&cells, |_| true),
            vec![OwnedPiece::Glyphs { line: 0, col: 3, text: "│ hola   café │".into(), fg }]
        );

        // Si un espacio intermedio tiene otro `fg`, corta la corrida y no deja espacios colgando.
        let mut split_space = row_cells(0, "ab  cd", fg);
        split_space[3].fg = other;
        assert_eq!(
            collect_runs(&split_space, |_| true),
            vec![
                OwnedPiece::Glyphs { line: 0, col: 0, text: "ab".into(), fg },
                OwnedPiece::Glyphs { line: 0, col: 4, text: "cd".into(), fg },
            ]
        );

        // Celdas con Flags::HIDDEN no se pintan.
        let mut hidden_row = row_cells(0, "abcd", fg);
        hidden_row[1].flags = Flags::HIDDEN;
        hidden_row[2].flags = Flags::HIDDEN;
        assert_eq!(collect_runs(&hidden_row, |_| true), vec![OwnedPiece::Glyphs { line: 0, col: 0, text: "a  d".into(), fg }]);
    }

    #[test]
    fn mono_glyph_cache_memoizes_invalidates_and_bounds_entries() {
        let mut cache = MonoGlyphCache::default();
        let key1 = (13.0f32.to_bits(), 8.0f32.to_bits(), 16.0f32.to_bits());
        let mut calls = 0usize;
        assert!(cache.is_cell_width(key1, 8.0, '─', |_| {
            calls += 1;
            8.05
        }));
        assert!(cache.is_cell_width(key1, 8.0, '─', |_| {
            calls += 1;
            99.0
        }));
        assert_eq!(calls, 1, "la segunda consulta debe salir de la caché");

        assert!(!cache.is_cell_width(key1, 8.0, '✻', |_| 9.4));
        assert!(!cache.is_cell_width(key1, 8.0, '∅', |_| 0.0));

        // Cambiar el tamaño/celda invalida la caché.
        let key2 = (14.0f32.to_bits(), 8.6f32.to_bits(), 17.0f32.to_bits());
        assert!(cache.is_cell_width(key2, 8.6, '─', |_| {
            calls += 1;
            8.6
        }));
        assert_eq!(calls, 2);

        // Tope de entradas acotado a MAX_MONO_GLYPH_CACHE.
        for code in 0x2500u32..(0x2500 + MAX_MONO_GLYPH_CACHE as u32 + 64) {
            if let Some(ch) = char::from_u32(code) {
                cache.is_cell_width(key2, 8.6, ch, |_| 8.6);
            }
        }
        assert!(cache.by_char.len() <= MAX_MONO_GLYPH_CACHE);
    }

    #[test]
    fn paint_term_end_to_end_groups_unicode_tui_rows() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

        let ctx = egui::Context::default();
        let font = FontId::monospace(13.0);
        let mut init = ctx.run_ui(egui::RawInput::default(), |_| {});
        init.textures_delta.clear();
        let (cw, gh) = ctx.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let cell = vec2(cw, gh.round());
        let theme = Theme::from_config(&Config::default());

        let mut term = Term::new(term::Config::default(), &TermSize::new(20, 4), VoidListener);
        let mut proc: Processor<StdSyncHandler> = Processor::new();
        proc.advance(&mut term, "\x1b[?25l╭──────┬──────╮\r\n│ hola │ café │\r\n╰──────┴──────╯".as_bytes());

        let mut cache = MonoGlyphCache::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(cell.x * 20.0, cell.y * 4.0));
            let painter = ui.painter_at(rect);
            paint_term(
                &term,
                &painter,
                rect,
                cell,
                &font,
                gh,
                &theme,
                View { focused: false, marks: &[], hidden: &[] },
                &mut cache,
                None,
                || {},
            );
        });
        output.textures_delta.clear();

        let text_shapes = output.shapes.iter().filter(|s| matches!(s.shape, egui::epaint::Shape::Text(_))).count();
        // Si la fuente monoespaciada por defecto de egui mide igual para cajas y 'é', son 3 corridas;
        // en cualquier caso es drásticamente menor que pintar celda a celda (~39 llamadas).
        assert!(text_shapes <= 7, "esperaba pocas corridas por fila, hubo {text_shapes}");
    }
}
