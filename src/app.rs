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
use crate::keys::{Action, Combo, parse_list};
use crate::layout::{Dir, Divider, Node, PaneId};
use crate::palette::{Choice, Item, Palette};
use crate::pane::{Mark, Pane, Status, Theme, View};
use crate::pet::{self, Mood, Pet};
use crate::platform::{self, IS_MAC};
use crate::profiles;
use crate::sessions::{self, PaneProc, Snapshot, Target, Targets};
use crate::state::{self, SavedNode, State};
use crate::themes;
use crate::tips::{TIPS, TipAction};
use crate::ui_kit;
use crate::updates::{self, Release};

mod a11y_view;
mod agy_view;
mod api_view;
mod attempts_view;
mod budget_view;
mod cauce_view;
mod checkpoints_view;
mod composer_view;
mod daemon_view;
mod distribution_view;
mod flight_view;
mod git_info_view;
mod ide_view;
mod image_preview_view;
mod metrics_view;
mod orchestrate_view;
mod osc_notify_view;
mod plugin_agent_view;
mod plugins_view;
mod project_view;
mod quick_view;
mod reader_view;
mod review_view;
mod secrets_view;
mod settings_plugins;
mod settings_view;
mod share_view;
mod shell_marks_view;
mod sidebar_context_view;
mod stuck_view;
mod term_input;
mod translucency_view;
mod ui_kit_view;
mod unattended_view;
mod vault_view;
mod verify_view;
mod workflow_view;

pub struct Tab {
    pub root: Node,
    pub focused: PaneId,
}

/// Lo que se arrastra hacia el terminal para verlo en vista dividida.
#[derive(Clone, Copy, Debug)]
enum DragItem {
    Tab(usize),
    Pane(PaneId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Left,
    Right,
    Top,
    Bottom,
}

/// Acciones de los menús contextuales (se aplican después de dibujar).
#[derive(Clone, Copy, Debug)]
enum Arrange {
    /// Trae una pestaña (o un panel) junto a la pestaña activa.
    Attach(DragItem, Zone),
    /// Saca un panel a su propia pestaña.
    Detach(PaneId),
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
        Self {
            bg: hex(&c.ui_background),
            chrome: crate::translucency::chrome_fill(hex(&c.ui_background), &cfg.window),
            surface: hex(&c.ui_surface),
            text: hex(&c.ui_text),
            muted: hex(&c.ui_muted),
            accent: hex(&c.accent),
            working: hex(&c.working),
            waiting: hex(&c.waiting),
            done: hex(&c.done),
        }
    }
}

pub struct App {
    ctx: egui::Context,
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
    mon_rx: Receiver<Snapshot>,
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
    toast: Option<(String, Instant)>,
    /// Marcas del shell: el prompt al que se saltó y la línea del clic derecho.
    shell_ui: shell_marks_view::ShellUi,
    /// Estado guardado que se restaura en el primer frame (cuando ya hay fuentes y tamaño real).
    pending_restore: Option<Option<State>>,
    /// Pruebas sin permisos de captura: NICTALOPE_TYPE teclea texto al arrancar
    /// y NICTALOPE_SCREENSHOT=/ruta.bmp guarda una captura de la propia ventana.
    dev: DevHooks,

    pets: Vec<Pet>,
    last_user_input: Instant,
    /// Tema que se está previsualizando con el mouse (en memoria; no toca `config.toml`).
    theme_preview: Option<String>,
    tip_idx: usize,
    tip_since: Instant,
    tips_hidden: bool,
    welcomed: bool,
    update_rx: Option<Receiver<Release>>,
    update: Option<Release>,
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
    /// Formulario para cerrar una tarea de cauce con su evidencia.
    cauce_done: Option<cauce_view::DoneForm>,
    /// Puntos de control por turno: el hilo que los guarda y la ventana con la lista.
    checkpoints: checkpoints_view::Checkpoints,
    /// Último cuadro pedido con la ventana escondida (ver `logic`).
    hidden_tick: Instant,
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
    review_sent: bool,
    shot: Option<PathBuf>,
    /// Eventos de `hover:`/`at:` para la entrada cruda del cuadro siguiente (así los ven los widgets).
    raw: Vec<egui::Event>,
    /// NICTALOPE_DEMO_SETTINGS (ver settings_view.rs).
    settings_opened: bool,
    settings_saved: bool,
    settings_hover: Option<crate::settings::Look>,
    /// Acciones de «Claves» (NICTALOPE_DEMO_SETTINGS=keys:...): las que esperan y las de este cuadro.
    settings_keys_later: Vec<vault_view::KeyDo>,
    settings_keys: Vec<vault_view::KeyDo>,
}

