//! Aviso de nuevas versiones. Es la única llamada de red de nictalope y se apaga con
//! `[updates] check = false`. Hace un GET a la API pública de releases de GitHub,
//! como mucho una vez al día, sin enviar ningún dato tuyo. Nunca descarga ni instala nada:
//! solo te avisa y te dice cómo actualizar.

use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const REPO: &str = "Santiago1916/nictalope";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// Primeras líneas de las notas de la versión.
    pub notes: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    last_check: u64,
    latest: Option<String>,
    url: Option<String>,
    notes: Option<String>,
    /// Versión que el usuario pidió no volver a avisar.
    skipped: Option<String>,
}

fn cache_path() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("nictalope/updates.json")
}

fn load_cache() -> Cache {
    std::fs::read_to_string(cache_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_cache(c: &Cache) {
    if let Ok(json) = serde_json::to_string_pretty(c) {
        crate::state::write_private(&cache_path(), &json);
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Compara versiones "1.2.3" (ignora una "v" inicial y sufijos como "-beta").
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
    };
    parse(candidate) > parse(current)
}

/// Revisa en segundo plano. Si hay una versión nueva (y no fue omitida), llega por el canal.
pub fn spawn_check(ctx: eframe::egui::Context) -> Receiver<Release> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nictalope-updates".into())
        .spawn(move || {
            let mut cache = load_cache();
            let stale = now_secs().saturating_sub(cache.last_check) > Duration::from_secs(24 * 3600).as_secs();
            if stale {
                if let Some(r) = fetch_latest() {
                    cache.latest = Some(r.version.clone());
                    cache.url = Some(r.url.clone());
                    cache.notes = Some(r.notes.clone());
                }
                cache.last_check = now_secs();
                save_cache(&cache);
            }
            if let Some(v) = cache.latest.clone()
                && is_newer(&v, CURRENT)
                && cache.skipped.as_deref() != Some(v.as_str())
            {
                let url = cache.url.clone().unwrap_or_else(|| format!("https://github.com/{REPO}/releases"));
                let _ = tx.send(Release { version: v, url, notes: cache.notes.clone().unwrap_or_default() });
                ctx.request_repaint();
            }
        })
        .ok();
    rx
}

pub fn skip(version: &str) {
    let mut c = load_cache();
    c.skipped = Some(version.to_string());
    save_cache(&c);
}

fn fetch_latest() -> Option<Release> {
    // curl del sistema: sin dependencias de TLS en el binario. URL fija, respuesta tratada solo como JSON.
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let out = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--max-time", "6", "-H", "Accept: application/vnd.github+json", "-A"])
        .arg(format!("nictalope/{CURRENT}"))
        .arg(&url)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let version = v["tag_name"].as_str()?.trim_start_matches('v').to_string();
    let url = v["html_url"].as_str().unwrap_or_default().to_string();
    // Solo aceptamos enlaces al propio repo.
    let url =
        if url.starts_with(&format!("https://github.com/{REPO}/")) { url } else { format!("https://github.com/{REPO}/releases") };
    let notes: String =
        v["body"].as_str().unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).take(4).collect::<Vec<_>>().join("\n");
    Some(Release { version, url, notes: notes.chars().take(400).collect() })
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-beta", "0.1.0"));
    }
}
