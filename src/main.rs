use eframe::egui;

mod app;
mod config;
mod keys;
mod layout;
mod pane;
mod sessions;
mod state;
mod themes;

fn main() -> eframe::Result {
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
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native("nictalope", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
