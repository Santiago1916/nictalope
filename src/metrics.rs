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

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::config::Config;

/// Fecha de los precios incluidos (precios públicos de la API de Anthropic, USD por millón de tokens).
pub const PRICES_DATE: &str = "2026-11-03";

/// 2: suma las cubetas por rama (hay que releer los transcripts para tenerlas completas).
const INDEX_VERSION: u32 = 2;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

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
    files: HashMap<PathBuf, u64>,
    seen: HashSet<u64>,
    dirty: bool,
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
    files: Vec<(String, u64)>,
    seen: Vec<u64>,
    rows: Vec<Row>,
    #[serde(default)]
    branches: Vec<BranchRow>,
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
        if let Some(k) = u.key
            && !self.seen.insert(k)
        {
            return false;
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
        self.files.get(path).copied().unwrap_or(0)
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
                self.add(&u, ctx);
            }
        }
        if offset != start_offset {
            self.files.insert(path.to_path_buf(), offset);
            self.dirty = true;
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            strings: self.strings.clone(),
            rows: self.buckets.iter().map(|(k, t)| (*k, *t)).collect(),
            branches: self.branches.iter().map(|(k, t)| (*k, *t)).collect(),
        }
    }

    pub fn load(path: &Path) -> Index {
        let Some(saved) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Saved>(&b).ok()) else {
            return Index::default();
        };
        if saved.v != INDEX_VERSION {
            return Index::default();
        }
        let mut idx = Index {
            ids: saved.strings.iter().enumerate().map(|(i, s)| (s.clone(), i as u32)).collect(),
            strings: saved.strings,
            files: saved.files.into_iter().map(|(p, o)| (PathBuf::from(p), o)).collect(),
            seen: saved.seen.into_iter().collect(),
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
            files: self.files.iter().map(|(p, o)| (p.to_string_lossy().into_owned(), *o)).collect(),
            seen: self.seen.iter().copied().collect(),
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
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }
}

/// Los transcripts de una carpeta de Claude Code y su tamaño.
pub fn transcripts(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![(root.join("projects"), 0usize)];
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
    crate::config::data_dir().join("metrics-index.json")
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
    pub fn spawn(roots: Vec<PathBuf>, index: PathBuf, ctx: egui::Context) -> Indexer {
        let shared: Arc<Mutex<Shared>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st, list) = (shared.clone(), stop.clone(), roots.clone());
        std::thread::Builder::new()
            .name("nictalope-metrics".into())
            .spawn(move || {
                let mut idx = Index::load(&index);
                let publish = |idx: &Index, progress: Option<(usize, usize)>, files: usize, done: bool| {
                    if let Ok(mut s) = sh.lock() {
                        s.snapshot = Arc::new(idx.snapshot());
                        s.generation += 1;
                        s.progress = progress;
                        s.files = files;
                        s.done_once |= done;
                    }
                    ctx.request_repaint();
                };
                publish(&idx, Some((0, 0)), 0, false);
                let mut first = true;
                let mut last_save = Instant::now();
                let mut meta_cache: HashMap<PathBuf, Option<String>> = HashMap::new();
                while !st.load(Ordering::Relaxed) {
                    let mut todo = Vec::new();
                    let mut existing = HashSet::new();
                    let mut count = 0;
                    for root in &list {
                        let id = idx.intern(&root.to_string_lossy());
                        for (path, len) in transcripts(root) {
                            count += 1;
                            existing.insert(path.clone());
                            if idx.offset(&path) != len {
                                todo.push((root.clone(), id, path));
                            }
                        }
                    }
                    let before_files = idx.files.len();
                    idx.files.retain(|p, _| existing.contains(p));
                    if idx.files.len() != before_files {
                        idx.dirty = true;
                    }
                    meta_cache.retain(|p, _| existing.contains(p));
                    let n = todo.len();
                    let mut last = Instant::now();
                    for (i, (root, id, path)) in todo.into_iter().enumerate() {
                        if st.load(Ordering::Relaxed) {
                            break;
                        }
                        let ctx = file_ctx_cached(&root, id, &path, &mut meta_cache);
                        idx.read_file(&path, &ctx);
                        if last.elapsed() > Duration::from_millis(400) {
                            last = Instant::now();
                            publish(&idx, Some((i + 1, n)), count, false);
                        }
                    }
                    if idx.dirty && (first || last_save.elapsed() >= Duration::from_secs(60)) {
                        let _ = idx.save(&index);
                        last_save = Instant::now();
                    }
                    if n > 0 || first {
                        publish(&idx, None, count, true);
                    }
                    first = false;
                    // Cada 15 s mira si hay transcripts nuevos (solo el tamaño de cada archivo).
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
pub fn shared_indexer(cfg: &Config, ctx: &egui::Context) -> Arc<Indexer> {
    static CURRENT: Mutex<Weak<Indexer>> = Mutex::new(Weak::new());
    let roots = roots(cfg);
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = cur.upgrade().filter(|i| i.roots == roots) {
        return i;
    }
    let i = Arc::new(Indexer::spawn(roots, index_path(), ctx.clone()));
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
    pub fn new(cfg: &Config, ctx: egui::Context) -> Panel {
        Panel { indexer: shared_indexer(cfg, &ctx), dim: Dim::Day, days: Some(30), by_cost: true, cache: None }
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
