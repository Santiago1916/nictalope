//! La ventana: pestañas, splits, sidebar de agentes, barra de estado y entrada de teclado.

use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::term::TermMode;
use egui::accesskit::Role;
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, EventFilter, FontData, FontDefinitions, FontFamily, FontId, Id, Key,
    Layout, Margin, Rect, RichText, Sense, Stroke, Vec2, ViewportCommand, vec2,
};

use crate::config::{self, Config, hex};
use crate::finder::{self, Found, HintResult, Hints, Kind, Patterns, Search};
use crate::i18n::{self, Lang, t, tf};
use crate::job::{Job, Poll};
use crate::keys::{Action, Combo, parse_list};
use crate::layout::{
    Dir, Divider, Node, PaneId, Tab, Zone, attach_node_to_active, attach_tab, detach_pane_from_tabs, reorder_tabs,
};
use crate::palette::{Choice, Item, Palette};
use crate::pane::{Mark, Pane, Status, Theme, View};
use crate::pet::{self, Mood, Pet};
use crate::platform::{self, IS_MAC};
use crate::profiles;
use crate::sessions::{self, PaneProc, Target, Targets};
use crate::state::{self, SavedNode, State};
use crate::themes;
use crate::tips::{TIPS, TipAction};
use crate::ui_kit;
use crate::updates::{self, CheckResult, InstallProgress, Release};

mod a11y_view;
mod agy_view;
mod api_view;
mod attempts_view;
mod bridge_view;
mod browser_view;
mod budget_view;
mod cauce_view;
mod checkpoints_view;
mod chrome_view;
mod close_view;
mod composer_view;
mod daemon_view;
mod dev_view;
mod distribution_view;
mod feature;
mod flight_view;
mod git_info_view;
mod helpers;
mod ide_view;
mod image_preview_view;
mod metrics_view;
mod notes_view;
mod orchestrate_view;
mod osc_notify_view;
mod palette_view;
mod pets_view;
mod plugin_agent_view;
mod plugins_view;
mod pr_feedback_view;
mod project_view;
mod quick_view;
mod quota_view;
mod reader_view;
mod remote_view;
mod review_view;
mod secrets_view;
mod settings_plugins;
mod settings_view;
mod share_view;
mod shell_marks_view;
mod ship_view;
mod sidebar_context_view;
mod sidebar_rail_view;
mod sidebar_view;
mod stuck_view;
mod system_metrics_view;
pub(crate) mod tasks_view;
mod term_input;
mod terminals_view;
mod translucency_view;
mod triggers_view;
mod ui_kit_view;
mod unattended_view;
mod vault_view;
mod verify_view;
mod voice_view;
mod welcome_view;
mod workflow_view;
mod workspace_view;

use dev_view::has_demo_env;
use helpers::{
    build_keymap, clean_title, fit_tail, fmt_age, folder_name, hyperlink_at, install_fonts, is_shell, leaves, lift, luminance,
    notify_done, short_path, spawn_bg_watcher, text_width, truncate, until,
};
pub use helpers::{fmt_tokens, write_bmp};

/// Lo que se arrastra hacia el terminal o la barra de pestañas.
#[derive(Clone, Copy, Debug)]
enum DragItem {
    Tab(usize),
    Pane(PaneId),
}

/// Acciones de reordenado y vista dividida (se aplican después de dibujar).
#[derive(Clone, Copy, Debug)]
enum Arrange {
    /// Trae una pestaña (o un panel) junto a la pestaña activa.
    Attach(DragItem, Zone),
    /// Trae una pestaña (o un panel) al lado de un panel concreto de la pestaña activa.
    AttachAt(DragItem, Option<PaneId>, Zone),
    /// Reordena una pestaña dentro de la barra de pestañas (`from`, `slot`).
    ReorderTab(usize, usize),
    /// Saca un panel a su propia pestaña.
    Detach(PaneId),
    /// Saca un panel a una posición concreta de la barra de pestañas.
    DetachAt(PaneId, usize),
    CloseTab(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Waiting,
    Working,
}

/// Colores de la interfaz (no del terminal).
struct Ui {
    bg: Color32,
    /// Fondo del sidebar, las pestañas y la barra de estado (translúcido con `[window] opacity`).
    chrome: Color32,
    surface: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    working: Color32,
    waiting: Color32,
    done: Color32,
}

impl Ui {
    fn from_config(cfg: &Config) -> Self {
        let c = &cfg.colors;
        let (bg, surface) = (hex(&c.ui_background), hex(&c.ui_surface));
        Self {
            bg,
            chrome: crate::translucency::chrome_fill(bg, &cfg.window),
            surface,
            text: hex(&c.ui_text),
            // El texto secundario de varios temas (el color de comentarios: nord, dracula, tokyo-night…)
            // quedaba en 2:1 sobre las tarjetas; se aclara u oscurece lo justo para leerse.
            muted: crate::ui_kit::readable_on(hex(&c.ui_muted), &[bg, surface], crate::ui_kit::MIN_TEXT_CONTRAST),
            accent: hex(&c.accent),
            working: hex(&c.working),
            waiting: hex(&c.waiting),
            done: hex(&c.done),
        }
    }
}

pub struct App {
    ctx: egui::Context,
    /// Asks for a frame; what background threads get instead of the egui context.
    wake: crate::waker::Waker,
    cfg: Config,
    theme: Theme,
    ui: Ui,
    keymap: Vec<(Action, Combo)>,
    error: Option<String>,

    panes: HashMap<PaneId, Pane>,
    tabs: Vec<Tab>,
    active: usize,
    next_id: PaneId,

    tx: Sender<(PaneId, TermEvent)>,
    rx: Receiver<(PaneId, TermEvent)>,
    cfg_rx: Receiver<()>,
    _watcher: Option<notify::RecommendedWatcher>,
    targets: Targets,
    /// The process monitor's latest snapshot (see `sessions::Latest`).
    mon_slot: sessions::Latest,
    /// When `sync_targets` last ran, and for which panes.
    targets_at: Option<Instant>,
    targets_ids: Vec<PaneId>,
    procs: HashMap<PaneId, PaneProc>,
    rss_kb: u64,

    font_size: f32,
    cell: Vec2,
    glyph_h: f32,
    sidebar_visible: bool,
    /// Lado y ancho del sidebar (`[sidebar] side` y `width`, o la distribución elegida).
    sidebar_place: crate::distribution::Placement,
    search: String,
    filter: Filter,
    scroll_acc: HashMap<PaneId, f32>,
    last_click: Option<(Instant, egui::Pos2, u32)>,
    /// Búsqueda en el historial (⌘F) y el panel donde se abrió.
    term_search: Search,
    /// Modo revisión: el diff del agente con comentarios por línea.
    review: Option<crate::review::Review>,
    /// Orquestar: envíos pendientes (pegado + Enter aparte), colas, paneles elegidos y layouts del proyecto.
    orch: orchestrate_view::Orch,
    /// Mismo prompt a varios agentes en worktrees: los grupos de intentos, su cuadro y la comparación.
    attempts: attempts_view::Attempts,
    /// Tareas: un worktree con su agente, de un nombre o un issue, archivadas al fusionarse.
    tasks: tasks_view::Tasks,
    /// La última cuota conocida de cada perfil de cuenta.
    quota: quota_view::QuotaSide,
    /// Disparadores: issues etiquetados, webhook local y CI en rojo, como propuestas.
    triggers: triggers_view::TriggersSide,
    /// Comentarios sin mandar de la última revisión cerrada (vuelven si se reabre el mismo panel).
    review_kept: Option<(PaneId, Vec<crate::review::Comment>)>,
    /// Compositor de prompts abierto, borradores por panel e historial de lo enviado.
    composer: Option<crate::composer::Composer>,
    /// Panel de Ajustes (⚙): diseños, colores, mascota y ventana. Ver settings_view.rs.
    settings: Option<settings_view::SettingsPanel>,
    /// Lector en markdown de las respuestas del agente.
    reader: Option<crate::reader::Reader>,
    /// Panel de métricas de uso (ocupa el área del terminal).
    metrics: Option<crate::metrics::Panel>,
    /// Línea de tiempo de la sesión del agente (grabadora de vuelo) y el registro de estados en vivo.
    flight: Option<crate::flight::Flight>,
    flight_rec: crate::flight::Recorder,
    /// Flujos guardados: su lista para la barra y los diálogos de parámetros y de guardar.
    workflows: crate::workflows::State,
    drafts: HashMap<PaneId, String>,
    prompt_history: crate::composer::History,
    search_pane: Option<PaneId>,
    /// Selección rápida con etiquetas (⌘E).
    hints: Option<(PaneId, Hints)>,
    patterns: Patterns,
    /// Foco de la ventana en el cuadro anterior (para avisar a los programas que lo piden).
    window_focus: bool,
    /// Área de terminales del último frame (para abrir paneles con el tamaño correcto).
    last_area: Rect,
    last_saved: Option<State>,
    last_save_at: Instant,
    /// Floating notice: text, when it appeared and, for a notification's twin, its kind (colored, with
    /// the notifications' pet).
    toast: Option<(String, Instant, Option<crate::notice::Kind>)>,
    /// The notifications' pet (`[notify] pet`), drawn in colored toasts.
    notice_pet: Option<pet::Species>,
    /// Marcas del shell: el prompt al que se saltó y la línea del clic derecho.
    shell_ui: shell_marks_view::ShellUi,
    /// Estado guardado que se restaura en el primer frame (cuando ya hay fuentes y tamaño real).
    pending_restore: Option<Option<State>>,
    /// Pruebas sin permisos de captura: NICTALOPE_TYPE teclea texto al arrancar
    /// y NICTALOPE_SCREENSHOT=/ruta.bmp guarda una captura de la propia ventana.
    dev: DevHooks,

