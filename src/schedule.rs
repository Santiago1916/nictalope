//! Activadores programados: a una hora del día, nictalope le manda un mensaje corto a un agente
//! (`claude -p "hola"` sin panel, o en un panel de esa carpeta). Sirve para que las ventanas de uso
//! de 5 h del modelo empiecen cuando le conviene al usuario: un mensaje a las 4:00 abre la ventana
//! 4–9 y otro a las 9:00 la de 9–14, así la jornada arranca con la cuota ya corriendo a su favor.
//!
//! El programador corre en un hilo y dispara cada entrada una vez por cada hora programada. Si la
//! app estaba cerrada o el equipo dormido y la hora ya pasó por más de `grace_mins`, no la dispara
//! tarde: la anota como «saltada». Todo queda en `schedule-log.jsonl` (carpeta de datos).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::i18n::{t, tf};

const DAY: i64 = 86_400;
/// Cada cuánto mira el reloj el programador (compara con la hora de pared, así que el reposo no lo engaña).
const TICK: Duration = Duration::from_secs(15);
/// Líneas de salida que se guardan en el registro.
const OUT_LINES: usize = 6;
const OUT_LINE_CHARS: usize = 200;
/// El registro se recorta a esto cuando pasa de `LOG_MAX_BYTES`.
const LOG_KEEP: usize = 1000;
const LOG_MAX_BYTES: u64 = 512 * 1024;

/// Una entrada `[[schedule]]` del config.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    /// Hora local `HH:MM`.
    pub at: String,
    /// "todos", "lun-vie", "sáb,dom", "laborables"… (también en inglés y portugués).
    pub days: String,
    /// claude, codex, gemini u opencode (el que lance la app como hoy).
    pub agent: String,
    /// Perfil de cuenta (`[[profiles]]`); vacío = el de la carpeta o el por defecto.
    pub profile: String,
    pub message: String,
    /// "oneshot" (proceso aparte, sin panel) o "pane" (lo manda a un panel de esa carpeta).
    pub mode: String,
    pub cwd: String,
    /// Modelo para `oneshot`; vacío = el más barato conocido (en Claude, `haiku`).
    pub model: String,
    /// Comando propio en vez del del agente (`{message}` se reemplaza por el mensaje, entre comillas).
    pub command: String,
    pub enabled: bool,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            name: String::new(),
            at: "04:00".into(),
            days: "todos".into(),
            agent: "claude".into(),
            profile: String::new(),
            message: "hola".into(),
            mode: "oneshot".into(),
            cwd: "~".into(),
            model: String::new(),
            command: String::new(),
            enabled: true,
        }
    }
}

impl Entry {
    /// Nombre para mostrar y llave del registro.
    pub fn key(&self) -> String {
        if self.name.trim().is_empty() { format!("{} {}", self.agent, self.at) } else { self.name.trim().to_string() }
    }

    pub fn plan(&self) -> Result<Plan, String> {
        let at = parse_time(&self.at).ok_or_else(|| tf("sched.bad_time", &[("v", &self.at)]))?;
        let days = parse_days(&self.days).ok_or_else(|| tf("sched.bad_days", &[("v", &self.days)]))?;
        Ok(Plan { at, days })
    }

    /// Qué corre: el agente o, con `command`, «command».
    pub fn who(&self) -> &str {
        if self.command.trim().is_empty() { self.agent.trim() } else { "command" }
    }

    pub fn is_pane(&self) -> bool {
        self.mode.trim().eq_ignore_ascii_case("pane")
    }
}

/// `[schedule_view]`: la jornada que dibuja la vista Horario y los márgenes del programador.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ViewConfig {
    /// Jornada laboral `HH:MM-HH:MM` (la franja de 24 h la dibuja; vacía = no se dibuja).
    pub workday: String,
    /// Largo de la ventana de uso del modelo, en horas.
    pub window_hours: f32,
    /// Minutos de margen: si la hora pasó por más que esto (app cerrada, equipo dormido), se salta.
    pub grace_mins: u64,
    /// Segundos máximos de un `oneshot` antes de cortarlo.
    pub timeout_secs: u64,
}

impl Default for ViewConfig {
    fn default() -> Self {
        Self { workday: "09:00-18:00".into(), window_hours: 5.0, grace_mins: 10, timeout_secs: 180 }
    }
}

impl ViewConfig {
    pub fn workday(&self) -> Option<(u32, u32)> {
        let (a, b) = self.workday.split_once('-')?;
        let (a, b) = (parse_time(a)?, parse_time(b)?);
        (b > a).then_some((a, b))
    }

    pub fn window_secs(&self) -> i64 {
        (self.window_hours.clamp(0.25, 24.0) * 3600.0) as i64
    }
}

/// Hora del día (segundos desde medianoche) y días de la semana (lunes = 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub at: u32,
    pub days: [bool; 7],
}

/// `HH:MM` (o `H`, `H:MM`) a segundos desde medianoche.
pub fn parse_time(s: &str) -> Option<u32> {
    let s = s.trim();
    let (h, m) = s.split_once(':').unwrap_or((s, "0"));
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some(h * 3600 + m * 60)
}

