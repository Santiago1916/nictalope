//! Grabación de un panel en asciicast v3 (https://docs.asciinema.org/manual/asciicast/v3/), que
//! reproducen asciinema CLI 3.0 y asciinema-player 3.10 en adelante.
//!
//! El lector del PTY se envuelve en [`RecPty`]: cada lectura pasa intacta a alacritty y, si el
//! panel está grabando, se copia a un hilo escritor con buffer. Se graba la **salida** con sus
//! tiempos (`"o"`), los cambios de tamaño (`"r"`), los **marcadores** (`"m"`) que pone la app con
//! los eventos de los hooks del agente (cada prompt, permiso, subagente, compactación y fin de
//! turno: capítulos para saltar en el reproductor) y la salida del proceso (`"x"`); la entrada
//! del usuario (`"i"`) solo si se activa `[recording] input = true`, porque puede llevar
//! contraseñas o tokens.
//!
//! En v3 cada evento lleva el tiempo desde el anterior (no desde el inicio), redondeado a
//! milisegundos sin que el error de redondeo se acumule (ver [`Clock`]).
//!
//! Cada línea del archivo es un JSON completo y el hilo vacía el buffer cada medio segundo, así que
//! aunque nictalope se cierre de golpe el `.cast` queda válido hasta el último evento escrito.

use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite};
use polling::{Event, PollMode, Poller};
use serde::Deserialize;

/// `[recording]` en config.toml.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct RecordingConfig {
    /// Carpeta de los `.cast` (vacío = ~/Movies/nictalope, ~/Videos/nictalope o %USERPROFILE%\Videos\nictalope).
    pub dir: Option<String>,
    /// Grabar también lo que tecleas (apagado: puede llevar secretos).
    pub input: bool,
    /// Carpeta de las tarjetas para compartir (vacío = ~/Pictures/nictalope o la de imágenes del sistema).
    pub share_dir: Option<String>,
}

impl RecordingConfig {
    /// Carpeta donde se guardan las grabaciones.
    pub fn folder(&self) -> PathBuf {
        match self.dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => expand_home(d),
            None => default_dir(),
        }
    }

    /// Carpeta donde se guardan las tarjetas PNG.
    pub fn share_folder(&self) -> PathBuf {
        match self.share_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            Some(d) => expand_home(d),
            None => crate::share::default_dir(),
        }
    }
}

/// Carpeta de videos del sistema + `nictalope`.
pub fn default_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let videos = dirs::video_dir().unwrap_or_else(|| home.join(if cfg!(target_os = "macos") { "Movies" } else { "Videos" }));
    videos.join("nictalope")
}

fn expand_home(p: &str) -> PathBuf {
    match p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None if p == "~" => dirs::home_dir().unwrap_or_default(),
        None => PathBuf::from(p),
    }
}

/// Encabezado del archivo (primera línea).
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub width: u16,
    pub height: u16,
    /// Segundos Unix al empezar.
    pub timestamp: u64,
    pub term: Option<String>,
    pub shell: Option<String>,
    pub title: Option<String>,
}

impl Header {
    pub fn to_json(&self) -> String {
        let mut h = serde_json::json!({
            "version": 3,
            "term": {"cols": self.width, "rows": self.height},
            "timestamp": self.timestamp,
        });
        if let Some(t) = self.term.as_ref().filter(|t| !t.is_empty()) {
            h["term"]["type"] = t.clone().into();
        }
        // The spec only records SHELL (other variables may carry secrets).
        if let Some(s) = self.shell.as_ref().filter(|s| !s.is_empty()) {
            h["env"] = serde_json::json!({"SHELL": s});
        }
        if let Some(t) = self.title.as_ref().filter(|t| !t.is_empty()) {
            h["title"] = t.clone().into();
        }
        h.to_string()
    }
}

