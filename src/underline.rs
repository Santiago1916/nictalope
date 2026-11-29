//! Estilos de subrayado (SGR 4:1 a 4:5): simple, doble, ondulado, punteado y rayado.
//! Los editores y los LSP los usan para errores y avisos (`\e[4:3m` + color con `\e[58:...m`).

use alacritty_terminal::term::cell::Flags;
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Single,
    Double,
    Curl,
    Dotted,
    Dashed,
}

impl Style {
    /// El estilo de una celda (`None` si no está subrayada).
    pub fn of(flags: Flags) -> Option<Self> {
        Some(if flags.contains(Flags::UNDERCURL) {
            Self::Curl
        } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
            Self::Double
        } else if flags.contains(Flags::DOTTED_UNDERLINE) {
            Self::Dotted
        } else if flags.contains(Flags::DASHED_UNDERLINE) {
            Self::Dashed
        } else if flags.contains(Flags::UNDERLINE) {
            Self::Single
        } else {
            return None;
        })
    }
}

/// Puntos de la onda entre `x0` y `x1`. La fase sale de `origin` (el borde del panel) y el largo
/// de onda es el ancho de la celda, así que las celdas vecinas empalman sin saltos.
pub fn curl_points(x0: f32, x1: f32, mid: f32, amp: f32, wave: f32, origin: f32) -> Vec<Pos2> {
    let wave = wave.max(2.0);
    let steps = (((x1 - x0) / 1.0).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let x = x0 + (x1 - x0) * i as f32 / steps as f32;
            let phase = (x - origin) / wave * std::f32::consts::TAU;
            pos2(x, mid - amp * phase.sin())
        })
        .collect()
}

/// Tramos `[a, b]` que se pintan en el rayado (o en el punteado), alineados a `origin`.
pub fn segments(x0: f32, x1: f32, on: f32, period: f32, origin: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    if period <= 0.0 || x1 <= x0 {
        return out;
    }
    let mut start = origin + ((x0 - origin) / period).floor() * period;
    while start < x1 {
        let (a, b) = (start.max(x0), (start + on).min(x1));
        if b > a {
            out.push((a, b));
        }
        start += period;
    }
    out
}

/// Pinta el subrayado de una celda que ocupa `x0..x1`, con el borde de abajo en `bottom`.
#[allow(clippy::too_many_arguments)]
pub fn paint(painter: &Painter, style: Style, x0: f32, x1: f32, bottom: f32, cell_w: f32, origin: f32, color: Color32) {
    let stroke = Stroke::new(1.0, color);
    let y = bottom - 2.0;
    match style {
        Style::Single => {
            painter.hline(x0..=x1, y, stroke);
        }
        Style::Double => {
            painter.hline(x0..=x1, y, stroke);
            painter.hline(x0..=x1, y - 2.5, stroke);
        }
        Style::Curl => {
            let amp = 1.5;
            painter.add(Shape::line(curl_points(x0, x1, y - amp + 0.5, amp, cell_w, origin), stroke));
        }
        Style::Dotted => {
            for (a, _) in segments(x0, x1, 1.0, 2.0, origin) {
                painter.rect_filled(Rect::from_min_size(pos2(a, y - 0.5), vec2(1.0, 1.0)), 0.0, color);
            }
        }
        Style::Dashed => {
            for (a, b) in segments(x0, x1, cell_w * 0.5, cell_w * 0.75, origin) {
                painter.hline(a..=b, y, stroke);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_from_flags() {
        assert_eq!(Style::of(Flags::UNDERCURL), Some(Style::Curl));
        assert_eq!(Style::of(Flags::DOUBLE_UNDERLINE | Flags::BOLD), Some(Style::Double));
        assert_eq!(Style::of(Flags::DOTTED_UNDERLINE), Some(Style::Dotted));
        assert_eq!(Style::of(Flags::DASHED_UNDERLINE), Some(Style::Dashed));
        assert_eq!(Style::of(Flags::UNDERLINE), Some(Style::Single));
        assert_eq!(Style::of(Flags::BOLD), None);
    }

    #[test]
    fn curl_joins_between_cells() {
        // Fin de una celda y comienzo de la siguiente: el mismo punto.
        let a = curl_points(10.0, 18.0, 5.0, 1.5, 8.0, 2.0);
        let b = curl_points(18.0, 26.0, 5.0, 1.5, 8.0, 2.0);
        let (end, start) = (a.last().unwrap(), b.first().unwrap());
        assert!((end.x - start.x).abs() < 1e-4 && (end.y - start.y).abs() < 1e-3);
        // Sube y baja dentro de la amplitud.
        assert!(a.iter().all(|p| (p.y - 5.0).abs() <= 1.5 + 1e-4));
        assert!(a.iter().any(|p| p.y < 4.0) && a.iter().any(|p| p.y > 6.0));
    }

    #[test]
    fn dashes_are_aligned_to_the_origin() {
        assert_eq!(segments(0.0, 8.0, 2.0, 4.0, 0.0), vec![(0.0, 2.0), (4.0, 6.0)]);
        // Una celda que empieza a mitad de un tramo lo continúa.
        assert_eq!(segments(5.0, 9.0, 2.0, 4.0, 0.0), vec![(5.0, 6.0), (8.0, 9.0)]);
        assert!(segments(3.0, 3.0, 1.0, 2.0, 0.0).is_empty());
    }
}
