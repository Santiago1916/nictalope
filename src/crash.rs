//! Registro de pánicos: cualquier hilo que entra en pánico (la interfaz o uno de los ~50 hilos de
//! fondo) deja su mensaje, su ubicación y el backtrace en `<datos>/crash.log`, y la ventana lo avisa.
//! Sin esto un hilo de fondo moría en silencio (en Windows no hay consola) y la interfaz seguía
//! mostrando los últimos datos que llegó a mandar.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Pasado este tamaño, `crash.log` se renombra a `crash.log.1` (se guarda una sola copia anterior).
const MAX_LOG_BYTES: u64 = 512 * 1024;
/// Avisos pendientes como máximo: si un hilo entra en pánico en bucle, no se acumulan sin fin.
const MAX_PENDING: usize = 8;
/// Largo máximo del mensaje en el aviso de la ventana (el completo queda en el archivo).
const NOTICE_CHARS: usize = 140;

/// Pánicos que la ventana todavía no avisó: `(hilo, mensaje)`.
static PENDING: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

pub fn log_path() -> PathBuf {
    crate::config::data_dir().join("crash.log")
}

/// Instala el hook: escribe en `crash.log`, deja el aviso pendiente y después sigue con el hook de
/// siempre (el mensaje en stderr).
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().unwrap_or("sin nombre").to_string();
        // El mensaje puede traer texto de un panel: los secretos se tapan antes de guardarlo.
        let msg = crate::secrets_guard::redact(&payload_text(info.payload()));
        let place = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
        let backtrace = std::backtrace::Backtrace::force_capture();
        let stamp = crate::record::stamp(crate::record::unix_now());
        let entry = format!("[{stamp}] v{} hilo '{thread}' en {place}: {msg}\n{backtrace}\n", env!("CARGO_PKG_VERSION"));
        let _ = append(&log_path(), &entry);
        // `try_lock`: si el pánico ocurrió con este mismo candado tomado, esperar lo trabaría.
        if let Ok(mut pending) = PENDING.try_lock()
            && pending.len() < MAX_PENDING
        {
            pending.push((thread, msg.chars().take(NOTICE_CHARS).collect()));
        }
        previous(info);
    }));
}

/// Pánicos todavía sin avisar en la ventana (los vacía).
pub fn take_pending() -> Vec<(String, String)> {
    match PENDING.try_lock() {
        Ok(mut pending) if !pending.is_empty() => std::mem::take(&mut *pending),
        _ => Vec::new(),
    }
}

fn payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "pánico sin mensaje".into()
    }
}

/// Agrega `entry` al final del registro (0600 en Unix), rotándolo antes si ya pasó el tope.
fn append(path: &Path, entry: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(entry.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_str_and_string_payloads() {
        assert_eq!(payload_text(&"boom"), "boom");
        assert_eq!(payload_text(&String::from("boom 2")), "boom 2");
        assert_eq!(payload_text(&42u8), "pánico sin mensaje");
    }

    #[test]
    fn appends_and_rotates_past_the_cap() {
        let dir = std::env::temp_dir().join(format!("nictalope-crash-{}", uuid::Uuid::new_v4().simple()));
        let log = dir.join("crash.log");
        append(&log, "uno\n").unwrap();
        append(&log, "dos\n").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "uno\ndos\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&log).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(&log, vec![b'x'; MAX_LOG_BYTES as usize + 1]).unwrap();
        append(&log, "tres\n").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "tres\n");
        assert_eq!(std::fs::metadata(dir.join("crash.log.1")).unwrap().len(), MAX_LOG_BYTES + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
