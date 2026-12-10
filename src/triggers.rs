//! Triggers (`[triggers]`, off by default): work that arrives on its own and becomes a **proposal**
//! in the sidebar, never an agent that starts by itself (principle 3).
//!
//! - **Labelled issues:** every `poll_mins`, `gh issue list --label <label>` in each repo of
//!   `[[triggers.issues]]`; an issue not seen before proposes a task.
//! - **A task's CI goes red:** proposes sending the failing checks to its agent (from the app).
//! - **Local webhook:** with `webhook_port`, a POST to `http://127.0.0.1:<port>/task` with
//!   `Authorization: Bearer <webhook_token>` and `{"title": "…", "body": "…", "repo": "…"}` proposes
//!   a task. It only listens on loopback: Slack, Sentry or anything else gets there through a
//!   forwarder the person runs. Bodies are capped at 64 KiB and pending proposals at [`MAX_PENDING`].

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// `[triggers]` in config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TriggersConfig {
    pub enabled: bool,
    /// Minutes between issue polls.
    pub poll_mins: u64,
    /// Propose sending the failing checks to a task's agent when its PR's CI goes red.
    pub ci_failed: bool,
    /// Port of the local webhook (`0` = none). Listens on 127.0.0.1 only.
    pub webhook_port: u16,
    /// Token the webhook asks for (`Authorization: Bearer …`); `secret:name` comes from the vault.
    pub webhook_token: String,
    pub issues: Vec<IssueWatch>,
}

impl Default for TriggersConfig {
    fn default() -> Self {
        Self { enabled: false, poll_mins: 10, ci_failed: true, webhook_port: 0, webhook_token: String::new(), issues: Vec::new() }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct IssueWatch {
    /// The repo folder.
    pub repo: String,
    /// The label that marks an issue for an agent.
    pub label: String,
}

/// Most proposals waiting at once (a noisy webhook cannot fill the sidebar).
pub const MAX_PENDING: usize = 20;
const MAX_BODY: usize = 64 * 1024;
/// Most time one request may take to arrive whole: a slow client cannot hold the webhook.
const DEADLINE: Duration = Duration::from_secs(5);

/// Something that arrived and waits for the person.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Proposal {
    pub id: u64,
    pub title: String,
    /// The first prompt it would carry.
    pub prompt: String,
    /// The repo it is for, if known.
    pub repo: Option<PathBuf>,
    /// Where it came from: `issue`, `webhook`.
    pub source: String,
    /// The issue it came from: number and URL.
    pub issue: Option<(u64, String)>,
}

/// Proposals waiting, and the issues already proposed per repo (so they are not proposed again).
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Store {
    pub pending: Vec<Proposal>,
    pub seen: BTreeMap<String, BTreeSet<u64>>,
}

pub fn store_path() -> PathBuf {
    crate::paths::data_dir().join("triggers.json")
}

impl Store {
    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            crate::state::write_private(path, &json);
        }
    }

    /// Adds a proposal unless the queue is full; true if added.
    pub fn push(&mut self, mut p: Proposal) -> bool {
        if self.pending.len() >= MAX_PENDING {
            return false;
        }
        p.id = self.pending.iter().map(|x| x.id).max().unwrap_or(0).max(unix_now() as u64) + 1;
        self.pending.push(p);
        true
    }

    /// The issues of `list` not proposed before for `repo`, as many as the queue has room for,
    /// marked as seen (those left out come back on a later poll). The first poll of a repo only
    /// marks what is there: a trigger proposes what arrives after it is set up.
    pub fn fresh_issues(&mut self, repo: &Path, list: Vec<crate::tasks::IssueRow>) -> Vec<crate::tasks::IssueRow> {
        let key = repo.to_string_lossy().into_owned();
        let first = !self.seen.contains_key(&key);
        let room = if first { usize::MAX } else { MAX_PENDING.saturating_sub(self.pending.len()) };
        let seen = self.seen.entry(key).or_default();
        let mut new = Vec::new();
        for i in list {
            if new.len() >= room {
                break;
            }
            if seen.insert(i.number) {
                new.push(i);
            }
        }
        if first { Vec::new() } else { new }
    }
}

/// Polls one repo's labelled issues (`gh`, with the environment of the repo folder's profile).
pub fn poll_issues(repo: &Path, label: &str, env: &[(String, String)]) -> Result<Vec<crate::tasks::IssueRow>, String> {
    let out = crate::ship::gh(
        repo,
        &["issue", "list", "--state", "open", "--label", label, "--limit", "50", "--json", "number,title,url"],
        env,
    )?;
    serde_json::from_str(&out).map_err(|e| e.to_string())
}

