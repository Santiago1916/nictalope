//! What the PR says back: unresolved review threads, review and conversation comments, and the
//! failing checks with the end of their logs, read with `gh` so they can go to the agent as one
//! prompt (`pr_feedback_view.rs`).
//!
//! Everything runs with the pane profile's environment, off the UI thread. A log is cut to its
//! last [`LOG_LINES`] lines and goes through the secrets guard before it reaches a prompt.

use std::path::Path;

use serde_json::Value;

use crate::ship;

/// How much of a failing job's log goes to the agent.
pub const LOG_LINES: usize = 80;

/// One thing the person can pick to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// An unresolved review thread on a line.
    Thread { path: String, line: Option<u64>, outdated: bool, comments: Vec<(String, String)> },
    /// A review summary or a conversation comment.
    Comment { author: String, body: String },
    /// A failing check, with the end of its log once read.
    Check { name: String, link: String, job: Option<u64>, log: Option<String> },
}

/// What the PR of a branch has to say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Feedback {
    pub number: u64,
    pub url: String,
    pub items: Vec<Item>,
    /// Why the review threads could not be read (the rest still came), to show in the dialog.
    pub threads_error: Option<String>,
}

/// Reads the PR of `branch`: threads, comments and failing checks (with their logs).
pub fn load(root: &Path, branch: &str, env: &[(String, String)]) -> Result<Feedback, String> {
    let pr = ship::gh(root, &["pr", "view", branch, "--json", "number,url,comments,reviews"], env)?;
    let v: Value = serde_json::from_str(&pr).map_err(|e| e.to_string())?;
    let mut fb = Feedback {
        number: v["number"].as_u64().unwrap_or(0),
        url: v["url"].as_str().unwrap_or("").to_string(),
        items: Vec::new(),
        threads_error: None,
    };
    match threads(root, fb.number, env) {
        Ok(t) => fb.items.extend(t),
        Err(e) => fb.threads_error = Some(first_line(&e)),
    }
    fb.items.extend(parse_comments(&v));
    let n = fb.number.to_string();
    // `gh pr checks` exits 1 when a check fails, which is exactly when it matters: read its output anyway.
    let checks = match ship::gh(root, &["pr", "checks", &n, "--json", "name,bucket,link"], env) {
        Ok(out) => out,
        Err(e) if e.trim_start().starts_with('[') => e,
        Err(_) => String::new(),
    };
    for mut item in parse_checks(&checks) {
        if let Item::Check { job: Some(job), log, .. } = &mut item {
            let job = job.to_string();
            *log = ship::gh(root, &["run", "view", "--job", &job, "--log-failed"], env).ok().map(|l| tail_log(&l, LOG_LINES));
        }
        fb.items.push(item);
    }
    Ok(fb)
}

/// The unresolved review threads of PR `n` in the repo at `root`.
fn threads(root: &Path, n: u64, env: &[(String, String)]) -> Result<Vec<Item>, String> {
    let repo = ship::gh(root, &["repo", "view", "--json", "owner,name"], env)?;
    let r: Value = serde_json::from_str(&repo).map_err(|e| e.to_string())?;
    let (owner, name) = (r["owner"]["login"].as_str().unwrap_or(""), r["name"].as_str().unwrap_or(""));
    let args = threads_args(owner, name, n);
    let out = ship::gh(root, &args.iter().map(String::as_str).collect::<Vec<_>>(), env)?;
    let v: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
    if let Some(msg) = v["errors"][0]["message"].as_str() {
        return Err(msg.to_string());
    }
    Ok(parse_threads(&out))
}

/// `gh api graphql` arguments. `-F` would turn a repo named `2048`, `true` or `null` into a number,
/// a bool or null (and `String!` rejects it): owner, name and query go as strings with `-f`, and only
/// the PR number is typed.
fn threads_args(owner: &str, name: &str, n: u64) -> Vec<String> {
    let mut args: Vec<String> = vec!["api".into(), "graphql".into()];
    for (flag, kv) in [
        ("-f", format!("query={THREADS}")),
        ("-f", format!("owner={owner}")),
        ("-f", format!("name={name}")),
        ("-F", format!("n={n}")),
    ] {
        args.push(flag.into());
        args.push(kv);
    }
    args
}

/// The first non-empty line of an error, cut to fit a hint.
fn first_line(e: &str) -> String {
    let l = e.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("?");
    if l.chars().count() > 200 { format!("{}…", l.chars().take(200).collect::<String>()) } else { l.to_string() }
}

