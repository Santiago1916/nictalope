//! La ventana: pestañas, splits, sidebar de agentes, barra de estado y entrada de teclado.

use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use egui::{
    Align, Color32, CornerRadius, CursorIcon, EventFilter, FontData, FontDefinitions, FontFamily, FontId, Id, ImeEvent, Key,
    Layout, Margin, Rect, RichText, Sense, Stroke, Vec2, ViewportCommand, vec2,
};

use crate::config::{self, Config, DEFAULT_KEYS, hex};
use crate::keys::{Action, Combo, key_to_bytes, parse_list};
use crate::layout::{Dir, Divider, Node, PaneId};
use crate::pane::{Pane, Status, Theme};
use crate::sessions::{self, PaneProc, Snapshot, Target, Targets};
use crate::state::{self, SavedNode, State};
use crate::themes;

pub struct Tab {
    pub root: Node,
    pub focused: PaneId,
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
    search: String,
    filter: Filter,
    scroll_acc: HashMap<PaneId, f32>,
    last_click: Option<(Instant, egui::Pos2, u32)>,
    /// Tema elegido en el selector (se guarda en state.json).
    theme_override: Option<String>,
    /// Área de terminales del último frame (para abrir paneles con el tamaño correcto).
    last_area: Rect,
    last_saved: Option<State>,
    last_save_at: Instant,
    toast: Option<(String, Instant)>,
    /// Estado guardado que se restaura en el primer frame (cuando ya hay fuentes y tamaño real).
    pending_restore: Option<Option<State>>,
    /// Pruebas sin permisos de captura: NICTALOPE_TYPE teclea texto al arrancar
    /// y NICTALOPE_SCREENSHOT=/ruta.bmp guarda una captura de la propia ventana.
    dev: DevHooks,
}

#[derive(Default)]
struct DevHooks {
    started: Option<Instant>,
    typed: bool,
    shot: Option<PathBuf>,
}

