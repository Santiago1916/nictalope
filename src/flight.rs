//! Grabadora de vuelo: la línea de tiempo de lo que hizo el agente de un panel.
//!
//! Dos fuentes, que se combinan:
//!
//! - **En vivo**: los cambios de estado que avisan los hooks de Claude y el puente de los demás
//!   agentes (`agent_bridge.rs`), con su hora. Se guardan en memoria y, si se sabe la sesión, en
//!   `<datos>/flight/<sesión>.jsonl` (una línea por cambio), así no se pierden al reabrir la app.
//! - **El transcript** de Claude Code: lo que pasó antes de abrir la app sale de los timestamps de
//!   los mensajes, y de ahí salen también las herramientas, los prompts y los tokens de cada turno.
//!
//! Donde hay registro en vivo, gana (sabe con precisión cuándo esperó un permiso); fuera de esos
//! tramos se usa lo reconstruido del transcript.
//!
//! Retention of `<data>/flight/`: each file is trimmed to its last 1 MiB once it passes 2 MiB
//! (written to a temporary file and renamed, so a crash never leaves it cut in half); at startup
//! ([`sweep`]) files untouched for [`MAX_AGE_DAYS`] are deleted, and then the oldest ones until the
//! folder is under [`MAX_TOTAL_BYTES`]. Files are `0600` and the folder `0700` on Unix.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::layout::PaneId;
use crate::metrics::Tokens;

/// Milisegundos Unix.
pub type Ms = i64;

/// Terminado el turno, el agente «te espera» hasta este tiempo; después cuenta como inactivo.
pub const IDLE_AFTER: Ms = 5 * 60 * 1000;
/// Un turno sin cierre en el transcript y sin actividad hace tanto se da por terminado.
const STALE: Ms = 10 * 60 * 1000;
/// Herramientas guardadas en memoria por panel (las del puente en vivo).
const MAX_LIVE_TOOLS: usize = 2000;
/// A session log past this size is trimmed to its last [`KEEP_LOG_BYTES`].
const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_LOG_BYTES: usize = 1024 * 1024;
/// Session logs not written for this many days are deleted at startup.
pub const MAX_AGE_DAYS: u64 = 60;
/// The whole `flight/` folder is kept under this size at startup (oldest logs go first).
pub const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

pub fn now_ms() -> Ms {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as Ms).unwrap_or(0)
}

/// `2026-11-09T22:15:42.298Z` a milisegundos Unix.
pub fn parse_ms(s: &str) -> Option<Ms> {
    let secs = crate::metrics::parse_ts(s)?;
    let frac = s.get(19..).and_then(|r| r.strip_prefix('.')).unwrap_or("");
    let digits: String = frac.chars().take_while(char::is_ascii_digit).take(3).collect();
    let ms = if digits.is_empty() { 0 } else { digits.parse::<i64>().unwrap_or(0) * 10_i64.pow(3 - digits.len() as u32) };
    Some(secs * 1000 + ms)
}

// ------------------------------------------------------------------ estados

/// Un cambio de estado, tal como se registra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Sesión abierta, sin turno todavía.
    Idle,
    Working,
    /// Pidiendo permiso.
    Asking,
    /// Terminó el turno: espera tu próximo mensaje.
    Done,
}

impl Mark {
    fn key(self) -> &'static str {
        match self {
            Mark::Idle => "idle",
            Mark::Working => "working",
            Mark::Asking => "asking",
            Mark::Done => "done",
        }
    }

    fn from_key(s: &str) -> Option<Self> {
        Some(match s {
            "idle" => Mark::Idle,
            "working" => Mark::Working,
            "asking" => Mark::Asking,
            "done" => Mark::Done,
            _ => return None,
        })
    }
}

/// El estado nuevo según lo que dicen los hooks (`None` si no cambió).
pub fn next_mark(prev: Option<Mark>, working: bool, asking: bool) -> Option<Mark> {
    let now = if asking {
        Mark::Asking
    } else if working {
        Mark::Working
    } else {
        match prev {
            Some(Mark::Working | Mark::Asking) => Mark::Done,
            Some(m) => m,
            None => Mark::Idle,
        }
    };
    (prev != Some(now)).then_some(now)
}

/// Lo que muestra la barra: trabajando, esperándote o inactivo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    Working,
    Waiting,
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: Ms,
    pub end: Ms,
    pub phase: Phase,
}

/// Arma los tramos entre `start` y `end` a partir de los cambios de estado (ordenados).
pub fn spans(marks: &[(Ms, Mark)], start: Ms, end: Ms, idle_after: Ms) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut push = |a: Ms, b: Ms, phase: Phase| {
        if b <= a {
            return;
        }
        match out.last_mut() {
            Some(l) if l.phase == phase && l.end == a => l.end = b,
            _ => out.push(Span { start: a, end: b, phase }),
        }
    };
    for (i, &(t, m)) in marks.iter().enumerate() {
        let next = marks.get(i + 1).map(|x| x.0).unwrap_or(end).min(end);
        let t = t.max(start);
        if next <= t {
            continue;
        }
        match m {
            Mark::Working => push(t, next, Phase::Working),
            Mark::Asking => push(t, next, Phase::Waiting),
            Mark::Idle => push(t, next, Phase::Idle),
            Mark::Done => {
                let cut = (t + idle_after).min(next);
                push(t, cut, Phase::Waiting);
                push(cut, next, Phase::Idle);
            }
        }
    }
    out
}

/// El último estado que había en `t` según `marks` (ordenados).
fn state_at(marks: &[(Ms, Mark)], t: Ms) -> Option<Mark> {
    marks.iter().take_while(|(at, _)| *at <= t).last().map(|(_, m)| *m)
}

/// Junta lo reconstruido del transcript con los registros en vivo. Cada registro es una ejecución
/// de la app (`abierto` = la de ahora, que sigue hasta `now`); dentro de lo que cubre, gana.
pub fn merge(transcript: &[(Ms, Mark)], runs: &[(Vec<(Ms, Mark)>, bool)], now: Ms) -> Vec<(Ms, Mark)> {
    let covered: Vec<(Ms, Ms)> = runs
        .iter()
        .filter_map(|(m, open)| {
            let first = m.first()?.0;
            Some((first, if *open { now.max(first) } else { m.last()?.0 }))
        })
        .collect();
    let inside = |t: Ms| covered.iter().any(|&(a, b)| a <= t && t <= b);
    let mut out: Vec<(Ms, Mark)> = transcript.iter().copied().filter(|(t, _)| !inside(*t)).collect();
    for (marks, open) in runs {
        out.extend(marks.iter().copied());
        // Al cerrar la app el registro se corta: desde ahí manda el transcript (o, sin él, inactivo).
        if !open && let Some(&(end, _)) = marks.last() {
            out.push((end, state_at(transcript, end).unwrap_or(Mark::Idle)));
        }
    }
    out.sort_by_key(|(t, _)| *t);
    out
}

// ------------------------------------------------------------------ eventos

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tool {
    pub at: Ms,
    /// Cuándo llegó el resultado.
    pub end: Option<Ms>,
    pub name: String,
    /// La entrada resumida (comando, archivo, patrón…), en una línea.
    pub summary: String,
    pub failed: bool,
    /// Primera línea del error, si falló.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prompt {
    pub at: Ms,
    pub text: String,
    /// Cuántos prompts iguales hubo antes (para encontrar el turno en el lector).
    pub nth: usize,
}

impl Prompt {
    /// Primeras líneas para el tooltip de la línea de tiempo, con los secretos tapados si `mask`.
    /// `self.text` queda intacto para encontrar el turno al abrirlo en el lector.
    pub fn preview(&self, mask: bool) -> String {
        let text = if mask {
            std::borrow::Cow::Owned(crate::secrets_guard::redact(&self.text))
        } else {
            std::borrow::Cow::Borrowed(self.text.as_str())
        };
        let body: String = text.lines().take(6).collect::<Vec<_>>().join("\n");
        if body.chars().count() > 400 { format!("{}…", body.chars().take(400).collect::<String>()) } else { body }
    }
}

/// Un turno: de tu mensaje a la última respuesta, con los tokens que gastó.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub start: Ms,
    pub end: Ms,
    pub tokens: Tokens,
}

/// Lo que se reconstruye de un transcript de Claude Code.
#[derive(Clone, Debug, Default)]
pub struct Transcript {
    pub marks: Vec<(Ms, Mark)>,
    pub tools: Vec<Tool>,
    pub prompts: Vec<Prompt>,
    pub turns: Vec<Turn>,
    pub first: Option<Ms>,
    pub last: Option<Ms>,
}

