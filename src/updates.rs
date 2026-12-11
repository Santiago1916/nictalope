//! Version checks and self-updating.
//!
//! The daily check is nictalope's only automatic network request and can be disabled via
//! `[updates] check = false`: it performs a GET against GitHub's public releases API at most once
//! per day, sending no user data and never downloading anything on its own.
//!
//! Downloading and installing only happen when the user explicitly clicks "Update", always from
//! `https://github.com/Santiago1916/nictalope/releases/download/v<version>/` with mandatory
//! SHA-256 verification before replacing the installed binary.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::waker::Waker;

pub const REPO: &str = "Santiago1916/nictalope";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// First lines of the release notes.
    pub notes: String,
}

#[derive(Clone, Debug)]
pub enum CheckResult {
    Available(Release),
    UpToDate,
    Error(String),
}

#[derive(Clone, Debug)]
pub enum InstallProgress {
    Downloading,
    Verifying,
    Installing,
    ReadyToRestart { version: String, relaunch_target: PathBuf },
    Failed(String),
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    last_check: u64,
    latest: Option<String>,
    url: Option<String>,
    notes: Option<String>,
    /// Version the user asked not to be notified about again.
    skipped: Option<String>,
}

fn cache_path() -> PathBuf {
    crate::paths::data_dir().join("updates.json")
}

fn load_cache() -> Cache {
    fs::read_to_string(cache_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_cache(c: &Cache) {
    if let Ok(json) = serde_json::to_string_pretty(c) {
        crate::state::write_private(&cache_path(), &json);
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Compares "1.2.3" versions (ignores a leading "v" and suffixes such as "-beta").
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
    };
    parse(candidate) > parse(current)
}

fn is_safe_version(version: &str) -> bool {
    let v = version.trim_start_matches('v');
    !v.is_empty() && !v.contains("..") && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

fn current_os() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "other"
    }
}

/// Expected archive and `.sha256` asset names matching `.github/workflows/build-release.yml`.
pub fn expected_asset_names(os: &str, version: &str) -> Option<(String, String)> {
    let v = version.trim_start_matches('v');
    if !is_safe_version(v) {
        return None;
    }
    let archive = match os {
        "macos" => format!("nictalope-v{v}-macos-universal.zip"),
        "linux" => format!("nictalope-v{v}-linux-x86_64.tar.gz"),
        "windows" => format!("nictalope-v{v}-windows-x86_64.zip"),
        _ => return None,
    };
    let sha = format!("{archive}.sha256");
    Some((archive, sha))
}

/// Whether the release's `assets` (from the GitHub API) already hold the package and its `.sha256` for
/// `os`. The release can exist for a few minutes before CI uploads them: offering it then ends in a
/// failed download.
pub fn has_assets_for(assets: &serde_json::Value, os: &str, version: &str) -> bool {
    let Some((archive, sha)) = expected_asset_names(os, version) else {
        return false;
    };
    let uploaded = |name: &str| {
        assets.as_array().is_some_and(|list| {
            list.iter().any(|a| a["name"].as_str() == Some(name) && a["state"].as_str().is_none_or(|s| s == "uploaded"))
        })
    };
    uploaded(&archive) && uploaded(&sha)
}

/// Only accepts direct downloads from the official `v{version}` release in `Santiago1916/nictalope`.
pub fn validate_release_url(url: &str, version: &str) -> bool {
    let v = version.trim_start_matches('v');
    if !is_safe_version(v) {
        return false;
    }
    let prefix = format!("https://github.com/{REPO}/releases/download/v{v}/");
    let Some(filename) = url.strip_prefix(&prefix) else {
        return false;
    };
    !filename.is_empty()
        && !filename.contains("..")
        && filename.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Extracts the 64-character hex SHA-256 digest from a `.sha256` file.
pub fn parse_sha256_file(contents: &str) -> Option<String> {
    let token = contents.lines().find(|l| !l.trim().is_empty())?.split_whitespace().next()?;
    if token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit()) { Some(token.to_ascii_lowercase()) } else { None }
}

/// Computes the SHA-256 of the file at `path` and verifies it matches `expected_hex`.
pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), String> {
    if expected_hex.len() != 64 || !expected_hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("formato de SHA-256 inválido".into());
    }
    let mut file = File::open(path).map_err(|e| format!("no se pudo leer el archivo descargado: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("error al leer el archivo descargado: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut actual = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut actual, "{b:02x}");
    }
    let expected = expected_hex.to_ascii_lowercase();
    if actual != expected {
        return Err("la firma SHA-256 no coincide; se canceló la instalación".into());
    }
    Ok(())
}