const THREADS: &str = "query($owner:String!,$name:String!,$n:Int!){repository(owner:$owner,name:$name){pullRequest(number:$n){reviewThreads(first:100){nodes{isResolved isOutdated path line originalLine comments(first:30){nodes{author{login} body}}}}}}}";

fn parse_threads(json: &str) -> Vec<Item> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let nodes = &v["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"];
    nodes
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| !t["isResolved"].as_bool().unwrap_or(false))
        .map(|t| Item::Thread {
            path: t["path"].as_str().unwrap_or("").to_string(),
            line: t["line"].as_u64().or_else(|| t["originalLine"].as_u64()),
            outdated: t["isOutdated"].as_bool().unwrap_or(false),
            comments: t["comments"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    (
                        c["author"]["login"].as_str().unwrap_or("?").to_string(),
                        c["body"].as_str().unwrap_or("").trim().to_string(),
                    )
                })
                .filter(|(_, b)| !b.is_empty())
                .collect(),
        })
        .filter(|t| matches!(t, Item::Thread { comments, .. } if !comments.is_empty()))
        .collect()
}

/// Review summaries with a body and conversation comments, oldest first.
fn parse_comments(v: &Value) -> Vec<Item> {
    let mut out: Vec<(String, Item)> = Vec::new();
    for key in ["reviews", "comments"] {
        for c in v[key].as_array().into_iter().flatten() {
            let body = c["body"].as_str().unwrap_or("").trim();
            if body.is_empty() {
                continue;
            }
            let when = c["submittedAt"].as_str().or_else(|| c["createdAt"].as_str()).unwrap_or("").to_string();
            let author = c["author"]["login"].as_str().unwrap_or("?").to_string();
            out.push((when, Item::Comment { author, body: body.to_string() }));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|(_, i)| i).collect()
}

fn parse_checks(json: &str) -> Vec<Item> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["bucket"].as_str() == Some("fail"))
        .map(|c| {
            let link = c["link"].as_str().unwrap_or("").to_string();
            Item::Check { name: c["name"].as_str().unwrap_or("?").to_string(), job: job_id(&link), link, log: None }
        })
        .collect()
}

/// The job id of an Actions link: `…/actions/runs/<run>/job/<job>`.
fn job_id(link: &str) -> Option<u64> {
    let (_, rest) = link.split_once("/job/")?;
    rest.split(['/', '?', '#']).next()?.parse().ok()
}