const TERM_ID: &str = "nictalope-term";

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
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
        let (targets, mon_rx) = sessions::spawn(ctx.clone(), cauce_watcher);
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            theme: Theme::from_config(&cfg),
            ui: Ui::from_config(&cfg),
            keymap: build_keymap(&cfg),
            font_size: saved.as_ref().and_then(|s| s.font_size).unwrap_or(cfg.font.size),
            sidebar_visible: saved.as_ref().and_then(|s| s.sidebar_visible).unwrap_or(cfg.sidebar.visible),
            sidebar_place: crate::distribution::Placement::from_config(&cfg),
            cfg,
            error,
            ctx: ctx.clone(),
            panes: HashMap::new(),
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            tx,
            rx,
            cfg_rx,
            _watcher: watcher,
            targets,
            mon_rx,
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
            update_rx: None,
            update: None,
            guard: Default::default(),
            images: Default::default(),
            palette: Palette::default(),
            lang_override: saved.as_ref().and_then(|s| s.language.clone()),
            mcp: Vec::new(),
            confirm: None,
            bridge: None,
            bridge_rx: None,
            approvals: Vec::new(),
            quota_warned: Vec::new(),
            bg_sessions: Arc::default(),
            plugins: crate::plugins::Runtime::new(ctx.clone()),
            ide: crate::ide::Hub::new({
                let ctx = ctx.clone();
                Arc::new(move || ctx.request_repaint())
            }),
            share: None,
            cauce_done: None,
            checkpoints: Default::default(),
            hidden_tick: Instant::now(),
            git: Default::default(),
            stuck: Default::default(),
            budget: HashMap::new(),
            verify: Default::default(),
            a11y: Default::default(),
            quick: quick_view::Quick::new(&ctx),
            unattended: Default::default(),
            daemon: Default::default(),
        };
        if let Some((b, rx)) = crate::bridge::start(ctx.clone()) {
            app.bridge = Some(b);
            app.bridge_rx = Some(rx);
        }
        if app.cfg.integrations.claude.background {
            spawn_bg_watcher(app.bg_sessions.clone(), ctx.clone());
        }
        app.load_mcp();
        i18n::set(i18n::resolve(app.lang_override.as_deref().unwrap_or(&app.cfg.ui.language)));
        if app.cfg.updates.check && std::env::var_os("NICTALOPE_SCREENSHOT").is_none() {
            app.update_rx = Some(updates::spawn_check(ctx.clone()));
        }
        if app.error.is_none() {
            app.error = config::insecure_permissions();
        }
        app.rebuild_pets();
        app.quick_apply_config();
        app.unattended_apply_config();
        // El daemon arranca en segundo plano (y retira uno ajeno): la interfaz no lo espera.
        app.daemon_start(saved.as_ref());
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
        if self.cfg.terminal.restore_sessions
            && let Some(s) = saved
        {
            self.restore(&s);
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
        self.toast = Some((msg.into(), Instant::now()));
    }

    // ---------------------------------------------------------------- estado

    fn restore(&mut self, s: &State) {
        let mut restored = 0;
        for node in &s.tabs {
            let mut focused = None;
            if let Some(root) = self.restore_node(node, &mut focused, &mut restored) {
                let first = leaves(&root)[0];
                self.tabs.push(Tab { root, focused: focused.unwrap_or(first) });
            }
        }
        self.active = s.active.min(self.tabs.len().saturating_sub(1));
        if restored > 0 {
            self.toast(tf("toast.restored", &[("n", &restored.to_string())]));
        }
        self.daemon_toast();
    }

    fn restore_node(&mut self, node: &SavedNode, focused: &mut Option<PaneId>, restored: &mut usize) -> Option<Node> {
        match node {
            SavedNode::Leaf { cwd, command, agent, session_id, focused: f, profile, daemon } => {
                // Siguió vivo en el daemon: vuelve a su lugar tal como estaba (sin `--resume`).
                if let Some(id) = daemon.as_ref().and_then(|d| self.daemon_attach(d, command, session_id, profile)) {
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
                let id = self.spawn_pane(cwd, cmd.as_deref(), self.grid_size(self.last_area), profile.clone())?;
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
            font_size: Some(self.font_size),
            active: self.active,
            tabs: self.tabs.iter().map(|t| self.save_node(&t.root, t.focused)).collect(),
            welcomed: self.welcomed,
            language: self.lang_override.clone(),
            daemon_notice: self.daemon_notice_seen(),
        }
    }

    // ---------------------------------------------------------------- mascotas

    fn pet_names(&self) -> Vec<String> {
        if let Some(pets) = self.settings_pets() {
            return pets;
        }
        if self.cfg.pet.enabled { self.cfg.pet.kinds.clone() } else { Vec::new() }
    }

    /// Recrea las mascotas conservando las que ya estaban (para no cortar su animación).
    fn rebuild_pets(&mut self) {
        let species = pet::resolve(&self.pet_names(), &self.cfg.pet.custom);
        let mut old = std::mem::take(&mut self.pets);
        for (i, sp) in species.into_iter().enumerate() {
            match old.iter().position(|p| p.species.name == sp.name) {
                Some(j) => self.pets.push(old.remove(j)),
                None => self.pets.push(Pet::new(sp, i as u64 + 7)),
            }
        }
    }

    fn set_pets(&mut self, names: Vec<String>) -> bool {
        if let Err(e) = crate::settings::save_pets_at(&config::config_path(), &names) {
            self.toast(tf("settings.error", &[("e", &e)]));
            self.reload_config();
            return false;
        }
        self.settings_sync_pets(&names);
        self.reload_config();
        true
    }

    fn toggle_pet(&mut self, name: &str) -> bool {
        let mut names = self.pet_names();
        match names.iter().position(|n| n == name) {
            Some(i) => {
                names.remove(i);
            }
            None => names.push(name.to_string()),
        }
        self.set_pets(names)
    }

    fn pet_mood(&self, window_focused: bool) -> Mood {
        let statuses: Vec<Status> = self.panes.values().map(|p| p.status).collect();
        if statuses.contains(&Status::Working) {
            Mood::Working
        } else if statuses.contains(&Status::Done) {
            Mood::Done
        } else if !window_focused || self.last_user_input.elapsed() > Duration::from_secs(self.cfg.pet.sleep_after_secs) {
            Mood::Sleeping
        } else if statuses.contains(&Status::Waiting) {
            Mood::Waiting
        } else {
            Mood::Idle
        }
    }

    fn pet_summary(&self) -> String {
        let count = |s: Status| self.panes.values().filter(|p| p.status == s).count();
        let (w, d, q) = (count(Status::Working), count(Status::Done), count(Status::Waiting));
        let tokens: u64 = self
            .panes
            .keys()
            .map(|id| {
                self.procs
                    .get(id)
                    .and_then(|p| p.claude.as_ref())
                    .map(|c| c.total_tokens)
                    .filter(|&n| n > 0)
                    .or_else(|| self.panes.get(id).and_then(|p| p.hook.as_ref()).and_then(|h| h.quota.total_tokens))
                    .unwrap_or(0)
            })
            .sum();
        let mut parts = Vec::new();
        if w > 0 {
            parts.push(tf("pet.working", &[("n", &w.to_string())]));
        }
        if d > 0 {
            parts.push(tf("pet.done", &[("n", &d.to_string())]));
        }
        if q > 0 {
            parts.push(tf("pet.waiting", &[("n", &q.to_string())]));
        }
        if tokens > 0 {
            parts.push(tf("pet.tokens", &[("n", &fmt_tokens(tokens))]));
        }
        if parts.is_empty() { t("pet.calm").into() } else { parts.join(" · ") }
    }

    /// Cómo se reparten las mascotas en una franja de ancho `width`.
    fn pet_strip(&self, width: f32) -> pet::StripLayout {
        pet::strip_layout(&self.pets.iter().map(|p| p.species.clone()).collect::<Vec<_>>(), width, self.cfg.pet.scale)
    }

    /// Pinta las mascotas en `strip` y devuelve true si alguna fue tocada.
    fn paint_pets(&mut self, painter: &egui::Painter, strip: Rect, mood: Mood, click: Option<egui::Pos2>) {
        let now = self.ctx.input(|i| i.time);
        let layout = self.pet_strip(strip.width());
        let text = self.ui.text;
        let summary = click.is_some().then(|| self.pet_summary());
        for (i, p) in self.pets.iter_mut().enumerate() {
            // Cada mascota tiene su carril para no encimarse (si no entran, se achican o van en dos filas).
            let lane = layout.lane(strip, i);
            let body = p.update_and_paint(painter, lane, layout.scale, mood, now, text);
            if let (Some(pos), Some(msg)) = (click, &summary)
                && body.expand(4.0).contains(pos)
            {
                p.say(msg.clone(), now);
            }
        }
    }

    // ---------------------------------------------------------------- sugerencias

    fn run_tip(&mut self, action: TipAction) {
        match action {
            TipAction::Theme(t) => self.set_theme(t),
            TipAction::Pet(p) => {
                let ok = self.pet_names().iter().any(|n| n == p) || self.toggle_pet(p);
                if ok {
                    self.toast(tf("toast.pet_arrived", &[("p", p)]));
                }
            }
            TipAction::Launch(cmd) => self.new_tab(Some(cmd)),
            TipAction::SplitRight => self.split(Dir::Row),
            TipAction::OpenConfig => self.run_action(Action::OpenConfig),
            TipAction::Palette => self.palette.toggle(),
            TipAction::Search => self.run_action(Action::Search),
            TipAction::QuickSelect => self.run_action(Action::QuickSelect),
            TipAction::Review => self.run_action(Action::Review),
            TipAction::Compose => self.run_action(Action::Compose),
            TipAction::Reader => self.run_action(Action::Reader),
            TipAction::Settings => self.run_action(Action::Settings),
            TipAction::None => {}
        }
    }

    fn tip_card(&mut self, ui: &mut egui::Ui) {
        if self.window_focus
            && self.last_user_input.elapsed() < Duration::from_secs(15)
            && self.tip_since.elapsed() > Duration::from_secs(45)
        {
            self.tip_idx = (self.tip_idx + 1) % TIPS.len();
            self.tip_since = Instant::now();
        }
        let tip = &TIPS[self.tip_idx];
        // Aparece con un fundido cada vez que cambia.
        let fade = if self.cfg.ui.animations { (self.tip_since.elapsed().as_secs_f32() / 0.35).min(1.0) } else { 1.0 };
        if fade < 1.0 {
            self.ctx.request_repaint();
        }
        let mut next = false;
        let mut close = false;
        let mut run = None;
        let kit = self.kit();
        self.kit().side_card(lift(self.ui.surface, 0.04).gamma_multiply(fade)).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(ui_kit::bold(format!("✦ {}", t(tip.title)), 12.0).color(self.ui.accent.gamma_multiply(fade)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit.dismiss_button(ui, t("a11y.close_tip")) {
                            close = true;
                        }
                    });
                });
                ui.label(RichText::new(t(tip.body)).size(11.0).color(self.ui.text.gamma_multiply(0.85 * fade)));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if let Some(label) = tip.button
                        && ui.add(kit.small_button(t(label))).clicked()
                    {
                        run = Some(tip.action);
                    }
                    if ui.add(kit.link_button(t("tip.next"))).clicked() {
                        next = true;
                    }
                });
            });
        });
        if next {
            self.tip_idx = (self.tip_idx + 1) % TIPS.len();
            self.tip_since = Instant::now();
        }
        if close {
            self.tips_hidden = true;
        }
        if let Some(a) = run {
            self.run_tip(a);
        }
    }

    fn update_card(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self.update.clone() else { return };
        let mut action = None;
        let kit = self.kit();
        self.kit().side_card(self.ui.done.gamma_multiply(0.6)).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.label(ui_kit::bold(tf("update.available", &[("v", &r.version)]), 12.0).color(self.ui.done));
                ui.label(RichText::new(tf("update.current", &[("v", updates::CURRENT)])).size(11.0).color(self.ui.muted));
                if !r.notes.is_empty() {
                    ui.label(RichText::new(&r.notes).size(11.0).color(self.ui.text.gamma_multiply(0.85)));
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(kit.small_button(t("update.how"))).clicked() {
                        action = Some(0);
                    }
                    if ui.add(egui::Button::new(RichText::new(t("update.notes")).size(11.0)).frame(false)).clicked() {
                        action = Some(1);
                    }
                    if ui.add(kit.link_button(t("update.skip"))).clicked() {
                        action = Some(2);
                    }
                });
            });
        });
        match action {
            Some(0) => {
                let cmd = platform::update_command(env!("CARGO_MANIFEST_DIR"));
                self.ctx.copy_text(cmd);
                self.toast(t("update.copied"));
            }
            Some(1) => {
                platform::open(&r.url);
            }
            Some(2) => {
                updates::skip(&r.version);
                self.update = None;
            }
            _ => {}
        }
    }

    /// Barra de búsqueda: arma los resultados y ejecuta lo que se elija.
    fn show_palette(&mut self, ui: &mut egui::Ui) {
        if !self.palette.visible(ui.ctx()) {
            return;
        }
        let mut items = Vec::new();
        let rec_key = if self.focused_id().is_some_and(|id| self.is_recording(id)) { "act.record_stop" } else { "act.record" };
        let actions: [(Action, &'static str); 26] = [
            (Action::Search, "act.search"),
            (Action::QuickSelect, "act.quick_select"),
            (Action::Review, "act.review"),
            (Action::Compose, "act.compose"),
            (Action::Reader, "act.reader"),
            (Action::SendToClaude, "act.send_to_claude"),
            (Action::Record, rec_key),
            (Action::Share, "act.share"),
            (Action::Metrics, "act.metrics"),
            (Action::NewTab, "act.new_tab"),
            (Action::NewClaude, "act.new_claude"),
            (Action::SplitRight, "act.split_right"),
            (Action::SplitDown, "act.split_down"),
            (Action::ClosePane, "act.close_pane"),
            (Action::ToggleSidebar, "act.toggle_sidebar"),
            (Action::NextTheme, "act.next_theme"),
            (Action::FontBigger, "act.font_bigger"),
            (Action::FontSmaller, "act.font_smaller"),
            (Action::FontReset, "act.font_reset"),
            (Action::Clear, "act.clear"),
            (Action::OpenConfig, "act.open_config"),
            (Action::PrevPrompt, "act.prev_prompt"),
            (Action::NextPrompt, "act.next_prompt"),
            (Action::CopyLastOutput, "act.copy_last_output"),
            (Action::Flight, "act.flight"),
            (Action::Checkpoints, "act.checkpoints"),
        ];
        for (a, key) in actions {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        for (a, key) in [(Action::Broadcast, "act.broadcast"), (Action::ProjectLayout, "act.project_layout")] {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        for (a, key) in [(Action::Attempts, "act.attempts"), (Action::CompareAttempts, "act.compare_attempts")] {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        let (a, key) = (Action::RevealSecrets, "act.reveal_secrets");
        items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        let (a, key) = (Action::Settings, "act.settings");
        items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        self.distribution_items(&mut items);
        items.push(Item {
            choice: Choice::Action(Action::QuickTerminal),
            title: t("act.quick_terminal").into(),
            detail: String::new(),
            cat: "cat.action",
        });
        for (a, key) in [(Action::Schedule, "act.schedule"), (Action::Awake, "act.awake")] {
            items.push(Item { choice: Choice::Action(a), title: t(key).into(), detail: String::new(), cat: "cat.action" });
        }
        items.push(Item {
            choice: Choice::Welcome,
            title: t("act.show_welcome").into(),
            detail: String::new(),
            cat: "cat.action",
        });
        // Sesiones abiertas.
        for tab in &self.tabs {
            for id in leaves(&tab.root) {
                let proc = self.procs.get(&id);
                let where_ = proc.and_then(|x| x.cwd.as_ref()).map(|c| short_path(c)).unwrap_or_default();
                let agent = proc.and_then(|x| x.agent).unwrap_or("");
                items.push(Item {
                    choice: Choice::Session(id),
                    title: self.display_name(id),
                    detail: format!("{agent} {where_}").trim().to_string(),
                    cat: "cat.session",
                });
            }
        }
        // Lanzadores (con cada perfil, si hay).
        for l in &self.cfg.launchers {
            if self.cfg.profiles.is_empty() {
                items.push(Item {
                    choice: Choice::Launch { command: l.command.clone(), profile: None },
                    title: l.name.clone(),
                    detail: l.command.clone(),
                    cat: "cat.launch",
                });
            }
            for p in &self.cfg.profiles {
                items.push(Item {
                    choice: Choice::Launch { command: l.command.clone(), profile: Some(p.name.clone()) },
                    title: format!("{} · {}", l.name, p.name),
                    detail: l.command.clone(),
                    cat: "cat.launch",
                });
            }
        }
        self.workflow_items(&mut items);
        if self.focused_id().and_then(|id| self.procs.get(&id)).and_then(|p| p.cauce.as_ref()).is_some() {
            for (cmd, key) in [("/onboard", "cauce.onboard"), ("/flow", "cauce.flow"), ("/autobuild", "cauce.autobuild")] {
                items.push(Item { choice: Choice::Cauce(cmd), title: cmd.into(), detail: t(key).into(), cat: "cat.cauce" });
            }
        }
        // MCP y secretos.
        items.push(Item { choice: Choice::OpenMcp, title: t("act.open_mcp").into(), detail: String::new(), cat: "cat.action" });
        items.push(Item { choice: Choice::AgySync, title: t("act.agy_sync").into(), detail: String::new(), cat: "cat.action" });
        items.push(Item {
            choice: Choice::NewSecret,
            title: t("act.new_secret").into(),
            detail: String::new(),
            cat: "cat.action",
        });
        for s in &self.mcp {
            let agents = if s.agents.is_empty() { "claude, codex, agy".to_string() } else { s.agents.join(", ") };
            items.push(Item { choice: Choice::OpenMcp, title: s.name.clone(), detail: agents, cat: "cat.mcp" });
        }
        items.extend(self.plugin_items());
        for s in crate::secrets::list() {
            items.push(Item {
                choice: Choice::Secret(s.name.clone()),
                title: s.name.clone(),
                detail: if s.note.is_empty() { tf("secret.use", &[("name", &s.name)]) } else { s.note.clone() },
                cat: "cat.secret",
            });
        }
        let current_theme = self.cfg.theme.as_deref().unwrap_or("nictalope");
        for th in themes::PRESETS {
            let detail = if *th == current_theme { "✓".to_string() } else { String::new() };
            items.push(Item { choice: Choice::Theme(th.to_string()), title: th.to_string(), detail, cat: "cat.theme" });
        }
        let pets = self.pet_names();
        for p in pet::BUILTIN.iter().map(|s| s.to_string()).chain(self.cfg.pet.custom.iter().map(|c| c.name.clone())) {
            let detail = if pets.contains(&p) { "✓".to_string() } else { String::new() };
            items.push(Item { choice: Choice::Pet(p.clone()), title: p, detail, cat: "cat.pet" });
        }
        items.push(Item { choice: Choice::PetOff, title: t("act.pet_off").into(), detail: String::new(), cat: "cat.pet" });
        for l in Lang::ALL {
            let detail = if i18n::current() == l { "✓".to_string() } else { String::new() };
            items.push(Item { choice: Choice::Lang(l), title: l.native_name().into(), detail, cat: "cat.lang" });
        }
        // Archivos de la carpeta del panel (solo cuando se escribe algo).
        let (mode, needle) = self.palette.mode();
        if (mode == Some('/') || (mode.is_none() && needle.len() >= 2))
            && let Some(cwd) = self.focused_cwd()
        {
            for f in self.palette.files(&cwd) {
                let rel = f.strip_prefix(&cwd).unwrap_or(&f).to_string_lossy().into_owned();
                items.push(Item { choice: Choice::File(f), title: rel, detail: short_path(&cwd), cat: "cat.file" });
            }
        }

        let colors = crate::palette::Colors {
            bg: self.ui.bg,
            surface: self.ui.surface,
            text: self.ui.text,
            muted: self.ui.muted,
            accent: self.ui.accent,
        };
        let Some((choice, alt)) = self.palette.show(ui.ctx(), items, &colors) else { return };
        match choice {
            Choice::Action(a) => self.run_action(a),
            Choice::Welcome => self.welcomed = false,
            Choice::Session(id) => self.focus_pane(id),
            Choice::Launch { command, profile } => self.new_tab_with(Some(&command), profile),
            Choice::Theme(name) => self.set_theme(&name),
            Choice::Distribution(id) => self.apply_distribution(id),
            Choice::Pet(name) => {
                let _ = self.toggle_pet(&name);
            }
            Choice::PetOff => {
                let _ = self.set_pets(Vec::new());
            }
            Choice::Lang(l) => self.set_language(l),
            // Las claves se guardan en Ajustes › Claves (el valor no queda en memoria ni en el borrador).
            Choice::NewSecret => self.open_settings(settings_view::Section::Keys),
            Choice::Secret(name) => {
                if alt {
                    self.confirm = Some(Confirm::DeleteSecret(name));
                } else {
                    self.ctx.copy_text(format!("secret:{name}"));
                    self.toast(tf("secret.copied", &[("name", &name)]));
                }
            }
            Choice::OpenMcp => {
                let _ = crate::mcp::load();
                platform::open_text(&crate::mcp::path());
            }
            Choice::AgySync => self.confirm = Some(Confirm::AgySync),
            Choice::Plugin(pick) => self.plugin_pick(pick),
            // ⌘⏎ abre el archivo del flujo para editarlo.
            Choice::Workflow(w) if alt => platform::open_text(&w.path),
            Choice::Workflow(w) => self.start_workflow(*w),
            Choice::SaveWorkflow => self.open_save_workflow(),
            Choice::OpenWorkflows => self.open_workflows_dir(),
            Choice::Cauce(cmd) => {
                let repo =
                    self.focused_id().and_then(|id| self.procs.get(&id)).and_then(|p| p.cauce.as_ref()).map(|c| c.repo.clone());
                self.new_tab_in(repo, Some(&format!("claude \"{cmd}\"")), None);
            }
            Choice::File(path) => {
                if alt {
                    platform::open(&path.to_string_lossy());
                } else if let Some(id) = self.focused_id() {
                    // Claude menciona archivos con @ruta; en un shell va la ruta entre comillas.
                    let cwd = self.focused_cwd();
                    let rel =
                        cwd.as_ref().and_then(|c| path.strip_prefix(c).ok()).map(|p| p.to_path_buf()).unwrap_or(path.clone());
                    let is_claude = self.procs.get(&id).and_then(|p| p.agent) == Some("claude");
                    let text = if is_claude {
                        format!("@{} ", rel.to_string_lossy())
                    } else {
                        format!("'{}' ", rel.to_string_lossy().replace('\'', "'\\''"))
                    };
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.write(text.into_bytes());
                    }
                    self.ctx.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
                }
            }
        }
    }

    fn modal_frame(&self, danger: bool) -> egui::Frame {
        self.kit().modal_frame(danger)
    }

    /// Confirmaciones: borrar un secreto o escribir en la config global de agy.
    fn confirm_modal(&mut self, ui: &mut egui::Ui) {
        let Some(c) = self.confirm.take() else { return };
        let agy_cmds = matches!(c, Confirm::AgySync).then(|| crate::mcp::agy_sync_commands(&self.mcp, None));
        let (title, body, ok, danger) = match &c {
            Confirm::DeleteSecret(name) => {
                (tf("secret.delete_title", &[("name", name)]), t("secret.delete_body").to_string(), t("common.delete"), true)
            }
            Confirm::AgySync => {
                let cmds = agy_cmds.as_deref().unwrap_or_default();
                if cmds.is_empty() {
                    self.toast(t("agy.none"));
                    return;
                }
                let names = cmds.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
                (tf("agy.title", &[("n", &cmds.len().to_string())]), tf("agy.body", &[("names", &names)]), t("agy.ok"), false)
            }
            Confirm::Cauce { op, task, runner, .. } => {
                let args = [("task", task.as_str()), ("runner", runner.as_str())];
                match op {
                    crate::cauce::Op::Claim => {
                        (tf("cauce.claim_title", &args), tf("cauce.claim_body", &args), t("cauce.claim"), false)
                    }
                    crate::cauce::Op::Release => {
                        (tf("cauce.release_title", &args), tf("cauce.release_body", &args), t("cauce.release"), true)
                    }
                    crate::cauce::Op::Worktree => {
                        (tf("cauce.worktree_title", &args), tf("cauce.worktree_body", &args), t("cauce.worktree"), false)
                    }
                    // Cerrar va por su formulario (`open_cauce`); no llega a esta confirmación.
                    crate::cauce::Op::Done => (tf("cauce.close_title", &args), String::new(), t("cauce.close_ok"), false),
                }
            }
        };
        let kit = self.kit();
        let resp = kit.modal(ui.ctx(), Id::unique("confirm-dialog"), danger, 420.0, &title, &body, |ui| {
            ui.add_space(10.0);
            kit.modal_actions(ui, ok, danger)
        });
        let mut choice = resp.inner;
        if resp.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => match c {
                Confirm::DeleteSecret(name) => {
                    let _ = crate::secrets::delete(&name);
                }
                Confirm::Cauce { root, op, task, runner } => match crate::cauce::act(&root, op, &task, &runner) {
                    Ok(path) if op == crate::cauce::Op::Worktree => {
                        self.new_tab_in(Some(PathBuf::from(path)), None, None);
                        self.toast(tf("cauce.worktree_done", &[("task", &task)]));
                    }
                    Ok(_) => self.toast(tf("cauce.done", &[("task", &task)])),
                    Err(e) => self.toast(tf("cauce.failed", &[("e", &e)])),
                },
                Confirm::AgySync => {
                    let cmds = agy_cmds.unwrap_or_default();
                    let mut failed = Vec::new();
                    for (name, args) in &cmds {
                        let ok = std::process::Command::new("agy").args(args).status().map(|s| s.success()).unwrap_or(false);
                        if !ok {
                            failed.push(name.clone());
                        }
                    }
                    if failed.is_empty() {
                        self.toast(tf("agy.done", &[("n", &cmds.len().to_string())]));
                    } else {
                        self.toast(tf("agy.failed", &[("names", &failed.join(", "))]));
                    }
                }
            },
            Some(false) => {}
            None => self.confirm = Some(c),
        }
    }

    fn preview_theme(&mut self, name: Option<String>) {
        if self.theme_preview == name {
            return;
        }
        self.theme_preview = name;
        self.reload_config();
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        if self.welcomed {
            return;
        }
        let mut done = false;
        let mut action = None;
        let mut hovered_theme = None;
        let mut lang_pick = None;
        let frame = egui::Frame::new()
            .fill(self.ui.bg)
            .stroke(Stroke::new(1.0, self.ui.accent.gamma_multiply(0.5)))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(22));
        let resp = egui::Modal::new(Id::unique("welcome")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(440.0);
            ui.label(ui_kit::bold(t("welcome.title"), 20.0).color(self.ui.accent));
            ui.label(RichText::new(t("welcome.subtitle")).size(12.5).color(self.ui.muted));
            ui.add_space(12.0);
            for (title, body) in [
                ("welcome.f1.title", "welcome.f1.body"),
                ("welcome.f2.title", "welcome.f2.body"),
                ("welcome.f3.title", "welcome.f3.body"),
            ] {
                ui.label(ui_kit::bold(format!("✦ {}", t(title)), 12.5).color(self.ui.text));
                ui.label(RichText::new(t(body)).size(11.5).color(self.ui.muted));
                ui.add_space(4.0);
            }
            ui.add_space(8.0);
            ui.label(RichText::new(t("welcome.lang")).size(12.0).color(self.ui.text));
            ui.horizontal_wrapped(|ui| {
                for l in Lang::ALL {
                    if ui.selectable_label(i18n::current() == l, RichText::new(l.native_name()).size(11.0)).clicked() {
                        lang_pick = Some(l);
                    }
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new(t("welcome.theme")).size(12.0).color(self.ui.text));
            ui.horizontal_wrapped(|ui| {
                for t in themes::PRESETS {
                    let r =
                        ui.selectable_label(self.cfg.theme.as_deref().unwrap_or("nictalope") == *t, RichText::new(*t).size(11.0));
                    if r.hovered() {
                        hovered_theme = Some(t.to_string());
                    }
                    if r.clicked() {
                        action = Some(TipAction::Theme(t));
                    }
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new(t("welcome.pet")).size(12.0).color(self.ui.text));
            ui.horizontal_wrapped(|ui| {
                for p in pet::BUILTIN {
                    let on = self.pet_names().iter().any(|n| n == p);
                    if ui.selectable_label(on, RichText::new(*p).size(11.0)).clicked() {
                        action = Some(TipAction::Pet(p));
                    }
                }
            });
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new(RichText::new(t("welcome.claude")).size(12.0)).fill(lift(self.ui.surface, 0.05)))
                    .clicked()
                {
                    action = Some(TipAction::Launch("claude"));
                    done = true;
                }
                if ui.button(RichText::new(t("welcome.start")).size(12.0)).clicked() {
                    done = true;
                }
            });
        });
        self.preview_theme(hovered_theme);
        if let Some(l) = lang_pick {
            self.set_language(l);
        }
        if let Some(TipAction::Pet(p)) = action {
            let _ = self.toggle_pet(p);
        } else if let Some(a) = action {
            self.theme_preview = None;
            self.run_tip(a);
        }
        if done || resp.should_close() {
            self.welcomed = true;
            self.preview_theme(None);
            self.save_state(true);
        }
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
                SavedNode::Leaf {
                    cwd: proc.and_then(|p| p.cwd.clone()),
                    command: pane.and_then(|p| p.command.clone()),
                    agent,
                    session_id,
                    focused: *id == focused,
                    profile: pane.and_then(|p| p.profile.clone()),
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
        let prof = match profile.as_deref() {
            Some(name) => profiles::by_name(&self.cfg, name).cloned(),
            None => profiles::for_cwd(&self.cfg, cwd.as_deref()).cloned(),
        };
        let id = self.next_id;
        self.next_id += 1;
        // Servidores MCP compartidos: se agregan al comando del agente, y sus secretos van al entorno del panel.
        let inj = command.map(|c| crate::mcp::inject(c, &self.mcp, prof.as_ref().map(|p| p.name.as_str())));
        if let Some(i) = inj.as_ref().filter(|i| !i.missing_secrets.is_empty()) {
            self.toast(tf("secret.missing", &[("names", &i.missing_secrets.join(", "))]));
        }
        let command = inj.as_ref().map(|i| i.command.as_str()).or(command);
        let mut extra_env = inj.as_ref().map(|i| i.env.clone()).unwrap_or_default();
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

    fn cycle_pane(&mut self, delta: i32) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let ids = leaves(&tab.root);
        let i = ids.iter().position(|x| *x == tab.focused).unwrap_or(0) as i32;
        tab.focused = ids[(i + delta).rem_euclid(ids.len() as i32) as usize];
    }

    // ---------------------------------------------------------------- vista dividida

    /// Quita un panel de su pestaña sin cerrarlo. Si la pestaña queda vacía, se elimina.
    fn detach_pane(&mut self, id: PaneId) -> bool {
        let Some(ti) = self.tabs.iter().position(|t| leaves(&t.root).contains(&id)) else { return false };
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
                if self.active > ti || self.active >= self.tabs.len() {
                    self.active = self.active.saturating_sub(1);
                }
            }
        }
        true
    }

    /// Pone `node` al lado del contenido de la pestaña activa.
    fn attach_to_active(&mut self, node: Node, zone: Zone, focus: PaneId) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            self.tabs.push(Tab { root: node, focused: focus });
            self.active = self.tabs.len() - 1;
            return;
        };
        let old = std::mem::replace(&mut tab.root, Node::Leaf(0));
        let (dir, first) = match zone {
            Zone::Left => (Dir::Row, true),
            Zone::Right => (Dir::Row, false),
            Zone::Top => (Dir::Column, true),
            Zone::Bottom => (Dir::Column, false),
        };
        let (a, b) = if first { (node, old) } else { (old, node) };
        tab.root = Node::Split { dir, ratio: 0.5, a: Box::new(a), b: Box::new(b) };
        tab.focused = focus;
    }

    fn apply_arrange(&mut self, a: Arrange) {
        match a {
            Arrange::Attach(DragItem::Tab(i), zone) => {
                if i == self.active || i >= self.tabs.len() {
                    return;
                }
                let moved = self.tabs.remove(i);
                if i < self.active {
                    self.active -= 1;
                }
                self.attach_to_active(moved.root, zone, moved.focused);
                self.toast(t("toast.split_tabs"));
            }
            Arrange::Attach(DragItem::Pane(id), zone) => {
                // Si es el único panel de la pestaña activa no hay con qué dividir.
                let active_leaves = self.tabs.get(self.active).map(|t| leaves(&t.root)).unwrap_or_default();
                if active_leaves == vec![id] {
                    return;
                }
                if self.detach_pane(id) {
                    self.attach_to_active(Node::Leaf(id), zone, id);
                    self.toast(t("toast.split_session"));
                }
            }
            Arrange::Detach(id) => {
                let alone = self.tabs.iter().any(|t| leaves(&t.root) == vec![id]);
                if !alone && self.detach_pane(id) {
                    self.tabs.push(Tab { root: Node::Leaf(id), focused: id });
                    self.active = self.tabs.len() - 1;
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

    fn sync_targets(&self) {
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
        self.error = None;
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
        self.cfg = cfg;
        self.theme = Theme::from_config(&self.cfg);
        self.ui = Ui::from_config(&self.cfg);
        self.keymap = build_keymap(&self.cfg);
        if font_changed {
            install_fonts(&self.ctx, &self.cfg);
        }
        self.apply_visuals();
        self.rebuild_pets();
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

    fn drain_bridge(&mut self, window_focused: bool) {
        let Some(rx) = &self.bridge_rx else { return };
        let events: Vec<_> = rx.try_iter().collect();
        for ev in events {
            // Pedidos de `nictalope split|send|read-screen|notify|list` (ver api_view.rs).
            if ev.event == crate::api::EVENT {
                self.handle_api(ev);
                continue;
            }
            self.flight_event(&ev);
            let (pane, at) = (ev.pane, ev.at);
            self.handle_bridge(ev, window_focused);
            self.flight_sample(pane, at);
        }
        // Los pedidos que Claude ya dejó de esperar se quitan (Claude muestra su propio prompt).
        // Los de agy siguen hasta que agy avise otro estado.
        self.approvals.retain(|a| {
            (a.reply.is_none() || a.at.elapsed() < crate::bridge::PERMISSION_WAIT) && self.panes.contains_key(&a.pane)
        });
    }

    fn handle_bridge(&mut self, ev: crate::bridge::BridgeEvent, window_focused: bool) {
        self.plugins.on_event(&ev.event, &ev.payload);
        let pay = &ev.payload;
        if ev.event == "SessionStart" {
            self.images_session(ev.pane, pay["session_id"].as_str(), pay["source"].as_str());
        } else if ev.event == "UserPromptSubmit" {
            self.images_submitted(ev.pane);
        }
        let name = if self.panes.contains_key(&ev.pane) { self.display_name(ev.pane) } else { String::new() };
        let Some(p) = self.panes.get_mut(&ev.pane) else {
            if let Some(r) = ev.reply {
                let _ = r.send(String::new());
            }
            return;
        };
        let stopped = ev.event == "Stop";
        let stop_cwd = pay["cwd"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from);
        let h = p.hook.get_or_insert_with(Default::default);
        if let Some(tp) = pay["transcript_path"].as_str().filter(|s| !s.is_empty()) {
            h.transcript = Some(PathBuf::from(tp));
        }
        match ev.event.as_str() {
            "SessionStart" => {
                if let Some(sid) = pay["session_id"].as_str() {
                    p.session_id = Some(sid.to_string());
                }
                h.working = false;
                // La base de la revisión: el commit que había cuando arrancó (no cambia al retomar).
                if h.base.is_none()
                    && let Some(root) = pay["cwd"].as_str().and_then(|c| crate::review::repo_root(std::path::Path::new(c)))
                {
                    let sha = crate::review::head(&root);
                    h.base = Some((root, sha));
                }
            }
            "UserPromptSubmit" => {
                h.working = true;
                h.needs_permission = false;
            }
            "Stop" => {
                h.working = false;
                h.needs_permission = false;
                h.subagents.clear();
                h.last_message = pay["last_assistant_message"].as_str().map(str::to_string);
            }
            "Notification" => match pay["notification_type"].as_str() {
                Some("permission_prompt") => h.needs_permission = true,
                Some("idle_prompt") | Some("agent_completed") => h.working = false,
                _ => {}
            },
            "SubagentStart" => h.subagents.push(pay["agent_type"].as_str().unwrap_or("subagente").to_string()),
            "SubagentStop" => {
                let kind = pay["agent_type"].as_str().unwrap_or("");
                if let Some(i) =
                    h.subagents.iter().position(|a| a == kind).or(if h.subagents.is_empty() { None } else { Some(0) })
                {
                    h.subagents.remove(i);
                }
            }
            "TaskCreated" => {
                let id = pay["task_id"].as_str().unwrap_or("").to_string();
                let subject = pay["task_subject"].as_str().unwrap_or("").to_string();
                h.tasks.retain(|(t, _, _)| *t != id);
                h.tasks.push((id, subject, false));
            }
            "TaskCompleted" => {
                let id = pay["task_id"].as_str().unwrap_or("");
                if let Some(t) = h.tasks.iter_mut().find(|(t, _, _)| t == id) {
                    t.2 = true;
                }
            }
            "PreCompact" => h.compacting = true,
            "PostCompact" => h.compacting = false,
            "PostToolUse" => {
                let file =
                    pay["tool_input"]["file_path"].as_str().or(pay["tool_input"]["notebook_path"].as_str()).map(str::to_string);
                if let Some(f) = file {
                    if !h.files.contains(&f) {
                        h.files.push(f.clone());
                        if h.files.len() > 300 {
                            h.files.remove(0);
                        }
                    }
                    // Choque: otro agente ya editó ese mismo archivo en esta ejecución.
                    let me = ev.pane;
                    let other = self
                        .panes
                        .iter()
                        .find(|(id, o)| **id != me && o.hook.as_ref().is_some_and(|oh| oh.files.contains(&f)))
                        .map(|(id, _)| *id);
                    if let Some(o) = other {
                        let other_name = self.display_name(o);
                        let short =
                            std::path::Path::new(&f).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or(f.clone());
                        self.toast(tf("clash.toast", &[("a", &name), ("b", &other_name), ("file", &short)]));
                    }
                }
            }
            "PermissionRequest" => {
                h.needs_permission = true;
                let tool = pay["tool_name"].as_str().unwrap_or("?").to_string();
                let input = &pay["tool_input"];
                let summary = input["command"]
                    .as_str()
                    .or(input["file_path"].as_str())
                    .or(input["url"].as_str())
                    .or(input["pattern"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| input.to_string());
                // Rutas cortas: relativas a la carpeta del agente o con ~ (más fáciles de leer).
                let cwd = pay["cwd"].as_str().map(str::to_string);
                let summary = match &cwd {
                    Some(c) if summary.starts_with(&format!("{c}/")) => summary[c.len() + 1..].to_string(),
                    _ => short_path(std::path::Path::new(&summary)),
                };
                let approvals_on = self.cfg.integrations.claude.approvals;
                // Sin presupuesto, el pedido espera en la bandeja aunque la bandeja o el IDE lo soltarían.
                let held = self.budget_holds(ev.pane);
                match ev.reply {
                    Some(reply) if held || (approvals_on && !self.ide_takes_edit(ev.pane, &tool)) => {
                        if !window_focused {
                            let key = if held { "budget.held_notify" } else { "approvals.notify" };
                            let msg = tf(key, &[("agent", &name), ("tool", &tool)]);
                            platform::notify("nictalope", &msg);
                            if self.cfg.integrations.push.enabled {
                                platform::push(&self.cfg.integrations.push.url, "nictalope", &msg);
                            }
                        }
                        self.approvals.push(Approval {
                            pane: ev.pane,
                            tool,
                            summary: summary.chars().take(300).collect(),
                            suggestions: pay["permission_suggestions"].clone(),
                            reply: Some(reply),
                            at: Instant::now(),
                        });
                    }
                    Some(reply) => {
                        let _ = reply.send(String::new());
                    }
                    None => {}
                }
            }
            "StatusLine" => {
                let q = &mut h.quota;
                q.model = pay["model"]["display_name"].as_str().map(str::to_string);
                q.cost_usd = pay["cost"]["total_cost_usd"].as_f64();
                let cost = q.cost_usd;
                q.context_pct = pay["context_window"]["used_percentage"].as_f64();
                let window = |w: &str| -> Option<(f64, i64)> {
                    let r = &pay["rate_limits"][w];
                    Some((r["used_percentage"].as_f64()?, r["resets_at"].as_i64().unwrap_or(0)))
                };
                q.five_hour = window("five_hour");
                q.seven_day = window("seven_day");
                let (five, seven) = (q.five_hour, q.seven_day);
                self.warn_rate_limits(window_focused, five, seven);
                self.budget_observe(ev.pane, pay["session_id"].as_str(), cost, window_focused);
            }
            "AgentUsage" => {
                let sid = pay["session_id"].as_str();
                if h.usage.ensure_session(sid) {
                    h.quota = crate::pane::Quota::default();
                    if let Some(s) = sid {
                        p.session_id = Some(s.to_string());
                    }
                }
                let parse_tok = |v: &serde_json::Value| crate::metrics::Tokens {
                    input: v["input"].as_u64().unwrap_or(0),
                    cache_read: v["cache_read"].as_u64().unwrap_or(0),
                    cache_write: v["cache_write"].as_u64().unwrap_or(0),
                    cache_write_1h: 0,
                    output: v["output"].as_u64().unwrap_or(0),
                    messages: 1,
                };
                match pay["mode"].as_str() {
                    Some("delta") => {
                        let key = pay["key"].as_str().unwrap_or("");
                        if key.is_empty() || (h.usage.seen.len() < 4096 && h.usage.seen.insert(key.to_string())) {
                            h.usage.deltas.add(&parse_tok(&pay["tokens"]));
                        }
                    }
                    _ => {
                        if pay["tokens"].is_object() {
                            let snap = parse_tok(&pay["tokens"]);
                            if h.usage.seen.is_empty() && h.usage.base.total() == 0 {
                                h.usage.base = snap;
                            }
                            h.usage.snapshot = snap;
                        }
                    }
                }
                let q = &mut h.quota;
                if let Some(m) = pay["model"].as_str().filter(|m| !m.is_empty()) {
                    q.model = Some(m.to_string());
                }
                let eff = h.usage.effective();
                if let Some(tot) =
                    pay["total_tokens"].as_u64().map(|t| t.max(eff.total())).or_else(|| (eff.total() > 0).then_some(eff.total()))
                {
                    q.total_tokens = Some(q.total_tokens.unwrap_or(0).max(tot));
                }
                if let Some(ctx) = pay["context_tokens"].as_u64() {
                    q.context_tokens = Some(ctx);
                    if let Some(win) = pay["context_window"].as_u64().filter(|&w| w > 0) {
                        q.context_pct = Some(ctx as f64 / win as f64 * 100.0);
                    }
                }
                if let Some(c) = pay["cost_usd"].as_f64() {
                    q.cost_usd = Some(c);
                } else if eff.total() > 0
                    && let Some(price) = q.model.as_deref().and_then(|m| crate::metrics::price_for(m, &self.cfg.metrics.prices))
                {
                    q.cost_usd = Some(eff.cost(&price));
                }
                let window = |w: &str| -> Option<(f64, i64)> {
                    Some((pay[w]["used_percentage"].as_f64()?, pay[w]["resets_at"].as_i64().unwrap_or(0)))
                };
                if let Some(w) = window("five_hour") {
                    q.five_hour = Some(w);
                }
                if let Some(w) = window("seven_day") {
                    q.seven_day = Some(w);
                }
                let (cost, five, seven) = (q.cost_usd, q.five_hour, q.seven_day);
                self.warn_rate_limits(window_focused, five, seven);
                self.budget_observe(ev.pane, sid, cost, window_focused);
            }
            _ => {}
        }
        // Empezó un turno: punto de control del árbol de trabajo (en un hilo).
        if ev.event == "UserPromptSubmit" {
            self.checkpoint_turn(ev.pane, &ev.payload);
        }
        // Cola «cuando termines, haz X»: sale lo siguiente.
        if stopped {
            self.on_agent_stop(ev.pane);
            self.attempts_on_stop(ev.pane);
            self.verify_on_stop(ev.pane, stop_cwd);
        }
    }

    fn warn_rate_limits(&mut self, window_focused: bool, five: Option<(f64, i64)>, seven: Option<(f64, i64)>) {
        // Aviso una vez por ventana al pasar el 80 %.
        let now_s = crate::flight::now_ms() / 1000;
        self.quota_warned.retain(|&(_, r)| r == 0 || r >= now_s);
        for (key, label, value) in [("5h", "quota.window5", five), ("7d", "quota.window7", seven)] {
            if let Some((pct, reset)) = value
                && pct >= 80.0
                && !self.quota_warned.contains(&(key, reset))
            {
                self.quota_warned.push((key, reset));
                let msg = tf("quota.warn", &[("p", &format!("{pct:.0}")), ("w", t(label)), ("t", &until(reset))]);
                self.toast(msg.clone());
                if !window_focused {
                    platform::notify("nictalope", &msg);
                }
            }
        }
    }

    fn answer_approval(&mut self, index: usize, decision: &str) {
        if index >= self.approvals.len() {
            return;
        }
        // Retenido por el presupuesto: solo se puede denegar (ninguna regla ni atajo lo aprueba).
        if decision != "deny" && self.budget_holds(self.approvals[index].pane) {
            self.toast(t("budget.locked"));
            return;
        }
        let a = self.approvals.remove(index);
        let Some(reply) = a.reply else {
            self.answer_agy(a.pane, &a.summary, decision);
            return;
        };
        let json = match decision {
            "allow" => crate::bridge::allow(),
            "session" => crate::bridge::allow_for_session(&a.suggestions),
            _ => crate::bridge::deny(t("approvals.denied_msg")),
        };
        let _ = reply.send(json);
        if let Some(h) = self.panes.get_mut(&a.pane).and_then(|p| p.hook.as_mut()) {
            h.needs_permission = false;
        }
    }

    /// Tarjeta «Te necesitan»: los pedidos de permiso de los agentes, para responder sin buscar la pestaña.
    fn approvals_card(&mut self, ui: &mut egui::Ui) {
        if self.approvals.is_empty() {
            return;
        }
        let mut answer = None;
        let mut jump = None;
        let mut budget_act = None;
        self.kit().side_card(self.ui.working.gamma_multiply(0.7)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                ui_kit::bold(format!("⚠ {}", tf("approvals.title", &[("n", &self.approvals.len().to_string())])), 12.0)
                    .color(self.ui.working),
            );
            for (i, a) in self.approvals.iter().enumerate() {
                ui.add_space(6.0);
                let who = self.panes.get(&a.pane).map(|_| self.display_name(a.pane)).unwrap_or_default();
                if ui
                    .add(
                        egui::Label::new(RichText::new(truncate(&who, 34)).size(10.5).color(self.ui.muted)).sense(Sense::click()),
                    )
                    .clicked()
                {
                    jump = Some(a.pane);
                }
                ui.label(
                    RichText::new(format!("{} · {}", a.tool, truncate(&a.summary, 70)))
                        .monospace()
                        .size(11.0)
                        .color(self.ui.text),
                );
                // Panel sin presupuesto: el permiso queda retenido (ver budget_view.rs).
                let held = self.budget_holds(a.pane);
                if held {
                    self.budget_tray_tag(ui, a.pane);
                }
                ui.horizontal(|ui| {
                    if held {
                        if let Some(b) = self.budget_tray_buttons(ui, a.pane) {
                            budget_act = Some(b);
                        }
                    } else {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t("approvals.allow")).size(11.0))
                                    .fill(lift(self.ui.surface, 0.06)),
                            )
                            .clicked()
                        {
                            answer = Some((i, "allow"));
                        }
                        if ui.add(egui::Button::new(RichText::new(t("approvals.session")).size(11.0)).frame(false)).clicked() {
                            answer = Some((i, "session"));
                        }
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new(t("approvals.deny")).size(11.0).color(self.kit().danger))
                                .frame(false),
                        )
                        .clicked()
                    {
                        answer = Some((i, "deny"));
                    }
                });
            }
        });
        ui.add_space(8.0);
        if let Some(b) = budget_act {
            self.budget_apply(b);
        }
        if let Some((i, d)) = answer {
            self.answer_approval(i, d);
        }
        if let Some(id) = jump {
            self.focus_pane(id);
        }
    }

    /// Sesiones en segundo plano de Claude, con un clic para abrirlas en una pestaña.
    fn background_section(&mut self, ui: &mut egui::Ui) {
        let list = self.bg_sessions.lock().map(|l| l.clone()).unwrap_or_default();
        if list.is_empty() {
            return;
        }
        ui.label(RichText::new(t("bg.title")).size(11.0).color(self.ui.muted));
        let mut open = None;
        for s in &list {
            ui.horizontal(|ui| {
                let color = match s.state.as_str() {
                    "working" => self.ui.working,
                    "blocked" => self.kit().warn,
                    "done" => self.ui.done,
                    _ => self.ui.muted,
                };
                ui.label(RichText::new("●").size(10.0).color(color));
                ui.label(
                    RichText::new(truncate(if s.name.is_empty() { &s.id } else { &s.name }, 22)).size(11.5).color(self.ui.text),
                )
                .on_hover_text(format!("{} · {}", s.state, s.cwd));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new(t("bg.attach")).size(10.5)).frame(false)).clicked() {
                        open = Some(s.clone());
                    }
                });
            });
        }
        ui.add_space(8.0);
        if let Some(s) = open {
            let cwd = Some(PathBuf::from(&s.cwd)).filter(|p| p.is_dir());
            self.new_tab_in(cwd, Some(&format!("claude attach {}", s.id)), None);
        }
    }

    fn drain_events(&mut self) {
        let mut exited = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut clips: Vec<String> = Vec::new();
        while let Ok((id, ev)) = self.rx.try_recv() {
            let cell = self.cell;
            let Some(p) = self.panes.get_mut(&id) else { continue };
            match ev {
                TermEvent::Wakeup => p.on_output(),
                // El título lo pone cualquier programa: sin caracteres de control y con largo acotado.
                TermEvent::Title(t) => p.title = t.chars().filter(|c| !c.is_control()).take(200).collect(),
                TermEvent::ResetTitle => p.title.clear(),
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
        if self.cfg.terminal.close_on_exit {
            for id in exited {
                self.close_pane(id);
            }
        }
        while let Ok(snap) = self.mon_rx.try_recv() {
            self.procs = snap.panes;
            self.rss_kb = snap.rss_kb;
        }
    }

    fn update_status(&mut self, window_focused: bool) {
        let idle = Duration::from_millis(self.cfg.terminal.idle_after_ms);
        let visible = self.tabs.get(self.active).map(|t| leaves(&t.root)).unwrap_or_default();
        let focused = self.focused_id();
        let mut any_working = false;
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
                notify_done(agent.unwrap_or("agente"), &p.title);
                if self.cfg.integrations.push.enabled {
                    let msg = tf("notify.done", &[("agent", agent.unwrap_or("agente"))]);
                    platform::push(&self.cfg.integrations.push.url, "nictalope", &format!("{msg} · {}", clean_title(&p.title)));
                }
            }
            any_working |= p.status == Status::Working;
        }
        let terminals_shown = !self.ide_diff_visible()
            && self.review.is_none()
            && !self.comparing()
            && self.reader.is_none()
            && self.metrics.is_none()
            && self.flight.is_none()
            && !self.schedule_open();
        let pets_visible =
            !self.pets.is_empty() && if self.cfg.pet.place == "terminal" { terminals_shown } else { self.sidebar_visible };
        if pets_visible && self.cfg.ui.animations && window_focused {
            let now = self.ctx.input(|i| i.time);
            let mood = self.pet_mood(window_focused);
            let fx = self.pets.iter().any(|p| p.is_active_fx(now));
            let idle_for = self.last_user_input.elapsed();
            let sleep_after = Duration::from_secs(self.cfg.pet.sleep_after_secs);
            if matches!(mood, Mood::Working | Mood::Done) || fx || idle_for < Duration::from_secs(3) {
                let fps = self.cfg.pet.fps.clamp(1.0, 60.0);
                self.ctx.request_repaint_after(Duration::from_millis((1000.0 / fps) as u64));
            } else if mood != Mood::Sleeping && idle_for < sleep_after {
                self.ctx.request_repaint_after(sleep_after - idle_for);
            }
        }
        if any_working {
            // Con animaciones y sidebar visible, el punto de estado late (~20 fps); si no, cada 0,5 s.
            let ms = if self.cfg.ui.animations && window_focused && self.sidebar_visible { 50 } else { 500 };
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
            Action::PrevPrompt => self.jump_prompt(true),
            Action::NextPrompt => self.jump_prompt(false),
            Action::CopyLastOutput => self.copy_last_output(),
            Action::QuickTerminal => self.quick_toggle(),
            Action::Schedule => self.toggle_schedule(),
            Action::Awake => self.awake_cycle(),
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
        // Un cuadro o aviso puede seguir mostrando un panel que ya se cerró: nunca debe tumbar la app.
        let Some(p) = self.panes.get(&id) else { return tf("pane.closed", &[("n", &id.to_string())]) };
        let proc = self.procs.get(&id);
        let title = clean_title(&p.title);
        if proc.and_then(|x| x.agent).is_some() && !title.is_empty() {
            return title;
        }
        if let Some(fg) = proc.and_then(|x| x.foreground.clone())
            && !is_shell(&fg)
        {
            return fg;
        }
        if !title.is_empty() {
            return title;
        }
        proc.and_then(|x| x.cwd.as_ref()).map(|c| short_path(c)).unwrap_or_else(|| "shell".into())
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

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        self.git_sync();
        // En macOS el contenido va debajo de los botones de la ventana.
        ui.add_space(if IS_MAC { 30.0 } else { 6.0 });
        let mut launch: Option<(String, Option<String>)> = None;
        ui.horizontal(|ui| {
            ui.menu_button(RichText::new(t("side.new")).color(self.ui.text), |ui| {
                for l in &self.cfg.launchers {
                    if self.cfg.profiles.is_empty() {
                        if ui.button(&l.name).clicked() {
                            launch = Some((l.command.clone(), None));
                        }
                    } else {
                        // Con perfiles, cada lanzador pregunta con qué cuenta abrir.
                        ui.menu_button(&l.name, |ui| {
                            for p in &self.cfg.profiles {
                                let color = p.color.as_deref().map(hex).unwrap_or(self.ui.accent);
                                if ui.button(RichText::new(format!("● {}", p.name)).color(color)).clicked() {
                                    launch = Some((l.command.clone(), Some(p.name.clone())));
                                }
                            }
                        });
                    }
                }
            });
        });
        // Si el panel enfocado está en un repo con cauce, sus recorridos se abren en la raíz del repo.
        let cauce_here = self.focused_id().and_then(|id| self.procs.get(&id)).and_then(|p| p.cauce.clone());
        if let Some(c) = cauce_here {
            let mut flow = None;
            ui.horizontal(|ui| {
                ui.menu_button(RichText::new("◆  cauce").size(12.0).color(self.ui.muted), |ui| {
                    for (cmd, what) in [("/onboard", "cauce.onboard"), ("/flow", "cauce.flow"), ("/autobuild", "cauce.autobuild")]
                    {
                        if ui.button(format!("{cmd}  ·  {}", t(what))).clicked() {
                            flow = Some(cmd);
                            ui.close();
                        }
                    }
                });
            });
            if let Some(cmd) = flow {
                self.new_tab_in(Some(c.repo.clone()), Some(&format!("claude \"{cmd}\"")), None);
            }
        }
        if let Some((cmd, profile)) = launch {
            self.new_tab_with(Some(&cmd), profile);
        }
        ui.add_space(6.0);
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(t("side.search")).desired_width(f32::INFINITY));
        ui.add_space(6.0);

        // Entradas: todos los paneles de todas las pestañas.
        struct Entry {
            id: PaneId,
            group: String,
            name: String,
            sub: String,
            status: Status,
            agent: bool,
            age: Duration,
            profile: Option<(String, Color32)>,
            /// Carpeta del grupo (la del repo con cauce), para «Nueva sesión de Claude aquí».
            dir: Option<PathBuf>,
            /// Agente atascado: (texto corto, detalle).
            stuck: Option<(String, String)>,
        }
        let mut entries = Vec::new();
        for tab in &self.tabs {
            for id in leaves(&tab.root) {
                let Some(p) = self.panes.get(&id) else { continue };
                let proc = self.procs.get(&id);
                // Con cauce se agrupa por el repo de la instancia, no por la subcarpeta del panel.
                let group = proc
                    .and_then(|x| x.cauce.as_ref())
                    .and_then(|c| c.repo.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| {
                        proc.and_then(|x| x.cwd.as_ref())
                            .and_then(|c| c.file_name())
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "~".into())
                    });
                let dir = proc.and_then(|x| x.cauce.as_ref().map(|c| c.repo.clone()).or_else(|| x.cwd.clone()));
                let agent = proc.and_then(|x| x.agent);
                let sub = match (p.status, agent) {
                    (Status::Working, _) => t("status.working").to_string(),
                    (Status::Done, _) => t("status.done").to_string(),
                    (Status::Waiting, _) => t("status.waiting").to_string(),
                    (Status::Idle, _) => proc
                        .and_then(|x| x.foreground.clone())
                        .filter(|f| !is_shell(f))
                        .unwrap_or_else(|| t("status.idle").into()),
                };
                // Con cauce, la tarea que tiene tomada el runner de este agente.
                let task =
                    agent.and_then(|a| proc.and_then(|x| x.cauce.as_ref()).and_then(|c| c.task_for(a)).map(str::to_string));
                let sub = match &p.hook {
                    Some(h) if h.needs_permission => t("status.permission").to_string(),
                    Some(h) => {
                        let mut s = sub;
                        let done = h.tasks.iter().filter(|x| x.2).count();
                        if !h.tasks.is_empty() {
                            s = format!(
                                "{s} · {}",
                                tf("status.tasks", &[("done", &done.to_string()), ("all", &h.tasks.len().to_string())])
                            );
                        }
                        if !h.subagents.is_empty() {
                            s = format!("{s} · {}", tf("status.subagents", &[("n", &h.subagents.len().to_string())]));
                        }
                        if h.compacting {
                            s = format!("{s} · {}", t("status.compacting"));
                        }
                        s
                    }
                    None => sub,
                };
                let sub = match self.queued(id) {
                    0 => sub,
                    n => format!("{sub} · {}", tf("queue.count", &[("n", &n.to_string())])),
                };
                let sub = match self.verify_badge(id) {
                    Some(b) => format!("{sub} · {b}"),
                    None => sub,
                };
                let sub = if self.ide_pending(id) { t("ide.pending_sub").to_string() } else { sub };
                let sub = match (agent, &task) {
                    (Some(a), Some(t)) => format!("{a} · {sub} · {t}"),
                    (Some(a), None) => format!("{a} · {sub}"),
                    (None, _) => sub,
                };
                let profile = p.profile.as_ref().map(|name| {
                    let color =
                        profiles::by_name(&self.cfg, name).and_then(|x| x.color.as_deref()).map(hex).unwrap_or(self.ui.muted);
                    (name.clone(), color)
                });
                entries.push(Entry {
                    dir,
                    stuck: self.stuck_card(id),
                    profile,
                    id,
                    group,
                    name: self.display_name(id),
                    sub,
                    status: p.status,
                    agent: agent.is_some(),
                    age: p.created.elapsed(),
                });
            }
        }
        let working = entries.iter().filter(|e| e.status == Status::Working).count();
        let waiting = entries.iter().filter(|e| matches!(e.status, Status::Waiting | Status::Done)).count();
        let filters = |ui: &mut egui::Ui| {
            for (f, label) in [
                (Filter::All, tf("filter.all", &[("n", &entries.len().to_string())])),
                (Filter::Waiting, tf("filter.waiting", &[("n", &waiting.to_string())])),
                (Filter::Working, tf("filter.working", &[("n", &working.to_string())])),
            ] {
                if ui.selectable_label(self.filter == f, RichText::new(label).size(11.5)).clicked() {
                    self.filter = f;
                }
            }
        };
        // Con el sidebar compacto, los filtros pasan a dos renglones en vez de ensancharlo.
        if self.sidebar_place.width <= crate::distribution::NARROW_MAX {
            ui.horizontal_wrapped(filters);
        } else {
            ui.horizontal(filters);
        }
        ui.add_space(8.0);

        self.approvals_card(ui);
        self.verify_card(ui);
        self.ide_card(ui);
        self.background_section(ui);
        self.layout_card(ui);
        self.attempts_card(ui);
        self.picked_bar(ui);

        let q = self.search.to_lowercase();
        entries.retain(|e| {
            let pass = match self.filter {
                Filter::All => true,
                Filter::Waiting => matches!(e.status, Status::Waiting | Status::Done),
                Filter::Working => e.status == Status::Working,
            };
            pass && (q.is_empty() || e.name.to_lowercase().contains(&q) || e.group.to_lowercase().contains(&q))
        });
        // Agrupar por proyecto manteniendo el orden de aparición.
        let mut groups: Vec<(String, Vec<Entry>)> = Vec::new();
        for e in entries {
            match groups.iter_mut().find(|(g, _)| *g == e.group) {
                Some((_, v)) => v.push(e),
                None => groups.push((e.group.clone(), vec![e])),
            }
        }

        let focused = self.focused_id();
        let mut clicked = None;
        let mut side_action: Option<Arrange> = None;
        let mut review_pane = None;
        let mut reader_pane = None;
        let mut flight_pane = None;
        let mut checkpoints_pane = None;
        let mut cauce_req: Option<(PathBuf, crate::cauce::Op, String, String)> = None;
        let mut orch_act = None;
        let mut extra = None;
        let mut compact = None;
        let mut new_here = None;
        let mut stuck_act = None;
        let mut budget_act = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(ui.available_height() - self.sidebar_reserved(ui.available_width()))
            .show(ui, |ui| {
                for (group, items) in &groups {
                    let cauce = items.iter().find_map(|e| self.procs.get(&e.id).and_then(|p| p.cauce.clone()));
                    ui.horizontal(|ui| {
                        let label =
                            ui.add(egui::Label::new(RichText::new(group).size(11.0).color(self.ui.muted)).sense(Sense::click()));
                        if let Some(c) = &cauce {
                            let mut parts = Vec::new();
                            if c.human_pending > 0 {
                                parts.push(tf("cauce.decide", &[("n", &c.human_pending.to_string())]));
                            }
                            if c.inbox > 0 {
                                parts.push(tf("cauce.inbox", &[("n", &c.inbox.to_string())]));
                            }
                            if c.recurring_due > 0 {
                                parts.push(tf("cauce.due", &[("n", &c.recurring_due.to_string())]));
                            }
                            if !c.queued.is_empty() {
                                parts.push(tf("cauce.queued", &[("n", &c.queued.len().to_string())]));
                            }
                            let color = if c.error.is_some() { self.ui.muted } else { self.ui.accent };
                            // Clic: lo tomado y lo que está en cola, con acciones que se confirman antes.
                            let agent = items
                                .iter()
                                .find(|e| Some(e.id) == focused)
                                .or(items.first())
                                .and_then(|e| self.procs.get(&e.id))
                                .and_then(|p| p.agent);
                            let runner = crate::cauce::runner_for(agent);
                            let r = ui
                                .menu_button(RichText::new("◆ cauce").size(10.5).color(color), |ui| {
                                    ui.set_min_width(240.0);
                                    if !c.claims.is_empty() {
                                        ui.label(RichText::new(t("cauce.claims")).size(10.5).color(self.ui.muted));
                                    }
                                    for (who, task) in &c.claims {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(format!("{task} · {who}")).size(11.5));
                                            if ui.small_button(t("cauce.worktree")).clicked() {
                                                cauce_req =
                                                    Some((c.root.clone(), crate::cauce::Op::Worktree, task.clone(), who.clone()));
                                                ui.close();
                                            }
                                            if ui.small_button(t("cauce.release")).clicked() {
                                                cauce_req =
                                                    Some((c.root.clone(), crate::cauce::Op::Release, task.clone(), who.clone()));
                                                ui.close();
                                            }
                                            // Cerrar con evidencia, como el runner que la tomó (igual que soltar).
                                            if ui.small_button(t("cauce.close")).clicked() {
                                                cauce_req =
                                                    Some((c.root.clone(), crate::cauce::Op::Done, task.clone(), who.clone()));
                                                ui.close();
                                            }
                                        });
                                    }
                                    ui.label(
                                        RichText::new(tf("cauce.queue", &[("runner", &runner)])).size(10.5).color(self.ui.muted),
                                    );
                                    if c.queued.is_empty() {
                                        ui.label(RichText::new(t("cauce.queue_empty")).size(11.0).color(self.ui.muted));
                                    }
                                    for task in c.queued.iter().take(12) {
                                        if ui.button(RichText::new(format!("＋ {task}")).size(11.5)).clicked() {
                                            cauce_req =
                                                Some((c.root.clone(), crate::cauce::Op::Claim, task.clone(), runner.clone()));
                                            ui.close();
                                        }
                                    }
                                })
                                .response;
                            if !parts.is_empty() {
                                ui.label(RichText::new(parts.join(" · ")).size(10.5).color(self.ui.working));
                            }
                            let claims = c.claims.iter().map(|(r, t)| format!("{r}: {t}")).collect::<Vec<_>>().join("\n");
                            let detail = match &c.error {
                                Some(e) => format!("{}\n{e}", tf("cauce.at", &[("p", &short_path(&c.root))])),
                                None if claims.is_empty() => {
                                    format!("{}\n{}", tf("cauce.at", &[("p", &short_path(&c.root))]), t("cauce.none"))
                                }
                                None => {
                                    format!("{}\n{}\n{claims}", tf("cauce.at", &[("p", &short_path(&c.root))]), t("cauce.claims"))
                                }
                            };
                            r.on_hover_text(detail);
                        }
                        if let Some(d) = self.group_new_here(ui, &label, items.first().and_then(|e| e.dir.as_deref())) {
                            new_here = Some(d);
                        }
                    });
                    ui.add_space(ui_kit::SPACE_XS);
                    for e in items {
                        let selected = Some(e.id) == focused;
                        let ctx_warn = self.context_warn(e.id);
                        let git = self.git_of(e.id);
                        // Filas extra de la tarjeta: aviso de atascado, git y contexto.
                        let stuck_row = if e.stuck.is_some() { 16.0 } else { 0.0 };
                        let ctx_row = if ctx_warn.is_some() { sidebar_context_view::CONTEXT_ROW } else { 0.0 };
                        let budget_row = self.budget_row_h(e.id);
                        let h = 38.0 + stuck_row + if git.is_some() { 14.0 } else { 0.0 } + ctx_row + budget_row;
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click_and_drag());
                        let role = Some(Role::Button);
                        a11y_view::name_node(ui.ctx(), resp.id, role, || format!("{}, {}", e.name, e.sub), Some(selected));
                        resp.dnd_set_drag_payload(DragItem::Pane(e.id));
                        let eid = e.id;
                        resp.context_menu(|ui| {
                            self.stuck_menu(ui, eid, &mut stuck_act);
                            ui.label(RichText::new(t("menu.split_view")).size(11.0).color(self.ui.muted));
                            for (label, z) in [("a la derecha", Zone::Right), ("abajo", Zone::Bottom)] {
                                if ui.button(label).clicked() {
                                    side_action = Some(Arrange::Attach(DragItem::Pane(eid), z));
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button(t("menu.to_new_tab")).clicked() {
                                side_action = Some(Arrange::Detach(eid));
                                ui.close();
                            }
                            if ui.button(t("menu.review")).clicked() {
                                review_pane = Some(eid);
                                ui.close();
                            }
                            if ui.button(t("menu.reader")).clicked() {
                                reader_pane = Some(eid);
                                ui.close();
                            }
                            if ui.button(t("menu.flight")).clicked() {
                                flight_pane = Some(eid);
                                ui.close();
                            }
                            if ui.button(t("menu.checkpoints")).clicked() {
                                checkpoints_pane = Some(eid);
                                ui.close();
                            }
                            if let Some(a) = self.orch_menu(ui, eid) {
                                orch_act = Some(a);
                            }
                            self.pane_menu_extras(ui, eid, &mut extra);
                            if let Some(b) = self.budget_menu(ui, eid) {
                                budget_act = Some(b);
                            }
                            if self.context_menu_compact(ui, eid) {
                                compact = Some(eid);
                            }
                        });
                        let hover = ui.ctx().animate_bool(Id::unique(("entry-hover", e.id)), resp.hovered() || selected);
                        let painter = ui.painter();
                        if hover > 0.0 {
                            painter.rect_filled(
                                rect,
                                CornerRadius::same(self.cfg.ui.corner_radius),
                                self.ui.surface.gamma_multiply(hover),
                            );
                        }
                        if selected {
                            let bar = Rect::from_min_size(rect.left_top() + vec2(0.0, 8.0), vec2(2.0, h - 16.0));
                            painter.rect_filled(bar, CornerRadius::same(1), self.ui.accent);
                        }
                        let dot = rect.left_top() + vec2(12.0, 13.0);
                        let color = self.status_color(e.status);
                        let pulse = self.pulse(e.status);
                        if e.agent {
                            let glyph_color =
                                if e.status == Status::Working { self.ui.accent.gamma_multiply(pulse) } else { self.ui.accent };
                            painter.text(
                                dot,
                                egui::Align2::CENTER_CENTER,
                                "✻",
                                FontId::proportional(13.0 + 2.0 * (1.0 - pulse)),
                                glyph_color,
                            );
                        } else {
                            painter.circle_filled(dot, 3.5, color.gamma_multiply(pulse));
                        }
                        if e.status == Status::Done {
                            painter.circle_filled(rect.right_top() + vec2(-10.0, 26.0), 3.0, self.ui.done);
                        }
                        if self.is_recording(e.id) {
                            self.paint_rec_dot(painter, rect.left_top() + vec2(12.0, 28.0), 3.0);
                        }
                        if let Some((pname, pcolor)) = &e.profile {
                            let x = if e.status == Status::Done { -20.0 } else { -8.0 };
                            painter.text(
                                rect.right_top() + vec2(x, 21.0),
                                egui::Align2::RIGHT_TOP,
                                pname,
                                FontId::proportional(9.5),
                                *pcolor,
                            );
                        }
                        // El nombre en negrita, recortado midiendo (deja lugar para la edad, a la derecha).
                        let name_font = ui_kit::bold_font(12.5);
                        let name = ui_kit::fit(ui.ctx(), &e.name, &name_font, rect.width() - 70.0);
                        painter.text(rect.left_top() + vec2(24.0, 6.0), egui::Align2::LEFT_TOP, name, name_font, self.ui.text);
                        // El subtítulo se corta antes de la etiqueta del perfil para no encimarse.
                        let reserve = if e.profile.is_some() { 78.0 } else { 16.0 };
                        let sub = truncate(&e.sub, ((rect.width() - 24.0 - reserve) / 5.6).max(8.0) as usize);
                        painter.text(
                            rect.left_top() + vec2(24.0, 22.0),
                            egui::Align2::LEFT_TOP,
                            sub,
                            FontId::proportional(10.5),
                            color,
                        );
                        if let Some((label, _)) = &e.stuck {
                            let label = truncate(label, ((rect.width() - 40.0) / 5.6).max(8.0) as usize);
                            painter.text(
                                rect.left_top() + vec2(24.0, 37.0),
                                egui::Align2::LEFT_TOP,
                                label,
                                FontId::proportional(10.5),
                                ui_kit::STUCK_AMBER,
                            );
                        }
                        painter.text(
                            rect.right_top() + vec2(-8.0, 6.0),
                            egui::Align2::RIGHT_TOP,
                            fmt_age(e.age),
                            FontId::proportional(10.5),
                            self.ui.muted,
                        );
                        if self.is_picked(e.id) {
                            self.paint_picked(painter, rect);
                        }
                        if let Some(g) = &git {
                            self.git_chips(ui, rect, 36.0 + stuck_row, e.id, g);
                        }
                        if let Some(pct) = ctx_warn
                            && self.paint_context_row(ui, rect, e.id, pct)
                        {
                            compact = Some(e.id);
                        }
                        if budget_row > 0.0
                            && let Some(b) = self.paint_budget_row(ui, rect, e.id, ctx_row)
                        {
                            budget_act = Some(b);
                        }
                        let resp = match &e.stuck {
                            Some((label, detail)) => resp.on_hover_text(format!("{label}\n{detail}")),
                            None => resp,
                        };
                        // ⌘ + clic (Ctrl + clic fuera de macOS) elige el panel para la difusión.
                        if resp.clicked() {
                            if ui.input(|i| i.modifiers.command) {
                                orch_act = Some(orchestrate_view::OrchAct::Toggle(e.id));
                            } else {
                                clicked = Some(e.id);
                            }
                        }
                    }
                    ui.add_space(10.0);
                }
            });
        if let Some(id) = clicked {
            self.focus_pane(id);
        }
        if let Some(a) = side_action {
            self.apply_arrange(a);
        }
        if let Some(id) = review_pane {
            self.open_review(id);
        }
        if let Some(id) = reader_pane {
            self.open_reader(id);
        }
        if let Some(id) = flight_pane {
            self.open_flight(id);
        }
        if let Some(id) = checkpoints_pane {
            self.open_checkpoints(id);
        }
        if let Some((root, op, task, runner)) = cauce_req {
            self.open_cauce(root, op, task, runner);
        }
        if let Some(a) = orch_act {
            self.apply_orch(a);
        }
        if let Some(e) = extra {
            self.apply_pane_extra(e);
        }
        if let Some(id) = compact {
            self.send_compact(id);
        }
        if let Some(dir) = new_here {
            self.new_claude_here(dir);
        }
        if let Some(a) = stuck_act {
            self.apply_stuck(a);
        }
        if let Some(b) = budget_act {
            self.budget_apply(b);
        }

        let mut open_settings = false;
        let window_focused = self.ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let mood = self.pet_mood(window_focused);
        let pets_here = !self.pets.is_empty() && self.cfg.pet.place != "terminal";
        let strip_h = self.pet_strip(ui.available_width()).height();
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("nictalope · {:.0} MB", self.rss_kb as f32 / 1024.0)).size(10.5).color(self.ui.muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Tema, mascota, diseño y transparencia viven en el panel de Ajustes.
                    let on = self.settings.is_some();
                    let label = RichText::new(format!("⚙ {}", t("footer.settings"))).size(10.5);
                    let r = ui.selectable_label(on, if on { label.color(self.ui.accent) } else { label.color(self.ui.muted) });
                    if r.on_hover_text(t("footer.settings_hint")).clicked() {
                        open_settings = true;
                    }
                });
            });
            if pets_here {
                let (strip, resp) = ui.allocate_exact_size(vec2(ui.available_width(), strip_h), Sense::click());
                let click = resp.clicked().then(|| resp.interact_pointer_pos()).flatten();
                let painter = ui.painter_at(strip.expand2(vec2(0.0, 40.0)));
                self.paint_pets(&painter, strip, mood, click);
            }
            if self.cfg.ui.tips && !self.tips_hidden {
                ui.add_space(6.0);
                self.tip_card(ui);
            }
            if self.update.is_some() {
                ui.add_space(6.0);
                self.update_card(ui);
            }
        });
        if open_settings {
            self.toggle_settings();
        }
    }

    /// Alto que ocupan abajo del sidebar el pie, las mascotas y la tarjeta de sugerencias.
    fn sidebar_reserved(&self, width: f32) -> f32 {
        let mut h = 30.0;
        if !self.pets.is_empty() && self.cfg.pet.place != "terminal" {
            h += self.pet_strip(width).height();
        }
        if self.cfg.ui.tips && !self.tips_hidden {
            h += 118.0;
        }
        if self.update.is_some() {
            h += 110.0;
        }
        h
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let bar = ui.max_rect();
        let bg = ui.interact(bar, Id::unique("tabbar-drag"), Sense::click_and_drag());
        if IS_MAC && bg.drag_started() {
            self.ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if bg.double_clicked() {
            let max = self.ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            self.ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        }
        let mut select = None;
        let mut close = None;
        let mut add = false;
        let mut arrange: Option<Arrange> = None;
        ui.horizontal_centered(|ui| {
            a11y_view::name_node(ui.ctx(), ui.unique_id(), Some(Role::TabList), || t("a11y.tabs").into(), None);
            if !self.sidebar_visible || self.sidebar_on_right() {
                ui.add_space(if IS_MAC { 72.0 } else { 0.0 });
            }
            for (i, tab) in self.tabs.iter().enumerate() {
                let name = truncate(&self.display_name(tab.focused), 26);
                let active = i == self.active;
                let status = self.panes.get(&tab.focused).map(|p| p.status).unwrap_or(Status::Idle);
                let frame = egui::Frame::new()
                    .fill(if active { self.ui.surface } else { Color32::TRANSPARENT })
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 4));
                let r = frame
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.0, self.status_color(status));
                            if leaves(&tab.root).iter().any(|id| self.is_recording(*id)) {
                                let (rec, r) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                                self.paint_rec_dot(ui.painter(), rec.center(), 3.5);
                                r.on_hover_text(t("rec.active"));
                            }
                            ui.label(RichText::new(&name).size(12.0).color(if active { self.ui.text } else { self.ui.muted }));
                            if ui
                                .add(egui::Button::new(RichText::new("×").size(12.0).color(self.ui.muted)).frame(false))
                                .accessible_name(tf("a11y.close_tab", &[("name", &name)]))
                                .clicked()
                            {
                                close = Some(tab.focused);
                            }
                        });
                    })
                    .response;
                let resp = ui.interact(r.rect, Id::unique(("tab", i)), Sense::click_and_drag());
                a11y_view::name_node(ui.ctx(), resp.id, Some(Role::Tab), || name.clone(), Some(active));
                if resp.clicked() {
                    select = Some(i);
                }
                // Arrastrar una pestaña al terminal la pone en vista dividida (como en el navegador).
                resp.dnd_set_drag_payload(DragItem::Tab(i));
                let many = leaves(&tab.root).len() > 1;
                let is_active = i == self.active;
                let focused_pane = tab.focused;
                resp.context_menu(|ui| {
                    if !is_active {
                        ui.label(RichText::new(t("menu.beside")).size(11.0).color(self.ui.muted));
                        for (label, z) in [
                            ("menu.right", Zone::Right),
                            ("menu.left", Zone::Left),
                            ("menu.down", Zone::Bottom),
                            ("menu.up", Zone::Top),
                        ] {
                            if ui.button(t(label)).clicked() {
                                arrange = Some(Arrange::Attach(DragItem::Tab(i), z));
                                ui.close();
                            }
                        }
                        ui.separator();
                    }
                    if many && ui.button(t("menu.pane_to_tab")).clicked() {
                        arrange = Some(Arrange::Detach(focused_pane));
                        ui.close();
                    }
                    if ui.button(t("menu.close_tab")).clicked() {
                        arrange = Some(Arrange::CloseTab(i));
                        ui.close();
                    }
                });
            }
            if ui
                .add(egui::Button::new(RichText::new("+").size(14.0).color(self.ui.muted)).frame(false))
                .accessible_name(t("a11y.new_tab"))
                .clicked()
            {
                add = true;
            }
        });
        if let Some(i) = select {
            self.active = i;
        }
        if let Some(id) = close {
            // Cierra la pestaña completa.
            if let Some(tab) = self.tabs.iter().find(|t| t.focused == id) {
                for pid in leaves(&tab.root) {
                    self.close_pane(pid);
                }
            }
        }
        if add {
            self.new_tab(None);
        }
        if let Some(a) = arrange {
            self.apply_arrange(a);
        }
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        let Some(id) = self.focused_id() else { return };
        let Some(p) = self.panes.get(&id) else { return };
        let proc = self.procs.get(&id);
        ui.horizontal_centered(|ui| {
            let kit = self.kit();
            let muted = kit.muted;
            let small = |t: String| RichText::new(t).size(ui_kit::TEXT_SMALL).color(muted);
            if let (Some(agent), Some(c)) = (proc.and_then(|x| x.agent), proc.and_then(|x| x.cauce.as_ref()))
                && let Some(task) = c.task_for(agent)
            {
                kit.chip(ui, &format!("◆ {task}"), kit.accent);
            }
            if !p.mcp_servers.is_empty() {
                ui.label(
                    RichText::new(tf("status.mcp", &[("n", &p.mcp_servers.len().to_string())])).size(11.0).color(self.ui.muted),
                )
                .on_hover_text(p.mcp_servers.join(", "));
            }
            if let Some(name) = &p.profile {
                let prof = profiles::by_name(&self.cfg, name);
                let color = prof.and_then(|x| x.color.as_deref()).map(hex).unwrap_or(self.ui.accent);
                let gh = prof.and_then(|x| x.github_user.as_deref()).map(|u| format!(" · gh {u}")).unwrap_or_default();
                kit.chip(ui, &format!("{name}{gh}"), color);
            }
            if let Some(cwd) = proc.and_then(|x| x.cwd.as_ref()) {
                ui.label(small(short_path(cwd)));
            }
            if let Some(fg) = proc.and_then(|x| x.foreground.clone()) {
                ui.label(small(format!("· {fg}")));
            }
            self.plugin_segments(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.awake_indicator(ui);
                ui.label(small(format!("{}×{}", p.cols, p.rows)));
                if let Some(q) = p.hook.as_ref().map(|h| &h.quota) {
                    let warn = kit.warn;
                    for (key, value) in [("quota.seven", q.seven_day), ("quota.five", q.five_hour)] {
                        if let Some((pct, reset)) = value {
                            let color = if pct >= 80.0 { warn } else { muted };
                            ui.label(
                                RichText::new(format!("{} ·", tf(key, &[("p", &format!("{pct:.0}"))]))).size(11.0).color(color),
                            )
                            .on_hover_text(tf("quota.resets", &[("t", &until(reset))]));
                        }
                    }
                    if let Some(c) = q.cost_usd {
                        ui.label(self.budget_cost_text(id, c));
                    }
                }
                let claude = proc.and_then(|x| x.claude.as_ref());
                let q = p.hook.as_ref().map(|h| &h.quota);
                let total_tokens = claude
                    .map(|c| c.total_tokens)
                    .filter(|&n| n > 0)
                    .or_else(|| q.and_then(|q| q.total_tokens).filter(|&n| n > 0));
                let context_tokens = claude.and_then(|c| c.context_tokens).or_else(|| q.and_then(|q| q.context_tokens));
                let model = claude.and_then(|c| c.model.as_deref()).or_else(|| q.and_then(|q| q.model.as_deref()));
                if let Some(n) = total_tokens {
                    ui.label(small(format!("Σ {} tokens ·", fmt_tokens(n))));
                }
                if let Some(t) = context_tokens {
                    ui.label(RichText::new(tf("status.context", &[("n", &fmt_tokens(t))])).size(11.0).color(self.ui.accent));
                }
                if let Some(m) = model {
                    ui.label(small(format!("{m} ·")));
                }
                if let Some(e) = &self.error {
                    kit.error(ui, e);
                }
            });
        });
    }

    fn terminals(&mut self, ui: &mut egui::Ui) {
        let area = ui.max_rect();
        self.last_area = area;
        let term_id = Id::unique(TERM_ID);
        let Some(tab) = self.tabs.get(self.active) else { return };
        let mut rects = Vec::new();
        let mut dividers: Vec<Divider> = Vec::new();
        tab.root.layout(area, &mut rects, &mut dividers, &mut Vec::new());
        let focused = tab.focused;
        let multi = rects.len() > 1;
        let has_focus = ui.memory(|m| m.has_focus(term_id));
        let font = FontId::monospace(self.font_size);
        let pad = self.cfg.window.padding;

        let mut focus_to = None;
        // Archivos arrastrados desde el sistema: su ruta se pega en el panel de abajo (o el enfocado).
        let (files_hovering, dropped) = ui.input(|i| {
            (
                !i.raw.hovered_files.is_empty(),
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect::<Vec<_>>(),
            )
        });
        let drop_target = if files_hovering || !dropped.is_empty() {
            let pos = ui.ctx().pointer_hover_pos();
            pos.and_then(|pos| rects.iter().find(|(_, r)| r.contains(pos)).map(|(id, _)| *id)).or(Some(focused))
        } else {
            None
        };
        if !dropped.is_empty()
            && let Some(id) = drop_target
            && let Some(p) = self.panes.get_mut(&id)
        {
            p.paste(&finder::quote_dropped(&dropped));
            focus_to = Some(id);
            self.images_dropped(id, &dropped);
        }
        let link_mod = ui.input(|i| if IS_MAC { i.modifiers.mac_cmd } else { i.modifiers.ctrl });
        let mut open_link: Option<(PaneId, Found)> = None;
        let mut search_rect = None;
        let mut menus = Vec::new();
        let mut reveal = false;
        let mut a11y_panes = Vec::new();
        self.images_drain();

        // Paneles.
        for (id, rect) in &rects {
            let inner = rect.shrink(pad);
            let strip_h = self.image_strip_height(*id);
            let inner = if strip_h > 0.0 {
                Rect::from_min_max(inner.min, egui::pos2(inner.max.x, (inner.max.y - strip_h).max(inner.min.y + self.cell.y)))
            } else {
                inner
            };
            let strip_top = (rect.max.y - strip_h).max(inner.bottom());
            a11y_panes.push((*id, *rect, inner));
            let resp = ui.interact(*rect, Id::unique(("pane", *id)), Sense::click_and_drag());
            let cols = (inner.width() / self.cell.x).floor() as usize;
            let flash = self.shell_flash_mark(*id, cols);
            let Some(p) = self.panes.get_mut(id) else { continue };
            let rows = (inner.height() / self.cell.y).floor() as usize;
            p.resize(cols, rows, self.cell);

            // Ratón: selección y scroll. Con ⌘ (Ctrl fuera de macOS) los links y rutas se abren.
            let pointer = ui.input(|i| i.pointer.interact_pos());
            let mut marks: Vec<Mark> = Vec::new();
            // Secretos a la vista: se dibujan tapados; ⌘ + clic sobre uno los muestra unos segundos.
            let hidden = self.guard.screen.hidden_cells_cached(*id, p.changes, &p.term.lock(), self.cfg.secrets.mask);
            let on_secret = resp.hovered()
                && link_mod
                && ui.ctx().pointer_hover_pos().is_some_and(|pos| {
                    let (col, row) = p.mouse_cell(inner, self.cell, pos);
                    hidden.iter().any(|h| h.line == row as i32 && h.cols.contains(&col))
                });
            let link = match (resp.hovered() && link_mod && !on_secret, ui.ctx().pointer_hover_pos()) {
                (true, Some(pos)) => {
                    let (point, _) = p.point_at(inner, self.cell, pos);
                    let term = p.term.lock();
                    hyperlink_at(&term, point).or_else(|| self.patterns.at(&term, point))
                }
                _ => None,
            };
            if let Some(f) = &link {
                marks.push(Mark { range: f.range.clone(), bg: None, fg: Some(self.ui.accent), underline: true });
            }
            marks.extend(flash);
            // El programa pidió el ratón (vim, htop, lazygit...): se le reportan clics, arrastre y
            // rueda. Con ⇧ se selecciona texto como siempre, igual que en las demás terminales.
            let mode = p.mode();
            let mods = ui.input(|i| i.modifiers);
            let mouse_mode = mode.intersects(TermMode::MOUSE_MODE) && !mods.shift && link.is_none() && !on_secret;
            if mouse_mode {
                for ev in ui.input(|i| i.events.clone()) {
                    match ev {
                        egui::Event::PointerButton { pos, button, pressed, .. }
                            if inner.contains(pos) || (!pressed && p.mouse_held.is_some()) =>
                        {
                            let code = match button {
                                egui::PointerButton::Primary => 0,
                                egui::PointerButton::Middle => 1,
                                egui::PointerButton::Secondary => 2,
                                _ => continue,
                            };
                            let at = p.mouse_cell(inner, self.cell, pos);
                            p.mouse_report(code, at, pressed, mods);
                            p.mouse_held = pressed.then_some(code);
                            if pressed {
                                focus_to = Some(*id);
                            }
                        }
                        egui::Event::PointerMoved(pos) if inner.contains(pos) => {
                            let at = p.mouse_cell(inner, self.cell, pos);
                            if p.mouse_last != Some(at) {
                                p.mouse_last = Some(at);
                                match p.mouse_held {
                                    Some(b) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => {
                                        p.mouse_report(b + 32, at, true, mods)
                                    }
                                    None if mode.contains(TermMode::MOUSE_MOTION) => p.mouse_report(3 + 32, at, true, mods),
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if resp.hovered()
                    && let Some(pos) = ui.ctx().pointer_hover_pos()
                {
                    let dy = ui.input(|i| i.smooth_scroll_delta.y);
                    let acc = self.scroll_acc.entry(*id).or_default();
                    *acc += dy;
                    let lines = (*acc / self.cell.y).trunc() as i32;
                    if lines != 0 {
                        *acc -= lines as f32 * self.cell.y;
                        let at = p.mouse_cell(inner, self.cell, pos);
                        let wheel = if lines > 0 { 64 } else { 65 };
                        for _ in 0..lines.unsigned_abs().min(10) {
                            p.mouse_report(wheel, at, true, mods);
                        }
                    }
                    ui.ctx().set_cursor_icon(CursorIcon::Default);
                }
            }
            if mouse_mode {
                // Ya lo manejó el programa.
            } else if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                if on_secret {
                    reveal = true;
                } else if let Some(f) = link.clone() {
                    open_link = Some((*id, f));
                } else if let Some(pos) = pointer
                    && (strip_h <= 0.0 || pos.y < strip_top)
                {
                    let now = Instant::now();
                    let clicks = match self.last_click {
                        Some((t, p0, n)) if now - t < Duration::from_millis(400) && p0.distance(pos) < 4.0 => (n % 3) + 1,
                        _ => 1,
                    };
                    self.last_click = Some((now, pos, clicks));
                    p.mouse_down(inner, self.cell, pos, clicks);
                }
                focus_to = Some(*id);
            }
            if !mouse_mode
                && resp.dragged()
                && let Some(pos) = pointer
            {
                p.mouse_drag(inner, self.cell, pos);
            }
            if ui.input(|i| i.pointer.primary_released()) {
                p.mouse_up();
            }
            // Clic derecho (si el programa no pidió el ratón): menú del panel, con la línea de abajo.
            if !mouse_mode {
                if resp.secondary_clicked()
                    && let Some(pos) = pointer
                {
                    self.shell_ui.menu_at = Some((*id, p.point_at(inner, self.cell, pos).0.line.0));
                }
                menus.push((*id, resp.clone()));
            }
            if resp.hovered() && !mouse_mode {
                let dy = ui.input(|i| i.smooth_scroll_delta.y);
                if dy != 0.0 {
                    let acc = self.scroll_acc.entry(*id).or_default();
                    *acc += dy;
                    let lines = (*acc / self.cell.y).trunc() as i32;
                    if lines != 0 {
                        *acc -= lines as f32 * self.cell.y;
                        p.scroll(lines);
                    }
                }
                let in_strip = strip_h > 0.0 && ui.ctx().pointer_hover_pos().is_some_and(|pos| pos.y >= strip_top);
                ui.ctx().set_cursor_icon(if in_strip {
                    CursorIcon::Default
                } else if link.is_some() || on_secret {
                    CursorIcon::PointingHand
                } else {
                    CursorIcon::Text
                });
            }

            // Coincidencias de la búsqueda: todas suaves y la actual con el acento.
            if self.term_search.open && self.search_pane == Some(*id) {
                search_rect = Some(*rect);
                let current = self.term_search.current.clone();
                for m in self.term_search.visible(&p.term.lock()) {
                    let is_current = current.as_ref().is_some_and(|c| c.start() == m.start());
                    let (bg, fg) = if is_current {
                        (self.ui.accent, Some(self.theme.bg))
                    } else {
                        (self.ui.accent.gamma_multiply(0.30), None)
                    };
                    marks.push(Mark { range: m, bg: Some(bg), fg, underline: false });
                }
            }
            let hints = self.hints.as_ref().filter(|(hid, _)| hid == id).map(|(_, h)| h);
            if let Some(h) = hints {
                for (label, f) in &h.items {
                    if label.starts_with(&h.typed) {
                        marks.push(Mark {
                            range: f.range.clone(),
                            bg: Some(self.ui.accent.gamma_multiply(0.18)),
                            fg: None,
                            underline: true,
                        });
                    }
                }
            }

            let is_focused = *id == focused && has_focus;
            let painter = ui.painter_at(*rect);
            if self.theme.fill.is_opaque() {
                painter.rect_filled(*rect, 0.0, self.theme.bg);
            }
            p.paint(
                &painter,
                inner,
                self.cell,
                &font,
                self.glyph_h,
                &self.theme,
                View { focused: is_focused, marks: &marks, hidden: &hidden },
            );
            if let Some(h) = hints {
                let offset = p.display_offset();
                // La etiqueta tapa las primeras celdas del texto (como en kitty o WezTerm): ocupa la
                // celda entera para que se lea igual que el resto de la terminal.
                for (label, f) in h.items.iter().filter(|(l, _)| l.starts_with(&h.typed)) {
                    let start = f.range.start();
                    let at = egui::pos2(
                        inner.left() + start.column.0 as f32 * self.cell.x,
                        inner.top() + (start.line.0 + offset) as f32 * self.cell.y,
                    );
                    let w = label.chars().count() as f32 * self.cell.x;
                    let r = Rect::from_min_size(at, vec2(w, self.cell.y)).expand2(vec2(2.0, 0.0)).intersect(inner);
                    painter.rect_filled(r, CornerRadius::same(3), self.ui.accent);
                    let rest = &label[h.typed.len()..];
                    let text = format!("{}{rest}", " ".repeat(h.typed.len()));
                    painter.text(r.center(), Align2::CENTER_CENTER, text, font.clone(), self.theme.bg);
                }
            }
            if files_hovering && drop_target == Some(*id) {
                painter.rect_filled(rect.shrink(4.0), CornerRadius::same(10), self.ui.accent.gamma_multiply(0.10));
                painter.rect_stroke(
                    rect.shrink(4.0),
                    CornerRadius::same(10),
                    Stroke::new(1.5, self.ui.accent),
                    egui::StrokeKind::Inside,
                );
                painter.text(rect.center(), Align2::CENTER_CENTER, t("drop.files"), FontId::proportional(15.0), self.ui.text);
            }
            let dim = ui.ctx().animate_bool(Id::unique(("pane-dim", *id)), multi && *id != focused);
            if dim > 0.0 {
                painter.rect_filled(*rect, 0.0, Color32::from_black_alpha((50.0 * dim) as u8));
            }
        }

        self.paint_pasted_images(ui, &a11y_panes);

        // Divisores arrastrables.
        let mut drag = None;
        for d in &dividers {
            ui.painter().rect_filled(d.line, 0.0, self.ui.surface);
            let r = ui.interact(d.handle, Id::unique(("div", d.path.clone())), Sense::drag());
            if r.hovered() || r.dragged() {
                ui.ctx().set_cursor_icon(match d.dir {
                    Dir::Row => CursorIcon::ResizeHorizontal,
                    Dir::Column => CursorIcon::ResizeVertical,
                });
            }
            if r.dragged()
                && let Some(pos) = ui.input(|i| i.pointer.interact_pos())
            {
                let ratio = match d.dir {
                    Dir::Row => (pos.x - d.area.left()) / d.area.width(),
                    Dir::Column => (pos.y - d.area.top()) / d.area.height(),
                };
                drag = Some((d.path.clone(), ratio.clamp(0.1, 0.9)));
            }
        }
        if let Some((path, ratio)) = drag
            && let Some(r) = self.tabs[self.active].root.ratio_at(&path)
        {
            *r = ratio;
        }

        if !self.pets.is_empty() && self.cfg.pet.place == "terminal" {
            let w = (area.width() * 0.5).min(460.0);
            let strip_h = self.pet_strip(w).height();
            let strip = Rect::from_min_max(
                egui::pos2(area.right() - w - 8.0, area.bottom() - strip_h),
                egui::pos2(area.right() - 8.0, area.bottom() - 4.0),
            );
            let resp = ui.interact(strip, Id::unique("pet-strip"), Sense::click());
            let click = resp.clicked().then(|| resp.interact_pointer_pos()).flatten();
            let focused_win = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
            let mood = self.pet_mood(focused_win);
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("pets")));
            self.paint_pets(&painter, strip, mood, click);
        }

        // Soltar una pestaña o sesión arrastrada: la mitad iluminada muestra dónde va a quedar.
        if let Some(item) = egui::DragAndDrop::payload::<DragItem>(ui.ctx())
            && let Some(pos) = ui.ctx().pointer_hover_pos().filter(|p| area.contains(*p))
        {
            let fx = (pos.x - area.left()) / area.width();
            let fy = (pos.y - area.top()) / area.height();
            let zone = [(fx, Zone::Left), (1.0 - fx, Zone::Right), (fy, Zone::Top), (1.0 - fy, Zone::Bottom)]
                .into_iter()
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, z)| z)
                .unwrap_or(Zone::Right);
            let half = match zone {
                Zone::Left => Rect::from_min_max(area.min, egui::pos2(area.center().x, area.bottom())),
                Zone::Right => Rect::from_min_max(egui::pos2(area.center().x, area.top()), area.max),
                Zone::Top => Rect::from_min_max(area.min, egui::pos2(area.right(), area.center().y)),
                Zone::Bottom => Rect::from_min_max(egui::pos2(area.left(), area.center().y), area.max),
            };
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop-zone")));
            let r = half.shrink(6.0);
            painter.rect_filled(r, CornerRadius::same(10), self.ui.accent.gamma_multiply(0.10));
            painter.rect_stroke(
                r,
                CornerRadius::same(10),
                Stroke::new(1.5, self.ui.accent.gamma_multiply(0.7)),
                egui::StrokeKind::Inside,
            );
            painter.text(r.center(), egui::Align2::CENTER_CENTER, t("drop.hint"), FontId::proportional(13.0), self.ui.text);
            if ui.input(|i| i.pointer.any_released()) {
                egui::DragAndDrop::clear_payload(ui.ctx());
                self.apply_arrange(Arrange::Attach(*item, zone));
                return;
            }
        }

        self.term_menus(menus, pad);
        if let Some((id, f)) = open_link {
            self.open_found(id, &f);
        }
        if let Some(rect) = search_rect {
            self.search_bar(ui, rect);
        } else if self.term_search.open && !self.search_pane.is_some_and(|id| rects.iter().any(|(r, _)| *r == id)) {
            // El panel de la búsqueda ya no está a la vista (otra pestaña, se cerró).
            self.term_search.close();
        }

        if reveal {
            self.reveal_secrets();
        }
        if let Some(id) = focus_to {
            self.tabs[self.active].focused = id;
            ui.memory_mut(|m| m.request_focus(term_id));
        }

        // El IME (acentos con tecla muerta, ñ, etc.) se posiciona en el cursor del panel activo.
        if let Some((_, rect)) = rects.iter().find(|(id, _)| *id == focused)
            && ui.memory(|m| m.has_focus(term_id))
        {
            let r = rect.shrink(pad);
            ui.ctx().output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    rect: r,
                    cursor_rect: Rect::from_min_size(r.min, self.cell),
                    purpose: egui::IMEPurpose::Terminal,
                    should_interrupt_composition: false,
                })
            });
        }
        let kb = ui.memory(|m| m.has_focus(term_id)).then_some(self.tabs[self.active].focused);
        self.a11y_panes(ui, &a11y_panes, kb);
    }

    /// NICTALOPE_DEMO_INPUT="shift+enter,ctrl+c,escape,a,click:3:1" a los NICTALOPE_DEMO_INPUT_MS:
    /// eventos de teclado y ratón como si vinieran del sistema (prueban todo el camino, no solo los bytes).
    fn dev_inject(&mut self, ui: &egui::Ui) {
        if !has_demo_env() {
            return;
        }
        let Some(started) = self.dev.started else { return };
        let ms = std::env::var("NICTALOPE_DEMO_INPUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(4000);
        if self.dev.injected || started.elapsed() < Duration::from_millis(ms) {
            return;
        }
        self.dev.injected = true;
        let Ok(spec) = std::env::var("NICTALOPE_DEMO_INPUT") else { return };
        let inner = self.last_area.shrink(self.cfg.window.padding);
        let mut events = Vec::new();
        for item in spec.split(',') {
            if let Some(rest) = item.strip_prefix("click:") {
                let mut it = rest.split(':').filter_map(|n| n.parse::<f32>().ok());
                let (Some(col), Some(row)) = (it.next(), it.next()) else { continue };
                let pos = inner.min + vec2((col + 0.5) * self.cell.x, (row + 0.5) * self.cell.y);
                events.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false] {
                    events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                continue;
            }
            // `hover:X:Y` y `at:X:Y`: mover el puntero (o hacer clic) en puntos de la ventana (p. ej. el sidebar).
            if let Some((kind, rest)) = item.split_once(':').filter(|(k, _)| matches!(*k, "hover" | "at")) {
                let mut it = rest.split(':').filter_map(|n| n.parse::<f32>().ok());
                let (Some(x), Some(y)) = (it.next(), it.next()) else { continue };
                let pos = egui::pos2(x, y);
                self.dev.raw.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false].into_iter().filter(|_| kind == "at") {
                    self.dev.raw.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
                continue;
            }
            let mut m = egui::Modifiers::default();
            let mut key = None;
            for part in item.split('+') {
                match part {
                    "shift" => m.shift = true,
                    "ctrl" => m.ctrl = true,
                    "alt" => m.alt = true,
                    "cmd" => {
                        m.command = true;
                        m.mac_cmd = IS_MAC;
                        m.ctrl |= !IS_MAC;
                    }
                    k => key = crate::keys::parse_key_name(k),
                }
            }
            if let Some(key) = key {
                events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: m });
                if item.len() == 1 {
                    events.push(egui::Event::Text(item.to_string()));
                }
            }
        }
        ui.ctx().input_mut(|i| i.events.extend(events));
        if !self.dev.raw.is_empty() {
            ui.ctx().request_repaint();
        }
    }

    fn dev_hooks(&mut self) {
        if !has_demo_env() {
            return;
        }
        let started = *self.dev.started.get_or_insert_with(Instant::now);
        let t = started.elapsed();
        self.dev_orchestrate(t);
        self.dev_attempts(t);
        self.dev_sidebar(t);
        self.dev_cauce();
        self.dev_stuck(t);
        self.dev_budget(t);
        self.dev_verify(t);
        let ms = |k: &str, d: u64| Duration::from_millis(std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d));
        // NICTALOPE_DEMO_APPROVE=allow|session|deny: responde el primer pedido de permiso pasado
        // NICTALOPE_DEMO_APPROVE_MS (para probar la bandeja sin hacer clic).
        if let Ok(decision) = std::env::var("NICTALOPE_DEMO_APPROVE")
            && !self.approvals.is_empty()
            && t > ms("NICTALOPE_DEMO_APPROVE_MS", 15000)
        {
            self.answer_approval(0, &decision);
        }
        self.ide_dev_hooks(t);
        self.secrets_dev_hooks(t);
        self.settings_dev_hooks(t);
        // NICTALOPE_DEMO_PALETTE="texto": abre la barra de búsqueda con esa consulta.
        if !self.dev.palette && t > Duration::from_millis(1200) {
            self.dev.palette = true;
            if let Ok(q) = std::env::var("NICTALOPE_DEMO_PALETTE") {
                self.palette.toggle();
                self.palette.query = q;
            }
        }
        // NICTALOPE_DEMO_ARRANGE=1: abre una segunda pestaña y la pone en vista dividida con la primera.
        if !self.dev.arranged && t > Duration::from_millis(800) && std::env::var_os("NICTALOPE_DEMO_ARRANGE").is_some() {
            self.dev.arranged = true;
            let second = std::env::var("NICTALOPE_DEMO_SECOND")
                .unwrap_or_else(|_| "echo 'pestaña 2: llegó arrastrada a la vista dividida'".into());
            let cwd = std::env::var_os("NICTALOPE_CWD").map(PathBuf::from);
            self.new_tab_in(cwd, Some(&second), None);
            self.active = 0;
            self.apply_arrange(Arrange::Attach(DragItem::Tab(1), Zone::Right));
            // El foco vuelve al primer panel (donde se teclea la demo).
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.focused = leaves(&tab.root)[0];
            }
        }
        // NICTALOPE_KEYS: teclas crudas antes del texto (\\e = Esc, \\r = Enter), p. ej. para aceptar un diálogo.
        if !self.dev.keys_sent && t > ms("NICTALOPE_KEYS_MS", 6000) {
            self.dev.keys_sent = true;
            if let Ok(k) = std::env::var("NICTALOPE_KEYS")
                && let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id))
            {
                p.write(k.replace("\\e", "\x1b").replace("\\r", "\r").into_bytes());
            }
        }
        if !self.dev.typed && t > ms("NICTALOPE_TYPE_DELAY_MS", 1500) {
            self.dev.typed = true;
            if let Ok(text) = std::env::var("NICTALOPE_TYPE")
                && let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id))
            {
                // Un Enter final se manda aparte: las TUIs toman un texto largo como pegado y el Enter
                // pegado sería un salto de línea, no «enviar».
                let (body, enter) = match text.strip_suffix("\\n") {
                    Some(b) => (b.to_string(), true),
                    None => (text.clone(), false),
                };
                p.write(body.replace("\\n", "\r").into_bytes());
                self.dev.enter_at = enter.then(|| Instant::now() + Duration::from_millis(900));
            }
        }
        if let Some(at) = self.dev.enter_at
            && Instant::now() >= at
        {
            self.dev.enter_at = None;
            if let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id)) {
                p.write(vec![b'\r']);
            }
        }
        // NICTALOPE_DEMO_ACTION="search:texto" o "hints": abre la búsqueda o la selección rápida
        // a los NICTALOPE_DEMO_ACTION_MS (para las capturas).
        if !self.dev.action && t > ms("NICTALOPE_DEMO_ACTION_MS", 3500) {
            self.dev.action = true;
            match std::env::var("NICTALOPE_DEMO_ACTION").ok().as_deref() {
                Some("hints") => self.run_action(Action::QuickSelect),
                // "click:línea:columna": lo mismo que ⌘ + clic en esa celda de la pantalla.
                Some(a) if a.starts_with("click:") => {
                    let mut it = a["click:".len()..].split(':').filter_map(|n| n.parse::<usize>().ok());
                    if let (Some(line), Some(col), Some(id)) = (it.next(), it.next(), self.focused_id())
                        && let Some(p) = self.panes.get(&id)
                    {
                        let term = p.term.lock();
                        let offset = term.grid().display_offset() as i32;
                        let point = alacritty_terminal::index::Point::new(
                            alacritty_terminal::index::Line(line as i32 - offset),
                            alacritty_terminal::index::Column(col),
                        );
                        let found = hyperlink_at(&term, point).or_else(|| self.patterns.at(&term, point));
                        drop(term);
                        eprintln!("demo click {line}:{col} -> {found:?}");
                        if let Some(f) = found.filter(|f| f.kind != Kind::Url) {
                            self.open_found(id, &f);
                        }
                    }
                }
                // "drop:ruta|ruta": lo mismo que soltar esos archivos sobre el panel enfocado.
                Some(a) if a.starts_with("drop:") => {
                    let paths: Vec<PathBuf> = a["drop:".len()..].split('|').map(PathBuf::from).collect();
                    if let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id)) {
                        p.paste(&finder::quote_dropped(&paths));
                    }
                    if let Some(id) = self.focused_id() {
                        self.images_dropped(id, &paths);
                    }
                }
                // "review" o "review:archivo:línea:texto|…": abre la revisión del panel enfocado con esos
                // comentarios; NICTALOPE_DEMO_REVIEW_DRAFT="índice:texto" deja uno a medio escribir.
                Some(a) if a.starts_with("review") => {
                    if let Some(id) = self.focused_id() {
                        self.open_review(id);
                    }
                    if let Some(r) = self.review.as_mut() {
                        for spec in a.strip_prefix("review:").unwrap_or("").split('|').filter(|s| !s.is_empty()) {
                            let mut it = spec.splitn(3, ':');
                            if let (Some(file), Some(Ok(line)), Some(text)) = (it.next(), it.next().map(str::parse), it.next()) {
                                let code = r
                                    .files
                                    .iter()
                                    .find(|f| f.path == file)
                                    .and_then(|f| f.lines.iter().find(|l| l.new == Some(line)))
                                    .map(|l| l.text.clone())
                                    .unwrap_or_default();
                                r.comments.push(crate::review::Comment {
                                    file: file.into(),
                                    line,
                                    removed: false,
                                    code,
                                    text: text.into(),
                                });
                            }
                        }
                        if let Some(i) = r.comments.first().and_then(|c| r.files.iter().position(|f| f.path == c.file)) {
                            r.selected = i;
                        }
                        if let Ok(d) = std::env::var("NICTALOPE_DEMO_REVIEW_DRAFT")
                            && let Some((i, text)) = d.split_once(':')
                            && let Ok(i) = i.parse()
                        {
                            r.draft = Some((r.selected, i, text.to_string()));
                        }
                    }
                }
                // "compose:texto": abre el compositor con ese texto (\\n = salto de línea).
                Some(a) if a.starts_with("compose") => {
                    self.toggle_composer();
                    if let Some(c) = self.composer.as_mut() {
                        c.text = a.strip_prefix("compose:").unwrap_or("").replace("\\n", "\n");
                        c.set_cursor = Some(c.text.chars().count());
                    }
                }
                Some("reader") => self.run_action(Action::Reader),
                Some("flight") => self.run_action(Action::Flight),
                Some("schedule") => self.run_action(Action::Schedule),
                Some("checkpoints") => self.run_action(Action::Checkpoints),
                // "menu:col:fila": abre el menú del clic derecho en esa celda del panel enfocado.
                Some(a) if a.starts_with("menu:") => self.demo_term_menu(&a["menu:".len()..]),
                // "cauce:claim|release|worktree|done:tarea:runner": abre la confirmación de esa acción de
                // cauce (done: el formulario de cierre).
                Some(a) if a.starts_with("cauce:") => {
                    let mut it = a["cauce:".len()..].splitn(3, ':');
                    let op = match it.next() {
                        Some("release") => crate::cauce::Op::Release,
                        Some("worktree") => crate::cauce::Op::Worktree,
                        Some("done") => crate::cauce::Op::Done,
                        _ => crate::cauce::Op::Claim,
                    };
                    let (task, runner) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("nictalope").to_string());
                    let cwd = self.focused_cwd().unwrap_or_default();
                    if let Some((root, _)) = crate::cauce::find_root(&cwd) {
                        self.open_cauce(root, op, task, runner);
                    }
                }
                // "record": empieza a grabar el panel enfocado; "share": la tarjeta de su sesión.
                Some("record") => self.run_action(Action::Record),
                Some("share") => self.run_action(Action::Share),
                // "metrics" o "metrics:project|model|agent|profile": abre el panel por esa dimensión.
                Some(a) if a.starts_with("metrics") => {
                    self.run_action(Action::Metrics);
                    if let Some(m) = self.metrics.as_mut() {
                        m.dim = match a.strip_prefix("metrics:") {
                            Some("project") => crate::metrics::Dim::Project,
                            Some("model") => crate::metrics::Dim::Model,
                            Some("agent") => crate::metrics::Dim::Agent,
                            Some("profile") => crate::metrics::Dim::Profile,
                            _ => crate::metrics::Dim::Day,
                        };
                    }
                }
                // "workflow:Nombre|param=valor|…": abre el flujo con esos valores (Enter lo escribe).
                Some(a) if a.starts_with("workflow:") => {
                    let mut parts = a["workflow:".len()..].split('|');
                    let name = parts.next().unwrap_or("").to_string();
                    let cwd = self.focused_cwd();
                    if let Some(w) = self.workflows.list(cwd.as_deref()).iter().find(|w| w.name == name).cloned() {
                        self.start_workflow(w);
                    }
                    if let Some(d) = self.workflows.run.as_mut() {
                        for kv in parts {
                            if let Some((k, v)) = kv.split_once('=')
                                && let Some(slot) = d.values.iter_mut().find(|(p, _)| p.name == k)
                            {
                                slot.1 = v.to_string();
                            }
                        }
                    }
                }
                Some(a) if a.starts_with("search:") => {
                    self.term_search.query = a["search:".len()..].to_string();
                    self.run_action(Action::Search);
                }
                _ => {}
            }
        }
        // NICTALOPE_DEMO_REVIEW_SEND_MS: manda los comentarios de la revisión abierta al agente.
        if !self.dev.review_sent
            && let Some(at) = std::env::var("NICTALOPE_DEMO_REVIEW_SEND_MS").ok().and_then(|v| v.parse::<u64>().ok())
            && t > Duration::from_millis(at)
            && let Some(mut r) = self.review.take()
        {
            self.dev.review_sent = true;
            self.send_review(&mut r);
        }
        if self.dev.shot.is_some() {
            if t > ms("NICTALOPE_SHOT_DELAY_MS", 4500) {
                let path = self.dev.shot.take().unwrap_or_default();
                let ctx = self.ctx.clone();
                self.ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = write_bmp(&path, &img);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                })));
            }
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// Aviso flotante que aparece y se desvanece (tema cambiado, sesiones retomadas...).
    fn paint_toast(&mut self, ui: &mut egui::Ui) {
        let Some((msg, at)) = &self.toast else { return };
        let t = at.elapsed().as_secs_f32();
        let total = 2.2;
        if t > total {
            self.toast = None;
            return;
        }
        let alpha = if !self.cfg.ui.animations { 1.0 } else { (t / 0.15).min(1.0).min((total - t) / 0.4) };
        let rise = if self.cfg.ui.animations { (1.0 - (t / 0.25).min(1.0)) * 10.0 } else { 0.0 };
        let screen = ui.ctx().content_rect();
        let font = FontId::proportional(12.5);
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("toast")));
        let galley = painter.layout_no_wrap(msg.clone(), font, self.ui.text.gamma_multiply(alpha));
        let size = galley.size() + vec2(28.0, 14.0);
        let pos = egui::pos2(screen.center().x - size.x / 2.0, screen.bottom() - 64.0 + rise);
        let r = Rect::from_min_size(pos, size);
        painter.rect_filled(r, CornerRadius::same(10), self.ui.surface.gamma_multiply(0.97 * alpha));
        painter.rect_stroke(
            r,
            CornerRadius::same(10),
            Stroke::new(1.0, self.ui.accent.gamma_multiply(0.6 * alpha)),
            egui::StrokeKind::Inside,
        );
        painter.galley(pos + vec2(14.0, 7.0), galley, self.ui.text);
        if !self.cfg.ui.animations {
            ui.ctx().request_repaint_after(Duration::from_secs_f32((total - t).max(0.02)));
        } else if (0.25..1.8).contains(&t) {
            ui.ctx().request_repaint_after(Duration::from_secs_f32(1.8 - t));
        } else {
            ui.ctx().request_repaint();
        }
    }

    /// Abre un link en el navegador o un `archivo:línea` en el editor.
    fn open_found(&mut self, id: PaneId, f: &Found) {
        match f.kind {
            Kind::Url => platform::open(&f.text),
            _ => {
                let cwd = self.procs.get(&id).and_then(|x| x.cwd.clone());
                let (path, line, col) = finder::split_location(&f.text, cwd.as_deref());
                if path.exists() {
                    platform::open_at(&path, line, col, self.cfg.terminal.editor.as_deref());
                } else {
                    self.toast(tf("link.missing", &[("p", &f.text)]));
                }
            }
        }
    }

    /// Barra flotante de búsqueda arriba a la derecha del panel.
    fn search_bar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(id) = self.search_pane else { return };
        let width = 360.0_f32.min(rect.width() - 16.0);
        let pos = egui::pos2(rect.right() - width - 8.0, rect.top() + 8.0);
        let (accent, muted, surface, text) = (self.ui.accent, self.ui.muted, self.ui.surface, self.ui.text);
        let mut close = false;
        let mut step: Option<bool> = None;
        let mut changed = false;
        let focus = std::mem::take(&mut self.term_search.focus);
        let count = match (self.term_search.query.is_empty(), self.term_search.total, self.term_search.index) {
            (true, _, _) => String::new(),
            (false, 0, _) => t("search.none").to_string(),
            (false, n, Some(i)) => format!("{i}/{n}"),
            (false, n, None) => n.to_string(),
        };
        egui::Area::new(Id::unique("search-bar")).fixed_pos(pos).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(surface)
                .stroke(Stroke::new(1.0, accent.gamma_multiply(0.5)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_width(width - 16.0);
                    ui.horizontal(|ui| {
                        let edit = egui::TextEdit::singleline(&mut self.term_search.query)
                            .id(Id::unique("search-input"))
                            .hint_text(t("search.hint"))
                            .frame(egui::Frame::NONE)
                            .text_color(text)
                            .desired_width(width - 150.0);
                        let resp = ui.add(edit);
                        if focus {
                            resp.request_focus();
                        }
                        changed = resp.changed();
                        let (enter, shift, esc) =
                            ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
                        if resp.lost_focus() && enter {
                            step = Some(!shift);
                            resp.request_focus();
                        }
                        if esc && (resp.has_focus() || resp.lost_focus()) {
                            close = true;
                        }
                        ui.label(RichText::new(count).size(11.0).color(muted)).on_hover_text(t("search.help"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let small = |s: &str| egui::Button::new(RichText::new(s).size(12.0).color(muted)).frame(false);
                            if self.kit().dismiss_button(ui, t("a11y.close")) {
                                close = true;
                            }
                            let newer = t("search.newer");
                            if ui.add(small("↓")).on_hover_text(newer).accessible_name(newer).clicked() {
                                step = Some(false);
                            }
                            let older = t("search.older");
                            if ui.add(small("↑")).on_hover_text(older).accessible_name(older).clicked() {
                                step = Some(true);
                            }
                        });
                    });
                });
        });
        if close {
            self.term_search.close();
            ui.memory_mut(|m| m.request_focus(Id::unique(TERM_ID)));
            return;
        }
        let Some(p) = self.panes.get(&id) else { return };
        if changed || step.is_some() {
            let term = p.term.lock();
            if changed {
                self.term_search.refresh(&term);
            } else if let Some(older) = step {
                self.term_search.step(&term, older);
            }
            drop(term);
            if let Some(m) = self.term_search.current.clone() {
                p.scroll_to(*m.start());
            }
        }
    }

    fn keyboard(&mut self, ui: &mut egui::Ui) {
        let term_id = Id::unique(TERM_ID);
        let events = ui.input(|i| i.events.clone());
        if !events.is_empty() {
            self.last_user_input = Instant::now();
        }

        // Atajos globales (funcionan aunque el foco esté en el buscador).
        let mut actions = Vec::new();
        for ev in &events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev
                && let Some(a) = self.match_action(*key, modifiers)
            {
                actions.push(a);
            }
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
        // Intentos: con su cuadro, la comparación o una confirmación abiertos, el teclado es suyo.
        if self.review.is_none() && self.attempts_own_keyboard(&events) {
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
        // Con la ventana escondida, minimizada o tapada eframe no corre `ui()`; los canales en segundo
        // plano ya piden `request_repaint()` al recibir salida o hooks, así que solo se fuerza un cuadro
        // por segundo cuando queda algún panel trabajando, envíos en cola o ganchos de prueba activos.
        let needs_periodic = self.panes.values().any(|p| p.status == Status::Working)
            || self.orch.outbox.next_wake().is_some()
            || self.unattended_has_pending()
            || has_demo_env();
        if needs_periodic
            && ctx.input(|i| i.viewport().visible() == Some(false))
            && self.hidden_tick.elapsed() >= Duration::from_secs(1)
        {
            self.hidden_tick = Instant::now();
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.cfg_rx.try_recv().is_ok() {
            while self.cfg_rx.try_recv().is_ok() {}
            self.reload_config();
        }
        self.window_fx(frame);
        self.drain_events();
        self.a11y_frame(ui.ctx());
        self.dev_inject(ui);
        let focused_now = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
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
        let window_focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
        self.update_status(window_focused);
        self.shell_marks_tick(window_focused);
        self.stuck_tick(window_focused);
        self.verify_tick(window_focused);
        self.flight_tick();
        self.unattended_tick();

        self.measure_cell();
        self.sync_targets();

        let ui_bg = self.ui.chrome;
        // El id lleva el lado y la época: así un ancho elegido en Distribución se ve (egui recuerda el anterior).
        let place = self.sidebar_place;
        let id = ("sidebar", place.side, place.epoch);
        let sidebar = if self.sidebar_on_right() { egui::Panel::right(id) } else { egui::Panel::left(id) };
        let sidebar = sidebar
            .resizable(true)
            .default_size(place.width)
            .size_range(crate::distribution::MIN_WIDTH..=crate::distribution::MAX_WIDTH)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(ui_bg).inner_margin(Margin::symmetric(10, 6)));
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
            .exact_size(24.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(ui_bg).inner_margin(Margin::symmetric(10, 2)))
            .show(ui, |ui| self.status_bar(ui));
        let term_bg = self.theme.fill;
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(term_bg)).show(ui, |ui| {
            if self.ide_diff_visible() {
                self.ide_diff_ui(ui)
            } else if self.review.is_some() {
                self.review_ui(ui)
            } else if self.comparing() {
                self.compare_ui(ui)
            } else if self.reader.is_some() {
                self.reader_ui(ui)
            } else if self.metrics.is_some() {
                self.metrics_ui(ui)
            } else if self.flight.is_some() {
                self.flight_ui(ui)
            } else if self.schedule_open() {
                self.schedule_ui(ui)
            } else {
                self.terminals(ui)
            }
        });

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
        self.layout_trust_ui(ui);
        self.share_ui(ui);
        self.stuck_ui(ui);
        self.workflow_modals(ui);
        self.cauce_done_ui(ui);
        self.checkpoints_ui(ui);
        self.dev_hooks();
        self.keyboard(ui);
        self.quick_frame(ui);
        self.paint_toast(ui);
        self.save_state(false);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_recordings();
        self.save_state(true);
        // Con el daemon, cerrar la ventana solo desconecta lo que va al estado guardado.
        self.daemon_on_exit();
        self.ide.shutdown();
        self.unattended_shutdown();
        self.verify_shutdown();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        crate::translucency::clear_color(self.ui.bg, &self.cfg.window)
    }
}