/// Detects whether the binary is running from a local build (`target/debug` or `target/release`).
pub fn is_dev_build(exe: &Path) -> bool {
    let mut saw_target = false;
    for c in exe.components() {
        if let Component::Normal(part) = c {
            if part == "target" {
                saw_target = true;
            } else if saw_target && (part == "debug" || part == "release") {
                return true;
            }
        }
    }
    false
}

fn dev_build_error() -> String {
    let cmd = crate::platform::update_command(env!("CARGO_MANIFEST_DIR"));
    format!("Build de desarrollo (target/): actualiza ejecutando `{cmd}`")
}

fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".nictalope-write-test-{}", uuid::Uuid::new_v4()));
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Resolves the macOS `.app` bundle path from the current executable.
/// Rejects development builds (`target/debug` or `target/release`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn detect_app_bundle(exe: &Path) -> Result<PathBuf, String> {
    if is_dev_build(exe) {
        return Err(dev_build_error());
    }
    for ancestor in exe.ancestors() {
        if ancestor.extension() == Some(OsStr::new("app")) {
            return Ok(ancestor.to_path_buf());
        }
    }
    let system_apps = Path::new("/Applications");
    if is_dir_writable(system_apps) {
        return Ok(system_apps.join("nictalope.app"));
    }
    dirs::home_dir()
        .map(|h| h.join("Applications").join("nictalope.app"))
        .ok_or_else(|| "no se pudo determinar la carpeta de aplicaciones".into())
}

/// Checks in the background (at most once per day). If a newer, non-skipped release is available,
/// sends it over the channel. Never downloads or installs anything on its own.
pub fn spawn_check(wake: Waker) -> Receiver<Release> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nictalope-updates".into())
        .spawn(move || {
            let mut cache = load_cache();
            let stale = now_secs().saturating_sub(cache.last_check) > Duration::from_secs(24 * 3600).as_secs();
            if stale {
                if let Ok(r) = fetch_latest() {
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
                wake();
            }
        })
        .ok();
    rx
}

/// Manual on-demand check: bypasses the 24h cache and reports whether an update is available,
/// already up to date, or an error occurred.
pub fn spawn_check_now(wake: Waker) -> Receiver<CheckResult> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nictalope-updates-manual".into())
        .spawn(move || {
            let result = match fetch_latest() {
                Ok(r) => {
                    let mut cache = load_cache();
                    cache.last_check = now_secs();
                    cache.latest = Some(r.version.clone());
                    cache.url = Some(r.url.clone());
                    cache.notes = Some(r.notes.clone());
                    if is_newer(&r.version, CURRENT) {
                        cache.skipped = None;
                        save_cache(&cache);
                        CheckResult::Available(r)
                    } else {
                        save_cache(&cache);
                        CheckResult::UpToDate
                    }
                }
                Err(e) => CheckResult::Error(e),
            };
            let _ = tx.send(result);
            wake();
        })
        .ok();
    rx
}

pub fn skip(version: &str) {
    let mut c = load_cache();
    c.skipped = Some(version.to_string());
    save_cache(&c);
}

