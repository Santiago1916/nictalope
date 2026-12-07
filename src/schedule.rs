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
use std::sync::mpsc::{self, Sender};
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
    /// Nombre para mostrar: el `name`, o el agente y la hora con lo que la distingue (perfil, carpeta,
    /// modo). No identifica a la entrada: dos pueden mostrarse igual; para eso está `id()`.
    pub fn key(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let mut k = format!("{} {}", self.who(), self.at.trim());
        if !self.profile.trim().is_empty() {
            k.push_str(&format!(" · {}", self.profile.trim()));
        }
        let cwd = self.cwd.trim();
        if !cwd.is_empty() && cwd != "~" {
            k.push_str(&format!(" · {}", crate::metrics::short_name(cwd)));
        }
        if self.is_pane() {
            k.push_str(" · pane");
        }
        k
    }

    /// Todo lo que define a la entrada (cuándo, quién, dónde, cómo y qué), normalizado.
    fn identity(&self) -> String {
        let trim = |s: &str| s.trim().to_string();
        let at = parse_time(&self.at).map(|s| s.to_string()).unwrap_or_else(|| trim(&self.at));
        let days = parse_days(&self.days).map(|d| format!("{d:?}")).unwrap_or_else(|| trim(&self.days));
        let cwd = if self.cwd.trim().is_empty() { "~".to_string() } else { trim(&self.cwd) };
        let mode = if self.is_pane() { "pane" } else { "oneshot" };
        [
            trim(&self.name),
            at,
            days,
            self.agent.trim().to_lowercase(),
            trim(&self.profile),
            mode.to_string(),
            cwd,
            trim(&self.command),
            trim(&self.model),
            trim(&self.message),
        ]
        .join("\u{1f}")
    }

    /// Identificador estable (12 hex) derivado de todo lo que define a la entrada: es la llave del
    /// registro y del programador. Dos `claude` a las 04:00 con perfiles distintos son dos entradas;
    /// solo las iguales en todo comparten id (y se avisa: dispararían una sola vez).
    pub fn id(&self) -> String {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(self.identity().as_bytes());
        digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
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

/// Avisos de la lista: entradas repetidas de verdad (iguales en todo), que dispararían una sola vez.
pub fn duplicate_warnings(entries: &[Entry]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        match seen.get(&e.id()) {
            Some(first) => out
                .push(tf("sched.duplicate", &[("name", &e.key()), ("a", &(first + 1).to_string()), ("b", &(i + 1).to_string())])),
            None => {
                seen.insert(e.id(), i);
            }
        }
    }
    out
}

/// La entrada que responde a `name` (su id, el comienzo del id desde 4 caracteres, su `name` o su
/// nombre para mostrar). Si responden varias distintas, es un error que las lista con su id.
pub fn find<'a>(entries: &'a [Entry], name: &str) -> Result<&'a Entry, String> {
    let name = name.trim();
    if let Some(e) = entries.iter().find(|e| e.id() == name) {
        return Ok(e);
    }
    let mut hits: Vec<&Entry> = Vec::new();
    for e in entries {
        let by_id = name.len() >= 4 && e.id().starts_with(name);
        if (by_id || e.name.trim() == name || e.key() == name) && !hits.iter().any(|h| h.id() == e.id()) {
            hits.push(e);
        }
    }
    match hits.as_slice() {
        [] => Err(tf("sched.cli_unknown", &[("name", name)])),
        [e] => Ok(e),
        many => {
            let list: Vec<String> = many
                .iter()
                .map(|e| {
                    let profile = if e.profile.trim().is_empty() { String::new() } else { format!(" · {}", e.profile.trim()) };
                    format!("  {}  {} {} · {} · {}{profile} · {}", e.id(), e.days, e.at, e.who(), e.mode, e.cwd)
                })
                .collect();
            Err(format!("{}\n{}", tf("sched.cli_ambiguous", &[("name", name)]), list.join("\n")))
        }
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

/// Vuelve a leer la zona horaria del sistema: sin esto, `localtime_r` de glibc no ve un cambio de
/// zona (viaje, `timedatectl set-timezone`) hasta reiniciar la app. El programador lo llama una vez por vuelta.
fn refresh_tz() {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn tzset();
        }
        // Seguro: sin argumentos; glibc y la libc de macOS lo protegen con su propio candado.
        unsafe { tzset() };
    }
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
    /// `Entry::id()` de la entrada: la llave con la que el programador sabe qué ya atendió.
    #[serde(default)]
    pub id: String,
    /// Nombre para mostrar.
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
    crate::paths::data_dir().join("schedule-log.jsonl")
}

