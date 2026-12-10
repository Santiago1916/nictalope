// On Windows, hide the console window behind the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui;

mod a11y;
mod agent_bridge;
mod agy_osc;
mod api;
mod api_tasks;
mod app;
mod attempts;
mod awake;
mod bridge;
mod browser;
mod budget;
mod cauce;
mod checkpoints;
// Only to enable its emoji fonts (see Cargo.toml).
use epaint as _;

mod composer;
mod config;
mod context;
mod crash;
mod cursor;
mod daemon;
mod demo_agent;
mod design_pick;
mod distribution;
mod dock;
mod finder;
mod flight;
mod git_info;
mod glyphs;
mod graphics;
mod i18n;
mod ide;
mod image;
mod job;
mod keys;
mod layout;
mod mcp;
mod metrics;
mod native_notify;
mod notes;
mod notice;
mod orchestrate;
mod osc_notify;
mod palette;
mod pane;
mod pasted_images;
mod paths;
mod pet;
mod platform;
mod plugin_files;
mod plugins;
mod pr_feedback;
mod profile_quota;
mod profiles;
mod project;
mod quick;
mod reader;
mod record;
mod remote;
mod review;
mod schedule;
mod secrets;
mod secrets_guard;
mod sessions;
mod settings;
mod share;
mod shell_integration;
mod shell_marks;
mod ship;
mod sidebar_rail;
mod sixel;
mod state;
mod stuck;
mod system_metrics;
mod tasks;
mod themes;
mod tips;
mod translucency;
mod triggers;
mod ui_kit;
mod underline;
mod updates;
mod vault;
mod verify;
mod voice;
mod waker;
mod welcome;
mod workflows;

fn main() -> eframe::Result {
    // A panic in any thread (UI, background workers, daemon, hooks) is written to <data>/crash.log.
    crash::install();
    // `nictalope --export-icon icon.png 512` generates the icon (.png, .ico, or .bmp); used by installers.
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
    // Agent side: hooks for Claude, Codex, agy, and opencode, plus Claude's statusLine (run inside the session, headless).
    if args.get(1).map(String::as_str) == Some("hook") {
        std::process::exit(bridge::hook_cli(&args[2..]));
    }
    // API for agents: `nictalope split|send|read-screen|notify|list` (see docs/API.md).
    if let Some(cmd) = args.get(1).filter(|c| api::COMMANDS.contains(&c.as_str())) {
        std::process::exit(api::cli(cmd, &args[2..]));
    }
    if let Some(cmd) = args.get(1).filter(|c| api::MORE_COMMANDS.contains(&c.as_str())) {
        std::process::exit(api_tasks::cli(cmd, &args[2..]));
    }
    // `nictalope demo-agent`: the fake agent the welcome opens to show the flow in 30 seconds.
    if args.get(1).map(String::as_str) == Some(demo_agent::COMMAND) {
        std::process::exit(demo_agent::cli());
    }
    if args.get(1).map(String::as_str) == Some("statusline") {
        std::process::exit(bridge::statusline_cli());
    }
    // `nictalope secret set <name>` (reads the value from stdin), `secret list`, `secret rm <name>`.
    if args.get(1).map(String::as_str) == Some("secret") {
        std::process::exit(secret_cli(&args[2..]));
    }
    // `nictalope plugin list | add <path|url> [--yes] | approve <name> | revoke <name> | remove <name>`.
    if args.get(1).map(String::as_str) == Some("plugin") {
        std::process::exit(plugins::cli(&args[2..]));
    }
    // `nictalope schedule list | run <name>`: scheduled triggers (see schedule.rs).
    if args.get(1).map(String::as_str) == Some("schedule") {
        std::process::exit(schedule::cli(&args[2..]));
    }
    // `nictalope daemon run | list | kill <id> | stop`: PTY owner (see daemon.rs).
    if args.get(1).map(String::as_str) == Some("daemon") {
        std::process::exit(daemon::cli(&args[2..]));
    }
    // `nictalope checkpoints prune [--all] [--dry-run]`: retention of the checkpoint refs (see checkpoints.rs).
    if args.get(1).map(String::as_str) == Some("checkpoints") {
        std::process::exit(checkpoints::cli(&args[2..]));
    }
    if args.get(1).map(String::as_str) == Some("--version") {
        println!("nictalope {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    updates::cleanup_old_binary();
    // Flight logs: delete the old ones and keep the folder under its total cap.
    flight::sweep_in_background();
    scrub_host_agent_env();
    // TERM / COLORTERM for child processes.
    alacritty_terminal::tty::setup_env();

    // Migrate theme/pets from an older state.json before reading or creating config.toml.
    let _ = state::load();
    let cfg = config::load(None).unwrap_or_default();
    // Repos you stopped using still get their old checkpoint refs pruned.
    checkpoints::sweep_in_background(cfg.checkpoints.clone());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("nictalope")
        .with_app_id("nictalope")
        .with_inner_size([cfg.window.width, cfg.window.height])
        .with_drag_and_drop(true)
        .with_min_inner_size([480.0, 320.0]);
    if translucency::init(&cfg.window) {
        // Translucent background: the window must be created transparent (cannot be toggled at runtime).
        viewport = viewport.with_transparent(true);
    }
    if platform::IS_MAC {
        // macOS: content extends under the transparent titlebar (window buttons sit over the sidebar).
        viewport = viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
    }
    if let Some(pos) = std::env::var("NICTALOPE_WINDOW_POS").ok().as_deref().and_then(window_pos) {
        viewport = viewport.with_position(pos);
    }
    let options = eframe::NativeOptions {
        viewport: viewport.with_icon(std::sync::Arc::new(egui::IconData { rgba: pet::app_icon(256), width: 256, height: 256 })),
        ..Default::default()
    };
    eframe::run_native("nictalope", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// If nictalope is launched from inside a Claude Code session (e.g. `./nictalope` in its
/// terminal), it inherits internal markers and `claude` instances inside panes think they are
/// "child sessions": they skip saving transcripts (no tokens or resume) and don't set a title.
/// Clear them before spawning any shell. Anything in your .zshrc is reloaded per pane.
/// `NICTALOPE_WINDOW_POS=x,y`: where the window opens. `scripts/ui-smoke.sh` uses it to run
/// scenarios in parallel with each window shifted, because on macOS and X11 a fully covered window
/// stops painting and its capture would never be taken.
fn window_pos(v: &str) -> Option<[f32; 2]> {
    let (x, y) = v.split_once(',')?;
    Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
}

fn scrub_host_agent_env() {
    // Markers indicating "running inside a Claude session" must never reach panes: with them,
    // Claude inside a pane assumes it's a subprocess and does not persist its conversation.
    for k in ["CLAUDE_CODE_CHILD_SESSION", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT"] {
        // SAFETY: runs at the start of main, before spawning any threads.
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
        // SAFETY: runs at the start of main, before spawning any threads.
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

#[cfg(test)]
mod tests {
    use super::window_pos;

    #[test]
    fn window_pos_reads_x_and_y() {
        assert_eq!(window_pos("40,130"), Some([40.0, 130.0]));
        assert_eq!(window_pos(" 200 , 90 "), Some([200.0, 90.0]));
        assert_eq!(window_pos("40"), None);
        assert_eq!(window_pos("a,1"), None);
        assert_eq!(window_pos(""), None);
    }
}