/// What the webhook received: title, body and optional repo.
#[derive(Debug, PartialEq, Eq)]
pub struct Hook {
    pub title: String,
    pub body: String,
    pub repo: Option<String>,
}

/// The local webhook: a thread on 127.0.0.1 that hands what it accepts to the app.
pub struct Webhook {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub rx: Receiver<Hook>,
    pub port: u16,
}

impl Drop for Webhook {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wake the accept loop so it sees the flag, and wait for it to let go of the port (a
        // restart on the same port binds right after). A request in flight ends by [`DEADLINE`].
        let woke = TcpStream::connect_timeout(&([127, 0, 0, 1], self.port).into(), Duration::from_millis(200)).is_ok();
        if let Some(t) = self.thread.take()
            && woke
        {
            let _ = t.join();
        }
    }
}

impl Webhook {
    pub fn start(port: u16, token: String, wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        if token.trim().len() < 16 {
            return Err("el webhook necesita [triggers] webhook_token de 16 caracteres o más".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("nictalope-webhook".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(s) = stream {
                        handle(s, &token, &tx);
                        wake();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { stop, thread: Some(thread), rx, port })
    }
}

fn handle(mut s: TcpStream, token: &str, tx: &Sender<Hook>) {
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let (status, body) =
        match read_request(&mut s, Instant::now() + DEADLINE).and_then(|(head, body)| accept(&head, &body, token)) {
            Ok(hook) => {
                let _ = tx.send(hook);
                ("202 Accepted", "{\"ok\":true}")
            }
            Err(code) => (code, "{\"ok\":false}"),
        };
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// One read that gives up at `deadline` (the time left, not a fresh timeout per read).
fn read_until(s: &mut TcpStream, chunk: &mut [u8], deadline: Instant) -> Result<usize, &'static str> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("408 Request Timeout");
    }
    s.set_read_timeout(Some(left)).map_err(|_| "400 Bad Request")?;
    s.read(chunk).map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => "408 Request Timeout",
        _ => "400 Bad Request",
    })
}

