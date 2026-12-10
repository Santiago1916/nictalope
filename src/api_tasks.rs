//! More of the agents' API, on the same channel and token as `api.rs`:
//!
//! - `nictalope task new TITLE [--base B] [--agent A] [--prompt TEXT]` and `nictalope task list`:
//!   a coordinating agent makes tasks (each a worktree with its agent) and reads how they go.
//!   Off by default (`[api] create_tasks`); the person confirms the first one of each pane.
//! - `nictalope wait --pane ID [--timeout S]`: waits until that pane's agent ends its turn. It asks
//!   `list` every [`WAIT_EVERY`]; nothing new in the app. As an MCP tool one call waits at most
//!   [`MCP_WAIT_CAP`] and asks to be called again, so it never runs into the agent's tool timeout.
//! - `nictalope mcp`: an MCP server over stdio (JSON-RPC 2.0, one message per line) with the same
//!   actions as tools, for agents that prefer tools to a CLI. It runs inside the pane (the agent
//!   starts it), so it carries that pane's token and its limits.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::api::{self, Request};
use crate::layout::PaneId;

const WAIT_EVERY: Duration = Duration::from_millis(1500);
/// If the agent never starts working in this long, `wait` stops (the prompt never arrived).
const START_GRACE: Duration = Duration::from_secs(20);
const WAIT_DEFAULT: u64 = 1800;
/// The longest one MCP `wait` call blocks (Codex gives a tool 60 s, and the stdio loop answers one
/// call at a time).
const MCP_WAIT_CAP: Duration = Duration::from_secs(45);

const USAGE: &str = "uso (dentro de un panel de nictalope):
  nictalope task new TÍTULO... [--base RAMA] [--agent claude|codex|agy|opencode] [--prompt TEXTO]
  nictalope task list [--all] [--json]
  nictalope wait --pane ID [--timeout SEGUNDOS]      (espera a que ese agente termine su turno;
                                                      not_started y sale con 1 si nunca empezó)
  nictalope mcp                                      (servidor MCP por stdio con estas acciones)
más en docs/API.md";

pub fn cli(cmd: &str, args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return 0;
    }
    match cmd {
        "mcp" => serve(std::io::stdin().lock(), std::io::stdout().lock()),
        "wait" => match parse_wait(args) {
            Ok((pane, timeout)) => match wait(pane, Duration::from_secs(timeout), false) {
                Ok(WaitEnd::Status(status)) => {
                    println!("{status}");
                    0
                }
                Ok(WaitEnd::NotStarted) => {
                    println!("{NOT_STARTED}");
                    1
                }
                Ok(WaitEnd::Working) => {
                    eprintln!("nictalope wait: se acabó el tiempo ({timeout} s) y el panel {pane} sigue trabajando");
                    1
                }
                Err(e) => {
                    eprintln!("nictalope wait: {e}");
                    1
                }
            },
            Err(e) => {
                eprintln!("nictalope wait: {e}\n\n{USAGE}");
                2
            }
        },
        "task" => {
            let json = args.iter().any(|a| a == "--json");
            let req = match parse_task(args) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("nictalope task: {e}\n\n{USAGE}");
                    return 2;
                }
            };
            match api::request(&req) {
                Ok(v) => {
                    match &req {
                        Request::TaskList { .. } if !json => print!("{}", format_tasks(&v["tasks"])),
                        Request::TaskList { .. } => println!("{}", serde_json::to_string_pretty(&v["tasks"]).unwrap_or_default()),
                        _ => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
                    }
                    0
                }
                Err(e) => {
                    eprintln!("nictalope task: {e}");
                    1
                }
            }
        }
        _ => 2,
    }
}

