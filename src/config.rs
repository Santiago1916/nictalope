//! Configuración en TOML (~/.config/nictalope/config.toml), con recarga en caliente.

use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use egui::Color32;
use notify::{RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// Tema incluido: nictalope, grafito, tokyo-night, catppuccin-mocha, gruvbox-dark, dracula, nord, github-light.
    pub theme: Option<String>,
    pub font: FontConfig,
    pub ui: UiConfig,
    pub pet: PetConfig,
    pub updates: UpdatesConfig,
    pub security: SecurityConfig,
    pub integrations: IntegrationsConfig,
    pub colors: ColorConfig,
    pub window: WindowConfig,
    pub sidebar: SidebarConfig,
    pub terminal: TerminalConfig,
    /// Grabación de paneles en asciicast (carpeta y si se graba lo tecleado).
    pub recording: crate::record::RecordingConfig,
    /// Integración de shell (marcas de prompt OSC 133) y aviso de comandos largos.
    pub shell: crate::shell_integration::ShellConfig,
    /// acción -> combinación(es), separadas por coma. Ej: `split_right = "cmd+d"`.
    pub keys: HashMap<String, String>,
    /// Comandos que aparecen en "Nueva sesión" del sidebar.
    pub launchers: Vec<Launcher>,
    /// Perfiles de cuenta (Claude + GitHub + git). Ver profiles.rs.
    pub profiles: Vec<Profile>,
    /// Panel de métricas: carpetas de Claude que se leen y precios. Ver metrics.rs.
    pub metrics: crate::metrics::MetricsConfig,
    /// API para los agentes (`nictalope split|send|read-screen|notify|list`). Ver api.rs.
    pub api: crate::api::ApiConfig,
    /// Aviso de agente atascado (dando vueltas en el turno). Ver stuck.rs.
    pub stuck: crate::stuck::StuckConfig,
    /// Puntos de control por turno: el árbol de trabajo al empezar cada turno, para volver a él. Ver checkpoints.rs.
    pub checkpoints: crate::checkpoints::CheckpointsConfig,
    /// Secretos a la vista: taparlos en pantalla y avisar antes de copiarlos o mandarlos. Ver secrets_guard.rs.
    pub secrets: crate::secrets_guard::GuardConfig,
    /// Terminal rápida con atajo global (`[quick_terminal]`). Ver quick.rs.
    pub quick_terminal: crate::quick::QuickConfig,
    /// Distribución con que nacen las pestañas nuevas (`[layout] default`). Ver distribution.rs.
    pub layout: crate::distribution::LayoutConfig,
    /// Modo despierto: que el equipo no se duerma con agentes en automático. Ver awake.rs.
    pub awake: crate::awake::AwakeConfig,
    /// Activadores programados (`[[schedule]]`): un mensaje a un agente a una hora. Ver schedule.rs.
    pub schedule: Vec<crate::schedule::Entry>,
    /// Jornada y márgenes de la vista Horario (`[schedule_view]`).
    pub schedule_view: crate::schedule::ViewConfig,
    /// Avisos que piden los programas por OSC 9, 99 y 777 (`[notify]`). Ver osc_notify.rs.
    pub notify: crate::osc_notify::NotifyConfig,
    /// Freno de gasto por panel (`[budget]`): avisa y retiene la sesión de Claude que pasa su presupuesto. Ver budget.rs.
    pub budget: crate::budget::BudgetConfig,
    /// Verificar al terminar el turno (`[verify] enabled`): el comando lo declara cada repo. Ver verify.rs.
    pub verify: crate::verify::VerifyConfig,
    /// Commit, push y PR desde la revisión (`[review]`). Ver ship.rs.
    pub review: crate::ship::ReviewConfig,
    /// Tareas: un worktree con su rama y su agente (`[tasks]`). Ver tasks.rs.
    pub tasks: crate::tasks::TasksConfig,
    /// Disparadores (`[triggers]`): issues etiquetados, webhook local y CI en rojo. Ver triggers.rs.
    pub triggers: crate::triggers::TriggersConfig,
    /// Imágenes en la terminal (protocolo gráfico de kitty y sixel). Ver graphics.rs.
    pub images: crate::graphics::ImagesConfig,
    /// Daemon dueño de los PTY: los procesos sobreviven al cierre de la ventana. Ver daemon.rs.
    pub daemon: crate::daemon::DaemonConfig,
    /// Visor integrado por CDP para Playwright headless y servidores locales. Ver browser.rs.
    pub browser: crate::browser::BrowserConfig,
    /// Panel lateral de notas en Markdown (por proyecto y generales). Ver notes.rs.
    pub notes: crate::notes::NotesConfig,
    /// Terminal web remota local (LAN / Tailscale, sin nube) para usar desde el celular. Ver remote.rs.
    pub remote: crate::remote::RemoteConfig,
    /// Modo voz: dictado por micrófono y lectura en voz alta de respuestas de agentes. Ver voice.rs.
    pub voice: crate::voice::VoiceConfig,
    /// Panel lateral de métricas de sistema, RAM, espacio en disco y tiempos. Ver system_metrics.rs.
    pub system_metrics: crate::system_metrics::SystemMetricsConfig,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// Color de la etiqueta en el sidebar.
    pub color: Option<String>,
    /// Se usa cuando la carpeta no coincide con ningún perfil.
    pub default: bool,
    /// Carpeta de Claude Code de esta cuenta (CLAUDE_CONFIG_DIR). Cada carpeta es un login distinto.
    pub claude_config_dir: Option<String>,
    /// Cuenta de `gh` (ya logueada con `gh auth login`); su token va solo a los paneles de este perfil.
    pub github_user: Option<String>,
    pub git_name: Option<String>,
    pub git_email: Option<String>,
    /// Carpeta de Codex de esta cuenta (`CODEX_HOME`); cada carpeta es un login distinto.
    pub codex_home: Option<String>,
    /// Carpetas donde este perfil se elige solo.
    pub paths: Vec<String>,
    /// Variables de entorno extra.
    pub env: HashMap<String, String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FontConfig {
    /// Ruta a un .ttf/.otf/.ttc. Vacío = SF Mono / Menlo del sistema.
    pub path: Option<String>,
    pub size: f32,
    pub line_height: f32,
    /// Ligaduras de la fuente (`->`, `=>`, `!=` en Fira Code o JetBrains Mono). Apagadas, una celda
    /// por carácter, como en una terminal clásica (ver glyphs.rs).
    pub ligatures: bool,
    /// Emoji a color con la fuente de emoji del sistema; sin ella (o apagado), monocromos.
    pub color_emoji: bool,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct UiConfig {
    /// Animaciones de la interfaz (pulso de estado, transiciones, sidebar deslizable).
    pub animations: bool,
    /// Duración base de las transiciones, en segundos.
    pub animation_time: f32,
    pub corner_radius: u8,
    /// Tarjetas de sugerencias en el sidebar ("prueba esto").
    pub tips: bool,
    /// Idioma de la interfaz: "auto" (el del sistema), "es", "en" o "pt".
    pub language: String,
    /// Árbol para lectores de pantalla: "auto" (cuando uno lo pide), "on" (siempre) u "off" (nunca).
    pub accessibility: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            animations: true,
            animation_time: 0.18,
            corner_radius: 6,
            tips: true,
            language: "auto".into(),
            accessibility: "auto".into(),
        }
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct IntegrationsConfig {
    pub cauce: CauceConfig,
    pub claude: ClaudeIntegration,
    pub agents: AgentsIntegration,
    pub push: PushConfig,
}

/// El mismo puente de estado para los demás agentes abiertos desde nictalope (ver `agent_bridge.rs`).
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct AgentsIntegration {
    /// Codex: hooks por `-c` (no se toca `~/.codex`).
    pub codex: bool,
    /// agy: un `hooks.json` propio en una carpeta temporal sumada con `--add-dir` (no se toca `~/.gemini`).
    pub agy: bool,
    /// opencode: un plugin propio cargado por `OPENCODE_CONFIG_CONTENT`.
    pub opencode: bool,
}

impl Default for AgentsIntegration {
    fn default() -> Self {
        Self { codex: true, agy: true, opencode: true }
    }
}

/// Hooks y statusLine de Claude Code para el estado exacto, la bandeja de aprobaciones y las cuotas.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct ClaudeIntegration {
    /// Pasarle a `claude` (abierto desde nictalope) sus hooks y statusLine con `--settings`.
    pub hooks: bool,
    /// Mostrar sus pedidos de permiso en el sidebar para aprobarlos desde ahí.
    pub approvals: bool,
    /// Listar las sesiones en segundo plano (`claude agents`).
    pub background: bool,
    /// Que Claude use nictalope como su IDE: diffs nativos para aceptar o rechazar y contexto.
    pub ide: bool,
    /// Si otro agente ya editó un archivo, Claude se frena y te pregunta antes de editarlo.
    pub clash_guard: bool,
}

impl Default for ClaudeIntegration {
    fn default() -> Self {
        Self { hooks: true, approvals: true, background: true, ide: true, clash_guard: true }
    }
}

/// Avisos al celular (opt-in, la única red además del aviso de versiones). Con ntfy:
/// `url = "https://ntfy.sh/un-tema-dificil-de-adivinar"` y la app de ntfy en el teléfono.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct PushConfig {
    pub enabled: bool,
    pub url: String,
    /// Tapping the notice opens the remote page (`[remote]`): the link sends its LAN or Tailscale
    /// address and port (never the token) to the push service. Off by default.
    pub click: bool,
}

