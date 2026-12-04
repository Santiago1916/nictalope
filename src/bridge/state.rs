//! Per-pane agent state driven by hook events, and the side effects the app has to run.
//!
//! [`HookState::apply`] is the whole state machine: it updates the pane's state for one
//! [`Hook`] and returns the [`Effect`]s that need the rest of the app (toasts, the approvals tray,
//! git, voice, the budget…). It touches no window, thread or file, so it is tested here without
//! egui; `app/bridge_view.rs` only runs the effects, in order.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::event::{Hook, HookEvent, Notice, Permission, UsageTokens};
use crate::metrics::{PriceConfig, Tokens};

/// What the hooks say about the agent session in a pane.
#[derive(Clone, Debug, Default)]
pub struct HookState {
    /// Between `UserPromptSubmit` and `Stop`.
    pub working: bool,
    pub needs_permission: bool,
    /// (id, subject, completed).
    pub tasks: Vec<(String, String, bool)>,
    /// Running subagents (their type).
    pub subagents: Vec<String>,
    /// Files edited in this session (the last 300).
    pub files: Vec<String>,
    /// Repo and commit when the session started: the base of the change review.
    pub base: Option<(PathBuf, String)>,
    /// The conversation transcript (for the markdown reader).
    pub transcript: Option<PathBuf>,
    pub last_message: Option<String>,
    pub compacting: bool,
    pub quota: Quota,
    pub usage: AgentUsageState,
}

/// Token accumulator for the live session of agents other than Claude (`AgentUsage`).
#[derive(Clone, Debug, Default)]
pub struct AgentUsageState {
    pub session_id: Option<String>,
    /// Last running total read from the transcript or the plugin (`snapshot`).
    pub snapshot: Tokens,
    /// Running total before the first live delta (a resumed session).
    pub base: Tokens,
    /// Responses already added by a live delta (`response_id` / `request_id`).
    pub seen: HashSet<String>,
    pub deltas: Tokens,
}

impl AgentUsageState {
    /// Resets the accumulator when another session starts in the same pane.
    pub fn ensure_session(&mut self, sid: Option<&str>) -> bool {
        let Some(s) = sid.filter(|s| !s.is_empty()) else { return false };
        if self.session_id.as_deref() == Some(s) {
            return false;
        }
        *self = Self { session_id: Some(s.to_string()), ..Default::default() };
        true
    }