const TERM_ID: &str = "nictalope-term";

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let saved = state::load();
        let theme_override = saved.as_ref().and_then(|s| s.theme.clone());
        let (cfg, error) = match config::load(theme_override.as_deref()) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(e)),
        };
        let (watcher, cfg_rx) = config::watch(ctx.clone());
        let (targets, mon_rx) = sessions::spawn(ctx.clone());
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            theme: Theme::from_config(&cfg),
            ui: Ui::from_config(&cfg),
            keymap: build_keymap(&cfg),
            font_size: saved.as_ref().and_then(|s| s.font_size).unwrap_or(cfg.font.size),
            sidebar_visible: saved.as_ref().and_then(|s| s.sidebar_visible).unwrap_or(cfg.sidebar.visible),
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
            theme_override,
            last_area: Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 700.0)),
            last_saved: None,
            last_save_at: Instant::now(),
            toast: None,
            pending_restore: None,
            dev: DevHooks { shot: std::env::var_os("NICTALOPE_SCREENSHOT").map(PathBuf::from), ..Default::default() },
        };
        app.pending_restore = Some(saved.filter(|s| !s.tabs.is_empty()));
        install_fonts(&ctx, &app.cfg);
        app.apply_visuals();
        app
    }

    fn first_frame(&mut self) {
        let Some(saved) = self.pending_restore.take() else { return };
        if self.cfg.terminal.restore_sessions
            && let Some(s) = saved
        {
            self.restore(&s);
        }
        if self.tabs.is_empty() {
            self.new_tab(None);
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
            self.toast(format!("Retomadas {restored} conversaciones"));
        }
    }

    fn restore_node(&mut self, node: &SavedNode, focused: &mut Option<PaneId>, restored: &mut usize) -> Option<Node> {
        match node {
            SavedNode::Leaf { cwd, command, agent, session_id, focused: f } => {
                let cmd = state::resume_command(agent.as_deref(), session_id.as_deref(), command.as_deref());
                *restored += cmd.is_some() as usize;
                let cwd = cwd.clone().filter(|c| c.is_dir());
                let id = self.spawn_pane(cwd, cmd.as_deref(), self.grid_size(self.last_area))?;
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
            theme: self.theme_override.clone(),
            sidebar_visible: Some(self.sidebar_visible),
            font_size: Some(self.font_size),
            active: self.active,
            tabs: self.tabs.iter().map(|t| self.save_node(&t.root, t.focused)).collect(),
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

    fn spawn_pane(&mut self, cwd: Option<PathBuf>, command: Option<&str>, size: (usize, usize)) -> Option<PaneId> {
        let id = self.next_id;
        self.next_id += 1;
        match Pane::spawn(id, &self.cfg, cwd, command, size, self.tx.clone(), self.ctx.clone()) {
            Ok(p) => {
                self.panes.insert(id, p);
                Some(id)
            }
            Err(e) => {
                self.error = Some(format!("no se pudo abrir el shell: {e}"));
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
        let cwd = self.focused_cwd();
        let size = self.grid_size(self.last_area);
        if let Some(id) = self.spawn_pane(cwd, command, size) {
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
        if let Some(id) = self.spawn_pane(cwd, None, size) {
            let tab = &mut self.tabs[self.active];
            tab.root.split(target, id, dir);
            tab.focused = id;
        }
    }

    fn close_pane(&mut self, id: PaneId) {
        self.panes.remove(&id);
        self.procs.remove(&id);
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

    fn sync_targets(&self) {
        let list: Vec<Target> = self
            .panes
            .values()
            .map(|p| Target {
                pane: p.id,
                shell_pid: p.shell_pid,
                fg_pgid: p.foreground_pgid(),
                session_id: p.session_id.clone(),
            })
            .collect();
        if let Ok(mut t) = self.targets.lock() {
            *t = list;
        }
    }

    // ---------------------------------------------------------------- config

    fn reload_config(&mut self) {
        let cfg = match config::load(self.theme_override.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                // Un error al editar no tumba lo que ya funcionaba: se conserva la config anterior.
                self.error = Some(e);
                return;
            }
        };
        self.error = None;
        let font_changed = cfg.font.path != self.cfg.font.path;
        if (cfg.font.size - self.cfg.font.size).abs() > f32::EPSILON {
            self.font_size = cfg.font.size;
        }
        if cfg.sidebar.visible != self.cfg.sidebar.visible {
            self.sidebar_visible = cfg.sidebar.visible;
        }
        self.cfg = cfg;
        self.theme = Theme::from_config(&self.cfg);
        self.ui = Ui::from_config(&self.cfg);
        self.keymap = build_keymap(&self.cfg);
        if font_changed {
            install_fonts(&self.ctx, &self.cfg);
        }
        self.apply_visuals();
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
        v.selection.bg_fill = u.accent.gamma_multiply(0.45);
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
        while let Ok((id, ev)) = self.rx.try_recv() {
            let cell = self.cell;
            let Some(p) = self.panes.get_mut(&id) else { continue };
            match ev {
                TermEvent::Wakeup => p.on_output(),
                TermEvent::Title(t) => p.title = t,
                TermEvent::ResetTitle => p.title.clear(),
                TermEvent::Bell => p.bell = true,
                TermEvent::ClipboardStore(_, s) => self.ctx.copy_text(s),
                TermEvent::PtyWrite(s) => p.write_raw(s.into_bytes()),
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
            let active = p.last_activity.is_some_and(|t| t.elapsed() < idle);
            let seen = window_focused && (Some(*id) == focused || visible.contains(id));
            let prev = p.status;
            p.status = match (agent, active) {
                (_, true) => Status::Working,
                (Some(_), false) if !seen && matches!(prev, Status::Working | Status::Done) => Status::Done,
                (Some(_), false) => Status::Waiting,
                (None, false) => Status::Idle,
            };
            if prev == Status::Working && p.status == Status::Done && !window_focused {
                notify_done(agent.unwrap_or("agente"), &p.title);
            }
            any_working |= p.status == Status::Working;
        }
        if any_working {
            // Con animaciones, el punto de estado late (~20 fps); sin ellas basta con revisar cada 0,5 s.
            let ms = if self.cfg.ui.animations && window_focused { 50 } else { 500 };
            self.ctx.request_repaint_after(Duration::from_millis(ms));
        }
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::NewTab => self.new_tab(None),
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
                let _ = std::process::Command::new("open").arg("-t").arg(config::config_path()).spawn();
            }
            Action::NextTheme => {
                let current = self.cfg.theme.clone().unwrap_or_else(|| "nictalope".into());
                let i = themes::PRESETS.iter().position(|t| *t == current).map(|i| (i + 1) % themes::PRESETS.len()).unwrap_or(0);
                self.set_theme(themes::PRESETS[i]);
            }
            Action::GotoTab(i) => {
                if i < self.tabs.len() {
                    self.active = i;
                }
            }
        }
    }

    fn set_theme(&mut self, name: &str) {
        self.theme_override = Some(name.to_string());
        self.reload_config();
        self.toast(format!("Tema: {name}"));
        self.save_state(true);
    }

    fn match_action(&self, key: Key, m: &egui::Modifiers) -> Option<Action> {
        if m.mac_cmd && !m.ctrl && !m.alt && !m.shift {
            let n = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            if let Some(i) = n.iter().position(|k| *k == key) {
                return Some(Action::GotoTab(i));
            }
        }
        self.keymap.iter().find(|(_, c)| c.matches(key, m)).map(|(a, _)| *a)
    }

    // ---------------------------------------------------------------- vistas

    fn display_name(&self, id: PaneId) -> String {
        let p = &self.panes[&id];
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
        ui.add_space(30.0); // espacio para los botones de la ventana
        let mut launch: Option<String> = None;
        ui.horizontal(|ui| {
            ui.menu_button(RichText::new("＋  Nueva sesión").color(self.ui.text), |ui| {
                for l in &self.cfg.launchers {
                    if ui.button(&l.name).clicked() {
                        launch = Some(l.command.clone());
                    }
                }
            });
        });
        if let Some(cmd) = launch {
            self.new_tab(Some(&cmd));
        }
        ui.add_space(6.0);
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Buscar agentes").desired_width(f32::INFINITY));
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
        }
        let mut entries = Vec::new();
        for tab in &self.tabs {
            for id in leaves(&tab.root) {
                let Some(p) = self.panes.get(&id) else { continue };
                let proc = self.procs.get(&id);
                let group = proc
                    .and_then(|x| x.cwd.as_ref())
                    .and_then(|c| c.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "~".into());
                let agent = proc.and_then(|x| x.agent);
                let sub = match (p.status, agent) {
                    (Status::Working, _) => "Working".to_string(),
                    (Status::Done, _) => "Done".to_string(),
                    (Status::Waiting, _) => "Waiting".to_string(),
                    (Status::Idle, _) => {
                        proc.and_then(|x| x.foreground.clone()).filter(|f| !is_shell(f)).unwrap_or_else(|| "idle".into())
                    }
                };
                let sub = match agent {
                    Some(a) => format!("{a} · {sub}"),
                    None => sub,
                };
                entries.push(Entry {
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
        ui.horizontal(|ui| {
            for (f, label) in [
                (Filter::All, format!("Todos {}", entries.len())),
                (Filter::Waiting, format!("Waiting {waiting}")),
                (Filter::Working, format!("Working {working}")),
            ] {
                if ui.selectable_label(self.filter == f, RichText::new(label).size(11.5)).clicked() {
                    self.filter = f;
                }
            }
        });
        ui.add_space(8.0);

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
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - 28.0).show(ui, |ui| {
            for (group, items) in &groups {
                ui.label(RichText::new(group).size(11.0).color(self.ui.muted));
                ui.add_space(2.0);
                for e in items {
                    let selected = Some(e.id) == focused;
                    let h = 38.0;
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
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
                    let name = truncate(&e.name, ((rect.width() - 70.0) / 6.8) as usize);
                    painter.text(
                        rect.left_top() + vec2(24.0, 6.0),
                        egui::Align2::LEFT_TOP,
                        name,
                        FontId::proportional(12.5),
                        self.ui.text,
                    );
                    painter.text(
                        rect.left_top() + vec2(24.0, 22.0),
                        egui::Align2::LEFT_TOP,
                        &e.sub,
                        FontId::proportional(10.5),
                        color,
                    );
                    painter.text(
                        rect.right_top() + vec2(-8.0, 6.0),
                        egui::Align2::RIGHT_TOP,
                        fmt_age(e.age),
                        FontId::proportional(10.5),
                        self.ui.muted,
                    );
                    if resp.clicked() {
                        clicked = Some(e.id);
                    }
                }
                ui.add_space(10.0);
            }
        });
        if let Some(id) = clicked {
            self.focus_pane(id);
        }

        let mut pick = None;
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("nictalope · {:.0} MB", self.rss_kb as f32 / 1024.0)).size(10.5).color(self.ui.muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let current = self.cfg.theme.clone().unwrap_or_else(|| "nictalope".into());
                    ui.menu_button(RichText::new(format!("◐ {current}")).size(10.5).color(self.ui.muted), |ui| {
                        for t in themes::PRESETS {
                            if ui.selectable_label(*t == current, *t).clicked() {
                                pick = Some(t.to_string());
                            }
                        }
                    });
                });
            });
        });
        if let Some(t) = pick {
            self.set_theme(&t);
        }
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let bar = ui.max_rect();
        let bg = ui.interact(bar, Id::unique("tabbar-drag"), Sense::click_and_drag());
        if bg.drag_started() {
            self.ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if bg.double_clicked() {
            let max = self.ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            self.ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        }
        let mut select = None;
        let mut close = None;
        let mut add = false;
        ui.horizontal_centered(|ui| {
            if !self.sidebar_visible {
                ui.add_space(72.0);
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
                            ui.label(RichText::new(name).size(12.0).color(if active { self.ui.text } else { self.ui.muted }));
                            if ui
                                .add(egui::Button::new(RichText::new("×").size(12.0).color(self.ui.muted)).frame(false))
                                .clicked()
                            {
                                close = Some(tab.focused);
                            }
                        });
                    })
                    .response;
                if ui.interact(r.rect, Id::unique(("tab", i)), Sense::click()).clicked() {
                    select = Some(i);
                }
            }
            if ui.add(egui::Button::new(RichText::new("+").size(14.0).color(self.ui.muted)).frame(false)).clicked() {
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
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        let Some(id) = self.focused_id() else { return };
        let Some(p) = self.panes.get(&id) else { return };
        let proc = self.procs.get(&id);
        ui.horizontal_centered(|ui| {
            let muted = self.ui.muted;
            let small = |t: String| RichText::new(t).size(11.0).color(muted);
            if let Some(cwd) = proc.and_then(|x| x.cwd.as_ref()) {
                ui.label(small(short_path(cwd)));
            }
            if let Some(fg) = proc.and_then(|x| x.foreground.clone()) {
                ui.label(small(format!("· {fg}")));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(small(format!("{}×{}", p.cols, p.rows)));
                if let Some(c) = proc.and_then(|x| x.claude.as_ref()) {
                    if c.total_tokens > 0 {
                        ui.label(small(format!("Σ {} tokens ·", fmt_tokens(c.total_tokens))));
                    }
                    if let Some(t) = c.context_tokens {
                        ui.label(RichText::new(format!("contexto {} ·", fmt_tokens(t))).size(11.0).color(self.ui.accent));
                    }
                    if let Some(m) = &c.model {
                        ui.label(small(format!("{m} ·")));
                    }
                }
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).size(11.0).color(Color32::from_rgb(224, 108, 117)));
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

        // Paneles.
        let mut focus_to = None;
        for (id, rect) in &rects {
            let inner = rect.shrink(pad);
            let resp = ui.interact(*rect, Id::unique(("pane", *id)), Sense::click_and_drag());
            let Some(p) = self.panes.get_mut(id) else { continue };
            let cols = (inner.width() / self.cell.x).floor() as usize;
            let rows = (inner.height() / self.cell.y).floor() as usize;
            p.resize(cols, rows, self.cell);

            // Ratón: selección y scroll.
            let pointer = ui.input(|i| i.pointer.interact_pos());
            if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                if let Some(pos) = pointer {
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
            if resp.dragged()
                && let Some(pos) = pointer
            {
                p.mouse_drag(inner, self.cell, pos);
            }
            if ui.input(|i| i.pointer.primary_released()) {
                p.mouse_up();
            }
            if resp.hovered() {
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
                ui.ctx().set_cursor_icon(CursorIcon::Text);
            }

            let is_focused = *id == focused && has_focus;
            let painter = ui.painter_at(*rect);
            painter.rect_filled(*rect, 0.0, self.theme.bg);
            p.paint(&painter, inner, self.cell, &font, self.glyph_h, &self.theme, is_focused);
            let dim = ui.ctx().animate_bool(Id::unique(("pane-dim", *id)), multi && *id != focused);
            if dim > 0.0 {
                painter.rect_filled(*rect, 0.0, Color32::from_black_alpha((50.0 * dim) as u8));
            }
        }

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
    }

    fn dev_hooks(&mut self) {
        let started = *self.dev.started.get_or_insert_with(Instant::now);
        let t = started.elapsed();
        if !self.dev.typed && t > Duration::from_millis(1500) {
            self.dev.typed = true;
            if let Ok(text) = std::env::var("NICTALOPE_TYPE")
                && let Some(p) = self.focused_id().and_then(|id| self.panes.get_mut(&id))
            {
                p.write(text.replace("\\n", "\r").into_bytes());
            }
        }
        if self.dev.shot.is_some() {
            if t > Duration::from_millis(4500) {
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
        ui.ctx().request_repaint();
    }

    fn keyboard(&mut self, ui: &mut egui::Ui) {
        let term_id = Id::unique(TERM_ID);
        let events = ui.input(|i| i.events.clone());

        // Atajos globales (funcionan aunque el foco esté en el buscador).
        let mut actions = Vec::new();
        for ev in &events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev
                && let Some(a) = self.match_action(*key, modifiers)
            {
                actions.push(a);
            }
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

        if term_focused
            && actions.is_empty()
            && let Some(id) = self.focused_id()
        {
            let opt_alt = self.cfg.terminal.option_as_alt;
            let had_ime = events.iter().any(|e| matches!(e, egui::Event::Ime(ImeEvent::Commit(_))));
            let copy_text = self.panes.get(&id).and_then(|p| p.selection_text());
            if let Some(p) = self.panes.get_mut(&id) {
                let mode = p.mode();
                let mut suppress_text = false;
                for ev in events {
                    match ev {
                        egui::Event::Key { key, pressed: true, modifiers, .. } => {
                            if let Some(bytes) = key_to_bytes(key, &modifiers, mode, opt_alt) {
                                p.write(bytes);
                                if (modifiers.alt && opt_alt) || modifiers.ctrl {
                                    suppress_text = true;
                                }
                            }
                        }
                        egui::Event::Text(t) if !suppress_text && !had_ime => p.write(t.into_bytes()),
                        egui::Event::Ime(ImeEvent::Commit(t)) if !t.is_empty() => p.write(t.into_bytes()),
                        egui::Event::Paste(t) => p.paste(&t),
                        egui::Event::Copy | egui::Event::Cut => {
                            if let Some(s) = copy_text.clone() {
                                self.ctx.copy_text(s);
                            }
                        }
                        _ => {}
                    }
                }
                p.bell = false;
            }
        }
        for a in actions {
            self.run_action(a);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.cfg_rx.try_recv().is_ok() {
            while self.cfg_rx.try_recv().is_ok() {}
            self.reload_config();
        }
        self.drain_events();
        let window_focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
        self.update_status(window_focused);

        self.measure_cell();
        self.sync_targets();

        let ui_bg = self.ui.bg;
        let sidebar = egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(self.cfg.sidebar.width)
            .size_range(160.0..=480.0)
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
        let term_bg = self.theme.bg;
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(term_bg)).show(ui, |ui| self.terminals(ui));

        self.first_frame();
        self.dev_hooks();
        self.keyboard(ui);
        self.paint_toast(ui);
        self.save_state(false);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_state(true);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.ui.bg.to_normalized_gamma_f32()
    }
}

// -------------------------------------------------------------------- utilidades

fn leaves(node: &Node) -> Vec<PaneId> {
    let mut v = Vec::new();
    node.leaves(&mut v);
    v
}

fn build_keymap(cfg: &Config) -> Vec<(Action, Combo)> {
    let mut merged: HashMap<String, String> = DEFAULT_KEYS.iter().map(|(a, k)| (a.to_string(), k.to_string())).collect();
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
    let candidates = cfg
        .font
        .path
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .chain(["/System/Library/Fonts/SFNSMono.ttf".to_string(), "/System/Library/Fonts/Menlo.ttc".to_string()]);
    for path in candidates {
        let path = shellexpand(&path);
        if let Ok(bytes) = std::fs::read(&path) {
            defs.font_data.insert("term".into(), Arc::new(FontData::from_owned(bytes)));
            if let Some(mono) = defs.families.get_mut(&FontFamily::Monospace) {
                mono.insert(0, "term".into());
            }
            break;
        }
    }
    // Respaldo para símbolos que usan los agentes (⏺ ✻ ⎿ ◐ ...) y que SF Mono no trae.
    for (name, path) in [
        ("symbols", "/System/Library/Fonts/Apple Symbols.ttf"),
        ("unicode", "/System/Library/Fonts/Supplemental/Arial Unicode.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            defs.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            for fam in [FontFamily::Monospace, FontFamily::Proportional] {
                if let Some(list) = defs.families.get_mut(&fam) {
                    list.push(name.into());
                }
            }
        }
    }
    ctx.set_fonts(defs);
}

fn shellexpand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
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
    let msg = if title.is_empty() { format!("{agent} terminó") } else { format!("{agent}: {}", clean_title(title)) };
    let msg = msg.replace('"', "'");
    let script = format!("display notification \"{msg}\" with title \"nictalope\"");
    let _ = std::process::Command::new("osascript").arg("-e").arg(script).spawn();
}

/// BMP de 32 bits sin compresión (suficiente para capturas de depuración, sin dependencias).
fn write_bmp(path: &std::path::Path, img: &egui::ColorImage) -> std::io::Result<()> {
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
        out.extend_from_slice(&[px.b(), px.g(), px.r(), 255]);
    }
    std::fs::write(path, out)
}