/// [cauce](https://github.com/ingeniomaps/cauce): planificación verificable para agentes.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct CauceConfig {
    /// Leer las instancias de cauce de los repos abiertos (solo lectura, necesita Node.js).
    pub enabled: bool,
    /// Cada cuántos segundos se refresca.
    pub interval_secs: u64,
}

impl Default for CauceConfig {
    fn default() -> Self {
        Self { enabled: false, interval_secs: 30 }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct UpdatesConfig {
    /// Revisar una vez al día si hay versión nueva en GitHub (única llamada de red).
    pub check: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { check: true }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SecurityConfig {
    /// Pedir confirmación antes de pegar varias líneas en un shell (se ejecutarían de inmediato).
    pub confirm_multiline_paste: bool,
    /// Dejar que los programas escriban en tu portapapeles (OSC 52). Leerlo nunca está permitido.
    pub allow_clipboard_write: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self { confirm_multiline_paste: true, allow_clipboard_write: true }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct PetConfig {
    pub enabled: bool,
    /// Una de `pet::BUILTIN` (buho, gato, perro, dragon…) o el nombre de una de `[[pet.custom]]`.
    pub kinds: Vec<String>,
    /// "sidebar" (no tapa el texto) o "terminal" (pasea por abajo del terminal).
    pub place: String,
    /// Tamaño de cada pixel del dibujo.
    pub scale: f32,
    /// Cuadros por segundo de la animación (más = más fluido, algo más de CPU).
    pub fps: f32,
    /// Segundos sin actividad para que se duerma.
    pub sleep_after_secs: u64,
    /// Cuenta en un globo lo que pasa: un agente pide permiso, terminó o se trabó.
    pub talk: bool,
    /// Con nictalope atrás, el ícono del Dock salta cuando un agente pide permiso.
    pub alerts: bool,
    pub custom: Vec<CustomPet>,
}

impl Default for PetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            kinds: vec!["buho".into()],
            place: "sidebar".into(),
            scale: 3.0,
            fps: 12.0,
            sleep_after_secs: 120,
            talk: true,
            alerts: true,
            custom: Vec::new(),
        }
    }
}

/// Mascota dibujada por el usuario: cada letra de `frame` es un pixel con el color de `colors`; '.' es transparente.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct CustomPet {
    pub name: String,
    pub frame: Vec<String>,
    /// Mismo dibujo con los ojos cerrados (opcional).
    pub blink: Option<Vec<String>>,
    pub colors: HashMap<String, String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(default)]