fn strip_accents(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Un día por su nombre (o sus 3 primeras letras) en español, inglés o portugués.
fn day_index(word: &str) -> Option<usize> {
    let w: String = word.chars().take(3).collect();
    Some(match w.as_str() {
        "lun" | "mon" | "seg" => 0,
        "mar" | "tue" | "ter" => 1,
        "mie" | "wed" | "qua" => 2,
        "jue" | "thu" | "qui" => 3,
        "vie" | "fri" | "sex" => 4,
        "sab" | "sat" => 5,
        "dom" | "sun" => 6,
        _ => return None,
    })
}

/// "todos", "lun-vie", "sáb,dom", "laborables", "fin de semana", "mon-fri", "seg,qua"…
pub fn parse_days(s: &str) -> Option<[bool; 7]> {
    let s = strip_accents(&s.trim().to_lowercase());
    let all = [true; 7];
    let mut weekdays = [true; 7];
    weekdays[5] = false;
    weekdays[6] = false;
    let mut weekend = [false; 7];
    weekend[5] = true;
    weekend[6] = true;
    match s.as_str() {
        "" | "*" | "todos" | "todos los dias" | "diario" | "all" | "daily" | "every day" | "everyday" | "todos os dias" => {
            return Some(all);
        }
        "laborables" | "entre semana" | "weekdays" | "dias uteis" => return Some(weekdays),
        "fin de semana" | "weekend" | "fim de semana" => return Some(weekend),
        _ => {}
    }
    let mut out = [false; 7];
    for part in s.split([',', ' ', ';']).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b) = (day_index(a.trim())?, day_index(b.trim())?);
                let mut i = a;
                loop {
                    out[i] = true;
                    if i == b {
                        break;
                    }
                    // Los rangos dan la vuelta: "vie-lun" = viernes, sábado, domingo y lunes.
                    i = (i + 1) % 7;
                }
            }
            None => out[day_index(part)?] = true,
        }
    }
    out.iter().any(|d| *d).then_some(out)
}

// ---------------------------------------------------------------- reloj

pub fn now() -> i64 {
    crate::metrics::now()
}

/// Segundos que hay que sumarle a la hora UTC para tener la local (con horario de verano).
pub fn offset(ts: i64) -> i64 {
    #[cfg(windows)]
    {
        win_offset(ts)
    }
    #[cfg(not(windows))]
    {
        crate::metrics::local_offset(ts)
    }
}

#[cfg(any(windows, test))]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(windows)]
fn win_offset(ts: i64) -> i64 {
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct SystemTime {
        year: u16,
        month: u16,
        dow: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        ms: u16,
    }
    unsafe extern "system" {
        fn SystemTimeToTzSpecificLocalTime(tz: *const std::ffi::c_void, utc: *const SystemTime, local: *mut SystemTime) -> i32;
    }
    let (y, m, d) = crate::metrics::civil_from_days(ts.div_euclid(DAY));
    let sec = ts.rem_euclid(DAY);
    let utc = SystemTime {
        year: y as u16,
        month: m as u16,
        day: d as u16,
        hour: (sec / 3600) as u16,
        minute: (sec % 3600 / 60) as u16,
        second: (sec % 60) as u16,
        ..Default::default()
    };
    let mut local = SystemTime::default();
    // Seguro: punteros a structs válidos; tz nulo = la zona horaria actual.
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } == 0 {
        return 0;
    }
    let day = days_from_civil(local.year as i64, local.month as i64, local.day as i64);
    day * DAY + local.hour as i64 * 3600 + local.minute as i64 * 60 + local.second as i64 - ts
}

/// Día de la semana de un día contado desde 1970-01-01 (que fue jueves); lunes = 0.
pub fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

/// El día local de un instante.
pub fn local_day(ts: i64, off: &dyn Fn(i64) -> i64) -> i64 {
    (ts + off(ts)).div_euclid(DAY)
}

/// Segundos desde la medianoche local.
pub fn local_secs(ts: i64, off: &dyn Fn(i64) -> i64) -> i64 {
    (ts + off(ts)).rem_euclid(DAY)
}

/// El instante UTC de `at` en el día local `day` (con el desfase de esa fecha: horario de verano).
fn slot(day: i64, at: u32, off: &dyn Fn(i64) -> i64) -> i64 {
    let local = day * DAY + at as i64;
    let guess = local - off(local);
    local - off(guess)
}

/// La próxima vez que toca, estrictamente después de `now`.
pub fn next_run(plan: &Plan, now: i64, off: &dyn Fn(i64) -> i64) -> Option<i64> {
    let today = local_day(now, off);
    (0..=7).map(|k| today + k).filter(|d| plan.days[weekday(*d)]).map(|d| slot(d, plan.at, off)).find(|s| *s > now)
}

/// La última vez que tocó (`<= now`), dentro de la última semana.
pub fn last_slot(plan: &Plan, now: i64, off: &dyn Fn(i64) -> i64) -> Option<i64> {
    let today = local_day(now, off);
    (0..=7).map(|k| today - k).filter(|d| plan.days[weekday(*d)]).map(|d| slot(d, plan.at, off)).find(|s| *s <= now)
}