/// Una línea, sin saltos y con «…» si se pasa de `max` caracteres.
fn one_line(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max { format!("{}…", flat.chars().take(max).collect::<String>()) } else { flat }
}

/// Texto representativo de la entrada de una herramienta (con rutas relativas a `cwd`), sin cortar ni tapar.
pub fn tool_text(input: &Value, cwd: Option<&str>) -> String {
    let field = ["command", "file_path", "notebook_path", "pattern", "url", "query", "description", "prompt", "path"]
        .iter()
        .find_map(|k| input[*k].as_str().filter(|s| !s.trim().is_empty()));
    let text = match field {
        Some(s) => s.to_string(),
        None if input.is_null() => String::new(),
        None => input.to_string(),
    };
    match cwd.map(|c| c.trim_end_matches(['/', '\\'])) {
        Some(c) if !c.is_empty() => text.replace(&format!("{c}/"), "").replace(&format!("{c}\\"), ""),
        _ => text,
    }
}

fn summarize_text(text: &str, mask: bool) -> String {
    // Acotar antes de tapar: `one_line` solo conserva 90 caracteres, no hace falta escanear cientos de KB.
    let bounded: std::borrow::Cow<'_, str> = if text.len() > 1024 {
        std::borrow::Cow::Owned(text.chars().take(1024).collect())
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    if mask { one_line(&crate::secrets_guard::redact(&bounded), 90) } else { one_line(&bounded, 90) }
}

/// La entrada de una herramienta en pocas palabras (rutas relativas a la carpeta del agente), con
/// los secretos tapados si `mask`.
pub fn summarize(input: &Value, cwd: Option<&str>, mask: bool) -> String {
    summarize_text(&tool_text(input, cwd), mask)
}

/// El texto de un `tool_result` (cadena o bloques).
fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(_) => crate::reader::text_blocks(content).join("\n"),
        _ => String::new(),
    }
}

/// ¿Esta herramienta tuvo que esperar tu permiso? Claude lo anota en la línea del resultado: lo
/// decidiste tú en su diálogo (`user_*`), o un hook `PermissionRequest` (el de la bandeja de
/// nictalope, que solo corre cuando habría diálogo). Los `PreToolUse` deciden solos: no cuentan.
fn asked_you(v: &Value) -> bool {
    let d = &v["permissionDecision"];
    let source = d["source"].as_str().unwrap_or("");
    source.starts_with("user")
        || (source == "hook" && d["reasonCode"] != "hook:PreToolUse")
        || v["toolDenialKind"] == "user-rejected"
}

#[derive(Deserialize)]
struct FastFlightLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    subtype: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "isMeta", default)]
    is_meta: bool,
    #[serde(rename = "isCompactSummary", default)]
    is_compact: bool,
    #[serde(rename = "permissionDecision")]
    perm: Option<FastPerm>,
    #[serde(rename = "toolDenialKind")]
    denial_kind: Option<String>,
    message: Option<FastFlightMsg>,
}

#[derive(Deserialize)]
struct FastPerm {
    source: Option<String>,
    #[serde(rename = "reasonCode")]
    reason_code: Option<String>,
}

#[derive(Deserialize)]
struct FastFlightMsg {
    id: Option<String>,
    stop_reason: Option<String>,
    usage: Option<FastUsage>,
    content: Option<crate::reader::ContentBlocks<FastBlock>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FastUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation: Option<FastCache>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FastCache {
    ephemeral_1h_input_tokens: u64,
}

#[derive(Deserialize)]
struct FastBlock {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    id: Option<String>,
    name: Option<String>,
    input: Option<Value>,
    tool_use_id: Option<String>,
}

fn fast_asked_you(perm: Option<&FastPerm>, denial: Option<&str>) -> bool {
    let source = perm.and_then(|p| p.source.as_deref()).unwrap_or("");
    let reason = perm.and_then(|p| p.reason_code.as_deref()).unwrap_or("");
    source.starts_with("user") || (source == "hook" && reason != "hook:PreToolUse") || denial == Some("user-rejected")
}

#[derive(Default)]
struct TranscriptParser {
    t: Transcript,
    pending: HashMap<String, usize>,
    usage: HashMap<u64, (usize, Tokens)>,
    loose: Vec<(usize, Tokens)>,
    seen_prompts: HashMap<String, usize>,
    open: bool,
    last: Ms,
    ended: bool,
    mask: bool,
}

impl TranscriptParser {
    fn new(mask: bool) -> Self {
        Self { mask, ..Default::default() }
    }

    fn close_turn(t: &mut Transcript, open: &mut bool, at: Ms) {
        if let Some(turn) = t.turns.last_mut() {
            turn.end = turn.end.max(at);
        }
        t.marks.push((at, Mark::Done));
        *open = false;
    }

    fn feed(&mut self, line: &str) {
        if !line.contains("\"user\"") && !line.contains("\"assistant\"") && !line.contains("\"system\"") {
            return;
        }
        if line.contains("\"is_error\"") && line.contains("true") {
            self.feed_error_line(line);
        } else {
            self.feed_fast_line(line);
        }
    }