fn fetch_latest() -> Result<Release, String> {
    // System curl: avoids bundling TLS dependencies. Fixed URL, response parsed strictly as JSON.
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let out = Command::new(crate::platform::curl())
        .args(["-fsSL", "--max-time", "6", "-H", "Accept: application/vnd.github+json", "-A"])
        .arg(format!("nictalope/{CURRENT}"))
        .arg(&url)
        .output()
        .map_err(|e| format!("no se pudo ejecutar curl: {e}"))?;
    if !out.status.success() {
        return Err("no se pudo consultar GitHub Releases".into());
    }
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|_| "respuesta inválida de GitHub Releases".to_string())?;
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return Err("no hay un release estable publicado".into());
    }
    let version = v["tag_name"].as_str().ok_or_else(|| "release sin versión".to_string())?.trim_start_matches('v').to_string();
    if current_os() != "other" && !has_assets_for(&v["assets"], current_os(), &version) {
        return Err(format!("la v{version} todavía se está publicando: prueba en unos minutos"));
    }
    let url = v["html_url"].as_str().unwrap_or_default().to_string();
    // Only accept links pointing to our own repository.
    let url =
        if url.starts_with(&format!("https://github.com/{REPO}/")) { url } else { format!("https://github.com/{REPO}/releases") };
    let notes: String =
        v["body"].as_str().unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).take(4).collect::<Vec<_>>().join("\n");
    Ok(Release { version, url, notes: notes.chars().take(400).collect() })
}

struct StageDir(PathBuf);

