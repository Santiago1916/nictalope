//! Métricas de uso de Claude Code: tokens y costo por día, proyecto, modelo, agente y perfil, con
//! la ventana de 5 h y los últimos 7 días. Salen de los transcripts
//! (`<carpeta de Claude>/projects/**/*.jsonl`) de `~/.claude` y de la carpeta de cada perfil.
//!
//! Un hilo aparte los indexa de forma incremental (offset por archivo) y agrega el uso en cubetas
//! por hora; el índice se guarda en la carpeta de estado (`metrics-index.json`, JSON compacto) para
//! no releer gigas cada vez. El costo se calcula al mostrar, con la tabla de precios (configurable
//! en `[metrics.prices]`), así que cambiar un precio no obliga a reindexar.
//!
//! Aparte se acumula el uso por (proyecto, rama git, modelo) con el `gitBranch` de cada línea: es
//! lo que muestra el sidebar como «costo de la rama» (ver `branch_cost`) y, sumando las ramas y
//! carpetas de un PR, como «costo del PR» (ver `spend`).
//!
//! Retention (the index outlives the transcripts, which Claude Code deletes after
//! `cleanupPeriodDays`): `seen` keeps, per response key, the last day it was read, and every
//! transcript remembers the first day it holds; keys older than the oldest transcript that still
//! exists cannot show up again (a transcript read again from the start still exists, so its keys
//! stay) and are dropped. Hourly rows older than [`HOURLY_DAYS`] are folded into one row per local
//! day. A full walk of every Claude folder runs every [`FULL_SCAN`]; in between only the sessions
//! that changed recently and the project folders whose listing changed are looked at.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

use crate::waker::Waker;
use serde::{Deserialize, Serialize};

use crate::config::Config;

/// Fecha de los precios incluidos (precios públicos de la API de Anthropic, USD por millón de tokens).
pub const PRICES_DATE: &str = "2026-11-03";

/// 2: suma las cubetas por rama (hay que releer los transcripts para tenerlas completas).
/// 3: the day of each `seen` key and the first day of each transcript (a v2 index is migrated).
const INDEX_VERSION: u32 = 3;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;
/// Hourly rows older than this many days are folded into one row per local day.
pub const HOURLY_DAYS: i64 = 90;
/// Every Claude folder is walked at least this often; in between, only active sessions.
pub const FULL_SCAN: Duration = Duration::from_secs(3 * 60);
/// A session whose transcript grew this recently is checked on every quick pass.
const HOT_FOR: Duration = Duration::from_secs(30 * 60);
/// The index is written at most this often while indexing (and always when the thread stops).
const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);
/// `FileState::first` of a transcript with no usage line read yet: it holds no key.
const NO_USAGE: i64 = i64::MAX;
/// `FileState::first` of a transcript read by an index that did not track it (v2): unknown, so
/// nothing can be dropped from `seen` while it exists.
const UNKNOWN_FIRST: i64 = i64::MIN;

// ------------------------------------------------------------------ configuración y precios

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct MetricsConfig {
    /// Leer `~/.claude` además de las carpetas de los perfiles.
    pub home: bool,
    /// Otras carpetas de Claude Code (lo que pondrías en CLAUDE_CONFIG_DIR).
    pub dirs: Vec<String>,
    /// Precios propios por prefijo de modelo; ganan sobre los incluidos.
    pub prices: HashMap<String, PriceConfig>,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self { home: true, dirs: Vec::new(), prices: HashMap::new() }
    }
}

/// Precio en USD por millón de tokens. Lo que falte de caché sale del de entrada
/// (escritura 5 min = 1,25×, escritura 1 h = 2×, lectura = 0,1×).
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default)]
pub struct PriceConfig {
    pub input: f64,
    pub output: f64,
    pub cache_write: Option<f64>,
    pub cache_write_1h: Option<f64>,
    pub cache_read: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_write: f64,
    pub cache_write_1h: f64,
    pub cache_read: f64,
}

impl From<PriceConfig> for Price {
    fn from(c: PriceConfig) -> Self {
        Price {
            input: c.input,
            output: c.output,
            cache_write: c.cache_write.unwrap_or(c.input * 1.25),
            cache_write_1h: c.cache_write_1h.unwrap_or(c.input * 2.0),
            cache_read: c.cache_read.unwrap_or(c.input * 0.1),
        }
    }
}

/// (prefijo del modelo, entrada, salida, lectura de caché). Las escrituras de caché son 1,25× y 2×
/// la entrada. Haiku 5.5: el precio de prompts de hasta 100K tokens; su lectura de caché es estimada.
/// Incluye también los precios públicos de OpenAI (Codex) y Google Gemini (agy / opencode).
const BUILTIN: &[(&str, f64, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 40.0, 0.20),
    ("claude-fable-5-1", 10.0, 50.0, 0.25),
    ("claude-fable-5", 10.0, 50.0, 1.00),
    ("claude-mythos-5-2", 8.0, 40.0, 0.20),
    ("claude-mythos-5-1", 10.0, 50.0, 0.25),
    ("claude-mythos-5", 10.0, 50.0, 1.00),
    ("claude-opus-5-5", 4.0, 20.0, 0.20),
    ("claude-opus-5", 5.0, 25.0, 0.50),
    ("claude-opus-4-8", 5.0, 25.0, 0.50),
    ("claude-opus-4-7", 5.0, 25.0, 0.50),
    ("claude-opus-4-6", 5.0, 25.0, 0.50),
    ("claude-opus-4-5", 5.0, 25.0, 0.50),
    ("claude-opus-4-1", 15.0, 75.0, 1.50),
    ("claude-opus-4", 15.0, 75.0, 1.50),
    ("claude-sonnet-5-5", 2.0, 10.0, 0.10),
    ("claude-sonnet-5", 2.0, 10.0, 0.20),
    ("claude-sonnet-4-6", 3.0, 15.0, 0.30),
    ("claude-sonnet-4-5", 3.0, 15.0, 0.30),
    ("claude-sonnet-4", 3.0, 15.0, 0.30),
    ("claude-haiku-5-5", 0.10, 0.50, 0.01),
    ("claude-haiku-4-5", 1.0, 5.0, 0.10),
    ("claude-3-7-sonnet", 3.0, 15.0, 0.30),
    ("claude-3-5-sonnet", 3.0, 15.0, 0.30),
    ("claude-3-5-haiku", 0.80, 4.0, 0.08),
    ("claude-3-opus", 15.0, 75.0, 1.50),
    ("claude-3-haiku", 0.25, 1.25, 0.03),
    // OpenAI / Codex
    ("gpt-5-nano", 0.05, 0.40, 0.005),
    ("gpt-5-mini", 0.25, 2.00, 0.025),
    ("gpt-5.4", 2.50, 15.00, 0.25),
    ("gpt-5.3", 1.75, 14.00, 0.175),
    ("gpt-5.2", 1.75, 14.00, 0.175),
    ("gpt-5.1", 1.25, 10.00, 0.125),
    ("gpt-5", 1.25, 10.00, 0.125),
    ("gpt-4.1-nano", 0.10, 0.40, 0.025),
    ("gpt-4.1-mini", 0.40, 1.60, 0.10),
    ("gpt-4.1", 2.00, 8.00, 0.50),
    ("gpt-4o-mini", 0.15, 0.60, 0.075),
    ("gpt-4o", 2.50, 10.00, 1.25),
    ("codex-mini", 1.50, 6.00, 0.375),
    ("o4-mini", 1.10, 4.40, 0.275),
    ("o3-mini", 1.10, 4.40, 0.55),
    ("o3", 2.00, 8.00, 0.50),
    ("o1", 15.00, 60.00, 7.50),
    // Google Gemini
    ("gemini-3-pro", 2.00, 12.00, 0.20),
    ("gemini-3-flash", 0.50, 3.00, 0.05),
    ("gemini-2.5-pro", 1.25, 10.00, 0.125),
    ("gemini-2.5-flash-lite", 0.10, 0.40, 0.01),
    ("gemini-2.5-flash", 0.30, 2.50, 0.03),
];

/// Sufijo con el que se guardan las respuestas en modo rápido (cuestan el doble).
const FAST: &str = " (fast)";

/// `prefix` cubre a `model` si es igual o sigue un separador (para que `opus-4` no tome `opus-40`).
fn covers(model: &str, prefix: &str) -> bool {
    model.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '@', '[', ':', '.']))
}

/// El precio de un modelo: el prefijo más largo, primero entre los tuyos y después los incluidos.
pub fn price_for(model: &str, custom: &HashMap<String, PriceConfig>) -> Option<Price> {
    let (model, fast) = match model.strip_suffix(FAST) {
        Some(m) => (m, true),
        None => (model, false),
    };
    let lower = model.to_lowercase();
    // Bedrock / Vertex / OpenCode: «us.anthropic.claude-...», «openai/gpt-5.4», «models/gemini-...».
    let bare = lower.find("claude").map(|i| &lower[i..]).or_else(|| lower.rsplit_once('/').map(|(_, m)| m)).unwrap_or(&lower);
    let mine = custom
        .iter()
        .filter(|(p, _)| {
            let p = p.to_lowercase();
            covers(&lower, &p) || covers(bare, &p)
        })
        .max_by_key(|(p, _)| p.len())
        .map(|(_, c)| Price::from(*c));
    let price =
        mine.or_else(|| {
            BUILTIN.iter().filter(|(p, ..)| covers(bare, p)).max_by_key(|(p, ..)| p.len()).map(|&(_, input, output, read)| {
                Price { input, output, cache_write: input * 1.25, cache_write_1h: input * 2.0, cache_read: read }
            })
        })?;
    let k = if fast { 2.0 } else { 1.0 };
    Some(Price {
        input: price.input * k,
        output: price.output * k,
        cache_write: price.cache_write * k,
        cache_write_1h: price.cache_write_1h * k,
        cache_read: price.cache_read * k,
    })
}