    fn feed_fast_line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<FastFlightLine>(line) else { return };
        let kind = v.kind.as_deref().unwrap_or("");
        if !matches!(kind, "user" | "assistant" | "system") || v.is_sidechain || v.is_meta || v.is_compact {
            return;
        }
        let Some(ts) = v.timestamp.as_deref().and_then(parse_ms) else { return };
        self.t.first = Some(self.t.first.map_or(ts, |f| f.min(ts)));
        self.t.last = Some(self.t.last.map_or(ts, |l| l.max(ts)));
        match kind {
            "user" => {
                let asked = fast_asked_you(v.perm.as_ref(), v.denial_kind.as_deref());
                let mut texts = Vec::new();
                if let Some(msg) = v.message {
                    match msg.content {
                        Some(crate::reader::ContentBlocks::Text(s)) => texts.push(s),
                        Some(crate::reader::ContentBlocks::Blocks(items)) => {
                            for b in items {
                                match b.kind.as_deref() {
                                    Some("tool_result") => {
                                        let Some(&i) = b.tool_use_id.as_deref().and_then(|id| self.pending.get(id)) else {
                                            continue;
                                        };
                                        let tool = &mut self.t.tools[i];
                                        tool.end = Some(ts);
                                        if asked {
                                            self.t.marks.push((tool.at, Mark::Asking));
                                            self.t.marks.push((ts, Mark::Working));
                                        }
                                        self.last = self.last.max(ts);
                                        self.ended = false;
                                    }
                                    Some("text") => {
                                        if let Some(t) = b.text {
                                            texts.push(t);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.handle_user_prompt(&texts.join("\n\n"), ts);
            }
            "assistant" => {
                if !self.open {
                    self.t.turns.push(Turn { start: ts, end: ts, tokens: Tokens::default() });
                    self.t.marks.push((ts, Mark::Working));
                    self.open = true;
                }
                let cwd = v.cwd.as_deref();
                let req_id = v.request_id.unwrap_or_default();
                if let Some(msg) = v.message {
                    if let Some(crate::reader::ContentBlocks::Blocks(items)) = msg.content {
                        for b in items.into_iter().filter(|b| b.kind.as_deref() == Some("tool_use")) {
                            let id = b.id.unwrap_or_default();
                            if !id.is_empty() && self.pending.contains_key(&id) {
                                continue;
                            }
                            let input = b.input.unwrap_or(Value::Null);
                            self.t.tools.push(Tool {
                                at: ts,
                                name: b.name.unwrap_or_else(|| "?".into()),
                                summary: summarize(&input, cwd, self.mask),
                                ..Default::default()
                            });
                            self.pending.insert(id, self.t.tools.len() - 1);
                        }
                    }
                    let turn = self.t.turns.len() - 1;
                    if let Some(u) = msg.usage {
                        let one_hour = u
                            .cache_creation
                            .as_ref()
                            .map(|c| c.ephemeral_1h_input_tokens)
                            .unwrap_or(0)
                            .min(u.cache_creation_input_tokens);
                        let tokens = Tokens {
                            input: u.input_tokens,
                            cache_write: u.cache_creation_input_tokens - one_hour,
                            cache_write_1h: one_hour,
                            cache_read: u.cache_read_input_tokens,
                            output: u.output_tokens,
                            messages: 1,
                        };
                        if tokens.total() > 0 {
                            let id = msg.id.unwrap_or_default();
                            if !id.is_empty() || !req_id.is_empty() {
                                let k = crate::metrics::fnv(&format!("{id}:{req_id}"));
                                let e = self.usage.entry(k).or_insert((turn, Tokens::default()));
                                if tokens.total() >= e.1.total() {
                                    *e = (e.0, tokens);
                                }
                            } else {
                                self.loose.push((turn, tokens));
                            }
                        }
                    }
                    self.ended = msg.stop_reason.as_deref() == Some("end_turn");
                } else {
                    self.ended = false;
                }
                self.last = self.last.max(ts);
            }
            _ => {
                let sub = v.subtype.as_deref().unwrap_or("");
                if self.open && matches!(sub, "turn_duration" | "stop_hook_summary") {
                    self.last = self.last.max(ts);
                    self.ended = true;
                }
            }
        }
    }

    fn feed_error_line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let kind = v["type"].as_str().unwrap_or("");
        if !matches!(kind, "user" | "assistant" | "system") {
            return;
        }
        if v["isSidechain"] == true || v["isMeta"] == true || v["isCompactSummary"] == true {
            return;
        }
        let Some(ts) = v["timestamp"].as_str().and_then(parse_ms) else { return };
        self.t.first = Some(self.t.first.map_or(ts, |f| f.min(ts)));
        self.t.last = Some(self.t.last.map_or(ts, |l| l.max(ts)));
        let content = &v["message"]["content"];
        match kind {
            "user" => {
                if let Value::Array(items) = content {
                    for b in items.iter().filter(|b| b["type"] == "tool_result") {
                        let Some(&i) = b["tool_use_id"].as_str().and_then(|id| self.pending.get(id)) else { continue };
                        let tool = &mut self.t.tools[i];
                        tool.end = Some(ts);
                        if b["is_error"] == true {
                            tool.failed = true;
                            let raw = result_text(&b["content"]);
                            tool.error = raw.lines().find(|l| !l.trim().is_empty()).map(|first| {
                                let bounded: String = first.chars().take(1024).collect();
                                let text = if self.mask { crate::secrets_guard::redact(&bounded) } else { bounded };
                                one_line(&text, 120)
                            });
                        }
                        if asked_you(&v) {
                            self.t.marks.push((tool.at, Mark::Asking));
                            self.t.marks.push((ts, Mark::Working));
                        }
                        self.last = self.last.max(ts);
                        self.ended = false;
                    }
                }
                let text = crate::reader::text_blocks(content).join("\n\n");
                self.handle_user_prompt(&text, ts);
            }
            "assistant" => self.feed_fast_line(line),
            _ => {
                let sub = v["subtype"].as_str().unwrap_or("");
                if self.open && matches!(sub, "turn_duration" | "stop_hook_summary") {
                    self.last = self.last.max(ts);
                    self.ended = true;
                }
            }
        }
    }

    fn handle_user_prompt(&mut self, text: &str, ts: Ms) {
        if text.trim_start().starts_with("[Request interrupted") {
            if self.open {
                Self::close_turn(&mut self.t, &mut self.open, ts);
            }
            return;
        }
        if crate::reader::is_noise(text) {
            return;
        }
        if self.open {
            Self::close_turn(&mut self.t, &mut self.open, self.last);
        }
        if self.t.marks.is_empty()
            && let Some(f) = self.t.first.filter(|f| *f < ts)
        {
            self.t.marks.push((f, Mark::Idle));
        }
        let text = text.trim().to_string();
        let nth = self.seen_prompts.entry(text.clone()).or_insert(0);
        self.t.prompts.push(Prompt { at: ts, text, nth: *nth });
        *nth += 1;
        self.t.turns.push(Turn { start: ts, end: ts, tokens: Tokens::default() });
        self.t.marks.push((ts, Mark::Working));
        (self.open, self.last, self.ended) = (true, ts, false);
    }

    fn snapshot(&self, now: Ms) -> Transcript {
        let mut out = self.t.clone();
        let mut open = self.open;
        if open && (self.ended || now - self.last > STALE) {
            Self::close_turn(&mut out, &mut open, self.last);
        } else if let Some(turn) = out.turns.last_mut() {
            turn.end = turn.end.max(self.last);
        }
        for (turn, tokens) in self.usage.values() {
            if let Some(x) = out.turns.get_mut(*turn) {
                x.tokens.add(tokens);
            }
        }
        for (turn, tokens) in &self.loose {
            if let Some(x) = out.turns.get_mut(*turn) {
                x.tokens.add(tokens);
            }
        }
        out.marks.sort_by_key(|(at, _)| *at);
        out
    }
}

/// Reconstruye la sesión desde las líneas JSONL del transcript. `now` decide si un turno sin cierre
/// sigue en marcha o quedó abandonado; `mask` tapa los secretos en las entradas y errores mostrados.
#[cfg(test)]
pub fn parse_transcript(jsonl: &str, now: Ms, mask: bool) -> Transcript {
    let mut parser = TranscriptParser::new(mask);
    for line in jsonl.lines() {
        parser.feed(line);
    }
    parser.snapshot(now)
}

// ------------------------------------------------------------------ registro en vivo

/// Herramienta registrada en vivo en esta ejecución: conserva en memoria tanto la versión tapada
/// como la original para respetar `[secrets] mask` sin escribir jamás el secreto en disco.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveTool {
    pub at: Ms,
    pub name: String,
    pub masked: String,
    pub raw: String,
    pub failed: bool,
}

impl LiveTool {
    pub fn to_tool(&self, mask: bool) -> Tool {
        Tool {
            at: self.at,
            end: Some(self.at),
            name: self.name.clone(),
            summary: if mask { self.masked.clone() } else { self.raw.clone() },
            failed: self.failed,
            error: None,
        }
    }
}

/// Lo registrado en vivo de un panel, en esta ejecución de la app.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub session: Option<String>,
    pub marks: Vec<(Ms, Mark)>,
    pub tools: Vec<LiveTool>,
}

impl Live {
    fn last(&self) -> Option<Mark> {
        self.marks.last().map(|(_, m)| *m)
    }

    /// Id de esta ejecución en el archivo: la hora de su primer cambio.
    fn run(&self) -> Option<Ms> {
        self.marks.first().map(|(t, _)| *t)
    }
}

/// Registra los cambios de estado de todos los paneles.
#[derive(Default)]
pub struct Recorder {
    /// Carpeta donde se guardan (None: solo en memoria).
    dir: Option<PathBuf>,
    panes: HashMap<PaneId, Live>,
}

enum LogWrite {
    Line(PathBuf, String),
    Flush(std::sync::mpsc::Sender<()>),
}

/// The thread that appends to the flight logs (one for the app; it lives as long as the app).
fn writer() -> &'static std::sync::mpsc::Sender<LogWrite> {
    static TX: std::sync::OnceLock<std::sync::mpsc::Sender<LogWrite>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<LogWrite>();
        let _ = std::thread::Builder::new().name("nictalope-flight".into()).spawn(move || {
            for w in rx {
                match w {
                    LogWrite::Line(path, line) => append_line(&path, &line),
                    LogWrite::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        tx
    })
}

/// Appends one line to a session's log, trimming it to the last MiB once it passes 2 MiB.
fn append_line(path: &Path, line: &str) {
    if let Some(dir) = path.parent()
        && !dir.is_dir()
    {
        private_dir(dir);
    }
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) > MAX_LOG_BYTES {
        let _ = trim(path);
    }
    if let Ok(mut f) = private_options().append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// Nombre de archivo seguro para una sesión.
fn file_name(session: &str) -> Option<String> {
    let s: String = session.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(80).collect();
    (!s.is_empty()).then(|| format!("{s}.jsonl"))
}

impl Recorder {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, panes: HashMap::new() }
    }

    pub fn path(&self, session: &str) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(file_name(session)?))
    }

    /// Queues the line for the writer thread: a status change never waits for the disk.
    fn append(&self, session: Option<&str>, line: Value) {
        let Some(path) = session.and_then(|s| self.path(s)) else { return };
        if writer().send(LogWrite::Line(path.clone(), line.to_string())).is_err() {
            // No writer thread (it could not start): write here, as before.
            append_line(&path, &line.to_string());
        }
    }

    /// Waits (up to 2 s) until every queued line is on disk.
    pub fn flush(&self) {
        let (tx, rx) = std::sync::mpsc::channel();
        if writer().send(LogWrite::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
        }
    }

    fn live(&mut self, pane: PaneId, session: Option<&str>) -> &mut Live {
        let l = self.panes.entry(pane).or_default();
        // Otra conversación en el mismo panel (/clear, /resume): empieza de cero.
        if l.session.as_deref() != session {
            *l = Live { session: session.map(str::to_string), ..Default::default() };
        }
        l
    }

