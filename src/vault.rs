//! La sección «Claves» de ⚙ Ajustes: la bóveda de secretos (secrets.rs) vista desde el panel.
//! Lista las claves guardadas (solo el nombre), dónde se usa cada una (`secret:nombre` en
//! `mcp.toml` y en los perfiles de config.toml) y las referencias a claves que no existen.
//!
//! Los valores nunca pasan por aquí salvo al escribirlos: van directo al llavero con
//! `secrets::save` y el campo oculto se pisa con ceros apenas termina (ver `Hidden`). Nada de lo
//! de esta sección entra al borrador del panel ni a config.toml.

use crate::secrets::{self, SecretMeta};

/// Dónde aparece una referencia `secret:nombre`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Un servidor de `mcp.toml` (en `env` o `headers`); `key` es la variable o cabecera.
    Mcp { server: String, key: String },
    /// El `env` de un perfil de config.toml.
    Profile { profile: String, key: String },
}

impl Place {
    /// «mcp.toml › atlassian (ATLASSIAN_API_TOKEN)» o «perfil trabajo (GITLAB_TOKEN)».
    pub fn label(&self) -> String {
        match self {
            Place::Mcp { server, key } => crate::i18n::tf("vault.in_mcp", &[("server", server), ("key", key)]),
            Place::Profile { profile, key } => crate::i18n::tf("vault.in_profile", &[("profile", profile), ("key", key)]),
        }
    }
}

/// Una referencia encontrada en los archivos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub name: String,
    pub place: Place,
}

/// Las referencias de `mcp.toml` (`[[servers]]`, también los desactivados).
pub fn scan_mcp(text: &str) -> Vec<Use> {
    scan(text, "servers", |server, key| Place::Mcp { server, key })
}

/// Las referencias de los perfiles de config.toml (`[[profiles]]`).
pub fn scan_profiles(text: &str) -> Vec<Use> {
    scan(text, "profiles", |profile, key| Place::Profile { profile, key })
}

fn scan(text: &str, array: &str, place: impl Fn(String, String) -> Place) -> Vec<Use> {
    let Ok(doc) = toml::from_str::<toml::Table>(text) else { return Vec::new() };
    let Some(items) = doc.get(array).and_then(|a| a.as_array()) else { return Vec::new() };
    let mut out = Vec::new();
    for item in items {
        let Some(table) = item.as_table() else { continue };
        let owner = table.get("name").and_then(|n| n.as_str()).unwrap_or("?").to_string();
        for (k, v) in table {
            walk(v, k, &mut |key, value| {
                if let Some(name) = secrets::reference(value) {
                    out.push(Use { name: name.to_string(), place: place(owner.clone(), key.to_string()) });
                }
            });
        }
    }
    out
}

/// Recorre los textos de un valor TOML; `key` es la clave más cercana.
fn walk(v: &toml::Value, key: &str, f: &mut dyn FnMut(&str, &str)) {
    match v {
        toml::Value::String(s) => f(key, s),
        toml::Value::Array(a) => a.iter().for_each(|x| walk(x, key, f)),
        toml::Value::Table(t) => t.iter().for_each(|(k, x)| walk(x, k, f)),
        _ => {}
    }
}

/// Una fila de la lista: una clave guardada, o una referencia a una que falta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// Está en el llavero (según la lista de nombres). `false` = la usa algo pero no existe.
    pub stored: bool,
    pub note: String,
    pub uses: Vec<Place>,
}

/// Las guardadas primero (por nombre) y después las que faltan.
pub fn rows(stored: &[SecretMeta], uses: &[Use]) -> Vec<Row> {
    let places = |name: &str| {
        let mut v: Vec<Place> = Vec::new();
        for u in uses.iter().filter(|u| u.name == name) {
            if !v.contains(&u.place) {
                v.push(u.place.clone());
            }
        }
        v
    };
    let mut out: Vec<Row> =
        stored.iter().map(|s| Row { name: s.name.clone(), stored: true, note: s.note.clone(), uses: places(&s.name) }).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    let mut missing: Vec<&str> = uses.iter().map(|u| u.name.as_str()).filter(|n| !stored.iter().any(|s| s.name == *n)).collect();
    missing.sort();
    missing.dedup();
    out.extend(missing.into_iter().map(|n| Row { name: n.into(), stored: false, note: String::new(), uses: places(n) }));
    out
}