// ------------------------------------------------------------------ tokens

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    /// Escritura de caché de 5 minutos.
    pub cache_write: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    pub output: u64,
    /// Respuestas del modelo (sin repetidas).
    pub messages: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.cache_write + self.cache_write_1h + self.cache_read + self.output
    }

    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.cache_write += o.cache_write;
        self.cache_write_1h += o.cache_write_1h;
        self.cache_read += o.cache_read;
        self.output += o.output;
        self.messages += o.messages;
    }

    pub fn cost(&self, p: &Price) -> f64 {
        (self.input as f64 * p.input
            + self.output as f64 * p.output
            + self.cache_write as f64 * p.cache_write
            + self.cache_write_1h as f64 * p.cache_write_1h
            + self.cache_read as f64 * p.cache_read)
            / 1_000_000.0
    }
}

// ------------------------------------------------------------------ parseo de una línea

/// El uso de una respuesta del modelo en el transcript.
#[derive(Debug, PartialEq)]
pub struct Usage {
    /// Hash de message.id + requestId: Claude repite la misma respuesta en varias líneas.
    pub key: Option<u64>,
    pub ts: i64,
    pub model: String,
    pub cwd: Option<String>,
    /// Tipo de subagente (`attributionAgent`), si lo dice la línea.
    pub agent: Option<String>,
    pub sidechain: bool,
    /// Rama git en la que corría la sesión (`gitBranch`; «HEAD» = sin rama).
    pub branch: Option<String>,
    pub tokens: Tokens,
}

#[derive(Deserialize)]
struct LineJson {
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "attributionAgent")]
    attribution_agent: Option<String>,
    #[serde(rename = "gitBranch")]
    git_branch: Option<String>,
    message: Option<MessageJson>,
}

#[derive(Deserialize)]
struct MessageJson {
    id: Option<String>,
    model: Option<String>,
    usage: Option<UsageJson>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UsageJson {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    cache_creation: Option<CacheJson>,
    speed: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CacheJson {
    ephemeral_1h_input_tokens: u64,
}

/// FNV-1a: estable entre versiones de Rust (el índice guardado depende de esto).
pub(crate) fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub fn parse_line(line: &str) -> Option<Usage> {
    if !crate::sessions::has_usage_field(line.as_bytes()) {
        return None;
    }
    let v: LineJson = serde_json::from_str(line).ok()?;
    let msg = v.message?;
    let u = msg.usage?;
    let ts = parse_ts(v.timestamp.as_deref()?)?;
    let one_hour = u.cache_creation.as_ref().map(|c| c.ephemeral_1h_input_tokens).unwrap_or(0).min(u.cache_creation_input_tokens);
    let tokens = Tokens {
        input: u.input_tokens,
        cache_write: u.cache_creation_input_tokens - one_hour,
        cache_write_1h: one_hour,
        cache_read: u.cache_read_input_tokens,
        output: u.output_tokens,
        messages: 1,
    };
    if tokens.total() == 0 {
        return None;
    }
    let (id, req) = (msg.id.unwrap_or_default(), v.request_id.unwrap_or_default());
    let key = (!id.is_empty() || !req.is_empty()).then(|| fnv(&format!("{id}:{req}")));
    let mut model = msg.model.unwrap_or_else(|| "?".into());
    if u.speed.as_deref() == Some("fast") {
        model.push_str(FAST);
    }
    Some(Usage {
        key,
        ts,
        model,
        cwd: v.cwd.filter(|c| !c.is_empty()),
        agent: v.attribution_agent.filter(|a| !a.is_empty()),
        sidechain: v.is_sidechain,
        branch: v.git_branch.filter(|b| !b.is_empty() && b != "HEAD"),
        tokens,
    })
}

/// `2026-11-09T22:15:42.298Z` (u otra zona `±hh:mm`) a segundos Unix.
pub fn parse_ts(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let mut t = days_from_civil(y, mo, d) * DAY + h * HOUR + mi * 60 + se;
    // Zona horaria explícita al final.
    let tail = &s[19..];
    let zone = tail.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if let Some(z) = zone.strip_prefix('+').map(|z| (1, z)).or_else(|| zone.strip_prefix('-').map(|z| (-1, z))) {
        let (sign, z) = z;
        let zh = z.get(0..2).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let zm = z.get(3..5).or_else(|| z.get(2..4)).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        t -= sign * (zh * HOUR + zm * 60);
    }
    Some(t)
}

/// Días desde 1970-01-01 (algoritmo de Howard Hinnant).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// (año, mes, día) de un número de días desde 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

pub fn day_label(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Segundos que hay que sumarle a la hora UTC para tener la local (con horario de verano).
#[cfg(unix)]
pub fn local_offset(ts: i64) -> i64 {
    let t = ts as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::localtime_r(&t, &mut tm) };
    if r.is_null() { 0 } else { tm.tm_gmtoff as i64 }
}

#[cfg(not(unix))]
pub fn local_offset(_ts: i64) -> i64 {
    0
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// La carpeta del proyecto: los worktrees (`repo/.claude/worktrees/x`) cuentan como su repo.
pub fn project_of(cwd: &str) -> String {
    let cwd = cwd.trim_end_matches(['/', '\\']);
    for marker in ["/.claude/worktrees/", "\\.claude\\worktrees\\", "/.worktrees/"] {
        if let Some(i) = cwd.find(marker) {
            return cwd[..i].to_string();
        }
    }
    cwd.to_string()
}

/// Lo último de una ruta, para mostrar.
pub fn short_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or(path)
}

// ------------------------------------------------------------------ índice

/// (hora Unix / 3600, proyecto, modelo, agente, carpeta de Claude): ids de `strings`.
pub type Key = (i64, u32, u32, u32, u32);

/// (proyecto, rama, modelo): ids de `strings`. Sin hora: el sidebar solo quiere el acumulado.
pub type BranchKey = (u32, u32, u32);

#[derive(Default)]
pub struct Index {
    strings: Vec<String>,
    ids: HashMap<String, u32>,
    buckets: HashMap<Key, Tokens>,
    branches: HashMap<BranchKey, Tokens>,
    /// Hasta dónde se leyó cada transcript.
    files: HashMap<PathBuf, FileState>,
    /// Response key → the last day (UTC, days since 1970) a line with it was read.
    seen: HashMap<u64, i64>,
    dirty: bool,
}

/// What the index knows about one transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileState {
    /// Bytes read (up to the last complete line).
    offset: u64,
    /// The earliest day (UTC) of a usage line read from it ([`NO_USAGE`] if none yet,
    /// [`UNKNOWN_FIRST`] if it was read before this was tracked).
    first: i64,
}

/// Lo que se sabe de un transcript por dónde está.
pub struct FileCtx {
    pub root: u32,
    /// Carpeta de `projects/` (la ruta con `-`), por si la línea no trae `cwd`.
    pub project: String,
    /// Tipo de subagente según su `.meta.json`.
    pub agent: Option<String>,
    pub subagent: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    v: u32,
    strings: Vec<String>,
    /// (path, offset, first day).
    files: Vec<(String, u64, i64)>,
    /// (day, keys last read that day): grouped, so a day costs one number per key.
    seen: Vec<(i64, Vec<u64>)>,
    rows: Vec<Row>,
    #[serde(default)]
    branches: Vec<BranchRow>,
}

/// The v2 layout: offsets and keys without days. Migrated on load, without reading anything again.
#[derive(Deserialize)]
struct SavedV2 {
    strings: Vec<String>,
    files: Vec<(String, u64)>,
    seen: Vec<u64>,
    rows: Vec<Row>,
    #[serde(default)]
    branches: Vec<BranchRow>,
}

#[derive(Deserialize)]
struct SavedVersion {
    v: u32,
}

#[derive(Serialize, Deserialize)]
struct Row(i64, u32, u32, u32, u32, u64, u64, u64, u64, u64, u64);

#[derive(Serialize, Deserialize)]
struct BranchRow(u32, u32, u32, u64, u64, u64, u64, u64, u64);

/// Lo que ve la interfaz: una copia de las cubetas.
#[derive(Default, Clone)]
pub struct Snapshot {
    pub strings: Vec<String>,
    pub rows: Vec<(Key, Tokens)>,
    pub branches: Vec<(BranchKey, Tokens)>,
}

impl Snapshot {
    pub fn str(&self, id: u32) -> &str {
        self.strings.get(id as usize).map(String::as_str).unwrap_or("")
    }
}

impl Index {
    pub fn intern(&mut self, s: &str) -> u32 {
        if let Some(&id) = self.ids.get(s) {
            return id;
        }
        let id = self.strings.len() as u32;
        self.strings.push(s.to_string());
        self.ids.insert(s.to_string(), id);
        id
    }

    pub fn add(&mut self, u: &Usage, ctx: &FileCtx) -> bool {
        if let Some(k) = u.key {
            let day = u.ts.div_euclid(DAY);
            match self.seen.entry(k) {
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    // Already counted: only remember that it is still around (a later day keeps it).
                    if *e.get() < day {
                        e.insert(day);
                        self.dirty = true;
                    }
                    return false;
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(day);
                }
            }
        }
        let project = u.cwd.as_deref().map(project_of).unwrap_or_else(|| ctx.project.clone());
        // Agente: el de la línea, el del .meta.json, o «subagente» / la sesión principal ("").
        let agent = u
            .agent
            .clone()
            .or_else(|| ctx.agent.clone())
            .unwrap_or_else(|| if u.sidechain || ctx.subagent { "subagent".into() } else { String::new() });
        let key = (u.ts.div_euclid(HOUR), self.intern(&project), self.intern(&u.model), self.intern(&agent), ctx.root);
        self.buckets.entry(key).or_default().add(&u.tokens);
        if let Some(b) = &u.branch {
            let bkey = (key.1, self.intern(b), key.2);
            self.branches.entry(bkey).or_default().add(&u.tokens);
        }
        self.dirty = true;
        true
    }

    pub fn offset(&self, path: &Path) -> u64 {
        self.files.get(path).map(|f| f.offset).unwrap_or(0)
    }