pub struct ColorConfig {
    pub foreground: String,
    pub background: String,
    pub cursor: String,
    pub selection: String,
    pub ui_background: String,
    pub ui_surface: String,
    pub ui_text: String,
    pub ui_muted: String,
    pub accent: String,
    pub working: String,
    pub waiting: String,
    pub done: String,
    pub normal: [String; 8],
    pub bright: [String; 8],
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct WindowConfig {
    pub padding: f32,
    pub width: f32,
    pub height: f32,
    /// Opacidad del fondo (0.3–1.0); el texto queda opaco. Ver translucency.rs.
    pub opacity: f32,
    /// Desenfocar lo que hay detrás de la ventana (macOS y Windows 11).
    pub blur: bool,
    /// Fondo del sistema en Windows 11 con `blur`: "acrylic" (por defecto), "mica" o "none".
    pub backdrop: String,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SidebarConfig {
    pub visible: bool,
    /// "left" o "right": de qué lado de la ventana va.
    pub side: String,
    pub width: f32,
    /// "full" (tarjetas) o "rail" (riel de solo íconos, el de la distribución «Compacto»).
    pub style: String,
    /// Porcentaje de la ventana de contexto desde el que la tarjeta avisa y ofrece `/compact` (0 = nunca).
    pub context_warn: u8,
    /// Rama, PR, puertos y costo de la rama en cada tarjeta. Ver git_info.rs.
    pub git: crate::git_info::GitConfig,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct TerminalConfig {
    /// Shell a usar. Vacío = $SHELL.
    pub shell: Option<String>,
    pub scrollback: usize,
    /// ⌥ + letra manda ESC + letra (Meta). Apagado por defecto para teclados en español.
    pub option_as_alt: bool,
    /// Milisegundos sin salida para pasar de "Working" a "Waiting".
    pub idle_after_ms: u64,
    /// Cerrar el panel cuando el shell termina.
    pub close_on_exit: bool,
    /// Cursor que parpadea (cada 530 ms, fijo mientras escribes). Apagado: cursor quieto.
    pub cursor_blink: bool,
    /// Al abrir nictalope, recrear las pestañas y retomar las conversaciones de los agentes.
    pub restore_sessions: bool,
    /// Qué hacer al cerrar la ventana con sesiones abiertas: "ask" (preguntar), "keep" (conservar), "discard" (descartar).
    pub on_close: String,
    /// Comando para abrir `archivo:línea` con ⌘ + clic, con `{file}`, `{line}` y `{col}`.
    /// Vacío = VS Code, Cursor o Zed si están instalados; si no, la app del sistema.
    pub editor: Option<String>,
    /// ⌘ + clic en un `.md` (sin `:línea`) lo muestra con formato en el lector en vez de abrir el editor.
    pub markdown_preview: bool,
    /// Protocolo de teclado kitty para los programas que lo piden (⇧⏎, Esc y Ctrl+letra sin ambigüedad).
    pub kitty_keyboard: bool,
    /// Miniatura de las imágenes pegadas junto a su marcador (`[Image #1]`). Ver pasted_images.rs.
    pub image_previews: bool,
    /// Tira inferior con las miniaturas de las imágenes pegadas mientras el prompt sigue sin enviar.
    pub image_strip: bool,
}

/// Comportamiento al cerrar la ventana principal cuando hay sesiones abiertas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    Ask,
    Keep,
    Discard,
}

impl TerminalConfig {
    pub fn close_action(&self) -> CloseAction {
        match self.on_close.trim().to_ascii_lowercase().as_str() {
            "keep" | "conservar" => CloseAction::Keep,
            "discard" | "descartar" => CloseAction::Discard,
            _ => CloseAction::Ask,
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct Launcher {
    pub name: String,
    pub command: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: None,
            font: FontConfig::default(),
            ui: UiConfig::default(),
            pet: PetConfig::default(),
            updates: UpdatesConfig::default(),
            security: SecurityConfig::default(),
            integrations: IntegrationsConfig::default(),
            colors: ColorConfig::default(),
            window: WindowConfig::default(),
            sidebar: SidebarConfig::default(),
            terminal: TerminalConfig::default(),
            recording: crate::record::RecordingConfig::default(),
            shell: crate::shell_integration::ShellConfig::default(),
            keys: HashMap::new(),
            profiles: Vec::new(),
            metrics: crate::metrics::MetricsConfig::default(),
            api: crate::api::ApiConfig::default(),
            stuck: crate::stuck::StuckConfig::default(),
            checkpoints: crate::checkpoints::CheckpointsConfig::default(),
            secrets: crate::secrets_guard::GuardConfig::default(),
            quick_terminal: crate::quick::QuickConfig::default(),
            layout: crate::distribution::LayoutConfig::default(),
            awake: crate::awake::AwakeConfig::default(),
            schedule: Vec::new(),
            schedule_view: crate::schedule::ViewConfig::default(),
            notify: crate::osc_notify::NotifyConfig::default(),
            budget: crate::budget::BudgetConfig::default(),
            verify: crate::verify::VerifyConfig::default(),
            review: crate::ship::ReviewConfig::default(),
            tasks: crate::tasks::TasksConfig::default(),
            triggers: crate::triggers::TriggersConfig::default(),
            images: crate::graphics::ImagesConfig::default(),
            daemon: crate::daemon::DaemonConfig::default(),
            browser: crate::browser::BrowserConfig::default(),
            notes: crate::notes::NotesConfig::default(),
            remote: crate::remote::RemoteConfig::default(),
            voice: crate::voice::VoiceConfig::default(),
            system_metrics: crate::system_metrics::SystemMetricsConfig::default(),
            launchers: vec![
                Launcher { name: "Shell".into(), command: String::new() },
                Launcher { name: "Claude Code".into(), command: "claude".into() },
                Launcher { name: "Codex".into(), command: "codex".into() },
                Launcher { name: "Antigravity (agy)".into(), command: "agy".into() },
                Launcher { name: "Gemini".into(), command: "gemini".into() },
            ],
        }
    }
}

impl Default for FontConfig {
    fn default() -> Self {
        Self { path: None, size: 13.0, line_height: 1.25, ligatures: false, color_emoji: true }
    }
}

impl Default for ColorConfig {
    /// Tema `nictalope`: negro minimalista; el verde solo como acento.
    fn default() -> Self {
        let s = |v: &str| v.to_string();
        Self {
            background: s("#0a0a0a"),
            foreground: s("#c8ccc8"),
            cursor: s("#4ade80"),
            selection: s("#1e2a22"),
            ui_background: s("#060606"),
            ui_surface: s("#131313"),
            ui_text: s("#b8bcb8"),
            ui_muted: s("#5c605c"),
            accent: s("#4ade80"),
            working: s("#d9c27a"),
            waiting: s("#5c605c"),
            done: s("#4ade80"),
            normal: [
                s("#1a1a1a"),
                s("#e5707a"),
                s("#4ade80"),
                s("#d9c27a"),
                s("#7aa2d9"),
                s("#b48ad9"),
                s("#5fc9c0"),
                s("#c8ccc8"),
            ],
            bright: [
                s("#4a4a4a"),
                s("#f08a92"),
                s("#86efac"),
                s("#e8d79a"),
                s("#9bbbe6"),
                s("#c9a6e6"),
                s("#86ddd5"),
                s("#f0f2f0"),
            ],
        }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self { padding: 8.0, width: 1280.0, height: 800.0, opacity: 1.0, blur: false, backdrop: "acrylic".into() }
    }
}

impl Default for SidebarConfig {
    fn default() -> Self {
        Self {
            visible: true,
            side: "left".into(),
            width: 250.0,
            style: "full".into(),
            context_warn: crate::context::DEFAULT_THRESHOLD,
            git: Default::default(),
        }
    }
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            shell: None,
            scrollback: 5_000,
            option_as_alt: false,
            idle_after_ms: 1500,
            close_on_exit: true,
            cursor_blink: false,
            restore_sessions: true,
            on_close: "ask".into(),
            editor: None,
            markdown_preview: true,
            kitty_keyboard: true,
            image_previews: true,
            image_strip: true,
        }
    }
}

/// Atajos por defecto. El archivo de config los sobrescribe uno a uno.
/// Atajos que cambian fuera de macOS, donde `cmd` es Ctrl+Shift y `cmd+shift`/`cmd+alt` son ambos
/// Ctrl+Shift+Alt: ⌘⌥T (tema) chocaría con ⌘⇧T (nueva pestaña con Claude).
pub const NON_MAC_KEYS: &[(&str, &str)] = &[("next_theme", "cmd+alt+y"), ("new_task", "cmd+alt+a")];

/// Los atajos de fábrica para macOS (`mac = true`) o para Linux y Windows.
pub fn default_keys(mac: bool) -> Vec<(&'static str, &'static str)> {
    DEFAULT_KEYS
        .iter()
        .map(|&(action, combos)| {
            let other = (!mac).then(|| NON_MAC_KEYS.iter().find(|(a, _)| *a == action)).flatten();
            (action, other.map_or(combos, |&(_, c)| c))
        })
        .collect()
}

pub const DEFAULT_KEYS: &[(&str, &str)] = &[
    ("new_tab", "cmd+t"),
    ("new_claude", "cmd+shift+t"),
    ("close_pane", "cmd+w"),
    ("split_right", "cmd+d"),
    ("split_down", "cmd+shift+d"),
    // En teclado español [ y ] van con ⌥, por eso cada uno tiene una alternativa con flechas.
    ("next_pane", "cmd+],cmd+alt+right"),
    ("prev_pane", "cmd+[,cmd+alt+left"),
    ("next_tab", "cmd+shift+],ctrl+tab"),
    ("prev_tab", "cmd+shift+[,ctrl+shift+tab"),
    ("next_theme", "cmd+alt+t"),
    // Barra de búsqueda: Ctrl+Espacio (en macOS ⌃Espacio suele cambiar el teclado, por eso también ⌘P).
    ("palette", "ctrl+space,cmd+p"),
    // Buscar en el historial y selección rápida (copiar links, rutas y hashes con una etiqueta).
    ("search", "cmd+f"),
    ("quick_select", "cmd+e"),
    // Revisar lo que cambió el agente del panel y comentarle por línea.
    ("review", "cmd+shift+r"),
    // Compositor de prompts: escribir con el ratón, @archivos, biblioteca e historial.
    ("compose", "cmd+shift+e"),
    // Lector en markdown de las respuestas del agente (con copiar en cada bloque de código).
    ("reader", "cmd+shift+m"),
    // Mandarle a Claude la selección del terminal o la línea abierta en la revisión.
    ("send_to_claude", "cmd+alt+k"),
    // Grabar el panel en asciicast (.cast) y detener la grabación.
    ("record", "cmd+shift+o"),
    // Marcas del shell (OSC 133): saltar entre prompts y copiar la salida del último comando.
    ("prev_prompt", "cmd+up"),
    ("next_prompt", "cmd+down"),
    ("copy_last_output", "cmd+shift+g"),
    // Panel de métricas: tokens y costo de Claude Code por día, proyecto, modelo, agente y perfil.
    ("metrics", "cmd+shift+u"),
    // Mismo prompt a varios agentes, cada uno en su worktree, para comparar y quedarse con uno.
    ("attempts", "cmd+shift+n"),
    // Nueva tarea: un worktree con su rama y su agente, desde un nombre o un issue de GitHub.
    ("new_task", "cmd+alt+n"),
    // Mostrar unos segundos los secretos tapados en pantalla.
    ("reveal_secrets", "cmd+alt+v"),
    // Grabadora de vuelo: la línea de tiempo de lo que hizo el agente del panel.
    ("flight", "cmd+shift+l"),
    // Visor integrado por CDP (Playwright headless y puertos locales) y panel de Notas.
    ("browser", "cmd+shift+i"),
    // Elegir un elemento de la página del visor y mandárselo al agente con lo que hay que cambiar.
    ("design_pick", "cmd+shift+c"),
    ("notes", "cmd+shift+j"),
    // Panel de Ajustes: diseños, colores, mascota y transparencia (⌘⌥, abre config.toml).
    ("settings", "cmd+,"),
    ("toggle_sidebar", "cmd+b"),
    // El sidebar como riel de solo íconos o normal (`[sidebar] style`).
    ("toggle_sidebar_rail", "cmd+alt+b"),
    ("font_bigger", "cmd+=,cmd+shift+="),
    ("font_smaller", "cmd+-"),
    ("font_reset", "cmd+0"),
    ("clear", "cmd+k"),
    ("open_config", "cmd+alt+,"),
];

/// `NICTALOPE_CONFIG` permite usar otro archivo (pruebas, instalaciones portables).
pub fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("NICTALOPE_CONFIG") {
        return PathBuf::from(p);
    }
    if cfg!(windows) {
        // %APPDATA%\nictalope\config.toml
        return dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("nictalope").join("config.toml");
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config/nictalope/config.toml")
}

/// Carga la config. Si no existe, escribe la plantilla comentada.
/// `theme_preview` aplica un tema en memoria (vista previa) por encima del `theme` del archivo.
pub fn load(theme_preview: Option<&str>) -> Result<Config, String> {
    let path = config_path();
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, TEMPLATE);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("no se pudo leer {}: {e}", path.display()))?;
    let raw: toml::Table = toml::from_str(&text).map_err(|e| format!("config.toml: {e}"))?;
    let mut cfg: Config = toml::Value::Table(raw.clone()).try_into().map_err(|e| format!("config.toml: {e}"))?;
    let name = theme_preview.map(str::to_string).or_else(|| cfg.theme.clone());
    if let Some(name) = name {
        let base = crate::themes::preset(&name).ok_or_else(|| format!("tema desconocido: {name}"))?;
        // El tema es la base; las claves de [colors] del usuario van encima.
        let mut table = toml::Table::try_from(base).map_err(|e| e.to_string())?;
        if let Some(toml::Value::Table(user)) = raw.get("colors") {
            for (k, v) in user {
                table.insert(k.clone(), v.clone());
            }
        }
        cfg.colors = toml::Value::Table(table).try_into().map_err(|e| format!("[colors]: {e}"))?;
        cfg.theme = Some(name);
    }
    Ok(cfg)
}