fn parse_task(args: &[String]) -> Result<Request, String> {
    let (sub, rest) = args.split_first().ok_or("falta new o list")?;
    let mut it = rest.iter();
    match sub.as_str() {
        "list" => {
            let all = rest.iter().any(|a| a == "--all");
            if let Some(x) = rest.iter().find(|a| !matches!(a.as_str(), "--all" | "--json")) {
                return Err(format!("task list no lleva {x}"));
            }
            Ok(Request::TaskList { all })
        }
        "new" => {
            let (mut base, mut agent, mut prompt, mut words) = (None, None, None, Vec::new());
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--base" => base = Some(it.next().ok_or("--base necesita una rama")?.clone()),
                    "--agent" => agent = Some(it.next().ok_or("--agent necesita un agente")?.clone()),
                    "--prompt" => prompt = Some(it.next().ok_or("--prompt necesita el texto")?.clone()),
                    "--json" => {}
                    s if s.starts_with("--") => return Err(format!("opción desconocida: {s}")),
                    _ => words.push(a.clone()),
                }
            }
            let title = words.join(" ");
            if title.trim().is_empty() {
                return Err("task new necesita un título".into());
            }
            Ok(Request::TaskNew { title, base, agent, prompt })
        }
        s => Err(format!("task {s}: se usa task new o task list")),
    }
}

fn parse_wait(args: &[String]) -> Result<(PaneId, u64), String> {
    let mut it = args.iter();
    let (mut pane, mut timeout) = (None, WAIT_DEFAULT);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--pane" => {
                pane = Some(it.next().and_then(|s| s.parse().ok()).ok_or("--pane necesita un id (ver `nictalope list`)")?)
            }
            "--timeout" => timeout = it.next().and_then(|s| s.parse().ok()).ok_or("--timeout necesita los segundos")?,
            s => return Err(format!("no entiendo {s}")),
        }
    }
    Ok((pane.ok_or("falta --pane ID: el panel del agente que esperas")?, timeout))
}

/// The status `wait` gives when the agent never started working.
const NOT_STARTED: &str = "not_started";

/// How a `wait` ended.
#[derive(Debug, PartialEq, Eq)]
pub enum WaitEnd {
    /// The agent ended its turn, or asks for permission: its status (`waiting`, `done`, `permission`…).
    Status(String),
    /// It never started working (the prompt never arrived).
    NotStarted,
    /// Still working when the time ran out.
    Working,
}

/// One look at the pane's status, `elapsed` after the wait began: how it ends, or `None` to keep
/// waiting. `seen_working` carries whether the agent was seen working (in this wait or the one before).
fn wait_step(seen_working: &mut bool, status: &str, elapsed: Duration, limit: Duration) -> Option<WaitEnd> {
    match status {
        "working" => *seen_working = true,
        "permission" => return Some(WaitEnd::Status(status.into())),
        _ if *seen_working => return Some(WaitEnd::Status(status.into())),
        _ if elapsed >= START_GRACE => return Some(WaitEnd::NotStarted),
        _ => {}
    }
    (elapsed >= limit).then_some(if *seen_working { WaitEnd::Working } else { WaitEnd::NotStarted })
}

/// The polling loop, with the status, the clock and the pause passed in (tests run it without the
/// network or real time).
fn wait_loop(
    limit: Duration,
    mut seen_working: bool,
    mut status: impl FnMut() -> Result<String, String>,
    mut elapsed: impl FnMut() -> Duration,
    mut pause: impl FnMut(),
) -> Result<WaitEnd, String> {
    loop {
        let s = status()?;
        if let Some(end) = wait_step(&mut seen_working, &s, elapsed(), limit) {
            return Ok(end);
        }
        pause();
    }
}

/// The status of the agent in `pane`, from `list`.
fn pane_status(pane: PaneId) -> Result<String, String> {
    let v = api::request(&Request::List)?;
    v["panes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"].as_u64() == Some(pane))
        .and_then(|p| p["status"].as_str().map(str::to_string))
        .ok_or_else(|| format!("no hay un panel {pane}"))
}

/// Waits up to `limit` for the agent in `pane` to end its turn. `seen_working`: it was already
/// working when this wait began (a repeated MCP call), so any other status means it ended.
pub fn wait(pane: PaneId, limit: Duration, seen_working: bool) -> Result<WaitEnd, String> {
    let start = Instant::now();
    wait_loop(limit, seen_working, || pane_status(pane), || start.elapsed(), || std::thread::sleep(WAIT_EVERY))
}

/// Panes whose last MCP `wait` ended with `again` (the agent was working): the next call on them
/// starts as already working, so a turn that ended between the two calls is not `not_started`.
static WAIT_AGAIN: Mutex<BTreeSet<PaneId>> = Mutex::new(BTreeSet::new());