    /// Lee lo nuevo de un transcript, hasta el último salto de línea completo.
    pub fn read_file(&mut self, path: &Path, ctx: &FileCtx) {
        let Ok(mut f) = std::fs::File::open(path) else { return };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let mut offset = self.offset(path);
        if len < offset {
            // Se truncó o se reemplazó: se relee (las respuestas ya contadas no se repiten).
            offset = 0;
        }
        if len == offset || f.seek(SeekFrom::Start(offset)).is_err() {
            return;
        }
        let start_offset = offset;
        // Read again from the start (truncated or replaced): the first day only goes down, so the
        // keys of what was read before stay in `seen` and nothing is counted twice.
        let mut first = self.files.get(path).map(|f| f.first).unwrap_or(NO_USAGE);
        let mut reader = BufReader::with_capacity(64 * 1024, f.by_ref().take(len - offset));
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 || buf.last() != Some(&b'\n') {
                break; // línea a medio escribir: se relee la próxima vez
            }
            offset += n as u64;
            if !crate::sessions::has_usage_field(&buf) {
                continue;
            }
            if let Some(u) = parse_line(&String::from_utf8_lossy(&buf)) {
                first = first.min(u.ts.div_euclid(DAY));
                self.add(&u, ctx);
            }
        }
        if offset != start_offset {
            self.files.insert(path.to_path_buf(), FileState { offset, first });
            self.dirty = true;
        }
    }

    /// Drops the `seen` keys no transcript can bring back: those last read before the first day of
    /// every transcript that still exists (`files` only holds existing ones after a full pass). A
    /// transcript of unknown first day (read by a v2 index) keeps everything. Returns how many went.
    pub fn prune_seen(&mut self) -> usize {
        let Some(cutoff) = self.files.values().map(|f| f.first).min() else {
            return 0; // No transcript at all: maybe a folder that is not mounted right now.
        };
        let before = self.seen.len();
        self.seen.retain(|_, day| *day >= cutoff);
        let gone = before - self.seen.len();
        if gone > 0 {
            self.dirty = true;
        }
        gone
    }

    /// Folds the hourly rows older than `HOURLY_DAYS` into one row per local day, at the hour the
    /// day starts (so the report by day, which uses the local offset `tz`, does not change).
    pub fn compact(&mut self, now: i64, tz: &dyn Fn(i64) -> i64) -> usize {
        let limit = (now - HOURLY_DAYS * DAY).div_euclid(HOUR);
        let day_of = |hour: i64| (hour * HOUR + tz(hour * HOUR)).div_euclid(DAY);
        let start_of = |hour: i64| {
            let day = day_of(hour);
            let start = (day * DAY - tz(hour * HOUR)).div_euclid(HOUR);
            // Around a daylight-saving change the guess can land on another day: leave it hourly.
            if day_of(start) == day { start } else { hour }
        };
        let moves: Vec<(Key, Key)> = self
            .buckets
            .keys()
            .filter(|k| k.0 < limit)
            .filter_map(|&k| {
                let start = start_of(k.0);
                (start != k.0).then_some((k, (start, k.1, k.2, k.3, k.4)))
            })
            .collect();
        for (from, to) in &moves {
            if let Some(t) = self.buckets.remove(from) {
                self.buckets.entry(*to).or_default().add(&t);
            }
        }
        if !moves.is_empty() {
            self.dirty = true;
        }
        moves.len()
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            strings: self.strings.clone(),
            rows: self.buckets.iter().map(|(k, t)| (*k, *t)).collect(),
            branches: self.branches.iter().map(|(k, t)| (*k, *t)).collect(),
        }
    }

    pub fn load(path: &Path) -> Index {
        let Ok(bytes) = std::fs::read(path) else { return Index::default() };
        let saved = match serde_json::from_slice::<SavedVersion>(&bytes).map(|s| s.v) {
            Ok(INDEX_VERSION) => serde_json::from_slice::<Saved>(&bytes).ok(),
            // v2 → v3: the keys take today as their day (they are kept until every transcript that
            // exists now is gone) and the transcripts an unknown first day.
            Ok(2) => serde_json::from_slice::<SavedV2>(&bytes).ok().map(|o| {
                let today = now().div_euclid(DAY);
                Saved {
                    v: INDEX_VERSION,
                    strings: o.strings,
                    files: o.files.into_iter().map(|(p, off)| (p, off, UNKNOWN_FIRST)).collect(),
                    seen: vec![(today, o.seen)],
                    rows: o.rows,
                    branches: o.branches,
                }
            }),
            _ => None,
        };
        let Some(saved) = saved else { return Index::default() };
        let mut idx = Index {
            ids: saved.strings.iter().enumerate().map(|(i, s)| (s.clone(), i as u32)).collect(),
            strings: saved.strings,
            files: saved.files.into_iter().map(|(p, offset, first)| (PathBuf::from(p), FileState { offset, first })).collect(),
            seen: saved.seen.into_iter().flat_map(|(day, keys)| keys.into_iter().map(move |k| (k, day))).collect(),
            ..Default::default()
        };
        for Row(h, p, m, a, r, input, cache_write, cache_write_1h, cache_read, output, messages) in saved.rows {
            idx.buckets.insert((h, p, m, a, r), Tokens { input, cache_write, cache_write_1h, cache_read, output, messages });
        }
        for BranchRow(p, b, m, input, cache_write, cache_write_1h, cache_read, output, messages) in saved.branches {
            idx.branches.insert((p, b, m), Tokens { input, cache_write, cache_write_1h, cache_read, output, messages });
        }
        idx
    }

    /// Guarda el índice (a un temporal y después renombra, para no dejarlo a medias).
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        let saved = Saved {
            v: INDEX_VERSION,
            strings: self.strings.clone(),
            files: self.files.iter().map(|(p, f)| (p.to_string_lossy().into_owned(), f.offset, f.first)).collect(),
            seen: {
                let mut by_day: HashMap<i64, Vec<u64>> = HashMap::new();
                for (k, d) in &self.seen {
                    by_day.entry(*d).or_default().push(*k);
                }
                by_day.into_iter().collect()
            },
            rows: self
                .buckets
                .iter()
                .map(|(&(h, p, m, a, r), t)| {
                    Row(h, p, m, a, r, t.input, t.cache_write, t.cache_write_1h, t.cache_read, t.output, t.messages)
                })
                .collect(),
            branches: self
                .branches
                .iter()
                .map(|(&(p, b, m), t)| {
                    BranchRow(p, b, m, t.input, t.cache_write, t.cache_write_1h, t.cache_read, t.output, t.messages)
                })
                .collect(),
        };
        let bytes = serde_json::to_vec(&saved).map_err(std::io::Error::other)?;
        write_private_atomic(path, &bytes)?;
        self.dirty = false;
        Ok(())
    }
}

/// Writes `bytes` to a temporary file readable only by you (0600 on Unix) and renames it over
/// `path`, so a crash never leaves the index half written.
fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    // A leftover temporary keeps its old mode when reopened: start from a new file.
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp)?;
    f.write_all(bytes)?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// Los transcripts de una carpeta de Claude Code y su tamaño.
pub fn transcripts(root: &Path) -> Vec<(PathBuf, u64)> {
    transcripts_in(&root.join("projects"), 0)
}

/// The transcripts under `dir` (which sits `depth` levels below `projects/`) and their sizes.
fn transcripts_in(dir: &Path, depth: usize) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), depth)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let path = e.path();
            // Los subagentes de un flujo van en <sesión>/subagents/workflows/<id>/.
            if ft.is_dir() && depth < 8 {
                stack.push((path, depth + 1));
            } else if ft.is_file() && path.extension().is_some_and(|x| x == "jsonl") {
                out.push((path, e.metadata().map(|m| m.len()).unwrap_or(0)));
            }
        }
    }
    out.sort();
    out
}

/// Proyecto y agente según la ubicación del archivo (`projects/<proyecto>/…/subagents/agent-x.jsonl`).
#[cfg(test)]
fn file_ctx(root: &Path, root_id: u32, path: &Path) -> FileCtx {
    let mut cache = HashMap::new();
    file_ctx_cached(root, root_id, path, &mut cache)
}

fn file_ctx_cached(root: &Path, root_id: u32, path: &Path, meta_cache: &mut HashMap<PathBuf, Option<String>>) -> FileCtx {
    let rel = path.strip_prefix(root.join("projects")).unwrap_or(path);
    let project = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    let subagent = rel.components().any(|c| c.as_os_str() == "subagents");
    let agent = if subagent {
        meta_cache
            .entry(path.to_path_buf())
            .or_insert_with(|| {
                std::fs::read(path.with_extension("meta.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                    .and_then(|v| v["agentType"].as_str().map(str::to_string))
                    .filter(|a| !a.is_empty())
            })
            .clone()
    } else {
        None
    };
    FileCtx { root: root_id, project, agent, subagent }
}

/// Las carpetas de Claude Code que se leen: ~/.claude, la de cada perfil y las de `[metrics] dirs`.
pub fn roots(cfg: &Config) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if cfg.metrics.home {
        list.extend(dirs::home_dir().map(|h| h.join(".claude")));
        list.extend(std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from));
    }
    list.extend(cfg.profiles.iter().filter_map(|p| crate::profiles::claude_dir(Some(p))));
    list.extend(cfg.metrics.dirs.iter().map(|d| crate::profiles::expand(d)));
    let mut seen = HashSet::new();
    list.into_iter()
        .filter(|p| p.join("projects").is_dir())
        .filter(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())))
        .collect()
}

/// Nombre para mostrar de una carpeta de Claude: el perfil que la usa o la ruta corta.
pub fn root_label(cfg: &Config, root: &str) -> String {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let target = canon(Path::new(root));
    if let Some(p) = cfg.profiles.iter().find(|p| crate::profiles::claude_dir(Some(p)).is_some_and(|d| canon(&d) == target)) {
        return p.name.clone();
    }
    match dirs::home_dir().and_then(|h| Path::new(root).strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rel) => format!("~/{}", rel.to_string_lossy()),
        None => root.to_string(),
    }
}

pub fn index_path() -> PathBuf {
    crate::paths::data_dir().join("metrics-index.json")
}

// ------------------------------------------------------------------ hilo indexador

#[derive(Default)]
pub struct Shared {
    pub snapshot: Arc<Snapshot>,
    /// Cambia cada vez que hay datos nuevos.
    pub generation: u64,
    /// (leídos, por leer) mientras indexa.
    pub progress: Option<(usize, usize)>,
    pub files: usize,
    pub done_once: bool,
}