/// Qué hacer con una entrada en este momento.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    /// Tocaba hace poco (dentro del margen): dispararla.
    Fire(i64),
    /// Tocaba pero ya pasó el margen (app cerrada, equipo dormido): anotarla como saltada.
    Skip(i64),
    /// Primera vez que se ve la entrada y su hora ya pasó: se toma como atendida, sin ruido.
    Seed(i64),
    Nothing,
}

/// `handled`: la última hora programada ya atendida (disparada o saltada) de esta entrada.
pub fn due(plan: &Plan, handled: Option<i64>, now: i64, grace: i64, off: &dyn Fn(i64) -> i64) -> Due {
    let Some(s) = last_slot(plan, now, off) else { return Due::Nothing };
    if handled.is_some_and(|h| h >= s) {
        return Due::Nothing;
    }
    match (now - s <= grace, handled) {
        (true, _) => Due::Fire(s),
        (false, None) => Due::Seed(s),
        (false, Some(_)) => Due::Skip(s),
    }
}

/// Una ventana de uso del modelo, en segundos desde la medianoche (puede pasar de 24 h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Win {
    pub start: i64,
    pub end: i64,
    /// La abre un activador (si no, la abriría tu trabajo dentro de la jornada).
    pub by_trigger: bool,
}

/// Las ventanas de `len` segundos que quedan abiertas en un día con esos activadores: un mensaje
/// abre una ventana si no hay otra abierta; los que caen dentro no abren otra. Dentro de la jornada
/// se supone que trabajas, así que al cerrarse una ventana tu primer mensaje abre la siguiente.
pub fn day_windows(triggers: &[u32], workday: Option<(u32, u32)>, len: i64) -> Vec<Win> {
    let mut trig: Vec<i64> = triggers.iter().map(|t| *t as i64).collect();
    trig.sort_unstable();
    let mut wins = Vec::new();
    let mut end: Option<i64> = None;
    let mut i = 0;
    loop {
        while i < trig.len() && end.is_some_and(|e| trig[i] < e) {
            i += 1;
        }
        let next_trig = trig.get(i).copied();
        let next_work = workday.and_then(|(ws, we)| {
            let s = end.unwrap_or(i64::MIN).max(ws as i64);
            (s < we as i64).then_some(s)
        });
        let (start, by_trigger) = match (next_trig, next_work) {
            (Some(a), Some(b)) if a <= b => (a, true),
            (_, Some(b)) => (b, false),
            (Some(a), None) => (a, true),
            (None, None) => break,
        };
        wins.push(Win { start, end: start + len, by_trigger });
        end = Some(start + len);
        if wins.len() > 48 {
            break;
        }
    }
    wins
}

// ---------------------------------------------------------------- registro

/// Una línea de `schedule-log.jsonl`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Record {
    /// Cuándo se anotó (UTC, segundos).
    pub ts: i64,
    pub name: String,
    /// La hora programada a la que corresponde (no la tienen las de «Probar ahora»).
    #[serde(default)]
    pub slot: Option<i64>,
    /// "fired", "skipped" o "manual".
    pub kind: String,
    pub ok: bool,
    #[serde(default)]
    pub code: Option<i32>,
    /// Las últimas líneas de la salida, con los secretos tapados.
    #[serde(default)]
    pub out: String,
    #[serde(default)]
    pub ms: u64,
}

pub fn log_path() -> PathBuf {
    crate::config::data_dir().join("schedule-log.jsonl")
}

pub fn append(rec: &Record) {
    let path = log_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        let keep = read_log(LOG_KEEP);
        let text: String = keep.iter().filter_map(|r| serde_json::to_string(r).ok()).map(|l| l + "\n").collect();
        let _ = std::fs::write(&path, text);
    }
    if let (Ok(mut f), Ok(line)) = (std::fs::OpenOptions::new().create(true).append(true).open(&path), serde_json::to_string(rec))
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Las últimas `limit` líneas del registro, de la más vieja a la más nueva.
pub fn read_log(limit: usize) -> Vec<Record> {
    let Ok(f) = std::fs::File::open(log_path()) else { return Vec::new() };
    let all: Vec<Record> =
        std::io::BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str(&l).ok()).collect();
    let skip = all.len().saturating_sub(limit);
    all.into_iter().skip(skip).collect()
}

/// Quita las secuencias de escape (colores, cursor) de una línea.
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            if !c.is_control() || c == '\t' {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            // CSI: hasta la letra final.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: hasta BEL o ESC \.
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Lo que queda de la salida: las últimas líneas no vacías, cortas y sin secretos.
pub fn tail_output(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(strip_ansi)
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let l = crate::secrets_guard::redact(l.trim_end());
            if l.chars().count() > OUT_LINE_CHARS { l.chars().take(OUT_LINE_CHARS).collect::<String>() + "…" } else { l }
        })
        .collect();
    let skip = lines.len().saturating_sub(OUT_LINES);
    lines[skip..].join("\n")
}

// ---------------------------------------------------------------- ejecución

/// Programa y argumentos de un `oneshot` (sin resolver la ruta del programa).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub program: String,
    pub args: Vec<String>,
}