/// The MCP `wait` answer for how one capped call ended, and whether the pane is left to call again.
fn mcp_wait_answer(end: WaitEnd) -> (Value, bool) {
    match end {
        WaitEnd::Status(s) => (json!({"status": s}), false),
        WaitEnd::NotStarted => (json!({"status": NOT_STARTED}), false),
        WaitEnd::Working => (json!({"status": "working", "again": true}), true),
    }
}

/// One MCP `wait` call: at most [`MCP_WAIT_CAP`] (or `timeout_secs`, if shorter).
fn mcp_wait(pane: PaneId, timeout_secs: Option<u64>) -> Result<String, String> {
    let limit = timeout_secs.map(Duration::from_secs).unwrap_or(MCP_WAIT_CAP).min(MCP_WAIT_CAP);
    let continuing = WAIT_AGAIN.lock().map(|mut set| set.remove(&pane)).unwrap_or(false);
    let (answer, again) = mcp_wait_answer(wait(pane, limit, continuing)?);
    if again && let Ok(mut set) = WAIT_AGAIN.lock() {
        set.insert(pane);
    }
    Ok(answer.to_string())
}

/// The `task list` table.
pub fn format_tasks(tasks: &Value) -> String {
    let mut out = String::new();
    for t in tasks.as_array().into_iter().flatten() {
        let pane = t["pane"].as_u64().map(|p| format!("panel {p}")).unwrap_or_else(|| "sin panel".into());
        let merged = t["merged"].as_u64().map(|n| format!("  ·  PR #{n} fusionado")).unwrap_or_default();
        out.push_str(&format!(
            "{}  {}  [{}]  {}  ·  {}  ·  +{} −{}{merged}\n",
            t["id"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "…".into()),
            t["title"].as_str().unwrap_or(""),
            t["status"].as_str().unwrap_or("-"),
            t["branch"].as_str().unwrap_or(""),
            pane,
            t["added"].as_u64().unwrap_or(0),
            t["removed"].as_u64().unwrap_or(0),
        ));
    }
    if out.is_empty() {
        out.push_str("no hay tareas\n");
    }
    out
}

// ------------------------------------------------------------------ MCP server

/// The tools, with their JSON Schemas.
fn tools() -> Value {
    let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
    json!([
        {"name": "list_panes", "description": "List the open nictalope panes: id, tab, agent, status (working, waiting, done, idle, permission), folder and title.", "inputSchema": obj(json!({}), &[])},
        {"name": "read_screen", "description": "Read a pane's screen as text (secrets masked). Without pane, your own. Other panes need [api] read_other_panes unless you opened them.", "inputSchema": obj(json!({"pane": {"type": "integer"}, "lines": {"type": "integer", "description": "Last N lines including scrollback"}}), &[])},
        {"name": "send", "description": "Type text into a pane; with enter, send it as a prompt. Other panes need [api] send_other_panes unless you opened them.", "inputSchema": obj(json!({"pane": {"type": "integer"}, "text": {"type": "string"}, "enter": {"type": "boolean"}}), &["text"])},
        {"name": "split", "description": "Open a pane next to yours (or below), optionally running a command; returns its id. It counts as yours for read_screen and send.", "inputSchema": obj(json!({"command": {"type": "string"}, "cwd": {"type": "string"}, "down": {"type": "boolean"}}), &[])},
        {"name": "notify", "description": "Desktop notification for the person.", "inputSchema": obj(json!({"title": {"type": "string"}, "body": {"type": "string"}}), &["title"])},
        {"name": "task_new", "description": "Make a task in your repo: a git worktree with its own branch and an agent started there, with prompt as its first message. Needs [api] create_tasks; the person confirms the first one, so the answer may be pending (check task_list).", "inputSchema": obj(json!({"title": {"type": "string"}, "prompt": {"type": "string"}, "base": {"type": "string"}, "agent": {"type": "string", "enum": ["claude", "codex", "agy", "opencode"]}}), &["title"])},
        {"name": "task_list", "description": "The tasks of your repo with their branch, pane, agent status, diff size and merged PR.", "inputSchema": obj(json!({"all": {"type": "boolean"}}), &[])},
        {"name": "wait", "description": "Wait until the agent in a pane ends its turn (or asks for permission); returns its status. Then read_screen it. One call waits at most 45 s: if it returns {\"status\": \"working\", \"again\": true}, call wait again with the same pane. {\"status\": \"not_started\"} means the agent never started working (the prompt did not arrive).", "inputSchema": obj(json!({"pane": {"type": "integer"}, "timeout_secs": {"type": "integer", "description": "At most 45"}}), &["pane"])},
    ])
}