/// Lee la lista de nombres y los dos archivos (`mcp.toml` y config.toml). No lee ningún valor.
pub fn load() -> Vec<Row> {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let mut uses = scan_mcp(&read(crate::mcp::path()));
    uses.extend(scan_profiles(&read(crate::config::config_path())));
    rows(&secrets::list(), &uses)
}

/// `secret:nombre`: lo que se pega en `mcp.toml` o en un perfil.
pub fn reference(name: &str) -> String {
    format!("secret:{name}")
}

/// El nombre como se guarda (sin espacios alrededor y en minúscula).
pub fn normalize(name: &str) -> String {
    name.trim().to_lowercase()
}

/// Revisa el formulario antes de tocar el llavero. El error es una clave de i18n.
pub fn check(name: &str, value: &Hidden) -> Result<String, &'static str> {
    let name = normalize(name);
    if !secrets::valid_name(&name) {
        return Err("vault.bad_name");
    }
    if value.is_empty() {
        return Err("vault.empty_value");
    }
    Ok(name)
}

/// Escribe el valor en el llavero (agrega o reemplaza) y pisa el campo con ceros, salga bien o
/// mal. Un formulario incompleto no llega al llavero y conserva lo escrito. Devuelve el nombre.
pub fn store(name: &str, value: &mut Hidden, note: &str) -> Result<String, String> {
    let name = check(name, value).map_err(|k| crate::i18n::t(k).to_string())?;
    let r = secrets::save(&name, value.text(), note);
    value.wipe();
    r.map(|_| name)
}

/// La nota que ya tenía una clave (al reemplazar el valor se conserva).
pub fn note_of(name: &str) -> String {
    secrets::list().into_iter().find(|s| s.name == name).map(|s| s.note).unwrap_or_default()
}

/// Tamaño reservado del campo: así escribir no lo hace crecer (y no deja copias sueltas en memoria).
const HIDDEN_CAPACITY: usize = 1024;

/// El texto de un campo de contraseña. No se puede clonar ni imprimir, y al soltarlo (o con
/// `wipe`) sus bytes se pisan con ceros.
pub struct Hidden(String);

impl Default for Hidden {
    fn default() -> Self {
        Self(String::with_capacity(HIDDEN_CAPACITY))
    }
}

