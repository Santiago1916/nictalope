//! Kinds of notification (approval, done, error, info), each with the color the user picks in
//! `[notify]`, and the notifications' pet. The desktop notification carries a thumbnail with the pet
//! on a circle of the kind's color (macOS; the system does not let an app color the notification
//! itself), and the app's toasts use the same color and pet.

use std::sync::RwLock;

use eframe::egui::Color32;

use crate::config::{Config, hex};
use crate::osc_notify::NotifyConfig;
use crate::pet::{self, Species};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// An agent needs you: a permission, a diff to accept, a held budget.
    Approval,
    /// Something finished well: an agent's turn, a long command, every attempt.
    Done,
    /// Something went wrong: a failed command or verification, a stuck agent, a spent budget.
    Error,
    /// Everything else: quotas, programs' own notifications, `nictalope notify`.
    Info,
}

/// Factory colors, in the order of [`Kind::ALL`]: yellow, green, red and blue.
pub const DEFAULT_COLORS: [&str; 4] = ["#e3b341", "#3fb950", "#f85149", "#58a6ff"];

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Approval, Kind::Done, Kind::Error, Kind::Info];

    fn index(self) -> usize {
        self as usize
    }

    /// i18n key of its name (Settings › Notifications).
    pub fn label_key(self) -> &'static str {
        match self {
            Kind::Approval => "notice.approval",
            Kind::Done => "notice.done",
            Kind::Error => "notice.error",
            Kind::Info => "notice.info",
        }
    }

    /// i18n key of what it covers.
    pub fn hint_key(self) -> &'static str {
        match self {
            Kind::Approval => "notice.approval_hint",
            Kind::Done => "notice.done_hint",
            Kind::Error => "notice.error_hint",
            Kind::Info => "notice.info_hint",
        }
    }

    /// Its color as written in `[notify]` (`color_approval`, `color_done`…).
    pub fn color_hex(self, n: &NotifyConfig) -> &str {
        match self {
            Kind::Approval => &n.color_approval,
            Kind::Done => &n.color_done,
            Kind::Error => &n.color_error,
            Kind::Info => &n.color_info,
        }
    }

    pub fn color(self, n: &NotifyConfig) -> Color32 {
        hex(self.color_hex(n))
    }
}

/// The notifications' pet (`[notify] pet`): empty is the sidebar's (the first of `[pet] kinds`, none
/// with pets off), `"none"` is none, and anything else names a built-in or `[[pet.custom]]` pet.
pub fn pet_for(cfg: &Config) -> Option<Species> {
    match cfg.notify.pet.trim() {
        "none" => None,
        "" if !cfg.pet.enabled => None,
        "" => pet::resolve(&cfg.pet.kinds, &cfg.pet.custom).into_iter().next(),
        name => pet::resolve(&[name.to_string()], &cfg.pet.custom).into_iter().next(),
    }
}

/// Side of the thumbnail, in pixels.
const BADGE: u32 = 128;

/// The thumbnail of each kind as PNG, for the current config. Read by any thread that notifies.
static BADGES: RwLock<Option<[Vec<u8>; 4]>> = RwLock::new(None);

/// Renders the thumbnails for `cfg`. Called at startup and whenever the config is reloaded.
pub fn set_style(cfg: &Config) {
    let pet = pet_for(cfg);
    let badges = Kind::ALL.map(|k| crate::image::png(BADGE, BADGE, &badge_rgba(pet.as_ref(), k.color(&cfg.notify), BADGE)));
    if let Ok(mut b) = BADGES.write() {
        *b = Some(badges);
    }
}

/// The thumbnail for a notification of this kind, as PNG (none before [`set_style`]).
pub fn badge_png(kind: Kind) -> Option<Vec<u8>> {
    BADGES.read().ok()?.as_ref().map(|b| b[kind.index()].clone())
}

/// A circle of `color` with the pet in the middle, `n`×`n` RGBA. The pet is scaled by whole pixels
/// so the pixel art stays sharp; the circle's edge is anti-aliased.
pub fn badge_rgba(pet: Option<&Species>, color: Color32, n: u32) -> Vec<u8> {
    let nf = n as f32;
    let (center, radius) = (nf / 2.0, nf / 2.0 - 1.0);
    let sprite = pet.map(|p| p.still_pixels()).filter(|(w, h, _)| *w > 0 && *h > 0);
    let (scale, ox, oy) = match &sprite {
        Some((w, h, _)) => {
            let s = (nf * 0.62 / (*w.max(h) as f32)).floor().max(1.0);
            (s, (nf - *w as f32 * s) / 2.0, (nf - *h as f32 * s) / 2.0)
        }
        None => (1.0, 0.0, 0.0),
    };
    let mut out = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let alpha = (radius + 0.5 - (fx - center).hypot(fy - center)).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let mut px = color;
            if let Some((w, h, pixels)) = &sprite {
                let (sx, sy) = ((fx - ox) / scale, (fy - oy) / scale);
                if sx >= 0.0
                    && sy >= 0.0
                    && (sx as usize) < *w
                    && (sy as usize) < *h
                    && let Some(p) = pixels[sy as usize * w + sx as usize]
                {
                    px = p;
                }
            }
            let i = ((y * n + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&[px.r(), px.g(), px.b(), (alpha * 255.0) as u8]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rgba: &[u8], n: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * n + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn badge_is_a_colored_circle_with_the_pet_inside() {
        let n = 64;
        let red = Color32::from_rgb(200, 10, 10);
        let plain = badge_rgba(None, red, n);
        assert_eq!(at(&plain, n, 0, 0)[3], 0, "the corners are transparent");
        assert_eq!(at(&plain, n, n / 2, n / 2), [200, 10, 10, 255]);
        let owl = pet::builtin("buho").expect("buho");
        let with_pet = badge_rgba(Some(&owl), red, n);
        assert_eq!(at(&with_pet, n, 0, 0)[3], 0);
        // Near the edge there is only the color; somewhere inside, the pet covers it.
        assert_eq!(at(&with_pet, n, n / 2, 2), [200, 10, 10, 255]);
        let covered = (0..n * n).filter(|i| at(&with_pet, n, i % n, i / n)[..3] != [200, 10, 10]).count();
        assert!(covered > 100, "the pet is drawn ({covered} pixels)");
    }

    #[test]
    fn notification_pet_follows_the_config() {
        let mut cfg = Config::default();
        cfg.pet.enabled = true;
        cfg.pet.kinds = vec!["gato".into(), "buho".into()];
        assert_eq!(pet_for(&cfg).map(|p| p.name), Some("gato".into()), "empty = the sidebar's first pet");
        cfg.notify.pet = "zorro".into();
        assert_eq!(pet_for(&cfg).map(|p| p.name), Some("zorro".into()));
        cfg.notify.pet = "none".into();
        assert!(pet_for(&cfg).is_none());
        cfg.notify.pet = String::new();
        cfg.pet.enabled = false;
        assert!(pet_for(&cfg).is_none(), "pets off and no pet chosen for notifications");
        cfg.notify.pet = "no-existe".into();
        assert!(pet_for(&cfg).is_none());
    }

    #[test]
    fn default_colors_are_yellow_green_red_blue() {
        let n = NotifyConfig::default();
        let got: Vec<&str> = Kind::ALL.iter().map(|k| k.color_hex(&n)).collect();
        assert_eq!(got, DEFAULT_COLORS);
    }
}