impl StageDir {
    fn new() -> Result<Self, String> {
        let base = crate::paths::data_dir().join("updates");
        fs::create_dir_all(&base).map_err(|e| format!("no se pudo crear la carpeta de descargas: {e}"))?;
        let stage = base.join(format!("stage-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&stage).map_err(|e| format!("no se pudo crear la carpeta temporal: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&base, fs::Permissions::from_mode(0o700));
            let _ = fs::set_permissions(&stage, fs::Permissions::from_mode(0o700));
        }
        Ok(Self(stage))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StageDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn send_progress(tx: &Sender<InstallProgress>, wake: &Waker, p: InstallProgress) {
    let _ = tx.send(p);
    wake();
}

fn curl_download(url: &str, dest: &Path, max_time_secs: u64) -> Result<(), String> {
    let status = Command::new(crate::platform::curl())
        .args(["-fsSL", "--max-time", &max_time_secs.to_string(), "-A"])
        .arg(format!("nictalope/{CURRENT}"))
        .arg("-o")
        .arg(dest)
        .arg("--")
        .arg(url)
        .status()
        .map_err(|e| format!("no se pudo ejecutar curl: {e}"))?;
    if !status.success() {
        let name = url.rsplit('/').next().unwrap_or(url);
        return Err(format!("falló la descarga de {name}"));
    }
    Ok(())
}

fn verify_binary_version(bin: &Path, expected_version: &str) -> Result<(), String> {
    let out =
        Command::new(bin).arg("--version").output().map_err(|e| format!("no se pudo verificar el binario descargado: {e}"))?;
    if !out.status.success() {
        return Err("el binario descargado no respondió correctamente a --version".into());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let expected = expected_version.trim_start_matches('v');
    if !stdout.contains(expected) {
        return Err(format!("la versión del binario ({}) no coincide con v{expected}", stdout.trim()));
    }
    Ok(())
}

/// Downloads, SHA-256 verifies, and installs the release in the background. Must only be called
/// after explicit user action.
pub fn spawn_install(release: Release, wake: Waker) -> Receiver<InstallProgress> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("nictalope-updater".into())
        .spawn(move || {
            if let Err(err) = run_install(&release, &tx, &wake) {
                send_progress(&tx, &wake, InstallProgress::Failed(err));
            }
        })
        .ok();
    rx
}

fn run_install(release: &Release, tx: &Sender<InstallProgress>, wake: &Waker) -> Result<(), String> {
    let current_exe = std::env::current_exe().map_err(|e| format!("no se pudo ubicar el ejecutable actual: {e}"))?;
    if is_dev_build(&current_exe) {
        return Err(dev_build_error());
    }

    let target_check = preflight_target(&current_exe)?;

    let v = release.version.trim_start_matches('v');
    let (archive_name, sha_name) = expected_asset_names(current_os(), v)
        .ok_or_else(|| "sistema operativo no soportado para actualización automática".to_string())?;

    let archive_url = format!("https://github.com/{REPO}/releases/download/v{v}/{archive_name}");
    let sha_url = format!("https://github.com/{REPO}/releases/download/v{v}/{sha_name}");
    if !validate_release_url(&archive_url, v) || !validate_release_url(&sha_url, v) {
        return Err("URL de descarga rechazada por validación de origen".into());
    }

    let stage = StageDir::new()?;
    let archive_path = stage.path().join(&archive_name);
    let sha_path = stage.path().join(&sha_name);

    send_progress(tx, wake, InstallProgress::Downloading);
    curl_download(&sha_url, &sha_path, 15)?;
    curl_download(&archive_url, &archive_path, 120)?;

    send_progress(tx, wake, InstallProgress::Verifying);
    let sha_contents = fs::read_to_string(&sha_path).map_err(|e| format!("no se pudo leer el checksum: {e}"))?;
    let expected_hex = parse_sha256_file(&sha_contents).ok_or_else(|| "archivo .sha256 inválido".to_string())?;
    verify_sha256(&archive_path, &expected_hex)?;

    send_progress(tx, wake, InstallProgress::Installing);
    let extract_dir = stage.path().join("extracted");
    fs::create_dir_all(&extract_dir).map_err(|e| format!("no se pudo crear la carpeta de extracción: {e}"))?;

    let relaunch_target = install_archive(&archive_path, &extract_dir, v, &target_check)?;
    send_progress(tx, wake, InstallProgress::ReadyToRestart { version: v.to_string(), relaunch_target });
    Ok(())
}

#[cfg(target_os = "macos")]
fn preflight_target(current_exe: &Path) -> Result<PathBuf, String> {
    let app_path = detect_app_bundle(current_exe)?;
    let parent = app_path.parent().ok_or_else(|| "ruta de instalación inválida".to_string())?;
    if !parent.exists() {
        fs::create_dir_all(parent).map_err(|e| format!("no se pudo crear {}: {e}", parent.display()))?;
    }
    if !is_dir_writable(parent) {
        return Err(format!("sin permisos de escritura en {}", parent.display()));
    }
    Ok(app_path)
}

#[cfg(not(target_os = "macos"))]
fn preflight_target(current_exe: &Path) -> Result<PathBuf, String> {
    let parent = current_exe.parent().ok_or_else(|| "ruta de instalación inválida".to_string())?;
    if !is_dir_writable(parent) {
        return Err(format!("sin permisos de escritura en {}", parent.display()));
    }
    Ok(current_exe.to_path_buf())
}

#[cfg(target_os = "macos")]
fn install_archive(archive_path: &Path, extract_dir: &Path, version: &str, target_app: &Path) -> Result<PathBuf, String> {
    let status = Command::new("ditto")
        .arg("-xk")
        .arg(archive_path)
        .arg(extract_dir)
        .status()
        .map_err(|e| format!("no se pudo ejecutar ditto: {e}"))?;
    if !status.success() {
        return Err("no se pudo descomprimir el paquete de macOS".into());
    }

    let staged_app = extract_dir.join("nictalope.app");
    let staged_bin = staged_app.join("Contents/MacOS/nictalope");
    if !staged_bin.is_file() {
        return Err("el paquete descargado no contiene nictalope.app".into());
    }
    verify_binary_version(&staged_bin, version)?;

    // Strip quarantine attribute if present (best-effort).
    let _ = Command::new("xattr").args(["-dr", "com.apple.quarantine"]).arg(&staged_app).status();

    let parent = target_app.parent().ok_or_else(|| "ruta de .app inválida".to_string())?;
    let backup = parent.join(format!("nictalope.app.bak-{}", uuid::Uuid::new_v4()));
    let had_existing = target_app.exists();

    if had_existing {
        fs::rename(target_app, &backup).map_err(|e| format!("no se pudo respaldar la app actual: {e}"))?;
    }

    let placed = match fs::rename(&staged_app, target_app) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Fallback in case staging dir and target live on different volumes.
            Command::new("ditto")
                .arg(&staged_app)
                .arg(target_app)
                .status()
                .map_err(|e| format!("no se pudo copiar la nueva app: {e}"))
                .and_then(|s| if s.success() { Ok(()) } else { Err("ditto falló al instalar la app".into()) })
        }
    };