impl Hidden {
    /// Para el `TextEdit::password(true)`.
    pub fn buffer(&mut self) -> &mut String {
        &mut self.0
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Pisa con ceros todo el espacio reservado y lo deja vacío (con la misma capacidad).
    pub fn wipe(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        let cap = bytes.capacity();
        bytes.clear();
        bytes.resize(cap, 0);
        std::hint::black_box(&mut bytes);
        bytes.clear();
        self.0 = String::from_utf8(bytes).unwrap_or_default();
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        self.wipe();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MCP: &str = r#"
[[servers]]
name = "atlassian"
command = "npx"
env = { ATLASSIAN_USER_EMAIL = "persona@ejemplo.com", ATLASSIAN_API_TOKEN = "secret:atlassian" }

[[servers]]
name = "remoto"
url = "https://ejemplo.com/mcp"
headers = { Authorization = "secret:token-remoto" }
disabled = true

[[servers]]
name = "sin-secretos"
command = "uvx"
args = ["secret:no-es-env"]
"#;

    const CONFIG: &str = r#"
theme = "nord"

[[profiles]]
name = "trabajo"
env = { ATLASSIAN_API_TOKEN = "secret:atlassian", OTRO = "texto", MAL = "secret:Con Espacio" }

[[profiles]]
name = "casa"
env = { GITLAB = "secret:gitlab" }
"#;

    fn meta(name: &str) -> SecretMeta {
        SecretMeta { name: name.into(), note: String::new(), created: "2026-01-01".into() }
    }

    #[test]
    fn finds_references_in_mcp_and_profiles() {
        let mcp = scan_mcp(MCP);
        assert_eq!(mcp.len(), 3);
        assert_eq!(
            mcp[0],
            Use { name: "atlassian".into(), place: Place::Mcp { server: "atlassian".into(), key: "ATLASSIAN_API_TOKEN".into() } }
        );
        assert!(
            mcp.iter()
                .any(|u| u.name == "token-remoto"
                    && u.place == Place::Mcp { server: "remoto".into(), key: "Authorization".into() })
        );
        let profiles = scan_profiles(CONFIG);
        assert_eq!(profiles.len(), 2, "la referencia con espacio no es válida");
        assert!(
            profiles
                .iter()
                .any(|u| u.name == "gitlab" && u.place == Place::Profile { profile: "casa".into(), key: "GITLAB".into() })
        );
        assert!(scan_mcp("roto = [").is_empty() && scan_profiles("").is_empty());
    }

    #[test]
    fn rows_put_stored_first_and_mark_missing() {
        let mut uses = scan_mcp(MCP);
        uses.extend(scan_profiles(CONFIG));
        let rows = rows(&[meta("zeta"), meta("atlassian")], &uses);
        let names: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.stored)).collect();
        assert_eq!(
            names,
            [("atlassian", true), ("zeta", true), ("gitlab", false), ("no-es-env", false), ("token-remoto", false)]
        );
        assert_eq!(rows[0].uses.len(), 2, "mcp.toml y el perfil trabajo");
        assert!(rows[1].uses.is_empty());
    }

    #[test]
    fn places_have_a_label_in_every_language() {
        for lang in crate::i18n::Lang::ALL {
            crate::i18n::set(lang);
            let l = Place::Mcp { server: "atlassian".into(), key: "TOKEN".into() }.label();
            assert!(l.contains("atlassian") && l.contains("TOKEN"), "{l}");
            let l = Place::Profile { profile: "casa".into(), key: "GITLAB".into() }.label();
            assert!(l.contains("casa") && l.contains("GITLAB"), "{l}");
        }
        crate::i18n::set(crate::i18n::Lang::Es);
    }

    #[test]
    fn the_form_is_checked_before_the_keychain() {
        let mut v = Hidden::default();
        assert_eq!(check("  Mi-Token ", &v), Err("vault.empty_value"));
        v.buffer().push_str("valor-de-prueba");
        assert_eq!(check("  Mi-Token ", &v), Ok("mi-token".into()));
        assert_eq!(check("con espacio", &v), Err("vault.bad_name"));
        assert_eq!(check("", &v), Err("vault.bad_name"));
        // Un formulario incompleto no toca el llavero y conserva lo escrito.
        assert!(store("con espacio", &mut v, "").is_err());
        assert_eq!(v.text(), "valor-de-prueba");
        assert_eq!(reference("gitlab"), "secret:gitlab");
    }

    #[test]
    fn storing_writes_to_the_keychain_and_wipes_the_field() {
        let mut v = Hidden::default();
        v.buffer().push_str("valor-de-prueba");
        let name = store(" Nictalope-Demo-Vault ", &mut v, "nota").unwrap();
        assert_eq!(name, "nictalope-demo-vault");
        assert!(v.is_empty(), "el campo queda vacío");
        assert_eq!(secrets::get(&name).unwrap(), "valor-de-prueba");
        assert_eq!(note_of(&name), "nota");
        assert!(secrets::exists(&name));
        secrets::delete(&name).unwrap();
    }

    #[test]
    fn wipe_keeps_the_reserved_space() {
        let mut v = Hidden::default();
        let cap = v.buffer().capacity();
        v.buffer().push_str("abc");
        v.wipe();
        assert!(v.is_empty());
        assert_eq!(v.buffer().capacity(), cap);
        v.buffer().push_str("xyz");
        assert_eq!(v.text(), "xyz");
    }
}