/// Candado de instancia única del programador: solo la app que lo tiene dispara.
fn instance_lock_path() -> PathBuf {
    crate::paths::data_dir().join("schedule.lock")
}

pub fn append(rec: &Record) {
    append_to(&log_path(), rec);
}

/// Agrega una línea al registro. La app y `nictalope schedule run` pueden escribir a la vez: cada
/// escritura toma el candado del registro (`schedule-log.lock`), y el recorte (reescribirlo con las
/// últimas `LOG_KEEP` líneas) se hace solo con ese candado tomado. El archivo es privado (0600):
/// trae salidas de los agentes.
fn append_to(path: &std::path::Path, rec: &Record) {
    let Ok(line) = serde_json::to_string(rec) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path.with_extension("lock"));
    // Se suelta al cerrarse el archivo (al salir de la función). Sin candado (FS raro), se escribe igual.
    let _held = lock.as_ref().ok().map(|f| f.lock());
    if std::fs::metadata(path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        let keep = read_log_from(path, LOG_KEEP);
        let text: String = keep.iter().filter_map(|r| serde_json::to_string(r).ok()).map(|l| l + "\n").collect();
        crate::state::write_private(path, &text);
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(0o600);
        // Los registros de antes quedaron 0644.
        if std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
    if let Ok(mut f) = opts.open(path) {
        // Una sola escritura por línea (O_APPEND la deja entera al final).
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

/// Las últimas `limit` líneas del registro, de la más vieja a la más nueva.
pub fn read_log(limit: usize) -> Vec<Record> {
    read_log_from(&log_path(), limit)
}

fn read_log_from(path: &std::path::Path, limit: usize) -> Vec<Record> {
    use std::io::{Seek, SeekFrom};
    if limit == 0 {
        return Vec::new();
    }
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    // Para la vista (`limit` chico, p. ej. 12) basta con leer el tramo final en vez de todo el archivo.
    let tail_window = if limit < 1024 { (limit as u64).saturating_mul(1024).max(16 * 1024) } else { len };
    if len > tail_window && f.seek(SeekFrom::Start(len - tail_window)).is_ok() {
        let mut buf = Vec::with_capacity(tail_window as usize);
        if f.read_to_end(&mut buf).is_ok() {
            let start = buf.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
            let tail: Vec<Record> =
                String::from_utf8_lossy(&buf[start..]).lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            if tail.len() >= limit {
                let skip = tail.len() - limit;
                return tail.into_iter().skip(skip).collect();
            }
        }
        let _ = f.seek(SeekFrom::Start(0));
    }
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

/// Lo que queda de la salida: las últimas líneas no vacías, cortas, sin secretos y con la carpeta
/// personal como `~` (el stderr de los agentes trae rutas de tus settings).
pub fn tail_output(text: &str) -> String {
    let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned());
    tail_output_home(text, home.as_deref())
}

fn tail_output_home(text: &str, home: Option<&str>) -> String {
    let home = home.map(|h| h.trim_end_matches(['/', '\\'])).filter(|h| h.len() > 1);
    let lines: Vec<String> = text
        .lines()
        .map(strip_ansi)
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let l = match home {
                Some(h) => l.replace(h, "~"),
                None => l,
            };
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
    /// Windows: la línea de `cmd` tal cual (`raw_arg`), porque `cmd /C` no entiende el citado de MSVC.
    pub raw: Option<String>,
}

/// Una palabra para `sh -c`: entre comillas simples.
fn posix_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Una palabra para `cmd /S /C "…"` (el mismo citado que usa la biblioteca estándar de Rust para los
/// .bat): entre comillas dobles, con las comillas dobladas (`""`: cmd no sale del entrecomillado y los
/// programas de MSVC lo leen como una comilla), las barras antes de una comilla o del final dobladas,
/// `%` neutralizado con `%%cd:~,%` (la variable `cd` recortada a nada) y sin saltos de línea (cmd corta
/// el comando ahí). `!` no se expande porque se corre con `/V:OFF`.
fn cmd_quote(s: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in s.chars() {
        match c {
            '\\' => {
                slashes += 1;
                out.push('\\');
            }
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push_str("\"\"");
                slashes = 0;
            }
            '%' => {
                out.push_str("%%cd:~,%");
                slashes = 0;
            }
            '\r' | '\n' => {
                out.push(' ');
                slashes = 0;
            }
            c => {
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// El comando propio en el shell del sistema, con `{message}` reemplazado por el mensaje citado.
fn shell_invocation(command: &str, msg: &str, windows: bool) -> Invocation {
    if windows {
        let cmd = command.replace("{message}", &cmd_quote(msg));
        // /S: cmd quita la primera y la última comilla y corre lo de adentro tal cual.
        Invocation { program: "cmd".into(), args: Vec::new(), raw: Some(format!("/D /V:OFF /S /C \"{cmd}\"")) }
    } else {
        let cmd = command.replace("{message}", &posix_quote(msg));
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        Invocation { program: shell, args: vec!["-l".into(), "-c".into(), cmd], raw: None }
    }
}

/// El comando más barato que cuenta como uso: en Claude, `-p` con un modelo chico, sin
/// herramientas, sin MCP, sin skills y sin guardar la sesión. El mensaje va después de `--` (o como
/// `--prompt=…`) para que uno que empiece con `-` no se tome como opción.
pub fn invocation(e: &Entry) -> Result<Invocation, String> {
    let msg = if e.message.trim().is_empty() { "hola".to_string() } else { e.message.trim().to_string() };
    if !e.command.trim().is_empty() {
        return Ok(shell_invocation(&e.command, &msg, cfg!(windows)));
    }
    let agent = e.agent.trim().to_lowercase();
    let model = e.model.trim();
    let s = |v: &str| v.to_string();
    let mut args = Vec::new();
    match agent.as_str() {
        "claude" => {
            // `-p` es una bandera (--print); el mensaje es el argumento posicional.
            args.extend([s("-p"), s("--model"), s(if model.is_empty() { "haiku" } else { model })]);
            args.extend([s("--tools"), s(""), s("--strict-mcp-config"), s("--no-session-persistence")]);
            args.extend([s("--disable-slash-commands"), s("--"), msg]);
        }
        "codex" => {
            args.extend([s("exec"), s("--skip-git-repo-check")]);
            if !model.is_empty() {
                args.extend([s("-m"), s(model)]);
            }
            args.extend([s("--"), msg]);
        }
        "gemini" => {
            if !model.is_empty() {
                args.extend([s("-m"), s(model)]);
            }
            // `-p` lleva el texto como valor: con `=` no se confunde con una opción.
            args.push(format!("--prompt={msg}"));
        }
        "opencode" => {
            args.push(s("run"));
            if !model.is_empty() {
                args.extend([s("-m"), s(model)]);
            }
            args.extend([s("--"), msg]);
        }
        _ => return Err(tf("sched.no_oneshot", &[("agent", &e.agent)])),
    }
    Ok(Invocation { program: agent, args, raw: None })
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
/// Lo último de cada salida que se guarda en memoria (el registro solo usa las últimas líneas).
const OUT_KEEP_BYTES: usize = 64 * 1024;
/// Tras terminar el proceso, cuánto se espera a que se cierre su salida (un nieto puede tenerla abierta).
const READ_GRACE: Duration = Duration::from_secs(2);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Lee una salida en un hilo y la entrega por un canal (con lo último, hasta `OUT_KEEP_BYTES`): quien
/// espera puede rendirse con `recv_timeout` sin quedar colgado de un nieto que no la cierra.
fn reader(r: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new().name("nictalope-oneshot-out".into()).spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = r {
            let mut chunk = [0u8; 8192];
            loop {
                match r.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.len() > 2 * OUT_KEEP_BYTES {
                            buf.drain(..buf.len() - OUT_KEEP_BYTES);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        }
        let _ = tx.send(buf);
    });
    rx
}

/// Mata al proceso y a todo lo que lanzó: en Unix, su grupo de procesos (lo creó `process_group(0)`);
/// en Windows, su árbol con `taskkill /T` (solo alcanza a los que siguen colgando del proceso).
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    // Seguro: `kill` con el id del grupo que se creó para este hijo.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Lo que quedó en el grupo de un proceso que ya terminó (un nieto con la salida abierta).
fn kill_leftovers(pid: u32) {
    #[cfg(unix)]
    // Seguro: el grupo lo creó `process_group(0)` para este hijo; si ya no existe, `kill` falla sin más.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Corre el `oneshot` de la entrada con el perfil que toca (su `CLAUDE_CONFIG_DIR`), hasta `timeout`.
/// Va en su propio grupo de procesos: al vencer el tiempo se corta todo lo que lanzó (no solo el
/// shell), y si un nieto deja la salida abierta no se lo espera para siempre.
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
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
        if let Some(raw) = &inv.raw {
            cmd.raw_arg(raw);
        }
    }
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
    let pid = child.id();
    let out_rx = reader(child.stdout.take());
    let err_rx = reader(child.stderr.take());
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                kill_tree(&mut child);
                break None;
            }
        }
    };
    let take =
        |rx: &mpsc::Receiver<Vec<u8>>, until: Instant| rx.recv_timeout(until.saturating_duration_since(Instant::now())).ok();
    let until = Instant::now() + READ_GRACE;
    let (mut so, mut se) = (take(&out_rx, until), take(&err_rx, until));
    if so.is_none() || se.is_none() {
        // Terminó, pero algo de su grupo sigue con la salida abierta: se corta y se usa lo que haya.
        kill_leftovers(pid);
        let until = Instant::now() + Duration::from_millis(500);
        so = so.or_else(|| take(&out_rx, until));
        se = se.or_else(|| take(&err_rx, until));
    }
    let text = |b: Option<Vec<u8>>| String::from_utf8_lossy(&b.unwrap_or_default()).into_owned();
    let (stdout, stderr) = (text(so), text(se));
    let ok = status.is_some_and(|s| s.success());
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

/// Pedido para la app: mandar el mensaje de una entrada `mode = "pane"` a un panel nuevo. La app
/// anota el resultado con `Scheduler::note` cuando lo escribió (o cuando se rindió).
#[derive(Clone, Debug)]
pub struct PaneRequest {
    pub entry: Entry,
    pub slot: Option<i64>,
    pub kind: String,
}

/// Lo que la vista necesita saber de cada entrada.
#[derive(Clone, Debug)]
pub struct EntryView {
    pub id: String,
    pub entry: Entry,
    pub plan: Result<Plan, String>,
    pub next: Option<i64>,
    pub last: Option<Record>,
    pub running: bool,
}

struct State {
    cfg: Config,
    /// Última hora programada atendida de cada entrada (por su id).
    handled: HashMap<String, i64>,
    last: HashMap<String, Record>,
    running: HashSet<String>,
    /// Candado de instancia única: con varias ventanas de nictalope abiertas, solo dispara la que lo
    /// tiene; las demás releen el registro para mostrar lo que pasó y lo toman si esa se cierra.
    lock: Option<std::fs::File>,
    /// Tamaño del registro la última vez que se leyó.
    log_len: u64,
    quit: bool,
}

impl State {
    fn apply_record(&mut self, r: Record) {
        if r.id.is_empty() {
            return;
        }
        if let Some(s) = r.slot {
            let h = self.handled.entry(r.id.clone()).or_insert(s);
            *h = (*h).max(s);
        }
        self.last.insert(r.id.clone(), r);
    }

    /// Lee desde `self.log_len` si el registro solo creció; si se compactó (`len < log_len`), relee entero.
    fn load_log(&mut self) {
        use std::io::{Seek, SeekFrom};
        let path = log_path();
        let Ok(mut f) = std::fs::File::open(&path) else {
            self.handled.clear();
            self.last.clear();
            self.log_len = 0;
            return;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.log_len || self.log_len == 0 {
            self.handled.clear();
            self.last.clear();
            self.log_len = 0;
        }
        if len == self.log_len || f.seek(SeekFrom::Start(self.log_len)).is_err() {
            return;
        }
        let mut reader = std::io::BufReader::new(f.take(len - self.log_len));
        let mut line = String::new();
        loop {
            line.clear();
            let Ok(n) = reader.read_line(&mut line) else { break };
            if n == 0 || !line.ends_with('\n') {
                break;
            }
            self.log_len += n as u64;
            if let Ok(r) = serde_json::from_str::<Record>(&line) {
                self.apply_record(r);
            }
        }
    }
}

fn log_len() -> u64 {
    std::fs::metadata(log_path()).map(|m| m.len()).unwrap_or(0)
}

/// Toma el candado de instancia sin esperar (`flock` en Unix, `LockFileEx` en Windows); se suelta al
/// cerrar el archivo, también si la app muere.
fn try_instance_lock(path: &std::path::Path) -> Option<std::fs::File> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
    f.try_lock().ok().map(|_| f)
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
        let mut state = State {
            cfg: cfg.clone(),
            handled: HashMap::new(),
            last: HashMap::new(),
            running: HashSet::new(),
            lock: None,
            log_len: 0,
            quit: false,
        };
        state.load_log();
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

    /// Avisos de la config actual (entradas repetidas).
    pub fn warnings(&self) -> Vec<String> {
        duplicate_warnings(&self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).cfg.schedule)
    }

    /// Esta instancia es la que dispara (tiene el candado de instancia).
    pub fn is_leader(&self) -> bool {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).lock.is_some()
    }

    /// «Probar ahora»: la corre ya, sin tocar su próxima hora.
    pub fn run_now(&self, id: &str) {
        let st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = st.cfg.schedule.iter().find(|e| e.id() == id).cloned() else { return };
        drop(st);
        launch(&self.shared, e, None, "manual");
    }

    /// La app cuenta qué pasó con un pedido `pane` (escrito en el panel nuevo, o no).
    pub fn note(&self, req: &PaneRequest, ok: bool, out: String) {
        record(&self.shared, &req.entry, req.slot, &req.kind, Outcome { ok, code: None, out, ms: 0 });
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
                let id = e.id();
                EntryView { entry: e.clone(), plan, next, last: st.last.get(&id).cloned(), running: st.running.contains(&id), id }
            })
            .collect()
    }

    pub fn shutdown(&self) {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner()).quit = true;
        self.shared.wake.notify_all();
    }
}

