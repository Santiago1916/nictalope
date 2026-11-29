//! Agente atascado: lee el transcript de cada panel de a poco (solo lo nuevo) y avisa cuando el
//! agente da vueltas en el turno actual: la misma herramienta con la misma entrada una y otra vez,
//! el mismo error repetido, o muchos tokens y minutos sin editar ningún archivo.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui;
use serde::Deserialize;
use serde_json::Value;

use crate::layout::PaneId;
use crate::metrics::{fnv, parse_ts};

/// Al empezar a mirar un transcript largo se lee solo su final (el turno actual está ahí).
const TAIL_START: u64 = 4 * 1024 * 1024;
/// Tope de lo que se lee en una pasada (si el agente escribió muchísimo, sigue en la próxima).
const MAX_READ: u64 = 8 * 1024 * 1024;
/// Cada cuánto mira el hilo si los transcripts crecieron.
const POLL: Duration = Duration::from_millis(1000);
/// Herramientas que cambian archivos: una exitosa es avance.
const EDIT_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct StuckConfig {
    pub enabled: bool,
    /// Misma herramienta con la misma entrada N veces (seguidas o casi seguidas).
    pub repeats: u32,
    /// El mismo error en los resultados de herramientas N veces.
    pub errors: u32,
    /// Tokens de salida sin ningún Edit/Write/MultiEdit exitoso (0 = no se mira).
    pub tokens: u64,
    /// Minutos trabajando sin editar ningún archivo (0 = no se mira).
    pub minutes: u64,
    /// Aviso del sistema si la ventana no tiene el foco.
    pub notify: bool,
}

impl Default for StuckConfig {
    fn default() -> Self {
        Self { enabled: true, repeats: 4, errors: 4, tokens: 150_000, minutes: 20, notify: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// La misma llamada (herramienta + entrada) varias veces.
    Repeat,
    /// El mismo error en varios resultados.
    Error,
    /// Mucho trabajo sin editar nada.
    NoEdits,
}

/// Lo que se detectó en el turno actual de un panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stuck {
    pub kind: Kind,
    /// Veces que se repitió la llamada o el error.
    pub count: u32,
    /// Herramienta de la llamada o del error.
    pub tool: String,
    /// La entrada repetida o el texto del error (cortados).
    pub sample: String,
    /// Tokens de salida y minutos desde la última edición (o desde el inicio del turno).
    pub tokens: u64,
    pub minutes: u64,
    /// Identidad del episodio: para avisar una sola vez y para «ignorar».
    pub key: u64,
}

impl Stuck {
    /// La muestra para la interfaz: con los secretos tapados si `mask` (`[secrets] mask`). Viene
    /// del transcript tal cual (`curl -H "Authorization: Bearer …"`): no es la terminal, pero se ve igual.
    pub fn shown(&self, mask: bool) -> String {
        if mask { crate::secrets_guard::redact(&self.sample) } else { self.sample.clone() }
    }
}

struct Call {
    sig: u64,
    tool: String,
    summary: String,
}

struct Outcome {
    /// Huella del error normalizado (None = salió bien).
    err: Option<u64>,
    tool: String,
    text: String,
}

/// El estado del turno actual, armado línea a línea.
#[derive(Default)]
pub struct Detector {
    calls: VecDeque<Call>,
    results: VecDeque<Outcome>,
    /// tool_use_id → herramienta (para saber de qué es cada resultado).
    pending: HashMap<String, String>,
    seen: HashSet<String>,
    out_tokens: u64,
    /// Respuesta que se está contando: Claude repite la misma en varias líneas (una por bloque).
    msg: Option<(String, u64)>,
    /// Inicio del turno o última edición exitosa (segundos Unix del transcript).
    since: Option<i64>,
    /// Última línea con hora.
    last: Option<i64>,
    /// Inicio del turno (identifica el episodio para no avisar dos veces).
    turn: Option<i64>,
}

#[derive(Deserialize)]
struct StuckLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "isMeta", default)]
    is_meta: bool,
    #[serde(rename = "isCompactSummary", default)]
    is_compact: bool,
    message: Option<StuckMessage>,
}

#[derive(Deserialize)]
struct StuckMessage {
    id: Option<String>,
    usage: Option<StuckUsage>,
    content: Option<crate::reader::ContentBlocks<StuckBlock>>,
}