/// Which transcripts each pass looks at. A full pass (the first one, then every [`FULL_SCAN`])
/// walks every Claude folder. In between, a quick pass only lists the project folders whose
/// listing changed (a new session) and checks the sessions whose transcripts grew in the last
/// [`HOT_FOR`] (with their subagents), instead of a `stat` of every transcript every 15 s.
#[derive(Default)]
struct Scan {
    last_full: Option<Instant>,
    /// `projects/<project>` → its modification time when it was last listed.
    projects: HashMap<PathBuf, SystemTime>,
    /// `projects/<project>/<session>` (the transcript without `.jsonl`, which is also the folder of
    /// its subagents) → when one of its transcripts last grew.
    hot: HashMap<PathBuf, Instant>,
    /// The sessions found by the last full pass (anything else in a project folder is new).
    sessions: HashSet<PathBuf>,
}

impl Scan {
    fn full_due(&self) -> bool {
        self.last_full.is_none_or(|t| t.elapsed() >= FULL_SCAN)
    }

    fn finish_full(&mut self) {
        self.last_full = Some(Instant::now());
        self.hot.retain(|_, t| t.elapsed() < HOT_FOR);
    }

    /// The session a transcript belongs to: `projects/<project>/<session>`.
    fn session_of(root: &Path, path: &Path) -> Option<PathBuf> {
        let projects = root.join("projects");
        let mut parts = path.strip_prefix(&projects).ok()?.components();
        let project = parts.next()?.as_os_str();
        let session = Path::new(parts.next()?.as_os_str());
        let name = if parts.next().is_none() { session.file_stem()? } else { session.as_os_str() };
        Some(projects.join(project).join(name))
    }

    /// A transcript grew: its session is checked on the next quick passes.
    fn touch(&mut self, root: &Path, path: &Path) {
        if let Some(s) = Self::session_of(root, path) {
            self.hot.insert(s, Instant::now());
        }
    }

    /// A transcript found by a full pass.
    fn note(&mut self, root: &Path, path: &Path) {
        if let Some(s) = Self::session_of(root, path) {
            self.sessions.insert(s);
        }
    }

    /// Notes the modification time of every project folder (done on full passes, before walking).
    fn list_projects(&mut self, root: &Path) {
        let Ok(rd) = std::fs::read_dir(root.join("projects")) else { return };
        for e in rd.flatten() {
            if let Ok(m) = e.metadata()
                && m.is_dir()
                && let Ok(t) = m.modified()
            {
                self.projects.insert(e.path(), t);
            }
        }
    }

    /// The transcripts of a quick pass under `root`: those of the hot sessions, plus the new ones
    /// in project folders whose listing changed since the last look.
    fn quick(&mut self, root: &Path) -> Vec<(PathBuf, u64)> {
        let projects = root.join("projects");
        if let Ok(rd) = std::fs::read_dir(&projects) {
            for e in rd.flatten() {
                let Ok(m) = e.metadata() else { continue };
                let Some(t) = m.is_dir().then(|| m.modified().ok()).flatten() else { continue };
                let dir = e.path();
                if self.projects.get(&dir) == Some(&t) {
                    continue;
                }
                self.projects.insert(dir.clone(), t);
                let Ok(inner) = std::fs::read_dir(&dir) else { continue };
                for f in inner.flatten() {
                    // A new session (its transcript, or the folder of its first subagent).
                    if let Some(session) = Self::session_of(root, &f.path())
                        && self.sessions.insert(session.clone())
                    {
                        self.hot.insert(session, Instant::now());
                    }
                }
            }
        }
        let mut out = Vec::new();
        for session in self.hot.iter().filter(|(s, t)| s.starts_with(&projects) && t.elapsed() < HOT_FOR).map(|(s, _)| s) {
            let file = session.with_extension("jsonl");
            if let Ok(m) = std::fs::metadata(&file)
                && m.is_file()
            {
                out.push((file, m.len()));
            }
            if session.is_dir() {
                out.extend(transcripts_in(session, 2));
            }
        }
        out
    }
}

pub struct Indexer {
    pub shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    pub roots: Vec<PathBuf>,
}