/// Si otro usuario puede modificar tu config, podría meter comandos en `[[launchers]]`.
#[cfg(not(unix))]
pub fn insecure_permissions() -> Option<String> {
    None
}

#[cfg(unix)]
pub fn insecure_permissions() -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(config_path()).ok()?.permissions().mode();
    (mode & 0o022 != 0)
        .then(|| format!("config.toml lo pueden editar otros usuarios: corre chmod 600 {}", config_path().display()))
}

/// Secciones de primer nivel que entiende `Config`, tal como las ve serde (sin repetir la lista a mano).
pub fn known_sections() -> &'static [&'static str] {
    use serde::de::{self, Deserializer, Visitor};

    /// El derive de `Deserialize` le pasa a `deserialize_struct` la lista de campos: este
    /// deserializador solo la atrapa y corta ahí.
    struct Probe;
    #[derive(Debug)]
    struct Fields(&'static [&'static str]);
    impl std::fmt::Display for Fields {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("campos de Config")
        }
    }
    impl std::error::Error for Fields {}
    impl de::Error for Fields {
        fn custom<T: std::fmt::Display>(_: T) -> Self {
            Fields(&[])
        }
    }
    impl<'de> Deserializer<'de> for Probe {
        type Error = Fields;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Fields> {
            Err(Fields(&[]))
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Fields> {
            Err(Fields(fields))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option
            unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }
    match Config::deserialize(Probe) {
        Err(Fields(f)) => f,
        Ok(_) => &[],
    }
}

/// Secciones de primer nivel de `text` que `Config` no conoce (un `[sistem_metrics]` mal escrito se
/// ignoraba en silencio). No mira las claves de adentro de cada sección.
pub fn unknown_sections_in(text: &str) -> Vec<String> {
    let Ok(raw) = toml::from_str::<toml::Table>(text) else { return Vec::new() };
    let known = known_sections();
    let mut unknown: Vec<String> = raw.keys().filter(|k| !known.contains(&k.as_str())).cloned().collect();
    unknown.sort();
    unknown
}

/// Aviso para la barra de errores si `config.toml` trae secciones que no existen.
pub fn unknown_sections() -> Option<String> {
    let text = std::fs::read_to_string(config_path()).ok()?;
    let unknown = unknown_sections_in(&text);
    if unknown.is_empty() {
        return None;
    }
    let names = unknown.iter().map(|k| format!("[{k}]")).collect::<Vec<_>>().join(", ");
    Some(crate::i18n::tf("config.unknown_sections", &[("names", &names)]))
}

/// Observa la carpeta de la config y avisa cuando el archivo cambia.
pub fn watch(ctx: egui::Context) -> (Option<notify::RecommendedWatcher>, Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let path = config_path();
    let target = path.clone();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && ev.paths.iter().any(|p| p.file_name() == target.file_name() || p.file_name().is_some_and(|n| n == "mcp.toml"))
        {
            let _ = tx.send(());
            ctx.request_repaint();
        }
    });
    let watcher = match watcher {
        Ok(mut w) => {
            if let Some(dir) = path.parent() {
                let _ = w.watch(dir, RecursiveMode::NonRecursive);
            }
            Some(w)
        }
        Err(_) => None,
    };
    (watcher, rx)
}

pub fn hex(s: &str) -> Color32 {
    let s = s.trim().trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(s.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255);
    if s.len() >= 6 { Color32::from_rgb(p(0), p(2), p(4)) } else { Color32::from_rgb(255, 0, 255) }
}

pub(crate) const TEMPLATE: &str = r##"# nictalope — configuración
# Se recarga sola al guardar. Borra este archivo para volver a los valores por defecto.

# Tema: nictalope (negro hacker minimalista), grafito, tokyo-night, catppuccin-mocha, gruvbox-dark, dracula, nord, github-light.
# También se cambia en vivo desde ⚙ Ajustes (pie del sidebar, ⌘,) o con ⌘⌥T.
theme = "nictalope"

[font]
# path = "/Library/Fonts/JetBrainsMono-Regular.ttf"   # vacío = SF Mono del sistema
size = 13.0
line_height = 1.25
ligatures = false               # -> => != unidos, si la fuente los trae (Fira Code, JetBrains Mono)
color_emoji = true              # emoji a color con la fuente del sistema (👍 🚀 ✅)

[ui]
animations = true               # pulso de estado, transiciones, sidebar deslizable
animation_time = 0.18
corner_radius = 6
tips = true                     # tarjetas de sugerencias en el sidebar
language = "auto"               # idioma: auto (el del sistema), es, en o pt
accessibility = "auto"          # lectores de pantalla: auto (cuando uno lo pide), on u off

[pet]
enabled = true
kinds = ["buho"]                # buho, gato, zorro, fantasma, robot, perro, pinguino, rana, pulpo, capibara, ajolote, mapache, dragon, conejo, panda, tortuga, abeja (puedes poner varias)
place = "sidebar"               # sidebar | terminal
scale = 3.0
fps = 12
sleep_after_secs = 120
talk = true                     # cuenta en un globo cuando un agente pide permiso, termina o se traba
alerts = true                   # con nictalope atrás, el ícono del Dock salta cuando un agente pide permiso

# Dibuja tu propia mascota: cada letra es un pixel, '.' es transparente.
# [[pet.custom]]
# name = "slime"
# frame = [
#   "...DDDD...",
#   "..DGGGGD..",
#   ".DGEGGEGD.",
#   ".DGGGGGGD.",
#   "DGGGMMGGGD",
#   "DDDDDDDDDD",
# ]
# colors = { D = "#0b3d1b", G = "#4ade80", E = "#0a0a0a", M = "#0b3d1b" }
# kinds = ["slime"]  (en [pet])

[updates]
check = true                    # avisa si hay versión nueva (GET a la API pública de GitHub, 1 vez al día)

[security]
confirm_multiline_paste = true  # confirma antes de pegar varias líneas en el shell
allow_clipboard_write = true    # programas pueden copiar al portapapeles (OSC 52); leerlo nunca

# API keys, tokens y claves privadas que aparecen en el terminal (GitHub, OpenAI, Anthropic, AWS, Slack,
# Google, Stripe, PEM, JWT y `*_KEY=valor`). Se detectan en local; nada sale de la máquina.
[secrets]
mask = true                     # se dibujan tapados (ghp_••••a1b2); ⌘⌥V los muestra unos segundos
warn = true                     # confirma antes de copiarlos, pegarlos o mandarlos a un agente (con opción de mandarlos tapados)

# cauce (https://github.com/ingeniomaps/cauce): si un repo tiene una instancia, el sidebar muestra
# qué tarea tiene cada agente y lo que espera decisión humana. Solo lectura; necesita Node.js.
[integrations.cauce]
enabled = false
interval_secs = 30

# Claude Code abierto desde nictalope recibe hooks y statusLine por sesión (tu settings.json no se toca):
# estado exacto, bandeja de aprobaciones, tareas, subagentes y cuotas reales de 5 h y 7 días.
[integrations.claude]
hooks = true
approvals = true
background = true               # sesiones en segundo plano (claude agents)
ide = true                      # nictalope como IDE de Claude: diff nativo de cada edición y contexto (⌘⌥K)
clash_guard = true              # si otro agente ya editó el archivo, Claude te pregunta antes de editarlo