    pets: Vec<Pet>,
    pet_watch: pets_view::PetWatch,
    last_user_input: Instant,
    /// Tema que se está previsualizando con el mouse (en memoria; no toca `config.toml`).
    theme_preview: Option<String>,
    tip_idx: usize,
    tip_since: Instant,
    tips_hidden: bool,
    welcomed: bool,
    /// El recorrido de bienvenida mientras está abierto (welcome_view.rs).
    tour: Option<welcome_view::Tour>,
    update_rx: Option<Receiver<Release>>,
    update_check_rx: Option<Receiver<CheckResult>>,
    update_install_rx: Option<Receiver<InstallProgress>>,
    update: Option<Release>,
    update_state: Option<InstallProgress>,
    /// Seguridad de pegado y secretos: lo retenido hasta confirmar y lo que se tapa en pantalla.
    guard: secrets_view::Guard,
    /// Imágenes pegadas en los paneles y sus miniaturas (ver image_preview_view.rs).
    images: image_preview_view::Images,
    palette: Palette,
    /// Idioma elegido en la app (se guarda en state.json).
    lang_override: Option<String>,
    /// Servidores de mcp.toml.
    mcp: Vec<crate::mcp::McpServer>,
    confirm: Option<Confirm>,
    /// Confirmed cauce and agy actions running off the UI thread.
    confirm_jobs: Vec<Job<palette_view::ConfirmDone>>,
    /// Review base (repo root, HEAD) of a `SessionStart`, found off the UI thread.
    review_bases: Vec<(PaneId, Job<ReviewBase>)>,
    /// Canal local con los hooks de los agentes.
    bridge: Option<crate::bridge::Bridge>,
    bridge_rx: Option<Receiver<crate::bridge::BridgeEvent>>,
    /// Pedidos de permiso esperando respuesta en el sidebar.
    approvals: Vec<Approval>,
    /// Cuotas ya avisadas (ventana, reinicio), para no repetir el aviso.
    quota_warned: Vec<(&'static str, i64)>,
    /// Sesiones en segundo plano de Claude (`claude agents --json`).
    bg_sessions: Arc<std::sync::Mutex<Vec<BgSession>>>,
    /// Plugins de ~/.config/nictalope/plugins (solo los aprobados aportan algo).
    plugins: crate::plugins::Runtime,
    /// nictalope como IDE de Claude Code: servidores por panel y diffs esperando decisión.
    ide: crate::ide::Hub,
    /// Tarjeta para compartir en pantalla, esperando su captura.
    share: Option<crate::share::Job>,
    /// Weekly summary asked for while usage was still being indexed: shown when it is done.
    week_wait: Option<Arc<crate::metrics::Indexer>>,
    /// Formulario para cerrar una tarea de cauce con su evidencia.
    cauce_done: Option<cauce_view::DoneForm>,
    /// Puntos de control por turno: el hilo que los guarda y la ventana con la lista.
    checkpoints: checkpoints_view::Checkpoints,
    /// Último cuadro pedido con la ventana escondida (ver `logic`).
    hidden_tick: Instant,
    /// Panes painted in this frame: at the end of `ui` they become the on-screen ones, whose output
    /// repaints right away (the rest wake the UI at most every `pane::OFFSCREEN_REPAINT`).
    painted: Vec<PaneId>,
    /// Bumped when something the sidebar cards show may have changed (see `sidebar_dirty`).
    side_gen: u64,
    /// The sidebar cards from the last rebuild.
    side_cards: sidebar_view::SideCards,
    /// `NICTALOPE_FRAME_LOG`: frames counted in the current second (prints frames/s to stderr).
    frame_log: Option<(Instant, u32)>,
    /// Rama, PR, puertos y costo de la rama de cada panel (hilos de `git_info`).
    git: git_info_view::GitSide,
    /// Agente atascado: el hilo que lee los transcripts y lo que se detectó por panel.
    stuck: stuck_view::StuckWatch,
    /// Verificar al terminar el turno: las corridas por repo y sus avisos (ver verify.rs).
    verify: verify_view::VerifyWatch,
    /// Lo que ven los lectores de pantalla de cada panel (ver a11y.rs).
    a11y: crate::a11y::Cache,
    /// Terminal rápida: atajo global, su panel y su ventana.
    quick: quick_view::Quick,
    /// Modo despierto y activadores programados (vista Horario).
    unattended: unattended_view::Unattended,
    /// Freno de gasto de cada panel (ver budget.rs y budget_view.rs).
    budget: HashMap<PaneId, crate::budget::Brake>,
    /// Paneles que viven en el daemon (ver daemon.rs).
    daemon: daemon_view::DaemonSide,
    /// Visor de navegador headless por CDP (Playwright MCP y localhost).
    browser: browser_view::BrowserSide,
    /// The tab in front when docked panels share a slot (see `crate::dock`).
    inspector_tab: crate::dock::Panel,
    /// Self-contained parts of the window (metrics, notes, voice, remote, the close dialog); see
    /// `feature.rs`.
    features: feature::Features,
}

struct Approval {
    pane: PaneId,
    tool: String,
    summary: String,
    suggestions: serde_json::Value,
    /// La salida del hook que espera. `None`: un pedido de agy (se responde con teclas en su panel).
    reply: Option<Sender<String>>,
    at: Instant,
}

#[derive(Clone, Debug)]
pub struct BgSession {
    id: String,
    name: String,
    state: String,
    cwd: String,
}

/// Confirmación de una acción delicada.
enum Confirm {
    DeleteSecret(String),
    AgySync,
    /// Tomar, soltar o abrir el worktree de una tarea de cauce.
    Cauce {
        root: PathBuf,
        op: crate::cauce::Op,
        task: String,
        runner: String,
    },
}

#[derive(Default)]
struct DevHooks {
    started: Option<Instant>,
    typed: bool,
    keys_sent: bool,
    enter_at: Option<Instant>,
    arranged: bool,
    palette: bool,
    action: bool,
    injected: bool,
    /// The second batch (`NICTALOPE_DEMO_INPUT2`) went in.
    injected2: bool,
    review_sent: bool,
    shot: Option<PathBuf>,
    /// The frame the capture came due on: it is taken two frames later (see `dev_hooks`).
    shot_due: Option<u64>,
    /// Eventos de `hover:`/`at:` para la entrada cruda del cuadro siguiente (así los ven los widgets).
    raw: Vec<egui::Event>,
    /// NICTALOPE_DEMO_SETTINGS (ver settings_view.rs).
    settings_opened: bool,
    settings_saved: bool,
    settings_hover: Option<crate::settings::Look>,
    /// Acciones de «Claves» (NICTALOPE_DEMO_SETTINGS=keys:...): las que esperan y las de este cuadro.
    settings_keys_later: Vec<vault_view::KeyDo>,
    settings_keys: Vec<vault_view::KeyDo>,
    /// NICTALOPE_DEMO_BROWSER (ver `dev_browser`): los pasos que faltan y cuándo va el siguiente.
    browser_steps: Option<std::collections::VecDeque<String>>,
    browser_next: Duration,
}

const TERM_ID: &str = "nictalope-term";
/// Repo root and HEAD when an agent session started (the base of its review).
type ReviewBase = Option<(PathBuf, String)>;
/// Most often `sync_targets` refreshes the monitor's list (4 Hz).
const TARGETS_EVERY: Duration = Duration::from_millis(250);

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        // Clicking a nictalope notification brings you to the pane that sent it (macOS).
        crate::native_notify::init(&ctx);
        let wake = crate::waker::repaint(&ctx);
        let saved = state::load();
        let (cfg, error) = match config::load(None) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(e)),
        };
        let (watcher, cfg_rx) = config::watch(ctx.clone());
        let cauce_watcher = cfg
            .integrations
            .cauce
            .enabled
            .then(|| crate::cauce::Watcher::spawn(Duration::from_secs(cfg.integrations.cauce.interval_secs.max(5))));
        let (targets, mon_slot) = sessions::spawn(wake.clone(), cauce_watcher);
        let (tx, rx) = mpsc::channel();
        crate::notice::set_style(&cfg);
        let mut app = Self {
            notice_pet: crate::notice::pet_for(&cfg),
            theme: Theme::from_config(&cfg),
            ui: Ui::from_config(&cfg),
            keymap: build_keymap(&cfg),
            font_size: saved.as_ref().and_then(|s| s.font_size).unwrap_or(cfg.font.size),
            sidebar_visible: saved.as_ref().and_then(|s| s.sidebar_visible).unwrap_or(cfg.sidebar.visible),
            sidebar_place: crate::distribution::Placement::from_config(&cfg),
            cfg,
            error,
            ctx: ctx.clone(),
            wake: wake.clone(),
            panes: HashMap::new(),
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            tx,
            rx,
            cfg_rx,
            _watcher: watcher,
            targets,
            mon_slot,
            targets_at: None,
            targets_ids: Vec::new(),
            procs: HashMap::new(),
            rss_kb: 0,
            cell: vec2(8.0, 16.0),
            glyph_h: 14.0,
            search: String::new(),
            filter: Filter::All,
            scroll_acc: HashMap::new(),
            last_click: None,
            term_search: Search::default(),
            attempts: Default::default(),
            tasks: Default::default(),
            quota: Default::default(),
            triggers: Default::default(),
            review: None,
            orch: Default::default(),
            review_kept: None,
            composer: None,
            settings: None,
            reader: None,
            metrics: None,
            flight: None,
            flight_rec: crate::flight::Recorder::new(Some(crate::flight::dir())),
            workflows: Default::default(),
            drafts: HashMap::new(),
            prompt_history: crate::composer::History::load(),
            search_pane: None,
            hints: None,
            patterns: Patterns::new(),
            window_focus: true,
            last_area: Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 700.0)),
            last_saved: None,
            last_save_at: Instant::now(),
            toast: None,
            shell_ui: Default::default(),
            pending_restore: None,
            dev: DevHooks { shot: std::env::var_os("NICTALOPE_SCREENSHOT").map(PathBuf::from), ..Default::default() },
            pets: Vec::new(),
            pet_watch: Default::default(),
            last_user_input: Instant::now(),
            theme_preview: None,
            tip_idx: (std::process::id() as usize) % TIPS.len(),
            tip_since: Instant::now(),
            tips_hidden: false,
            // En modo captura no se muestra la bienvenida.
            welcomed: if std::env::var_os("NICTALOPE_WELCOME").is_some() {
                false
            } else {
                saved.as_ref().is_some_and(|s| s.welcomed) || std::env::var_os("NICTALOPE_SCREENSHOT").is_some()
            },
            tour: None,
            update_rx: None,
            update_check_rx: None,
            update_install_rx: None,
            update: None,
            update_state: None,
            guard: Default::default(),
            images: Default::default(),
            palette: Palette::default(),
            lang_override: saved.as_ref().and_then(|s| s.language.clone()),
            mcp: Vec::new(),
            confirm: None,
            confirm_jobs: Vec::new(),
            review_bases: Vec::new(),
            bridge: None,
            bridge_rx: None,
            approvals: Vec::new(),
            quota_warned: Vec::new(),
            bg_sessions: Arc::default(),
            plugins: crate::plugins::Runtime::new(wake.clone()),
            ide: crate::ide::Hub::new(wake.clone()),
            share: None,
            week_wait: None,
            cauce_done: None,
            checkpoints: Default::default(),
            hidden_tick: Instant::now(),
            painted: Vec::new(),
            side_gen: 0,
            side_cards: Default::default(),
            frame_log: std::env::var_os("NICTALOPE_FRAME_LOG").map(|_| (Instant::now(), 0)),
            git: Default::default(),
            stuck: Default::default(),
            budget: HashMap::new(),
            verify: Default::default(),
            a11y: Default::default(),
            quick: quick_view::Quick::new(&ctx),
            unattended: Default::default(),
            daemon: Default::default(),
            browser: Default::default(),
            inspector_tab: crate::dock::Panel::Browser,
            features: Default::default(),
        };
        if let Some((b, rx)) = crate::bridge::start(wake.clone()) {
            b.claims.set_enabled(app.cfg.integrations.claude.hooks && app.cfg.integrations.claude.clash_guard);
            app.bridge = Some(b);
            app.bridge_rx = Some(rx);
        }
        if app.cfg.integrations.claude.background {
            spawn_bg_watcher(app.bg_sessions.clone(), ctx.clone());
        }
        app.load_mcp();
        i18n::set(i18n::resolve(app.lang_override.as_deref().unwrap_or(&app.cfg.ui.language)));
        if app.cfg.updates.check && std::env::var_os("NICTALOPE_SCREENSHOT").is_none() {
            app.update_rx = Some(updates::spawn_check(wake.clone()));
        }
        if app.error.is_none() {
            app.error = config::insecure_permissions().or_else(config::unknown_sections);
        }
        app.rebuild_pets();
        app.quick_apply_config();
        app.unattended_apply_config();
        app.with_features(|fs, cx| fs.remote.init(cx));
        app.features.voice.init(&app.cfg);
        // El daemon arranca en segundo plano (y retira uno ajeno): la interfaz no lo espera.
        app.daemon_start(saved.as_ref());
        app.restore_rail(saved.as_ref().and_then(|s| s.sidebar_rail));
        app.pending_restore = Some(saved.filter(|s| !s.tabs.is_empty()));
        // El daemon arranca en segundo plano: el primer panel no lo espera.

        install_fonts(&ctx, &app.cfg);
        app.apply_visuals();
        app
    }

    fn first_frame(&mut self) {
        // La restauración espera a que se retire un daemon ajeno (sin frenar el cuadro).
        if self.pending_restore.is_some() && !self.daemon_startup_done() {
            return;
        }
        let Some(saved) = self.pending_restore.take() else { return };
        if let Some(s) = saved {
            match state::restore_mode(self.cfg.terminal.restore_sessions, &s) {
                state::RestoreMode::CrashRecovery => self.restore(&s, true),
                state::RestoreMode::Normal => self.restore(&s, false),
                state::RestoreMode::Fresh => {}
            }
        }
        // Lo que quedó en el daemon y ningún panel reclamó (restauración apagada, estado viejo).
        self.daemon_close_orphans();
        if self.tabs.is_empty() {
            // NICTALOPE_LAUNCH abre la primera pestaña con un comando (como un lanzador), para pruebas.
            let launch = std::env::var("NICTALOPE_LAUNCH").ok();
            let cwd = std::env::var_os("NICTALOPE_CWD").map(PathBuf::from);
            let size = self.grid_size(self.last_area);
            if let Some(id) = self.spawn_pane(cwd, launch.as_deref(), size, None) {
                self.tabs.push(Tab { root: Node::Leaf(id), focused: id });
            }
        }
        // Marca la sesión en curso (`clean_exit = false`) desde el arranque para recuperar ante cierres inesperados.
        self.save_state(true);
    }

    fn measure_cell(&mut self) {
        let font = FontId::monospace(self.font_size);
        let (cw, gh) = self.ctx.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        self.cell = vec2(cw, (gh * self.cfg.font.line_height).round());
        self.glyph_h = gh;
    }

    /// Tamaño en celdas de un área (para que el agente arranque con el ancho correcto).
    fn grid_size(&self, area: Rect) -> (usize, usize) {
        let inner = area.shrink(self.cfg.window.padding);
        ((inner.width() / self.cell.x).floor().max(2.0) as usize, (inner.height() / self.cell.y).floor().max(1.0) as usize)
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now(), None));
    }

    /// A toast for something that is also a notification: in its kind's color, with the notifications' pet.
    fn toast_kind(&mut self, kind: crate::notice::Kind, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now(), Some(kind)));
    }

    // ---------------------------------------------------------------- estado

    fn restore(&mut self, s: &State, recovered_from_crash: bool) {
        let mut restored = 0;
        for node in &s.tabs {
            let mut focused = None;
            if let Some(root) = self.restore_node(node, &mut focused, &mut restored) {
                let first = leaves(&root)[0];
                self.tabs.push(Tab { root, focused: focused.unwrap_or(first) });
            }
        }
        self.active = s.active.min(self.tabs.len().saturating_sub(1));
        if recovered_from_crash {
            if restored > 0 {
                self.toast(tf("toast.recovered_agents", &[("n", &restored.to_string())]));
            } else if !self.tabs.is_empty() {
                self.toast(t("toast.recovered").to_string());
            }
        } else if restored > 0 {
            self.toast(tf("toast.restored", &[("n", &restored.to_string())]));
        }
        self.daemon_toast();
    }

    fn restore_node(&mut self, node: &SavedNode, focused: &mut Option<PaneId>, restored: &mut usize) -> Option<Node> {
        match node {
            SavedNode::Leaf { cwd, command, agent, session_id, focused: f, profile, claude_dir, daemon } => {
                // Siguió vivo en el daemon: vuelve a su lugar tal como estaba (sin `--resume`).
                if let Some(id) = daemon.as_ref().and_then(|d| self.daemon_attach(d, command, session_id, profile)) {
                    if let Some(dir) = claude_dir
                        && let Some(p) = self.panes.get_mut(&id)
                        && p.claude_dir.is_none()
                    {
                        p.claude_dir = Some(dir.clone());
                    }
                    if *f {
                        *focused = Some(id);
                    }
                    return Some(Node::Leaf(id));
                }
                // Si un daemon ajeno no terminó de cerrarse, su agente puede seguir vivo: sin `--resume`.
                let cmd = match self.daemon_holds_resume() {
                    true => None,
                    false => state::resume_command(agent.as_deref(), session_id.as_deref(), command.as_deref()),
                };
                *restored += cmd.is_some() as usize;
                let cwd = cwd.clone().filter(|c| c.is_dir());
                let id = self.spawn_pane_with_claude_dir(
                    cwd,
                    cmd.as_deref(),
                    self.grid_size(self.last_area),
                    profile.clone(),
                    claude_dir.clone(),
                )?;
                if *f {
                    *focused = Some(id);
                }
                Some(Node::Leaf(id))
            }
            SavedNode::Split { row, ratio, a, b } => {
                let a = self.restore_node(a, focused, restored);
                let b = self.restore_node(b, focused, restored);
                match (a, b) {
                    (Some(a), Some(b)) => {
                        Some(Node::Split { dir: SavedNode::dir(*row), ratio: *ratio, a: Box::new(a), b: Box::new(b) })
                    }
                    (x, None) | (None, x) => x,
                }
            }
        }
    }

    fn snapshot_state(&self) -> State {
        State {
            version: state::VERSION,
            sidebar_visible: Some(self.sidebar_visible),
            sidebar_rail: Some(self.sidebar_place.rail),
            font_size: Some(self.font_size),
            active: self.active,
            tabs: self.tabs.iter().map(|t| self.save_node(&t.root, t.focused)).collect(),
            welcomed: self.welcomed,
            language: self.lang_override.clone(),
            daemon_notice: self.daemon_notice_seen(),
            clean_exit: false,
            keep_session: None,
        }
    }

    /// Guarda el estado final al cerrar limpiamente (`clean_exit = true`).
    /// Si `keep == false`, descarta las pestañas y conserva las preferencias de interfaz.
    fn save_exit_state(&mut self, keep: bool) {
        if !daemon_view::state_writable(self.pending_restore.is_some()) {
            return;
        }
        let mut st = self.snapshot_state();
        st.clean_exit = true;
        st.keep_session = Some(keep);
        if !keep {
            st.tabs.clear();
            st.active = 0;
        }
        state::save(&st);
        self.last_saved = Some(st);
    }

    fn save_node(&self, node: &Node, focused: PaneId) -> SavedNode {
        match node {
            Node::Leaf(id) => {
                let proc = self.procs.get(id);
                let pane = self.panes.get(id);
                let agent = proc.and_then(|p| p.agent).map(str::to_string);
                let session_id = proc
                    .and_then(|p| p.claude.as_ref())
                    .and_then(|c| c.session_id.clone())
                    .or_else(|| pane.and_then(|p| p.session_id.clone()));
                let claude_dir = proc
                    .and_then(|p| p.claude.as_ref())
                    .and_then(|c| c.claude_dir.clone())
                    .or_else(|| pane.and_then(|p| p.claude_dir.clone()));
                SavedNode::Leaf {
                    cwd: proc.and_then(|p| p.cwd.clone()),
                    command: pane.and_then(|p| p.command.clone()),
                    agent,
                    session_id,
                    focused: *id == focused,
                    profile: pane.and_then(|p| p.profile.clone()),
                    claude_dir,
                    daemon: pane.and_then(daemon_view::saved_ref),
                }
            }
            Node::Split { dir, ratio, a, b } => SavedNode::Split {
                row: *dir == Dir::Row,
                ratio: *ratio,
                a: Box::new(self.save_node(a, focused)),
                b: Box::new(self.save_node(b, focused)),
            },
        }
    }

    fn save_state(&mut self, force: bool) {
        // Antes de restaurar, el estado en memoria no tiene las pestañas: guardarlo perdería la sesión.
        if !daemon_view::state_writable(self.pending_restore.is_some()) {
            return;
        }
        if !force && self.last_save_at.elapsed() < Duration::from_secs(3) {
            return;
        }
        self.last_save_at = Instant::now();
        let st = self.snapshot_state();
        if self.last_saved.as_ref() != Some(&st) {
            state::save(&st);
            self.last_saved = Some(st);
        }
    }

    // ---------------------------------------------------------------- paneles

    /// `profile`: perfil elegido a mano; si es `None` se usa el de la carpeta (o el por defecto).
    fn spawn_pane(
        &mut self,
        cwd: Option<PathBuf>,
        command: Option<&str>,
        size: (usize, usize),
        profile: Option<String>,
    ) -> Option<PaneId> {
        self.spawn_pane_with_claude_dir(cwd, command, size, profile, None)
    }

    fn spawn_pane_with_claude_dir(
        &mut self,
        cwd: Option<PathBuf>,
        command: Option<&str>,
        size: (usize, usize),
        profile: Option<String>,
        claude_dir_override: Option<PathBuf>,
    ) -> Option<PaneId> {
        let prof = match profile.as_deref() {
            Some(name) => profiles::by_name(&self.cfg, name).cloned(),
            None => profiles::for_cwd(&self.cfg, cwd.as_deref()).cloned(),
        };
        let id = self.next_id;
        self.next_id += 1;
        // Servidores MCP compartidos: se agregan al comando del agente, y sus secretos van al entorno del panel.
        let with_api;
        let servers: &[crate::mcp::McpServer] = if self.cfg.api.enabled && self.cfg.api.mcp {
            with_api = self.mcp.iter().cloned().chain(crate::mcp::nictalope_server()).collect::<Vec<_>>();
            &with_api
        } else {
            &self.mcp
        };
        let inj = command.map(|c| crate::mcp::inject(c, servers, prof.as_ref().map(|p| p.name.as_str())));
        if let Some(i) = inj.as_ref().filter(|i| !i.missing_secrets.is_empty()) {
            self.toast(tf("secret.missing", &[("names", &i.missing_secrets.join(", "))]));
        }
        let command = inj.as_ref().map(|i| i.command.as_str()).or(command);
        let mut extra_env = inj.as_ref().map(|i| i.env.clone()).unwrap_or_default();
        // Si el panel se restauró con otra cuenta de Claude (`CLAUDE_CONFIG_DIR`) sin perfil,
        // conservamos su carpeta de cuenta para no caer en la cuenta por defecto (~/.claude).
        if let Some(dir) = claude_dir_override.as_ref()
            && profiles::claude_dir(prof.as_ref()).is_none()
        {
            extra_env.insert("CLAUDE_CONFIG_DIR".into(), dir.to_string_lossy().into_owned());
        }
        // El entorno que declaran los plugins activos (`env` en plugin.toml).
        extra_env.extend(crate::plugins::env_of(&self.plugins.list));
        // Canal de los hooks: cualquier agente del panel puede avisarle a nictalope. Cada panel lleva
        // su propio token: la app sabe qué panel habla por él (ver bridge.rs).
        if let Some(b) = &self.bridge {
            extra_env.insert("NICTALOPE_HOOK_ADDR".into(), b.addr.clone());
            extra_env.insert("NICTALOPE_HOOK_TOKEN".into(), b.tokens.issue(id));
            // Para la API (`"$NICTALOPE_BIN" split`) aunque `nictalope` no esté en el PATH.
            if let Ok(exe) = std::env::current_exe() {
                extra_env.insert("NICTALOPE_BIN".into(), exe.to_string_lossy().into_owned());
            }
        }
        // Claude abierto desde nictalope se conecta a nictalope como a su IDE (diffs nativos, contexto).
        if self.cfg.integrations.claude.ide && command.is_some_and(|c| crate::mcp::agent_of(c) == Some("claude")) {
            let env = self.ide_env(id, cwd.as_deref(), prof.as_ref());
            extra_env.extend(env);
        }
        // Agente abierto desde nictalope: su puente de estado (hooks de Claude por --settings, de Codex
        // por -c, de agy por --add-dir, plugin de opencode) sin tocar su configuración.
        let with_hooks;
        let command = match command.and_then(|c| crate::agent_bridge::launch(c, &self.cfg.integrations, cwd.as_deref())) {
            Some(l) => {
                extra_env.extend(l.env);
                with_hooks = l.command;
                Some(with_hooks.as_str())
            }
            None => command,
        };
        let mcp_servers = inj.as_ref().map(|i| i.servers.clone()).unwrap_or_default();
        match Pane::spawn(id, &self.cfg, cwd, command, size, prof.as_ref(), extra_env, self.tx.clone(), self.ctx.clone()) {
            Ok(mut p) => {
                if p.claude_dir.is_none() {
                    p.claude_dir = claude_dir_override;
                }
                p.mcp_servers = mcp_servers;
                self.daemon_note_local(&p);
                self.panes.insert(id, p);
                Some(id)
            }
            Err(e) => {
                if let Some(b) = &self.bridge {
                    b.tokens.revoke(id);
                }
                self.error = Some(tf("error.shell", &[("e", &e.to_string())]));
                None
            }
        }
    }

    fn focused_id(&self) -> Option<PaneId> {
        self.tabs.get(self.active).map(|t| t.focused)
    }

    fn focused_cwd(&self) -> Option<PathBuf> {
        self.focused_id().and_then(|id| self.procs.get(&id)).and_then(|p| p.cwd.clone())
    }

    fn new_tab(&mut self, command: Option<&str>) {
        self.new_tab_with(command, None);
    }

    fn new_tab_with(&mut self, command: Option<&str>, profile: Option<String>) {
        let cwd = self.focused_cwd();
        self.new_tab_in(cwd, command, profile);
    }

    fn new_tab_in(&mut self, cwd: Option<PathBuf>, command: Option<&str>, profile: Option<String>) {
        let size = self.grid_size(self.last_area);
        if let Some(id) = self.spawn_pane(cwd, command, size, profile) {
            self.tabs.push(Tab { root: Node::Leaf(id), focused: id });
            self.active = self.tabs.len() - 1;
        }
    }

    fn split(&mut self, dir: Dir) {
        let cwd = self.focused_cwd();
        let Some(target) = self.focused_id() else { return };
        let a = self.last_area;
        let half = match dir {
            Dir::Row => Rect::from_min_size(a.min, vec2(a.width() / 2.0, a.height())),
            Dir::Column => Rect::from_min_size(a.min, vec2(a.width(), a.height() / 2.0)),
        };
        let size = self.grid_size(half);
        // El panel nuevo hereda el perfil del que se divide.
        let profile = self.panes.get(&target).and_then(|p| p.profile.clone());
        if let Some(id) = self.spawn_pane(cwd, None, size, profile) {
            let tab = &mut self.tabs[self.active];
            tab.root.split(target, id, dir);
            tab.focused = id;
        }
    }

    fn close_pane(&mut self, id: PaneId) {
        // Cerrar un panel mata su proceso (también en el daemon; soltarlo solo lo desconectaría).
        if let Some(mut p) = self.panes.remove(&id) {
            p.end_process();
        }
        if let Some(b) = &self.bridge {
            b.tokens.revoke(id);
            b.claims.forget(id);
        }
        self.procs.remove(&id);
        self.scroll_acc.remove(&id);
        self.drafts.remove(&id);
        if self.composer.as_ref().is_some_and(|c| c.pane == id) {
            self.composer = None;
        }
        secrets_view::forget_pane(&mut self.guard.held, id);
        self.guard.screen.forget_pane(id);
        self.checkpoints.forget(id);
        self.a11y.remove(id);
        if self.review_kept.as_ref().is_some_and(|(p, _)| *p == id) {
            self.review_kept = None;
        }
        if self.hints.as_ref().is_some_and(|(p, _)| *p == id) {
            self.hints = None;
        }
        if self.search_pane == Some(id) {
            self.search_pane = None;
        }
        self.images_forget(id);
        self.orch_forget(id);
        self.attempts_forget(id);
        if let Some(ti) = self.tabs.iter().position(|t| leaves(&t.root).contains(&id)) {
            let root = std::mem::replace(&mut self.tabs[ti].root, Node::Leaf(0));
            match root.remove(id) {
                Some(rest) => {
                    let first = leaves(&rest)[0];
                    let tab = &mut self.tabs[ti];
                    tab.root = rest;
                    if tab.focused == id {
                        tab.focused = first;
                    }
                }
                None => {
                    self.tabs.remove(ti);
                    if self.active >= ti && self.active > 0 {
                        self.active -= 1;
                    }
                }
            }
        }
        if self.tabs.is_empty() {
            self.ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn focus_pane(&mut self, id: PaneId) {
        if let Some(ti) = self.tabs.iter().position(|t| leaves(&t.root).contains(&id)) {
            self.active = ti;
            self.tabs[ti].focused = id;
            self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
        }
    }

    /// The user clicked a nictalope notification: bring the window up and, if it came from a pane that
    /// is still open, focus that pane.
    fn handle_notification_clicks(&mut self, ctx: &egui::Context) {
        let clicks = crate::native_notify::take_clicks();
        let Some(&last) = clicks.last() else { return };
        crate::quick::unhide_app();
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Focus);
        if let Some(id) = last.filter(|id| self.panes.contains_key(id)) {
            self.focus_pane(id);
        }
    }

    fn cycle_pane(&mut self, delta: i32) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let ids = leaves(&tab.root);
        let i = ids.iter().position(|x| *x == tab.focused).unwrap_or(0) as i32;
        tab.focused = ids[(i + delta).rem_euclid(ids.len() as i32) as usize];
    }

    // ---------------------------------------------------------------- vista dividida

    /// Quita un panel de su pestaña sin cerrarlo. Si la pestaña queda vacía, se elimina.
    fn detach_pane(&mut self, id: PaneId) -> bool {
        detach_pane_from_tabs(&mut self.tabs, &mut self.active, id)
    }

    /// ¿Se puede acoplar `item` como split en la vista actual?
    fn can_attach(&self, item: DragItem) -> bool {
        match item {
            DragItem::Tab(i) => i < self.tabs.len() && self.tabs.len() >= 2,
            DragItem::Pane(id) => {
                let active_leaves = self.tabs.get(self.active).map(|t| leaves(&t.root)).unwrap_or_default();
                self.panes.contains_key(&id) && active_leaves != vec![id]
            }
        }
    }

    fn apply_arrange(&mut self, a: Arrange) {
        match a {
            Arrange::Attach(item, zone) => self.apply_arrange(Arrange::AttachAt(item, None, zone)),
            Arrange::AttachAt(DragItem::Tab(i), target, zone) => {
                if attach_tab(&mut self.tabs, &mut self.active, i, target, zone) {
                    self.toast(t("toast.split_tabs"));
                }
            }
            Arrange::AttachAt(DragItem::Pane(id), target, zone) => {
                if !self.can_attach(DragItem::Pane(id)) {
                    return;
                }
                let target = target.filter(|t| *t != id);
                if self.detach_pane(id) {
                    attach_node_to_active(&mut self.tabs, &mut self.active, Node::Leaf(id), target, zone, id);
                    self.toast(t("toast.split_session"));
                }
            }
            Arrange::ReorderTab(from, slot) => {
                reorder_tabs(&mut self.tabs, &mut self.active, from, slot);
            }
            Arrange::Detach(id) => {
                let alone = self.tabs.iter().any(|t| leaves(&t.root) == vec![id]);
                if !alone && self.detach_pane(id) {
                    self.tabs.push(Tab { root: Node::Leaf(id), focused: id });
                    self.active = self.tabs.len() - 1;
                }
            }
            Arrange::DetachAt(id, slot) => {
                if let Some(existing) = self.tabs.iter().position(|t| leaves(&t.root) == vec![id]) {
                    reorder_tabs(&mut self.tabs, &mut self.active, existing, slot);
                } else if self.detach_pane(id) {
                    let pos = slot.min(self.tabs.len());
                    self.tabs.insert(pos, Tab { root: Node::Leaf(id), focused: id });
                    self.active = pos;
                }
            }
            Arrange::CloseTab(i) => {
                if let Some(t) = self.tabs.get(i) {
                    for pid in leaves(&t.root) {
                        self.close_pane(pid);
                    }
                }
            }
        }
    }

    /// Start of a frame: tell the panes' repaint clock (it caps output-driven frames) and count
    /// frames for `NICTALOPE_FRAME_LOG`.
    fn frame_start(&mut self, ctx: &egui::Context) {
        // Typing, clicks and scrolling (not the pointer just moving over the window).
        let input = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::Ime(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                )
            })
        });
        crate::pane::repaint_clock().frame(input);
        if input {
            // Clicks, keys and menus can change what the cards show (filters, queue, renames…).
            self.sidebar_dirty();
        }
        self.painted.clear();
        if let Some((since, n)) = self.frame_log.as_mut() {
            *n += 1;
            if since.elapsed() >= Duration::from_secs(1) {
                eprintln!("frame-log frames/s={n} panes={}", self.panes.len());
                *since = Instant::now();
                *n = 0;
            }
        }
    }

    /// End of a frame: the panes painted in it are the on-screen ones.
    fn sync_pane_visibility(&self) {
        for (id, p) in &self.panes {
            p.wake.set_visible(self.painted.contains(id));
        }
    }

    /// Tells the process monitor which panes to watch (with `tcgetpgrp` per pane). The monitor scans
    /// every 1.5–3 s, so this runs at most 4 times per second, or right away when panes come or go.
    fn sync_targets(&mut self) {
        let same_panes = self.targets_ids.len() == self.panes.len() && self.panes.keys().all(|id| self.targets_ids.contains(id));
        if same_panes && self.targets_at.is_some_and(|t| t.elapsed() < TARGETS_EVERY) {
            return;
        }
        self.targets_at = Some(Instant::now());
        self.targets_ids = self.panes.keys().copied().collect();
        let list: Vec<Target> = self
            .panes
            .values()
            .map(|p| Target {
                pane: p.id,
                shell_pid: p.shell_pid,
                fg_pgid: p.foreground_pgid(),
                session_id: p.session_id.clone(),
                claude_dir: p.claude_dir.clone(),
            })
            .collect();
        if let Ok(mut t) = self.targets.lock() {
            *t = list;
        }
    }

    // ---------------------------------------------------------------- config

    fn set_language(&mut self, lang: Lang) {
        i18n::set(lang);
        self.lang_override = Some(lang.code().to_string());
        self.toast(tf("toast.lang", &[("name", lang.native_name())]));
        self.save_state(true);
    }

    fn load_mcp(&mut self) {
        match crate::mcp::load() {
            Ok(list) => self.mcp = list,
            Err(e) => self.error = Some(e),
        }
        self.reload_plugins();
    }

    fn reload_config(&mut self) {
        self.sidebar_dirty();
        self.load_mcp();
        if let Some(m) = self.metrics.as_mut() {
            m.invalidate();
        }
        let cfg = match config::load(self.settings_theme()) {
            Ok(mut c) => {
                self.settings_overlay(&mut c);
                c
            }
            Err(e) => {
                // Un error al editar no tumba lo que ya funcionaba: se conserva la config anterior.
                self.error = Some(e);
                return;
            }
        };
        self.translucency_reload(&cfg);
        let font_changed = cfg.font.path != self.cfg.font.path
            || cfg.font.ligatures != self.cfg.font.ligatures
            || cfg.font.color_emoji != self.cfg.font.color_emoji;
        if (cfg.font.size - self.cfg.font.size).abs() > f32::EPSILON {
            self.font_size = cfg.font.size;
        }
        if cfg.sidebar.visible != self.cfg.sidebar.visible {
            self.sidebar_visible = cfg.sidebar.visible;
        }
        self.sidebar_place_reload(&cfg);
        if self.lang_override.is_none() {
            i18n::set(i18n::resolve(&cfg.ui.language));
        }
        // Recargó bien: el aviso anterior se va y queda, si hay, el de secciones mal escritas.
        self.error = config::unknown_sections();
        self.cfg = cfg;
        if let Some(b) = &self.bridge {
            b.claims.set_enabled(self.cfg.integrations.claude.hooks && self.cfg.integrations.claude.clash_guard);
        }
        crate::notice::set_style(&self.cfg);
        self.notice_pet = crate::notice::pet_for(&self.cfg);
        self.theme = Theme::from_config(&self.cfg);
        self.ui = Ui::from_config(&self.cfg);
        self.keymap = build_keymap(&self.cfg);
        if font_changed {
            install_fonts(&self.ctx, &self.cfg);
        }
        self.apply_visuals();
        self.rebuild_pets();
        for p in self.panes.values() {
            p.set_cursor_blink(self.cfg.terminal.cursor_blink);
        }
        self.quick_apply_config();
        self.unattended_apply_config();
    }

    fn apply_visuals(&self) {
        let u = &self.ui;
        let light = luminance(u.bg) > 0.5;
        let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
        v.panel_fill = u.bg;
        v.window_fill = u.surface;
        v.extreme_bg_color = u.surface;
        v.faint_bg_color = u.surface;
        v.override_text_color = Some(u.text);
        // Minimalista: lo seleccionado es gris con texto de acento, no un bloque de color.
        v.selection.bg_fill = lift(u.surface, if light { -0.06 } else { 0.06 });
        v.selection.stroke = Stroke::new(1.0, u.accent);
        v.widgets.inactive.weak_bg_fill = u.surface;
        v.widgets.inactive.bg_fill = u.surface;
        v.widgets.hovered.weak_bg_fill = u.surface.gamma_multiply(1.4);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, u.surface);
        let r = CornerRadius::same(self.cfg.ui.corner_radius);
        v.widgets.inactive.corner_radius = r;
        v.widgets.hovered.corner_radius = r;
        v.widgets.active.corner_radius = r;
        v.menu_corner_radius = r;
        v.window_corner_radius = r;
        self.ctx.set_visuals(v);
        let anim = if self.cfg.ui.animations { self.cfg.ui.animation_time } else { 0.0 };
        self.ctx.global_style_mut(|s| s.animation_time = anim);
    }

    // ---------------------------------------------------------------- eventos

    fn drain_events(&mut self) {
        let mut exited = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut clips: Vec<String> = Vec::new();
        let mut titled = false;
        while let Ok((id, ev)) = self.rx.try_recv() {
            let cell = self.cell;
            let Some(p) = self.panes.get_mut(&id) else { continue };
            match ev {
                TermEvent::Wakeup => {
                    p.wake.drained();
                    p.on_output();
                }
                // El título lo pone cualquier programa: sin caracteres de control y con largo acotado.
                TermEvent::Title(t) => {
                    p.title = t.chars().filter(|c| !c.is_control()).take(200).collect();
                    titled = true;
                }
                TermEvent::ResetTitle => {
                    p.title.clear();
                    titled = true;
                }
                TermEvent::Bell => p.bell = true,
                TermEvent::ClipboardStore(_, s) => {
                    if self.cfg.security.allow_clipboard_write {
                        // Pasa por la guardia de secretos (después del bucle: necesita `&mut self`).
                        clips.push(s);
                    } else {
                        notes.push(t("toast.clip_blocked").to_string());
                    }
                }
                // Con imágenes, el DA1 anuncia sixel (ver graphics.rs).
                TermEvent::PtyWrite(s) => p.write_raw(crate::graphics::device_attributes(s, p.images.is_some()).into_bytes()),
                TermEvent::ColorRequest(i, f) => {
                    let rgb = {
                        let term = p.term.lock();
                        self.theme.color_for_index(i, term.colors())
                    };
                    p.write_raw(f(rgb).into_bytes());
                }
                TermEvent::TextAreaSizeRequest(f) => {
                    let ws = p.window_size(cell);
                    p.write_raw(f(ws).into_bytes());
                }
                TermEvent::ChildExit(_) | TermEvent::Exit => exited.push(id),
                _ => {}
            }
        }
        if titled {
            self.sidebar_dirty();
        }
        for s in clips {
            // OSC 52: si trae un secreto, pregunta antes de dejarlo en el portapapeles.
            if self.copy_guarded(s) {
                notes.push(t("toast.clip_wrote").to_string());
            }
        }
        if let Some(n) = notes.pop() {
            self.toast(n);
        }
        if let Some(r) = self.update_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.toast(tf("toast.update", &[("v", &r.version)]));
            self.update = Some(r);
        }
        if let Some(res) = self.update_check_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.update_check_rx = None;
            match res {
                CheckResult::Available(r) => {
                    self.toast(tf("toast.update", &[("v", &r.version)]));
                    self.update = Some(r);
                    self.update_state = None;
                    self.sidebar_visible = true;
                }
                CheckResult::UpToDate => {
                    self.toast(tf("update.up_to_date", &[("v", updates::CURRENT)]));
                }
                CheckResult::Error(e) => {
                    self.toast(tf("update.check_failed", &[("e", &e)]));
                }
            }
        }
        if let Some(rx) = self.update_install_rx.as_ref() {
            let mut done = false;
            loop {
                match rx.try_recv() {
                    Ok(progress) => {
                        if matches!(progress, InstallProgress::ReadyToRestart { .. } | InstallProgress::Failed(_)) {
                            done = true;
                        }
                        self.update_state = Some(progress);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
            if done {
                self.update_install_rx = None;
            }
        }
        if self.cfg.terminal.close_on_exit {
            for id in exited {
                self.close_pane(id);
            }
        }
        let snap = self.mon_slot.lock().ok().and_then(|mut s| s.take());
        if let Some(snap) = snap {
            for (id, pr) in &snap.panes {
                if pr.agent == Some("claude")
                    && let Some(claude) = pr.claude.as_ref()
                    && let Some(pane) = self.panes.get_mut(id)
                {
                    if let Some(sid) = claude.session_id.as_ref()
                        && (pane.session_id.is_none() || pane.hook.is_none())
                    {
                        pane.session_id = Some(sid.clone());
                    }
                    if let Some(dir) = claude.claude_dir.as_ref() {
                        pane.claude_dir = Some(dir.clone());
                    }
                }
            }
            self.procs = snap.panes;
            self.rss_kb = snap.rss_kb;
            self.sidebar_dirty();
        }
    }

    fn update_status(&mut self, window_focused: bool) {
        let idle = Duration::from_millis(self.cfg.terminal.idle_after_ms);
        let visible = self.tabs.get(self.active).map(|t| leaves(&t.root)).unwrap_or_default();
        let focused = self.focused_id();
        let mut any_working = false;
        let mut status_changed = false;
        let mut pushes = Vec::new();
        for (id, p) in self.panes.iter_mut() {
            let agent = self.procs.get(id).and_then(|x| x.agent);
            // Con hooks, el estado es el que avisa el agente; si no, se deduce de la salida reciente.
            let active = match &p.hook {
                Some(h) => h.working && !h.needs_permission,
                None => p.last_activity.is_some_and(|t| t.elapsed() < idle),
            };
            let seen = window_focused && (Some(*id) == focused || visible.contains(id));
            let prev = p.status;
            let asking = p.hook.as_ref().is_some_and(|h| h.needs_permission);
            p.status = match (agent, active) {
                // Pidiendo permiso no terminó: espera tu respuesta.
                _ if asking => Status::Waiting,
                (_, true) => Status::Working,
                (Some(_), false) if !seen && matches!(prev, Status::Working | Status::Done) => Status::Done,
                (Some(_), false) => Status::Waiting,
                (None, false) => Status::Idle,
            };
            if prev == Status::Working && p.status == Status::Done && !window_focused {
                notify_done(*id, agent.unwrap_or("agente"), &p.title);
                if self.cfg.integrations.push.enabled {
                    let msg = tf("notify.done", &[("agent", agent.unwrap_or("agente"))]);
                    pushes.push(format!("{msg} · {}", clean_title(&p.title)));
                }
            }
            any_working |= p.status == Status::Working;
            status_changed |= prev != p.status;
        }
        for msg in pushes {
            self.phone_push("nictalope", &msg);
        }
        if status_changed {
            self.sidebar_dirty();
        }
        let terminals_shown = self.main_view() == workspace_view::MainView::Terminals;
        let pets_visible =
            !self.pets.is_empty() && if self.cfg.pet.place == "terminal" { terminals_shown } else { self.sidebar_visible };
        // Un globo o el confeti se animan hasta el final aunque la ventana esté atrás (si no, un
        // aviso quedaría a medio aparecer); el resto, solo con la ventana al frente.
        let now = self.ctx.input(|i| i.time);
        let fx = pets_visible && self.pets.iter().any(|p| p.is_active_fx(now));
        if pets_visible && self.cfg.ui.animations && (window_focused || fx) {
            let mood = self.pet_mood(window_focused);
            let idle_for = self.last_user_input.elapsed();
            let sleep_after = Duration::from_secs(self.cfg.pet.sleep_after_secs);
            if fx
                || (window_focused && matches!(mood, Mood::Working | Mood::Done | Mood::Asking | Mood::Worried))
                || idle_for < Duration::from_secs(3)
            {
                let fps = self.cfg.pet.fps.clamp(1.0, 60.0);
                self.ctx.request_repaint_after(Duration::from_millis((1000.0 / fps) as u64));
            } else if window_focused && mood != Mood::Sleeping && idle_for < sleep_after {
                self.ctx.request_repaint_after(sleep_after - idle_for);
            }
        }
        if any_working {
            // With animations and the sidebar visible the status dot pulses at ~10 fps (it used to be
            // ~20 fps, a full frame every 50 ms while any agent worked); otherwise every 0.5 s.
            let ms = if self.cfg.ui.animations && window_focused && self.sidebar_visible { 100 } else { 500 };
            self.ctx.request_repaint_after(Duration::from_millis(ms));
        }
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::NewTab => self.new_tab_distributed(),
            Action::NewClaude => self.new_tab(Some("claude")),
            Action::ClosePane => {
                if let Some(id) = self.focused_id() {
                    self.close_pane(id);
                }
            }
            Action::SplitRight => self.split(Dir::Row),
            Action::SplitDown => self.split(Dir::Column),
            Action::NextPane => self.cycle_pane(1),
            Action::PrevPane => self.cycle_pane(-1),
            Action::NextTab if !self.tabs.is_empty() => self.active = (self.active + 1) % self.tabs.len(),
            Action::PrevTab if !self.tabs.is_empty() => self.active = (self.active + self.tabs.len() - 1) % self.tabs.len(),
            Action::NextTab | Action::PrevTab => {}
            Action::ToggleSidebar => self.sidebar_visible = !self.sidebar_visible,
            Action::ToggleRail => self.toggle_rail(),
            Action::FontBigger => self.font_size = (self.font_size + 1.0).min(40.0),
            Action::FontSmaller => self.font_size = (self.font_size - 1.0).max(7.0),
            Action::FontReset => self.font_size = self.cfg.font.size,
            Action::Clear => {
                if let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id)) {
                    p.clear();
                }
            }
            Action::OpenConfig => {
                platform::open_text(&config::config_path());
            }
            Action::NextTheme => {
                let current = self.cfg.theme.as_deref().unwrap_or("nictalope");
                let i = themes::PRESETS.iter().position(|t| *t == current).map(|i| (i + 1) % themes::PRESETS.len()).unwrap_or(0);
                self.set_theme(themes::PRESETS[i]);
            }
            Action::Palette => self.palette.toggle(),
            Action::Settings => self.toggle_settings(),
            Action::Search => {
                self.hints = None;
                self.search_pane = self.focused_id();
                self.term_search.open();
                if let Some(p) = self.search_pane.and_then(|id| self.panes.get(&id)) {
                    // Si había texto seleccionado, se busca eso.
                    if let Some(sel) = p.selection_text().filter(|s| !s.contains('\n') && s.len() < 200) {
                        self.term_search.query = sel;
                    }
                    let term = p.term.lock();
                    self.term_search.refresh(&term);
                    drop(term);
                    if let Some(m) = self.term_search.current.clone() {
                        p.scroll_to(*m.start());
                    }
                }
            }
            Action::QuickSelect => {
                self.term_search.close();
                let Some(id) = self.focused_id() else { return };
                let Some(p) = self.panes.get(&id) else { return };
                let found = self.patterns.visible(&p.term.lock());
                if found.is_empty() {
                    self.hints = None;
                    self.toast(t("hints.none"));
                } else {
                    self.hints = Some((id, Hints::new(found)));
                    self.toast(t("hints.help"));
                }
            }
            Action::Compose => self.toggle_composer(),
            Action::SendToClaude => self.ide_send_selection(),
            Action::Reader => {
                if self.reader.is_some() {
                    self.reader = None;
                } else if let Some(id) = self.focused_id() {
                    self.open_reader(id);
                }
            }
            Action::Metrics => self.toggle_metrics(),
            Action::Flight => self.toggle_flight(),
            Action::Checkpoints => {
                if let Some(id) = self.focused_id() {
                    self.open_checkpoints(id);
                }
            }
            Action::NewTask => self.open_new_task(),
            Action::PrFeedback => {
                if let Some(id) = self.review.as_ref().map(|r| r.pane).or_else(|| self.focused_id()) {
                    self.open_pr_feedback(id);
                }
            }
            Action::Ship => {
                if let Some(id) = self.review.as_ref().map(|r| r.pane).or_else(|| self.focused_id()) {
                    self.open_ship(id);
                }
            }
            Action::Review => {
                if self.review.is_some() {
                    self.review = None;
                } else if let Some(id) = self.focused_id() {
                    self.open_review(id);
                }
            }
            Action::Broadcast => self.open_broadcast(String::new()),
            Action::Attempts => self.open_attempts(),
            Action::CompareAttempts => self.open_compare(None),
            Action::SweepAttempts => self.ask_sweep(None),
            Action::RevealSecrets => self.toggle_reveal_secrets(),
            Action::ProjectLayout => {
                let cwd = self.focused_cwd();
                self.open_project_layout(cwd);
            }
            Action::Record => {
                if let Some(id) = self.focused_id() {
                    self.toggle_recording(id);
                }
            }
            Action::Share => {
                if let Some(id) = self.focused_id() {
                    self.share_session(id);
                }
            }
            Action::Week => self.share_week(),
            Action::RemoteControl => {
                if let Some(id) = self.focused_id() {
                    self.remote_control(id);
                }
            }
            Action::PrevPrompt => self.jump_prompt(true),
            Action::NextPrompt => self.jump_prompt(false),
            Action::CopyLastOutput => self.copy_last_output(),
            Action::QuickTerminal => self.quick_toggle(),
            Action::Schedule => self.toggle_schedule(),
            Action::Awake => self.awake_cycle(),
            Action::Browser => self.toggle_browser(),
            Action::DesignPick => self.design_pick_toggle(),
            Action::Notes => self.toggle_notes(),
            Action::SystemMetrics => self.with_features(|fs, cx| fs.sysmetrics.toggle(cx)),
            Action::Remote => self.features.remote.toggle_modal(),
            Action::Voice => self.features.voice.toggle_modal(),
            Action::CheckUpdates => self.check_updates_now(),
            Action::GotoTab(i) => {
                if i < self.tabs.len() {
                    self.active = i;
                }
            }
        }
    }

    fn set_theme(&mut self, name: &str) {
        self.theme_preview = None;
        if let Err(e) = crate::settings::save_theme_at(&config::config_path(), name) {
            self.toast(tf("settings.error", &[("e", &e)]));
            self.reload_config();
            return;
        }
        self.settings_sync_theme(name);
        self.reload_config();
        self.toast(tf("toast.theme", &[("name", name)]));
    }

    fn match_action(&self, key: Key, m: &egui::Modifiers) -> Option<Action> {
        // Ir a la pestaña N: ⌘N en macOS, Alt+N en Linux/Windows.
        let goto = if IS_MAC { m.mac_cmd && !m.ctrl && !m.alt && !m.shift } else { m.alt && !m.ctrl && !m.shift };
        if goto {
            let n = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            if let Some(i) = n.iter().position(|k| *k == key) {
                return Some(Action::GotoTab(i));
            }
        }
        self.keymap.iter().find(|(_, c)| c.matches(key, m)).map(|(a, _)| *a)
    }

    // ---------------------------------------------------------------- vistas

    fn display_name(&self, id: PaneId) -> String {
        self.panes_view().display_name(id)
    }

    /// Intensidad del pulso para el estado Working (1.0 = sin animación).
    fn pulse(&self, s: Status) -> f32 {
        if s != Status::Working || !self.cfg.ui.animations {
            return 1.0;
        }
        let t = self.ctx.input(|i| i.time) as f32;
        0.55 + 0.45 * (t * 4.0).sin().abs()
    }

    fn status_color(&self, s: Status) -> Color32 {
        match s {
            Status::Working => self.ui.working,
            Status::Done => self.ui.done,
            Status::Waiting => self.ui.waiting,
            Status::Idle => self.ui.muted.gamma_multiply(0.6),
        }
    }

    fn keyboard(&mut self, ui: &mut egui::Ui) {
        let term_id = Id::unique(TERM_ID);
        let events = ui.input(|i| i.events.clone());
        if !events.is_empty() {
            self.last_user_input = Instant::now();
        }

        // Atajos globales (funcionan aunque el foco esté en el buscador). Con el visor de navegador
        // enfocado, los que solo sirven en el terminal (⌘↑, ⌘↓) son de la página.
        let page_keys = self.browser_canvas_focused();
        let mut actions = Vec::new();
        for ev in &events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev
                && let Some(a) = self.match_action(*key, modifiers)
                && !(page_keys && a.terminal_only())
            {
                actions.push(a);
            }
        }

        // A blocking dialog (closing the window) takes every key; one with fields only lets the
        // global shortcuts through (checked below, after the composer, settings and attempts).
        let feature_keys = self.features_keys();
        if feature_keys == feature::Keys::Block {
            return;
        }
        // Con el compositor abierto, el teclado es suyo (Esc lo cierra y guarda el borrador).
        if self.composer.is_some() && !self.palette.open {
            if ui.memory(|m| m.focused().is_none())
                && let Some(c) = self.composer.as_mut()
            {
                c.focus = true;
            }
            let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            if esc {
                self.close_composer();
            }
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // Ajustes: Esc cancela; lo demás no va al terminal.
        if self.settings_own_keyboard(&events) {
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // Tareas: con «Nueva tarea» o la confirmación de archivar abiertas, el teclado es suyo.
        if self.tasks_own_keyboard(&events) {
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // Intentos: con su cuadro, la comparación o una confirmación abiertos, el teclado es suyo.
        if self.review.is_none() && self.attempts_own_keyboard(&events) {
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // A feature with a dialog open takes the keyboard the same way.
        if feature_keys == feature::Keys::Shortcuts {
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        let nothing_focused = ui.memory(|m| m.focused().is_none());
        if nothing_focused {
            ui.memory_mut(|m| m.request_focus(term_id));
        }
        let term_focused = ui.memory(|m| m.has_focus(term_id));
        if term_focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    term_id,
                    EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true },
                )
            });
        }

        // Selección rápida: las letras eligen una etiqueta en vez de ir al programa.
        if let Some((hid, hints)) = self.hints.as_mut() {
            let hid = *hid;
            let mut picked = None;
            let mut cancel = false;
            for ev in &events {
                match ev {
                    egui::Event::Key { key: Key::Escape, pressed: true, .. } => cancel = true,
                    egui::Event::Text(t) => match hints.push(t) {
                        HintResult::Pending => {}
                        HintResult::Picked(text, paste) => picked = Some((text, paste)),
                        HintResult::Cancel => cancel = true,
                    },
                    _ => {}
                }
            }
            if let Some((text, paste)) = picked {
                self.hints = None;
                if paste {
                    self.paste_guarded(hid, text, false);
                } else {
                    let short: String = crate::secrets_guard::redact(&text).chars().take(48).collect();
                    if self.copy_guarded(text) {
                        self.toast(tf("hints.copied", &[("t", &short)]));
                    }
                }
            } else if cancel {
                self.hints = None;
            }
            for a in actions {
                self.run_action(a);
            }
            return;
        }

        // Con el diff de Claude a la vista, el teclado es del diff.
        if self.ide_keys(&events) {
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // En el lector, Esc lo cierra (← y → los maneja la vista).
        if self.reader.is_some() && self.review.is_none() {
            let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            if esc && !self.palette.open {
                self.reader = None;
                if let Some(id) = self.focused_id() {
                    self.focus_pane(id);
                }
            }
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // En modo revisión el teclado es de la revisión (Esc la cierra si no hay un comentario abierto).
        if let Some(r) = &mut self.review {
            let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            if esc && !self.palette.open {
                if r.draft.is_some() {
                    r.draft = None;
                } else {
                    self.review = None;
                }
            }
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // En el panel de métricas no se escribe en el terminal; Esc lo cierra.
        if self.metrics.is_some() {
            let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            if esc && !self.palette.open && self.workflows.run.is_none() && self.workflows.save.is_none() {
                self.close_metrics();
            }
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // En la línea de tiempo no se escribe en el terminal; Esc la cierra.
        if self.flight.is_some() {
            let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            if esc && !self.palette.open {
                self.close_flight();
            }
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // En la vista Horario no se escribe en el terminal; Esc la cierra.
        if self.schedule_open() {
            let esc = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Escape, pressed: true, .. }));
            if esc && !self.palette.open {
                self.close_schedule();
            }
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        // Con la barra de búsqueda abierta, el teclado es de ella.
        if self.palette.open {
            for a in actions {
                self.run_action(a);
            }
            return;
        }
        if term_focused
            && actions.is_empty()
            && let Some(id) = self.focused_id()
        {
            self.term_input(id, &events, term_input::TermInput { hide_on_esc: false, track_images: true });
        }
        for a in actions {
            self.run_action(a);
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Primero el modo de accesibilidad: tiene que quedar antes de que egui arme el cuadro.
        self.a11y_mode(ctx);
        cauce_view::dev_clicks(ctx, raw);
        raw.events.append(&mut self.dev.raw);
        self.flight_raw_input(raw);
    }

    /// Corre antes de cada `ui` y también con la ventana minimizada, tapada o escondida (sin `ui`).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.quick_logic(ctx);
        if ctx.input(|i| i.viewport().visible() == Some(false)) {
            // Nothing is on screen: output only wakes the UI every `pane::OFFSCREEN_REPAINT`.
            for p in self.panes.values() {
                p.wake.set_visible(false);
            }
        }
        // Channels, hooks and status are handled here, not in `ui()`: with the window hidden,
        // minimized or covered eframe runs only `logic`, and the background threads' `request_repaint()`
        // still gets here, so nothing piles up and notifications keep firing.
        if self.cfg_rx.try_recv().is_ok() {
            while self.cfg_rx.try_recv().is_ok() {}
            self.reload_config();
        }
        self.drain_events();
        self.handle_notification_clicks(ctx);
        // Un hilo de fondo que entró en pánico ya no manda datos: se avisa en vez de mostrar los viejos.
        for (thread, msg) in crate::crash::take_pending() {
            self.toast(tf("crash.notice", &[("thread", &thread), ("msg", &msg)]));
        }
        let focused_now = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused_now != self.window_focus {
            self.window_focus = focused_now;
            // Modo 1004: el programa quiere saber cuándo la ventana gana o pierde el foco.
            if let Some(p) = self.focused_id().and_then(|id| self.panes.get(&id))
                && p.mode().contains(TermMode::FOCUS_IN_OUT)
            {
                p.write_raw(if focused_now { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
            }
        }
        self.drain_bridge(focused_now);
        self.drain_agy(focused_now);
        self.drain_osc_notify(focused_now);
        self.tick_outbox();
        self.budget_tick();
        self.ide_tick(focused_now);
        self.tick_attempts();
        self.tick_tasks();
        self.tick_quotas();
        self.tick_triggers();
        self.update_status(focused_now);
        self.shell_marks_tick(focused_now);
        self.stuck_tick(focused_now);
        self.pet_tick(focused_now);
        self.verify_tick(focused_now);
        self.flight_tick();
        self.unattended_tick();
        self.browser_tick();
        self.features_tick();
        self.sync_targets();
        let hidden = ctx.input(|i| i.viewport().visible() == Some(false));
        if hidden {
            // `ui()` saves at its end; hidden, there is no `ui()`.
            self.save_state(false);
            // Queued prompts and unattended runs schedule their own wakeups; this is a safety net.
            if self.orch.outbox.next_wake().is_some() || self.unattended_has_pending() {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
        // The test hooks (`NICTALOPE_DEMO_*`, screenshots) need real frames: with the window hidden,
        // ask for one per second.
        if has_demo_env() && hidden && self.hidden_tick.elapsed() >= Duration::from_secs(1) {
            self.hidden_tick = Instant::now();
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Channels, hooks and status were already handled in `logic`, which runs right before.
        self.frame_start(ui.ctx());
        self.window_fx(frame);
        self.a11y_frame(ui.ctx());
        self.dev_inject(ui);
        self.measure_cell();

        let ui_bg = self.ui.chrome;
        let sidebar = self.sidebar_panel(ui_bg);
        if self.cfg.ui.animations {
            let mut open = self.sidebar_visible;
            sidebar.show_collapsible(ui, &mut open, |ui| self.sidebar(ui));
        } else if self.sidebar_visible {
            sidebar.show(ui, |ui| self.sidebar(ui));
        }
        egui::Panel::top("tabs")
            .exact_size(36.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(ui_bg).inner_margin(Margin::symmetric(8, 4)))
            .show(ui, |ui| self.tab_bar(ui));
        egui::Panel::bottom("status")
            .exact_size(30.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(ui_bg).inner_margin(Margin::symmetric(10, 3)))
            .show(ui, |ui| self.status_bar(ui));
        self.side_panels(ui);
        let term_bg = self.theme.fill;
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(term_bg)).show(ui, |ui| self.main_view_ui(ui));

        self.first_frame();
        self.show_palette(ui);
        let ctx = ui.ctx().clone();
        self.composer_ui(&ctx);
        self.settings_ui(&ctx);
        self.welcome(ui);
        self.daemon_notice(ui);
        self.paste_confirm(ui);
        self.confirm_modal(ui);
        self.plugins_frame(ui);
        self.broadcast_ui(ui);
        self.attempts_ui(ui);
        self.tasks_ui(ui);
        self.layout_trust_ui(ui);
        self.share_ui(ui);
        self.features_overlay(ui);
        self.stuck_ui(ui);
        self.workflow_modals(ui);
        self.cauce_done_ui(ui);
        self.checkpoints_ui(ui);
        self.dev_hooks();
        self.keyboard(ui);
        self.quick_frame(ui);
        self.paint_toast(ui);
        self.save_state(false);
        self.sync_pane_visibility();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_recordings();
        // The flight log is written by its own thread: let it finish before the process ends.
        self.flight_rec.flush();
        self.browser_shutdown();
        self.features_shutdown();
        let keep = self.features.close.keep_on_exit(&self.cfg);
        self.save_exit_state(keep);
        // Con el daemon, cerrar la ventana solo desconecta lo que va al estado guardado.
        self.daemon_on_exit(keep);
        self.ide.shutdown();
        self.unattended_shutdown();
        self.verify_shutdown();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        crate::translucency::clear_color(self.ui.bg, &self.cfg.window)
    }
}