impl Drop for Indexer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Indexer {
    pub fn spawn(roots: Vec<PathBuf>, index: PathBuf, wake: Waker) -> Indexer {
        let shared: Arc<Mutex<Shared>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st, list) = (shared.clone(), stop.clone(), roots.clone());
        std::thread::Builder::new()
            .name("nictalope-metrics".into())
            .spawn(move || {
                let mut idx = Index::load(&index);
                let publish = |idx: &Index, progress: Option<(usize, usize)>, files: usize, done: bool| {
                    // Built before taking the lock: the UI thread never waits for the copy.
                    let snapshot = Arc::new(idx.snapshot());
                    if let Ok(mut s) = sh.lock() {
                        s.snapshot = snapshot;
                        s.generation += 1;
                        s.progress = progress;
                        s.files = files;
                        s.done_once |= done;
                    }
                    wake();
                };
                publish(&idx, Some((0, 0)), 0, false);
                let mut first = true;
                let mut last_save = Instant::now();
                let mut meta_cache: HashMap<PathBuf, Option<String>> = HashMap::new();
                let mut scan = Scan::default();
                let mut count = 0;
                while !st.load(Ordering::Relaxed) {
                    let full = scan.full_due();
                    let mut todo = Vec::new();
                    let mut existing = HashSet::new();
                    if full {
                        scan.sessions.clear();
                    }
                    for root in &list {
                        let id = idx.intern(&root.to_string_lossy());
                        let found = if full {
                            scan.list_projects(root);
                            transcripts(root)
                        } else {
                            scan.quick(root)
                        };
                        for (path, len) in found {
                            if idx.offset(&path) != len {
                                scan.touch(root, &path);
                                todo.push((root.clone(), id, path.clone()));
                            }
                            if full {
                                scan.note(root, &path);
                                existing.insert(path);
                            }
                        }
                    }
                    if full {
                        count = existing.len();
                        // Only the folders being read: a profile that is gone or a volume that is
                        // not mounted keeps its transcripts (and so their keys in `seen`).
                        let before_files = idx.files.len();
                        idx.files.retain(|p, _| existing.contains(p) || !list.iter().any(|r| p.starts_with(r)));
                        if idx.files.len() != before_files {
                            idx.dirty = true;
                        }
                        meta_cache.retain(|p, _| existing.contains(p));
                        scan.finish_full();
                    }
                    let n = todo.len();
                    let mut last = Instant::now();
                    let mut stopped = false;
                    for (i, (root, id, path)) in todo.into_iter().enumerate() {
                        if st.load(Ordering::Relaxed) {
                            stopped = true;
                            break;
                        }
                        let ctx = file_ctx_cached(&root, id, &path, &mut meta_cache);
                        idx.read_file(&path, &ctx);
                        if last.elapsed() > Duration::from_millis(400) {
                            last = Instant::now();
                            publish(&idx, Some((i + 1, n)), count, false);
                        }
                    }
                    if full && !stopped {
                        // Everything that exists has been read: safe to forget what cannot come back.
                        idx.prune_seen();
                        idx.compact(now(), &local_offset);
                    }
                    if idx.dirty && (first || last_save.elapsed() >= SAVE_EVERY) {
                        let _ = idx.save(&index);
                        last_save = Instant::now();
                    }
                    if n > 0 || first {
                        publish(&idx, None, count, true);
                    }
                    first = false;
                    // Every 15 s a quick pass (active sessions); a full walk every `FULL_SCAN`.
                    for _ in 0..30 {
                        if st.load(Ordering::Relaxed) {
                            if idx.dirty {
                                let _ = idx.save(&index);
                            }
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
                if idx.dirty {
                    let _ = idx.save(&index);
                }
            })
            .ok();
        Indexer { shared, stop, roots }
    }
}

/// El indexador compartido: el panel de métricas y el sidebar (costo por rama) usan el mismo hilo,
/// así no hay dos leyendo los mismos transcripts ni escribiendo el mismo índice. Vive mientras
/// alguien lo tenga; si cambiaron las carpetas que se leen, arranca uno nuevo.
pub fn shared_indexer(cfg: &Config, wake: &Waker) -> Arc<Indexer> {
    static CURRENT: Mutex<Weak<Indexer>> = Mutex::new(Weak::new());
    let roots = roots(cfg);
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = cur.upgrade().filter(|i| i.roots == roots) {
        return i;
    }
    let i = Arc::new(Indexer::spawn(roots, index_path(), wake.clone()));
    *cur = Arc::downgrade(&i);
    i
}

// ------------------------------------------------------------------ costo por rama

/// Una ruta para comparar: `/` como separador, sin el prefijo `\\?\` de `canonicalize` en Windows
/// ni la barra final (y en Windows sin mayúsculas: `C:` y `c:` son la misma unidad). Así la ruta
/// que escribe git (`C:/x/.git`) y el `cwd` del transcript (`C:\x`) coinciden.
fn norm(path: &str) -> String {
    let p = path.replace('\\', "/");
    let p = p.strip_prefix("//?/").unwrap_or(&p);
    let p = p.trim_end_matches('/');
    if cfg!(windows) { p.to_lowercase() } else { p.to_string() }
}

/// `path` es `prefix` o está adentro (los dos ya pasados por [`norm`]).
fn under(path: &str, prefix: &str) -> bool {
    !prefix.is_empty() && path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Lo gastado en un conjunto de ramas y carpetas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spend {
    pub tokens: Tokens,
    pub cost: f64,
    /// Ramas que tuvieron sesiones (ordenadas).
    pub branches: Vec<String>,
    /// Carpetas (proyectos del índice) que tuvieron sesiones.
    pub folders: usize,
}

/// Tokens y costo de las sesiones de Claude en las ramas `branches` dentro de las carpetas
/// `repos`: una sesión entra si su rama es una de esas y su proyecto está en alguna carpeta (los
/// worktrees de `.claude/worktrees` ya vienen plegados al repo). Cada modelo se cobra con su precio.
pub fn spend(snap: &Snapshot, repos: &[String], branches: &[String], custom: &HashMap<String, PriceConfig>) -> Spend {
    let repos: Vec<String> = repos.iter().map(|r| norm(&project_of(r))).filter(|r| !r.is_empty()).collect();
    let mut prices: HashMap<u32, Option<Price>> = HashMap::new();
    let mut out = Spend::default();
    let (mut names, mut folders) = (HashSet::new(), HashSet::new());
    for &((project, b, model), t) in &snap.branches {
        let branch = snap.str(b);
        if !branches.iter().any(|x| x == branch) {
            continue;
        }
        let path = norm(snap.str(project));
        if !repos.iter().any(|r| under(&path, r)) {
            continue;
        }
        out.tokens.add(&t);
        names.insert(branch);
        folders.insert(project);
        if let Some(p) = *prices.entry(model).or_insert_with(|| price_for(snap.str(model), custom)) {
            out.cost += t.cost(&p);
        }
    }
    out.branches = names.into_iter().map(str::to_string).collect();
    out.branches.sort();
    out.folders = folders.len();
    out
}

/// Tokens y costo de las sesiones de Claude en la rama `branch` de un repo. `repos` son las
/// carpetas que cuentan como ese repo (la del worktree y la del repo principal).
pub fn branch_cost(snap: &Snapshot, repos: &[String], branch: &str, custom: &HashMap<String, PriceConfig>) -> (Tokens, f64) {
    let s = spend(snap, repos, &[branch.to_string()], custom);
    (s.tokens, s.cost)
}

// ------------------------------------------------------------------ informe

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dim {
    Day,
    Project,
    Model,
    Agent,
    Profile,
}

impl Dim {
    pub const ALL: [Dim; 5] = [Dim::Day, Dim::Project, Dim::Model, Dim::Agent, Dim::Profile];
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    /// Día (`AAAA-MM-DD`), ruta del proyecto, modelo, agente o carpeta de Claude.
    pub key: String,
    pub tokens: Tokens,
    pub cost: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub tokens: Tokens,
    pub cost: f64,
    /// Cuándo termina la ventana de 5 h (segundos Unix), si hay una activa.
    pub ends: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub lines: Vec<Line>,
    /// Uso por día del rango, sin huecos: (día desde 1970, tokens, costo).
    pub days: Vec<(i64, Tokens, f64)>,
    pub total: Tokens,
    pub cost: f64,
    /// Ventana de 5 h activa (sumando las cuentas) y últimos 7 días.
    pub block: Window,
    pub week: Window,
    /// Lo mismo por carpeta de Claude (cada una es una cuenta con sus propios límites).
    pub per_root: Vec<(String, Window, Window)>,
    /// Modelos sin precio conocido.
    pub unpriced: Vec<String>,
}

/// Arma el informe: `days` = los últimos N días locales (`None` = todo), `now` en segundos Unix,
/// `tz` = el desfase local de cada instante.
pub fn report(
    snap: &Snapshot,
    dim: Dim,
    days: Option<u32>,
    now: i64,
    custom: &HashMap<String, PriceConfig>,
    tz: &dyn Fn(i64) -> i64,
) -> Report {
    let mut prices: HashMap<u32, Option<Price>> = HashMap::new();
    let day_of = |hour: i64| (hour * HOUR + tz(hour * HOUR)).div_euclid(DAY);
    let today = (now + tz(now)).div_euclid(DAY);
    let first_day = days.map(|d| today - d.max(1) as i64 + 1);
    let now_hour = now.div_euclid(HOUR);

    let mut r = Report::default();
    let mut lines: HashMap<String, Line> = HashMap::new();
    let mut per_day: HashMap<i64, (Tokens, f64)> = HashMap::new();
    let mut unpriced = HashSet::new();
    // Por carpeta: horas con uso (para la ventana de 5 h) y la semana.
    let mut hours: HashMap<u32, HashMap<i64, (Tokens, f64)>> = HashMap::new();

    for &((hour, project, model, agent, root), t) in &snap.rows {
        let price = *prices.entry(model).or_insert_with(|| price_for(snap.str(model), custom));
        let cost = match price {
            Some(p) => t.cost(&p),
            None => {
                unpriced.insert(snap.str(model).to_string());
                0.0
            }
        };
        let h = hours.entry(root).or_default().entry(hour).or_default();
        h.0.add(&t);
        h.1 += cost;

        let day = day_of(hour);
        if first_day.is_some_and(|f| day < f) {
            continue;
        }
        r.total.add(&t);
        r.cost += cost;
        let d = per_day.entry(day).or_default();
        d.0.add(&t);
        d.1 += cost;
        let key = match dim {
            Dim::Day => day_label(day),
            Dim::Project => snap.str(project).to_string(),
            Dim::Model => snap.str(model).to_string(),
            Dim::Agent => snap.str(agent).to_string(),
            Dim::Profile => snap.str(root).to_string(),
        };
        let line = lines.entry(key.clone()).or_insert_with(|| Line { key, ..Default::default() });
        line.tokens.add(&t);
        line.cost += cost;
    }

    // Ventanas por cuenta: la de 5 h empieza en la hora de la primera respuesta después de que
    // terminó la anterior (como los límites de Claude); los 7 días son las últimas 168 horas.
    let mut roots: Vec<u32> = hours.keys().copied().collect();
    roots.sort();
    for root in roots {
        let hs = &hours[&root];
        let mut sorted: Vec<i64> = hs.keys().copied().collect();
        sorted.sort();
        let mut start: Option<i64> = None;
        for &h in &sorted {
            if h > now_hour {
                break;
            }
            if start.is_none_or(|s| h >= s + 5) {
                start = Some(h);
            }
        }
        let mut block = Window::default();
        if let Some(s) = start.filter(|s| now_hour < s + 5) {
            block.ends = Some((s + 5) * HOUR);
            for h in s..s + 5 {
                if let Some((t, c)) = hs.get(&h) {
                    block.tokens.add(t);
                    block.cost += c;
                }
            }
        }
        let mut week = Window::default();
        for (h, (t, c)) in hs {
            if *h > now_hour - 168 && *h <= now_hour {
                week.tokens.add(t);
                week.cost += c;
            }
        }
        r.block.tokens.add(&block.tokens);
        r.block.cost += block.cost;
        r.block.ends = match (r.block.ends, block.ends) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        r.week.tokens.add(&week.tokens);
        r.week.cost += week.cost;
        r.per_root.push((snap.str(root).to_string(), block, week));
    }

    // Serie diaria sin huecos.
    let from = first_day.or_else(|| per_day.keys().min().copied());
    if let Some(from) = from {
        for d in from..=today.max(from) {
            let (t, c) = per_day.get(&d).copied().unwrap_or_default();
            r.days.push((d, t, c));
        }
    }

    r.lines = lines.into_values().collect();
    match dim {
        Dim::Day => r.lines.sort_by(|a, b| b.key.cmp(&a.key)),
        _ => r
            .lines
            .sort_by(|a, b| b.cost.total_cmp(&a.cost).then(b.tokens.total().cmp(&a.tokens.total())).then(a.key.cmp(&b.key))),
    }
    r.unpriced = unpriced.into_iter().collect();
    r.unpriced.sort();
    r
}

/// Tokens y costo de hoy (el día local de `now`), sumando todas las carpetas y modelos: lo que
/// muestra la mascota al pasarle el cursor.
pub fn today(snap: &Snapshot, now: i64, custom: &HashMap<String, PriceConfig>, tz: &dyn Fn(i64) -> i64) -> (Tokens, f64) {
    let today = (now + tz(now)).div_euclid(DAY);
    let mut prices: HashMap<u32, Option<Price>> = HashMap::new();
    let (mut tokens, mut cost) = (Tokens::default(), 0.0);
    for &((hour, _, model, _, _), t) in &snap.rows {
        if (hour * HOUR + tz(hour * HOUR)).div_euclid(DAY) != today {
            continue;
        }
        tokens.add(&t);
        if let Some(p) = *prices.entry(model).or_insert_with(|| price_for(snap.str(model), custom)) {
            cost += t.cost(&p);
        }
    }
    (tokens, cost)
}

/// The weekly summary: the last 7 local days (today included), against the 7 before.
#[derive(Clone, Debug, Default)]
pub struct WeekSummary {
    /// The 7 days, oldest first: (day since 1970, tokens, cost).
    pub days: Vec<(i64, Tokens, f64)>,
    pub tokens: Tokens,
    pub cost: f64,
    /// The 7 days before, to compare.
    pub prev_tokens: u64,
    pub prev_cost: f64,
    /// Hours with at least one response.
    pub hours: u32,
    /// Projects with the most cost (then tokens): (name, tokens, cost), at most 3.
    pub projects: Vec<(String, u64, f64)>,
    /// The model with the most cost.
    pub model: Option<String>,
}

impl WeekSummary {
    /// Days with some use.
    pub fn active_days(&self) -> usize {
        self.days.iter().filter(|(_, t, _)| t.total() > 0).count()
    }
}

/// Weekday of a day since 1970: 0 = Monday (1970-01-01 was a Thursday).
pub fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

/// Arma el resumen de la semana con todas las carpetas, proyectos y modelos.
pub fn week_summary(snap: &Snapshot, now: i64, custom: &HashMap<String, PriceConfig>, tz: &dyn Fn(i64) -> i64) -> WeekSummary {
    let today = (now + tz(now)).div_euclid(DAY);
    let (first, prev_first) = (today - 6, today - 13);
    let mut prices: HashMap<u32, Option<Price>> = HashMap::new();
    let mut days: HashMap<i64, (Tokens, f64)> = HashMap::new();
    let mut projects: HashMap<u32, (Tokens, f64)> = HashMap::new();
    let mut models: HashMap<u32, f64> = HashMap::new();
    let mut hours = HashSet::new();
    let mut w = WeekSummary::default();
    for &((hour, project, model, _, _), t) in &snap.rows {
        let day = (hour * HOUR + tz(hour * HOUR)).div_euclid(DAY);
        if day < prev_first || day > today {
            continue;
        }
        let cost = prices.entry(model).or_insert_with(|| price_for(snap.str(model), custom)).map_or(0.0, |p| t.cost(&p));
        if day < first {
            w.prev_tokens += t.total();
            w.prev_cost += cost;
            continue;
        }
        w.tokens.add(&t);
        w.cost += cost;
        let d = days.entry(day).or_default();
        d.0.add(&t);
        d.1 += cost;
        let p = projects.entry(project).or_default();
        p.0.add(&t);
        p.1 += cost;
        *models.entry(model).or_default() += cost;
        if t.total() > 0 {
            hours.insert(hour);
        }
    }
    w.days =
        (first..=today).map(|d| (d, days.get(&d).map(|x| x.0).unwrap_or_default(), days.get(&d).map_or(0.0, |x| x.1))).collect();
    w.hours = hours.len() as u32;
    let mut ps: Vec<(String, u64, f64)> = projects
        .into_iter()
        .filter(|(_, (t, _))| t.total() > 0)
        .map(|(id, (t, c))| (short_name(snap.str(id)).to_string(), t.total(), c))
        .collect();
    ps.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0)));
    ps.truncate(3);
    w.projects = ps;
    w.model = models
        .into_iter()
        .filter(|(id, _)| !snap.str(*id).is_empty())
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(id, _)| snap.str(id).to_string());
    w
}