fn skipped_record(now: i64, e: &Entry, slot: i64, why: &str) -> Record {
    Record {
        ts: now,
        id: e.id(),
        name: e.key(),
        slot: Some(slot),
        kind: "skipped".into(),
        ok: false,
        code: None,
        out: why.into(),
        ms: 0,
    }
}

fn run_loop(shared: Arc<Shared>) {
    let lock_path = instance_lock_path();
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if st.quit {
            st.lock = None;
            return;
        }
        refresh_tz();
        let now = now();
        if st.lock.is_none() {
            if let Some(f) = try_instance_lock(&lock_path) {
                st.lock = Some(f);
                // Lo que disparó la otra instancia mientras esta esperaba.
                st.load_log();
            } else if log_len() != st.log_len {
                st.load_log();
                shared.version.fetch_add(1, Ordering::Relaxed);
                (shared.repaint)();
            }
        }
        let leader = st.lock.is_some();
        let grace = st.cfg.schedule_view.grace_mins as i64 * 60;
        let horizon = (st.cfg.awake.auto_hours.max(0.0) * 3600.0) as i64;
        let mut upcoming = !st.running.is_empty();
        let mut fire = Vec::new();
        let mut skipped: Vec<(Record, String)> = Vec::new();
        let mut seen = HashSet::new();
        for e in st.cfg.schedule.clone().iter().filter(|e| e.enabled) {
            let Ok(plan) = e.plan() else { continue };
            let id = e.id();
            // Repetida de verdad (igual en todo): se avisó al cargar y se dispara una vez.
            if !seen.insert(id.clone()) {
                continue;
            }
            upcoming |= next_run(&plan, now, &offset).is_some_and(|n| n - now <= horizon);
            if !leader {
                continue;
            }
            match due(&plan, st.handled.get(&id).copied(), now, grace, &offset) {
                Due::Fire(s) => {
                    st.handled.insert(id.clone(), s);
                    if st.running.contains(&id) {
                        let rec = skipped_record(now, e, s, t("sched.skipped_running"));
                        st.last.insert(id, rec.clone());
                        skipped.push((rec, tf("sched.notify_skipped_running", &[("name", &e.key())])));
                    } else {
                        fire.push((e.clone(), s));
                    }
                }
                Due::Skip(s) => {
                    st.handled.insert(id.clone(), s);
                    let rec = skipped_record(now, e, s, t("sched.skipped_why"));
                    st.last.insert(id, rec.clone());
                    skipped.push((rec, tf("sched.notify_skipped", &[("name", &e.key())])));
                }
                Due::Seed(s) => {
                    st.handled.insert(id, s);
                }
                Due::Nothing => {}
            }
        }
        shared.upcoming.store(upcoming || !fire.is_empty(), Ordering::Relaxed);
        drop(st);
        for (rec, body) in skipped {
            append(&rec);
            shared.version.fetch_add(1, Ordering::Relaxed);
            crate::platform::notify(crate::notice::Kind::Info, None, t("sched.notify_title"), &body);
            (shared.repaint)();
        }
        for (e, s) in fire {
            launch(&shared, e, Some(s), "fired");
        }
        st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        st = shared.wake.wait_timeout(st, TICK).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
    }
}