    /// Anota el estado del panel si cambió. Se llama en cada cuadro con lo que dicen los hooks.
    pub fn sample(&mut self, pane: PaneId, session: Option<&str>, working: bool, asking: bool, now: Ms) {
        let l = self.live(pane, session);
        let Some(m) = next_mark(l.last(), working, asking) else { return };
        // Los eventos del puente traen la hora en que llegaron: nunca antes que el último cambio anotado.
        let now = l.marks.last().map_or(now, |(t, _)| now.max(*t));
        l.marks.push((now, m));
        let run = l.run().unwrap_or(now);
        self.append(session, json!({"run": run, "t": now, "m": m.key()}));
    }

    /// Una herramienta avisada por el puente (`PostToolUse`), para agentes sin transcript legible.
    /// En disco va siempre con los secretos tapados; en memoria se conserva también el resumen sin
    /// tapar por si `[secrets] mask = false`.
    pub fn tool(&mut self, pane: PaneId, session: Option<&str>, name: &str, summary: String, failed: bool, now: Ms) {
        let masked = summarize_text(&summary, true);
        let raw = summarize_text(&summary, false);
        let l = self.live(pane, session);
        let run = l.run().unwrap_or(now);
        l.tools.push(LiveTool { at: now, name: name.to_string(), masked: masked.clone(), raw, failed });
        if l.tools.len() > MAX_LIVE_TOOLS {
            l.tools.remove(0);
        }
        self.append(session, json!({"run": run, "t": now, "tool": name, "s": masked, "failed": failed}));
    }

    pub fn get(&self, pane: PaneId) -> Option<&Live> {
        self.panes.get(&pane)
    }

    /// Suelta los paneles que ya no existen.
    pub fn retain(&mut self, alive: impl Fn(PaneId) -> bool) {
        self.panes.retain(|id, _| alive(*id));
    }
}

/// Lo guardado de ejecuciones anteriores: los cambios de cada una y las herramientas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Past {
    pub runs: Vec<Vec<(Ms, Mark)>>,
    pub tools: Vec<Tool>,
}

/// Lee el archivo de una sesión, sin la ejecución `skip` (la de ahora, que ya está en memoria).
pub fn load_past(text: &str, skip: Option<Ms>) -> Past {
    let mut runs: Vec<(Ms, Vec<(Ms, Mark)>)> = Vec::new();
    let mut tools = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let (Some(run), Some(t)) = (v["run"].as_i64(), v["t"].as_i64()) else { continue };
        if Some(run) == skip {
            continue;
        }
        if let Some(name) = v["tool"].as_str() {
            // Los archivos de antes de tapar al guardar pueden traer secretos a la vista.
            let summary = crate::secrets_guard::redact(v["s"].as_str().unwrap_or(""));
            let failed = v["failed"] == true;
            tools.push(Tool { at: t, end: Some(t), name: name.to_string(), summary, failed, error: None });
        } else if let Some(m) = v["m"].as_str().and_then(Mark::from_key) {
            match runs.iter_mut().find(|(r, _)| *r == run) {
                Some((_, marks)) => marks.push((t, m)),
                None => runs.push((run, vec![(t, m)])),
            }
        }
    }
    let mut runs: Vec<Vec<(Ms, Mark)>> = runs
        .into_iter()
        .map(|(_, mut m)| {
            m.sort_by_key(|(t, _)| *t);
            m
        })
        .collect();
    runs.sort_by_key(|m| m.first().map(|(t, _)| *t));
    Past { runs, tools }
}

// ------------------------------------------------------------------ línea de tiempo

#[derive(Clone, Debug, Default)]
pub struct Timeline {
    pub start: Ms,
    pub end: Ms,
    pub spans: Vec<Span>,
    pub tools: Vec<Tool>,
    pub prompts: Vec<Prompt>,
    pub turns: Vec<Turn>,
}

/// Arma la línea de tiempo con el transcript, lo guardado de antes y lo registrado ahora.
pub fn build(tr: &Transcript, past: &Past, live: Option<&Live>, now: Ms, mask: bool) -> Timeline {
    let mut runs: Vec<(Vec<(Ms, Mark)>, bool)> = past.runs.iter().map(|r| (r.clone(), false)).collect();
    if let Some(l) = live.filter(|l| !l.marks.is_empty()) {
        runs.push((l.marks.clone(), true));
    }
    let marks = merge(&tr.marks, &runs, now);
    // Las herramientas salen del transcript (traen entrada y error); sin él, las del puente.
    let mut tools = tr.tools.clone();
    if tools.is_empty() {
        tools.extend(past.tools.iter().cloned());
        if let Some(l) = live {
            tools.extend(l.tools.iter().map(|t| t.to_tool(mask)));
        }
        tools.sort_by_key(|t| t.at);
    }
    let start = [marks.first().map(|m| m.0), tr.first, tools.first().map(|t| t.at)].into_iter().flatten().min().unwrap_or(now);
    let end = now.max(start + 1);
    Timeline {
        start,
        end,
        spans: spans(&marks, start, end, IDLE_AFTER),
        tools,
        prompts: tr.prompts.clone(),
        turns: tr.turns.clone(),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub duration: Ms,
    pub working: Ms,
    pub waiting: Ms,
    pub idle: Ms,
    /// (herramienta, veces), de la más usada a la menos.
    pub tools: Vec<(String, usize)>,
    pub failed: usize,
    pub tokens: Tokens,
    pub prompts: usize,
}

impl Summary {
    /// Porcentaje del tiempo registrado (los tres suman 100).
    pub fn pct(&self, ms: Ms) -> f64 {
        let total = self.working + self.waiting + self.idle;
        if total <= 0 { 0.0 } else { ms as f64 * 100.0 / total as f64 }
    }
}

pub fn summary(tl: &Timeline) -> Summary {
    let mut s = Summary { duration: tl.end - tl.start, prompts: tl.prompts.len(), ..Default::default() };
    for sp in &tl.spans {
        let d = sp.end - sp.start;
        match sp.phase {
            Phase::Working => s.working += d,
            Phase::Waiting => s.waiting += d,
            Phase::Idle => s.idle += d,
        }
    }
    let mut count: HashMap<&str, usize> = HashMap::new();
    for t in &tl.tools {
        *count.entry(&t.name).or_default() += 1;
        s.failed += t.failed as usize;
    }
    s.tools = count.into_iter().map(|(k, n)| (k.to_string(), n)).collect();
    s.tools.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for turn in &tl.turns {
        s.tokens.add(&turn.tokens);
    }
    s
}

/// `1 h 05 min`, `3 min 20 s`, `12 s`.
pub fn fmt_dur(ms: Ms) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, (s % 3600) / 60),
    }
}

// ------------------------------------------------------------------ zoom y ejes

/// La parte visible de la línea de tiempo (en ms, con decimales para que el zoom sea suave).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub start: f64,
    pub end: f64,
}

/// Lo más cerca que se puede acercar: 5 segundos en todo el ancho.
pub const MIN_SPAN: f64 = 5_000.0;

impl Window {
    pub fn span(&self) -> f64 {
        self.end - self.start
    }

    /// Acerca (`factor` < 1) o aleja (> 1) dejando fijo el punto en la fracción `at` (0 = borde izquierdo).
    pub fn zoom(&mut self, at: f64, factor: f64, bounds: (f64, f64)) {
        let at = at.clamp(0.0, 1.0);
        let pivot = self.start + self.span() * at;
        let span = (self.span() * factor).clamp(MIN_SPAN, (bounds.1 - bounds.0).max(MIN_SPAN));
        self.start = pivot - span * at;
        self.end = self.start + span;
        self.clamp(bounds);
    }

    /// Mueve la ventana `delta` ms (positivo = hacia adelante).
    pub fn pan(&mut self, delta: f64, bounds: (f64, f64)) {
        self.start += delta;
        self.end += delta;
        self.clamp(bounds);
    }

    fn clamp(&mut self, (lo, hi): (f64, f64)) {
        let span = self.span().min((hi - lo).max(MIN_SPAN));
        if self.start < lo {
            self.start = lo;
        }
        if self.start + span > hi {
            self.start = (hi - span).max(lo.min(hi - span));
        }
        self.end = self.start + span;
    }
}