#[derive(Deserialize)]
struct StuckUsage {
    output_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct StuckBlock {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    id: Option<String>,
    name: Option<String>,
    input: Option<Value>,
    tool_use_id: Option<String>,
}

const MAX_SEEN_TOOLS: usize = 512;

fn might_have_error(line: &str) -> bool {
    line.contains("\"is_error\"") && line.contains("true")
}

impl Detector {
    /// Procesa una línea JSONL del transcript.
    pub fn feed(&mut self, line: &str) {
        if !line.contains("\"user\"") && !line.contains("\"assistant\"") {
            return;
        }
        // Si no hay `is_error: true`, se descarta el `content` de `tool_result` sin asignarlo en el heap.
        if might_have_error(line) {
            self.feed_error_line(line);
            return;
        }
        let Ok(v) = serde_json::from_str::<StuckLine>(line) else { return };
        if v.is_sidechain || v.is_meta || v.is_compact {
            return;
        }
        let ts = v.timestamp.as_deref().and_then(parse_ts);
        let Some(msg) = v.message else { return };
        match v.kind.as_deref() {
            Some("user") => {
                let prompt = match &msg.content {
                    Some(crate::reader::ContentBlocks::Text(s)) => s.clone(),
                    Some(crate::reader::ContentBlocks::Blocks(items)) => items
                        .iter()
                        .filter(|b| b.kind.as_deref() == Some("text"))
                        .filter_map(|b| b.text.as_deref())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                if !crate::reader::is_noise(&prompt) {
                    self.new_turn(ts);
                }
                self.touch(ts);
                if let Some(crate::reader::ContentBlocks::Blocks(items)) = msg.content {
                    for b in items.into_iter().filter(|b| b.kind.as_deref() == Some("tool_result")) {
                        let tool = b.tool_use_id.as_deref().and_then(|id| self.pending.remove(id)).unwrap_or_default();
                        let edit = EDIT_TOOLS.contains(&tool.as_str());
                        self.push_result(Outcome { err: None, tool, text: String::new() });
                        if edit {
                            self.on_edit();
                        }
                    }
                }
            }
            Some("assistant") => {
                self.touch(ts);
                if let Some(out) = msg.usage.and_then(|u| u.output_tokens) {
                    let id = msg.id.unwrap_or_default();
                    match &mut self.msg {
                        Some((cur, counted)) if *cur == id && !id.is_empty() => {
                            self.out_tokens += out.saturating_sub(*counted);
                            *counted = (*counted).max(out);
                        }
                        _ => {
                            self.out_tokens += out;
                            self.msg = Some((id, out));
                        }
                    }
                }
                if let Some(crate::reader::ContentBlocks::Blocks(items)) = msg.content {
                    for b in items.into_iter().filter(|b| b.kind.as_deref() == Some("tool_use")) {
                        let id = b.id.unwrap_or_default();
                        if !id.is_empty() && !self.seen.insert(id.clone()) {
                            continue;
                        }
                        if self.seen.len() > MAX_SEEN_TOOLS {
                            self.seen.clear();
                            if !id.is_empty() {
                                self.seen.insert(id.clone());
                            }
                        }
                        let tool = b.name.unwrap_or_else(|| "?".into());
                        let input = b.input.unwrap_or(Value::Null);
                        let sig = fnv(&format!("{tool}\u{1}{input}"));
                        self.calls.push_back(Call { sig, tool: tool.clone(), summary: summarize(&input) });
                        if self.calls.len() > 64 {
                            self.calls.pop_front();
                        }
                        if !id.is_empty() {
                            if self.pending.len() >= MAX_SEEN_TOOLS {
                                self.pending.clear();
                            }
                            self.pending.insert(id, tool);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn feed_error_line(&mut self, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        // Los subagentes y los mensajes internos no son parte del turno que ves.
        if v["isSidechain"] == true || v["isMeta"] == true || v["isCompactSummary"] == true {
            return;
        }
        let ts = v["timestamp"].as_str().and_then(parse_ts);
        match v["type"].as_str() {
            Some("user") => {
                let content = &v["message"]["content"];
                let prompt = crate::reader::text_blocks(content).join("\n");
                if !crate::reader::is_noise(&prompt) {
                    self.new_turn(ts);
                }
                self.touch(ts);
                for b in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
                    let tool = b["tool_use_id"].as_str().and_then(|id| self.pending.remove(id)).unwrap_or_default();
                    if b["is_error"] == true {
                        let text = result_text(&b["content"]);
                        self.push_result(Outcome { err: Some(fnv(&normalize(&text))), tool, text: clip(&text, 400) });
                    } else {
                        let edit = EDIT_TOOLS.contains(&tool.as_str());
                        self.push_result(Outcome { err: None, tool, text: String::new() });
                        if edit {
                            self.on_edit();
                        }
                    }
                }
            }
            Some("assistant") => {
                self.touch(ts);
                let msg = &v["message"];
                if let Some(out) = msg["usage"]["output_tokens"].as_u64() {
                    let id = msg["id"].as_str().unwrap_or("").to_string();
                    match &mut self.msg {
                        Some((cur, counted)) if *cur == id && !id.is_empty() => {
                            self.out_tokens += out.saturating_sub(*counted);
                            *counted = (*counted).max(out);
                        }
                        _ => {
                            self.out_tokens += out;
                            self.msg = Some((id, out));
                        }
                    }
                }
                for b in msg["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use") {
                    let id = b["id"].as_str().unwrap_or("").to_string();
                    if !id.is_empty() && !self.seen.insert(id.clone()) {
                        continue;
                    }
                    let tool = b["name"].as_str().unwrap_or("?").to_string();
                    let input = &b["input"];
                    let sig = fnv(&format!("{tool}\u{1}{input}"));
                    self.calls.push_back(Call { sig, tool: tool.clone(), summary: summarize(input) });
                    if self.calls.len() > 64 {
                        self.calls.pop_front();
                    }
                    if !id.is_empty() {
                        self.pending.insert(id, tool);
                    }
                }
            }
            _ => {}
        }
    }

    fn touch(&mut self, ts: Option<i64>) {
        if let Some(t) = ts {
            self.since.get_or_insert(t);
            self.last = Some(self.last.map_or(t, |l| l.max(t)));
        }
    }

    fn new_turn(&mut self, ts: Option<i64>) {
        *self = Detector { since: ts, last: ts, turn: ts, ..Default::default() };
    }

    fn push_result(&mut self, o: Outcome) {
        self.results.push_back(o);
        if self.results.len() > 64 {
            self.results.pop_front();
        }
    }

    /// Editó un archivo: cambió de rumbo. Las repeticiones y el contador de trabajo sin editar
    /// vuelven a cero (repetir `cargo test` entre ediciones es sano). Los errores se quedan: el
    /// mismo error después de cada edición también es dar vueltas.
    fn on_edit(&mut self) {
        self.calls.clear();
        self.out_tokens = 0;
        self.since = self.last;
    }

    /// ¿Está atascado según los umbrales? Primero la repetición, después el error, después el resto.
    pub fn check(&self, cfg: &StuckConfig) -> Option<Stuck> {
        let tokens = self.out_tokens;
        let minutes = match (self.since, self.last) {
            (Some(s), Some(l)) => (l - s).max(0) as u64 / 60,
            _ => 0,
        };
        let base = Stuck { kind: Kind::Repeat, count: 0, tool: String::new(), sample: String::new(), tokens, minutes, key: 0 };
        if cfg.repeats >= 2 {
            let window = cfg.repeats as usize * 2;
            let recent: Vec<&Call> = self.calls.iter().rev().take(window).collect();
            if let Some((sig, n)) = most_common(recent.iter().map(|c| c.sig))
                && n >= cfg.repeats
                && let Some(c) = recent.iter().find(|c| c.sig == sig)
            {
                let key = fnv(&format!("repeat:{sig}:{}", self.turn.unwrap_or(0)));
                return Some(Stuck { count: n, tool: c.tool.clone(), sample: c.summary.clone(), key, ..base });
            }
        }
        if cfg.errors >= 2 {
            let window = cfg.errors as usize * 2;
            let recent: Vec<&Outcome> = self.results.iter().rev().take(window).collect();
            if let Some((sig, n)) = most_common(recent.iter().filter_map(|o| o.err))
                && n >= cfg.errors
                && let Some(o) = recent.iter().find(|o| o.err == Some(sig))
            {
                let key = fnv(&format!("error:{sig}:{}", self.turn.unwrap_or(0)));
                return Some(Stuck { kind: Kind::Error, count: n, tool: o.tool.clone(), sample: o.text.clone(), key, ..base });
            }
        }
        let by_tokens = cfg.tokens > 0 && tokens >= cfg.tokens;
        let by_time = cfg.minutes > 0 && minutes >= cfg.minutes;
        if by_tokens || by_time {
            let key = fnv(&format!("noedit:{}", self.since.unwrap_or(0)));
            return Some(Stuck { kind: Kind::NoEdits, key, ..base });
        }
        None
    }
}

/// El valor que más se repite y cuántas veces (en empate, el más reciente: el primero de la lista).
fn most_common(items: impl Iterator<Item = u64>) -> Option<(u64, u32)> {
    let mut counts: Vec<(u64, u32)> = Vec::new();
    for s in items {
        match counts.iter_mut().find(|(k, _)| *k == s) {
            Some((_, n)) => *n += 1,
            None => counts.push((s, 1)),
        }
    }
    counts.into_iter().reduce(|best, c| if c.1 > best.1 { c } else { best })
}

/// Texto de un resultado de herramienta (cadena o lista de bloques).
fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(_) => crate::reader::text_blocks(content).join("\n"),
        _ => String::new(),
    }
}

/// Lo que se muestra de una llamada: el comando, el archivo o el patrón (si no, la entrada entera).
fn summarize(input: &Value) -> String {
    let s = ["command", "file_path", "notebook_path", "pattern", "url", "query", "prompt", "description"]
        .iter()
        .find_map(|k| input[*k].as_str().map(str::to_string))
        .unwrap_or_else(|| input.to_string());
    clip(&s, 240)
}

/// Corta en `max` caracteres, sin partir un secreto: un pedazo ya no se reconoce y quedaría a la
/// vista aunque se tape (ver `Stuck::shown`). Si el corte cae dentro de uno, se corta antes.
/// Solo escanea una ventana corta alrededor de `cut` en vez de megabytes enteros.
fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    let Some((mut cut, _)) = s.char_indices().nth(max) else { return s.to_string() };
    if let Some(pem) = s[..cut].rfind("-----BEGIN ")
        && s[pem..cut].contains("PRIVATE KEY-----")
        && !s[pem..cut].contains("-----END ")
    {
        cut = pem;
    } else {
        let extra = s[cut..].find(char::is_whitespace).unwrap_or_else(|| (s.len() - cut).min(512));
        let end = s.floor_char_boundary((cut + extra.min(512)).min(s.len()));
        if let Some(f) = crate::secrets_guard::find(&s[..end]).into_iter().find(|f| f.range.start < cut && cut < f.range.end) {
            cut = f.range.start;
        }
    }
    format!("{}…", s[..cut].trim_end())
}

fn is_temp_path(word: &str) -> bool {
    let w = word.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')' | '[' | ']' | ',' | ':' | ';'));
    ["/tmp/", "/private/tmp/", "/var/folders/", "/private/var/", "\\Temp\\", "\\AppData\\Local\\Temp"]
        .iter()
        .any(|m| w.contains(m))
        || w.starts_with("/tmp")
}

/// El error sin lo que cambia de una vez a otra: números, huellas hexadecimales, rutas temporales,
/// colores ANSI y espacios. Así dos fallas iguales se reconocen aunque cambien la hora o el PID.
pub fn normalize(text: &str) -> String {
    let mut clean = String::with_capacity(text.len().min(4096));
    let mut chars = text.chars().take(4000).peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Secuencia ANSI: ESC [ … letra.
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        clean.push(c);
    }
    let mut out = Vec::new();
    for word in clean.split_whitespace() {
        if is_temp_path(word) {
            out.push("<tmp>".to_string());
            continue;
        }
        let mut w = String::new();
        let mut run = String::new();
        let flush = |run: &mut String, w: &mut String| {
            if run.is_empty() {
                return;
            }
            let hex = run.len() >= 8 && run.chars().all(|c| c.is_ascii_hexdigit()) && run.chars().any(|c| c.is_ascii_digit());
            if hex {
                w.push('#');
            } else {
                let mut digits = false;
                for c in run.chars() {
                    if c.is_ascii_digit() {
                        if !digits {
                            w.push('#');
                        }
                        digits = true;
                    } else {
                        w.push(c);
                        digits = false;
                    }
                }
            }
            run.clear();
        };
        for c in word.chars() {
            if c.is_alphanumeric() {
                run.push(c);
            } else {
                flush(&mut run, &mut w);
                w.push(c);
            }
        }
        flush(&mut run, &mut w);
        out.push(w);
    }
    out.join(" ")
}

/// Un transcript que se lee de a poco: guarda hasta dónde llegó.
pub struct Watch {
    pub path: PathBuf,
    offset: u64,
    /// Se está descartando una línea cortada (la primera al empezar por el final, o una más larga que
    /// `max_read`) hasta su salto de línea.
    skipping: bool,
    /// Tope por pasada (`MAX_READ`; los tests usan uno chico).
    max_read: u64,
    pub det: Detector,
}

impl Watch {
    pub fn new(path: PathBuf) -> Self {
        Self { path, offset: 0, skipping: false, max_read: MAX_READ, det: Detector::default() }
    }

