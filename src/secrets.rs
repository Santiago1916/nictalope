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

#[cfg_attr(test, allow(dead_code))]
const SERVICE: &str = "nictalope";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SecretMeta {
    pub name: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub created: String,
}

#[cfg(not(test))]
fn index_path() -> std::path::PathBuf {
    crate::config::data_dir().join("secrets.json")
}

/// En los tests, la lista de nombres va a una carpeta temporal propia de cada hilo.
#[cfg(test)]
fn index_path() -> std::path::PathBuf {
    let thread = format!("{:?}", std::thread::current().id()).replace(|c: char| !c.is_ascii_alphanumeric(), "");
    std::env::temp_dir().join(format!("nictalope-secrets-test-{}-{thread}", std::process::id())).join("secrets.json")
}

/// La capa del llavero del sistema: lo único que toca los valores. En los tests es un mapa en
/// memoria (por hilo), así ningún test escribe ni lee el llavero real de quien los corre.
#[cfg(not(test))]
mod keychain {
    use super::SERVICE;

    pub fn set(name: &str, value: &str) -> Result<(), String> {
        keyring::Entry::new(SERVICE, name).and_then(|e| e.set_password(value)).map_err(|e| e.to_string())
    }

    pub fn get(name: &str) -> Result<String, String> {
        keyring::Entry::new(SERVICE, name).and_then(|e| e.get_password()).map_err(|e| e.to_string())
    }

    pub fn delete(name: &str) {
        if let Ok(e) = keyring::Entry::new(SERVICE, name) {
            let _ = e.delete_credential();
        }
    }
}

#[cfg(test)]
mod keychain {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static MEM: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    }

    pub fn set(name: &str, value: &str) -> Result<(), String> {
        MEM.with(|m| m.borrow_mut().insert(name.into(), value.into()));
        Ok(())
    }

    pub fn get(name: &str) -> Result<String, String> {
        MEM.with(|m| m.borrow().get(name).cloned()).ok_or_else(|| "no está".into())
    }

    pub fn delete(name: &str) {
        MEM.with(|m| m.borrow_mut().remove(name));
    }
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
    keychain::set(name, value)?;
    let mut all = list();
    all.retain(|s| s.name != name);
    all.push(SecretMeta { name: name.into(), note: note.into(), created: today() });
    all.sort_by(|a, b| a.name.cmp(&b.name));
    write_index(&all);
    Ok(())
}

pub fn get(name: &str) -> Result<String, String> {
    keychain::get(name)
}

/// Hay un secreto guardado con ese nombre (según la lista; no lee el valor).
pub fn exists(name: &str) -> bool {
    list().iter().any(|s| s.name == name)
}

pub fn delete(name: &str) -> Result<(), String> {
    keychain::delete(name);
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

    /// Guardar, reemplazar y borrar con el llavero simulado: la lista solo tiene nombres.
    #[test]
    fn save_replace_and_delete_keep_values_out_of_the_index() {
        let _ = std::fs::remove_file(index_path());
        save("nictalope-demo-a", "valor-de-prueba-1", "nota").unwrap();
        assert!(exists("nictalope-demo-a"));
        assert_eq!(get("nictalope-demo-a").unwrap(), "valor-de-prueba-1");
        save("nictalope-demo-a", "valor-de-prueba-2", "nota").unwrap();
        assert_eq!(get("nictalope-demo-a").unwrap(), "valor-de-prueba-2");
        assert_eq!(list().len(), 1);
        let index = std::fs::read_to_string(index_path()).unwrap();
        assert!(index.contains("nictalope-demo-a") && !index.contains("valor-de-prueba"));
        assert!(save("Con Espacio", "x", "").is_err() && save("vacio", "", "").is_err());
        delete("nictalope-demo-a").unwrap();
        assert!(!exists("nictalope-demo-a") && get("nictalope-demo-a").is_err());
        let _ = std::fs::remove_dir_all(index_path().parent().unwrap());
    }
}