    pub fn effective(&self) -> Tokens {
        let mut live = self.base;
        live.add(&self.deltas);
        if live.total() > self.snapshot.total() { live } else { self.snapshot }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Quota {
    pub model: Option<String>,
    pub cost_usd: Option<f64>,
    pub total_tokens: Option<u64>,
    pub context_tokens: Option<u64>,
    pub context_pct: Option<f64>,
    /// (percent used, reset time in Unix seconds).
    pub five_hour: Option<(f64, i64)>,
    pub seven_day: Option<(f64, i64)>,
}

/// Delta reports remembered per session to drop retries; past this, every delta counts.
const MAX_SEEN: usize = 4096;
/// Edited files remembered per session (for clash detection and the review).
const MAX_FILES: usize = 300;
/// Subagent name when the event does not say which one.
const UNKNOWN_SUBAGENT: &str = "subagente";

/// Something the app has to do after a hook event updated the pane's state.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// The session started with no review base yet: record the repo and HEAD of `cwd` (runs git).
    CaptureReviewBase { cwd: String },
    /// `AgentUsage` reported a new session: the pane adopts its id.
    AdoptSession(String),
    /// The agent edited this file: warn if another agent edited it in this run.
    FileEdited(String),
    /// The agent asks for permission: approvals tray, notifications and voice, or let it through.
    PermissionRequested(Permission),
    /// Cost or rate limits changed: rate-limit warnings and the budget.
    QuotaObserved { session: Option<String>, cost: Option<f64>, five_hour: Option<(f64, i64)>, seven_day: Option<(f64, i64)> },
    /// A turn started: checkpoint the worktree.
    TurnStarted,
    /// The agent stopped with a non-blank reply (voice reads it).
    AgentReplied(String),
    /// The agent stopped: the next queued prompt, attempts and verification. `cwd` if non-empty.
    AgentStopped { cwd: Option<PathBuf> },
}

impl HookState {
    /// Applies one event and returns what the app still has to do, in order. `prices` are the
    /// user's custom model prices (`[metrics.prices]`), to estimate cost from tokens.
    pub fn apply(&mut self, hook: &Hook, prices: &HashMap<String, PriceConfig>) -> Vec<Effect> {
        let mut fx = Vec::new();
        if let Some(t) = &hook.transcript {
            self.transcript = Some(t.clone());
        }
        match &hook.event {
            HookEvent::SessionStart { .. } => {
                self.working = false;
                // The review base is the commit at startup; it does not move when the session resumes.
                if self.base.is_none()
                    && let Some(cwd) = &hook.cwd
                {
                    fx.push(Effect::CaptureReviewBase { cwd: cwd.clone() });
                }
            }
            HookEvent::UserPromptSubmit => {
                self.working = true;
                self.needs_permission = false;
                fx.push(Effect::TurnStarted);
            }
            HookEvent::Stop { last_message } => {
                self.working = false;
                self.needs_permission = false;
                self.subagents.clear();
                self.last_message = last_message.clone();
                if let Some(msg) = last_message.as_deref().filter(|m| !m.trim().is_empty()) {
                    fx.push(Effect::AgentReplied(msg.to_string()));
                }
                let cwd = hook.cwd.as_deref().filter(|c| !c.is_empty()).map(PathBuf::from);
                fx.push(Effect::AgentStopped { cwd });
            }
            HookEvent::Notification(Notice::PermissionPrompt) => self.needs_permission = true,
            HookEvent::Notification(Notice::Idle) => self.working = false,
            HookEvent::Notification(Notice::Other) => {}
            HookEvent::SubagentStart { agent_type } => {
                self.subagents.push(agent_type.as_deref().unwrap_or(UNKNOWN_SUBAGENT).to_string());
            }
            HookEvent::SubagentStop { agent_type } => {
                // The one of that type, or else the oldest (agents that do not say which one ended).
                let kind = agent_type.as_deref().unwrap_or("");
                let found = self.subagents.iter().position(|a| a == kind);
                if let Some(i) = found.or(if self.subagents.is_empty() { None } else { Some(0) }) {
                    self.subagents.remove(i);
                }
            }
            HookEvent::TaskCreated { id, subject } => {
                self.tasks.retain(|(t, _, _)| t != id);
                self.tasks.push((id.clone(), subject.clone(), false));
            }
            HookEvent::TaskCompleted { id } => {
                if let Some(t) = self.tasks.iter_mut().find(|(t, _, _)| t == id) {
                    t.2 = true;
                }
            }
            HookEvent::PreCompact => self.compacting = true,
            HookEvent::PostCompact => self.compacting = false,
            HookEvent::PostToolUse(tool) => {
                if let Some(f) = &tool.file {
                    if !self.files.contains(f) {
                        self.files.push(f.clone());
                        if self.files.len() > MAX_FILES {
                            self.files.remove(0);
                        }
                    }
                    fx.push(Effect::FileEdited(f.clone()));
                }
            }
            HookEvent::PermissionRequest(req) => {
                self.needs_permission = true;
                fx.push(Effect::PermissionRequested(req.clone()));
            }
            HookEvent::StatusLine(s) => {
                let q = &mut self.quota;
                q.model = s.model.clone();
                q.cost_usd = s.cost_usd;
                q.context_pct = s.context_pct;
                q.five_hour = s.five_hour;
                q.seven_day = s.seven_day;
                fx.push(self.quota_observed(hook));
            }
            HookEvent::AgentUsage(u) => {
                let sid = hook.session_id.as_deref();
                if self.usage.ensure_session(sid) {
                    self.quota = Quota::default();
                    if let Some(s) = sid {
                        fx.push(Effect::AdoptSession(s.to_string()));
                    }
                }
                let usage = &mut self.usage;
                match &u.tokens {
                    UsageTokens::Delta { key, tokens } => {
                        if key.is_empty() || (usage.seen.len() < MAX_SEEN && usage.seen.insert(key.clone())) {
                            usage.deltas.add(tokens);
                        }
                    }
                    UsageTokens::Snapshot(Some(snap)) => {
                        if usage.seen.is_empty() && usage.base.total() == 0 {
                            usage.base = *snap;
                        }
                        usage.snapshot = *snap;
                    }
                    UsageTokens::Snapshot(None) => {}
                }
                let q = &mut self.quota;
                if let Some(m) = &u.model {
                    q.model = Some(m.clone());
                }
                let eff = self.usage.effective();
                let reported = u.total_tokens.map(|t| t.max(eff.total()));
                if let Some(tot) = reported.or_else(|| (eff.total() > 0).then_some(eff.total())) {
                    q.total_tokens = Some(q.total_tokens.unwrap_or(0).max(tot));
                }
                if let Some(ctx) = u.context_tokens {
                    q.context_tokens = Some(ctx);
                    if let Some(win) = u.context_window.filter(|&w| w > 0) {
                        q.context_pct = Some(ctx as f64 / win as f64 * 100.0);
                    }
                }
                if let Some(c) = u.cost_usd {
                    q.cost_usd = Some(c);
                } else if eff.total() > 0
                    && let Some(price) = q.model.as_deref().and_then(|m| crate::metrics::price_for(m, prices))
                {
                    q.cost_usd = Some(eff.cost(&price));
                }
                if let Some(w) = u.five_hour {
                    q.five_hour = Some(w);
                }
                if let Some(w) = u.seven_day {
                    q.seven_day = Some(w);
                }
                fx.push(self.quota_observed(hook));
            }
            HookEvent::Other => {}
        }
        fx
    }

