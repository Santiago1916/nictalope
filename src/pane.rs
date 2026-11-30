//! Un panel = un PTY con su shell + el estado del emulador (alacritty_terminal) + su pintado.

use eframe::egui;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Instant;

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
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.tx.send((self.id, event));
        self.ctx.request_repaint();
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
    /// Para pasar el tamaño de celda a píxeles de pantalla.
    ctx: egui::Context,
    /// Celda en píxeles de pantalla con que se informó el último tamaño al PTY.
    cell_px: Vec2,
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
        let listener = Listener { id, tx, ctx: ctx.clone() };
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
            ctx,
            cell_px: Vec2::ZERO,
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

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, painter: &Painter, rect: Rect, cell: Vec2, font: &FontId, glyph_h: f32, theme: &Theme, view: View) {
        let View { focused, marks, hidden } = view;
        // Translúcido: el fondo ya lo pintó el panel central una sola vez (si se apilara, sería más opaco).
        if theme.fill.is_opaque() {
            painter.rect_filled(rect, 0.0, theme.bg);
        }
        let term = self.term.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let text_dy = ((cell.y - glyph_h) / 2.0).max(0.0);
        let cell_pos = |line: i32, col: usize| pos2(rect.left() + col as f32 * cell.x, rect.top() + line as f32 * cell.y);

        // Texto ASCII contiguo con el mismo color se pinta como un solo bloque.
        let mut run = String::new();
        let mut run_start = (0i32, 0usize);
        let mut run_color = Color32::TRANSPARENT;
        let mut run_next_col = usize::MAX;
        let flush = |run: &mut String, start: (i32, usize), color: Color32| {
            if !run.is_empty() {
                let p = cell_pos(start.0, start.1);
                painter.text(pos2(p.x, p.y + text_dy), Align2::LEFT_TOP, run.as_str(), font.clone(), color);
                run.clear();
            }
        };

        let cursor = content.cursor;
        let cursor_line = cursor.point.line.0 + offset;
        let cursor_col = cursor.point.column.0;
        let show_cursor = content.mode.contains(TermMode::SHOW_CURSOR) && cursor.shape != CursorShape::Hidden;
        let mut cursor_char = (' ', theme.bg);
        // Emoji a color (`None` si está apagado): la fuente ya del tamaño que cabe en dos celdas.
        let emoji = crate::glyphs::emoji_font(painter.ctx(), font, cell);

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
            if line == cursor_line && col == cursor_col {
                cursor_char = (if masked { c } else { cell_ref.c }, bg);
            }

            let visible = c != ' ' && c != '\t' && !flags.contains(Flags::HIDDEN);
            if visible {
                if c.is_ascii() && fg == run_color && run_start.0 == line && run_next_col == col {
                    run.push(c);
                    run_next_col = col + 1;
                } else {
                    flush(&mut run, run_start, run_color);
                    if c.is_ascii() {
                        run.push(c);
                        run_start = (line, col);
                        run_color = fg;
                        run_next_col = col + 1;
                    } else {
                        run_next_col = usize::MAX;
                        let mut buf = [0u8; 4];
                        let s = c.encode_utf8(&mut buf);
                        match emoji.as_ref().filter(|_| crate::glyphs::is_emoji_presentation(c)) {
                            Some(ef) => {
                                paint_color_emoji(painter, s, Rect::from_min_size(p, vec2(cell.x * width, cell.y)), ef, fg)
                            }
                            None => {
                                painter.text(pos2(p.x, p.y + text_dy), Align2::LEFT_TOP, &*s, font.clone(), fg);
                            }
                        }
                    }
                }
            } else if fg == run_color && run_start.0 == line && run_next_col == col && !run.is_empty() {
                // Espacios dentro de un bloque del mismo color: se mantienen en el bloque.
                run.push(' ');
                run_next_col = col + 1;
            }

            if let Some(style) = underline {
                let color = underline_color.unwrap_or(fg);
                crate::underline::paint(painter, style, p.x, p.x + cell.x * width, p.y + cell.y, cell.x, rect.left(), color);
            }
            if flags.contains(Flags::STRIKEOUT) {
                let y = p.y + cell.y / 2.0;
                painter.hline(p.x..=p.x + cell.x * width, y, Stroke::new(1.0, fg));
            }
        }
        flush(&mut run, run_start, run_color);
        // Las imágenes van encima del texto (sus celdas son espacios) y debajo del cursor.
        self.paint_images(painter, rect, cell, &term);

        if show_cursor && cursor_line >= 0 && (cursor_line as usize) < term.screen_lines() {
            let p = cell_pos(cursor_line, cursor_col);
            let r = Rect::from_min_size(p, cell);
            match (focused, cursor.shape) {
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
}