# El mismo puente para Codex, agy y opencode abiertos desde nictalope (sin tocar su configuración):
# trabajando / listo, archivos editados (choques y revisión), último mensaje, y tokens y costo de la
# sesión. Codex, opencode y agy también mandan sus pedidos de permiso a la bandeja (se responden con
# `approvals` de arriba).
[integrations.agents]
codex = true
agy = true
opencode = true

# Avisos al celular cuando un agente termina o pide permiso y la ventana no está al frente (opt-in).
# Con ntfy: instala la app, suscríbete a un tema difícil de adivinar y ponlo aquí.
[integrations.push]
enabled = false
url = ""                        # p. ej. "https://ntfy.sh/mi-tema-secreto-123"
click = false                   # true = tocar el aviso abre el remoto; manda su IP:puerto (sin el token) al servicio

# Panel de métricas (⌘⇧U): lee los transcripts de Claude Code de ~/.claude y de la carpeta de cada perfil.
# [metrics]
# home = true                   # leer ~/.claude además de los perfiles
# dirs = ["~/otra-cuenta-claude"] # otras carpetas de Claude (CLAUDE_CONFIG_DIR)
# Precios propios en USD por millón de tokens (prefijo del modelo); la caché sale de input si no la pones.
# [metrics.prices."claude-opus-5-5"]
# input = 4.0
# output = 20.0
# cache_write = 5.0             # escritura de 5 min (1,25× input)
# cache_write_1h = 8.0          # escritura de 1 h (2× input)
# cache_read = 0.2

[window]
padding = 8.0
width = 1280.0
height = 800.0
opacity = 1.0                   # fondo translúcido de 0.3 a 1.0 (el texto queda opaco); en Linux y Windows, bajarlo de 1.0 la primera vez pide reiniciar
blur = false                    # desenfoca lo que hay detrás (macOS y Windows 11; se nota con opacity < 1)
backdrop = "acrylic"            # Windows 11 con blur: acrylic | mica | none (en Windows 10, solo opacidad)

[sidebar]
visible = true
side = "left"                   # left | right (también desde ⚙ Ajustes → Distribución)
width = 250.0
style = "full"                  # full | rail (solo íconos; ⌘⌥B alterna, o ⚙ Ajustes → Distribución → Compacto)
context_warn = 80               # % de la ventana de contexto desde el que la tarjeta avisa y ofrece /compact (0 = nunca)
# Cada tarjeta muestra la rama git, el PR abierto con su CI (gh), los puertos que escuchan y el costo de la rama.
# [sidebar.git]
# branch = true                 # rama del panel (⧉ = worktree)
# pr = true                     # PR abierto de la rama (necesita `gh` con sesión; si no, no se muestra)
# ports = true                  # puertos TCP que escuchan los procesos del panel (clic abre localhost)
# cost = true                   # costo de las sesiones de Claude en la rama, o del PR (Σ) si hay uno abierto (lee los transcripts como ⌘⇧U)
# interval_secs = 5             # cada cuánto se refrescan rama, puertos y costo
# pr_cache_secs = 180           # cuánto dura en caché el PR de una rama

[terminal]
# shell = "/bin/zsh"            # vacío = $SHELL
scrollback = 5000
option_as_alt = false           # true = ⌥+letra manda Meta (rompe @ # | en teclado español). ⌥←/⌥→ siempre saltan palabras
idle_after_ms = 1500            # sin salida durante esto => la sesión pasa a "Waiting"
close_on_exit = true
cursor_blink = false            # true = el cursor parpadea (cada 530 ms; fijo mientras escribes)
restore_sessions = true         # al reabrir, recrea pestañas y retoma las conversaciones (claude --resume)
on_close = "ask"                # al cerrar con pestañas abiertas: "ask" (preguntar), "keep" (conservar), "discard" (descartar)
kitty_keyboard = true           # ⇧⏎, Esc y Ctrl+letra sin ambigüedad en los programas que lo piden (Claude Code, neovim, helix)
image_previews = true           # miniatura de las imágenes pegadas junto a su [Image #1]; pasar el ratón la agranda
image_strip = true              # tira inferior con las imágenes pegadas mientras el prompt sigue sin enviar
# editor = "code -g {file}:{line}:{col}"   # ⌘+clic en archivo:línea; vacío = VS Code, Cursor o Zed si están
markdown_preview = true         # ⌘+clic en un .md lo lee con formato aquí mismo (false = abrirlo en el editor)

# Daemon: los procesos de los paneles siguen vivos al cerrar la ventana (macOS y Linux; en Windows
# no hace nada). Al reabrir, cada panel vuelve a su lugar con lo último de su pantalla. Cerrar un
# panel sigue matando su proceso. `nictalope daemon list` muestra lo que corre y `daemon stop` lo cierra.
# Costo: mientras la ventana está cerrada, cualquier programa con tu usuario (también uno dentro de
# un panel) puede conectarse y leer o escribir esos paneles; read_other_panes y send_other_panes no
# los aíslan. Las verificaciones del daemon frenan errores, no a un proceso tuyo que lo intente.
[daemon]
enabled = false
buffer_kib = 2048               # salida reciente que se guarda por panel para mostrarla al volver
linger_secs = 30                # sin paneles ni ventana por este tiempo, el daemon termina

# Imágenes en la terminal: protocolo gráfico de kitty y sixel.
[images]
enabled = true
max_mib = 64                    # memoria por panel para las imágenes ya decodificadas
allow_files = false             # true = los programas pueden mostrar cualquier archivo por su ruta (no solo los temporales del protocolo)

# Grabar un panel (⌘⇧O): asciicast v3 con un marcador por evento del agente (prompt, permiso, fin de
# turno…); se reproduce con `asciinema play archivo.cast` (asciinema 3.0 o más nuevo).
[recording]
# dir = "~/Movies/nictalope"    # vacío = ~/Movies/nictalope (macOS), ~/Videos/nictalope (Linux/Windows)
input = false                   # true = graba también lo que tecleas (cuidado: contraseñas y tokens)
# share_dir = "~/Pictures/nictalope"   # tarjetas PNG de «Compartir esta sesión»

# API para los agentes: `nictalope split | send | read-screen | notify | list` desde un panel (docs/API.md).
# Solo la usan los procesos de los paneles de nictalope (cada panel lleva su token en su entorno), por 127.0.0.1.
# Ojo: todo lo que corre en un panel (también las herramientas de un agente) hereda ese token.
[api]
enabled = true
read_other_panes = false        # true = `read-screen --pane ID` de un panel que no es el tuyo (ni abriste tú)
send_other_panes = false        # true = `send --pane ID` a un panel que no es el tuyo (ni abriste tú)
create_tasks = false            # true = `nictalope task new` (un agente coordinador crea tareas; cada panel pide permiso)
mcp = false                     # true = Claude y Codex reciben el servidor `nictalope mcp` con estas mismas acciones

# Marcas de prompt (OSC 133) en zsh y bash, sin tocar tu ~/.zshrc: ⌘↑/⌘↓ saltan entre prompts,
# ⌘⇧G copia la salida del último comando y clic derecho copia la del comando de abajo del ratón.
[shell]
integration = true              # false = el shell arranca tal cual (sin marcas, salvo las que mande él)
notify_after_secs = 15          # avisar al terminar un comando que tardó más que esto (0 = nunca)

# Avisos que piden los programas: `printf '\e]9;Listo\a'` (iTerm2), `'\e]777;notify;Título;Cuerpo\a'`
# (urxvt, Ghostty, WezTerm) y `'\e]99;;Título\e\\'` (kitty). Notificación del sistema y, con la ventana
# al frente, también el aviso de la app. El título lleva delante el número del panel (nadie se hace
# pasar por nictalope). Máximo 3 seguidos por panel; después, uno cada 4 s.
[notify]
osc = true
# Cada aviso tiene un tipo con su color: en macOS la notificación lleva una miniatura con la mascota
# sobre un círculo de ese color, y el aviso de la app usa el mismo color y la misma mascota.
pet = ""                        # "" = la del sidebar, "none" = ninguna, o una: "buho", "gato"…
color_approval = "#e3b341"      # te necesita (permisos, diffs, presupuesto retenido)
color_done = "#3fb950"          # terminó (turno de un agente, comando largo, intentos)
color_error = "#f85149"         # falló (comando, verificación, agente atascado, presupuesto agotado)
color_info = "#58a6ff"          # lo demás (cuotas, avisos de programas, `nictalope notify`)