/// Runs one tool call: `Ok` with the text result, `Err` with the error text.
fn call_tool(name: &str, a: &Value) -> Result<String, String> {
    let pane = a["pane"].as_u64();
    let req = match name {
        "list_panes" => Request::List,
        "read_screen" => Request::ReadScreen { target: pane, lines: a["lines"].as_u64().map(|n| n as usize) },
        "send" => Request::Send {
            target: pane,
            text: a["text"].as_str().ok_or("falta text")?.to_string(),
            enter: a["enter"].as_bool().unwrap_or(false),
        },
        "split" => Request::Split {
            target: None,
            down: a["down"].as_bool().unwrap_or(false),
            cwd: a["cwd"].as_str().map(Into::into).or_else(|| std::env::current_dir().ok()),
            command: a["command"].as_str().map(str::to_string),
            focus: false,
        },
        "notify" => Request::Notify {
            title: a["title"].as_str().ok_or("falta title")?.to_string(),
            body: a["body"].as_str().unwrap_or("").to_string(),
        },
        "task_new" => Request::TaskNew {
            title: a["title"].as_str().ok_or("falta title")?.to_string(),
            base: a["base"].as_str().map(str::to_string),
            agent: a["agent"].as_str().map(str::to_string),
            prompt: a["prompt"].as_str().map(str::to_string),
        },
        "task_list" => Request::TaskList { all: a["all"].as_bool().unwrap_or(false) },
        "wait" => {
            return mcp_wait(pane.ok_or("falta pane")?, a["timeout_secs"].as_u64());
        }
        _ => return Err(format!("no hay una herramienta {name}")),
    };
    let v = api::request(&req)?;
    Ok(match (&req, v) {
        (Request::ReadScreen { .. }, v) => v["text"].as_str().unwrap_or("").to_string(),
        (_, Value::Null) => "ok".into(),
        (_, v) => serde_json::to_string_pretty(&v).unwrap_or_default(),
    })
}