// ------------------------------------------------------------------ estado de la vista

pub struct Panel {
    pub indexer: Arc<Indexer>,
    pub dim: Dim,
    /// Rango: últimos N días (`None` = todo).
    pub days: Option<u32>,
    /// Barras por costo (si no, por tokens).
    pub by_cost: bool,
    cache: Option<(CacheKey, Arc<Report>)>,
}

/// (generación de los datos, dimensión, rango, minuto) con que se armó el informe guardado.
type CacheKey = (u64, Dim, Option<u32>, i64);

impl Panel {
    pub fn new(cfg: &Config, wake: Waker) -> Panel {
        Panel { indexer: shared_indexer(cfg, &wake), dim: Dim::Day, days: Some(30), by_cost: true, cache: None }
    }

    /// El informe para lo elegido (se recalcula con datos nuevos o cada minuto).
    pub fn report(&mut self, custom: &HashMap<String, PriceConfig>) -> Arc<Report> {
        let (generation, snap) = {
            let s = self.indexer.shared.lock().unwrap_or_else(|e| e.into_inner());
            (s.generation, s.snapshot.clone())
        };
        let now = now();
        let minute = now / 60;
        let key = (generation, self.dim, self.days, minute);
        if let Some((k, rep)) = &self.cache
            && *k == key
        {
            return rep.clone();
        }
        let rep = Arc::new(report(&snap, self.dim, self.days, now, custom, &local_offset));
        self.cache = Some((key, rep.clone()));
        rep
    }