// -------------------------------------------------------------------- utilidades

/// Link OSC 8 (los que imprimen `ls --hyperlink`, gh, los agentes...) bajo un punto, con su tramo en la línea.
fn hyperlink_at<T>(term: &alacritty_terminal::Term<T>, point: alacritty_terminal::index::Point) -> Option<Found> {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Point};
    let grid = term.grid();
    // Los links con que se marcan los prompts (shell_marks.rs) y las imágenes (graphics.rs) no son links de verdad.
    let uri = grid[point]
        .hyperlink()
        .filter(|h| !crate::shell_marks::is_ours(h.uri()) && !crate::graphics::is_ours(h.uri()))?
        .uri()
        .to_string();
    let same = |c: usize| grid[Point::new(point.line, Column(c))].hyperlink().is_some_and(|h| h.uri() == uri);
    let mut start = point.column.0;
    while start > 0 && same(start - 1) {
        start -= 1;
    }
    let mut end = point.column.0;
    while end + 1 < term.columns() && same(end + 1) {
        end += 1;
    }
    let kind = if uri.starts_with("file://") { Kind::Path } else { Kind::Url };
    let text =
        uri.strip_prefix("file://").map(|rest| rest.find('/').map(|i| rest[i..].to_string()).unwrap_or_default()).unwrap_or(uri);
    Some(Found { range: Point::new(point.line, Column(start))..=Point::new(point.line, Column(end)), text, kind })
}