/// Paso entre marcas del eje para que queden al menos `min_px` entre una y otra.
pub fn tick_step(span_ms: f64, width_px: f32, min_px: f32) -> Ms {
    const STEPS: [Ms; 16] = [
        1_000, 5_000, 10_000, 30_000, 60_000, 120_000, 300_000, 600_000, 900_000, 1_800_000, 3_600_000, 7_200_000, 10_800_000,
        21_600_000, 43_200_000, 86_400_000,
    ];
    let per_px = span_ms / width_px.max(1.0) as f64;
    STEPS.iter().copied().find(|s| *s as f64 / per_px >= min_px as f64).unwrap_or(86_400_000)
}

// ------------------------------------------------------------------ estado de la vista

type ViewCacheKey = (u64, u64, bool, usize, usize, Ms);

/// La vista abierta: de qué panel, su transcript (releído incrementalmente al crecer) y el zoom.
pub struct Flight {
    pub pane: PaneId,
    pub transcript: Option<PathBuf>,
    /// Archivo de lo registrado en vivo de esta sesión.
    pub saved: Option<PathBuf>,
    pub len: u64,
    saved_len: u64,
    pub mask: bool,
    parser: TranscriptParser,
    pub parsed: Transcript,
    pub past: Past,
    cached: Option<(ViewCacheKey, Arc<(Timeline, Summary)>)>,
    /// None: se ajusta a toda la sesión (y sigue creciendo con ella).
    pub window: Option<Window>,
    pub checked: Instant,
}

impl Flight {
    pub fn new(pane: PaneId, transcript: Option<PathBuf>, saved: Option<PathBuf>, run: Option<Ms>, mask: bool) -> Self {
        let mut f = Self {
            pane,
            transcript,
            saved,
            len: 0,
            saved_len: 0,
            mask,
            parser: TranscriptParser::new(mask),
            parsed: Transcript::default(),
            past: Past::default(),
            cached: None,
            window: None,
            checked: Instant::now(),
        };
        f.reload(run);
        f
    }

    fn reload(&mut self, run: Option<Ms>) {
        self.parser = TranscriptParser::new(self.mask);
        if let Some(path) = &self.transcript {
            if let Some((text, end_offset)) = crate::reader::read_tail_with_len(path) {
                self.len = end_offset;
                for line in text.lines() {
                    self.parser.feed(line);
                }
                self.parsed = self.parser.snapshot(now_ms());
            } else {
                self.len = 0;
                self.parsed = Transcript::default();
            }
        }
        self.reload_past(run, true);
        self.cached = None;
    }

    fn reload_past(&mut self, run: Option<Ms>, force: bool) {
        let Some(path) = self.saved.as_deref() else { return };
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if !force && len == self.saved_len {
            return;
        }
        self.saved_len = len;
        if let Ok(text) = std::fs::read_to_string(path) {
            self.past = load_past(&text, run);
            self.cached = None;
        }
    }

    fn read_appended(&mut self, path: &Path, len: u64) -> bool {
        let Ok(mut f) = std::fs::File::open(path) else { return false };
        if f.seek(SeekFrom::Start(self.len)).is_err() {
            return false;
        }
        let mut reader = BufReader::new(f.take(len - self.len));
        let mut buf = Vec::new();
        let mut changed = false;
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 || buf.last() != Some(&b'\n') {
                break;
            }
            self.len += n as u64;
            self.parser.feed(&String::from_utf8_lossy(&buf));
            changed = true;
        }
        if changed {
            self.parsed = self.parser.snapshot(now_ms());
            self.cached = None;
        }
        changed
    }

    /// Reutiliza `Timeline` y `Summary` entre cuadros mientras no cambien los datos ni el segundo actual.
    pub fn cached_view(&mut self, live: Option<&Live>, now: Ms, mask: bool) -> Arc<(Timeline, Summary)> {
        let key =
            (self.len, self.saved_len, mask, live.map_or(0, |l| l.marks.len()), live.map_or(0, |l| l.tools.len()), now / 1000);
        if let Some((k, view)) = &self.cached
            && *k == key
        {
            return view.clone();
        }
        let tl = build(&self.parsed, &self.past, live, now, mask);
        let sum = summary(&tl);
        let arc = Arc::new((tl, sum));
        self.cached = Some((key, arc.clone()));
        arc
    }

    /// Relee si cambió `mask` o si el transcript creció (como mucho una vez por segundo).
    pub fn refresh(&mut self, run: Option<Ms>, mask: bool) -> bool {
        if self.mask != mask {
            self.mask = mask;
            self.checked = Instant::now();
            self.reload(run);
            return true;
        }
        if self.checked.elapsed().as_millis() < 1000 {
            return false;
        }
        self.checked = Instant::now();
        let Some(path) = self.transcript.clone() else { return false };
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if len == self.len {
            return false;
        }
        if len < self.len || self.len == 0 {
            self.reload(run);
            return true;
        }
        self.read_appended(&path, len)
    }
}

/// Id de la ejecución en curso de un panel (para no contarla dos veces al leer su archivo).
pub fn current_run(live: Option<&Live>) -> Option<Ms> {
    live.and_then(Live::run)
}

/// La carpeta donde se guardan los registros.
pub fn dir() -> PathBuf {
    crate::config::data_dir().join("flight")
}

/// Options that create a file only you can read (0600 on Unix).
fn private_options() -> std::fs::OpenOptions {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts
}

/// Creates the folder (and closes it to other users on Unix).
fn private_dir(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
}

/// Keeps the last [`KEEP_LOG_BYTES`] of a log, from the start of a line: written to a temporary
/// file and renamed over the log, so the log is either whole or trimmed, never half written.
fn trim(path: &Path) -> std::io::Result<()> {
    let bytes = std::fs::read(path)?;
    let start = bytes.len().saturating_sub(KEEP_LOG_BYTES);
    let cut = bytes[start..].iter().position(|&b| b == b'\n').map_or(start, |i| start + i + 1);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = std::fs::remove_file(&tmp);
    let mut f = private_options().write(true).truncate(true).open(&tmp)?;
    f.write_all(&bytes[cut..])?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// What the startup sweep did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Swept {
    pub removed: usize,
    pub freed: u64,
}