/// Anota cómo terminó una ejecución: registro, estado, aviso.
fn record(shared: &Shared, e: &Entry, slot: Option<i64>, kind: &str, o: Outcome) {
    let (id, key) = (e.id(), e.key());
    let rec = Record {
        ts: now(),
        id: id.clone(),
        name: key.clone(),
        slot,
        kind: kind.into(),
        ok: o.ok,
        code: o.code,
        out: o.out,
        ms: o.ms,
    };
    append(&rec);
    let kind = if rec.ok { crate::notice::Kind::Done } else { crate::notice::Kind::Error };
    let body = if rec.ok {
        tf("sched.notify_ok", &[("name", &key)])
    } else {
        tf("sched.notify_failed", &[("name", &key), ("code", &rec.code.map(|c| c.to_string()).unwrap_or("-".into()))])
    };
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    st.running.remove(&id);
    st.last.insert(id, rec);
    drop(st);
    shared.version.fetch_add(1, Ordering::Relaxed);
    crate::platform::notify(kind, None, t("sched.notify_title"), &body);
    (shared.repaint)();
}

/// Dispara una entrada: los `pane` van a la app; los `oneshot`, a un hilo propio.
fn launch(shared: &Arc<Shared>, e: Entry, slot: Option<i64>, kind: &str) {
    if e.is_pane() {
        let req = PaneRequest { entry: e.clone(), slot, kind: kind.to_string() };
        if shared.pane_tx.send(req).is_err() {
            record(shared, &e, slot, kind, Outcome { ok: false, code: None, out: t("sched.no_app").into(), ms: 0 });
        }
        (shared.repaint)();
        return;
    }
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if !st.running.insert(e.id()) {
        return;
    }
    let cfg = st.cfg.clone();
    drop(st);
    shared.version.fetch_add(1, Ordering::Relaxed);
    (shared.repaint)();
    let timeout = Duration::from_secs(cfg.schedule_view.timeout_secs.max(5));
    let (shared, kind) = (shared.clone(), kind.to_string());
    let _ = std::thread::Builder::new().name("nictalope-oneshot".into()).spawn(move || {
        let o = run_oneshot(&e, &cfg, timeout);
        record(&shared, &e, slot, &kind, o);
    });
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
            for w in duplicate_warnings(&cfg.schedule) {
                eprintln!("⚠ {w}");
            }
            let log = read_log(usize::MAX);
            for e in &cfg.schedule {
                let (key, id) = (e.key(), e.id());
                let next = match e.plan() {
                    Err(err) => format!("✗ {err}"),
                    Ok(_) if !e.enabled => t("sched.disabled").to_string(),
                    Ok(p) => next_run(&p, now, &offset)
                        .map(|n| format!("{} ({})", fmt_when(n, now), tf("sched.in", &[("t", &fmt_span(n - now))])))
                        .unwrap_or_default(),
                };
                let last = log.iter().rev().find(|r| r.id == id).map(record_line).unwrap_or_else(|| "—".into());
                println!("{id}\t{key}\t{} {}\t{} · {}\t{next}\t{last}", e.days, e.at, e.who(), e.mode);
            }
            0
        }
        (Some("run"), Some(name)) => {
            let e = match find(&cfg.schedule, name) {
                Ok(e) => e,
                Err(err) => {
                    eprintln!("✗ {err}");
                    return 2;
                }
            };
            if e.is_pane() {
                eprintln!("✗ {}", t("sched.cli_pane"));
                return 2;
            }
            let o = run_oneshot(e, &cfg, Duration::from_secs(cfg.schedule_view.timeout_secs.max(5)));
            let rec = Record {
                ts: now,
                id: e.id(),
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
            eprintln!("uso: nictalope schedule list | schedule run <nombre o id>");
            2
        }
    }
}

