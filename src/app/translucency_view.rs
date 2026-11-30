//! Ventana translúcida: el desenfoque (macOS y Windows 11) y el aviso de reinicio (la lógica está en
//! translucency.rs).

use super::*;
use crate::translucency;

impl App {
    /// Pone o quita el desenfoque según la config; con la ventana opaca no hace nada.
    pub(super) fn window_fx(&self, frame: &eframe::Frame) {
        if !translucency::window_transparent() {
            return;
        }
        let backdrop = translucency::Backdrop::parse(&self.cfg.window.backdrop);
        translucency::set_blur(frame, self.cfg.window.blur, backdrop, luminance(self.theme.bg) <= 0.5);
        self.demo_backdrop();
    }

    /// Gancho de demo: `NICTALOPE_DEMO_BACKDROP=1` abre detrás de la ventana otra de colores fuertes,
    /// para ver la transparencia en una captura (sirve aunque Stage Manager esconda las demás apps).
    fn demo_backdrop(&self) {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ON.get_or_init(|| std::env::var_os("NICTALOPE_DEMO_BACKDROP").is_some()) {
            return;
        }
        let Some(r) = self.ctx.input(|i| i.viewport().outer_rect) else { return };
        let r = r.expand(80.0);
        let builder = egui::ViewportBuilder::default()
            .with_title("nictalope backdrop")
            .with_position(r.min)
            .with_inner_size(r.size())
            .with_decorations(false)
            .with_transparent(false)
            .with_active(false)
            .with_window_level(egui::WindowLevel::AlwaysOnBottom);
        self.ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("demo-backdrop"), builder, |ui, _| {
            let rect = ui.max_rect();
            let p = ui.painter();
            let colors = [
                Color32::from_rgb(240, 60, 60),
                Color32::from_rgb(250, 200, 40),
                Color32::from_rgb(60, 200, 90),
                Color32::from_rgb(40, 160, 240),
                Color32::from_rgb(170, 80, 230),
                Color32::from_rgb(250, 120, 200),
            ];
            let w = 90.0;
            let mut x = rect.left();
            let mut i = 0;
            while x < rect.right() {
                p.rect_filled(
                    Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(x + w, rect.bottom())),
                    0.0,
                    colors[i % 6],
                );
                x += w;
                i += 1;
            }
            p.circle_filled(rect.left_top() + vec2(rect.width() * 0.35, rect.height() * 0.35), 160.0, Color32::WHITE);
            p.circle_filled(rect.left_top() + vec2(rect.width() * 0.7, rect.height() * 0.6), 190.0, Color32::BLACK);
        });
    }

    /// Al recargar la config: si ahora pide transparencia y la ventana nació opaca, avisa que hay que reiniciar.
    pub(super) fn translucency_reload(&mut self, new: &Config) {
        if translucency::needs_restart(&self.cfg.window, &new.window, translucency::window_transparent()) {
            self.toast(t("toast.translucency_restart"));
        }
    }
}