/// Una línea de evento: `[intervalo, "o", "datos"]` (el JSON se encarga de escapar todo).
pub fn event_line(interval: f64, kind: &str, data: &str) -> String {
    let t = (interval.max(0.0) * 1e3).round() / 1e3;
    serde_json::to_string(&(t, kind, data)).unwrap_or_default()
}

/// Turns absolute times (seconds since the start) into v3 intervals rounded to milliseconds. The
/// interval is measured from the time already written, not from the last real one, so rounding
/// errors do not add up over a long recording.
#[derive(Default)]
pub struct Clock {
    /// Milliseconds written so far.
    written_ms: u64,
}

impl Clock {
    pub fn interval(&mut self, secs: f64) -> f64 {
        let at = (secs.max(0.0) * 1e3).round() as u64;
        let step = at.saturating_sub(self.written_ms);
        self.written_ms += step;
        step as f64 / 1e3
    }
}

/// A marker label: one line, without control characters or secrets, at most `max` characters.
pub fn marker_label(text: &str, max: usize) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let clean: String = crate::secrets_guard::redact(line).chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() <= max {
        return clean;
    }
    let mut out: String = clean.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// UTF-8 que llega en pedazos: lo que queda cortado al final se guarda para la próxima lectura,
/// y los bytes inválidos se vuelven U+FFFD (asciicast exige texto).
#[derive(Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (ok, bad) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(ok).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{FFFD}');
                            rest = &bad[n..];
                        }
                        // Secuencia incompleta al final: espera el resto.
                        None => {
                            rest = bad;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out
    }

    /// Lo que quedó sin completar al cerrar.
    pub fn finish(&mut self) -> String {
        let s = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        s
    }
}

enum Msg {
    Out(Instant, Vec<u8>),
    In(Instant, Vec<u8>),
    Resize(Instant, u16, u16),
    Mark(Instant, String),
    Exit(Instant, i32),
}

/// Una grabación en curso: el hilo escritor y por dónde se le manda.
pub struct Recorder {
    tx: Option<SyncSender<Msg>>,
    handle: Option<JoinHandle<io::Result<()>>>,
    pub path: PathBuf,
    pub input: bool,
}