    fn quota_observed(&self, hook: &Hook) -> Effect {
        let q = &self.quota;
        Effect::QuotaObserved {
            session: hook.session_id.clone(),
            cost: q.cost_usd,
            five_hour: q.five_hour,
            seven_day: q.seven_day,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::agent_bridge::{AgentBridge, Agy, Codex, OpenCode};

    /// Feeds Claude-vocabulary events to a fresh state and collects every effect.
    fn run(state: &mut HookState, events: &[(&str, Value)]) -> Vec<Effect> {
        events.iter().flat_map(|(name, pay)| state.apply(&Hook::parse(name, pay), &HashMap::new())).collect()
    }

    /// Feeds native events through an agent adapter first, as `nictalope hook --agent <x>` does.
    fn run_native(state: &mut HookState, adapter: &dyn AgentBridge, events: &[(&str, Value)]) -> Vec<Effect> {
        let translated: Vec<(String, Value)> =
            events.iter().flat_map(|(name, pay)| adapter.translate(name, pay.clone())).map(|o| (o.event, o.payload)).collect();
        let borrowed: Vec<(&str, Value)> = translated.iter().map(|(n, p)| (n.as_str(), p.clone())).collect();
        run(state, &borrowed)
    }

    // ---- Claude Code (fields as documented for each hook)

    #[test]
    fn claude_turn_from_start_to_stop() {
        let mut s = HookState::default();
        let fx = run(
            &mut s,
            &[(
                "SessionStart",
                json!({"session_id": "abc123", "transcript_path": "/Users/ana/.claude/projects/-w/abc123.jsonl",
                    "cwd": "/w", "hook_event_name": "SessionStart", "source": "startup"}),
            )],
        );
        assert_eq!(fx, vec![Effect::CaptureReviewBase { cwd: "/w".into() }]);
        assert_eq!(s.transcript, Some(PathBuf::from("/Users/ana/.claude/projects/-w/abc123.jsonl")));
        assert!(!s.working);

        let fx = run(
            &mut s,
            &[(
                "UserPromptSubmit",
                json!({"session_id": "abc123", "cwd": "/w", "hook_event_name": "UserPromptSubmit", "prompt": "Arregla el test"}),
            )],
        );
        assert_eq!(fx, vec![Effect::TurnStarted]);
        assert!(s.working);

        let fx = run(
            &mut s,
            &[(
                "Stop",
                json!({"session_id": "abc123", "cwd": "/w", "hook_event_name": "Stop", "stop_hook_active": false,
                    "last_assistant_message": "Listo."}),
            )],
        );
        assert_eq!(fx, vec![Effect::AgentReplied("Listo.".into()), Effect::AgentStopped { cwd: Some(PathBuf::from("/w")) }]);
        assert!(!s.working);
        assert_eq!(s.last_message.as_deref(), Some("Listo."));
    }

    #[test]
    fn the_review_base_is_taken_once() {
        let mut s = HookState { base: Some((PathBuf::from("/w"), "abc".into())), ..Default::default() };
        assert!(run(&mut s, &[("SessionStart", json!({"cwd": "/w", "source": "resume"}))]).is_empty());
        // No folder: nothing to capture.
        assert!(run(&mut HookState::default(), &[("SessionStart", json!({}))]).is_empty());
    }

    #[test]
    fn a_blank_reply_is_not_read_aloud_and_an_empty_cwd_is_none() {
        let mut s = HookState::default();
        let fx = run(&mut s, &[("Stop", json!({"cwd": "", "last_assistant_message": "  \n"}))]);
        assert_eq!(fx, vec![Effect::AgentStopped { cwd: None }]);
        assert_eq!(s.last_message.as_deref(), Some("  \n"));
    }

    #[test]
    fn permission_flags_clear_on_a_new_turn_or_stop() {
        let mut s = HookState::default();
        let perm = json!({"session_id": "abc123", "cwd": "/w", "hook_event_name": "PermissionRequest", "tool_name": "Bash",
            "tool_input": {"command": "rm -rf target"}, "permission_suggestions": []});
        let fx = run(&mut s, &[("PermissionRequest", perm)]);
        let [Effect::PermissionRequested(req)] = &fx[..] else { panic!("{fx:?}") };
        assert_eq!((req.tool.as_str(), req.summary.as_str()), ("Bash", "rm -rf target"));
        assert!(s.needs_permission);
        run(&mut s, &[("UserPromptSubmit", json!({}))]);
        assert!(!s.needs_permission);

        run(
            &mut s,
            &[("Notification", json!({"notification_type": "permission_prompt", "message": "Claude needs your permission"}))],
        );
        assert!(s.needs_permission);
        run(&mut s, &[("Stop", json!({}))]);
        assert!(!s.needs_permission && !s.working);

        run(&mut s, &[("UserPromptSubmit", json!({})), ("Notification", json!({"notification_type": "idle_prompt"}))]);
        assert!(!s.working);
    }

    #[test]
    fn subagents_tasks_and_compaction() {
        let mut s = HookState::default();
        run(
            &mut s,
            &[
                ("SubagentStart", json!({"agent_id": "a1", "agent_type": "Explore"})),
                ("SubagentStart", json!({"agent_id": "a2", "agent_type": "Plan"})),
                ("SubagentStart", json!({})),
            ],
        );
        assert_eq!(s.subagents, ["Explore", "Plan", "subagente"]);
        run(&mut s, &[("SubagentStop", json!({"agent_type": "Plan"}))]);
        assert_eq!(s.subagents, ["Explore", "subagente"]);
        // Unknown type: the oldest goes.
        run(&mut s, &[("SubagentStop", json!({}))]);
        assert_eq!(s.subagents, ["subagente"]);
        run(&mut s, &[("SubagentStop", json!({})), ("SubagentStop", json!({}))]);
        assert!(s.subagents.is_empty());

        run(
            &mut s,
            &[
                ("TaskCreated", json!({"task_id": "1", "task_subject": "Leer el código"})),
                ("TaskCreated", json!({"task_id": "2", "task_subject": "Correr tests"})),
                ("TaskCreated", json!({"task_id": "1", "task_subject": "Leer el código (bis)"})),
                ("TaskCompleted", json!({"task_id": "2"})),
                ("TaskCompleted", json!({"task_id": "9"})),
            ],
        );
        assert_eq!(
            s.tasks,
            [("2".to_string(), "Correr tests".to_string(), true), ("1".to_string(), "Leer el código (bis)".to_string(), false)]
        );

        run(&mut s, &[("PreCompact", json!({"trigger": "auto"}))]);
        assert!(s.compacting);
        run(&mut s, &[("PostCompact", json!({}))]);
        assert!(!s.compacting);

        // A new turn keeps subagents; only `Stop` clears them.
        run(&mut s, &[("SubagentStart", json!({"agent_type": "Explore"})), ("UserPromptSubmit", json!({}))]);
        assert_eq!(s.subagents.len(), 1);
        run(&mut s, &[("Stop", json!({}))]);
        assert!(s.subagents.is_empty());
    }

    #[test]
    fn edited_files_are_remembered_once_and_capped() {
        let mut s = HookState::default();
        let edit = |f: &str| ("PostToolUse", json!({"tool_name": "Edit", "tool_input": {"file_path": f}}));
        let fx = run(&mut s, &[edit("/w/a.rs"), edit("/w/a.rs")]);
        // Every edit is checked for clashes, even a repeated one.
        assert_eq!(fx, vec![Effect::FileEdited("/w/a.rs".into()), Effect::FileEdited("/w/a.rs".into())]);
        assert_eq!(s.files, ["/w/a.rs"]);
        let many: Vec<_> = (0..MAX_FILES + 5).map(|i| edit(&format!("/w/{i}.rs"))).collect();
        run(&mut s, &many);
        assert_eq!(s.files.len(), MAX_FILES);
        assert_eq!(s.files.last().map(String::as_str), Some(format!("/w/{}.rs", MAX_FILES + 4).as_str()));
        // A tool without a file (e.g. Bash) changes nothing.
        assert!(run(&mut s, &[("PostToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}))]).is_empty());
    }

    #[test]
    fn status_line_replaces_the_quota() {
        let mut s = HookState::default();
        let pay = json!({"session_id": "abc123", "model": {"id": "claude-opus-5-5", "display_name": "Opus"},
            "cost": {"total_cost_usd": 1.25}, "context_window": {"used_percentage": 42},
            "rate_limits": {"five_hour": {"used_percentage": 81.0, "resets_at": 1800000000}}});
        let fx = run(&mut s, &[("StatusLine", pay)]);
        assert_eq!(
            fx,
            vec![Effect::QuotaObserved {
                session: Some("abc123".into()),
                cost: Some(1.25),
                five_hour: Some((81.0, 1800000000)),
                seven_day: None
            }]
        );
        assert_eq!(s.quota.model.as_deref(), Some("Opus"));
        assert_eq!(s.quota.context_pct, Some(42.0));
        // Every statusLine is the whole picture: what it leaves out is cleared.
        run(&mut s, &[("StatusLine", json!({"model": {"display_name": "Sonnet"}}))]);
        assert_eq!((s.quota.cost_usd, s.quota.five_hour, s.quota.context_pct), (None, None, None));
    }

    #[test]
    fn unknown_events_only_record_the_transcript() {
        let mut s = HookState::default();
        assert!(run(&mut s, &[("PreToolUse", json!({"transcript_path": "/t.jsonl", "tool_name": "Bash"}))]).is_empty());
        assert_eq!(s.transcript, Some(PathBuf::from("/t.jsonl")));
        assert!(!s.working && !s.needs_permission);
    }

    // ---- Codex (fields from its hooks documentation)

    #[test]
    fn codex_session_through_the_adapter() {
        let mut s = HookState::default();
        let fx = run_native(
            &mut s,
            &Codex,
            &[
                (
                    "SessionStart",
                    json!({"session_id": "thr_123", "transcript_path": "/nonexistent/rollout.jsonl", "cwd": "/w",
                        "hook_event_name": "SessionStart", "model": "gpt-5.5", "source": "startup"}),
                ),
                (
                    "UserPromptSubmit",
                    json!({"session_id": "thr_123", "cwd": "/w", "hook_event_name": "UserPromptSubmit", "turn_id": "t1", "prompt": "hola"}),
                ),
                (
                    "PostToolUse",
                    json!({"session_id": "thr_123", "cwd": "/w", "hook_event_name": "PostToolUse", "tool_name": "apply_patch",
                        "tool_use_id": "c1", "tool_input": {"command": "*** Begin Patch\n*** Update File: src/main.rs\n*** End Patch\n"},
                        "tool_response": "ok"}),
                ),
                (
                    "PostModelRequest",
                    json!({"session_id": "thr_123", "model": "gpt-5.4", "response_id": "resp_1",
                        "token_usage": {"input_tokens": 3000, "cached_input_tokens": 1000, "output_tokens": 400, "total_tokens": 3400}}),
                ),
                (
                    "Stop",
                    json!({"session_id": "thr_123", "transcript_path": "/nonexistent/rollout.jsonl", "cwd": "/w",
                        "hook_event_name": "Stop", "model": "gpt-5.5", "turn_id": "t1", "stop_hook_active": false,
                        "last_assistant_message": "Listo."}),
                ),
            ],
        );
        let file = std::path::Path::new("/w").join("src/main.rs").to_string_lossy().into_owned();
        assert_eq!(fx[0], Effect::CaptureReviewBase { cwd: "/w".into() });
        assert_eq!(fx[1], Effect::TurnStarted);
        assert_eq!(fx[2], Effect::FileEdited(file.clone()));
        // The first usage report starts the usage session: the pane adopts it, then the quota is observed.
        assert_eq!(fx[3], Effect::AdoptSession("thr_123".into()));
        assert!(matches!(&fx[4], Effect::QuotaObserved { session: Some(sid), .. } if sid == "thr_123"));
        assert_eq!(&fx[5..], [Effect::AgentReplied("Listo.".into()), Effect::AgentStopped { cwd: Some(PathBuf::from("/w")) }]);
        assert_eq!(s.files, [file]);
        assert_eq!(s.quota.model.as_deref(), Some("gpt-5.4"));
        assert_eq!(s.quota.total_tokens, Some(3400));
        // Codex's rollout is not Claude's transcript: the adapter drops it, so the reader never opens it.
        assert_eq!(s.transcript, None);
    }

    #[test]
    fn codex_deltas_are_counted_once_per_response() {
        let mut s = HookState::default();
        let request = |id: &str| {
            (
                "PostModelRequest",
                json!({"session_id": "thr_1", "model": "gpt-5.4", "response_id": id,
                    "token_usage": {"input_tokens": 3000, "cached_input_tokens": 1000, "output_tokens": 400, "total_tokens": 3400}}),
            )
        };
        run_native(&mut s, &Codex, &[request("resp_1"), request("resp_1"), request("resp_2")]);
        assert_eq!(s.usage.deltas.total(), 2 * 3400);
        assert_eq!(s.usage.deltas.messages, 2);
        assert_eq!(s.quota.total_tokens, Some(2 * 3400));
        // gpt-5.4 has a built-in price: the cost is estimated from the tokens.
        assert!(s.quota.cost_usd.is_some_and(|c| c > 0.0));

        // Another session in the same pane starts from zero.
        let fx =
            run(&mut s, &[("AgentUsage", json!({"session_id": "thr_2", "mode": "delta", "key": "r", "tokens": {"input": 10}}))]);
        assert_eq!(fx[0], Effect::AdoptSession("thr_2".into()));
        assert_eq!(s.usage.deltas.total(), 10);
        assert_eq!(s.quota.total_tokens, Some(10));
    }

    #[test]
    fn a_snapshot_after_live_deltas_is_not_the_base() {
        let mut s = HookState::default();
        let snap = |input: u64| ("AgentUsage", json!({"session_id": "s", "mode": "snapshot", "tokens": {"input": input}}));
        run(&mut s, &[snap(500)]);
        assert_eq!((s.usage.base.input, s.usage.snapshot.input), (500, 500));
        run(&mut s, &[("AgentUsage", json!({"session_id": "s", "mode": "delta", "key": "k", "tokens": {"input": 100}}))]);
        assert_eq!(s.usage.effective().input, 600);
        run(&mut s, &[snap(900)]);
        assert_eq!((s.usage.base.input, s.usage.snapshot.input), (500, 900));
        assert_eq!(s.usage.effective().input, 900);
        assert_eq!(s.quota.total_tokens, Some(900));
    }

    #[test]
    fn reported_context_and_cost_win() {
        let mut s = HookState::default();
        let pay = json!({"session_id": "s", "mode": "snapshot", "model": "openai/gpt-5.4", "total_tokens": 9800,
            "context_tokens": 4500, "context_window": 9000, "cost_usd": 0.042, "tokens": {"input": 4000, "output": 800},
            "seven_day": {"used_percentage": 7.0, "resets_at": 1800500000}});
        let fx = run(&mut s, &[("AgentUsage", pay)]);
        assert_eq!(s.quota.context_pct, Some(50.0));
        assert_eq!(s.quota.total_tokens, Some(9800));
        assert_eq!(
            fx.last(),
            Some(&Effect::QuotaObserved {
                session: Some("s".into()),
                cost: Some(0.042),
                five_hour: None,
                seven_day: Some((7.0, 1800500000))
            })
        );
        // A later report without windows keeps the last ones (unlike Claude's statusLine).
        run(&mut s, &[("AgentUsage", json!({"session_id": "s", "mode": "snapshot"}))]);
        assert_eq!(s.quota.seven_day, Some((7.0, 1800500000)));
    }

    // ---- agy (payloads captured from agy 1.5.7)

    fn agy(event: &str, extra: Value) -> (&str, Value) {
        let mut pay = json!({
            "artifactDirectoryPath": "/Users/ana/.gemini/antigravity-cli/brain/dc21",
            "conversationId": "dc2136ba-bd8f-4c5b-aa8a-e8f05bf730d7",
            "cwd": "/tmp/agy-bridge-demo",
            "hookEventName": event,
            "lastUserInput": "Crea el archivo hola.txt con el texto hola. Responde solo: listo",
            "modelName": "gemini-4-argon-high",
            "transcriptPath": "/nonexistent/transcript_full.jsonl",
            "workspacePaths": ["/tmp/agy-bridge-demo", "/var/folders/x/T/nictalope-hooks"]
        });
        for (k, v) in extra.as_object().into_iter().flatten() {
            pay[k] = v.clone();
        }
        (event, pay)
    }

    #[test]
    fn agy_session_through_the_adapter() {
        let mut s = HookState::default();
        let fx = run_native(
            &mut s,
            &Agy,
            &[
                agy("SessionStart", json!({})),
                agy("PreInvocation", json!({"invocationNum": 0, "initialNumSteps": 1})),
                agy(
                    "PostToolUse",
                    json!({"stepIdx": 3, "toolCall": {"args": {"Content": "hola", "Overwrite": true,
                        "Path": "/tmp/agy-bridge-demo/hola.txt"}, "id": "call_1", "name": "write_file"}}),
                ),
                agy("Stop", json!({"fullyIdle": true, "terminationReason": "NO_TOOL_CALL", "error": ""})),
            ],
        );
        let sid = "dc2136ba-bd8f-4c5b-aa8a-e8f05bf730d7";
        assert_eq!(fx[0], Effect::CaptureReviewBase { cwd: "/tmp/agy-bridge-demo".into() });
        // agy reports its model on start: a usage session begins.
        assert_eq!(fx[1], Effect::AdoptSession(sid.into()));
        assert!(matches!(&fx[2], Effect::QuotaObserved { .. }));
        assert_eq!(fx[3], Effect::TurnStarted);
        assert_eq!(fx[4], Effect::FileEdited("/tmp/agy-bridge-demo/hola.txt".into()));
        // The transcript does not exist here, so there is no reply to read aloud.
        assert_eq!(fx[5], Effect::AgentStopped { cwd: Some(PathBuf::from("/tmp/agy-bridge-demo")) });
        assert!(matches!(&fx[6], Effect::QuotaObserved { .. }));
        assert_eq!(fx.len(), 7);
        assert_eq!(s.quota.model.as_deref(), Some("gemini-4-argon-high"));
        assert!(!s.working);
    }

    #[test]
    fn agy_with_background_work_is_still_working() {
        let mut s = HookState::default();
        run_native(&mut s, &Agy, &[agy("PreInvocation", json!({})), agy("Stop", json!({"fullyIdle": false}))]);
        assert!(s.working);
    }

    // ---- opencode (events from nictalope's own plugin)

    #[test]
    fn opencode_session_through_the_adapter() {
        let mut s = HookState::default();
        let fx = run_native(
            &mut s,
            &OpenCode,
            &[
                ("session.start", json!({"cwd": "/w"})),
                ("prompt", json!({"sessionID": "ses_1", "cwd": "/w"})),
                (
                    "tool.after",
                    json!({"sessionID": "ses_1", "tool": "edit", "status": "completed", "cwd": "/w",
                        "input": {"filePath": "/w/src/app.ts", "oldString": "a", "newString": "b"}}),
                ),
                ("permission", json!({"sessionID": "ses_1", "action": "bash", "resources": ["git push"], "cwd": "/w"})),
                (
                    "idle",
                    json!({"sessionID": "ses_1", "cwd": "/w", "text": "Hecho.",
                        "usage": {"sessionID": "ses_1", "model": "openai/gpt-5.4", "totalTokens": 9800, "contextTokens": 4500,
                            "costUsd": 0.042, "tokens": {"input": 4000, "output": 800, "cache_read": 5000, "cache_write": 0}}}),
                ),
            ],
        );
        assert_eq!(fx[0], Effect::CaptureReviewBase { cwd: "/w".into() });
        assert_eq!(fx[1], Effect::TurnStarted);
        assert_eq!(fx[2], Effect::FileEdited("/w/src/app.ts".into()));
        let Effect::PermissionRequested(req) = &fx[3] else { panic!("{:?}", fx[3]) };
        assert_eq!((req.tool.as_str(), req.summary.as_str()), ("bash", "git push"));
        assert_eq!(&fx[4..6], [Effect::AgentReplied("Hecho.".into()), Effect::AgentStopped { cwd: Some(PathBuf::from("/w")) }]);
        assert_eq!(fx[6], Effect::AdoptSession("ses_1".into()));
        assert_eq!(
            fx[7],
            Effect::QuotaObserved { session: Some("ses_1".into()), cost: Some(0.042), five_hour: None, seven_day: None }
        );
        assert_eq!(s.last_message.as_deref(), Some("Hecho."));
        assert!(!s.needs_permission);
        assert_eq!(s.quota.total_tokens, Some(9800));
    }
}
