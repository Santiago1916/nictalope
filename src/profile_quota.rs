//! The last 5-hour and 7-day quota seen for each account profile, so the profile picker can say
//! which account has room before you open a session with it ("Personal 5 h 82 % · Trabajo 5 h 10 %").
//!
//! The numbers come from Claude's statusLine (`rate_limits`) of the Claude panes using that profile, and
//! are kept in `profile_quotas.json` (data folder, private) so they are there after a restart. A
//! window whose reset time already passed counts as empty.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What was last seen for one profile: (percent used, reset in Unix seconds) per window.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    pub five_hour: Option<(f64, i64)>,
    pub seven_day: Option<(f64, i64)>,
    /// When it was seen (Unix seconds).
    pub at: i64,
}

/// The key of a profile: its name, or empty for "no profile" (the system's account).
pub fn key(profile: Option<&str>) -> String {
    profile.unwrap_or("").to_string()
}

#[derive(Default)]
pub struct Quotas {
    map: BTreeMap<String, Seen>,
    dirty: bool,
}

impl Quotas {
    pub fn load_from(path: &Path) -> Self {
        let map = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Self { map, dirty: false }
    }

    pub fn save_to(&mut self, path: &Path) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.map) {
            crate::state::write_private(path, &json);
        }
    }

    /// Records what a pane of profile `key` reports; true if it changed.
    pub fn record(&mut self, key: &str, five_hour: Option<(f64, i64)>, seven_day: Option<(f64, i64)>, now: i64) -> bool {
        if five_hour.is_none() && seven_day.is_none() {
            return false;
        }
        let e = self.map.entry(key.to_string()).or_default();
        let next = Seen { five_hour: five_hour.or(e.five_hour), seven_day: seven_day.or(e.seven_day), at: now };
        // The time alone changing is not worth a write.
        let changed = next.five_hour != e.five_hour || next.seven_day != e.seven_day;
        *e = Seen { at: if changed { now } else { e.at }, ..next };
        self.dirty |= changed;
        changed
    }

    pub fn get(&self, key: &str) -> Option<&Seen> {
        self.map.get(key)
    }
}

/// One window as a pane reports it: (percent used, reset in Unix seconds).
pub type Window = Option<(f64, i64)>;

/// Folds what several panes report in one tick into one reading per profile, so the record does not
/// flip with the order the panes are visited: per window, the later reset wins (it is the current
/// window; an earlier one is stale), and on the same reset the higher percent (usage only grows).
pub fn merge(readings: impl IntoIterator<Item = (String, Window, Window)>) -> BTreeMap<String, (Window, Window)> {
    let mut out: BTreeMap<String, (Window, Window)> = BTreeMap::new();
    for (key, five, seven) in readings {
        let e = out.entry(key).or_default();
        *e = (fresher(e.0, five), fresher(e.1, seven));
    }
    out
}

fn fresher(a: Window, b: Window) -> Window {
    match (a, b) {
        (Some(x), Some(y)) => Some(if (y.1, y.0) > (x.1, x.0) { y } else { x }),
        _ => a.or(b),
    }
}

/// The percent of a window, 0 once its reset passed.
fn used(w: Option<(f64, i64)>, now: i64) -> Option<f64> {
    w.map(|(pct, reset)| if reset > 0 && reset <= now { 0.0 } else { pct })
}

pub fn label(s: &Seen, now: i64) -> String {
    let mut parts = Vec::new();
    if let Some(p) = used(s.five_hour, now) {
        parts.push(format!("5 h {} %", p.round() as i64));
    }
    if let Some(p) = used(s.seven_day, now) {
        parts.push(format!("7 d {} %", p.round() as i64));
    }
    parts.join(" · ")
}

/// The fuller of the two windows (to color the label: 80 % or more is a warning).
pub fn worst(s: &Seen, now: i64) -> f64 {
    used(s.five_hour, now).unwrap_or(0.0).max(used(s.seven_day, now).unwrap_or(0.0))
}

pub fn store_path() -> PathBuf {
    crate::paths::data_dir().join("profile_quotas.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_labels_and_forgets_a_window_once_it_resets() {
        let mut q = Quotas::default();
        assert!(q.record("Personal", Some((42.4, 2000)), Some((18.0, 9000)), 1000));
        assert!(!q.record("Personal", Some((42.4, 2000)), None, 1100), "same numbers: no write");
        assert_eq!(label(q.get("Personal").unwrap(), 1500), "5 h 42 % · 7 d 18 %");
        assert_eq!(label(q.get("Personal").unwrap(), 2500), "5 h 0 % · 7 d 18 %");
        assert_eq!(worst(q.get("Personal").unwrap(), 1500), 42.4);
        assert_eq!(q.get("Trabajo"), None);
        assert!(!q.record("Trabajo", None, None, 1));
        assert_eq!(key(None), "");
    }

    #[test]
    fn panes_of_one_profile_do_not_flip_the_record() {
        let a = ("Personal".to_string(), Some((40.0, 2000)), Some((10.0, 9000)));
        let b = ("Personal".to_string(), Some((15.0, 1500)), Some((12.0, 9000)));
        let ab = merge([a.clone(), b.clone()]);
        assert_eq!(ab, merge([b, a]), "the order the panes are visited does not matter");
        assert_eq!(ab["Personal"], (Some((40.0, 2000)), Some((12.0, 9000))));
        let mut q = Quotas::default();
        for tick in 0..3 {
            let changed = ab.iter().any(|(k, (f, s))| q.record(k, *f, *s, 1000 + tick));
            assert_eq!(changed, tick == 0, "tick {tick}");
        }
        assert_eq!(q.get("Personal").unwrap().at, 1000);
        assert_eq!(fresher(None, Some((1.0, 1))), Some((1.0, 1)));
    }

    #[test]
    fn round_trips_on_disk() {
        let p = std::env::temp_dir().join(format!("nictalope-quotas-{}.json", std::process::id()));
        let mut q = Quotas::default();
        q.record("", Some((90.0, 5)), None, 1);
        q.save_to(&p);
        let back = Quotas::load_from(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(back.get(""), Some(&Seen { five_hour: Some((90.0, 5)), seven_day: None, at: 1 }));
    }
}