/// Retention of the session logs in `dir`: deletes those not written in `max_age` (and temporary
/// files left by a trim that did not finish), then the oldest until the rest fits in `max_total`.
/// What stays is made private (0600). Only `*.jsonl` and `*.jsonl.tmp` are ever touched.
pub fn sweep(dir: &Path, now: std::time::SystemTime, max_age: std::time::Duration, max_total: u64) -> Swept {
    let Ok(rd) = std::fs::read_dir(dir) else { return Swept::default() };
    let mut logs: Vec<(PathBuf, std::time::SystemTime, u64)> = Vec::new();
    let mut out = Swept::default();
    let remove = |p: &Path, len: u64, out: &mut Swept| {
        if std::fs::remove_file(p).is_ok() {
            out.removed += 1;
            out.freed += len;
        }
    };
    for e in rd.flatten() {
        let path = e.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(now);
        let old = now.duration_since(modified).is_ok_and(|age| age > max_age);
        if name.ends_with(".jsonl.tmp") {
            // A trim that never got to its rename: the log it came from is still whole.
            if now.duration_since(modified).is_ok_and(|age| age > std::time::Duration::from_secs(3600)) {
                remove(&path, meta.len(), &mut out);
            }
        } else if name.ends_with(".jsonl") {
            if old {
                remove(&path, meta.len(), &mut out);
            } else {
                logs.push((path, modified, meta.len()));
            }
        }
    }
    let mut total: u64 = logs.iter().map(|(_, _, len)| len).sum();
    logs.sort_by_key(|(_, modified, _)| *modified);
    private_dir(dir);
    for (path, _, len) in logs {
        if total > max_total {
            total -= len;
            remove(&path, len, &mut out);
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
    }
    out
}

/// The startup sweep of [`dir`], on its own thread.
pub fn sweep_in_background() {
    let _ = std::thread::Builder::new().name("nictalope-flight-sweep".into()).spawn(|| {
        let max_age = std::time::Duration::from_secs(MAX_AGE_DAYS * 86_400);
        sweep(&dir(), std::time::SystemTime::now(), max_age, MAX_TOTAL_BYTES);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Ms = 1000;
    const M: Ms = 60 * S;

    fn line(v: Value) -> String {
        v.to_string()
    }

    /// Hora en formato del transcript: un día fijo más `sec` segundos.
    fn ts(sec: i64) -> String {
        let base = 1_795_000_000 + sec;
        let (y, mo, d) = crate::metrics::civil_from_days(base.div_euclid(86_400));
        let rem = base.rem_euclid(86_400);
        format!("{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, (rem % 3600) / 60, rem % 60)
    }

    fn at(sec: i64) -> Ms {
        parse_ms(&ts(sec)).unwrap()
    }

    /// Una sesión de dos turnos: lee y edita (con permiso), corre un comando que falla, y otro turno.
    fn session() -> String {
        [
            line(json!({"type":"permission-mode","permissionMode":"default"})),
            line(json!({"type":"user","timestamp":ts(0),"message":{"content":"<command-name>/clear</command-name>"}})),
            line(json!({"type":"user","timestamp":ts(10),"cwd":"/demo","message":{"content":"Arregla el total del carrito"}})),
            line(json!({"type":"attachment","timestamp":ts(10)})),
            line(json!({"type":"assistant","timestamp":ts(14),"cwd":"/demo","requestId":"r1","message":{"id":"m1","model":"claude-opus-5-5","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/demo/src/carrito.rs"}}],"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":1000}}})),
            line(json!({"type":"assistant","timestamp":ts(14),"cwd":"/demo","requestId":"r1","message":{"id":"m1","model":"claude-opus-5-5","content":[{"type":"text","text":"Lo leo."}],"usage":{"input_tokens":10,"output_tokens":50,"cache_read_input_tokens":1000}}})),
            line(json!({"type":"user","timestamp":ts(15),"message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"fn total() {}"}]}})),
            line(json!({"type":"assistant","timestamp":ts(20),"cwd":"/demo","requestId":"r2","message":{"id":"m2","model":"claude-opus-5-5","content":[{"type":"tool_use","id":"t2","name":"Edit","input":{"file_path":"/demo/src/carrito.rs","old_string":"a"}}],"usage":{"input_tokens":5,"output_tokens":100}}})),
            line(json!({"type":"user","timestamp":ts(50),"permissionDecision":{"decision":"accept","source":"user_temporary"},"message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"ok"}]}})),
            line(json!({"type":"assistant","timestamp":ts(52),"isSidechain":true,"message":{"content":[{"type":"tool_use","id":"tx","name":"Grep","input":{}}]}})),
            line(json!({"type":"assistant","timestamp":ts(55),"cwd":"/demo","message":{"content":[{"type":"tool_use","id":"t3","name":"Bash","input":{"command":"cargo test\n  --all"}}]}})),
            line(json!({"type":"user","timestamp":ts(70),"message":{"content":[{"type":"tool_result","tool_use_id":"t3","is_error":true,"content":"\nerror: 1 test failed\nmás"}]}})),
            line(json!({"type":"assistant","timestamp":ts(80),"message":{"stop_reason":"end_turn","content":[{"type":"text","text":"Listo."}]}})),
            line(json!({"type":"system","subtype":"turn_duration","timestamp":ts(81)})),
            line(json!({"type":"user","timestamp":ts(400),"message":{"content":[{"type":"text","text":"Arregla el total del carrito"}]}})),
            line(json!({"type":"assistant","timestamp":ts(410),"requestId":"r3","message":{"id":"m3","model":"claude-opus-5-5","content":[{"type":"text","text":"Ya estaba."}],"usage":{"input_tokens":1,"output_tokens":7}}})),
            "línea rota {".to_string(),
        ]
        .join("\n")
    }

    #[test]
    fn parses_ms_timestamps() {
        assert_eq!(parse_ms("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(parse_ms("1970-01-01T00:00:01.250Z"), Some(1250));
        assert_eq!(parse_ms("1970-01-01T00:00:02Z"), Some(2000));
        assert_eq!(parse_ms("nada"), None);
    }

    #[test]
    fn rebuilds_a_session_from_the_transcript() {
        let t = parse_transcript(&session(), at(410) + 30 * S, true);
        // Prompts (sin el /clear), con su ocurrencia para encontrarlos en el lector.
        assert_eq!(t.prompts.len(), 2);
        assert_eq!((t.prompts[0].at, t.prompts[0].nth), (at(10), 0));
        assert_eq!((t.prompts[1].text.as_str(), t.prompts[1].nth), ("Arregla el total del carrito", 1));
        // Herramientas: sin las del subagente, con duración, entrada resumida y el error.
        let names: Vec<&str> = t.tools.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["Read", "Edit", "Bash"]);
        assert_eq!(t.tools[0].summary, "src/carrito.rs");
        assert_eq!(t.tools[0].end, Some(at(15)));
        assert_eq!(t.tools[2].summary, "cargo test --all");
        assert!(t.tools[2].failed && !t.tools[1].failed);
        assert_eq!(t.tools[2].error.as_deref(), Some("error: 1 test failed"));
        // Estados: inactivo hasta el prompt, trabajando, esperando el permiso del Edit, fin del turno.
        assert_eq!(
            t.marks,
            vec![
                (at(0), Mark::Idle),
                (at(10), Mark::Working),
                (at(20), Mark::Asking),
                (at(50), Mark::Working),
                (at(81), Mark::Done),
                (at(400), Mark::Working),
            ]
        );
        // Tokens por turno: la respuesta repetida cuenta una vez (la más completa).
        assert_eq!(t.turns.len(), 2);
        assert_eq!(t.turns[0].tokens.output, 150);
        assert_eq!(t.turns[0].tokens.cache_read, 1000);
        assert_eq!(t.turns[0].tokens.messages, 2);
        assert_eq!((t.turns[0].start, t.turns[0].end), (at(10), at(81)));
        assert_eq!(t.turns[1].tokens.output, 7);
        // El segundo turno no cerró y es reciente: sigue trabajando.
        assert_eq!(t.marks.last(), Some(&(at(400), Mark::Working)));
    }

    #[test]
    fn an_abandoned_turn_closes_at_its_last_message() {
        let t = parse_transcript(&session(), at(410) + 30 * M, true);
        assert_eq!(t.marks.last(), Some(&(at(410), Mark::Done)));
    }

    #[test]
    fn spans_split_waiting_into_idle() {
        let marks =
            [(0, Mark::Idle), (10 * S, Mark::Working), (40 * S, Mark::Asking), (50 * S, Mark::Working), (60 * S, Mark::Done)];
        let end = 60 * S + IDLE_AFTER + 30 * S;
        let sp = spans(&marks, 0, end, IDLE_AFTER);
        let got: Vec<(Ms, Ms, Phase)> = sp.iter().map(|s| (s.start, s.end, s.phase)).collect();
        assert_eq!(
            got,
            vec![
                (0, 10 * S, Phase::Idle),
                (10 * S, 40 * S, Phase::Working),
                (40 * S, 50 * S, Phase::Waiting),
                (50 * S, 60 * S, Phase::Working),
                (60 * S, 60 * S + IDLE_AFTER, Phase::Waiting),
                (60 * S + IDLE_AFTER, end, Phase::Idle),
            ]
        );
        let tl = Timeline { start: 0, end, spans: sp, ..Default::default() };
        let s = summary(&tl);
        assert_eq!(s.working, 40 * S);
        assert_eq!(s.waiting, 10 * S + IDLE_AFTER);
        assert!((s.pct(s.working) + s.pct(s.waiting) + s.pct(s.idle) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn transitions_from_hooks() {
        assert_eq!(next_mark(None, false, false), Some(Mark::Idle));
        assert_eq!(next_mark(Some(Mark::Idle), true, false), Some(Mark::Working));
        assert_eq!(next_mark(Some(Mark::Working), true, false), None);
        assert_eq!(next_mark(Some(Mark::Working), true, true), Some(Mark::Asking));
        assert_eq!(next_mark(Some(Mark::Asking), true, false), Some(Mark::Working));
        assert_eq!(next_mark(Some(Mark::Working), false, false), Some(Mark::Done));
        assert_eq!(next_mark(Some(Mark::Asking), false, false), Some(Mark::Done));
        assert_eq!(next_mark(Some(Mark::Done), false, false), None);

        let mut r = Recorder::new(None);
        for (t, working, asking) in
            [(0, false, false), (5, true, false), (6, true, false), (9, true, true), (12, true, false), (20, false, false)]
        {
            r.sample(7, Some("s1"), working, asking, t * S);
        }
        let live = r.get(7).unwrap();
        assert_eq!(
            live.marks,
            vec![(0, Mark::Idle), (5 * S, Mark::Working), (9 * S, Mark::Asking), (12 * S, Mark::Working), (20 * S, Mark::Done)]
        );
        // Otra sesión en el mismo panel empieza de cero.
        r.sample(7, Some("s2"), true, false, 30 * S);
        assert_eq!(r.get(7).unwrap().marks, vec![(30 * S, Mark::Working)]);
        r.retain(|id| id != 7);
        assert!(r.get(7).is_none());
    }

    #[test]
    fn bridge_events_keep_their_arrival_time() {
        // Ventana tapada: el agente trabajó de los 0 a los 300 s y la app recién atiende todo a los 1800 s.
        // Cada evento se anota con la hora en que llegó, y el cuadro de ahora ya no cambia nada.
        let mut r = Recorder::new(None);
        r.sample(1, Some("s"), true, false, 0);
        r.tool(1, Some("s"), "Edit", "a.rs".into(), false, 120 * S);
        r.sample(1, Some("s"), false, false, 300 * S);
        r.sample(1, Some("s"), false, false, 1800 * S);
        let live = r.get(1).unwrap();
        assert_eq!(live.marks, vec![(0, Mark::Working), (300 * S, Mark::Done)]);
        assert_eq!(live.tools[0].at, 120 * S);
        // Un evento que llegó antes que el último cambio anotado no lo deja fuera de orden.
        r.sample(1, Some("s"), true, false, 200 * S);
        assert_eq!(r.get(1).unwrap().marks.last(), Some(&(300 * S, Mark::Working)));
    }

    #[test]
    fn live_runs_win_over_the_transcript_where_they_cover() {
        let transcript =
            [(0, Mark::Idle), (10 * S, Mark::Working), (30 * S, Mark::Done), (100 * S, Mark::Working), (120 * S, Mark::Done)];
        // Ejecución anterior de la app: vio el permiso (que el transcript no sabía) y se cerró a los 40 s.
        let before = vec![(20 * S, Mark::Working), (25 * S, Mark::Asking), (28 * S, Mark::Working), (40 * S, Mark::Working)];
        // La de ahora empieza a los 110 s.
        let now_run = vec![(110 * S, Mark::Working), (115 * S, Mark::Done)];
        let got = merge(&transcript, &[(before, false), (now_run, true)], 200 * S);
        assert_eq!(
            got,
            vec![
                (0, Mark::Idle),
                (10 * S, Mark::Working),
                (20 * S, Mark::Working),
                (25 * S, Mark::Asking),
                (28 * S, Mark::Working),
                (40 * S, Mark::Working),
                (40 * S, Mark::Done),
                (100 * S, Mark::Working),
                (110 * S, Mark::Working),
                (115 * S, Mark::Done),
            ]
        );
        let sp = spans(&got, 0, 200 * S, IDLE_AFTER);
        assert!(sp.iter().any(|s| s.phase == Phase::Waiting && s.start == 25 * S && s.end == 28 * S));
        // Sin transcript (otros agentes) todo sale de lo registrado.
        let only = merge(&[], &[(vec![(0, Mark::Working)], false)], 10 * S);
        assert_eq!(only, vec![(0, Mark::Working), (0, Mark::Idle)]);
    }

    /// A file whose modification time is `days_ago` days before `now`.
    fn aged(path: &Path, bytes: usize, now: std::time::SystemTime, days_ago: u64) {
        std::fs::write(path, vec![b'x'; bytes]).unwrap();
        let t = now - std::time::Duration::from_secs(days_ago * 86_400);
        std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(t).unwrap();
    }

    #[test]
    fn sweep_deletes_old_logs_and_keeps_the_folder_under_its_cap() {
        let dir = std::env::temp_dir().join(format!("nictalope-flight-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now();
        let day = std::time::Duration::from_secs(86_400);
        aged(&dir.join("vieja.jsonl"), 100, now, 61);
        aged(&dir.join("a.jsonl"), 400, now, 30);
        aged(&dir.join("b.jsonl"), 400, now, 10);
        aged(&dir.join("c.jsonl"), 400, now, 1);
        aged(&dir.join("c.jsonl.tmp"), 50, now, 1);
        aged(&dir.join("notas.txt"), 100, now, 400);
        // By age only: the 61-day-old log and the leftover temporary go; anything else stays.
        let s = sweep(&dir, now, day * 60, u64::MAX);
        assert_eq!(s, Swept { removed: 2, freed: 150 });
        assert!(!dir.join("vieja.jsonl").exists() && !dir.join("c.jsonl.tmp").exists());
        assert!(dir.join("notas.txt").exists(), "only flight logs are touched");
        // Over the total cap: the oldest logs go first until the rest fits.
        let s = sweep(&dir, now, day * 60, 800);
        assert_eq!(s, Swept { removed: 1, freed: 400 });
        assert!(!dir.join("a.jsonl").exists() && dir.join("b.jsonl").exists() && dir.join("c.jsonl").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir.join("b.jsonl")), 0o600);
            assert_eq!(mode(&dir), 0o700);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_big_log_is_trimmed_whole_lines_through_a_temporary_file() {
        let dir = std::env::temp_dir().join(format!("nictalope-flight-trim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = Recorder::new(Some(dir.clone()));
        let path = r.path("big").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let line = format!("{}\n", json!({"run": 1, "t": 1, "tool": "x", "s": "y".repeat(500)}));
        std::fs::write(&path, line.repeat((MAX_LOG_BYTES as usize / line.len()) + 2)).unwrap();
        r.append(Some("big"), json!({"run": 1, "t": 2, "m": "done"}));
        r.flush();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.len() <= KEEP_LOG_BYTES + line.len() + 64);
        assert!(text.lines().all(|l| serde_json::from_str::<Value>(l).is_ok()), "only whole lines");
        let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(last["m"], "done", "the new line goes after the trimmed log");
        assert!(!dir.join("big.jsonl.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_and_loads_the_live_log() {
        let dir = std::env::temp_dir().join(format!("nictalope-flight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = Recorder::new(Some(dir.clone()));
        r.sample(1, Some("abc-1"), true, false, 1000);
        r.tool(1, Some("abc-1"), "apply_patch", "src/a.rs".into(), false, 1500);
        r.sample(1, Some("abc-1"), false, false, 2000);
        // Una segunda ejecución de la app sobre la misma sesión.
        let mut r2 = Recorder::new(Some(dir.clone()));
        r2.sample(1, Some("abc-1"), true, false, 5000);
        r2.flush();
        let text = std::fs::read_to_string(r.path("abc-1").unwrap()).unwrap();
        let past = load_past(&text, current_run(r2.get(1)));
        assert_eq!(past.runs, vec![vec![(1000, Mark::Working), (2000, Mark::Done)]]);
        assert_eq!(past.tools.len(), 1);
        assert_eq!(past.tools[0].name, "apply_patch");
        let all = load_past(&text, None);
        assert_eq!(all.runs.len(), 2);
        // Sin sesión no se escribe nada; los nombres raros se limpian.
        assert!(r.path("../../etc").unwrap().ends_with("etc.jsonl"));
        assert!(r.path("///").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_the_timeline_and_summary() {
        let tr = parse_transcript(&session(), at(410) + 30 * S, true);
        let now = at(410) + 30 * S;
        let tl = build(&tr, &Past::default(), None, now, true);
        assert_eq!((tl.start, tl.end), (at(0), now));
        let s = summary(&tl);
        assert_eq!(s.duration, now - at(0));
        assert_eq!(s.tools, vec![("Bash".to_string(), 1), ("Edit".to_string(), 1), ("Read".to_string(), 1)]);
        assert_eq!((s.failed, s.prompts), (1, 2));
        assert_eq!(s.tokens.output, 157);
        // 30 s de permiso + 5 min esperándote después del primer turno.
        assert_eq!(s.waiting, 30 * S + IDLE_AFTER);
        // Sin transcript, las herramientas del puente.
        let mut r = Recorder::new(None);
        r.sample(2, None, true, false, 0);
        r.tool(2, None, "shell", "ls".into(), true, 10);
        let tl = build(&Transcript::default(), &Past::default(), r.get(2), 100, true);
        assert_eq!(tl.tools.len(), 1);
        assert_eq!(tl.spans, vec![Span { start: 0, end: 100, phase: Phase::Working }]);
    }

    #[test]
    fn zoom_and_pan_stay_inside_the_session() {
        let bounds = (0.0, 100_000.0);
        let mut w = Window { start: 0.0, end: 100_000.0 };
        w.zoom(0.5, 0.5, bounds);
        assert_eq!(w, Window { start: 25_000.0, end: 75_000.0 });
        w.pan(-40_000.0, bounds);
        assert_eq!(w, Window { start: 0.0, end: 50_000.0 });
        w.pan(1e9, bounds);
        assert_eq!(w, Window { start: 50_000.0, end: 100_000.0 });
        w.zoom(1.0, 0.0001, bounds);
        assert_eq!(w.span(), MIN_SPAN);
        assert_eq!(w.end, 100_000.0);
        w.zoom(0.3, 1e6, bounds);
        assert_eq!(w, Window { start: 0.0, end: 100_000.0 });
    }

    #[test]
    fn axis_steps_and_durations() {
        assert_eq!(tick_step(60_000.0, 1200.0, 80.0), 5_000);
        assert_eq!(tick_step(3_600_000.0, 1200.0, 80.0), 300_000);
        assert_eq!(tick_step(1e12, 100.0, 80.0), 86_400_000);
        assert_eq!(fmt_dur(12_400), "12 s");
        assert_eq!(fmt_dur(200_000), "3 min 20 s");
        assert_eq!(fmt_dur(3_900_000), "1 h 05 min");
    }

    #[test]
    fn knows_when_a_tool_waited_for_you() {
        let line = |d: Value| json!({ "permissionDecision": d });
        assert!(asked_you(&line(json!({"decision": "accept", "source": "user_temporary"}))));
        assert!(asked_you(&line(json!({"decision": "accept", "source": "hook", "reasonCode": "bashMiss:no-rule-match"}))));
        assert!(!asked_you(&line(json!({"decision": "reject", "source": "hook", "reasonCode": "hook:PreToolUse"}))));
        assert!(!asked_you(&line(json!({"decision": "accept", "source": "config", "reasonType": "mode"}))));
        assert!(asked_you(&json!({"toolDenialKind": "user-rejected"})));
        assert!(!asked_you(&json!({"toolDenialKind": "permission-rule"})));
    }

    #[test]
    fn secrets_are_masked_on_disk_and_respect_mask_in_the_view() {
        // Una key inventada, armada en tiempo de ejecución.
        let key = ["gh", "p_", "Zx8Qm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye2Ua4"].concat();
        let cmd = format!("git clone https://x:{key}@github.com/a/b");
        let masked = summarize(&json!({ "command": cmd }), None, true);
        assert!(!masked.contains(&key) && masked.contains("ghp_") && masked.contains(crate::secrets_guard::DOT), "{masked}");
        assert_eq!(summarize(&json!({ "command": cmd }), None, false), cmd);

        // Un secreto que cruza el corte de 90 caracteres se tapa antes de cortar (y con mask=false se ve tal cual).
        let border = format!("{} {key}", "a".repeat(70));
        let border_masked = summarize(&json!({ "command": border }), None, true);
        assert!(!border_masked.contains("Zx8Qm2Lp") && border_masked.contains("ghp_••"), "{border_masked}");
        let border_raw = summarize(&json!({ "command": border }), None, false);
        assert!(border_raw.contains("ghp_Zx8Qm2Lp4Vn6Rt9"), "{border_raw}");

        // En disco va siempre tapado; en memoria (`build`) respeta `mask` al vuelo.
        let dir = std::env::temp_dir().join(format!("nictalope-flight-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = Recorder::new(Some(dir.clone()));
        r.sample(1, Some("s1"), true, false, 1000);
        r.tool(1, Some("s1"), "Bash", cmd.clone(), false, 2000);
        r.tool(1, Some("s1"), "Bash", border.clone(), false, 2500);
        r.flush();
        let saved = std::fs::read_to_string(r.path("s1").unwrap()).unwrap();
        assert!(!saved.contains(&key) && !saved.contains("Zx8Qm2Lp"), "{saved}");
        let tl_masked = build(&Transcript::default(), &Past::default(), r.get(1), 3000, true);
        assert!(!tl_masked.tools[0].summary.contains(&key));
        assert!(!tl_masked.tools[1].summary.contains("Zx8Qm2Lp") && tl_masked.tools[1].summary.contains("ghp_••"));
        let tl_raw = build(&Transcript::default(), &Past::default(), r.get(1), 3000, false);
        assert_eq!(tl_raw.tools[0].summary, cmd);
        assert!(tl_raw.tools[1].summary.contains("ghp_Zx8Qm2Lp4Vn6Rt9"));

        // Un archivo viejo, guardado sin tapar, se tapa al leerlo.
        let old = json!({"run": 1, "t": 2, "tool": "Bash", "s": cmd}).to_string();
        assert!(!load_past(&old, None).tools[0].summary.contains(&key));

        // En el transcript: entrada de herramienta, primera línea del error y preview del prompt respetan `mask`,
        // y `Flight::refresh` relee al cambiar `mask` en caliente.
        let prompt = format!("Despliega con {key}");
        let jsonl = [
            json!({"type":"user","timestamp":"2026-11-29T09:59:50Z","message":{"content":prompt}}),
            json!({"type":"assistant","timestamp":"2026-11-29T10:00:00Z","message":{"id":"m1",
                "content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":cmd}}]}}),
            json!({"type":"user","timestamp":"2026-11-29T10:00:05Z","message":{"content":[
                {"type":"tool_result","tool_use_id":"t1","is_error":true,"content":format!("401: token {key} rechazado")}]}}),
        ]
        .map(|v| v.to_string())
        .join("\n");
        let t_on = parse_transcript(&jsonl, 0, true);
        assert!(!t_on.tools[0].summary.contains(&key) && t_on.tools[0].summary.contains("ghp_"));
        let err = t_on.tools[0].error.as_deref().unwrap();
        assert!(err.starts_with("401: token ghp_") && !err.contains(&key), "{err}");
        assert_eq!(t_on.prompts[0].text, prompt);
        assert!(!t_on.prompts[0].preview(true).contains(&key) && t_on.prompts[0].preview(true).contains("ghp_"));
        assert_eq!(t_on.prompts[0].preview(false), prompt);

        let t_off = parse_transcript(&jsonl, 0, false);
        assert_eq!(t_off.tools[0].summary, cmd);
        assert_eq!(t_off.tools[0].error.as_deref(), Some(format!("401: token {key} rechazado").as_str()));

        let tr_path = dir.join("transcript.jsonl");
        std::fs::write(&tr_path, &jsonl).unwrap();
        let mut f = Flight::new(1, Some(tr_path), None, None, true);
        assert!(!f.parsed.tools[0].summary.contains(&key));
        assert!(f.refresh(None, false));
        assert_eq!(f.parsed.tools[0].summary, cmd);
        assert!(f.parsed.tools[0].error.as_deref().unwrap().contains(&key));
        assert!(!f.refresh(None, false));
        assert!(f.refresh(None, true));
        assert!(!f.parsed.tools[0].summary.contains(&key));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarizes_tool_inputs() {
        assert_eq!(summarize(&json!({"command": "ls -la\n/x"}), None, true), "ls -la /x");
        assert_eq!(summarize(&json!({"file_path": "/repo/src/main.rs"}), Some("/repo"), true), "src/main.rs");
        assert_eq!(summarize(&json!({"todos": [1]}), None, true), r#"{"todos":[1]}"#);
        assert_eq!(summarize(&Value::Null, None, true), "");
        assert_eq!(summarize(&json!({"command": "x".repeat(200)}), None, true).chars().count(), 91);
    }

    #[test]
    fn incremental_flight_refresh_and_cached_view_reuse() {
        let path = std::env::temp_dir().join(format!("nictalope-flight-inc-{}", uuid::Uuid::new_v4().simple()));
        let l1 = json!({"type":"user","timestamp":"2026-11-29T10:00:00Z","message":{"content":"Hola"}});
        let l2 = json!({"type":"assistant","timestamp":"2026-11-29T10:00:02Z","requestId":"r1","message":{"id":"m1","stop_reason":"tool_use","usage":{"input_tokens":100,"output_tokens":20},"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a.rs"}}]}} );
        std::fs::write(&path, format!("{l1}\n{l2}\n")).unwrap();

        let mut f = Flight::new(1, Some(path.clone()), None, None, true);
        assert_eq!(f.parsed.tools.len(), 1);
        assert!(f.parsed.tools[0].end.is_none());

        let v1 = f.cached_view(None, 1_700_000_000_100, true);
        let v2 = f.cached_view(None, 1_700_000_000_900, true);
        assert!(Arc::ptr_eq(&v1, &v2), "misma caché dentro del mismo segundo");

        let l3 = json!({"type":"user","timestamp":"2026-11-29T10:00:03Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"x".repeat(50_000)}]}} );
        let mut out = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(out, "{l3}").unwrap();
        drop(out);

        f.checked = Instant::now() - std::time::Duration::from_secs(2);
        assert!(f.refresh(None, true));
        assert!(f.parsed.tools[0].end.is_some());
        let v3 = f.cached_view(None, 1_700_000_000_900, true);
        assert!(!Arc::ptr_eq(&v1, &v3));
        let _ = std::fs::remove_file(&path);
    }
}
