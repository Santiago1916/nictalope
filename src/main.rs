use eframe::egui;

mod app;
mod config;
mod keys;
mod layout;
mod pane;
mod pet;
mod profiles;
mod sessions;
mod state;
mod themes;
mod tips;
mod updates;

fn main() -> eframe::Result {
    // `nictalope --export-icon icono.bmp 1024` genera el ícono (lo usa scripts/bundle.sh).
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--export-icon") {
        let path = args.get(2).cloned().unwrap_or_else(|| "icon.bmp".into());
        let n: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1024);
        let rgba = pet::app_icon(n);
        let img = egui::ColorImage::from_rgba_unmultiplied([n as usize, n as usize], &rgba);
        app::write_bmp(std::path::Path::new(&path), &img).expect("no se pudo escribir el ícono");
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("--version") {
        println!("nictalope {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // TERM / COLORTERM para los procesos hijos.
    alacritty_terminal::tty::setup_env();

    let cfg = config::load(None).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("nictalope")
            .with_inner_size([cfg.window.width, cfg.window.height])
            .with_min_inner_size([480.0, 320.0])
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_icon(std::sync::Arc::new(egui::IconData { rgba: pet::app_icon(256), width: 256, height: 256 })),
        ..Default::default()
    };
    eframe::run_native("nictalope", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
