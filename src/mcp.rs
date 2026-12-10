//! MCP compartido: un solo archivo (`~/.config/nictalope/mcp.toml`) con tus servidores MCP, y
//! nictalope se los pasa a cada agente al abrirlo, sin tocar la configuración de cada uno.
//!
//! - **Claude Code:** `--mcp-config <archivo>` por sesión. El archivo no lleva secretos: usa
//!   `${NICTALOPE_SECRET_X}` y el valor va solo en el entorno de ese panel.
//! - **Codex:** `-c mcp_servers.<nombre>...` por sesión (servidores sin secretos).
//! - **agy:** no tiene MCP por sesión (`--settings` rechaza `mcpServers`), así que se ofrece
//!   «Sincronizar con agy», que corre `agy mcp add` con confirmación porque escribe en su config.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use serde::Deserialize;

use crate::secrets;

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct McpServer {
    pub name: String,
    /// Servidor local (stdio).
    pub command: Option<String>,
    pub args: Vec<String>,
    /// Servidor remoto (http/sse).
    pub url: Option<String>,
    pub headers: HashMap<String, String>,
    /// Variables del servidor; un valor `secret:nombre` sale de la bóveda.
    pub env: HashMap<String, String>,
    /// Names of variables from the pane's environment to pass through as they are (Codex only: it
    /// starts stdio servers with a minimal environment). Only the names go on the command line.
    pub env_vars: Vec<String>,
    /// A qué agentes se pasa (vacío = todos).
    pub agents: Vec<String>,
    /// En qué perfiles (vacío = todos).
    pub profiles: Vec<String>,
    pub disabled: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct McpFile {
    servers: Vec<McpServer>,
}

pub fn path() -> PathBuf {
    crate::config::config_path().parent().map(|p| p.join("mcp.toml")).unwrap_or_else(|| PathBuf::from("mcp.toml"))
}

/// Lee `mcp.toml`; si no existe, deja una plantilla comentada.
pub fn load() -> Result<Vec<McpServer>, String> {
    let p = path();
    if !p.exists() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, TEMPLATE);
    }
    let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
    let file: McpFile = toml::from_str(&text).map_err(|e| format!("mcp.toml: {e}"))?;
    Ok(file.servers.into_iter().filter(|s| !s.disabled && !s.name.is_empty()).collect())
}

/// The `nictalope mcp` server (the agents' API as MCP tools), for `[api] mcp = true`. It runs this
/// same binary, inside the pane, so it carries the pane's token (Codex is told to pass it through,
/// by name, with `env_vars`).
pub fn nictalope_server() -> Option<McpServer> {
    let exe = std::env::current_exe().ok()?;
    Some(McpServer {
        name: "nictalope".into(),
        command: Some(exe.to_string_lossy().into_owned()),
        args: vec!["mcp".into()],
        env_vars: ["NICTALOPE_HOOK_ADDR", "NICTALOPE_HOOK_TOKEN", "NICTALOPE_PANE_ID"].map(String::from).to_vec(),
        agents: vec!["claude".into(), "codex".into()],
        ..Default::default()
    })
}

/// El agente de un comando de lanzamiento (`claude --model x` → claude).
pub fn agent_of(command: &str) -> Option<&'static str> {
    let first = command.split_whitespace().next()?;
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first).trim_end_matches(".exe");
    match name {
        "claude" => Some("claude"),
        "codex" => Some("codex"),
        "agy" | "antigravity" => Some("agy"),
        _ => None,
    }
}

pub fn applies(s: &McpServer, agent: &str, profile: Option<&str>) -> bool {
    let agent_ok = s.agents.is_empty() || s.agents.iter().any(|a| a == agent || (a == "antigravity" && agent == "agy"));
    let profile_ok = s.profiles.is_empty() || profile.is_some_and(|p| s.profiles.iter().any(|x| x == p));
    agent_ok && profile_ok
}

/// Lo que se agrega al lanzar un agente.
#[derive(Default, Debug)]
pub struct Injection {
    pub command: String,
    /// Variables para el entorno del panel (los secretos).
    pub env: HashMap<String, String>,
    pub servers: Vec<String>,
    pub missing_secrets: Vec<String>,
}

/// Reemplaza `secret:x` por `${NICTALOPE_SECRET_X}` y junta el valor para el entorno del panel.
fn indirect(value: &str, env: &mut HashMap<String, String>, missing: &mut Vec<String>) -> String {
    match secrets::reference(value) {
        Some(name) => {
            let var = secrets::env_var(name);
            match secrets::get(name) {
                Ok(v) => {
                    env.insert(var.clone(), v);
                }
                Err(_) => missing.push(name.to_string()),
            }
            format!("${{{var}}}")
        }
        None => value.to_string(),
    }
}