/// Answers one JSON-RPC message; `None` for notifications.
fn handle(msg: &Value, tool: &dyn Fn(&str, &Value) -> Result<String, String>) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "nictalope", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Tools to drive the nictalope terminal this agent runs in: panes, their screens, desktop notifications, and tasks (git worktrees with their own agent)."
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            let args = &msg["params"]["arguments"];
            match tool(name, args) {
                Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            }
        }
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("método desconocido: {method}")}}),
            );
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// The stdio loop: one JSON-RPC message per line in, one per line out.
fn serve(input: impl BufRead, mut out: impl Write) -> i32 {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg, &call_tool),
            Err(_) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "JSON inválido"}})),
        };
        if let Some(r) = reply
            && (writeln!(out, "{r}").is_err() || out.flush().is_err())
        {
            break;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_task_and_wait() {
        assert_eq!(
            parse_task(&s(&["new", "Arreglar", "el", "carrito", "--agent", "codex", "--prompt", "hazlo"])).unwrap(),
            Request::TaskNew {
                title: "Arreglar el carrito".into(),
                base: None,
                agent: Some("codex".into()),
                prompt: Some("hazlo".into())
            }
        );
        assert_eq!(parse_task(&s(&["list", "--all", "--json"])).unwrap(), Request::TaskList { all: true });
        assert!(parse_task(&s(&["new"])).is_err());
        assert!(parse_task(&s(&["borrar"])).is_err());
        assert_eq!(parse_wait(&s(&["--pane", "4", "--timeout", "60"])).unwrap(), (4, 60));
        assert!(parse_wait(&s(&[])).is_err());
    }

    /// Runs `wait_loop` on a list of statuses, one per 1.5 s poll, with a fake clock.
    fn run_wait(statuses: &[&str], limit_secs: u64, seen_working: bool) -> (Result<WaitEnd, String>, usize) {
        let polls = std::cell::Cell::new(0usize);
        let end = wait_loop(
            Duration::from_secs(limit_secs),
            seen_working,
            || {
                let i = polls.get();
                polls.set(i + 1);
                statuses.get(i).or(statuses.last()).map(|s| s.to_string()).ok_or_else(|| "sin estado".to_string())
            },
            || WAIT_EVERY * (polls.get() as u32 - 1),
            || {},
        );
        (end, polls.get())
    }

    #[test]
    fn wait_returns_the_status_after_working_or_on_permission() {
        assert_eq!(run_wait(&["idle", "working", "working", "done"], 1800, false).0, Ok(WaitEnd::Status("done".into())));
        assert_eq!(run_wait(&["working", "permission"], 1800, false).0, Ok(WaitEnd::Status("permission".into())));
        // A repeated MCP call: the agent was working, so `waiting` right away means its turn ended.
        assert_eq!(run_wait(&["waiting"], 45, true), (Ok(WaitEnd::Status("waiting".into())), 1));
    }

    #[test]
    fn wait_says_not_started_when_the_agent_never_works() {
        // 20 s of `idle`: not the idle status, a distinct answer.
        let (end, polls) = run_wait(&["idle"], 1800, false);
        assert_eq!(end, Ok(WaitEnd::NotStarted));
        assert!(WAIT_EVERY * (polls as u32 - 1) >= START_GRACE);
        // A limit shorter than the grace that runs out before it starts.
        assert_eq!(run_wait(&["idle"], 5, false).0, Ok(WaitEnd::NotStarted));
    }

    #[test]
    fn wait_stops_at_the_limit_while_working() {
        let (end, polls) = run_wait(&["working"], MCP_WAIT_CAP.as_secs(), false);
        assert_eq!(end, Ok(WaitEnd::Working));
        assert!(WAIT_EVERY * (polls as u32 - 1) >= MCP_WAIT_CAP);
        assert!(WAIT_EVERY * (polls as u32 - 2) < MCP_WAIT_CAP);
        assert_eq!(run_wait(&[], 45, false).0, Err("sin estado".into()));
    }

    #[test]
    fn mcp_wait_asks_to_be_called_again_only_while_working() {
        assert_eq!(mcp_wait_answer(WaitEnd::Working), (json!({"status": "working", "again": true}), true));
        assert_eq!(mcp_wait_answer(WaitEnd::NotStarted), (json!({"status": "not_started"}), false));
        assert_eq!(mcp_wait_answer(WaitEnd::Status("done".into())), (json!({"status": "done"}), false));
        let tools = tools();
        let wait = tools.as_array().unwrap().iter().find(|t| t["name"] == "wait").unwrap();
        assert!(wait["description"].as_str().unwrap().contains("call wait again"));
    }

    #[test]
    fn requests_travel_as_kebab_case() {
        let v = serde_json::to_value(Request::TaskNew { title: "x".into(), base: None, agent: None, prompt: None }).unwrap();
        assert_eq!(v["cmd"], "task-new");
        let back: Request = serde_json::from_value(json!({"cmd": "task-list"})).unwrap();
        assert_eq!(back, Request::TaskList { all: false });
    }

    #[test]
    fn mcp_initialize_list_and_call() {
        let tool = |name: &str, a: &Value| -> Result<String, String> {
            match name {
                "notify" => Ok(format!("avisé {}", a["title"].as_str().unwrap_or(""))),
                _ => Err("no".into()),
            }
        };
        let init = handle(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}),
            &tool,
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "nictalope");
        assert!(handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), &tool).is_none());
        let list = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), &tool).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"task_new") && names.contains(&"wait"));
        let ok = handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "notify", "arguments": {"title": "listo"}}}), &tool).unwrap();
        assert_eq!(ok["result"]["content"][0]["text"], "avisé listo");
        assert_eq!(ok["result"]["isError"], false);
        let bad =
            handle(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "x", "arguments": {}}}), &tool)
                .unwrap();
        assert_eq!(bad["result"]["isError"], true);
        let unknown = handle(&json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"}), &tool).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn serve_reads_lines_and_answers_each() {
        let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\nbasura\n";
        let mut out = Vec::new();
        serve(input.as_bytes(), &mut out);
        let lines: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[1]["error"]["code"], -32700);
    }
}