/// The last `n` lines of a `--log-failed` output, without its `job<TAB>step<TAB>` prefix and the
/// timestamp at the start of each line.
pub fn tail_log(log: &str, n: usize) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let from = lines.len().saturating_sub(n);
    lines[from..]
        .iter()
        .map(|l| {
            let text = l.splitn(3, '\t').nth(2).unwrap_or(l);
            // `2026-12-09T10:11:12.1234567Z text`
            match text.split_once(' ') {
                Some((ts, rest)) if ts.len() >= 20 && ts.ends_with('Z') && ts.as_bytes()[4] == b'-' => rest,
                _ => text,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The prompt with the chosen items, numbered.
pub fn prompt(fb: &Feedback, items: &[&Item], intro: &str) -> String {
    let mut out = intro.replace("{n}", &fb.number.to_string());
    out.push('\n');
    for (i, item) in items.iter().enumerate() {
        out.push_str(&format!("\n{}. ", i + 1));
        match item {
            Item::Thread { path, line, outdated, comments } => {
                match line {
                    Some(l) => out.push_str(&format!("{path}:{l}")),
                    None => out.push_str(path),
                }
                if *outdated {
                    out.push_str(" (outdated)");
                }
                out.push('\n');
                for (who, body) in comments {
                    out.push_str(&format!("   @{who}: {}\n", indent(body)));
                }
            }
            Item::Comment { author, body } => out.push_str(&format!("@{author}: {}\n", indent(body))),
            Item::Check { name, link, log, .. } => {
                out.push_str(&format!("Check \"{name}\" failed: {link}\n"));
                if let Some(l) = log.as_deref().filter(|l| !l.trim().is_empty()) {
                    out.push_str("   ```\n");
                    for line in l.lines() {
                        out.push_str(&format!("   {line}\n"));
                    }
                    out.push_str("   ```\n");
                }
            }
        }
    }
    out.trim_end().to_string()
}

fn indent(s: &str) -> String {
    s.lines().collect::<Vec<_>>().join("\n   ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_unresolved_threads_only() {
        let json = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
            {"isResolved":false,"isOutdated":false,"path":"src/a.rs","line":12,"originalLine":10,
             "comments":{"nodes":[{"author":{"login":"ana"},"body":"¿Y si viene vacío?"},{"author":{"login":"yo"},"body":" "}]}},
            {"isResolved":true,"isOutdated":false,"path":"src/b.rs","line":1,"comments":{"nodes":[{"author":{"login":"ana"},"body":"ok"}]}},
            {"isResolved":false,"isOutdated":true,"path":"src/c.rs","line":null,"originalLine":7,
             "comments":{"nodes":[{"author":{"login":"bob"},"body":"renombrar"}]}}
        ]}}}}}"#;
        let t = parse_threads(json);
        assert_eq!(t.len(), 2);
        assert_eq!(
            t[0],
            Item::Thread {
                path: "src/a.rs".into(),
                line: Some(12),
                outdated: false,
                comments: vec![("ana".into(), "¿Y si viene vacío?".into())]
            }
        );
        assert!(matches!(&t[1], Item::Thread { line: Some(7), outdated: true, .. }));
    }

    #[test]
    fn comments_and_failing_checks() {
        let v: Value = serde_json::from_str(
            r#"{"number":5,"url":"u","reviews":[{"author":{"login":"ana"},"body":"Faltan tests","submittedAt":"2026-12-02T00:00:00Z"},{"author":{"login":"x"},"body":"","submittedAt":"2026-12-01T00:00:00Z"}],
                "comments":[{"author":{"login":"bob"},"body":"¿Probaste en Windows?","createdAt":"2026-12-01T00:00:00Z"}]}"#,
        )
        .unwrap();
        let c = parse_comments(&v);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], Item::Comment { author: "bob".into(), body: "¿Probaste en Windows?".into() });
        let checks = parse_checks(
            r#"[{"bucket":"fail","link":"https://github.com/o/r/actions/runs/48/job/148","name":"build (linux)"},
                {"bucket":"pass","link":"x","name":"ok"}]"#,
        );
        assert_eq!(
            checks,
            vec![Item::Check {
                name: "build (linux)".into(),
                link: "https://github.com/o/r/actions/runs/48/job/148".into(),
                job: Some(148),
                log: None
            }]
        );
        assert_eq!(job_id("https://x/actions/runs/1/job/22?pr=3"), Some(22));
        assert_eq!(job_id("https://ci.example/build/9"), None);
    }

    #[test]
    fn graphql_strings_go_untyped_and_only_the_number_is_typed() {
        let args = threads_args("2048", "null", 7);
        let pairs: Vec<(&str, &str)> = args[2..].chunks(2).map(|c| (c[0].as_str(), c[1].as_str())).collect();
        assert_eq!(&args[..2], ["api", "graphql"]);
        assert_eq!(pairs[0].0, "-f");
        assert!(pairs[0].1.starts_with("query=query("));
        assert_eq!(&pairs[1..], [("-f", "owner=2048"), ("-f", "name=null"), ("-F", "n=7")]);
        assert_eq!(first_line("\n  HTTP 401: Bad credentials\nmore"), "HTTP 401: Bad credentials");
        assert_eq!(first_line(&"x".repeat(300)).chars().count(), 201);
    }

    #[test]
    fn trims_log_prefixes_and_builds_the_prompt() {
        let log = "build\tRun tests\t2026-12-09T10:11:12.1234567Z test a ... ok\nbuild\tRun tests\t2026-12-09T10:11:13.0000000Z error[E0308]: mismatched types\n";
        assert_eq!(tail_log(log, 1), "error[E0308]: mismatched types");
        assert_eq!(tail_log("sin prefijo", 5), "sin prefijo");
        let fb = Feedback { number: 5, url: "u".into(), ..Default::default() };
        let thread = Item::Thread {
            path: "a.rs".into(),
            line: Some(3),
            outdated: false,
            comments: vec![("ana".into(), "uno\ndos".into())],
        };
        let check = Item::Check { name: "ci".into(), link: "l".into(), job: None, log: Some("boom".into()) };
        let p = prompt(&fb, &[&thread, &check], "PR #{n}:");
        assert_eq!(p, "PR #5:\n\n1. a.rs:3\n   @ana: uno\n   dos\n\n2. Check \"ci\" failed: l\n   ```\n   boom\n   ```");
    }
}