fn leaves(node: &Node) -> Vec<PaneId> {
    let mut v = Vec::new();
    node.leaves(&mut v);
    v
}

fn build_keymap(cfg: &Config) -> Vec<(Action, Combo)> {
    let mut merged: HashMap<String, String> =
        config::default_keys(platform::IS_MAC).into_iter().map(|(a, k)| (a.to_string(), k.to_string())).collect();
    for (a, k) in &cfg.keys {
        merged.insert(a.clone(), k.clone());
    }
    let mut out = Vec::new();
    for (name, combos) in merged {
        if let Some(action) = Action::from_name(&name) {
            for c in parse_list(&combos) {
                out.push((action, c));
            }
        }
    }
    out
}

fn install_fonts(ctx: &egui::Context, cfg: &Config) {
    let mut defs = FontDefinitions::default();
    let candidates =
        cfg.font.path.iter().filter(|p| !p.is_empty()).cloned().chain(platform::mono_fonts().iter().map(|s| s.to_string()));
    for path in candidates {
        let path = shellexpand(&path);
        if let Ok(bytes) = std::fs::read(&path) {
            // Ligaduras apagadas: la fuente va sin `liga`/`calt` (ver glyphs.rs).
            let bytes = if cfg.font.ligatures { bytes } else { crate::glyphs::without_ligatures(bytes) };
            defs.font_data.insert("term".into(), Arc::new(FontData::from_owned(bytes)));
            if let Some(mono) = defs.families.get_mut(&FontFamily::Monospace) {
                mono.insert(0, "term".into());
            }
            break;
        }
    }
    // Respaldo para símbolos que usan los agentes (⏺ ✻ ⎿ ◐ ...) y que SF Mono no trae.
    for (i, path) in platform::symbol_fonts().iter().enumerate() {
        let name = format!("symbols-{i}");
        if let Ok(bytes) = std::fs::read(path) {
            defs.font_data.insert(name.clone(), Arc::new(FontData::from_owned(bytes)));
            for fam in [FontFamily::Monospace, FontFamily::Proportional] {
                if let Some(list) = defs.families.get_mut(&fam) {
                    list.push(name.clone());
                }
            }
        }
    }
    crate::glyphs::install_emoji(&mut defs, cfg.font.color_emoji);
    // Negrita de verdad para los títulos (va después de los respaldos, para heredarlos).
    ui_kit::install_bold(&mut defs);
    ctx.set_fonts(defs);
}