impl Recorder {
    /// Crea el archivo, escribe el encabezado y arranca el hilo escritor.
    pub fn start(path: &Path, header: &Header, input: bool) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::fs::File::create(path)?;
        Self::with_writer(file, path.to_path_buf(), header, input)
    }

    pub fn with_writer<W: Write + Send + 'static>(w: W, path: PathBuf, header: &Header, input: bool) -> io::Result<Self> {
        let mut out = BufWriter::with_capacity(64 * 1024, w);
        writeln!(out, "{}", header.to_json())?;
        out.flush()?;
        let started = Instant::now();
        let (tx, rx) = mpsc::sync_channel::<Msg>(512);
        let handle = std::thread::Builder::new().name("nictalope-rec".into()).spawn(move || {
            let mut text = Utf8Stream::default();
            let mut keys = Utf8Stream::default();
            let secs = |at: Instant| at.saturating_duration_since(started).as_secs_f64();
            let mut clock = Clock::default();
            let mut exit: Option<(Instant, i32)> = None;
            loop {
                let (at, kind, data) = match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(Msg::Out(at, bytes)) => (at, "o", text.push(&bytes)),
                    Ok(Msg::In(at, bytes)) => (at, "i", keys.push(&bytes)),
                    Ok(Msg::Resize(at, cols, rows)) => (at, "r", format!("{cols}x{rows}")),
                    Ok(Msg::Mark(at, label)) => (at, "m", label),
                    // Written last, when the recording closes: the PTY may still hand over output.
                    Ok(Msg::Exit(at, code)) => {
                        exit = exit.or(Some((at, code)));
                        continue;
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        out.flush()?;
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                // Output and input cut mid-character wait for the rest; markers may be empty.
                if data.is_empty() && kind != "m" {
                    continue;
                }
                writeln!(out, "{}", event_line(clock.interval(secs(at)), kind, &data))?;
            }
            let tail = text.finish();
            if !tail.is_empty() {
                writeln!(out, "{}", event_line(0.0, "o", &tail))?;
            }
            if let Some((at, code)) = exit {
                writeln!(out, "{}", event_line(clock.interval(secs(at)), "x", &code.to_string()))?;
            }
            out.flush()
        })?;
        Ok(Self { tx: Some(tx), handle: Some(handle), path, input })
    }

    fn send(&self, msg: Msg) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(msg);
        }
    }

    /// Cierra el canal, espera a que el hilo vacíe todo y devuelve la ruta del archivo.
    pub fn finish(mut self) -> io::Result<PathBuf> {
        self.close()?;
        Ok(self.path.clone())
    }

    fn close(&mut self) -> io::Result<()> {
        self.tx = None;
        match self.handle.take() {
            Some(h) => h.join().unwrap_or_else(|_| Err(io::Error::other("el hilo de grabación falló"))),
            None => Ok(()),
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[derive(Default)]
struct TapInner {
    on: AtomicBool,
    rec: Mutex<Option<Recorder>>,
}

/// Grifo compartido entre el panel (que empieza y detiene) y el hilo del PTY (que copia la salida).
#[derive(Clone, Default)]
pub struct Tap(Arc<TapInner>);

impl Tap {
    pub fn active(&self) -> bool {
        self.0.on.load(Ordering::Relaxed)
    }

    pub fn start(&self, rec: Recorder) {
        if let Ok(mut slot) = self.0.rec.lock() {
            // Si había otra, se cierra (y queda válida) antes de empezar la nueva.
            if let Some(old) = slot.replace(rec) {
                drop(slot);
                let _ = old.finish();
            }
            self.0.on.store(true, Ordering::Relaxed);
        }
    }

    /// Detiene la grabación y devuelve dónde quedó.
    pub fn stop(&self) -> Option<io::Result<PathBuf>> {
        self.0.on.store(false, Ordering::Relaxed);
        let rec = self.0.rec.lock().ok()?.take()?;
        Some(rec.finish())
    }

    fn with(&self, f: impl FnOnce(&Recorder)) {
        if !self.active() {
            return;
        }
        if let Ok(rec) = self.0.rec.lock()
            && let Some(r) = rec.as_ref()
        {
            f(r);
        }
    }

    pub fn output(&self, bytes: &[u8]) {
        self.with(|r| r.send(Msg::Out(Instant::now(), bytes.to_vec())));
    }

    pub fn input(&self, bytes: &[u8]) {
        self.with(|r| {
            if r.input {
                r.send(Msg::In(Instant::now(), bytes.to_vec()));
            }
        });
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.with(|r| r.send(Msg::Resize(Instant::now(), cols, rows)));
    }

    /// A marker (a chapter in the player), e.g. at each agent hook event.
    pub fn mark(&self, label: &str) {
        self.with(|r| r.send(Msg::Mark(Instant::now(), label.to_string())));
    }

    /// The pane's process ended with `code`.
    pub fn exit(&self, code: i32) {
        self.with(|r| r.send(Msg::Exit(Instant::now(), code)));
    }
}

/// El PTY de alacritty con un grifo: lee y escribe igual, y copia lo que pasa si se está grabando.
/// También reconoce las marcas del shell (OSC 133, ver shell_marks.rs), que alacritty descarta.
pub struct RecPty<P> {
    inner: P,
    tap: Tap,
    /// Lector de los avisos OSC 7501 de agy (ver agy_osc.rs).
    watch: Option<crate::agy_osc::Watch>,
    marks: Option<crate::shell_marks::Tracker>,
    /// Lector de los avisos OSC 9, 99 y 777 (ver osc_notify.rs).
    notify: Option<crate::osc_notify::Watch>,
}

impl<P> RecPty<P> {
    pub fn new(inner: P, tap: Tap) -> Self {
        Self { inner, tap, watch: None, marks: None, notify: None }
    }

    pub fn with_watch(mut self, watch: crate::agy_osc::Watch) -> Self {
        self.watch = Some(watch);
        self
    }

    pub fn with_notify(mut self, notify: crate::osc_notify::Watch) -> Self {
        self.notify = Some(notify);
        self
    }

    /// Con las marcas del shell: se anotan en `marks` y en la grilla (la grabación las guarda tal cual).
    pub fn with_marks(mut self, marks: crate::shell_marks::Marks) -> Self {
        self.marks = Some(crate::shell_marks::Tracker::new(marks));
        self
    }

    /// Con imágenes (graphics.rs): el filtro va en el mismo lector que las marcas (llamar después
    /// de `with_marks`).
    pub fn with_images(mut self, filter: crate::graphics::Filter) -> Self {
        self.marks.get_or_insert_with(Default::default).graphics = Some(filter);
        self
    }
}

impl<P: EventedReadWrite> io::Read for RecPty<P> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Self { inner, tap, watch, marks, notify } = self;
        // La grabación y el lector de agy reciben los bytes tal como salen del PTY.
        let mut raw_out = |raw: &[u8]| {
            tap.output(raw);
            if let Some(w) = watch {
                w.output(raw);
            }
            if let Some(n) = notify {
                n.output(raw);
            }
        };
        if let Some(m) = marks {
            let read = m.read(inner.reader(), buf, &mut raw_out);
            // Las respuestas a las imágenes van directo al PTY, antes que las de alacritty.
            m.flush_replies(inner.writer());
            return read;
        }
        let n = inner.reader().read(buf)?;
        if n > 0 {
            raw_out(&buf[..n]);
        }
        Ok(n)
    }
}