fn shell_quote(s: &str) -> String {
    if cfg!(windows) { format!("\"{}\"", s.replace('"', "\\\"")) } else { format!("'{}'", s.replace('\'', "'\\''")) }
}

/// El comando más barato que cuenta como uso: en Claude, `-p` con un modelo chico, sin
/// herramientas, sin MCP, sin skills y sin guardar la sesión.
pub fn invocation(e: &Entry) -> Result<Invocation, String> {
    let msg = if e.message.trim().is_empty() { "hola".to_string() } else { e.message.trim().to_string() };
    if !e.command.trim().is_empty() {
        let cmd = e.command.replace("{message}", &shell_quote(&msg));
        return Ok(if cfg!(windows) {
            Invocation { program: "cmd".into(), args: vec!["/C".into(), cmd] }
        } else {
            let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
            Invocation { program: shell, args: vec!["-l".into(), "-c".into(), cmd] }
        });
    }
    let agent = e.agent.trim().to_lowercase();
    let model = e.model.trim();
    let s = |v: &str| v.to_string();
    let mut args = Vec::new();
    match agent.as_str() {
        "claude" => {
            args.extend([s("-p"), msg, s("--model"), s(if model.is_empty() { "haiku" } else { model })]);
            args.extend([s("--tools"), s(""), s("--strict-mcp-config"), s("--no-session-persistence")]);
            args.push(s("--disable-slash-commands"));
        }
        "codex" => {
            args.extend([s("exec"), s("--skip-git-repo-check")]);
            if !model.is_empty() {
                args.extend([s("-m"), s(model)]);
            }
            args.push(msg);
        }
        "gemini" => {
            if !model.is_empty() {
                args.extend([s("-m"), s(model)]);
            }
            args.extend([s("-p"), msg]);
        }
        "opencode" => {
            args.push(s("run"));
            if !model.is_empty() {
                args.extend([s("-m"), s(model)]);
            }
            args.push(msg);
        }
        _ => return Err(tf("sched.no_oneshot", &[("agent", &e.agent)])),
    }
    Ok(Invocation { program: agent, args })
}

/// Lo que dejó una ejecución.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub ok: bool,
    pub code: Option<i32>,
    pub out: String,
    pub ms: u64,
}

/// Marcas internas de «estoy dentro de una sesión de Claude» que no deben llegar al proceso.
const HOST_ENV: &[&str] = &["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_CHILD_SESSION", "CLAUDE_CODE_SSE_PORT"];

/// Corre el `oneshot` de la entrada con el perfil que toca (su `CLAUDE_CONFIG_DIR`), hasta `timeout`.
pub fn run_oneshot(e: &Entry, cfg: &Config, timeout: Duration) -> Outcome {
    let started = Instant::now();
    let fail = |out: String| Outcome { ok: false, code: None, out, ms: started.elapsed().as_millis() as u64 };
    let inv = match invocation(e) {
        Ok(i) => i,
        Err(err) => return fail(err),
    };
    let cwd = crate::profiles::expand(if e.cwd.trim().is_empty() { "~" } else { e.cwd.trim() });
    let profile = if e.profile.trim().is_empty() {
        crate::profiles::for_cwd(cfg, Some(&cwd))
    } else {
        match crate::profiles::by_name(cfg, e.profile.trim()) {
            Some(p) => Some(p),
            None => return fail(tf("sched.no_profile", &[("p", e.profile.trim())])),
        }
    };
    // Desde el Dock no está el PATH del shell: se busca el programa donde suele estar, y su carpeta
    // va primero en el PATH (para el `node` de un `claude` instalado con npm).
    let program = crate::platform::which(&inv.program).unwrap_or_else(|| PathBuf::from(&inv.program));
    let mut path_dirs: Vec<PathBuf> = program.parent().map(|d| vec![d.to_path_buf()]).unwrap_or_default();
    if let Some(node) = crate::platform::node().and_then(|n| n.parent().map(|d| d.to_path_buf())) {
        path_dirs.push(node);
    }
    path_dirs.extend(std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default());
    let mut cmd = Command::new(&program);
    cmd.args(&inv.args).current_dir(if cwd.is_dir() { cwd } else { dirs::home_dir().unwrap_or_default() });
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for k in HOST_ENV {
        cmd.env_remove(k);
    }
    if let Ok(p) = std::env::join_paths(path_dirs) {
        cmd.env("PATH", p);
    }
    if let Some(p) = profile {
        cmd.envs(crate::profiles::env(p));
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => return fail(tf("sched.spawn_failed", &[("cmd", &inv.program), ("e", &err.to_string())])),
    };
    let read = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = r {
                let mut buf = Vec::new();
                let _ = r.read_to_end(&mut buf);
                s = String::from_utf8_lossy(&buf).into_owned();
            }
            s
        })
    };
    let out = read(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let err = read(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => break None,
        }
    };
    let ok = status.is_some_and(|s| s.success());
    let (stdout, stderr) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    // Si salió bien basta la respuesta: el stderr de los agentes trae avisos de tus settings (rutas, reglas).
    let mut out = tail_output(&stdout);
    if !ok {
        out = tail_output(&format!("{stdout}\n{stderr}"));
    }
    if status.is_none() {
        out = format!("{}\n{out}", tf("sched.timeout", &[("s", &timeout.as_secs().to_string())])).trim().to_string();
    }
    let code = status.and_then(|s| s.code());
    Outcome { ok, code, out, ms: started.elapsed().as_millis() as u64 }
}