fn read_request(s: &mut TcpStream, deadline: Instant) -> Result<(String, Vec<u8>), &'static str> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = read_until(s, &mut chunk, deadline)?;
        if n == 0 {
            return Err("400 Bad Request");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 16 * 1024 {
            return Err("431 Request Header Fields Too Large");
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let len: usize = header(&head, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return Err("413 Payload Too Large");
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        let n = read_until(s, &mut chunk, deadline)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Ok((head, body))
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// Checks the method, path, token and body of a request.
fn accept(head: &str, body: &[u8], token: &str) -> Result<Hook, &'static str> {
    let first = head.lines().next().unwrap_or("");
    if !first.starts_with("POST /task ") {
        return Err("404 Not Found");
    }
    // The auth scheme is case-insensitive (RFC 9110): `bearer x` is as good as `Bearer x`.
    let given = header(head, "authorization")
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map_or("", |(_, t)| t);
    if !crate::bridge::same_token(given.trim(), token.trim()) {
        return Err("401 Unauthorized");
    }
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|_| "400 Bad Request")?;
    let title = v["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or("400 Bad Request")?;
    Ok(Hook {
        title: title.chars().take(200).collect(),
        body: v["body"].as_str().unwrap_or("").chars().take(20_000).collect(),
        repo: v["repo"].as_str().map(str::to_string),
    })
}

/// The webhook token: the value as is, or from the vault for `secret:name`.
pub fn token(cfg: &TriggersConfig) -> String {
    match crate::secrets::reference(&cfg.webhook_token) {
        Some(name) => crate::secrets::get(name).unwrap_or_default(),
        None => cfg.webhook_token.clone(),
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::IssueRow;

    fn issue(n: u64) -> IssueRow {
        IssueRow { number: n, title: format!("i{n}"), url: format!("u{n}") }
    }

    #[test]
    fn first_poll_marks_and_later_ones_propose_only_new_issues() {
        let mut s = Store::default();
        let repo = Path::new("/r");
        assert!(s.fresh_issues(repo, vec![issue(1), issue(2)]).is_empty());
        let new = s.fresh_issues(repo, vec![issue(1), issue(2), issue(3)]);
        assert_eq!(new, vec![issue(3)]);
        assert!(s.fresh_issues(repo, vec![issue(3)]).is_empty());
    }

    #[test]
    fn issues_left_out_of_a_full_queue_come_back_later() {
        let mut s = Store::default();
        let repo = Path::new("/r");
        assert!(s.fresh_issues(repo, vec![issue(1)]).is_empty());
        let p = Proposal { id: 0, title: "x".into(), prompt: String::new(), repo: None, source: "webhook".into(), issue: None };
        for _ in 0..MAX_PENDING - 1 {
            assert!(s.push(p.clone()));
        }
        // Room for one: only that one is marked as seen.
        assert_eq!(s.fresh_issues(repo, vec![issue(1), issue(2), issue(3)]), vec![issue(2)]);
        assert!(s.push(p.clone()));
        assert!(s.fresh_issues(repo, vec![issue(3)]).is_empty(), "the queue is full");
        s.pending.clear();
        assert_eq!(s.fresh_issues(repo, vec![issue(2), issue(3)]), vec![issue(3)]);
    }

    #[test]
    fn the_queue_has_a_ceiling() {
        let mut s = Store::default();
        let p = Proposal { id: 0, title: "x".into(), prompt: String::new(), repo: None, source: "webhook".into(), issue: None };
        for _ in 0..MAX_PENDING {
            assert!(s.push(p.clone()));
        }
        assert!(!s.push(p));
        let ids: BTreeSet<u64> = s.pending.iter().map(|p| p.id).collect();
        assert_eq!(ids.len(), MAX_PENDING);
    }

    #[test]
    fn accepts_only_a_post_with_the_token_and_a_title() {
        let tok = "0123456789abcdef0123";
        let head = |line: &str, auth: &str| format!("{line}\r\nHost: x\r\nAuthorization: Bearer {auth}\r\n\r\n");
        let body = br#"{"title":" Arreglar el login ","body":"falla en Safari","repo":"tienda"}"#;
        assert_eq!(
            accept(&head("POST /task HTTP/1.1", tok), body, tok),
            Ok(Hook { title: "Arreglar el login".into(), body: "falla en Safari".into(), repo: Some("tienda".into()) })
        );
        assert_eq!(accept(&head("POST /task HTTP/1.1", "otro"), body, tok), Err("401 Unauthorized"));
        let lower = format!("POST /task HTTP/1.1\r\nauthorization: bearer {tok}\r\n\r\n");
        assert!(accept(&lower, body, tok).is_ok(), "the scheme is case-insensitive");
        let basic = format!("POST /task HTTP/1.1\r\nAuthorization: Basic {tok}\r\n\r\n");
        assert_eq!(accept(&basic, body, tok), Err("401 Unauthorized"));
        let bare = format!("POST /task HTTP/1.1\r\nAuthorization: {tok}\r\n\r\n");
        assert_eq!(accept(&bare, body, tok), Err("401 Unauthorized"));
        assert_eq!(accept(&head("GET /task HTTP/1.1", tok), body, tok), Err("404 Not Found"));
        assert_eq!(accept(&head("POST /task HTTP/1.1", tok), br#"{"title":""}"#, tok), Err("400 Bad Request"));
    }

    #[test]
    fn webhook_over_loopback() {
        let tok = "0123456789abcdef0123".to_string();
        let Ok(hook) = Webhook::start(0, tok.clone(), || {}) else { return };
        assert!(Webhook::start(0, "corto".into(), || {}).is_err());
        let body = r#"{"title":"Desde Sentry","body":"TypeError en checkout"}"#;
        let mut s = TcpStream::connect(("127.0.0.1", hook.port)).unwrap();
        write!(
            s,
            "POST /task HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {tok}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        let _ = s.read_to_string(&mut reply);
        assert!(reply.starts_with("HTTP/1.1 202"), "{reply}");
        let got = hook.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(got.title, "Desde Sentry");
        // Dropping it waits for its thread: a restart on the same port binds (allowing the kernel a
        // moment under a loaded test run; Windows may hold it longer, and the app retries there).
        let port = hook.port;
        drop(hook);
        if cfg!(unix) {
            let mut again = Webhook::start(port, tok.clone(), || {});
            for _ in 0..10 {
                if again.is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
                again = Webhook::start(port, tok.clone(), || {});
            }
            assert!(again.is_ok(), "the port is free again: {:?}", again.err());
        }
    }

    #[test]
    fn a_slow_client_gets_a_timeout_not_the_webhook() {
        let Ok(l) = TcpListener::bind(("127.0.0.1", 0)) else { return };
        let mut c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (mut s, _) = l.accept().unwrap();
        // It sends part of the head and stalls: the request ends at the deadline.
        c.write_all(b"POST /task HTTP/1.1\r\n").unwrap();
        let start = Instant::now();
        assert_eq!(read_request(&mut s, Instant::now() + Duration::from_millis(300)), Err("408 Request Timeout"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
