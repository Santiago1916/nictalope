//! Typed hook events: what the agent bridge delivers, parsed once from its JSON payload.
//!
//! Every adapter in `agent_bridge.rs` translates its agent's native events into Claude's
//! vocabulary (`SessionStart`, `Stop`, `PostToolUse`…). [`Hook::parse`] turns that vocabulary
//! into a [`HookEvent`], so the app matches on variants instead of comparing event names and
//! indexing JSON by hand. The state machine that consumes it is [`super::state`].
//!
//! Parsing never fails: missing fields become `None` (or the default the app always used), and an
//! unknown event name becomes [`HookEvent::Other`] (plugins still get the raw name).

use std::path::PathBuf;

use serde_json::Value;

use crate::metrics::Tokens;

/// One hook event plus the fields any event may carry.
#[derive(Clone, Debug, PartialEq)]
pub struct Hook {
    /// `session_id` exactly as sent (it may be empty).
    pub session_id: Option<String>,
    /// `transcript_path`, when present and non-empty.
    pub transcript: Option<PathBuf>,
    /// `cwd` exactly as sent (it may be empty).
    pub cwd: Option<String>,
    pub event: HookEvent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HookEvent {
    /// A session started or was resumed (`source`: `startup`, `resume`, `clear`, `compact`).
    SessionStart {
        source: Option<String>,
    },
    /// The user sent a prompt: a turn started.
    UserPromptSubmit,
    /// The turn ended. `last_message` is the agent's last reply, as sent (it may be blank).
    Stop {
        last_message: Option<String>,
    },
    Notification(Notice),
    SubagentStart {
        agent_type: Option<String>,
    },
    SubagentStop {
        agent_type: Option<String>,
    },
    TaskCreated {
        id: String,
        subject: String,
    },
    TaskCompleted {
        id: String,
    },
    PreCompact,
    PostCompact,
    /// A tool finished. The bridge only subscribes to file-editing tools.
    PostToolUse(ToolUse),
    /// The agent asks for permission to run a tool.
    PermissionRequest(Permission),
    /// Claude's statusLine: model, cost, context and rate limits.
    StatusLine(StatusLine),
    /// Token usage reported by agents other than Claude (Codex, agy, opencode).
    AgentUsage(AgentUsage),
    /// Any other event name. It still reaches plugins and still marks the pane as hook-driven.
    Other,
}

/// `Notification` events, by `notification_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// `permission_prompt`: the agent is waiting for a permission answer.
    PermissionPrompt,
    /// `idle_prompt` or `agent_completed`: the agent is no longer working.
    Idle,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolUse {
    /// `tool_name` as sent.
    pub tool: Option<String>,
    /// `tool_input` as sent (the flight recorder summarizes it).
    pub input: Value,
    /// The edited file: `tool_input.file_path` or `tool_input.notebook_path`.
    pub file: Option<String>,
    /// `tool_response` reports a failure (`success: false` or `is_error: true`).
    pub failed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Permission {
    /// `tool_name`, or `?` when missing.
    pub tool: String,
    /// The most telling part of the input (command, file, URL or pattern), or the whole input.
    pub summary: String,
    /// Claude's own rule proposals (`permission_suggestions`), returned on "allow for session".
    pub suggestions: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusLine {
    pub model: Option<String>,
    pub cost_usd: Option<f64>,
    pub context_pct: Option<f64>,
    /// (percent used, reset time in Unix seconds).
    pub five_hour: Option<(f64, i64)>,
    pub seven_day: Option<(f64, i64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentUsage {
    pub tokens: UsageTokens,
    /// Non-empty model name.
    pub model: Option<String>,
    pub total_tokens: Option<u64>,
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub cost_usd: Option<f64>,
    pub five_hour: Option<(f64, i64)>,
    pub seven_day: Option<(f64, i64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UsageTokens {
    /// One model response (`mode: "delta"`). `key` dedupes retries; an empty key always counts.
    Delta { key: String, tokens: Tokens },
    /// Running total for the session (any other mode). `None` without a `tokens` object.
    Snapshot(Option<Tokens>),
}

impl Hook {
    /// Parses the event `name` and its `payload` (Claude's vocabulary, see `agent_bridge.rs`).
    pub fn parse(name: &str, pay: &Value) -> Self {
        let event = match name {
            "SessionStart" => HookEvent::SessionStart { source: text(&pay["source"]) },
            "UserPromptSubmit" => HookEvent::UserPromptSubmit,
            "Stop" => HookEvent::Stop { last_message: text(&pay["last_assistant_message"]) },
            "Notification" => HookEvent::Notification(match pay["notification_type"].as_str() {
                Some("permission_prompt") => Notice::PermissionPrompt,
                Some("idle_prompt") | Some("agent_completed") => Notice::Idle,
                _ => Notice::Other,
            }),
            "SubagentStart" => HookEvent::SubagentStart { agent_type: text(&pay["agent_type"]) },
            "SubagentStop" => HookEvent::SubagentStop { agent_type: text(&pay["agent_type"]) },
            "TaskCreated" => HookEvent::TaskCreated {
                id: pay["task_id"].as_str().unwrap_or("").to_string(),
                subject: pay["task_subject"].as_str().unwrap_or("").to_string(),
            },
            "TaskCompleted" => HookEvent::TaskCompleted { id: pay["task_id"].as_str().unwrap_or("").to_string() },
            "PreCompact" => HookEvent::PreCompact,
            "PostCompact" => HookEvent::PostCompact,
            "PostToolUse" => HookEvent::PostToolUse(ToolUse::parse(pay)),
            "PermissionRequest" => HookEvent::PermissionRequest(Permission::parse(pay)),
            "StatusLine" => HookEvent::StatusLine(StatusLine::parse(pay)),
            "AgentUsage" => HookEvent::AgentUsage(AgentUsage::parse(pay)),
            _ => HookEvent::Other,
        };
        Self {
            session_id: text(&pay["session_id"]),
            transcript: pay["transcript_path"].as_str().filter(|s| !s.is_empty()).map(PathBuf::from),
            cwd: text(&pay["cwd"]),
            event,
        }
    }

    /// The session the pane is in now, to keep its id current (also after `/resume` or `/clear`,
    /// so closing never saves an old conversation). `AgentUsage` does not count: the usage
    /// accumulator decides when its session changes.
    pub fn live_session(&self) -> Option<&str> {
        if matches!(self.event, HookEvent::AgentUsage(_)) {
            return None;
        }
        self.session_id.as_deref().filter(|s| !s.is_empty())
    }

    /// `path` relative to the agent's folder, when it is inside it (easier to read).
    pub fn relative_to_cwd<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.strip_prefix(self.cwd.as_deref()?)?.strip_prefix('/')
    }
}

impl ToolUse {
    fn parse(pay: &Value) -> Self {
        let input = &pay["tool_input"];
        let res = &pay["tool_response"];
        Self {
            tool: text(&pay["tool_name"]),
            input: input.clone(),
            file: input["file_path"].as_str().or(input["notebook_path"].as_str()).map(str::to_string),
            failed: res["success"] == false || res["is_error"] == true,
        }
    }
}

impl Permission {
    fn parse(pay: &Value) -> Self {
        let input = &pay["tool_input"];
        let summary = input["command"]
            .as_str()
            .or(input["file_path"].as_str())
            .or(input["url"].as_str())
            .or(input["pattern"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| input.to_string());
        Self {
            tool: pay["tool_name"].as_str().unwrap_or("?").to_string(),
            summary,
            suggestions: pay["permission_suggestions"].clone(),
        }
    }
}

impl StatusLine {
    fn parse(pay: &Value) -> Self {
        Self {
            model: text(&pay["model"]["display_name"]),
            cost_usd: pay["cost"]["total_cost_usd"].as_f64(),
            context_pct: pay["context_window"]["used_percentage"].as_f64(),
            five_hour: window(&pay["rate_limits"]["five_hour"]),
            seven_day: window(&pay["rate_limits"]["seven_day"]),
        }
    }
}

impl AgentUsage {
    fn parse(pay: &Value) -> Self {
        let tokens = match pay["mode"].as_str() {
            Some("delta") => {
                UsageTokens::Delta { key: pay["key"].as_str().unwrap_or("").to_string(), tokens: tokens(&pay["tokens"]) }
            }
            _ => UsageTokens::Snapshot(pay["tokens"].is_object().then(|| tokens(&pay["tokens"]))),
        };
        Self {
            tokens,
            model: pay["model"].as_str().filter(|m| !m.is_empty()).map(str::to_string),
            total_tokens: pay["total_tokens"].as_u64(),
            context_tokens: pay["context_tokens"].as_u64(),
            context_window: pay["context_window"].as_u64(),
            cost_usd: pay["cost_usd"].as_f64(),
            five_hour: window(&pay["five_hour"]),
            seven_day: window(&pay["seven_day"]),
        }
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

/// A rate-limit window: `used_percentage` is required, a missing `resets_at` reads as 0.
fn window(w: &Value) -> Option<(f64, i64)> {
    Some((w["used_percentage"].as_f64()?, w["resets_at"].as_i64().unwrap_or(0)))
}

/// Tokens of one `AgentUsage` report; each report counts as one model response.
fn tokens(v: &Value) -> Tokens {
    Tokens {
        input: v["input"].as_u64().unwrap_or(0),
        cache_read: v["cache_read"].as_u64().unwrap_or(0),
        cache_write: v["cache_write"].as_u64().unwrap_or(0),
        cache_write_1h: 0,
        output: v["output"].as_u64().unwrap_or(0),
        messages: 1,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    // Payloads follow the fields Claude Code documents for each hook (`hook_event_name` and all).

    #[test]
    fn claude_session_start_keeps_the_common_fields() {
        let pay = json!({"session_id": "abc123", "transcript_path": "/Users/ana/.claude/projects/-w/abc123.jsonl",
            "cwd": "/w", "hook_event_name": "SessionStart", "source": "resume", "model": "claude-opus-5-5"});
        let h = Hook::parse("SessionStart", &pay);
        assert_eq!(h.event, HookEvent::SessionStart { source: Some("resume".into()) });
        assert_eq!(h.session_id.as_deref(), Some("abc123"));
        assert_eq!(h.transcript, Some(PathBuf::from("/Users/ana/.claude/projects/-w/abc123.jsonl")));
        assert_eq!(h.cwd.as_deref(), Some("/w"));
        assert_eq!(h.live_session(), Some("abc123"));
    }

    #[test]
    fn empty_fields_are_not_a_session_or_a_transcript() {
        let h = Hook::parse("Stop", &json!({"session_id": "", "transcript_path": "", "cwd": ""}));
        assert_eq!(h.session_id.as_deref(), Some(""));
        assert_eq!(h.live_session(), None);
        assert_eq!(h.transcript, None);
        // No payload at all (a hook that could not read stdin): nothing breaks.
        let h = Hook::parse("Stop", &Value::Null);
        assert_eq!((h.session_id, h.cwd, h.event), (None, None, HookEvent::Stop { last_message: None }));
    }

    #[test]
    fn agent_usage_never_moves_the_pane_session() {
        let h = Hook::parse("AgentUsage", &json!({"session_id": "thr_1", "mode": "snapshot"}));
        assert_eq!(h.live_session(), None);
        assert_eq!(h.session_id.as_deref(), Some("thr_1"));
    }

    #[test]
    fn claude_stop_and_notifications() {
        let stop = json!({"session_id": "abc123", "hook_event_name": "Stop", "stop_hook_active": false,
            "last_assistant_message": "Listo: los tests pasan."});
        assert_eq!(Hook::parse("Stop", &stop).event, HookEvent::Stop { last_message: Some("Listo: los tests pasan.".into()) });
        let notice = |kind: &str| {
            let pay = json!({"session_id": "abc123", "hook_event_name": "Notification",
                "message": "Claude needs your permission to use Bash", "notification_type": kind});
            Hook::parse("Notification", &pay).event
        };
        assert_eq!(notice("permission_prompt"), HookEvent::Notification(Notice::PermissionPrompt));
        assert_eq!(notice("idle_prompt"), HookEvent::Notification(Notice::Idle));
        assert_eq!(notice("agent_completed"), HookEvent::Notification(Notice::Idle));
        assert_eq!(notice("auth_success"), HookEvent::Notification(Notice::Other));
    }

    #[test]
    fn claude_subagents_and_tasks() {
        let start =
            json!({"session_id": "abc123", "hook_event_name": "SubagentStart", "agent_id": "agent-1", "agent_type": "Explore"});
        assert_eq!(Hook::parse("SubagentStart", &start).event, HookEvent::SubagentStart { agent_type: Some("Explore".into()) });
        assert_eq!(Hook::parse("SubagentStop", &json!({})).event, HookEvent::SubagentStop { agent_type: None });
        let task = json!({"session_id": "abc123", "hook_event_name": "TaskCreated", "task_id": "3",
            "task_subject": "Run the tests", "task_description": "cargo test"});
        assert_eq!(
            Hook::parse("TaskCreated", &task).event,
            HookEvent::TaskCreated { id: "3".into(), subject: "Run the tests".into() }
        );
        assert_eq!(Hook::parse("TaskCompleted", &json!({"task_id": "3"})).event, HookEvent::TaskCompleted { id: "3".into() });
        assert_eq!(Hook::parse("TaskCompleted", &json!({})).event, HookEvent::TaskCompleted { id: String::new() });
        let compact = json!({"hook_event_name": "PreCompact", "trigger": "auto", "custom_instructions": ""});
        assert_eq!(Hook::parse("PreCompact", &compact).event, HookEvent::PreCompact);
        assert_eq!(Hook::parse("PostCompact", &json!({})).event, HookEvent::PostCompact);
    }

    #[test]
    fn claude_post_tool_use_finds_the_file_and_failures() {
        let edit = json!({"session_id": "abc123", "cwd": "/w", "hook_event_name": "PostToolUse", "tool_name": "Edit",
            "tool_input": {"file_path": "/w/src/main.rs", "old_string": "a", "new_string": "b"},
            "tool_response": {"filePath": "/w/src/main.rs", "success": true}, "tool_use_id": "toolu_01"});
        let HookEvent::PostToolUse(t) = Hook::parse("PostToolUse", &edit).event else { panic!("not a tool use") };
        assert_eq!(t.tool.as_deref(), Some("Edit"));
        assert_eq!(t.file.as_deref(), Some("/w/src/main.rs"));
        assert_eq!(t.input["old_string"], "a");
        assert!(!t.failed);

        let notebook = json!({"tool_name": "NotebookEdit", "tool_input": {"notebook_path": "/w/a.ipynb"},
            "tool_response": {"is_error": true}});
        let HookEvent::PostToolUse(t) = Hook::parse("PostToolUse", &notebook).event else { panic!("not a tool use") };
        assert_eq!(t.file.as_deref(), Some("/w/a.ipynb"));
        assert!(t.failed);
        let refused = json!({"tool_name": "Write", "tool_input": {"file_path": "/w/x"}, "tool_response": {"success": false}});
        let HookEvent::PostToolUse(t) = Hook::parse("PostToolUse", &refused).event else { panic!("not a tool use") };
        assert!(t.failed);
    }

    #[test]
    fn claude_permission_request_picks_a_summary() {
        let bash = json!({"session_id": "abc123", "cwd": "/w", "hook_event_name": "PermissionRequest", "tool_name": "Bash",
            "tool_input": {"command": "cargo test", "description": "Run tests"},
            "permission_suggestions": [{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "cargo test:*"}],
                "behavior": "allow", "destination": "localSettings"}]});
        let h = Hook::parse("PermissionRequest", &bash);
        let HookEvent::PermissionRequest(p) = &h.event else { panic!("not a permission request") };
        assert_eq!((p.tool.as_str(), p.summary.as_str()), ("Bash", "cargo test"));
        assert_eq!(p.suggestions[0]["destination"], "localSettings");

        let summary = |input: Value| {
            let HookEvent::PermissionRequest(p) = Hook::parse("PermissionRequest", &json!({"tool_input": input})).event else {
                panic!("not a permission request")
            };
            (p.tool, p.summary)
        };
        assert_eq!(summary(json!({"file_path": "/w/a.rs", "content": "x"})).1, "/w/a.rs");
        assert_eq!(summary(json!({"url": "https://example.com", "prompt": "read"})).1, "https://example.com");
        assert_eq!(summary(json!({"pattern": "TODO"})).1, "TODO");
        assert_eq!(summary(json!({"todos": []})), ("?".to_string(), r#"{"todos":[]}"#.to_string()));
    }

    #[test]
    fn paths_inside_the_agent_folder_read_relative() {
        let h = Hook::parse("PermissionRequest", &json!({"cwd": "/w"}));
        assert_eq!(h.relative_to_cwd("/w/src/a.rs"), Some("src/a.rs"));
        assert_eq!(h.relative_to_cwd("/w2/a.rs"), None);
        assert_eq!(h.relative_to_cwd("/w"), None);
        assert_eq!(Hook::parse("PermissionRequest", &json!({})).relative_to_cwd("/w/a.rs"), None);
    }

    #[test]
    fn claude_status_line() {
        let pay = json!({"hook_event_name": "Status", "session_id": "abc123", "cwd": "/w",
            "model": {"id": "claude-opus-5-5", "display_name": "Opus"},
            "cost": {"total_cost_usd": 0.42, "total_duration_ms": 45000},
            "context_window": {"total_input_tokens": 15234, "context_window_size": 200000, "used_percentage": 8},
            "rate_limits": {"five_hour": {"used_percentage": 23.5, "resets_at": 1738425600},
                "seven_day": {"used_percentage": 41.2}}});
        let HookEvent::StatusLine(s) = Hook::parse("StatusLine", &pay).event else { panic!("not a status line") };
        assert_eq!(
            s,
            StatusLine {
                model: Some("Opus".into()),
                cost_usd: Some(0.42),
                context_pct: Some(8.0),
                five_hour: Some((23.5, 1738425600)),
                seven_day: Some((41.2, 0)),
            }
        );
        // Without `rate_limits` (API key, not a subscription): no windows.
        let HookEvent::StatusLine(s) = Hook::parse("StatusLine", &json!({"model": {"display_name": "Opus"}})).event else {
            panic!("not a status line")
        };
        assert_eq!((s.five_hour, s.seven_day, s.cost_usd), (None, None, None));
    }

    #[test]
    fn agent_usage_delta_and_snapshot() {
        let delta = json!({"session_id": "thr_1", "mode": "delta", "key": "resp_1", "model": "gpt-5.4",
            "total_tokens": 3400, "context_tokens": 3000, "tokens": {"input": 2000, "cache_read": 1000, "output": 400}});
        let HookEvent::AgentUsage(u) = Hook::parse("AgentUsage", &delta).event else { panic!("not usage") };
        let UsageTokens::Delta { key, tokens } = &u.tokens else { panic!("not a delta") };
        assert_eq!(key, "resp_1");
        assert_eq!((tokens.input, tokens.cache_read, tokens.output, tokens.messages), (2000, 1000, 400, 1));
        assert_eq!((u.model.as_deref(), u.total_tokens, u.context_tokens), (Some("gpt-5.4"), Some(3400), Some(3000)));

        let snap = json!({"mode": "snapshot", "model": "", "five_hour": {"used_percentage": 18.5, "resets_at": 1800000000}});
        let HookEvent::AgentUsage(u) = Hook::parse("AgentUsage", &snap).event else { panic!("not usage") };
        assert_eq!(u.tokens, UsageTokens::Snapshot(None));
        assert_eq!(u.model, None);
        assert_eq!(u.five_hour, Some((18.5, 1800000000)));
    }

    #[test]
    fn unknown_events_are_kept_by_name() {
        assert_eq!(Hook::parse("PreToolUse", &json!({})).event, HookEvent::Other);
        assert_eq!(Hook::parse("", &json!({})).event, HookEvent::Other);
    }
}