impl<P: EventedReadWrite> io::Write for RecPty<P> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.writer().write(buf)?;
        if n > 0 {
            self.tap.input(&buf[..n]);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.writer().flush()
    }
}

impl<P: EventedReadWrite> EventedReadWrite for RecPty<P> {
    type Reader = Self;
    type Writer = Self;

    unsafe fn register(&mut self, poller: &Arc<Poller>, event: Event, mode: PollMode) -> io::Result<()> {
        // SAFETY: mismo contrato que el PTY envuelto, que vive mientras viva este.
        unsafe { self.inner.register(poller, event, mode)? };
        if let Some(m) = &mut self.marks {
            // SAFETY: se borra en `deregister`, como el PTY.
            unsafe { m.wake.register(poller, event, mode) };
        }
        Ok(())
    }

    fn reregister(&mut self, poller: &Arc<Poller>, event: Event, mode: PollMode) -> io::Result<()> {
        self.inner.reregister(poller, event, mode)
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        if let Some(m) = &mut self.marks {
            m.wake.deregister(poller);
        }
        self.inner.deregister(poller)
    }

    fn reader(&mut self) -> &mut Self {
        self
    }

    fn writer(&mut self) -> &mut Self {
        self
    }
}

impl<P: EventedPty> EventedPty for RecPty<P> {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        let ev = self.inner.next_child_event();
        if let Some(ChildEvent::Exited(status)) = &ev {
            self.tap.exit(status.and_then(|s| s.code()).unwrap_or(-1));
        }
        ev
    }
}

impl<P: OnResize> OnResize for RecPty<P> {
    fn on_resize(&mut self, ws: WindowSize) {
        self.tap.resize(ws.num_cols, ws.num_lines);
        self.inner.on_resize(ws);
    }
}

/// Segundos Unix de ahora.
pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Fecha y hora local `AAAA-MM-DD_HH-MM-SS` (UTC donde no hay `localtime_r`).
pub fn stamp(unix: u64) -> String {
    #[cfg(unix)]
    {
        let t = unix as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return format!(
                "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min,
                tm.tm_sec
            );
        }
    }
    utc_stamp(unix)
}