    /// Lee lo nuevo, hasta el último salto de línea completo. `true` si leyó algo.
    pub fn poll(&mut self) -> bool {
        let Ok(mut f) = std::fs::File::open(&self.path) else { return false };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // Se truncó o se reemplazó: se empieza de nuevo.
            *self = Watch { max_read: self.max_read, ..Watch::new(self.path.clone()) };
        }
        if len == self.offset {
            return false;
        }
        if self.offset == 0 && len > TAIL_START {
            self.offset = len - TAIL_START;
            self.skipping = true;
        }
        if f.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let limit = (len - self.offset).min(self.max_read);
        let mut reader = BufReader::new(f.by_ref().take(limit));
        let mut buf = Vec::new();
        let mut read = false;
        let mut consumed = 0u64;
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 {
                break;
            }
            if buf.last() != Some(&b'\n') {
                // Si llenó toda la pasada sin salto, la línea es más larga que el tope (p. ej. imágenes en
                // base64): se descarta hasta su salto, para no releer lo mismo cada segundo sin avanzar.
                // Si no, es una línea a medio escribir: se relee la próxima vez.
                if consumed + n as u64 == limit && limit == self.max_read {
                    self.offset += n as u64;
                    self.skipping = true;
                }
                break;
            }
            consumed += n as u64;
            self.offset += n as u64;
            if std::mem::take(&mut self.skipping) {
                continue;
            }
            read = true;
            self.det.feed(&String::from_utf8_lossy(&buf));
        }
        read
    }
}