# Agente atascado: la tarjeta del panel avisa cuando el agente da vueltas en el turno (lee su transcript).
[stuck]
enabled = true
repeats = 4                     # la misma herramienta con la misma entrada N veces (seguidas o casi)
errors = 4                      # el mismo error en los resultados de herramientas N veces
tokens = 150000                 # tokens de salida sin ningún Edit/Write exitoso (0 = no mirar)
minutes = 20                    # minutos trabajando sin editar ningún archivo (0 = no mirar)
notify = true                   # aviso del sistema si la ventana no tiene el foco

# Freno de gasto: con el costo de la sesión (el statusLine de Claude; en Codex, agy y opencode, el que
# informan o el estimado con sus tokens y [metrics.prices]), avisa al llegar a warn_at
# del presupuesto y, al 100 %, retiene el panel: sus permisos esperan en «Te necesitan» sin
# aprobarse solos y su cola de prompts no sigue, hasta que subas el presupuesto o elijas «seguir».
# Cada panel puede tener el suyo (clic derecho en su tarjeta o en el panel). Sin costo conocido no actúa.
[budget]
session_usd = 0.0               # USD por sesión (0 = apagado)
warn_at = 0.8                   # aviso al 80 % del presupuesto
# Puntos de control: al empezar cada turno de un agente se guarda el árbol de trabajo del repo del
# panel (en refs/nictalope/checkpoints, sin tocar el índice, la rama ni el stash). Se ven y se restauran
# desde el menú del panel o la barra de búsqueda («Puntos de control»). Respeta .gitignore.
[checkpoints]
enabled = true
keep = 20                       # puntos por sesión (los más viejos se borran)
max_files = 50000               # repos con más archivos que esto no se guardan (0 = sin tope)
max_file_mb = 20                # archivos más grandes no se guardan ni se tocan al restaurar (0 = sin tope)
timeout_secs = 20               # plazo de cada operación de git
max_age_days = 14               # sesiones sin puntos nuevos en estos días se borran (0 = nunca), también al abrir la app
                                # en los repos que dejaste de usar; a mano: nictalope checkpoints prune [--all] [--dry-run]

# Terminal rápida: un atajo global (funciona aunque nictalope no tenga el foco) baja una terminal
# desde el borde superior, encima de todo; el mismo atajo la esconde y el foco vuelve a la app de antes.
# Viene apagada: el atajo es de todo el sistema y le gana a las demás apps (⌃` abre la terminal de VS Code).
# En macOS no pide permisos de accesibilidad; en Linux usa X11 o el portal GlobalShortcuts en Wayland.
# También se abre desde la barra de búsqueda («Terminal rápida»), aunque esté apagada.
[quick_terminal]
enabled = false
hotkey = "ctrl+grave"           # ctrl, alt (opt), shift, cmd + tecla; grave es la tecla `
height = 40                     # alto en % de la pantalla (10 a 100)
hide_on_escape = true           # Esc la esconde si el panel está en el prompt (sin programa corriendo)
autohide = true                 # se esconde sola al pasar a otra ventana
animate = true                  # baja y sube deslizándose (nunca si el sistema pide reducir el movimiento)

# Distribución con que nacen las pestañas nuevas (⌘T): destacado, columnas, mosaico o pila abren los
# shells que hagan falta en la misma carpeta. Vacío = un panel. Se elige en ⚙ Ajustes → Distribución.
[layout]
default = ""

# Modo despierto: que el equipo no entre en reposo mientras los agentes trabajan solos. El ☕ de la
# barra de estado lo cambia rápido (apagado → siempre → auto) y la vista Horario lo muestra.
# Ojo: con la tapa cerrada un portátil macOS duerme igual, salvo con corriente y monitor externo.
# Despertar el equipo dormido a una hora se puede con `sudo pmset repeat wakeorpoweron MTWRF 03:55:00`
# (macOS, pide sudo): nictalope no lo hace por ti.
[awake]
mode = "off"                    # off | on (siempre) | auto (mientras un agente trabaja o hay un activador cerca)
display = false                 # true = también la pantalla encendida
auto_hours = 8                  # en auto: un activador dentro de estas horas mantiene el equipo despierto

# Activadores programados: a una hora, un mensaje corto a un agente. Sirve para alinear las
# ventanas de uso de 5 h del modelo con tu jornada: un «hola» a las 4:00 abre la ventana 4–9 y
# otro a las 9:00 la de 9–14, así llegas al trabajo con una ventana nueva que dura hasta las 14.
# Si la app estaba cerrada o el equipo dormido y ya pasó la hora por más de grace_mins, no se
# dispara tarde: queda «saltado». Registro: schedule-log.jsonl en la carpeta de datos.
# Vista Horario en la barra de búsqueda; en la terminal: `nictalope schedule list | run <nombre>`.
# [[schedule]]
# name = "abrir ventana temprano"
# at = "04:00"                  # hora local
# days = "lun-vie"              # o "todos", "sáb,dom", "laborables", "mon-fri"…
# agent = "claude"              # claude | codex | gemini | opencode
# profile = ""                  # perfil de cuenta ([[profiles]]); vacío = el de la carpeta o el por defecto
# message = "hola"              # lo más corto posible
# mode = "oneshot"              # oneshot: proceso aparte sin panel (claude -p "hola" --model haiku, sin herramientas) | pane: a un panel de esa carpeta
# cwd = "~"
# model = ""                    # oneshot: vacío = el más barato (haiku en Claude)
# command = ""                  # oneshot: comando propio en vez del del agente ({message} = el mensaje)
# enabled = true                # false = queda en la lista pero no se dispara
[schedule_view]
workday = "09:00-18:00"         # tu jornada: la vista dibuja encima las ventanas de 5 h
window_hours = 5                # largo de la ventana de uso del modelo
grace_mins = 10                 # pasada la hora por más que esto (app cerrada, equipo dormido) = saltado
timeout_secs = 180              # corta un oneshot que tarde más que esto
# Verificar al terminar el turno: si el repo declara `[verify] command = "cargo test -q"` en su
# .nictalope.toml (y confiaste en el archivo), nictalope lo corre aparte cada vez que un agente termina
# un turno. Si falla, el sidebar ofrece mandarle al agente el final de la salida; si pasa, solo un ✓.
[verify]
enabled = true

# Revisión (⌘⇧R): el botón «Commit…» elige archivos, escribe el mensaje y hace commit, push y el PR
# (`gh pr create`, con la plantilla del repo), mostrando antes los comandos exactos. Corre con la
# identidad de git y la cuenta de `gh` del perfil del panel. Sin `gh` no aparece la opción del PR.
[review]
ship = true
pr_draft = false                # los PR nuevos nacen en borrador

# Tareas (⌘⌥N, ⌘P › «Nueva tarea…» o «＋ Tarea» en el sidebar): cada una es un worktree con su rama y su
# agente, desde un nombre o un issue de GitHub (con `gh`). Viven en el sidebar con su estado, el diff,
# el PR y su CI y sus puertos, sobreviven al cierre de la app y, cuando el PR se fusiona, ofrecen
# archivarlas (borra el worktree y la rama local, siempre con confirmación).
[tasks]
enabled = true
branch_prefix = "feat/"         # rama: feat/<nombre>, o feat/<n.º>-<título> desde un issue
dir = ""                        # vacío: <repo>-tareas al lado del repo
agent = "claude"                # el agente con que nace cada tarea (si está instalado)
copy = [".env", ".env.local"]   # archivos ignorados que se copian del repo al worktree nuevo
watch_merged = true             # preguntarle a GitHub (`gh pr view`) si el PR de cada tarea se fusionó

# Disparadores: trabajo que llega solo y queda como propuesta en el sidebar (nunca arranca un agente
# por su cuenta). Issues con una etiqueta (con `gh`), el CI en rojo del PR de una tarea, y un webhook
# local en 127.0.0.1 para reenviar avisos de Slack, Sentry o lo que quieras.
[triggers]
enabled = false
poll_mins = 10                  # cada cuánto se miran los issues
ci_failed = true                # proponer mandarle al agente los checks en rojo del PR de su tarea
webhook_port = 0                # 0 = sin webhook; si no, POST http://127.0.0.1:<puerto>/task
webhook_token = ""              # Authorization: Bearer <token> (16+ caracteres; mejor secret:nombre)
# [[triggers.issues]]
# repo = "~/src/tienda"
# label = "agente"