fn utc_stamp(unix: u64) -> String {
    let (days, secs) = ((unix / 86_400) as i64, unix % 86_400);
    // Días desde 1970 a fecha civil (algoritmo de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}-{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

/// Nombre de archivo seguro a partir del nombre del panel.
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s: String = s.trim_matches('-').chars().take(40).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() { "panel".into() } else { s }
}

/// `carpeta/AAAA-MM-DD_HH-MM-SS-nombre.ext`, sin pisar un archivo que ya exista.
pub fn unique_path(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let base = format!("{}-{}", stamp(unix_now()), slug(name));
    let mut path = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}-{n}.{ext}"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("nictalope-rec-{}-{name}", uuid::Uuid::new_v4()))
    }

    fn header() -> Header {
        Header {
            width: 80,
            height: 24,
            timestamp: 1_700_000_000,
            term: Some("xterm-256color".into()),
            shell: Some("/bin/zsh".into()),
            title: Some("demo \"uno\"".into()),
        }
    }

    #[test]
    fn header_is_valid_asciicast_v3() {
        let v: serde_json::Value = serde_json::from_str(&header().to_json()).unwrap();
        assert_eq!(v["version"], 3);
        assert_eq!(v["term"]["cols"], 80);
        assert_eq!(v["term"]["rows"], 24);
        assert_eq!(v["term"]["type"], "xterm-256color");
        assert_eq!(v["timestamp"], 1_700_000_000u64);
        assert_eq!(v["env"], serde_json::json!({"SHELL": "/bin/zsh"}), "only SHELL");
        assert_eq!(v["title"], "demo \"uno\"");
        // Sin título ni entorno no se escriben claves vacías.
        let bare: serde_json::Value =
            serde_json::from_str(&Header { width: 2, height: 1, ..Default::default() }.to_json()).unwrap();
        assert!(bare.get("env").is_none() && bare.get("title").is_none());
    }

    #[test]
    fn events_escape_json() {
        let line = event_line(1.5, "o", "\x1b[31mrojo\x1b[0m \"comillas\" \\ ñ\r\n\t\u{7}");
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v[0], 1.5);
        assert_eq!(v[1], "o");
        assert_eq!(v[2], "\x1b[31mrojo\x1b[0m \"comillas\" \\ ñ\r\n\t\u{7}");
        assert!(line.contains("\\u001b[31m"), "los controles van escapados: {line}");
        assert!(!line.contains('\n'), "una línea por evento");
        // Milisegundos, sin ruido de punto flotante.
        assert_eq!(event_line(0.1234567891, "o", "x"), r#"[0.123,"o","x"]"#);
    }

    #[test]
    fn intervals_do_not_accumulate_rounding_errors() {
        let mut c = Clock::default();
        // 1000 events 0.4 ms apart: each interval rounds to 0 or 1 ms, but they add up to 0.4 s.
        let total: f64 = (1..=1000).map(|i| c.interval(i as f64 * 0.0004)).sum();
        assert!((total - 0.4).abs() < 1e-9, "{total}");
        // Time never goes backwards.
        assert_eq!(c.interval(0.1), 0.0);
    }

    #[test]
    fn marker_labels_are_one_clean_line() {
        assert_eq!(marker_label("\n  arregla el login\ny los tests", 40), "arregla el login");
        assert_eq!(marker_label("abcdef", 4), "abc…");
        assert_eq!(marker_label("a\x1b[31mb", 10), "a[31mb");
        let label = marker_label("usa ghp_0123456789abcdefghijABCDEFGHIJ0123456 en el push", 80);
        assert!(!label.contains("ghp_0123456789"), "{label}");
    }

    #[test]
    fn utf8_split_across_reads() {
        let mut s = Utf8Stream::default();
        let bytes = "año ⏺".as_bytes();
        // "ñ" son 2 bytes y "⏺" 3: se corta en medio de cada uno.
        assert_eq!(s.push(&bytes[..2]), "a");
        assert_eq!(s.push(&bytes[2..6]), "ño ");
        assert_eq!(s.push(&bytes[6..7]), "");
        assert_eq!(s.push(&bytes[7..]), "⏺");
        // Un byte inválido no traba el resto.
        assert_eq!(s.push(&[b'x', 0xff, b'y']), "x\u{FFFD}y");
        assert_eq!(s.push(&[0xe2, 0x8f]), "");
        assert_eq!(s.finish(), "\u{FFFD}");
    }

    #[test]
    fn records_output_resize_and_closes_clean() {
        let path = tmp("a.cast");
        let tap = Tap::default();
        assert!(!tap.active());
        tap.output(b"antes de grabar");
        tap.start(Recorder::start(&path, &header(), false).unwrap());
        assert!(tap.active());
        tap.output("hola ".as_bytes());
        tap.output(&"ñandú\r\n".as_bytes()[..2]);
        tap.output(&"ñandú\r\n".as_bytes()[2..]);
        tap.input(b"secreto");
        tap.resize(100, 30);
        tap.mark("Prompt: arregla el login");
        tap.exit(0);
        tap.output(b"tras salir");
        let done = tap.stop().unwrap().unwrap();
        assert_eq!(done, path);
        assert!(!tap.active());
        tap.output(b"despues");

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["version"], 3);
        let events = &lines[1..];
        let out: String = events.iter().filter(|e| e[1] == "o").map(|e| e[2].as_str().unwrap()).collect();
        assert_eq!(out, "hola ñandú\r\ntras salir", "output after the exit is kept");
        assert!(events.iter().all(|e| e[1] != "i"), "la entrada no se graba por defecto");
        assert!(events.iter().any(|e| e[1] == "r" && e[2] == "100x30"));
        assert!(events.iter().any(|e| e[1] == "m" && e[2] == "Prompt: arregla el login"));
        let last = events.last().unwrap();
        assert_eq!((last[1].as_str(), last[2].as_str()), (Some("x"), Some("0")), "the exit is the last event");
        // Intervals since the previous event: never negative, and they add up to a short time.
        let times: Vec<f64> = events.iter().map(|e| e[0].as_f64().unwrap()).collect();
        assert!(times.iter().all(|t| *t >= 0.0) && times.iter().sum::<f64>() < 5.0, "{times:?}");
        assert!(text.ends_with('\n'));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn input_only_when_enabled() {
        let path = tmp("b.cast");
        let tap = Tap::default();
        tap.start(Recorder::start(&path, &header(), true).unwrap());
        tap.input(b"ls\r");
        tap.stop();
        let text = std::fs::read_to_string(&path).unwrap();
        let ev: serde_json::Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
        assert_eq!((ev[1].as_str(), ev[2].as_str()), (Some("i"), Some("ls\r")));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dropping_the_tap_finishes_the_file() {
        let path = tmp("c.cast");
        {
            let tap = Tap::default();
            tap.start(Recorder::start(&path, &header(), false).unwrap());
            tap.output(b"ultimo");
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.lines().last().unwrap().contains("ultimo"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn names_and_folders() {
        assert_eq!(slug("~/Documents/Mi Proyecto (ñ)"), "documents-mi-proyecto-n");
        assert_eq!(slug("✻✻"), "panel");
        assert_eq!(utc_stamp(0), "1970-01-01_00-00-00");
        assert_eq!(utc_stamp(1_700_000_000), "2023-11-14_22-13-20");
        let cfg = RecordingConfig { dir: Some("~/grab".into()), share_dir: Some("/tmp/tarjetas".into()), input: false };
        assert_eq!(cfg.folder(), dirs::home_dir().unwrap().join("grab"));
        assert_eq!(cfg.share_folder(), PathBuf::from("/tmp/tarjetas"));
        assert!(RecordingConfig::default().folder().ends_with("nictalope"));
        let dir = tmp("dir");
        std::fs::create_dir_all(&dir).unwrap();
        let a = unique_path(&dir, "x", "cast");
        std::fs::write(&a, "").unwrap();
        let b = unique_path(&dir, "x", "cast");
        assert_ne!(a, b);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