/// "✓ hoy 04:00 · exit 0 · 3,2 s".
pub fn record_line(r: &Record) -> String {
    let now = now();
    let when = fmt_when(r.slot.unwrap_or(r.ts), now);
    match r.kind.as_str() {
        // El porqué va en `out` (app cerrada, seguía corriendo…).
        "skipped" if !r.out.trim().is_empty() => format!("↷ {when} · {}", r.out.trim()),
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
        assert_eq!(&inv.args[..3], ["-p", "--model", "haiku"]);
        assert!(inv.args.windows(2).any(|w| w[0] == "--tools" && w[1].is_empty()));
        assert!(inv.args.iter().any(|a| a == "--no-session-persistence"));
        assert_eq!(&inv.args[inv.args.len() - 2..], ["--", "hola"]);
        let custom = Entry { command: "echo {message}".into(), message: "it's".into(), ..Default::default() };
        let inv = invocation(&custom).unwrap();
        // En Windows el comando va entero en `raw` (para `raw_arg`); en Unix, como último argumento de `sh -c`.
        let line = inv.raw.clone().or_else(|| inv.args.last().cloned()).unwrap();
        assert!(line.contains("echo "), "{line}");
        assert!(invocation(&Entry { agent: "agy".into(), ..Default::default() }).is_err());
    }

    /// Un mensaje que empieza con `-` va después de `--` (o pegado a `--prompt=`): no es una opción.
    #[test]
    fn dash_messages_are_not_options() {
        for agent in ["claude", "codex", "opencode"] {
            let e = Entry { agent: agent.into(), message: "--help".into(), ..Default::default() };
            let args = invocation(&e).unwrap().args;
            assert_eq!(&args[args.len() - 2..], ["--", "--help"], "{agent}");
        }
        let e = Entry { agent: "gemini".into(), message: "-x".into(), ..Default::default() };
        assert_eq!(invocation(&e).unwrap().args.last().unwrap(), "--prompt=-x");
    }

    /// `cmd /C` no entiende `\"`: comillas dobladas, `%` neutralizado, barras finales dobladas y la línea
    /// cruda con `/S` (se pasa con `raw_arg`).
    #[test]
    fn windows_command_quoting() {
        assert_eq!(cmd_quote(r#"di "hola" al 100% & sal"#), r#""di ""hola"" al 100%%cd:~,% & sal""#);
        assert_eq!(cmd_quote(r"C:\dir\"), r#""C:\dir\\""#);
        assert_eq!(cmd_quote("a\nb"), "\"a b\"");
        let inv = shell_invocation("echo {message}", "it's \"x\"", true);
        assert_eq!(inv.program, "cmd");
        assert!(inv.args.is_empty());
        assert_eq!(inv.raw.as_deref(), Some(r#"/D /V:OFF /S /C "echo "it's ""x"""""#));
        let inv = shell_invocation("echo {message}", "it's", false);
        assert_eq!(inv.args.last().unwrap(), r"echo 'it'\''s'");
    }

    /// Dos `claude` a las 04:00 con perfiles distintos son dos entradas (cada una dispara); solo las
    /// iguales en todo comparten id, y se avisa.
    #[test]
    fn entries_are_keyed_by_everything() {
        let a = Entry { profile: "trabajo".into(), ..Default::default() };
        let b = Entry { profile: "personal".into(), ..Default::default() };
        assert_ne!(a.id(), b.id());
        assert_ne!(a.key(), b.key());
        assert_eq!(a.id().len(), 12);
        // Cambia la carpeta, el modo o el comando: otra entrada.
        for c in [
            Entry { cwd: "~/x".into(), ..a.clone() },
            Entry { mode: "pane".into(), ..a.clone() },
            Entry { command: "cat".into(), ..a.clone() },
        ] {
            assert_ne!(c.id(), a.id());
        }
        // Iguales salvo por espacios o la forma de escribir la hora/los días: la misma.
        let same = Entry { at: "4:00".into(), days: "all".into(), profile: " trabajo ".into(), ..Default::default() };
        assert_eq!(same.id(), a.id());
        assert!(duplicate_warnings(&[a.clone(), b.clone()]).is_empty());
        let w = duplicate_warnings(&[a.clone(), b.clone(), same]);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains('1') && w[0].contains('3'), "{}", w[0]);
    }

    /// `schedule run <nombre>` falla claro si el nombre corresponde a varias; el id las distingue.
    #[test]
    fn find_by_name_or_id() {
        let a = Entry { name: "ventana".into(), profile: "trabajo".into(), ..Default::default() };
        let b = Entry { name: "ventana".into(), profile: "personal".into(), ..Default::default() };
        let c = Entry { name: "otra".into(), ..Default::default() };
        let list = vec![a.clone(), b.clone(), c.clone()];
        let err = find(&list, "ventana").unwrap_err();
        assert!(err.contains(&a.id()) && err.contains(&b.id()), "{err}");
        assert_eq!(find(&list, &b.id()).unwrap(), &b);
        assert_eq!(find(&list, &a.id()[..6]).unwrap(), &a);
        assert_eq!(find(&list, "otra").unwrap(), &c);
        assert!(find(&list, "nada").is_err());
        // Repetidas de verdad no son ambiguas: es la misma.
        assert_eq!(find(&[c.clone(), c.clone()], "otra").unwrap(), &c);
    }

    #[test]
    fn output_hides_the_home_folder() {
        let out = tail_output_home("warn: /Users/ana/.claude/settings.json: regla\nok", Some("/Users/ana"));
        assert!(out.contains("~/.claude/settings.json"), "{out}");
        assert!(!out.contains("/Users/ana"));
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nictalope-sched-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// La app y `schedule run` escriben a la vez: ninguna línea se pisa y el archivo es privado.
    #[test]
    fn concurrent_appends_keep_every_line() {
        let dir = temp_dir("log");
        let path = dir.join("schedule-log.jsonl");
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        let rec = Record {
                            ts: i,
                            id: format!("t{t}"),
                            name: "x".repeat(300),
                            slot: None,
                            kind: "manual".into(),
                            ok: true,
                            code: Some(0),
                            out: String::new(),
                            ms: 0,
                        };
                        append_to(&path, &rec);
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(read_log_from(&path, usize::MAX).len(), 200);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Con dos instancias abiertas, solo una toma el candado del programador.
    #[test]
    fn one_instance_fires() {
        let dir = temp_dir("lock");
        let path = dir.join("schedule.lock");
        let first = try_instance_lock(&path);
        assert!(first.is_some());
        assert!(try_instance_lock(&path).is_none());
        drop(first);
        // Otro test puede estar lanzando un proceso: entre el fork y el exec, el hijo comparte el
        // archivo (y su candado) un instante. Se reintenta un poco.
        let until = Instant::now() + Duration::from_secs(2);
        let mut again = try_instance_lock(&path);
        while again.is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            again = try_instance_lock(&path);
        }
        assert!(again.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Unix: un `oneshot` que deja un nieto colgado se corta al vencer el tiempo (con el nieto), y uno
    /// que termina dejando un nieto con la salida abierta no queda esperándolo.
    #[cfg(unix)]
    #[test]
    fn hung_oneshot_is_cut_with_its_grandchildren() {
        let dir = temp_dir("hang");
        let pidfile = dir.join("pid");
        let cfg = Config::default();
        let gone = |pid: i32| {
            // El nieto muerto queda zombi hasta que lo recoja init: se le da un momento.
            let until = Instant::now() + Duration::from_secs(3);
            // Seguro: solo pregunta si el proceso existe.
            while unsafe { libc::kill(pid, 0) } == 0 {
                if Instant::now() > until {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            true
        };
        let hung =
            Entry { command: format!("sh -c 'sleep 600 & echo $! > {}; sleep 600'", pidfile.display()), ..Default::default() };
        let timeout = Duration::from_secs(4);
        let started = Instant::now();
        let o = run_oneshot(&hung, &cfg, timeout);
        assert!(started.elapsed() < timeout + READ_GRACE + Duration::from_secs(2), "{:?}", started.elapsed());
        assert!(!o.ok);
        assert!(o.out.contains(&timeout.as_secs().to_string()), "{}", o.out);
        let pid: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        assert!(gone(pid), "el nieto {pid} sigue vivo");

        let _ = std::fs::remove_file(&pidfile);
        let detached =
            Entry { command: format!("sh -c 'sleep 600 & echo $! > {}; echo listo'", pidfile.display()), ..Default::default() };
        let started = Instant::now();
        let o = run_oneshot(&detached, &cfg, Duration::from_secs(60));
        assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
        assert!(o.ok, "{}", o.out);
        assert!(o.out.contains("listo"), "{}", o.out);
        let pid: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        assert!(gone(pid), "el nieto {pid} sigue vivo");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn output_tail_is_short_and_masked() {
        let text = format!("uno\n\ndos\ntres\ncuatro\ncinco\nseis\nsiete\nclave ghp_{}\n", "a".repeat(36));
        let out = tail_output(&text);
        assert_eq!(out.lines().count(), OUT_LINES);
        assert!(!out.contains("uno"));
        assert!(!out.contains(&"a".repeat(36)));
    }

    #[test]
    fn read_log_tail_returns_exact_last_records_from_large_file() {
        let path = std::env::temp_dir().join(format!("nictalope-schedlog-{}", uuid::Uuid::new_v4().simple()));
        let mut raw = String::new();
        for i in 0..400 {
            let rec = Record {
                ts: 1_700_000_000 + i,
                id: format!("job-{i}"),
                name: "daily".into(),
                slot: Some(i),
                kind: "fired".into(),
                ok: true,
                code: Some(0),
                out: "ok ".repeat(40),
                ms: 10,
            };
            raw.push_str(&serde_json::to_string(&rec).unwrap());
            raw.push('\n');
        }
        std::fs::write(&path, raw).unwrap();
        let last = read_log_from(&path, 12);
        assert_eq!(last.len(), 12);
        assert_eq!(last.first().unwrap().id, "job-388");
        assert_eq!(last.last().unwrap().id, "job-399");
        let _ = std::fs::remove_file(&path);
    }
}