# Visor integrado por CDP (⌘⇧I): cuando un agente usa Playwright MCP en modo headless, muestra la
# página en un panel dividido sin abrir ventanas externas; también sirve para localhost, test --ui y show-report.
[browser]
enabled = true
auto_open = true
dock = "right"                  # right | bottom
size = 540.0
# «Elegir» (⌘⇧C; fuera de macOS Ctrl+Shift+Alt+C): clic en un elemento de la página y se le manda al
# agente su selector, HTML recortado, estilos y una captura, con lo que escribas que hay que cambiar.
design_mode = true

# Notas en Markdown (⌘⇧J): procesos, checklists (- [ ]) y bloques de comandos por proyecto o generales.
[notes]
enabled = true
width = 400.0

# Métricas de sistema (botón junto a Notas y Navegador): RAM y CPU por panel, peso en disco de los
# proyectos abiertos y limpieza de la caché de nictalope.
[system_metrics]
enabled = true
width = 400.0

# Terminal web remota para el celular, solo en tu red (LAN o Tailscale, sin nube), con QR y token de
# un solo uso. Apagada por defecto; también se enciende desde ⌘P o la barra de estado.
[remote]
enabled = false
bind = "127.0.0.1"              # 127.0.0.1 (solo este equipo) | 0.0.0.0 (LAN y Tailscale) | una IP
port = 7681
read_only = false               # true: solo mirar (sin escribir, aprobar ni abrir paneles)
allow_spawn = true              # abrir paneles o lanzar agentes desde el celular

# Modo voz: dictado por micrófono y lectura en voz alta de las respuestas de los agentes.
[voice]
speak_replies = false
speak_approvals = false
auto_send = true                # Enter automático al terminar de dictar
language = ""                   # BCP-47 (es-ES, en-US…); vacío = el idioma de la interfaz
voice = ""                      # voz del sistema (p. ej. "Paulina" en macOS); vacío = la de siempre
stt_cmd = ""                    # comando propio de voz a texto (imprime la transcripción)

# Colores: descomenta solo lo que quieras cambiar sobre el tema.
# [colors]
# background = "#0a0a0a"
# foreground = "#c8ccc8"
# cursor = "#4ade80"
# selection = "#1e2a22"
# ui_background = "#060606"
# ui_surface = "#131313"
# ui_text = "#b8bcb8"
# ui_muted = "#5c605c"
# accent = "#4ade80"
# working = "#d9c27a"
# waiting = "#5c605c"
# done = "#4ade80"
# normal = ["#1a1a1a", "#e5707a", "#4ade80", "#d9c27a", "#7aa2d9", "#b48ad9", "#5fc9c0", "#c8ccc8"]
# bright = ["#4a4a4a", "#f08a92", "#86efac", "#e8d79a", "#9bbbe6", "#c9a6e6", "#86ddd5", "#f0f2f0"]

# Atajos: acción = "combinación" (varias separadas por coma).
# Modificadores: cmd, ctrl, alt (opt), shift. Teclas: a-z, 0-9, [, ], =, -, ",", Enter, Tab, F1...
[keys]
# new_tab = "cmd+t"
# new_claude = "cmd+shift+t"
# close_pane = "cmd+w"
# split_right = "cmd+d"
# split_down = "cmd+shift+d"
# next_pane = "cmd+],cmd+alt+right"
# prev_pane = "cmd+[,cmd+alt+left"
# next_tab = "cmd+shift+],ctrl+tab"
# prev_tab = "cmd+shift+[,ctrl+shift+tab"
# next_theme = "cmd+alt+t"       # fuera de macOS, "cmd+alt+y" (Ctrl+Shift+Alt+Y)
# palette = "ctrl+space,cmd+p"
# search = "cmd+f"               # buscar en el historial (Enter: anterior, ⇧Enter: siguiente)
# quick_select = "cmd+e"         # etiquetas sobre links, rutas y hashes: la letra copia, en mayúscula pega
# review = "cmd+shift+r"         # revisar los cambios del agente y comentarle por línea
# compose = "cmd+shift+e"        # compositor de prompts: @archivos, biblioteca (prompts/*.md) e historial
# reader = "cmd+shift+m"         # leer las respuestas del agente en markdown
# broadcast = "cmd+alt+enter"    # sin atajo de fábrica: enviar lo mismo a los paneles elegidos (⌘ + clic en el sidebar)
# project_layout = "cmd+alt+l"   # sin atajo de fábrica: abrir el layout del proyecto (.nictalope.toml)
# send_to_claude = "cmd+alt+k"   # mandarle a Claude la selección o la línea de la revisión
# record = "cmd+shift+o"         # grabar el panel en asciicast / detener la grabación
# prev_prompt = "cmd+up"         # ir al prompt anterior (marcas OSC 133 del shell)
# next_prompt = "cmd+down"       # ir al prompt siguiente
# copy_last_output = "cmd+shift+g"   # copiar la salida del último comando
# share = ""                     # tarjeta PNG para compartir la sesión del agente (sin atajo por defecto)
# metrics = "cmd+shift+u"        # uso y costo de Claude Code (tokens por día, proyecto, modelo...)
# ship = ""                      # sin atajo de fábrica: commit, push y PR (también «Commit…» en la revisión)
# pr_feedback = ""               # sin atajo de fábrica: comentarios del PR y checks en rojo al agente
# new_task = "cmd+alt+n"         # fuera de macOS, "cmd+alt+a" (Ctrl+Shift+Alt+A): nueva tarea desde un nombre o un issue
# attempts = "cmd+shift+n"       # el mismo prompt a 2-4 agentes, cada uno en su worktree, y comparar
# compare_attempts = "cmd+alt+c" # sin atajo de fábrica: comparar los intentos y quedarte con uno
# sweep_attempts = ""            # sin atajo de fábrica: quitar intentos viejos (con los comandos a la vista)
# reveal_secrets = "cmd+alt+v"   # mostrar unos segundos los secretos tapados (también ⌘ + clic sobre uno)
# flight = "cmd+shift+l"         # línea de tiempo del agente: trabajo, esperas, herramientas y tokens
# browser = "cmd+shift+i"        # visor integrado por CDP (Playwright headless y localhost)
# design_pick = "cmd+shift+c"    # elegir un elemento del visor para el agente (fuera de macOS, Ctrl+Shift+Alt+C)
# notes = "cmd+shift+j"          # notas y checklists de procesos (del proyecto y generales)
# system_metrics = ""            # sin atajo de fábrica: panel lateral de RAM, CPU, disco y tiempos
# checkpoints = ""               # sin atajo de fábrica: puntos de control del panel (ver y restaurar)
# quick_terminal = ""            # sin atajo de fábrica dentro de la app (el global va en [quick_terminal])
# settings = "cmd+,"             # panel de Ajustes: diseños, colores, mascota y transparencia
# schedule = ""                  # sin atajo de fábrica: vista Horario (activadores y modo despierto)
# awake = ""                     # sin atajo de fábrica: cambiar el modo despierto (apagado → siempre → auto)
# toggle_sidebar = "cmd+b"
# toggle_sidebar_rail = "cmd+alt+b"   # sidebar de solo íconos (riel) o normal
# font_bigger = "cmd+=,cmd+shift+="
# font_smaller = "cmd+-"
# font_reset = "cmd+0"
# clear = "cmd+k"
# open_config = "cmd+alt+,"

# Perfiles de cuenta: cada uno con su Claude, su GitHub y su identidad de git.
# Un panel usa el perfil que elijas en «Nueva sesión» o el de su carpeta (paths).
# La primera vez que abras Claude con un claude_config_dir nuevo, inicia sesión con /login.
#
# [[profiles]]
# name = "Personal"
# color = "#4ade80"
# default = true
# claude_config_dir = "~/.claude"
# github_user = "tu-usuario"
# git_name = "Tu Nombre"
# git_email = "tu-usuario@users.noreply.github.com"
# paths = ["~/Documents/Private"]
#
# [[profiles]]
# name = "Trabajo"
# color = "#7aa2d9"
# claude_config_dir = "~/.claude-trabajo"
# github_user = "tu-usuario-trabajo"
# git_email = "tu@empresa.com"
# paths = ["~/Documents/Working"]

# Comandos del botón "Nueva sesión". command vacío = shell normal.
[[launchers]]
name = "Shell"
command = ""

[[launchers]]
name = "Claude Code"
command = "claude"

[[launchers]]
name = "Codex"
command = "codex"

[[launchers]]
name = "Antigravity (agy)"
command = "agy"

