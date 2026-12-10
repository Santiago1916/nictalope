//! Perfiles de cuenta: cada uno junta una cuenta de Claude (su carpeta de config),
//! una cuenta de GitHub y una identidad de git. Un panel usa el perfil que elijas al abrirlo
//! o el que corresponda a su carpeta (`paths`), sin tocar la cuenta global del sistema.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use crate::config::{Config, Profile};

pub fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(p)),
        None if p == "~" => dirs::home_dir().unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
}

pub fn by_name<'a>(cfg: &'a Config, name: &str) -> Option<&'a Profile> {
    cfg.profiles.iter().find(|p| p.name == name)
}

/// El perfil cuya carpeta contiene `cwd` (gana la ruta más larga); si ninguna, el marcado `default`.
pub fn for_cwd<'a>(cfg: &'a Config, cwd: Option<&Path>) -> Option<&'a Profile> {
    let by_path = cwd.and_then(|cwd| {
        cfg.profiles
            .iter()
            .flat_map(|p| p.paths.iter().map(move |path| (p, expand(path))))
            .filter(|(_, path)| cwd.starts_with(path))
            .max_by_key(|(_, path)| path.as_os_str().len())
            .map(|(p, _)| p)
    });
    by_path.or_else(|| cfg.profiles.iter().find(|p| p.default))
}

/// Carpeta de config de Claude del perfil (`CLAUDE_CONFIG_DIR`); `None` = la normal, ~/.claude.
pub fn claude_dir(p: Option<&Profile>) -> Option<PathBuf> {
    p.and_then(|p| p.claude_config_dir.as_deref()).map(expand)
}

/// Variables de entorno que el perfil le pone al panel.
pub fn env(p: &Profile) -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("NICTALOPE_PROFILE".into(), p.name.clone());
    if let Some(dir) = claude_dir(Some(p)) {
        env.insert("CLAUDE_CONFIG_DIR".into(), dir.to_string_lossy().into_owned());
    }
    if let Some(dir) = &p.codex_home {
        env.insert("CODEX_HOME".into(), expand(dir).to_string_lossy().into_owned());
    }
    if let Some(user) = &p.github_user {
        // El token sale del llavero de `gh` y solo vive en el entorno de este panel.
        if let Some(token) = gh_token(user) {
            env.insert("GH_TOKEN".into(), token.clone());
            env.insert("GITHUB_TOKEN".into(), token);
        }
    }
    if let Some(name) = &p.git_name {
        env.insert("GIT_AUTHOR_NAME".into(), name.clone());
        env.insert("GIT_COMMITTER_NAME".into(), name.clone());
    }
    if let Some(email) = &p.git_email {
        env.insert("GIT_AUTHOR_EMAIL".into(), email.clone());
        env.insert("GIT_COMMITTER_EMAIL".into(), email.clone());
    }
    // Los valores `secret:nombre` salen de la bóveda (llavero del sistema).
    let (resolved, _missing) = crate::secrets::resolve_env(&p.env);
    env.extend(resolved);
    env
}

/// Token de `gh` para una cuenta ya logueada (`gh auth login`), cacheado en memoria.
fn gh_token(user: &str) -> Option<String> {
    static CACHE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some(t) = cache.get(user) {
        return Some(t.clone());
    }
    // Abierta desde el Dock no hay PATH de Homebrew: se prueban las rutas habituales.
    let gh = crate::platform::gh_candidates().iter().copied().find(|p| !Path::new(p).is_absolute() || Path::new(p).exists())?;
    let out =
        Command::new(gh).args(["auth", "token", "-u", user]).env_remove("GITHUB_TOKEN").env_remove("GH_TOKEN").output().ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || token.is_empty() {
        return None;
    }
    cache.insert(user.to_string(), token.clone());
    Some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_path_wins_and_default_is_fallback() {
        let mut cfg = Config::default();
        let p = |name: &str, paths: &[&str], default: bool| Profile {
            name: name.into(),
            paths: paths.iter().map(|s| s.to_string()).collect(),
            default,
            ..Default::default()
        };
        cfg.profiles = vec![p("Personal", &["/a"], true), p("Trabajo", &["/a/work"], false)];
        assert_eq!(for_cwd(&cfg, Some(Path::new("/a/work/repo"))).unwrap().name, "Trabajo");
        assert_eq!(for_cwd(&cfg, Some(Path::new("/a/x"))).unwrap().name, "Personal");
        assert_eq!(for_cwd(&cfg, Some(Path::new("/z"))).unwrap().name, "Personal");
    }
}