pub fn inject(command: &str, servers: &[McpServer], profile: Option<&str>) -> Injection {
    let mut inj = Injection { command: command.to_string(), ..Default::default() };
    let Some(agent) = agent_of(command) else { return inj };
    let chosen: Vec<&McpServer> = servers.iter().filter(|s| applies(s, agent, profile)).collect();
    if chosen.is_empty() {
        return inj;
    }
    match agent {
        "claude" => {
            let mut map = BTreeMap::new();
            for s in &chosen {
                let mut obj = serde_json::Map::new();
                if let Some(url) = &s.url {
                    obj.insert("type".into(), "http".into());
                    obj.insert("url".into(), url.clone().into());
                    let headers: serde_json::Map<String, serde_json::Value> = s
                        .headers
                        .iter()
                        .map(|(k, v)| (k.clone(), indirect(v, &mut inj.env, &mut inj.missing_secrets).into()))
                        .collect();
                    if !headers.is_empty() {
                        obj.insert("headers".into(), headers.into());
                    }
                } else if let Some(cmd) = &s.command {
                    obj.insert("command".into(), cmd.clone().into());
                    obj.insert("args".into(), s.args.clone().into());
                } else {
                    continue;
                }
                let env: serde_json::Map<String, serde_json::Value> =
                    s.env.iter().map(|(k, v)| (k.clone(), indirect(v, &mut inj.env, &mut inj.missing_secrets).into())).collect();
                if !env.is_empty() {
                    obj.insert("env".into(), env.into());
                }
                map.insert(s.name.clone(), serde_json::Value::Object(obj));
                inj.servers.push(s.name.clone());
            }
            let json = serde_json::json!({ "mcpServers": map });
            let dir = crate::paths::data_dir().join("mcp");
            let file = dir.join(format!("claude-{}.json", profile.unwrap_or("default")));
            crate::state::write_private(&file, &serde_json::to_string_pretty(&json).unwrap_or_default());
            inj.command = format!("{command} --mcp-config {}", shell_quote(&file.to_string_lossy()));
        }
        "codex" => {
            for s in &chosen {
                // Codex no expande variables en su config: los servidores con secretos no se pasan por línea de comandos.
                let has_secret = s.env.values().chain(s.headers.values()).any(|v| secrets::reference(v).is_some());
                if has_secret {
                    continue;
                }
                let key = format!("mcp_servers.{}", s.name);
                let mut parts = Vec::new();
                if let Some(url) = &s.url {
                    parts.push(format!("{key}.url={}", toml_str(url)));
                } else if let Some(cmd) = &s.command {
                    parts.push(format!("{key}.command={}", toml_str(cmd)));
                    let args = s.args.iter().map(|a| toml_str(a)).collect::<Vec<_>>().join(",");
                    parts.push(format!("{key}.args=[{args}]"));
                } else {
                    continue;
                }
                if !s.env.is_empty() {
                    let env = s.env.iter().map(|(k, v)| format!("{k}={}", toml_str(v))).collect::<Vec<_>>().join(",");
                    parts.push(format!("{key}.env={{{env}}}"));
                }
                if !s.env_vars.is_empty() && s.command.is_some() && s.url.is_none() {
                    let names = s.env_vars.iter().map(|v| toml_str(v)).collect::<Vec<_>>().join(",");
                    parts.push(format!("{key}.env_vars=[{names}]"));
                }
                for p in parts {
                    inj.command.push_str(&format!(" -c {}", shell_quote(&p)));
                }
                inj.servers.push(s.name.clone());
            }
        }
        _ => {}
    }
    inj
}

/// Comandos `agy mcp add ...` para sincronizar (agy no tiene MCP por sesión).
/// Devuelve (nombre, argumentos) por servidor; los secretos se resuelven aquí.
pub fn agy_sync_commands(servers: &[McpServer], profile: Option<&str>) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for s in servers.iter().filter(|s| applies(s, "agy", profile)) {
        let (env, _) = secrets::resolve_env(&s.env);
        let (headers, _) = secrets::resolve_env(&s.headers);
        let mut args = vec!["mcp".to_string(), "add".to_string()];
        for (k, v) in &env {
            args.push("--env".into());
            args.push(format!("{k}={v}"));
        }
        for (k, v) in &headers {
            args.push("--header".into());
            args.push(format!("{k}: {v}"));
        }
        args.push(s.name.clone());
        match (&s.url, &s.command) {
            (Some(url), _) => args.push(url.clone()),
            (None, Some(cmd)) => {
                args.push("--".into());
                args.push(cmd.clone());
                args.extend(s.args.iter().cloned());
            }
            _ => continue,
        }
        out.push((s.name.clone(), args));
    }
    out
}

