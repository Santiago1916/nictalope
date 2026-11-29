//! Bóveda local de secretos: los valores viven en el llavero del sistema (Keychain en macOS,
//! Credential Manager en Windows, Secret Service en Linux), cifrados por el sistema operativo.
//! nictalope solo guarda la lista de nombres (`secrets.json`, sin valores).
//!
//! Se usan con referencias `secret:nombre` en `mcp.toml` y en el `env` de los perfiles: el valor
//! se inyecta como variable de entorno solo en el panel que lo necesita. Ojo: un agente puede
//! leer las variables de su entorno, y lo que lee viaja al servidor de su modelo. Por eso conviene
//! usar tokens con permisos acotados y revocables, no contraseñas de cuentas personales.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

const SERVICE: &str = "nictalope";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SecretMeta {
    pub name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub created: String,
}

fn index_path() -> std::path::PathBuf {
    crate::config::data_dir().join("secrets.json")
}

pub fn list() -> Vec<SecretMeta> {
    std::fs::read_to_string(index_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_index(list: &[SecretMeta]) {
    if let Ok(json) = serde_json::to_string_pretty(list) {
        crate::state::write_private(&index_path(), &json);
    }
}

/// Nombres en minúscula con letras, números, `-` y `_` (se usan en variables de entorno).
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

pub fn save(name: &str, value: &str, note: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err("nombre inválido".into());
    }
    if value.is_empty() {
        return Err("valor vacío".into());
    }
    let entry = keyring::Entry::new(SERVICE, name).map_err(|e| e.to_string())?;
    entry.set_password(value).map_err(|e| e.to_string())?;
    let mut all = list();
    all.retain(|s| s.name != name);
    all.push(SecretMeta { name: name.into(), note: note.into(), created: today() });
    all.sort_by(|a, b| a.name.cmp(&b.name));
    write_index(&all);
    Ok(())
}

pub fn get(name: &str) -> Result<String, String> {
    keyring::Entry::new(SERVICE, name).and_then(|e| e.get_password()).map_err(|e| e.to_string())
}

pub fn delete(name: &str) -> Result<(), String> {
    if let Ok(e) = keyring::Entry::new(SERVICE, name) {
        let _ = e.delete_credential();
    }
    let mut all = list();
    all.retain(|s| s.name != name);
    write_index(&all);
    Ok(())
}

/// `"secret:dropi"` → `Some("dropi")`.
pub fn reference(value: &str) -> Option<&str> {
    value.strip_prefix("secret:").map(str::trim).filter(|n| valid_name(n))
}

/// Variable de entorno con la que un secreto llega a un panel.
pub fn env_var(name: &str) -> String {
    format!("NICTALOPE_SECRET_{}", name.to_uppercase().replace('-', "_"))
}

/// Resuelve las referencias `secret:` de un mapa de variables. Devuelve el mapa con los valores
/// y la lista de secretos que no se encontraron (para avisar sin abortar el arranque).
pub fn resolve_env(env: &HashMap<String, String>) -> (HashMap<String, String>, Vec<String>) {
    let mut out = HashMap::new();
    let mut missing = Vec::new();
    for (k, v) in env {
        match reference(v) {
            Some(name) => match get(name) {
                Ok(val) => {
                    out.insert(k.clone(), val);
                }
                Err(_) => missing.push(name.to_string()),
            },
            None => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    (out, missing)
}

fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = secs / 86_400;
    // Fecha civil a partir de días desde 1970 (algoritmo de Howard Hinnant).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_and_names() {
        assert_eq!(reference("secret:dropi"), Some("dropi"));
        assert_eq!(reference("secret:Mi Clave"), None);
        assert_eq!(reference("texto normal"), None);
        assert!(valid_name("bitbucket-token"));
        assert!(!valid_name("con espacio"));
        assert_eq!(env_var("bitbucket-token"), "NICTALOPE_SECRET_BITBUCKET_TOKEN");
        assert_eq!(today().len(), 10);
    }
}