// ---------------------------------------------------------------- programador

/// Pedido para la app: mandar el mensaje de una entrada `mode = "pane"` a un panel.
#[derive(Clone, Debug)]
pub struct PaneRequest {
    pub entry: Entry,
}

/// Lo que la vista necesita saber de cada entrada.
#[derive(Clone, Debug)]
pub struct EntryView {
    pub entry: Entry,
    pub plan: Result<Plan, String>,
    pub next: Option<i64>,
    pub last: Option<Record>,
    pub running: bool,
}

struct State {
    cfg: Config,
    /// Última hora programada atendida de cada entrada (por su llave).
    handled: HashMap<String, i64>,
    last: HashMap<String, Record>,
    running: HashSet<String>,
    quit: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    /// Sube con cada línea nueva del registro (la vista relee el registro solo entonces).
    version: AtomicU64,
    /// Hay un activador dentro de las próximas `[awake] auto_hours` (o uno corriendo).
    upcoming: Arc<AtomicBool>,
    pane_tx: Sender<PaneRequest>,
    repaint: Box<dyn Fn() + Send + Sync>,
}

/// El hilo del programador.
pub struct Scheduler {
    shared: Arc<Shared>,
}

impl Scheduler {
    pub fn start(
        cfg: &Config,
        upcoming: Arc<AtomicBool>,
        pane_tx: Sender<PaneRequest>,
        repaint: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        let mut handled = HashMap::new();
        let mut last = HashMap::new();
        for r in read_log(usize::MAX) {
            if let Some(s) = r.slot {
                let h = handled.entry(r.name.clone()).or_insert(s);
                *h = (*h).max(s);
            }
            last.insert(r.name.clone(), r);
        }
        let state = State { cfg: cfg.clone(), handled, last, running: HashSet::new(), quit: false };
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            wake: Condvar::new(),
            version: AtomicU64::new(1),
            upcoming,
            pane_tx,
            repaint,
        });
        let s = shared.clone();
        let _ = std::thread::Builder::new().name("nictalope-schedule".into()).spawn(move || run_loop(s));
        Self { shared }
    }

    pub fn update(&self, cfg: &Config) {
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cfg = cfg.clone();
        drop(st);
        self.shared.wake.notify_all();
    }

    /// «Probar ahora»: la corre ya, sin tocar su próxima hora.
    pub fn run_now(&self, key: &str) {
        let st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = st.cfg.schedule.iter().find(|e| e.key() == key).cloned() else { return };
        drop(st);
        launch(&self.shared, e, None, "manual");
    }

    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Relaxed)
    }

    pub fn entries(&self) -> Vec<EntryView> {
        let st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = now();
        st.cfg
            .schedule
            .iter()
            .map(|e| {
                let plan = e.plan();
                let next = plan.as_ref().ok().filter(|_| e.enabled).and_then(|p| next_run(p, now, &offset));
                let key = e.key();
                EntryView { entry: e.clone(), plan, next, last: st.last.get(&key).cloned(), running: st.running.contains(&key) }
            })
            .collect()
    }

    pub fn shutdown(&self) {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).quit = true;
        self.shared.wake.notify_all();
    }
}

fn run_loop(shared: Arc<Shared>) {
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if st.quit {
            return;
        }
        let now = now();
        let grace = st.cfg.schedule_view.grace_mins as i64 * 60;
        let horizon = (st.cfg.awake.auto_hours.max(0.0) * 3600.0) as i64;
        let mut upcoming = !st.running.is_empty();
        let mut fire = Vec::new();
        let mut skipped = Vec::new();
        for e in st.cfg.schedule.clone().iter().filter(|e| e.enabled) {
            let Ok(plan) = e.plan() else { continue };
            let key = e.key();
            upcoming |= next_run(&plan, now, &offset).is_some_and(|n| n - now <= horizon);
            match due(&plan, st.handled.get(&key).copied(), now, grace, &offset) {
                Due::Fire(s) => {
                    st.handled.insert(key, s);
                    fire.push((e.clone(), s));
                }
                Due::Skip(s) => {
                    st.handled.insert(key.clone(), s);
                    let rec = Record {
                        ts: now,
                        name: key.clone(),
                        slot: Some(s),
                        kind: "skipped".into(),
                        ok: false,
                        code: None,
                        out: t("sched.skipped_why").into(),
                        ms: 0,
                    };
                    st.last.insert(key.clone(), rec.clone());
                    skipped.push(rec);
                }
                Due::Seed(s) => {
                    st.handled.insert(key, s);
                }
                Due::Nothing => {}
            }
        }
        shared.upcoming.store(upcoming || !fire.is_empty(), Ordering::Relaxed);
        drop(st);
        for rec in skipped {
            append(&rec);
            shared.version.fetch_add(1, Ordering::Relaxed);
            crate::platform::notify(t("sched.notify_title"), &tf("sched.notify_skipped", &[("name", &rec.name)]));
            (shared.repaint)();
        }
        for (e, s) in fire {
            launch(&shared, e, Some(s), "fired");
        }
        st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st = shared.wake.wait_timeout(st, TICK).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
    }
}