fn shellexpand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
}

/// Aclara (o oscurece, si `k` < 0) un color de forma uniforme.
fn lift(c: Color32, k: f32) -> Color32 {
    let f = |v: u8| (v as f32 + 255.0 * k).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

fn luminance(c: Color32) -> f32 {
    (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
}

fn is_shell(name: &str) -> bool {
    matches!(name, "zsh" | "bash" | "fish" | "sh" | "login" | "nu")
}

/// Claude Code pone el tema de la conversación en el título, con un spinner delante.
fn clean_title(t: &str) -> String {
    t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()
}

fn short_path(p: &std::path::Path) -> String {
    let s = p.to_string_lossy();
    match dirs::home_dir() {
        Some(h) if s.starts_with(&*h.to_string_lossy()) => format!("~{}", &s[h.to_string_lossy().len()..]),
        _ => s.into_owned(),
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max.max(4) {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.max(4) - 1).collect();
        t.push('…');
        t
    }
}

fn fmt_age(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

pub fn fmt_tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}

fn notify_done(agent: &str, title: &str) {
    let msg = if title.is_empty() { tf("notify.done", &[("agent", agent)]) } else { format!("{agent}: {}", clean_title(title)) };
    platform::notify("nictalope", &msg);
}

/// BMP de 32 bits sin compresión (suficiente para capturas de depuración, sin dependencias).
pub fn write_bmp(path: &std::path::Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = img.size;
    let data_len = w * h * 4;
    let mut out = Vec::with_capacity(54 + data_len);
    let u32le = |v: u32| v.to_le_bytes();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&u32le((54 + data_len) as u32));
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&u32le(54));
    out.extend_from_slice(&u32le(40));
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes()); // de arriba hacia abajo
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for px in &img.pixels {
        out.extend_from_slice(&[px.b(), px.g(), px.r(), px.a()]);
    }
    std::fs::write(path, out)
}