    if let Err(e) = placed {
        let _ = fs::remove_dir_all(target_app);
        if had_existing {
            let _ = fs::rename(&backup, target_app);
        }
        return Err(e);
    }

    if had_existing {
        let _ = fs::remove_dir_all(&backup);
    }

    // Re-register with LaunchServices (best-effort).
    const LSREGISTER: &str =
        "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    if Path::new(LSREGISTER).is_file() {
        let _ = Command::new(LSREGISTER).args(["-f"]).arg(target_app).status();
    }

    Ok(target_app.to_path_buf())
}

#[cfg(target_os = "linux")]
fn install_archive(archive_path: &Path, extract_dir: &Path, version: &str, target_exe: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;

    let status = Command::new("tar")
        .arg("-xzf")
        .arg(archive_path)
        .arg("-C")
        .arg(extract_dir)
        .status()
        .map_err(|e| format!("no se pudo ejecutar tar: {e}"))?;
    if !status.success() {
        return Err("no se pudo descomprimir el paquete de Linux".into());
    }

    let extracted_bin = extract_dir.join("linux").join("nictalope");
    if !extracted_bin.is_file() {
        return Err("el paquete descargado no contiene linux/nictalope".into());
    }
    verify_binary_version(&extracted_bin, version)?;

    let parent = target_exe.parent().ok_or_else(|| "ruta de instalación inválida".to_string())?;
    let name = target_exe.file_name().and_then(|n| n.to_str()).unwrap_or("nictalope");
    let staged_new = parent.join(format!(".{name}.new-{}", uuid::Uuid::new_v4()));

    if let Err(e) = fs::copy(&extracted_bin, &staged_new) {
        let _ = fs::remove_file(&staged_new);
        return Err(format!("no se pudo copiar el binario nuevo: {e}"));
    }
    if let Err(e) = fs::set_permissions(&staged_new, fs::Permissions::from_mode(0o755)) {
        let _ = fs::remove_file(&staged_new);
        return Err(format!("no se pudieron ajustar permisos del binario: {e}"));
    }
    if let Err(e) = fs::rename(&staged_new, target_exe) {
        let _ = fs::remove_file(&staged_new);
        return Err(format!("no se pudo reemplazar el binario actual: {e}"));
    }

    Ok(target_exe.to_path_buf())
}

#[cfg(target_os = "windows")]
fn install_archive(archive_path: &Path, extract_dir: &Path, version: &str, target_exe: &Path) -> Result<PathBuf, String> {
    const EXPAND_SCRIPT: &str = "Expand-Archive -LiteralPath $env:NT_UPDATE_SRC -DestinationPath $env:NT_UPDATE_DST -Force";
    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", EXPAND_SCRIPT])
        .env("NT_UPDATE_SRC", archive_path)
        .env("NT_UPDATE_DST", extract_dir)
        .status()
        .map_err(|e| format!("no se pudo ejecutar PowerShell: {e}"))?;
    if !status.success() {
        return Err("no se pudo descomprimir el paquete de Windows".into());
    }

    let extracted_bin = extract_dir.join("nictalope.exe");
    if !extracted_bin.is_file() {
        return Err("el paquete descargado no contiene nictalope.exe".into());
    }
    verify_binary_version(&extracted_bin, version)?;

    let mut old_os = target_exe.as_os_str().to_os_string();
    old_os.push(".old");
    let old_exe = PathBuf::from(old_os);
    let _ = fs::remove_file(&old_exe);

    fs::rename(target_exe, &old_exe).map_err(|e| format!("no se pudo mover el ejecutable actual: {e}"))?;

    let placed = fs::rename(&extracted_bin, target_exe).or_else(|_| fs::copy(&extracted_bin, target_exe).map(|_| ()));
    if let Err(e) = placed {
        let _ = fs::rename(&old_exe, target_exe);
        return Err(format!("no se pudo instalar el nuevo ejecutable: {e}"));
    }

    Ok(target_exe.to_path_buf())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn install_archive(_archive_path: &Path, _extract_dir: &Path, _version: &str, _target: &Path) -> Result<PathBuf, String> {
    Err("sistema operativo no soportado para actualización automática".into())
}

/// Removes the `.old` binary left behind on Windows after replacing the running executable.
pub fn cleanup_old_binary() {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let mut old_os = exe.as_os_str().to_os_string();
        old_os.push(".old");
        let old = PathBuf::from(old_os);
        if old.is_file() {
            let _ = fs::remove_file(&old);
        }
    }
}