    /// Fuerza recalcular (p. ej. si cambió la tabla de precios).
    pub fn invalidate(&mut self) {
        self.cache = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(id: &str, req: &str, ts: &str, model: &str, extra: &str) -> String {
        format!(
            r#"{{"type":"assistant","requestId":"{req}","timestamp":"{ts}","cwd":"/w/app","message":{{"id":"{id}","model":"{model}","content":[{{"type":"text","text":"hola \"usage\""}}],"usage":{{"input_tokens":10,"output_tokens":20,"cache_creation_input_tokens":100,"cache_read_input_tokens":1000,"cache_creation":{{"ephemeral_1h_input_tokens":40,"ephemeral_5m_input_tokens":60}}}}}}{extra}}}"#
        )
    }

    #[test]
    fn parses_usage_lines() {
        let u = parse_line(&line("m1", "r1", "2026-11-09T22:15:42.298Z", "claude-opus-5-5", "")).unwrap();
        assert_eq!(
            u.tokens,
            Tokens { input: 10, cache_write: 60, cache_write_1h: 40, cache_read: 1000, output: 20, messages: 1 }
        );
        assert_eq!(u.model, "claude-opus-5-5");
        assert_eq!(u.cwd.as_deref(), Some("/w/app"));
        assert_eq!(u.ts, 1_794_262_542);
        assert!(u.key.is_some());
        let sub =
            parse_line(&line("m2", "r2", "2026-11-09T22:15:42Z", "x", r#","isSidechain":true,"attributionAgent":"Explore""#))
                .unwrap();
        assert!(sub.sidechain);
        assert_eq!(sub.agent.as_deref(), Some("Explore"));
        // Sin uso, sin hora o sin JSON válido: nada.
        assert!(parse_line(r#"{"type":"user","message":{"content":"x"}}"#).is_none());
        assert!(
            parse_line(r#"{"message":{"usage":{"input_tokens":0,"output_tokens":0}},"timestamp":"2026-01-01T00:00:00Z"}"#)
                .is_none()
        );
        assert!(parse_line(r#"{"message":{"usage":{"input_tokens":3}}}"#).is_none());
        assert!(parse_line(r#"{"usage" "#).is_none());
    }

    #[test]
    fn timestamps_and_days() {
        assert_eq!(parse_ts("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_ts("2026-11-29T10:00:00.000Z"), Some(parse_ts("2026-11-29T05:00:00-05:00").unwrap()));
        assert_eq!(parse_ts("nope"), None);
        let day = days_from_civil(2024, 2, 29);
        assert_eq!(civil_from_days(day), (2024, 2, 29));
        assert_eq!(day_label(0), "1970-01-01");
    }

    #[test]
    fn prices_match_the_longest_prefix_and_custom_wins() {
        let none = HashMap::new();
        assert_eq!(price_for("claude-opus-5-5", &none).unwrap().input, 4.0);
        assert_eq!(price_for("claude-opus-5", &none).unwrap().input, 5.0);
        assert_eq!(price_for("claude-opus-4-20250514", &none).unwrap().input, 15.0);
        assert_eq!(price_for("claude-opus-4-5-20251101", &none).unwrap().input, 5.0);
        assert_eq!(price_for("us.anthropic.claude-sonnet-4-5@20250929", &none).unwrap().output, 15.0);
        assert_eq!(price_for("claude-opus-5-5 (fast)", &none).unwrap().output, 40.0);
        assert!(price_for("<synthetic>", &none).is_none());
        assert!(price_for("claude-opus-40", &none).is_none());
        let p = price_for("claude-opus-5-5", &none).unwrap();
        assert!((p.cache_write - 5.0).abs() < 1e-9 && (p.cache_write_1h - 8.0).abs() < 1e-9 && (p.cache_read - 0.2).abs() < 1e-9);
        let mut custom = HashMap::new();
        custom.insert("claude-opus".to_string(), PriceConfig { input: 1.0, output: 2.0, ..Default::default() });
        let c = price_for("claude-opus-5-5", &custom).unwrap();
        assert_eq!((c.input, c.output, c.cache_read), (1.0, 2.0, 0.1));
        let t = Tokens { input: 1_000_000, output: 1_000_000, cache_read: 1_000_000, ..Default::default() };
        assert!((t.cost(&p) - 24.2).abs() < 1e-9);
    }

    #[test]
    fn project_names_fold_worktrees() {
        assert_eq!(project_of("/w/repo/.claude/worktrees/agent-1"), "/w/repo");
        assert_eq!(project_of("/w/repo/"), "/w/repo");
        assert_eq!(short_name("/w/repo"), "repo");
    }

    #[test]
    fn sums_cost_per_repo_and_branch() {
        let mut idx = Index::default();
        let root = idx.intern("/c");
        let ctx = FileCtx { root, project: "-w-app".into(), agent: None, subagent: false };
        let with = |id: &str, cwd: &str, branch: &str| {
            let l = line(id, id, "2026-11-28T10:00:00Z", "claude-opus-5-5", &format!(r#","gitBranch":"{branch}""#));
            parse_line(&l.replace("\"cwd\":\"/w/app\"", &format!("\"cwd\":\"{cwd}\""))).unwrap()
        };
        assert_eq!(with("a", "/w/app", "feat/x").branch.as_deref(), Some("feat/x"));
        assert_eq!(with("h", "/w/app", "HEAD").branch, None, "sin rama no cuenta");
        idx.add(&with("1", "/w/app", "feat/x"), &ctx);
        idx.add(&with("2", "/w/app/src", "feat/x"), &ctx);
        idx.add(&with("3", "/w/app/.claude/worktrees/agent-1", "feat/x"), &ctx);
        idx.add(&with("4", "/w/app", "main"), &ctx);
        idx.add(&with("5", "/w/app-otra", "feat/x"), &ctx);
        idx.add(&with("6", "/w/wt-fuera", "feat/x"), &ctx);
        let snap = idx.snapshot();
        let none = HashMap::new();
        let (t, cost) = branch_cost(&snap, &["/w/app".into()], "feat/x", &none);
        assert_eq!(t.messages, 3, "el repo, una subcarpeta y su worktree; no /w/app-otra");
        let one = price_for("claude-opus-5-5", &none).unwrap();
        let per = Tokens { input: 10, cache_write: 60, cache_write_1h: 40, cache_read: 1000, output: 20, messages: 1 }.cost(&one);
        assert!((cost - 3.0 * per).abs() < 1e-12);
        // Un worktree fuera del repo cuenta si se pasa su carpeta.
        let (t, _) = branch_cost(&snap, &["/w/app/".into(), "/w/wt-fuera".into()], "feat/x", &none);
        assert_eq!(t.messages, 4);
        assert_eq!(branch_cost(&snap, &["/w/app".into()], "main", &none).0.messages, 1);
        assert_eq!(branch_cost(&snap, &["/w/app".into()], "nada", &none).0.messages, 0);
        assert_eq!(branch_cost(&snap, &[String::new()], "feat/x", &none).0.messages, 0);
        // Se guarda y se carga con las ramas.
        let dir = std::env::temp_dir().join(format!("nictalope-branch-{}", std::process::id()));
        let path = dir.join("index.json");
        idx.save(&path).unwrap();
        let back = Index::load(&path).snapshot();
        assert_eq!(branch_cost(&back, &["/w/app".into()], "feat/x", &none).0.messages, 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Lo que suma el costo del PR: varias ramas, varias carpetas del mismo repo y cada modelo con
    /// su precio.
    #[test]
    fn spends_across_branches_folders_and_models() {
        let mut idx = Index::default();
        let root = idx.intern("/c");
        let ctx = FileCtx { root, project: "-w-app".into(), agent: None, subagent: false };
        let mut add = |id: &str, cwd: &str, branch: &str, model: &str| {
            let l = line(id, id, "2026-11-28T10:00:00Z", model, &format!(r#","gitBranch":"{branch}""#));
            idx.add(&parse_line(&l.replace("\"cwd\":\"/w/app\"", &format!("\"cwd\":\"{cwd}\""))).unwrap(), &ctx);
        };
        add("1", "/w/app", "feat/x", "claude-opus-5-5");
        add("2", "/w/app-wt", "feat/x", "claude-sonnet-4-5");
        add("3", "/w/app-intentos/x-1", "intento/x-1", "claude-opus-5-5");
        add("4", "/w/app", "main", "claude-opus-5-5");
        add("5", "/w/otro", "feat/x", "claude-opus-5-5");
        let snap = idx.snapshot();
        let none = HashMap::new();
        let folders: Vec<String> = ["/w/app", "/w/app-wt/", "/w/app-intentos"].map(String::from).to_vec();
        let per = |model: &str| {
            Tokens { input: 10, cache_write: 60, cache_write_1h: 40, cache_read: 1000, output: 20, messages: 1 }
                .cost(&price_for(model, &none).unwrap())
        };
        // Dos carpetas del mismo repo en la misma rama: se suman, cada una con el precio de su modelo.
        let s = spend(&snap, &folders, &["feat/x".into()], &none);
        assert_eq!((s.tokens.messages, s.folders, s.branches.clone()), (2, 2, vec!["feat/x".to_string()]));
        assert!((s.cost - per("claude-opus-5-5") - per("claude-sonnet-4-5")).abs() < 1e-12);
        assert!(per("claude-opus-5-5") != per("claude-sonnet-4-5"), "los modelos tienen precios distintos");
        // Una rama fusionada en la del PR suma; la base (main) y otro repo no.
        let s = spend(&snap, &folders, &["feat/x".into(), "intento/x-1".into()], &none);
        assert_eq!((s.tokens.messages, s.folders), (3, 3));
        assert_eq!(s.branches, vec!["feat/x".to_string(), "intento/x-1".to_string()]);
        assert_eq!(spend(&snap, &folders, &["otra".into()], &none), Spend::default());
        // Rutas al estilo Windows o canonicalizadas en Windows: se comparan igual.
        assert_eq!(norm("C:\\w\\app\\"), norm("//?/C:/w/app"));
        assert!(under(&norm("/w/app/src"), &norm("/w/app/")) && !under(&norm("/w/app-wt"), &norm("/w/app")));
    }

    /// Un ~/.claude sintético: dos sesiones (una repite una respuesta de la otra, como al retomar),
    /// un subagente con su .meta.json y una línea a medio escribir.
    #[test]
    fn indexes_incrementally_and_dedupes() {
        let dir = std::env::temp_dir().join(format!("nictalope-metrics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let proj = dir.join("projects/-w-app");
        std::fs::create_dir_all(proj.join("s1/subagents")).unwrap();
        let a = line("m1", "r1", "2026-11-28T10:10:00Z", "claude-opus-5-5", "");
        let b = line("m2", "r2", "2026-11-28T12:00:00Z", "claude-sonnet-5-5", "");
        std::fs::write(proj.join("s1.jsonl"), format!("{a}\n{a}\n{b}\n{{\"usage\": a medio")).unwrap();
        std::fs::write(proj.join("s2.jsonl"), format!("{a}\n")).unwrap();
        let sub = line("m3", "r3", "2026-11-29T08:00:00Z", "claude-haiku-5-5", r#","isSidechain":true"#);
        std::fs::write(proj.join("s1/subagents/agent-x.jsonl"), format!("{sub}\n")).unwrap();
        std::fs::write(proj.join("s1/subagents/agent-x.meta.json"), r#"{"agentType":"Explore"}"#).unwrap();
        // Subagente de un flujo, más adentro y sin .meta.json (y viejo: fuera de los 7 días).
        std::fs::create_dir_all(proj.join("s1/subagents/workflows/wf_1")).unwrap();
        let old = line("m5", "r5", "2026-10-01T08:00:00Z", "claude-opus-5-5", "");
        std::fs::write(proj.join("s1/subagents/workflows/wf_1/agent-y.jsonl"), format!("{old}\n")).unwrap();

        let mut idx = Index::default();
        let root = idx.intern(&dir.to_string_lossy());
        let files = transcripts(&dir);
        assert_eq!(files.len(), 4);
        for (f, _) in &files {
            idx.read_file(f, &file_ctx(&dir, root, f));
        }
        let snap = idx.snapshot();
        let total: u64 = snap.rows.iter().map(|(_, t)| t.messages).sum();
        assert_eq!(total, 4, "m1 se cuenta una sola vez");

        // La línea a medio escribir se completa: se lee solo lo nuevo.
        let s1 = proj.join("s1.jsonl");
        let before = idx.offset(&s1);
        let c = line("m4", "r4", "2026-11-29T09:30:00Z", "claude-opus-5-5", "");
        let mut text = std::fs::read_to_string(&s1).unwrap();
        text.truncate(text.rfind('\n').unwrap() + 1);
        std::fs::write(&s1, format!("{text}{c}\n")).unwrap();
        idx.read_file(&s1, &file_ctx(&dir, root, &s1));
        assert!(idx.offset(&s1) > before);

        // Se guarda, se carga y da lo mismo.
        let path = dir.join("index.json");
        idx.save(&path).unwrap();
        let back = Index::load(&path);
        assert_eq!(back.offset(&s1), idx.offset(&s1));
        assert_eq!(back.seen.len(), 5);

        let now = parse_ts("2026-11-29T11:00:00Z").unwrap();
        let rep = report(&back.snapshot(), Dim::Agent, Some(7), now, &HashMap::new(), &|_| 0);
        assert_eq!(rep.total.messages, 4);
        let explore = rep.lines.iter().find(|l| l.key == "Explore").expect("agente del .meta.json");
        assert_eq!(explore.tokens.messages, 1);
        assert!(rep.lines.iter().any(|l| l.key.is_empty()), "la sesión principal");
        assert_eq!(rep.days.len(), 7);
        assert_eq!(rep.days.last().unwrap().1.messages, 2);
        // Ventana de 5 h: empieza a las 08:00 (primera respuesta después de la de ayer) y va hasta las 13:00.
        assert_eq!(rep.block.ends, Some(parse_ts("2026-11-29T13:00:00Z").unwrap()));
        assert_eq!(rep.block.tokens.messages, 2);
        assert_eq!(rep.week.tokens.messages, 4);
        assert!(rep.cost > 0.0 && rep.unpriced.is_empty());
        let by_project = report(&back.snapshot(), Dim::Project, None, now, &HashMap::new(), &|_| 0);
        assert_eq!(by_project.lines.len(), 1);
        assert_eq!(by_project.lines[0].key, "/w/app");
        assert_eq!(by_project.total.messages, 5);
        let all_agents = report(&back.snapshot(), Dim::Agent, None, now, &HashMap::new(), &|_| 0);
        assert!(all_agents.lines.iter().any(|l| l.key == "subagent" && l.tokens.messages == 1));
        // El día local depende de la zona: con -12 h, las 08:00 UTC del 29 son el 28.
        let west = report(&back.snapshot(), Dim::Day, Some(2), now, &HashMap::new(), &|_| -12 * HOUR);
        assert_eq!(west.lines[0].key, "2026-11-28");
        std::fs::remove_dir_all(&dir).ok();
    }

    fn messages(idx: &Index) -> u64 {
        idx.snapshot().rows.iter().map(|(_, t)| t.messages).sum()
    }

    /// Reads every transcript of `dir` like a full pass and keeps only the files that exist.
    fn full_pass(idx: &mut Index, dir: &Path, root: u32) {
        let found = transcripts(dir);
        let existing: HashSet<PathBuf> = found.iter().map(|(p, _)| p.clone()).collect();
        idx.files.retain(|p, _| existing.contains(p));
        for (f, _) in &found {
            idx.read_file(f, &file_ctx(dir, root, f));
        }
    }

    #[test]
    fn seen_forgets_what_no_transcript_can_bring_back_without_counting_twice() {
        let dir = std::env::temp_dir().join(format!("nictalope-metrics-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let proj = dir.join("projects/-w-app");
        std::fs::create_dir_all(&proj).unwrap();
        let old = line("m1", "r1", "2026-09-01T10:00:00Z", "claude-opus-5-5", "");
        let mid = line("m2", "r2", "2026-10-01T10:00:00Z", "claude-opus-5-5", "");
        let new = line("m3", "r3", "2026-11-28T10:00:00Z", "claude-opus-5-5", "");
        // `resumed` repeats an old response (as when a session is resumed into a new transcript).
        std::fs::write(proj.join("old.jsonl"), format!("{old}\n")).unwrap();
        std::fs::write(proj.join("mid.jsonl"), format!("{mid}\n")).unwrap();
        std::fs::write(proj.join("resumed.jsonl"), format!("{mid}\n{new}\n")).unwrap();
        let mut idx = Index::default();
        let root = idx.intern(&dir.to_string_lossy());
        full_pass(&mut idx, &dir, root);
        assert_eq!(messages(&idx), 3, "m2 counts once");
        assert_eq!(idx.prune_seen(), 0, "every transcript still exists");
        // Claude deletes the old transcripts: m1 can no longer come back, m2 can (it is in `resumed`).
        std::fs::remove_file(proj.join("old.jsonl")).unwrap();
        std::fs::remove_file(proj.join("mid.jsonl")).unwrap();
        full_pass(&mut idx, &dir, root);
        assert_eq!(idx.prune_seen(), 1);
        assert_eq!(idx.seen.len(), 2);
        // `resumed` is rewritten and read again from the start: nothing is counted twice.
        let resumed = proj.join("resumed.jsonl");
        std::fs::write(&resumed, format!("{mid}\n")).unwrap();
        full_pass(&mut idx, &dir, root);
        std::fs::write(&resumed, format!("{mid}\n{new}\n")).unwrap();
        full_pass(&mut idx, &dir, root);
        assert_eq!(messages(&idx), 3, "the history stays and nothing is counted twice");
        assert_eq!(idx.prune_seen(), 0);
        // The day of a key moves forward when it is read again later, so it outlives older files.
        let mut i2 = Index::default();
        let r2 = i2.intern("/c");
        let ctx = FileCtx { root: r2, project: "-w".into(), agent: None, subagent: false };
        i2.add(&parse_line(&old).unwrap(), &ctx);
        let again = line("m1", "r1", "2026-11-28T10:00:00Z", "claude-opus-5-5", "");
        assert!(!i2.add(&parse_line(&again).unwrap(), &ctx));
        assert_eq!(i2.seen.values().copied().collect::<Vec<_>>(), vec![parse_ts("2026-11-28T00:00:00Z").unwrap() / DAY]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_v2_index_is_migrated_and_keeps_its_keys() {
        let dir = std::env::temp_dir().join(format!("nictalope-metrics-v2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("metrics-index.json");
        let v2 = r#"{"v":2,"strings":["/c","/w","m",""],"files":[["/c/projects/x/a.jsonl",120]],"seen":[7,8],"rows":[[490000,1,2,3,0,1,0,0,0,2,1]],"branches":[]}"#;
        std::fs::write(&path, v2).unwrap();
        let mut idx = Index::load(&path);
        assert_eq!(idx.offset(Path::new("/c/projects/x/a.jsonl")), 120);
        assert_eq!(idx.seen.len(), 2);
        assert_eq!(messages(&idx), 1);
        // A transcript of unknown first day keeps every key.
        assert_eq!(idx.prune_seen(), 0);
        idx.save(&path).unwrap();
        let back = Index::load(&path);
        assert_eq!((back.seen.len(), back.offset(Path::new("/c/projects/x/a.jsonl"))), (2, 120));
        assert_eq!(back.files.values().next().unwrap().first, UNKNOWN_FIRST);
        // Anything else is not trusted: it starts over.
        std::fs::write(&path, r#"{"v":1}"#).unwrap();
        assert!(Index::load(&path).files.is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            idx.dirty = true;
            idx.save(&path).unwrap();
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn today_sums_only_the_local_day_across_models() {
        let mut snap =
            Snapshot { strings: vec!["".into(), "claude-opus-5-5".into(), "modelo-sin-precio".into()], ..Snapshot::default() };
        let (opus, odd) = (1, 2);
        let t = |n: u64| Tokens { input: n, messages: 1, ..Tokens::default() };
        let now = parse_ts("2026-11-29T15:00:00Z").unwrap();
        let hour = |s: &str| parse_ts(s).unwrap().div_euclid(HOUR);
        snap.rows = vec![
            ((hour("2026-11-29T09:10:00Z"), 0, opus, 0, 0), t(1_000_000)),
            ((hour("2026-11-29T14:59:00Z"), 0, odd, 0, 0), t(500)),
            // Ayer no cuenta.
            ((hour("2026-11-28T23:30:00Z"), 0, opus, 0, 0), t(7)),
        ];
        let (tokens, cost) = today(&snap, now, &HashMap::new(), &|_| 0);
        assert_eq!((tokens.input, tokens.messages), (1_000_500, 2));
        let opus_price = price_for("claude-opus-5-5", &HashMap::new()).unwrap();
        assert!((cost - t(1_000_000).cost(&opus_price)).abs() < 1e-9);
        // Con UTC-5, las 23:30 de ayer en UTC ya son ayer también, y las 09:10 son de hoy.
        let (tokens, _) = today(&snap, now, &HashMap::new(), &|_| -5 * HOUR);
        assert_eq!(tokens.messages, 2);
    }

    #[test]
    fn the_week_sums_seven_local_days_and_compares_with_the_one_before() {
        let mut snap = Snapshot::default();
        for name in ["/w/app", "/w/web", "claude-opus-4-5", "claude-haiku-4-5", "", "root"] {
            snap.strings.push(name.into());
        }
        let tok = |n: u64| Tokens { input: n, ..Default::default() };
        let now = 20_000 * DAY + 12 * HOUR; // noon UTC of day 20000
        let at = |day: i64, h: i64| (day * DAY + h * HOUR) / HOUR;
        snap.rows = vec![
            ((at(20_000, 9), 0, 2, 4, 5), tok(1_000_000)),
            ((at(20_000, 10), 0, 2, 4, 5), tok(1_000_000)),
            ((at(19_996, 9), 1, 3, 4, 5), tok(500)),
            // Day 19994 is the first of the week; 19993 belongs to the week before.
            ((at(19_994, 0), 1, 2, 4, 5), tok(1_000_000)),
            ((at(19_993, 23), 0, 2, 4, 5), tok(7)),
            ((at(19_980, 1), 0, 2, 4, 5), tok(9)),
        ];
        let w = week_summary(&snap, now, &HashMap::new(), &|_| 0);
        assert_eq!(w.days.len(), 7);
        assert_eq!((w.days[0].0, w.days[6].0), (19_994, 20_000));
        assert_eq!(w.tokens.total(), 3_000_500);
        assert_eq!(w.prev_tokens, 7, "only the 7 days before, not older ones");
        assert_eq!(w.active_days(), 3);
        assert_eq!(w.hours, 4);
        assert_eq!(w.projects.iter().map(|p| p.0.as_str()).collect::<Vec<_>>(), ["app", "web"]);
        assert_eq!(w.model.as_deref(), Some("claude-opus-4-5"));
        assert!(w.cost > 0.0);
        assert_eq!((weekday(19_996), weekday(19_994)), (0, 5), "2024-09-30 was a Monday");
    }

    #[test]
    fn old_hourly_rows_fold_into_local_days() {
        let mut idx = Index::default();
        let root = idx.intern("/c");
        let ctx = FileCtx { root, project: "-w-app".into(), agent: None, subagent: false };
        let now = parse_ts("2026-12-01T12:00:00Z").unwrap();
        let mut n = 0;
        for ts in [
            "2026-06-10T01:00:00Z",
            "2026-06-10T09:00:00Z",
            "2026-06-10T23:00:00Z",
            "2026-06-11T03:00:00Z",
            "2026-11-30T09:00:00Z",
        ] {
            n += 1;
            idx.add(&parse_line(&line(&format!("c{n}"), "r", ts, "claude-opus-5-5", "")).unwrap(), &ctx);
        }
        let west = |_: i64| -5 * HOUR;
        let before = report(&idx.snapshot(), Dim::Day, None, now, &HashMap::new(), &west);
        assert_eq!(idx.buckets.len(), 5);
        assert_eq!(idx.compact(now, &west), 4);
        // In UTC-5: 06-10 01:00 UTC is still 06-09; the next three are 06-10; November stays hourly.
        assert_eq!(idx.buckets.len(), 3);
        let after = report(&idx.snapshot(), Dim::Day, None, now, &HashMap::new(), &west);
        let days = |r: &Report| r.lines.iter().map(|l| (l.key.clone(), l.tokens.messages)).collect::<Vec<_>>();
        assert_eq!(days(&before), days(&after));
        assert_eq!(after.total.messages, 5);
        assert_eq!(idx.compact(now, &west), 0, "already folded");
    }

    #[test]
    fn quick_passes_only_look_at_active_sessions_and_new_ones() {
        let dir = std::env::temp_dir().join(format!("nictalope-metrics-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let proj = dir.join("projects/-w-app");
        std::fs::create_dir_all(proj.join("s1/subagents")).unwrap();
        for f in ["s1.jsonl", "s2.jsonl", "s1/subagents/agent-a.jsonl"] {
            std::fs::write(proj.join(f), "{}\n").unwrap();
        }
        assert_eq!(Scan::session_of(&dir, &proj.join("s1/subagents/agent-a.jsonl")), Some(proj.join("s1")));
        assert_eq!(Scan::session_of(&dir, &proj.join("s2.jsonl")), Some(proj.join("s2")));
        let mut scan = Scan::default();
        scan.list_projects(&dir);
        for (p, _) in transcripts(&dir) {
            scan.note(&dir, &p);
        }
        scan.finish_full();
        assert!(!scan.full_due());
        // Nothing grew and no folder changed: nothing to look at.
        assert!(scan.quick(&dir).is_empty());
        // s1 grew: its transcript and its subagents are checked; s2 is not.
        scan.touch(&dir, &proj.join("s1.jsonl"));
        let mut found: Vec<PathBuf> = scan.quick(&dir).into_iter().map(|(p, _)| p).collect();
        found.sort();
        assert_eq!(found, vec![proj.join("s1/subagents/agent-a.jsonl"), proj.join("s1.jsonl")]);
        // A new session in a project folder whose listing changed is found too.
        std::fs::write(proj.join("s3.jsonl"), "{}\n").unwrap();
        scan.projects.insert(proj.clone(), SystemTime::UNIX_EPOCH);
        let found: Vec<PathBuf> = scan.quick(&dir).into_iter().map(|(p, _)| p).collect();
        assert!(found.contains(&proj.join("s3.jsonl")) && !found.contains(&proj.join("s2.jsonl")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prices_cover_codex_gemini_and_provider_prefixes() {
        let none = HashMap::new();
        assert_eq!(price_for("gpt-5.4", &none).unwrap().input, 2.50);
        assert_eq!(price_for("openai/gpt-5-codex", &none).unwrap().input, 1.25);
        assert_eq!(price_for("gpt-5-mini-2026-08-01", &none).unwrap().input, 0.25);
        assert_eq!(price_for("o4-mini", &none).unwrap().output, 4.40);
        assert_eq!(price_for("models/gemini-2.5-pro", &none).unwrap().input, 1.25);
        assert_eq!(price_for("google/gemini-2.5-flash-lite", &none).unwrap().input, 0.10);
        assert!(price_for("gemini-4-argon-high", &none).is_none());
        let mut custom = HashMap::new();
        custom.insert("gemini-4".into(), PriceConfig { input: 1.5, output: 8.0, cache_read: Some(0.15), ..Default::default() });
        assert_eq!(price_for("gemini-4-argon-high", &custom).unwrap().output, 8.0);
    }
}