[[launchers]]
name = "Gemini"
command = "gemini"
"##;

#[cfg(test)]
mod tests {
    #[test]
    fn default_shortcuts_never_collide() {
        for mac in [true, false] {
            let mut seen = std::collections::HashMap::new();
            for (action, combos) in super::default_keys(mac) {
                for c in crate::keys::parse_list(combos) {
                    let k = format!("{:?}", c.physical(mac));
                    if let Some(prev) = seen.insert(k.clone(), action) {
                        assert_eq!(prev, action, "{prev} y {action} usan las mismas teclas ({k}, mac={mac})");
                    }
                }
            }
        }
        let keys: std::collections::HashMap<_, _> = super::default_keys(true).into_iter().collect();
        assert_eq!(keys.get("settings"), Some(&"cmd+,"));
        assert_eq!(keys.get("open_config"), Some(&"cmd+alt+,"));
        // Fuera de macOS: cmd+, = Ctrl+Shift+, y cmd+alt+, = Ctrl+Shift+Alt+,.
        let non_mac: std::collections::HashMap<_, _> = super::default_keys(false).into_iter().collect();
        let settings = crate::keys::Combo::parse(non_mac["settings"]).unwrap().physical(false);
        let open_cfg = crate::keys::Combo::parse(non_mac["open_config"]).unwrap().physical(false);
        assert_eq!(settings, (false, true, false, true, eframe::egui::Key::Comma));
        assert_eq!(open_cfg, (false, true, true, true, eframe::egui::Key::Comma));
    }

    #[test]
    fn template_parses_and_matches_defaults() {
        let cfg: super::Config = toml::from_str(super::TEMPLATE).unwrap();
        let d = super::Config::default();
        assert_eq!(cfg.font.size, d.font.size);
        assert_eq!(cfg.font.ligatures, d.font.ligatures);
        assert_eq!(cfg.font.color_emoji, d.font.color_emoji);
        assert_eq!(cfg.terminal.option_as_alt, d.terminal.option_as_alt);
        assert_eq!(cfg.terminal.image_previews, d.terminal.image_previews);
        assert_eq!(cfg.terminal.image_strip, d.terminal.image_strip);
        assert!(d.terminal.image_strip);
        let partial: super::Config = toml::from_str("[terminal]\nscrollback = 1000\n").unwrap();
        assert!(partial.terminal.image_strip);
        let off: super::Config = toml::from_str("[terminal]\nimage_strip = false\n").unwrap();
        assert!(!off.terminal.image_strip);
        assert_eq!(cfg.launchers.len(), d.launchers.len());
        assert_eq!(cfg.recording.input, d.recording.input);
        assert_eq!(cfg.sidebar.context_warn, d.sidebar.context_warn);
        assert_eq!(cfg.shell.integration, d.shell.integration);
        assert_eq!(cfg.shell.notify_after_secs, d.shell.notify_after_secs);
        assert_eq!(cfg.window.opacity, d.window.opacity);
        assert_eq!(cfg.window.blur, d.window.blur);
        assert_eq!(cfg.window.backdrop, d.window.backdrop);
        assert_eq!(cfg.quick_terminal, d.quick_terminal);
        assert_eq!(cfg.layout, d.layout);
        assert_eq!(cfg.sidebar.side, d.sidebar.side);
        assert_eq!(cfg.sidebar.style, d.sidebar.style);
        assert_eq!(cfg.awake, d.awake);
        assert_eq!(cfg.schedule_view, d.schedule_view);
        assert_eq!(cfg.notify, d.notify);
        assert_eq!(cfg.budget, d.budget);
        assert_eq!(cfg.verify, d.verify);
        assert_eq!(cfg.review, d.review);
        assert_eq!(cfg.tasks, d.tasks);
        assert_eq!(cfg.triggers, d.triggers);
        assert_eq!(cfg.checkpoints, d.checkpoints);
        assert_eq!(cfg.images.enabled, d.images.enabled);
        assert_eq!(cfg.images.max_mib, d.images.max_mib);
        assert_eq!(cfg.images.allow_files, d.images.allow_files);
        assert_eq!(cfg.daemon.enabled, d.daemon.enabled);
        assert_eq!(cfg.daemon.buffer_kib, d.daemon.buffer_kib);
        assert_eq!(cfg.daemon.linger_secs, d.daemon.linger_secs);
        assert_eq!(cfg.terminal.cursor_blink, d.terminal.cursor_blink);
        assert_eq!(cfg.terminal.on_close, d.terminal.on_close);
        assert_eq!(d.terminal.close_action(), super::CloseAction::Ask);
        assert_eq!(cfg.integrations.cauce.enabled, d.integrations.cauce.enabled);
        assert!(!d.integrations.cauce.enabled);
        assert_eq!(cfg.system_metrics.enabled, d.system_metrics.enabled);
        assert_eq!(cfg.system_metrics.width, d.system_metrics.width);
        assert_eq!(cfg.integrations.push.click, d.integrations.push.click);
        assert!(!d.integrations.push.click);
        let click: super::Config = toml::from_str("[integrations.push]\nenabled = true\nclick = true\n").unwrap();
        assert!(click.integrations.push.click && click.integrations.push.url.is_empty());
        assert_eq!(cfg.remote.enabled, d.remote.enabled);
        assert!(!d.remote.enabled);
        assert_eq!(cfg.remote.bind, d.remote.bind);
        assert_eq!(cfg.remote.port, d.remote.port);
        assert_eq!(cfg.remote.read_only, d.remote.read_only);
        assert_eq!(cfg.remote.allow_spawn, d.remote.allow_spawn);
        assert_eq!(cfg.voice.speak_replies, d.voice.speak_replies);
        assert_eq!(cfg.voice.speak_approvals, d.voice.speak_approvals);
        assert_eq!(cfg.voice.auto_send, d.voice.auto_send);
        assert_eq!(cfg.voice.language, d.voice.language);
        assert_eq!(cfg.voice.voice, d.voice.voice);
        assert_eq!(cfg.voice.stt_cmd, d.voice.stt_cmd);
    }

    /// Cada sección de `Config` aparece en la plantilla, activa o comentada (`# [metrics]`), para que
    /// una función nueva no quede sin documentar en el config.toml que se crea la primera vez.
    #[test]
    fn template_mentions_every_section() {
        let sections = super::known_sections();
        assert!(sections.contains(&"system_metrics") && sections.contains(&"theme"), "{sections:?}");
        let lines: Vec<&str> = super::TEMPLATE.lines().map(|l| l.trim_start_matches("# ")).collect();
        let missing: Vec<&str> = sections
            .iter()
            .copied()
            .filter(|s| {
                !lines.iter().any(|l| {
                    l.starts_with(&format!("[{s}]"))
                        || l.starts_with(&format!("[[{s}]]"))
                        || l.starts_with(&format!("[{s}."))
                        || l.starts_with(&format!("{s} ="))
                })
            })
            .collect();
        assert!(missing.is_empty(), "secciones sin plantilla: {missing:?}");
        assert!(super::unknown_sections_in(super::TEMPLATE).is_empty());
    }

    #[test]
    fn flags_unknown_sections_only() {
        let text = "theme = \"nord\"\n[sistem_metrics]\nwidth = 300\n[notes]\nwidht = 1\n[[launcherz]]\nname = \"x\"\n";
        assert_eq!(super::unknown_sections_in(text), vec!["launcherz".to_string(), "sistem_metrics".to_string()]);
        assert!(super::unknown_sections_in("[notes]\nenabled = true\n").is_empty());
        // Un TOML roto ya lo reporta `load`: aquí no se repite.
        assert!(super::unknown_sections_in("[notes\n").is_empty());
    }

    #[test]
    fn close_action_parses_ask_keep_and_discard() {
        let mut t = super::TerminalConfig::default();
        assert_eq!(t.close_action(), super::CloseAction::Ask);
        t.on_close = "keep".into();
        assert_eq!(t.close_action(), super::CloseAction::Keep);
        t.on_close = "CONSERVAR".into();
        assert_eq!(t.close_action(), super::CloseAction::Keep);
        t.on_close = "discard".into();
        assert_eq!(t.close_action(), super::CloseAction::Discard);
        t.on_close = "descartar".into();
        assert_eq!(t.close_action(), super::CloseAction::Discard);
        t.on_close = "unknown".into();
        assert_eq!(t.close_action(), super::CloseAction::Ask);
    }
}
