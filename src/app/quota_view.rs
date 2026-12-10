//! The quota of each account profile in the window: remembered from its panes, shown next to each
//! profile in "New session" and in "Open with another profile" on a card. Logic in `profile_quota.rs`.

use super::*;
use crate::profile_quota::{self, Quotas};

/// How often the panes' quotas are read into the per-profile record.
const EVERY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct QuotaSide {
    quotas: Option<Quotas>,
    last: Option<Instant>,
}

impl App {
    /// Reads the quotas the panes report into their profile's record (and saves it when it changed).
    pub(super) fn tick_quotas(&mut self) {
        if self.quota.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        self.quota.last = Some(Instant::now());
        let now = unix_now();
        let mut seen = Vec::new();
        for (id, p) in &self.panes {
            // Only Claude's statusLine reports the account's quota (a Codex pane fills the same
            // fields with its own windows).
            let proc = self.procs.get(id);
            if proc.and_then(|x| x.agent) != Some("claude") {
                continue;
            }
            let Some(q) = p.hook.as_ref().map(|h| &h.quota) else { continue };
            if q.five_hour.is_none() && q.seven_day.is_none() {
                continue;
            }
            let cwd = proc.and_then(|x| x.cwd.as_deref());
            let name = p.profile.clone().or_else(|| crate::profiles::for_cwd(&self.cfg, cwd).map(|p| p.name.clone()));
            seen.push((profile_quota::key(name.as_deref()), q.five_hour, q.seven_day));
        }
        let quotas = self.quota.quotas.get_or_insert_with(|| Quotas::load_from(&profile_quota::store_path()));
        // Several panes of one profile: one reading per tick, whatever order they come in.
        for (key, (five, seven)) in profile_quota::merge(seen) {
            quotas.record(&key, five, seven, now);
        }
        quotas.save_to(&profile_quota::store_path());
    }

    /// A profile's last known quota ("5 h 42 % · 7 d 18 %") and whether it is nearly used up.
    pub(super) fn profile_quota(&self, name: &str) -> Option<(String, bool)> {
        let q = self.quota.quotas.as_ref()?.get(&profile_quota::key(Some(name)))?;
        let now = unix_now();
        Some((profile_quota::label(q, now), profile_quota::worst(q, now) >= 80.0))
    }

    /// A profile entry for a menu: its dot and name in its color, and its quota if known.
    pub(super) fn profile_entry(&self, ui: &mut egui::Ui, p: &crate::config::Profile) -> bool {
        let color = p.color.as_deref().map(hex).unwrap_or(self.ui.accent);
        let mut job = egui::text::LayoutJob::default();
        job.append(&format!("● {}", p.name), 0.0, egui::TextFormat { color, ..Default::default() });
        if let Some((label, full)) = self.profile_quota(&p.name) {
            let c = if full { self.kit().warn } else { self.ui.muted };
            job.append(
                &format!("   {label}"),
                0.0,
                egui::TextFormat { color: c, font_id: FontId::proportional(ui_kit::TEXT_SMALL), ..Default::default() },
            );
        }
        ui.button(job).on_hover_text(t("quota.hint")).clicked()
    }

    /// "Open with another profile ›" on a card: a new session in the same folder, same agent, with
    /// the other account (the conversation does not move: its transcript lives with the account).
    pub(super) fn switch_profile_menu(&self, ui: &mut egui::Ui, id: PaneId) -> Option<(PaneId, String)> {
        if self.cfg.profiles.len() < 2 {
            return None;
        }
        let current = self.panes.get(&id).and_then(|p| p.profile.clone());
        let mut pick = None;
        ui.menu_button(t("quota.switch"), |ui| {
            kit_hint(ui, self.ui.muted, t("quota.switch_hint"));
            for p in self.cfg.profiles.iter().filter(|p| Some(&p.name) != current.as_ref()) {
                if self.profile_entry(ui, p) {
                    pick = Some((id, p.name.clone()));
                    ui.close();
                }
            }
        });
        pick
    }

    /// Opens the pane's folder and agent in a new tab with `profile`.
    pub(super) fn open_with_profile(&mut self, id: PaneId, profile: String) {
        let proc = self.procs.get(&id);
        let cwd = proc.and_then(|x| x.cwd.clone());
        let command = proc.and_then(|x| x.agent).map(agent_command);
        self.new_tab_in(cwd, command, Some(profile));
    }
}

/// The command that opens an agent detected as `kind`.
fn agent_command(kind: &str) -> &str {
    match kind {
        "cursor" => "cursor-agent",
        "kiro" => "kiro-cli",
        "continue" => "cn",
        k => crate::sessions::AGENTS.iter().find(|(_, k2)| *k2 == k).map(|(bin, _)| *bin).unwrap_or(k),
    }
}

fn kit_hint(ui: &mut egui::Ui, color: Color32, text: &str) {
    ui.label(RichText::new(text).size(ui_kit::TEXT_SMALL).color(color));
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