/// Lo que comparten la interfaz y el hilo que lee.
#[derive(Default)]
pub struct Shared {
    /// Panel → transcript a mirar (lo fija la interfaz).
    pub targets: HashMap<PaneId, PathBuf>,
    pub cfg: StuckConfig,
    /// Panel → lo que se detectó (lo fija el hilo).
    pub found: HashMap<PaneId, Stuck>,
}

/// Hilo que mira los transcripts de los paneles (nunca en el cuadro de la interfaz).
pub struct Monitor {
    pub shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Monitor {
    pub fn spawn(ctx: egui::Context) -> Monitor {
        let shared: Arc<Mutex<Shared>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st) = (shared.clone(), stop.clone());
        std::thread::Builder::new()
            .name("nictalope-stuck".into())
            .spawn(move || {
                let mut watches: HashMap<PaneId, Watch> = HashMap::new();
                while !st.load(Ordering::Relaxed) {
                    let (targets, cfg) = match sh.lock() {
                        Ok(s) => (s.targets.clone(), s.cfg.clone()),
                        Err(_) => return,
                    };
                    watches.retain(|id, w| targets.get(id) == Some(&w.path));
                    let mut found = HashMap::new();
                    for (id, path) in targets {
                        let w = watches.entry(id).or_insert_with(|| Watch::new(path));
                        w.poll();
                        if let Some(s) = w.det.check(&cfg) {
                            found.insert(id, s);
                        }
                    }
                    if let Ok(mut s) = sh.lock()
                        && s.found != found
                    {
                        s.found = found;
                        ctx.request_repaint();
                    }
                    std::thread::sleep(POLL);
                }
            })
            .ok();
        Monitor { shared, stop }
    }

