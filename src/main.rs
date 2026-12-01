// En Windows, sin ventana de consola detrás de la app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui;

mod a11y;
mod agent_bridge;
mod agy_osc;
mod api;
mod app;
mod attempts;
mod awake;
mod bridge;
mod browser;
mod budget;
mod cauce;
mod checkpoints;
// Solo para activar sus fuentes de emoji (ver Cargo.toml).
use epaint as _;

mod composer;
mod config;
mod context;
mod cursor;
mod daemon;
mod distribution;
mod finder;
mod flight;
mod git_info;
mod glyphs;
mod graphics;
mod i18n;
mod ide;
mod image;
mod keys;
mod layout;
mod mcp;
mod metrics;
mod notes;
mod orchestrate;
mod osc_notify;
mod palette;
mod pane;
mod pasted_images;
mod pet;
mod platform;
mod plugin_files;
mod plugins;
mod profiles;
mod project;
mod quick;
mod reader;
mod record;
mod review;
mod schedule;
mod secrets;
mod secrets_guard;
mod sessions;
mod settings;
mod share;
mod shell_integration;
mod shell_marks;
mod sidebar_rail;
mod sixel;
mod state;
mod stuck;
mod themes;
mod tips;
mod translucency;
mod ui_kit;
mod underline;
mod updates;
mod vault;
mod verify;
mod welcome;
mod workflows;

fn main() -> eframe::Result {
    // `nictalope --export-icon icono.png 512` genera el ícono (.png, .ico o .bmp); lo usan los instaladores.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--export-icon") {
        let path = args.get(2).cloned().unwrap_or_else(|| "icon.bmp".into());
        let n: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1024);
        let rgba = pet::app_icon(n);
        let p = std::path::Path::new(&path);
        let res = match p.extension().and_then(|e| e.to_str()) {
            Some("png") => image::write(p, &image::png(n, n, &rgba)),
            Some("ico") => image::write(p, &image::ico(n, &rgba)),
            _ => app::write_bmp(p, &egui::ColorImage::from_rgba_unmultiplied([n as usize, n as usize], &rgba)),
        };
        res.expect("no se pudo escribir el ícono");
        return Ok(());
    }
    // Lado del agente: hooks de Claude, Codex, agy y opencode, y el statusLine de Claude (corren dentro de la sesión, sin ventana).
    if args.get(1).map(String::as_str) == Some("hook") {
        std::process::exit(bridge::hook_cli(&args[2..]));
    }
    // API para los agentes: `nictalope split|send|read-screen|notify|list` (ver docs/API.md).
    if let Some(cmd) = args.get(1).filter(|c| api::COMMANDS.contains(&c.as_str())) {
        std::process::exit(api::cli(cmd, &args[2..]));
    }
    if args.get(1).map(String::as_str) == Some("statusline") {
        std::process::exit(bridge::statusline_cli());
    }
    // `nictalope secret set <nombre>` (lee el valor de la entrada estándar), `secret list`, `secret rm <nombre>`.
    if args.get(1).map(String::as_str) == Some("secret") {
        std::process::exit(secret_cli(&args[2..]));
    }
    // `nictalope plugin list | add <ruta|url> [--yes] | approve <nombre> | revoke <nombre> | remove <nombre>`.
    if args.get(1).map(String::as_str) == Some("plugin") {
        std::process::exit(plugins::cli(&args[2..]));
    }
    // `nictalope schedule list | run <nombre>`: los activadores programados (ver schedule.rs).
    if args.get(1).map(String::as_str) == Some("schedule") {
        std::process::exit(schedule::cli(&args[2..]));
    }
    // `nictalope daemon run | list | kill <id> | stop`: el dueño de los PTY (ver daemon.rs).
    if args.get(1).map(String::as_str) == Some("daemon") {
        std::process::exit(daemon::cli(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some("--version") {
        println!("nictalope {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    updates::cleanup_old_binary();
    scrub_host_agent_env();
    // TERM / COLORTERM para los procesos hijos.
    alacritty_terminal::tty::setup_env();

    // Migra tema/mascotas de un state.json viejo antes de leer o crear config.toml.
    let _ = state::load();
    let cfg = config::load(None).unwrap_or_default();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("nictalope")
        .with_app_id("nictalope")
        .with_inner_size([cfg.window.width, cfg.window.height])
        .with_drag_and_drop(true)
        .with_min_inner_size([480.0, 320.0]);
    if translucency::init(&cfg.window) {
        // Fondo translúcido: la ventana tiene que nacer transparente (no se cambia en caliente).
        viewport = viewport.with_transparent(true);
    }
    if platform::IS_MAC {
        // macOS: contenido debajo de la barra de título transparente (los botones quedan sobre el sidebar).
        viewport = viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
    }
    let options = eframe::NativeOptions {
        viewport: viewport.with_icon(std::sync::Arc::new(egui::IconData { rgba: pet::app_icon(256), width: 256, height: 256 })),
        ..Default::default()
    };
    eframe::run_native("nictalope", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// Si nictalope se abre desde dentro de una sesión de Claude Code (p. ej. `./nictalope` en su
/// terminal), hereda sus marcadores internos y los `claude` de los paneles se creen "sesiones
/// hijas": no guardan transcript (sin tokens ni retomado) y no ponen título. Se limpian antes
/// de abrir cualquier shell. Lo que tengas en tu .zshrc se vuelve a cargar en cada panel.
fn scrub_host_agent_env() {
    // Las marcas de «estoy dentro de una sesión de Claude» nunca deben llegar a los paneles: con
    // ellas el Claude de adentro se cree un subproceso y no guarda su conversación.
    for k in ["CLAUDE_CODE_CHILD_SESSION", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT"] {
        // Seguro: corre al inicio de main, antes de crear cualquier hilo.
        unsafe { std::env::remove_var(k) };
    }
    if std::env::var_os("CLAUDECODE").is_none() {
        return;
    }
    let host_only = ["ANTHROPIC_BASE_URL", "MCP_CONNECTION_NONBLOCKING", "MCP_SERVER_CONNECTION_BATCH_SIZE"];
    let keys: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| k.starts_with("CLAUDE") || host_only.contains(&k.as_str()))
        .collect();
    for k in keys {
        // Seguro: corre al inicio de main, antes de crear cualquier hilo.
        unsafe { std::env::remove_var(&k) };
    }
}

fn secret_cli(args: &[String]) -> i32 {
    match (args.first().map(String::as_str), args.get(1)) {
        (Some("set"), Some(name)) => {
            let mut value = String::new();
            if std::io::stdin().read_line(&mut value).is_err() {
                eprintln!("no se pudo leer el valor");
                return 1;
            }
            let note = args.get(2).cloned().unwrap_or_default();
            match secrets::save(name, value.trim_end_matches(['\n', '\r']), &note) {
                Ok(()) => {
                    println!("✓ guardado en el llavero del sistema; úsalo como secret:{name}");
                    0
                }
                Err(e) => {
                    eprintln!("✗ {e}");
                    1
                }
            }
        }
        (Some("list"), _) => {
            for s in secrets::list() {
                println!("{}\t{}\t{}", s.name, s.created, s.note);
            }
            0
        }
        (Some("rm"), Some(name)) => {
            let _ = secrets::delete(name);
            println!("✓ borrado: {name}");
            0
        }
        _ => {
            eprintln!("uso: nictalope secret set <nombre> [nota] < valor | secret list | secret rm <nombre>");
            2
        }
    }
}