fn toml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Comillas para el shell del panel (POSIX en macOS/Linux, PowerShell en Windows).
pub fn shell_quote(s: &str) -> String {
    if cfg!(windows) { format!("'{}'", s.replace('\'', "''")) } else { format!("'{}'", s.replace('\'', "'\\''")) }
}

const TEMPLATE: &str = r##"# nictalope — servidores MCP compartidos entre agentes
# Cada servidor de aquí se le pasa a Claude Code (y a Codex) al abrirlo desde nictalope,
# sin tocar la configuración de cada agente. Para agy: barra de búsqueda › «Sincronizar MCP con agy».
#
# Un valor "secret:nombre" sale de la bóveda de secretos (llavero del sistema):
# guárdalo desde la barra de búsqueda › «Guardar un secreto».
#
# [[servers]]
# name = "bitbucket"
# command = "npx"
# args = ["-y", "@aashari/mcp-server-atlassian-bitbucket"]
# env = { ATLASSIAN_USER_EMAIL = "tu@correo.com", ATLASSIAN_API_TOKEN = "secret:bitbucket" }
# env_vars = ["HOME"]                     # Codex: variables del panel que pasan tal cual (solo el nombre)
# agents = ["claude", "codex", "agy"]     # vacío = todos
# profiles = ["Trabajo"]                  # vacío = todos
#
# [[servers]]
# name = "playwright"
# command = "npx"
# args = ["@playwright/mcp@latest"]
#
# [[servers]]
# name = "remoto"
# url = "https://ejemplo.com/mcp"
# headers = { Authorization = "secret:token-remoto" }
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, agents: &[&str]) -> McpServer {
        McpServer {
            name: name.into(),
            command: Some("npx".into()),
            args: vec!["-y".into(), "pkg".into()],
            agents: agents.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn template_parses_and_agents_are_detected() {
        let f: McpFile = toml::from_str(TEMPLATE).unwrap();
        assert!(f.servers.is_empty());
        assert_eq!(agent_of("claude --model haiku"), Some("claude"));
        assert_eq!(agent_of("/usr/local/bin/codex"), Some("codex"));
        assert_eq!(agent_of("npm run dev"), None);
    }

    #[test]
    fn filters_by_agent_and_profile() {
        let mut s = server("bb", &["claude"]);
        assert!(applies(&s, "claude", None));
        assert!(!applies(&s, "codex", None));
        s.profiles = vec!["Trabajo".into()];
        assert!(!applies(&s, "claude", Some("Personal")));
        assert!(applies(&s, "claude", Some("Trabajo")));
    }

    #[test]
    fn codex_gets_config_overrides() {
        let inj = inject("codex", &[server("fs", &[])], None);
        assert!(inj.command.contains("mcp_servers.fs.command=\"npx\""), "{}", inj.command);
        assert_eq!(inj.servers, vec!["fs"]);
        // Un comando que no es de un agente no se toca.
        assert_eq!(inject("npm test", &[server("fs", &[])], None).command, "npm test");
    }

    #[test]
    fn codex_gets_the_api_env_by_name_for_the_nictalope_server() {
        let s = nictalope_server().unwrap();
        let inj = inject("codex", std::slice::from_ref(&s), None);
        let expected = shell_quote(
            "mcp_servers.nictalope.env_vars=[\"NICTALOPE_HOOK_ADDR\",\"NICTALOPE_HOOK_TOKEN\",\"NICTALOPE_PANE_ID\"]",
        );
        assert!(inj.command.contains(&format!(" -c {expected}")), "{}", inj.command);
        assert!(inj.command.contains("mcp_servers.nictalope.args=[\"mcp\"]"), "{}", inj.command);
        // Only names: no `KEY=value` for the token and nothing goes to the pane's env.
        assert!(!inj.command.contains("NICTALOPE_HOOK_TOKEN="), "{}", inj.command);
        assert!(inj.env.is_empty());
        // A server without env_vars gets no such override.
        assert!(!inject("codex", &[server("fs", &[])], None).command.contains("env_vars"));
    }
}