/// Launches the newly installed version to restart nictalope.
pub fn relaunch(relaunch_target: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-n")
            .arg(relaunch_target)
            .spawn()
            .map_err(|e| format!("no se pudo abrir {}: {e}", relaunch_target.display()))?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        Command::new(relaunch_target).spawn().map_err(|e| format!("no se pudo iniciar {}: {e}", relaunch_target.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0-beta", "0.1.0"));
    }

    #[test]
    fn offers_a_release_only_once_its_package_is_uploaded() {
        let asset = |name: &str, state: &str| serde_json::json!({ "name": name, "state": state });
        let mac = "nictalope-v0.11.0-macos-universal.zip";
        let mac_sha = "nictalope-v0.11.0-macos-universal.zip.sha256";
        // Recién creado por release-please: todavía sin paquetes.
        assert!(!has_assets_for(&serde_json::json!([]), "macos", "0.11.0"));
        assert!(!has_assets_for(&serde_json::Value::Null, "macos", "0.11.0"));
        // Solo uno de los dos, o el de otro sistema.
        assert!(!has_assets_for(&serde_json::json!([asset(mac, "uploaded")]), "macos", "0.11.0"));
        let linux = serde_json::json!([
            asset("nictalope-v0.11.0-linux-x86_64.tar.gz", "uploaded"),
            asset("nictalope-v0.11.0-linux-x86_64.tar.gz.sha256", "uploaded")
        ]);
        assert!(!has_assets_for(&linux, "macos", "0.11.0"));
        assert!(has_assets_for(&linux, "linux", "v0.11.0"));
        // A medio subir no cuenta.
        assert!(!has_assets_for(&serde_json::json!([asset(mac, "starter"), asset(mac_sha, "uploaded")]), "macos", "0.11.0"));
        assert!(has_assets_for(&serde_json::json!([asset(mac, "uploaded"), asset(mac_sha, "uploaded")]), "macos", "0.11.0"));
        assert!(!has_assets_for(&serde_json::json!([asset(mac, "uploaded"), asset(mac_sha, "uploaded")]), "other", "0.11.0"));
    }

    #[test]
    fn resolves_expected_asset_names_for_all_platforms() {
        assert_eq!(
            expected_asset_names("macos", "0.6.0"),
            Some(("nictalope-v0.6.0-macos-universal.zip".into(), "nictalope-v0.6.0-macos-universal.zip.sha256".into()))
        );
        assert_eq!(
            expected_asset_names("linux", "v0.6.0"),
            Some(("nictalope-v0.6.0-linux-x86_64.tar.gz".into(), "nictalope-v0.6.0-linux-x86_64.tar.gz.sha256".into()))
        );
        assert_eq!(
            expected_asset_names("windows", "0.6.0"),
            Some(("nictalope-v0.6.0-windows-x86_64.zip".into(), "nictalope-v0.6.0-windows-x86_64.zip.sha256".into()))
        );
        assert_eq!(expected_asset_names("freebsd", "0.6.0"), None);
        assert_eq!(expected_asset_names("macos", "../0.6.0"), None);
    }

    #[test]
    fn validates_release_download_urls_strictly() {
        assert!(validate_release_url(
            "https://github.com/Santiago1916/nictalope/releases/download/v0.6.0/nictalope-v0.6.0-macos-universal.zip",
            "0.6.0"
        ));
        assert!(validate_release_url(
            "https://github.com/Santiago1916/nictalope/releases/download/v0.6.0/nictalope-v0.6.0-linux-x86_64.tar.gz.sha256",
            "v0.6.0"
        ));
        // Foreign host
        assert!(!validate_release_url(
            "https://evil.example.com/Santiago1916/nictalope/releases/download/v0.6.0/nictalope-v0.6.0-macos-universal.zip",
            "0.6.0"
        ));
        // Different GitHub repository
        assert!(!validate_release_url(
            "https://github.com/attacker/nictalope/releases/download/v0.6.0/nictalope-v0.6.0-macos-universal.zip",
            "0.6.0"
        ));
        // Mismatched version
        assert!(!validate_release_url(
            "https://github.com/Santiago1916/nictalope/releases/download/v0.5.0/nictalope-v0.5.0-macos-universal.zip",
            "0.6.0"
        ));
        // Path traversal or subdirectories
        assert!(!validate_release_url(
            "https://github.com/Santiago1916/nictalope/releases/download/v0.6.0/../v0.5.0/evil.zip",
            "0.6.0"
        ));
        assert!(!validate_release_url(
            "https://github.com/Santiago1916/nictalope/releases/download/v0.6.0/sub/evil.zip",
            "0.6.0"
        ));
        // Query string or empty filename
        assert!(!validate_release_url("https://github.com/Santiago1916/nictalope/releases/download/v0.6.0/", "0.6.0"));
        assert!(!validate_release_url(
            "https://github.com/Santiago1916/nictalope/releases/download/v0.6.0/file.zip?x=1",
            "0.6.0"
        ));
    }

    #[test]
    fn parses_and_verifies_sha256() {
        // SHA-256 of "hello nictalope\n"
        let sample = b"hello nictalope\n";
        let mut hasher = Sha256::new();
        hasher.update(sample);
        let mut expected = String::with_capacity(64);
        for b in hasher.finalize() {
            let _ = write!(&mut expected, "{b:02x}");
        }

        let sha_file = format!("{}  nictalope-v0.6.0-macos-universal.zip\n", expected.to_uppercase());
        assert_eq!(parse_sha256_file(&sha_file), Some(expected.clone()));
        assert_eq!(parse_sha256_file("not-a-hash  file.zip\n"), None);
        assert_eq!(parse_sha256_file(""), None);

        let dir = std::env::temp_dir().join(format!("nictalope-sha-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("payload.bin");
        fs::write(&file, sample).unwrap();

        assert!(verify_sha256(&file, &expected).is_ok());
        assert!(verify_sha256(&file, &expected.to_uppercase()).is_ok());
        let wrong = "0".repeat(64);
        assert!(verify_sha256(&file, &wrong).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_app_bundle_and_rejects_dev_builds() {
        let app_exe = Path::new("/Applications/nictalope.app/Contents/MacOS/nictalope");
        assert_eq!(detect_app_bundle(app_exe).unwrap(), PathBuf::from("/Applications/nictalope.app"));

        let user_app_exe = Path::new("/Users/alice/Applications/nictalope.app/Contents/MacOS/nictalope");
        assert_eq!(detect_app_bundle(user_app_exe).unwrap(), PathBuf::from("/Users/alice/Applications/nictalope.app"));

        let debug_exe = Path::new("/Users/alice/src/nictalope/target/debug/nictalope");
        assert!(is_dev_build(debug_exe));
        assert!(detect_app_bundle(debug_exe).is_err());

        let release_exe = Path::new("/Users/alice/src/nictalope/target/release/nictalope");
        assert!(is_dev_build(release_exe));
        assert!(detect_app_bundle(release_exe).is_err());

        let triple_exe = Path::new("/Users/alice/src/nictalope/target/aarch64-apple-darwin/release/nictalope");
        assert!(is_dev_build(triple_exe));
        assert!(detect_app_bundle(triple_exe).is_err());
    }
}