/// Dispara una entrada: los `pane` van a la app; los `oneshot`, a un hilo propio.
fn launch(shared: &Arc<Shared>, e: Entry, slot: Option<i64>, kind: &str) {
    let key = e.key();
    let finish = {
        let shared = shared.clone();
        let (key, kind) = (key.clone(), kind.to_string());
        move |o: Outcome| {
            let rec = Record { ts: now(), name: key.clone(), slot, kind, ok: o.ok, code: o.code, out: o.out, ms: o.ms };
            append(&rec);
            let body = if rec.ok {
                tf("sched.notify_ok", &[("name", &key)])
            } else {
                tf("sched.notify_failed", &[("name", &key), ("code", &rec.code.map(|c| c.to_string()).unwrap_or("-".into()))])
            };
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            st.running.remove(&key);
            st.last.insert(key.clone(), rec);
            drop(st);
            shared.version.fetch_add(1, Ordering::Relaxed);
            crate::platform::notify(t("sched.notify_title"), &body);
            (shared.repaint)();
        }
    };
    if e.is_pane() {
        let sent = shared.pane_tx.send(PaneRequest { entry: e }).is_ok();
        (shared.repaint)();
        let out = if sent { t("sched.sent_to_pane") } else { t("sched.no_app") };
        finish(Outcome { ok: sent, code: None, out: out.into(), ms: 0 });
        return;
    }
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if !st.running.insert(key) {
        return;
    }
    let cfg = st.cfg.clone();
    drop(st);
    shared.version.fetch_add(1, Ordering::Relaxed);
    (shared.repaint)();
    let timeout = Duration::from_secs(cfg.schedule_view.timeout_secs.max(5));
    let _ = std::thread::Builder::new().name("nictalope-oneshot".into()).spawn(move || finish(run_oneshot(&e, &cfg, timeout)));
}

// ---------------------------------------------------------------- formato y CLI

/// "HH:MM" local.
pub fn fmt_hm(ts: i64) -> String {
    let s = local_secs(ts, &offset);
    format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
}

pub const DAY_KEYS: [&str; 7] = ["day.mon", "day.tue", "day.wed", "day.thu", "day.fri", "day.sat", "day.sun"];

/// "hoy 04:00", "mañana 09:00" o "sáb 04:00".
pub fn fmt_when(ts: i64, now: i64) -> String {
    let (d, today) = (local_day(ts, &offset), local_day(now, &offset));
    let day = match d - today {
        0 => t("day.today").to_string(),
        1 => t("day.tomorrow").to_string(),
        -1 => t("day.yesterday").to_string(),
        _ => t(DAY_KEYS[weekday(d)]).to_string(),
    };
    format!("{day} {}", fmt_hm(ts))
}

/// "3 h 20 min", "45 min", "2 d 4 h".
pub fn fmt_span(secs: i64) -> String {
    let s = secs.max(0);
    let (h, m) = (s / 3600, (s % 3600) / 60);
    if h >= 24 {
        format!("{} d {} h", h / 24, h % 24)
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

/// `nictalope schedule list | run <nombre>`.
pub fn cli(args: &[String]) -> i32 {
    let cfg = match crate::config::load(None) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("✗ {e}");
            return 1;
        }
    };
    crate::i18n::set(crate::i18n::resolve(&cfg.ui.language));
    let now = now();
    match (args.first().map(String::as_str), args.get(1)) {
        (Some("list") | None, _) => {
            if cfg.schedule.is_empty() {
                println!("{}", t("sched.cli_empty"));
                return 0;
            }
            let log = read_log(usize::MAX);
            for e in &cfg.schedule {
                let key = e.key();
                let next = match e.plan() {
                    Err(err) => format!("✗ {err}"),
                    Ok(_) if !e.enabled => t("sched.disabled").to_string(),
                    Ok(p) => next_run(&p, now, &offset)
                        .map(|n| format!("{} ({})", fmt_when(n, now), tf("sched.in", &[("t", &fmt_span(n - now))])))
                        .unwrap_or_default(),
                };
                let last = log.iter().rev().find(|r| r.name == key).map(record_line).unwrap_or_else(|| "—".into());
                println!("{key}\t{} {}\t{} · {}\t{next}\t{last}", e.days, e.at, e.who(), e.mode);
            }
            0
        }
        (Some("run"), Some(name)) => {
            let Some(e) = cfg.schedule.iter().find(|e| e.key() == *name || e.name == *name) else {
                eprintln!("✗ {}", tf("sched.cli_unknown", &[("name", name)]));
                return 2;
            };
            if e.is_pane() {
                eprintln!("✗ {}", t("sched.cli_pane"));
                return 2;
            }
            let o = run_oneshot(e, &cfg, Duration::from_secs(cfg.schedule_view.timeout_secs.max(5)));
            let rec = Record {
                ts: now,
                name: e.key(),
                slot: None,
                kind: "manual".into(),
                ok: o.ok,
                code: o.code,
                out: o.out,
                ms: o.ms,
            };
            append(&rec);
            println!("{}", record_line(&rec));
            if !rec.out.is_empty() {
                println!("{}", rec.out);
            }
            if rec.ok { 0 } else { 1 }
        }
        _ => {
            eprintln!("uso: nictalope schedule list | schedule run <nombre>");
            2
        }
    }
}