    /// Fija qué transcripts mirar y con qué umbrales; devuelve lo último que se detectó.
    pub fn sync(&self, targets: HashMap<PaneId, PathBuf>, cfg: &StuckConfig) -> HashMap<PaneId, Stuck> {
        let Ok(mut s) = self.shared.lock() else { return HashMap::new() };
        s.targets = targets;
        if s.cfg != *cfg {
            s.cfg = cfg.clone();
        }
        let s = &mut *s;
        s.found.retain(|id, _| s.targets.contains_key(id));
        s.found.clone()
    }
}

/// Lee un transcript entero de una vez (para los tests).
#[cfg(test)]
pub fn scan(path: &std::path::Path, cfg: &StuckConfig) -> Option<Stuck> {
    let mut w = Watch::new(path.to_path_buf());
    while w.poll() {}
    w.det.check(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_longer_than_a_pass_is_skipped() {
        let dir = std::env::temp_dir().join(format!("nictalope-stuck-long-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let user = r#"{"type":"user","message":{"role":"user","content":"hola"}}"#;
        let long = format!(r#"{{"type":"user","message":{{"content":"{}"}}}}"#, "x".repeat(300));
        std::fs::write(&path, format!("{user}\n{long}\n{user}\n")).unwrap();
        let mut w = Watch { max_read: 100, ..Watch::new(path.clone()) };
        // Cada pasada avanza: la línea larga se descarta y la que sigue se lee.
        let mut passes = 0;
        while w.offset < std::fs::metadata(&path).unwrap().len() && passes < 20 {
            w.poll();
            passes += 1;
        }
        assert_eq!(w.offset, std::fs::metadata(&path).unwrap().len(), "se quedó trabado en la línea larga");
        std::fs::remove_dir_all(&dir).ok();
    }
    use serde_json::json;

    /// Arma un transcript sintético con la forma de los de Claude Code.
    struct T {
        lines: Vec<String>,
        n: u32,
        sec: i64,
    }

    impl T {
        fn new() -> T {
            T { lines: Vec::new(), n: 0, sec: 0 }
        }
        fn ts(&mut self, secs: i64) -> String {
            self.sec += secs;
            let (m, s) = (self.sec / 60, self.sec % 60);
            format!("2026-11-29T{:02}:{:02}:{:02}Z", 10 + m / 60, m % 60, s)
        }
        fn prompt(&mut self, text: &str) -> &mut T {
            let ts = self.ts(5);
            self.lines.push(json!({"type":"user","timestamp":ts,"message":{"role":"user","content":text}}).to_string());
            self
        }
        /// Una llamada y su resultado (`err` = texto del error, si falló).
        fn tool(&mut self, name: &str, input: Value, err: Option<&str>, out_tokens: u64) -> &mut T {
            self.n += 1;
            let id = format!("toolu_{}", self.n);
            let ts = self.ts(30);
            self.lines.push(
                json!({"type":"assistant","timestamp":ts,"message":{"id":format!("msg_{}", self.n),
                    "content":[{"type":"tool_use","id":id,"name":name,"input":input}],
                    "usage":{"output_tokens":out_tokens}}})
                .to_string(),
            );
            let ts = self.ts(10);
            let result = match err {
                Some(e) => json!({"type":"tool_result","tool_use_id":id,"content":e,"is_error":true}),
                None => json!({"type":"tool_result","tool_use_id":id,"content":"ok"}),
            };
            self.lines.push(json!({"type":"user","timestamp":ts,"message":{"content":[result]}}).to_string());
            self
        }
        fn text(&self) -> String {
            self.lines.iter().map(|l| format!("{l}\n")).collect()
        }
        fn detect(&self, cfg: &StuckConfig) -> Option<Stuck> {
            let mut d = Detector::default();
            for l in &self.lines {
                d.feed(l);
            }
            d.check(cfg)
        }
    }

    fn bash(cmd: &str) -> Value {
        json!({"command": cmd})
    }

    #[test]
    fn same_call_four_times_almost_in_a_row() {
        let cfg = StuckConfig::default();
        let mut t = T::new();
        t.prompt("arregla el build");
        for i in 0..3 {
            t.tool("Bash", bash("cargo build"), None, 200);
            // Casi seguidas: una lectura distinta en medio no la salva.
            if i == 1 {
                t.tool("Read", json!({"file_path": "src/main.rs"}), None, 100);
            }
        }
        assert_eq!(t.detect(&cfg), None, "3 veces todavía no");
        t.tool("Bash", bash("cargo build"), None, 200);
        let s = t.detect(&cfg).expect("4 veces la misma llamada");
        assert_eq!((s.kind, s.count, s.tool.as_str(), s.sample.as_str()), (Kind::Repeat, 4, "Bash", "cargo build"));
        // Cambia de rumbo: otras llamadas sacan la repetida de la ventana.
        for f in ["a", "b", "c", "d", "e"] {
            t.tool("Read", json!({ "file_path": f }), None, 100);
        }
        assert_eq!(t.detect(&cfg), None);
    }

    #[test]
    fn same_failing_edit_counts_and_errors_are_normalized() {
        let cfg = StuckConfig { repeats: 10, ..Default::default() };
        let mut t = T::new();
        t.prompt("cambia el total");
        for i in 0..4 {
            // El mismo error con otro número de línea, otro PID y otra carpeta temporal.
            let e = format!(
                "\x1b[31merror\x1b[0m: no compila en src/cart.rs:{} (pid {}) ver /var/folders/x{i}/T/out-{i}.log hash a1b2c3d{i}e5",
                40 + i,
                9000 + i
            );
            t.tool("Bash", bash(&format!("cargo test -- caso{i}")), Some(&e), 300);
        }
        let s = t.detect(&cfg).expect("mismo error 4 veces");
        assert_eq!((s.kind, s.count, s.tool.as_str()), (Kind::Error, 4, "Bash"));
        assert!(s.sample.contains("no compila"));
        // Un error distinto no se suma.
        assert_ne!(normalize("error: falta el archivo a.rs"), normalize("error: falta el archivo b.rs"));
        assert_eq!(normalize("línea 12 de 400"), normalize("línea 7 de 3"));
    }

    #[test]
    fn many_tokens_or_minutes_without_editing() {
        let mut t = T::new();
        t.prompt("investiga y arregla");
        for i in 0..6 {
            t.tool("Grep", json!({ "pattern": format!("p{i}") }), None, 30_000);
        }
        let s = t.detect(&StuckConfig::default()).expect("180k tokens sin editar");
        assert_eq!(s.kind, Kind::NoEdits);
        assert_eq!(s.tokens, 180_000);
        // Por tiempo: 6 llamadas × 40 s = 4 min; con un umbral de 3 min dispara.
        let cfg = StuckConfig { tokens: 0, minutes: 3, ..Default::default() };
        assert_eq!(t.detect(&cfg).map(|s| s.kind), Some(Kind::NoEdits));
        // Una edición exitosa lo limpia.
        t.tool("Edit", json!({"file_path": "src/a.rs", "old_string": "a", "new_string": "b"}), None, 500);
        assert_eq!(t.detect(&StuckConfig::default()), None);
        // Una edición que falla no cuenta como avance.
        let mut u = T::new();
        u.prompt("x");
        for i in 0..6 {
            u.tool("Edit", json!({ "file_path": format!("f{i}") }), Some(&format!("falla distinta {i}x")), 30_000);
        }
        assert_eq!(u.detect(&StuckConfig { errors: 10, ..Default::default() }).map(|s| s.kind), Some(Kind::NoEdits));
    }

    #[test]
    fn healthy_turn_does_not_fire() {
        let cfg = StuckConfig::default();
        let mut t = T::new();
        t.prompt("agrega el cupón");
        t.tool("Read", json!({"file_path": "src/cart.rs"}), None, 800);
        t.tool("Grep", json!({"pattern": "cupon"}), None, 400);
        // Ciclo editar → probar: el mismo `cargo test` entre ediciones es sano.
        for i in 0..6 {
            t.tool("Edit", json!({"file_path": "src/cart.rs", "old_string": format!("v{i}")}), None, 2000);
            t.tool("Bash", bash("cargo test"), None, 300);
        }
        // Un error suelto tampoco.
        t.tool("Bash", bash("cargo clippy"), Some("warning: unused variable `x` at line 3"), 300);
        assert_eq!(t.detect(&cfg), None);
    }

    /// Una key inventada, armada en tiempo de ejecución (el código no tiene nada con forma de secreto).
    fn fake_key() -> String {
        ["sk-", "ant-", "api03-Zx8Qm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye2Ua4-AA"].concat()
    }

    #[test]
    fn secrets_in_the_sample_are_masked_when_shown() {
        let key = fake_key();
        let cmd = format!("curl -H \"Authorization: Bearer {key}\" https://api.example.com/v1/models");
        let mut t = T::new();
        t.prompt("prueba la api");
        for _ in 0..4 {
            t.tool("Bash", bash(&cmd), None, 200);
        }
        let s = t.detect(&StuckConfig::default()).expect("4 veces el mismo curl");
        assert_eq!(s.kind, Kind::Repeat);
        let shown = s.shown(true);
        assert!(!shown.contains(&key) && shown.contains("Bearer sk-ant-") && shown.contains(crate::secrets_guard::DOT));
        // Con `mask = false` se ve como en el transcript.
        assert!(s.shown(false).contains(&key));
        // El mismo error con la key adentro, también.
        let mut t = T::new();
        t.prompt("prueba la api");
        for i in 0..4 {
            t.tool("Bash", bash(&format!("./deploy.sh {i}")), Some(&format!("401: token {key} rechazado")), 100);
        }
        let s = t.detect(&StuckConfig::default()).expect("4 veces el mismo error");
        assert!(s.kind == Kind::Error && !s.shown(true).contains(&key));
    }

    #[test]
    fn clip_does_not_cut_a_secret_in_half() {
        let key = fake_key();
        // El corte (en 20) cae dentro de la key: se corta antes, para que no quede un pedazo sin tapar.
        let s = clip(&format!("export A=1; echo {key} listo"), 20);
        assert_eq!(s, "export A=1; echo…");
        assert_eq!(clip("cargo build --release", 5), "cargo…");
        assert_eq!(clip("  corto  ", 50), "corto");
    }

    #[test]
    fn new_turn_clears_and_subagents_are_ignored() {
        let cfg = StuckConfig::default();
        let mut t = T::new();
        t.prompt("uno");
        for _ in 0..4 {
            t.tool("Bash", bash("make"), None, 100);
        }
        assert!(t.detect(&cfg).is_some());
        // Recordatorios y comandos locales no abren turno.
        t.lines.push(json!({"type":"user","message":{"content":"<system-reminder>x</system-reminder>"}}).to_string());
        assert!(t.detect(&cfg).is_some());
        t.prompt("otra cosa");
        assert_eq!(t.detect(&cfg), None);
        // Las líneas de un subagente no cuentan.
        for i in 0..4 {
            t.lines.push(
                json!({"type":"assistant","isSidechain":true,"message":{"content":[
                    {"type":"tool_use","id":format!("s{i}"),"name":"Bash","input":{"command":"make"}}]}})
                .to_string(),
            );
        }
        assert_eq!(t.detect(&cfg), None);
    }

    #[test]
    fn streamed_lines_of_one_message_count_once() {
        let mut d = Detector::default();
        for out in [10, 10, 90_000] {
            d.feed(&json!({"type":"assistant","message":{"id":"m1","content":[],"usage":{"output_tokens":out}}}).to_string());
        }
        d.feed(&json!({"type":"assistant","message":{"id":"m2","content":[],"usage":{"output_tokens":70_000}}}).to_string());
        assert_eq!(d.out_tokens, 160_000);
    }

    #[test]
    fn watch_reads_only_the_new_complete_lines() {
        let dir = std::env::temp_dir().join(format!("nictalope-stuck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.jsonl");
        let mut t = T::new();
        t.prompt("arregla");
        for _ in 0..3 {
            t.tool("Bash", bash("npm test"), None, 100);
        }
        // Termina con una línea a medio escribir.
        std::fs::write(&path, format!("{}{{\"type\":\"assist", t.text())).unwrap();
        let mut w = Watch::new(path.clone());
        assert!(w.poll());
        assert_eq!(w.det.check(&StuckConfig::default()), None);
        assert!(!w.poll(), "nada nuevo");
        let before = w.offset;
        t.tool("Bash", bash("npm test"), None, 100);
        std::fs::write(&path, t.text()).unwrap();
        assert!(w.poll());
        assert!(w.offset > before);
        assert_eq!(w.det.check(&StuckConfig::default()).map(|s| s.count), Some(4));
        assert_eq!(scan(&path, &StuckConfig::default()).map(|s| s.kind), Some(Kind::Repeat));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn template_matches_defaults() {
        let cfg: crate::config::Config = toml::from_str(crate::config::TEMPLATE).unwrap();
        assert_eq!(cfg.stuck, StuckConfig::default());
        let off: crate::config::Config = toml::from_str("[stuck]\nenabled = false\nrepeats = 6").unwrap();
        assert!(!off.stuck.enabled && off.stuck.repeats == 6 && off.stuck.errors == 4);
    }

    #[test]
    fn detector_bounds_seen_tools_and_clips_large_text_fast() {
        let mut d = Detector::default();
        for i in 0..700 {
            let line = json!({
                "type": "assistant",
                "timestamp": "2026-11-29T10:00:00Z",
                "message": {
                    "id": format!("m{i}"),
                    "content": [{"type": "tool_use", "id": format!("tu_{i}"), "name": "Read", "input": {"file_path": "a.rs"}}]
                }
            })
            .to_string();
            d.feed(&line);
        }
        assert!(d.seen.len() <= MAX_SEEN_TOOLS);
        assert!(d.pending.len() <= MAX_SEEN_TOOLS);

        let huge = format!("{} fin", "palabra ".repeat(50_000));
        let clipped = clip(&huge, 400);
        assert!(clipped.ends_with('…') && clipped.chars().count() <= 401);
    }
}