/// ¿Se pasó alguna variable de automatización o captura al arrancar? Evita consultar `getenv` 20 veces por cuadro.
fn has_demo_env() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        std::env::vars_os().any(|(k, _)| {
            let s = k.to_string_lossy();
            s.starts_with("NICTALOPE_DEMO_")
                || s.starts_with("NICTALOPE_SHOT")
                || s == "NICTALOPE_SCREENSHOT"
                || s.starts_with("NICTALOPE_TYPE")
                || s.starts_with("NICTALOPE_KEYS")
                || s.starts_with("NICTALOPE_QUICK_DEMO")
        })
    })
}

/// Lista las sesiones en segundo plano de Claude (cada 15 s si hay alguna, o cada 60 s en reposo).
fn spawn_bg_watcher(out: Arc<std::sync::Mutex<Vec<BgSession>>>, ctx: egui::Context) {
    let _ = std::thread::Builder::new().name("nictalope-bg".into()).spawn(move || {
        let Some(claude) = platform::which("claude") else { return };
        loop {
            let list = std::process::Command::new(&claude)
                .args(["agents", "--json", "--all"])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
                .map(|v| {
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .filter(|s| s["kind"].as_str() == Some("background"))
                        .filter_map(|s| {
                            Some(BgSession {
                                id: s["id"].as_str()?.to_string(),
                                name: s["name"].as_str().unwrap_or("").to_string(),
                                state: s["state"].as_str().unwrap_or("").to_string(),
                                cwd: s["cwd"].as_str().unwrap_or("").to_string(),
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let empty = list.is_empty();
            if let Ok(mut l) = out.lock() {
                if *l.iter().map(|s| (&s.id, &s.state)).collect::<Vec<_>>()
                    != list.iter().map(|s| (&s.id, &s.state)).collect::<Vec<_>>()
                {
                    ctx.request_repaint();
                }
                *l = list;
            }
            std::thread::sleep(Duration::from_secs(if empty { 60 } else { 15 }));
        }
    });
}

/// "2 h 10 min" hasta un instante Unix.
fn until(epoch: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let s = (epoch - now).max(0);
    let (h, m) = (s / 3600, (s % 3600) / 60);
    if h >= 24 {
        format!("{} d {} h", h / 24, h % 24)
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}