/// "✓ hoy 04:00 · exit 0 · 3,2 s".
pub fn record_line(r: &Record) -> String {
    let now = now();
    let when = fmt_when(r.slot.unwrap_or(r.ts), now);
    match r.kind.as_str() {
        "skipped" => format!("↷ {when} · {}", t("sched.skipped")),
        _ => {
            let mark = if r.ok { "✓" } else { "✗" };
            let code = r.code.map(|c| format!(" · exit {c}")).unwrap_or_default();
            let manual = if r.kind == "manual" { format!(" · {}", t("sched.manual")) } else { String::new() };
            format!("{mark} {when}{code} · {:.1} s{manual}", r.ms as f64 / 1000.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bogotá: UTC-5 fijo.
    fn bogota(_: i64) -> i64 {
        -5 * 3600
    }

    /// Instante UTC de una fecha y hora locales de Bogotá.
    fn at(y: i64, m: i64, d: i64, h: i64, mi: i64) -> i64 {
        days_from_civil(y, m, d) * DAY + h * 3600 + mi * 60 + 5 * 3600
    }

    fn plan(at: &str, days: &str) -> Plan {
        Entry { at: at.into(), days: days.into(), ..Default::default() }.plan().unwrap()
    }

    #[test]
    fn parses_times_and_days() {
        assert_eq!(parse_time("04:00"), Some(4 * 3600));
        assert_eq!(parse_time("9"), Some(9 * 3600));
        assert_eq!(parse_time("16:30"), Some(16 * 3600 + 1800));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("ab"), None);
        assert_eq!(parse_days("todos"), Some([true; 7]));
        assert_eq!(parse_days("lun-vie"), Some([true, true, true, true, true, false, false]));
        assert_eq!(parse_days("Sáb, dom"), Some([false, false, false, false, false, true, true]));
        assert_eq!(parse_days("mon-fri"), parse_days("laborables"));
        assert_eq!(parse_days("seg,qua,sex"), Some([true, false, true, false, true, false, false]));
        assert_eq!(parse_days("vie-lun"), Some([true, false, false, false, true, true, true]));
        assert_eq!(parse_days("miércoles"), Some([false, false, true, false, false, false, false]));
        assert_eq!(parse_days("cualquiera"), None);
    }

    #[test]
    fn weekday_of_known_dates() {
        // 1970-01-01 fue jueves; 2026-11-30 es lunes.
        assert_eq!(weekday(0), 3);
        assert_eq!(weekday(days_from_civil(2026, 11, 30)), 0);
        assert_eq!(weekday(days_from_civil(2026, 11, 29)), 6);
        let (y, m, d) = crate::metrics::civil_from_days(days_from_civil(2024, 2, 29));
        assert_eq!((y, m, d), (2024, 2, 29));
    }

    #[test]
    fn next_run_respects_days_and_day_changes() {
        let p = plan("04:00", "lun-vie");
        // Domingo 29 a las 23:00 → lunes 30 a las 04:00.
        assert_eq!(next_run(&p, at(2026, 11, 29, 23, 0), &bogota), Some(at(2026, 11, 30, 4, 0)));
        // Lunes 30 a las 04:00 justas ya no cuenta: la siguiente es el martes.
        assert_eq!(next_run(&p, at(2026, 11, 30, 4, 0), &bogota), Some(at(2026, 12, 1, 4, 0)));
        // Viernes 4 de diciembre a las 10:00 → lunes 7 (salta el fin de semana y cambia de mes).
        assert_eq!(next_run(&p, at(2026, 12, 4, 10, 0), &bogota), Some(at(2026, 12, 7, 4, 0)));
        // Fin de año.
        let daily = plan("09:00", "todos");
        assert_eq!(next_run(&daily, at(2026, 12, 31, 22, 0), &bogota), Some(at(2027, 1, 1, 9, 0)));
        // 23:30 local en Bogotá ya es el día siguiente en UTC: el día que cuenta es el local.
        let late = plan("23:30", "dom");
        assert_eq!(next_run(&late, at(2026, 11, 29, 12, 0), &bogota), Some(at(2026, 11, 29, 23, 30)));
    }

    #[test]
    fn fires_within_grace_and_skips_after() {
        let p = plan("04:00", "todos");
        let grace = 10 * 60;
        let slot = at(2026, 11, 30, 4, 0);
        let prev = at(2026, 11, 29, 4, 0);
        // 04:03 con la de ayer atendida → se dispara.
        assert_eq!(due(&p, Some(prev), at(2026, 11, 30, 4, 3), grace, &bogota), Due::Fire(slot));
        // Ya atendida → nada.
        assert_eq!(due(&p, Some(slot), at(2026, 11, 30, 4, 5), grace, &bogota), Due::Nothing);
        // El equipo despertó a las 06:00: pasó el margen → saltada, no tarde.
        assert_eq!(due(&p, Some(prev), at(2026, 11, 30, 6, 0), grace, &bogota), Due::Skip(slot));
        // A las 04:10 justas todavía entra.
        assert_eq!(due(&p, Some(prev), at(2026, 11, 30, 4, 10), grace, &bogota), Due::Fire(slot));
        // Entrada nueva cuya hora ya pasó: se toma como atendida sin anotar nada.
        assert_eq!(due(&p, None, at(2026, 11, 30, 12, 0), grace, &bogota), Due::Seed(slot));
        // Entrada nueva justo a su hora: se dispara.
        assert_eq!(due(&p, None, at(2026, 11, 30, 4, 1), grace, &bogota), Due::Fire(slot));
    }

    #[test]
    fn handles_daylight_saving_offsets() {
        // Una zona que pasa de UTC+1 a UTC+2 en el instante 1_000_000_000.
        let dst = |ts: i64| if ts >= 1_000_000_000 { 7200 } else { 3600 };
        let p = plan("04:00", "todos");
        let n = next_run(&p, 1_000_000_000, &dst).unwrap();
        assert_eq!(local_secs(n, &dst), 4 * 3600);
    }

    #[test]
    fn five_hour_windows_from_triggers() {
        let h = |x: i64| x * 3600;
        let len = h(5);
        let w = day_windows(&[4 * 3600, 9 * 3600], None, len);
        assert_eq!(w, vec![Win { start: h(4), end: h(9), by_trigger: true }, Win { start: h(9), end: h(14), by_trigger: true }]);
        // Un mensaje dentro de una ventana abierta no abre otra.
        let w = day_windows(&[4 * 3600, 6 * 3600], None, len);
        assert_eq!(w.len(), 1);
        // Con jornada 9–18: tras 4–9 y 9–14, tu trabajo abre la de 14–19.
        let w = day_windows(&[4 * 3600, 9 * 3600], Some((9 * 3600, 18 * 3600)), len);
        assert_eq!(w.len(), 3);
        assert_eq!(w[2], Win { start: h(14), end: h(19), by_trigger: false });
        // Sin activadores, la jornada abre 9–14 y 14–19.
        let w = day_windows(&[], Some((9 * 3600, 18 * 3600)), len);
        assert_eq!(w.iter().map(|w| w.start).collect::<Vec<_>>(), vec![h(9), h(14)]);
        // Un activador a las 7 corre la jornada: 7–12, 12–17, 17–22.
        let w = day_windows(&[7 * 3600], Some((9 * 3600, 18 * 3600)), len);
        assert_eq!(
            w.iter().map(|w| (w.start, w.by_trigger)).collect::<Vec<_>>(),
            vec![(h(7), true), (h(12), false), (h(17), false)]
        );
    }

    #[test]
    fn parses_config_entries() {
        let text = r#"
[awake]
mode = "auto"
display = true

[schedule_view]
workday = "08:00-17:00"
grace_mins = 5

[[schedule]]
name = "abrir ventana temprano"
at = "04:00"
days = "lun-vie"
agent = "claude"
message = "hola"
mode = "oneshot"

[[schedule]]
name = "segunda"
at = "09:00"
mode = "pane"
cwd = "~/proyecto"
"#;
        let cfg: Config = toml::from_str(text).unwrap();
        assert_eq!(cfg.schedule.len(), 2);
        assert_eq!(cfg.schedule[0].plan().unwrap().days, [true, true, true, true, true, false, false]);
        assert!(cfg.schedule[1].is_pane());
        assert_eq!(cfg.schedule[1].days, "todos");
        assert!(cfg.schedule[1].enabled);
        assert_eq!(cfg.schedule_view.workday(), Some((8 * 3600, 17 * 3600)));
        assert_eq!(cfg.schedule_view.grace_mins, 5);
        assert_eq!(cfg.schedule_view.window_hours, 5.0);
        assert_eq!(cfg.awake.mode, "auto");
        assert!(cfg.awake.display);
    }

    #[test]
    fn cheapest_claude_command() {
        let e = Entry { message: "hola".into(), ..Default::default() };
        let inv = invocation(&e).unwrap();
        assert_eq!(inv.program, "claude");
        assert_eq!(&inv.args[..4], ["-p", "hola", "--model", "haiku"]);
        assert!(inv.args.windows(2).any(|w| w[0] == "--tools" && w[1].is_empty()));
        assert!(inv.args.iter().any(|a| a == "--no-session-persistence"));
        let custom = Entry { command: "echo {message}".into(), message: "it's".into(), ..Default::default() };
        let inv = invocation(&custom).unwrap();
        assert!(inv.args.last().unwrap().starts_with("echo "));
        assert!(invocation(&Entry { agent: "agy".into(), ..Default::default() }).is_err());
    }

    #[test]
    fn output_tail_is_short_and_masked() {
        let text = format!("uno\n\ndos\ntres\ncuatro\ncinco\nseis\nsiete\nclave ghp_{}\n", "a".repeat(36));
        let out = tail_output(&text);
        assert_eq!(out.lines().count(), OUT_LINES);
        assert!(!out.contains("uno"));
        assert!(!out.contains(&"a".repeat(36)));
    }
}
