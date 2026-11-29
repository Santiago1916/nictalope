//! El mismo puente de estado para todos los agentes: Claude Code, Codex, agy (Antigravity) y opencode.
//!
//! Cada agente avisa a su manera (hooks de Claude, hooks de Codex por `-c`, `hooks.json` de agy,
//! plugin de opencode). Un adaptador por agente hace dos cosas:
//!
//! - **Al lanzar** (`launch`): agrega lo suyo al comando o al entorno del panel, sin tocar la
//!   configuración global del usuario ni archivos del proyecto.
//! - **Al recibir un evento** (`translate` / `reply`, del lado de `nictalope hook --agent <x>`):
//!   traduce el evento nativo al vocabulario de Claude (`UserPromptSubmit`, `Stop`, `PostToolUse`,
//!   `PermissionRequest`…), que es lo que entiende `handle_bridge`, y traduce la decisión del
//!   sidebar (formato de Claude) a la salida que espera ese agente.
//!
//! Agregar otro agente es agregar un adaptador a `ADAPTERS`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::config::IntegrationsConfig;

/// Un evento ya traducido: nombre al estilo de Claude y su JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    pub event: String,
    pub payload: Value,
}

impl Outgoing {
    fn new(event: &str, payload: Value) -> Self {
        Self { event: event.to_string(), payload }
    }
}

/// Lo que se agrega al lanzar el agente desde un panel.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Launch {
    pub command: String,
    pub env: Vec<(String, String)>,
}

pub trait AgentBridge: Sync {
    /// Nombre corto (`claude`, `codex`, `agy`, `opencode`): el de `nictalope hook --agent <x>`.
    fn id(&self) -> &'static str;
    /// ¿Este comando lanza este agente? (mira el nombre del programa).
    fn matches(&self, program: &str) -> bool;
    /// Prepara el lanzamiento. `exe` es el binario de nictalope; `cwd`, la carpeta del panel.
    /// `None` si no se pudo (el agente corre igual, con la heurística por salida).
    fn launch(&self, command: &str, exe: &str, cwd: Option<&Path>) -> Option<Launch>;
    /// Evento nativo → eventos para la app (puede ser ninguno o varios).
    fn translate(&self, event: &str, payload: Value) -> Vec<Outgoing>;
    /// Qué imprimir en la salida del hook. `answer` es la decisión del sidebar (formato de
    /// Claude) si el evento la esperó y llegó a tiempo.
    fn reply(&self, event: &str, answer: Option<&str>) -> Option<String>;
}

pub static ADAPTERS: &[&dyn AgentBridge] = &[&Claude, &Codex, &Agy, &OpenCode];

pub fn by_id(id: &str) -> Option<&'static dyn AgentBridge> {
    ADAPTERS.iter().copied().find(|a| a.id() == id)
}

/// El adaptador del programa que abre `command` (la primera palabra, sin ruta ni `.exe`).
pub fn for_command(command: &str) -> Option<&'static dyn AgentBridge> {
    let first = command.split_whitespace().next()?;
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first).trim_end_matches(".exe");
    ADAPTERS.iter().copied().find(|a| a.matches(name))
}

/// ¿El puente de este agente está prendido en la config?
pub fn enabled(id: &str, cfg: &IntegrationsConfig) -> bool {
    match id {
        "claude" => cfg.claude.hooks,
        "codex" => cfg.agents.codex,
        "agy" => cfg.agents.agy,
        "opencode" => cfg.agents.opencode,
        _ => false,
    }
}

/// Lo que app.rs llama al abrir un panel con un comando.
pub fn launch(command: &str, cfg: &IntegrationsConfig, cwd: Option<&Path>) -> Option<Launch> {
    let adapter = for_command(command)?;
    if !enabled(adapter.id(), cfg) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    adapter.launch(command, &exe.to_string_lossy(), cwd)
}

/// Inserta `extra` justo después del programa (antes del resto de los argumentos): así no lo
/// tragan los parsers que dejan de leer opciones en el primer argumento suelto (agy).
fn insert_after_program(command: &str, extra: &str) -> String {
    let trimmed = command.trim_start();
    let lead = &command[..command.len() - trimmed.len()];
    match trimmed.find(char::is_whitespace) {
        Some(i) => format!("{lead}{} {extra}{}", &trimmed[..i], &trimmed[i..]),
        None => format!("{lead}{trimmed} {extra}"),
    }
}

/// Comando del hook: `'<nictalope>' hook --agent <id> <Evento>`.
fn hook_command(exe: &str, agent: &str, event: &str) -> String {
    format!("{} hook --agent {agent} {event}", crate::mcp::shell_quote(exe))
}

/// Ruta absoluta (las relativas, contra la carpeta del agente).
fn absolute(path: &str, cwd: Option<&str>) -> String {
    let p = Path::new(path);
    match cwd {
        Some(c) if p.is_relative() => Path::new(c).join(p).to_string_lossy().into_owned(),
        _ => path.to_string(),
    }
}

fn edited(file: String) -> Outgoing {
    Outgoing::new("PostToolUse", json!({"tool_input": {"file_path": file}}))
}

/// Archivos de un parche al estilo de Codex (`*** Update File: x`, `*** Add File: x`…).
pub fn patch_files(patch: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in patch.lines() {
        let line = line.trim();
        let path = ["*** Update File:", "*** Add File:", "*** Delete File:", "*** Move to:"]
            .iter()
            .find_map(|p| line.strip_prefix(p))
            .map(str::trim)
            .filter(|p| !p.is_empty());
        if let Some(p) = path
            && !out.iter().any(|o| o == p)
        {
            out.push(p.to_string());
        }
    }
    out
}

/// Respuesta del sidebar (formato de Claude) → «allow» / «deny» con su mensaje.
fn decision(answer: &str) -> Option<(String, Option<String>)> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let d = &v["hookSpecificOutput"]["decision"];
    let behavior = d["behavior"].as_str()?.to_string();
    Some((behavior, d["message"].as_str().map(str::to_string)))
}

// ------------------------------------------------------------------ Claude Code

/// Claude Code: hooks y statusLine por `--settings` (ya era así; ver `bridge.rs`).
pub struct Claude;

impl AgentBridge for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn matches(&self, program: &str) -> bool {
        program == "claude"
    }
    fn launch(&self, command: &str, exe: &str, _cwd: Option<&Path>) -> Option<Launch> {
        let path = crate::config::data_dir().join("hooks/claude-settings.json");
        let json = crate::bridge::claude_settings(exe);
        crate::state::write_private(&path, &serde_json::to_string_pretty(&json).ok()?);
        let command = format!("{command} --settings {}", crate::mcp::shell_quote(&path.to_string_lossy()));
        Some(Launch { command, env: Vec::new() })
    }
    fn translate(&self, event: &str, payload: Value) -> Vec<Outgoing> {
        vec![Outgoing::new(event, payload)]
    }
    fn reply(&self, _event: &str, answer: Option<&str>) -> Option<String> {
        answer.map(str::to_string)
    }
}

// ------------------------------------------------------------------ Codex

/// Codex: hooks por `-c hooks={...}` (capa de la sesión, no se escribe nada en `~/.codex`).
///
/// Codex solo corre los hooks que confiaste (`/hooks`), y la confianza se guarda por hash en
/// `hooks.state`. Esa tabla también se lee de la capa de la sesión, así que pasamos el hash de
/// nuestros propios hooks en el mismo `-c`: quedan confiados solo para esta ejecución y los tuyos
/// siguen pidiendo revisión como siempre (no usamos `--dangerously-bypass-hook-trust`).
pub struct Codex;

/// Eventos de Codex que se escuchan (mismo nombre y casi el mismo JSON que en Claude).
pub const CODEX_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "Stop",
    "SubagentStart",
    "SubagentStop",
    "PreCompact",
    "PostCompact",
];

/// Ruta sintética con la que Codex identifica la capa de `-c` (`<session-flags>/config.toml`).
const CODEX_SESSION_SOURCE: &str = "/<session-flags>/config.toml";

fn codex_event_key(event: &str) -> String {
    // PreToolUse → pre_tool_use (como `hook_event_key_label` de Codex).
    let mut out = String::new();
    for (i, c) in event.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn codex_timeout(event: &str) -> u64 {
    if event == "PermissionRequest" { crate::bridge::PERMISSION_WAIT.as_secs() + 30 } else { 10 }
}

/// Hash de confianza de un hook, igual que Codex (`hook_hash` + `version_for_toml`): SHA-256 del
/// JSON compacto con las claves ordenadas de `{event_name, hooks: [handler normalizado]}`.
pub fn codex_trust_hash(event: &str, command: &str, timeout: u64) -> String {
    use sha2::Digest;
    let cmd = serde_json::to_string(command).unwrap_or_default();
    let identity = format!(
        r#"{{"event_name":"{}","hooks":[{{"async":false,"command":{cmd},"timeout":{timeout},"type":"command"}}]}}"#,
        codex_event_key(event)
    );
    let digest = sha2::Sha256::digest(identity.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn toml_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// El valor de `-c hooks=...`: una tabla TOML en línea con los hooks y su confianza.
pub fn codex_hooks_override(exe: &str) -> String {
    let mut events = Vec::new();
    let mut state = Vec::new();
    for ev in CODEX_EVENTS {
        let cmd = hook_command(exe, "codex", ev);
        let timeout = codex_timeout(ev);
        events.push(format!("{ev}=[{{hooks=[{{type=\"command\",command={},timeout={timeout}}}]}}]", toml_str(&cmd)));
        let key = format!("{CODEX_SESSION_SOURCE}:{}:0:0", codex_event_key(ev));
        state.push(format!("{}={{trusted_hash={}}}", toml_str(&key), toml_str(&codex_trust_hash(ev, &cmd, timeout))));
    }
    format!("hooks={{{},state={{{}}}}}", events.join(","), state.join(","))
}

impl AgentBridge for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    fn matches(&self, program: &str) -> bool {
        program == "codex"
    }
    fn launch(&self, command: &str, exe: &str, _cwd: Option<&Path>) -> Option<Launch> {
        let extra = format!("-c {}", crate::mcp::shell_quote(&codex_hooks_override(exe)));
        Some(Launch { command: insert_after_program(command, &extra), env: Vec::new() })
    }
    fn translate(&self, event: &str, mut payload: Value) -> Vec<Outgoing> {
        // El transcript de Codex no tiene el formato del lector de Claude.
        if let Some(o) = payload.as_object_mut() {
            o.remove("transcript_path");
        }
        match event {
            "PostToolUse" => {
                let cwd = payload["cwd"].as_str().map(str::to_string);
                let input = &payload["tool_input"];
                let mut files: Vec<String> = Vec::new();
                if let Some(f) = input["file_path"].as_str().or(input["path"].as_str()) {
                    files.push(f.to_string());
                }
                let tool = payload["tool_name"].as_str().unwrap_or("");
                if tool == "apply_patch" || tool.ends_with("apply_patch") {
                    let patch = input["command"].as_str().or(input["patch"].as_str()).or(input["input"].as_str());
                    files.extend(patch.map(patch_files).unwrap_or_default());
                }
                files.into_iter().map(|f| edited(absolute(&f, cwd.as_deref()))).collect()
            }
            e if CODEX_EVENTS.contains(&e) => vec![Outgoing::new(e, payload)],
            _ => Vec::new(),
        }
    }
    fn reply(&self, event: &str, answer: Option<&str>) -> Option<String> {
        if event != "PermissionRequest" {
            return None;
        }
        // Mismo formato que Claude, pero Codex rechaza `updatedPermissions`: «en la sesión» = permitir.
        let (behavior, message) = decision(answer?)?;
        Some(match behavior.as_str() {
            "allow" => crate::bridge::allow(),
            _ => crate::bridge::deny(message.as_deref().unwrap_or("")),
        })
    }
}

// ------------------------------------------------------------------ agy (Antigravity)

/// agy: lee los hooks de `.agents/hooks.json` de cada carpeta del espacio de trabajo, también de
/// las que se suman con `--add-dir`. nictalope suma una carpeta propia (temporal y privada) con su
/// `hooks.json`: ni `~/.gemini` ni el proyecto se tocan.
///
/// agy ordena las carpetas alfabéticamente y la primera hace de carpeta principal; si la nuestra
/// quedara antes que la del panel, el agente trabajaría ahí, así que en ese caso no se inyecta.
pub struct Agy;

/// Carpeta de los hooks de agy (privada del usuario; en macOS, `$TMPDIR`, que ordena después de
/// `/Users`, `/Volumes`, `/opt` y `/private/tmp`).
pub fn agy_hooks_dir() -> PathBuf {
    let root = if cfg!(target_os = "macos") {
        std::env::temp_dir()
    } else {
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(crate::config::data_dir)
    };
    root.join("nictalope-hooks")
}

/// Sin `PreToolUse`: exige una decisión en cada herramienta y, si el hook fallara (p. ej. si movieron
/// nictalope con agy abierto), agy bloquearía la herramienta. No hace falta para el estado.
pub const AGY_EVENTS: &[&str] = &["SessionStart", "PreInvocation", "PostToolUse", "Stop"];

pub fn agy_hooks_json(exe: &str) -> Value {
    let mut hooks = serde_json::Map::new();
    for ev in AGY_EVENTS {
        let handler = json!({"type": "command", "command": hook_command(exe, "agy", ev), "timeout": 10});
        let entry = if ev.ends_with("ToolUse") { json!([{"matcher": "*", "hooks": [handler]}]) } else { json!([handler]) };
        hooks.insert(ev.to_string(), entry);
    }
    json!({ "nictalope": hooks })
}

/// Herramientas de agy que escriben archivos (las de la doc y las que manda la versión 1.5).
fn agy_edits(tool: &str) -> bool {
    matches!(
        tool,
        "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "edit_file" | "create_file"
    ) || tool.contains("replace")
        || tool.starts_with("write")
}

/// La última respuesta del modelo, del final del transcript de agy (`PLANNER_RESPONSE`).
pub fn agy_last_message(transcript: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(transcript).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(512 * 1024);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    text.lines().rev().find_map(|line| {
        let v: Value = serde_json::from_str(line).ok()?;
        (v["type"] == "PLANNER_RESPONSE" && v["source"] == "MODEL")
            .then(|| v["content"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))?
    })
}

/// La carpeta del agente: la primera del espacio de trabajo que no es la de los hooks.
fn agy_cwd(payload: &Value) -> Option<String> {
    let ours = agy_hooks_dir();
    let is_ours = |p: &str| Path::new(p) == ours || p.ends_with("/nictalope-hooks");
    payload["workspacePaths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|p| !is_ours(p))
        .map(str::to_string)
        .or_else(|| payload["cwd"].as_str().filter(|p| !is_ours(p)).map(str::to_string))
}

impl AgentBridge for Agy {
    fn id(&self) -> &'static str {
        "agy"
    }
    fn matches(&self, program: &str) -> bool {
        matches!(program, "agy" | "antigravity")
    }
    fn launch(&self, command: &str, exe: &str, cwd: Option<&Path>) -> Option<Launch> {
        let dir = agy_hooks_dir();
        // Si la carpeta de los hooks quedara primera, agy la tomaría como la principal.
        if let Some(c) = cwd
            && c.to_string_lossy().as_ref() >= dir.to_string_lossy().as_ref()
        {
            return None;
        }
        let file = dir.join(".agents/hooks.json");
        crate::state::write_private(&file, &serde_json::to_string_pretty(&agy_hooks_json(exe)).ok()?);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let extra = format!("--add-dir {}", crate::mcp::shell_quote(&dir.to_string_lossy()));
        Some(Launch { command: insert_after_program(command, &extra), env: Vec::new() })
    }
    fn translate(&self, event: &str, payload: Value) -> Vec<Outgoing> {
        let cwd = agy_cwd(&payload);
        let sid = payload["conversationId"].clone();
        match event {
            "SessionStart" => vec![Outgoing::new("SessionStart", json!({"session_id": sid, "cwd": cwd}))],
            // Antes de cada llamada al modelo: está trabajando.
            "PreInvocation" => vec![Outgoing::new("UserPromptSubmit", json!({"session_id": sid, "cwd": cwd}))],
            "PostToolUse" => {
                let tool = payload["toolCall"]["name"].as_str().unwrap_or("");
                if !agy_edits(tool) || payload["error"].as_str().is_some_and(|e| !e.is_empty()) {
                    return Vec::new();
                }
                let args = &payload["toolCall"]["args"];
                ["Path", "TargetFile", "FilePath", "AbsolutePath", "path", "file_path"]
                    .iter()
                    .find_map(|k| args[*k].as_str())
                    .map(|f| vec![edited(absolute(f, cwd.as_deref()))])
                    .unwrap_or_default()
            }
            // Con tareas en segundo plano todavía no terminó.
            "Stop" if payload["fullyIdle"] != Value::Bool(false) => {
                let last = payload["transcriptPath"].as_str().and_then(|t| agy_last_message(Path::new(t)));
                vec![Outgoing::new("Stop", json!({"session_id": sid, "cwd": cwd, "last_assistant_message": last}))]
            }
            _ => Vec::new(),
        }
    }
    fn reply(&self, event: &str, _answer: Option<&str>) -> Option<String> {
        // Por si alguien engancha `PreToolUse`: exige una decisión (sin ella, o vacía, agy bloquea
        // la herramienta). Los pedidos de permiso de agy no pasan por aquí: el hook no sabe cuándo
        // agy va a preguntar, así que llegan a la bandeja por OSC 7501 (ver `agy_osc.rs`).
        Some(if event == "PreToolUse" { json!({"decision": "allow"}).to_string() } else { "{}".to_string() })
    }
}

// ------------------------------------------------------------------ opencode

/// opencode: un plugin propio (en la carpeta de datos) cargado por `OPENCODE_CONFIG_CONTENT`, que
/// opencode suma a tus configuraciones sin reemplazarlas. El plugin llama a `nictalope hook`.
pub struct OpenCode;

pub fn opencode_plugin_dir() -> PathBuf {
    crate::config::data_dir().join("hooks/opencode")
}

/// El plugin: API V2 (`setup`) y, para versiones viejas, la V1 (`server`). Solo depende de Node/Bun.
pub fn opencode_plugin_js(exe: &str) -> String {
    let exe = serde_json::to_string(exe).unwrap_or_default();
    OPENCODE_PLUGIN.replace("__NICTALOPE_EXE__", &exe)
}

const OPENCODE_PLUGIN: &str = r#"// Plugin de nictalope para opencode (lo genera nictalope; se reescribe en cada lanzamiento).
// Avisa a nictalope qué hace la sesión: trabajando, terminó, archivos editados y pedidos de permiso.
import { spawn } from "node:child_process"

const EXE = __NICTALOPE_EXE__

function send(event, payload) {
  return new Promise((resolve) => {
    let out = ""
    let child
    try {
      child = spawn(EXE, ["hook", "--agent", "opencode", event], { stdio: ["pipe", "pipe", "ignore"] })
    } catch {
      return resolve("")
    }
    child.stdout.on("data", (d) => (out += d))
    child.on("error", () => resolve(""))
    child.on("close", () => resolve(out.trim()))
    child.stdin.on("error", () => {})
    child.stdin.end(JSON.stringify(payload ?? {}))
  })
}

function lastText(messages) {
  const list = Array.isArray(messages) ? messages : messages?.messages
  if (!Array.isArray(list)) return undefined
  for (let i = list.length - 1; i >= 0; i--) {
    const m = list[i]
    const role = m?.role ?? m?.info?.role
    if (role !== "assistant") continue
    const parts = m.parts ?? m.content ?? []
    if (typeof parts === "string") return parts
    const text = parts.filter((p) => p?.type === "text" && typeof p.text === "string").map((p) => p.text).join("\n")
    if (text) return text
  }
  return undefined
}

export default {
  id: "nictalope",
  // API V2 de plugins.
  async setup(ctx) {
    const cwd = ctx?.location?.directory
    send("session.start", { cwd })
    await ctx.session.hook("prompt", (e) => {
      send("prompt", { sessionID: e?.sessionID, cwd })
    })
    await ctx.session.hook("experimental.idle", async (e) => {
      if (e?.background?.length) return
      let text
      try {
        text = lastText(await ctx.session.context({ sessionID: e.sessionID }))
      } catch {}
      send("idle", { sessionID: e?.sessionID, cwd, text })
    })
    await ctx.tool.hook("execute.after", (e) => {
      send("tool.after", { sessionID: e?.sessionID, tool: e?.tool, input: e?.input, status: e?.status, cwd })
    })
    await ctx.permission.hook("evaluate", async (e) => {
      if (e?.effect !== "ask") return
      const answer = await send("permission", {
        sessionID: e.sessionID,
        action: e.action,
        resources: e.resources,
        metadata: e.metadata,
        cwd,
      })
      try {
        const d = JSON.parse(answer)
        if (d.effect === "allow" || d.effect === "deny") {
          e.effect = d.effect
          if (d.message) e.message = d.message
        }
      } catch {}
    })
  },
  // API V1 (opencode viejo): mismos avisos a partir de sus eventos.
  async server(input) {
    const cwd = input?.directory
    send("session.start", { cwd })
    const pending = new Map()
    return {
      event: async ({ event }) => {
        const p = event?.properties ?? {}
        if (event?.type === "session.status" && p.status?.type === "busy") send("prompt", { sessionID: p.sessionID, cwd })
        if (event?.type === "session.idle") send("idle", { sessionID: p.sessionID, cwd })
        if (event?.type === "file.edited") send("tool.after", { tool: "edit", input: { filePath: p.file }, cwd })
      },
      "tool.execute.before": async (i, o) => {
        pending.set(i?.callID, o?.args)
      },
      "tool.execute.after": async (i) => {
        const args = pending.get(i?.callID)
        pending.delete(i?.callID)
        send("tool.after", { sessionID: i?.sessionID, tool: i?.tool, input: args, cwd })
      },
      "permission.ask": async (info, output) => {
        const answer = await send("permission", {
          sessionID: info?.sessionID,
          action: info?.type,
          resources: [].concat(info?.pattern ?? info?.title ?? []),
          metadata: info?.metadata,
          cwd,
        })
        try {
          const d = JSON.parse(answer)
          if (d.effect === "allow" || d.effect === "deny") output.status = d.effect
        } catch {}
      },
    }
  },
}
"#;

/// El JSON de `OPENCODE_CONFIG_CONTENT`: el que ya tuvieras en el entorno, más nuestro plugin.
/// (`plugin` es la clave de la V1; la V2 la sigue leyendo y la junta con `plugins`.)
pub fn opencode_config_content(existing: Option<&str>, plugin_dir: &Path) -> String {
    let mut cfg: Value = existing.and_then(|e| serde_json::from_str(e).ok()).filter(Value::is_object).unwrap_or(json!({}));
    let entry = Value::String(plugin_dir.to_string_lossy().into_owned());
    match cfg.get_mut("plugin").and_then(Value::as_array_mut) {
        Some(list) => {
            if !list.contains(&entry) {
                list.push(entry);
            }
        }
        None => cfg["plugin"] = json!([entry]),
    }
    cfg.to_string()
}

fn opencode_edits(tool: &str) -> bool {
    matches!(tool, "edit" | "write" | "patch" | "apply_patch" | "multiedit")
}

impl AgentBridge for OpenCode {
    fn id(&self) -> &'static str {
        "opencode"
    }
    fn matches(&self, program: &str) -> bool {
        program == "opencode"
    }
    fn launch(&self, command: &str, exe: &str, _cwd: Option<&Path>) -> Option<Launch> {
        let dir = opencode_plugin_dir();
        crate::state::write_private(&dir.join("index.js"), &opencode_plugin_js(exe));
        let pkg = json!({"name": "nictalope-opencode", "private": true, "type": "module", "main": "index.js", "exports": {".": "./index.js"}});
        crate::state::write_private(&dir.join("package.json"), &pkg.to_string());
        let existing = std::env::var("OPENCODE_CONFIG_CONTENT").ok();
        let content = opencode_config_content(existing.as_deref(), &dir);
        Some(Launch { command: command.to_string(), env: vec![("OPENCODE_CONFIG_CONTENT".into(), content)] })
    }
    fn translate(&self, event: &str, payload: Value) -> Vec<Outgoing> {
        let cwd = payload["cwd"].as_str().map(str::to_string);
        let sid = payload["sessionID"].clone();
        match event {
            "session.start" => vec![Outgoing::new("SessionStart", json!({"cwd": cwd}))],
            "prompt" => vec![Outgoing::new("UserPromptSubmit", json!({"session_id": sid, "cwd": cwd}))],
            "idle" => vec![Outgoing::new(
                "Stop",
                json!({"session_id": sid, "cwd": cwd, "last_assistant_message": payload["text"].as_str()}),
            )],
            "tool.after" => {
                let tool = payload["tool"].as_str().unwrap_or("");
                if !opencode_edits(tool) || payload["status"] == "error" {
                    return Vec::new();
                }
                let input = &payload["input"];
                let mut files: Vec<String> = ["filePath", "file_path", "path"]
                    .iter()
                    .find_map(|k| input[*k].as_str())
                    .map(|f| vec![f.to_string()])
                    .unwrap_or_default();
                if files.is_empty() {
                    let patch = input["patchText"].as_str().or(input["patch"].as_str()).or(input["input"].as_str());
                    files = patch.map(patch_files).unwrap_or_default();
                }
                files.into_iter().map(|f| edited(absolute(&f, cwd.as_deref()))).collect()
            }
            "permission" => {
                let resources: Vec<&str> =
                    payload["resources"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let mut input = json!({});
                if !resources.is_empty() {
                    input["command"] = json!(resources.join(" "));
                }
                let tool = payload["action"].as_str().unwrap_or("permiso");
                vec![Outgoing::new("PermissionRequest", json!({"tool_name": tool, "tool_input": input, "cwd": cwd}))]
            }
            _ => Vec::new(),
        }
    }
    fn reply(&self, event: &str, answer: Option<&str>) -> Option<String> {
        if event != "permission" {
            return None;
        }
        let (behavior, message) = decision(answer?)?;
        let effect = if behavior == "allow" { "allow" } else { "deny" };
        Some(json!({"effect": effect, "message": message}).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/Applications/nictalope.app/Contents/MacOS/nictalope";

    #[test]
    fn picks_the_adapter_by_program() {
        assert_eq!(for_command("claude --model haiku").map(|a| a.id()), Some("claude"));
        assert_eq!(for_command("/opt/homebrew/bin/codex resume --last").map(|a| a.id()), Some("codex"));
        assert_eq!(for_command("agy -c").map(|a| a.id()), Some("agy"));
        assert_eq!(for_command("opencode").map(|a| a.id()), Some("opencode"));
        assert!(for_command("npm run dev").is_none());
        assert_eq!(by_id("agy").map(|a| a.id()), Some("agy"));
    }

    #[test]
    fn flags_go_right_after_the_program() {
        assert_eq!(insert_after_program("agy -c", "--add-dir '/x'"), "agy --add-dir '/x' -c");
        assert_eq!(insert_after_program("codex", "-c 'a=1'"), "codex -c 'a=1'");
    }

    // ---- Codex

    #[test]
    fn codex_trust_hash_matches_codex() {
        // Valores de una réplica del código de Codex (mismos tipos y atributos serde de
        // `MatcherGroup`/`HookHandlerConfig`, `toml::Value::try_from` y `version_for_toml`).
        assert_eq!(
            codex_trust_hash("Stop", "nictalope hook --agent codex Stop", 10),
            "sha256:0099dac814a9b836eed07d002d8a7488b373544d8d9d4e7a4bfcce47c23c0319"
        );
        assert_eq!(
            codex_trust_hash(
                "PermissionRequest",
                r#"'/Users/ana/it'\''s "x"/nictalope' hook --agent codex PermissionRequest"#,
                270
            ),
            "sha256:b437b70755964f957324630df0e838db03f20c382e98ac78b519c31fdc5c8696"
        );
        assert_eq!(codex_event_key("PermissionRequest"), "permission_request");
        assert_eq!(codex_event_key("PostToolUse"), "post_tool_use");
    }

    #[test]
    fn codex_override_is_valid_toml_with_every_event_trusted() {
        let o = codex_hooks_override("/Users/ana/it's here/nictalope");
        let v: toml::Table = toml::from_str(&o).expect("TOML válido");
        let hooks = v["hooks"].as_table().unwrap();
        for ev in CODEX_EVENTS {
            let cmd = hooks[*ev][0]["hooks"][0]["command"].as_str().unwrap();
            assert!(cmd.ends_with(&format!("hook --agent codex {ev}")));
            let key = format!("/<session-flags>/config.toml:{}:0:0", codex_event_key(ev));
            let timeout = hooks[*ev][0]["hooks"][0]["timeout"].as_integer().unwrap() as u64;
            assert_eq!(hooks["state"][&key]["trusted_hash"].as_str().unwrap(), codex_trust_hash(ev, cmd, timeout));
        }
        let l = Codex.launch("codex resume --last", EXE, None).unwrap();
        assert!(l.command.starts_with("codex -c 'hooks={"));
        assert!(l.command.ends_with(" resume --last"));
    }

    #[test]
    fn codex_events_pass_through_and_patches_become_files() {
        // Campos de la doc de hooks de Codex.
        let stop = json!({"session_id": "thr_123", "transcript_path": "/w/.codex/rollout.jsonl", "cwd": "/w",
            "hook_event_name": "Stop", "model": "gpt-5.5", "turn_id": "t1", "stop_hook_active": false,
            "last_assistant_message": "Listo."});
        let out = Codex.translate("Stop", stop);
        assert_eq!(out[0].event, "Stop");
        assert_eq!(out[0].payload["last_assistant_message"], "Listo.");
        assert!(out[0].payload.get("transcript_path").is_none());

        let patch = "*** Begin Patch\n*** Update File: src/main.rs\n@@\n-a\n+b\n*** Add File: docs/x.md\n+hola\n*** End Patch\n";
        let post = json!({"session_id": "thr_123", "cwd": "/w", "hook_event_name": "PostToolUse", "tool_name": "apply_patch",
            "tool_use_id": "c1", "tool_input": {"command": patch}, "tool_response": "ok"});
        let files: Vec<Value> =
            Codex.translate("PostToolUse", post).into_iter().map(|o| o.payload["tool_input"]["file_path"].clone()).collect();
        // La ruta se une con el separador de la plataforma (en Windows queda `/w\src/main.rs`).
        let w = |rel: &str| json!(std::path::Path::new("/w").join(rel).to_string_lossy());
        assert_eq!(files, vec![w("src/main.rs"), w("docs/x.md")]);

        let bash = json!({"cwd": "/w", "tool_name": "Bash", "tool_input": {"command": "ls"}});
        assert!(Codex.translate("PostToolUse", bash).is_empty());

        let perm = json!({"session_id": "thr_123", "cwd": "/w", "hook_event_name": "PermissionRequest", "tool_name": "Bash",
            "tool_input": {"command": "cargo test", "description": null}});
        assert_eq!(Codex.translate("PermissionRequest", perm)[0].payload["tool_input"]["command"], "cargo test");
    }

    #[test]
    fn codex_permission_reply_never_sends_updated_permissions() {
        let session = crate::bridge::allow_for_session(&json!([{"type": "addRules", "rules": []}]));
        let r: Value = serde_json::from_str(&Codex.reply("PermissionRequest", Some(&session)).unwrap()).unwrap();
        assert_eq!(r["hookSpecificOutput"]["decision"]["behavior"], "allow");
        assert!(r["hookSpecificOutput"]["decision"].get("updatedPermissions").is_none());
        let r: Value =
            serde_json::from_str(&Codex.reply("PermissionRequest", Some(&crate::bridge::deny("no"))).unwrap()).unwrap();
        assert_eq!(r["hookSpecificOutput"]["decision"]["behavior"], "deny");
        // Sin respuesta: Codex muestra su propio prompt.
        assert_eq!(Codex.reply("PermissionRequest", None), None);
        assert_eq!(Codex.reply("Stop", None), None);
    }

    // ---- agy (payloads capturados de agy 1.5.7)

    fn agy_base(event: &str) -> Value {
        json!({
            "artifactDirectoryPath": "/Users/ana/.gemini/antigravity-cli/brain/dc21",
            "conversationId": "dc2136ba-bd8f-4c5b-aa8a-e8f05bf730d7",
            "cwd": "/tmp/agy-bridge-demo",
            "hookEventName": event,
            "lastUserInput": "Crea el archivo hola.txt con el texto hola. Responde solo: listo",
            "modelName": "gemini-4-argon-high",
            "transcriptPath": "/nonexistent/transcript_full.jsonl",
            "workspacePaths": ["/tmp/agy-bridge-demo", "/var/folders/x/T/nictalope-hooks"]
        })
    }

    #[test]
    fn agy_maps_its_events() {
        let s = Agy.translate("SessionStart", agy_base("SessionStart"));
        assert_eq!(s[0].event, "SessionStart");
        assert_eq!(s[0].payload["cwd"], "/tmp/agy-bridge-demo");
        assert_eq!(s[0].payload["session_id"], "dc2136ba-bd8f-4c5b-aa8a-e8f05bf730d7");

        let mut pre = agy_base("PreInvocation");
        pre["invocationNum"] = json!(0);
        pre["initialNumSteps"] = json!(1);
        assert_eq!(Agy.translate("PreInvocation", pre)[0].event, "UserPromptSubmit");

        let mut post = agy_base("PostToolUse");
        post["stepIdx"] = json!(3);
        post["toolCall"] = json!({"args": {"Content": "hola", "Overwrite": true, "Path": "/tmp/agy-bridge-demo/hola.txt"},
            "id": "call_1", "name": "write_file"});
        let e = Agy.translate("PostToolUse", post.clone());
        assert_eq!(e[0].payload["tool_input"]["file_path"], "/tmp/agy-bridge-demo/hola.txt");
        post["toolCall"] = json!({"args": {"AbsolutePath": "/tmp/agy-bridge-demo/README.md"}, "name": "view_file"});
        assert!(Agy.translate("PostToolUse", post).is_empty());

        let mut stop = agy_base("Stop");
        stop["fullyIdle"] = json!(true);
        stop["terminationReason"] = json!("NO_TOOL_CALL");
        stop["error"] = json!("");
        assert_eq!(Agy.translate("Stop", stop.clone())[0].event, "Stop");
        stop["fullyIdle"] = json!(false);
        assert!(Agy.translate("Stop", stop).is_empty());
    }

    #[test]
    fn agy_pre_tool_use_always_allows() {
        // Sin `decision`, agy bloquea la herramienta («tool call denied by pre-tool hook»).
        assert_eq!(Agy.reply("PreToolUse", None).unwrap(), r#"{"decision":"allow"}"#);
        assert_eq!(Agy.reply("Stop", None).unwrap(), "{}");
    }

    #[test]
    fn agy_reads_the_last_answer_from_its_transcript() {
        let dir = std::env::temp_dir().join(format!("nictalope-agy-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.join("transcript_full.jsonl");
        let lines = [
            r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"hola"}"#,
            r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"ERROR","error":"x","content":"Encountered error"}"#,
            r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"Listo: creé `hola.txt`."}"#,
        ];
        std::fs::write(&t, lines.join("\n")).unwrap();
        assert_eq!(agy_last_message(&t).as_deref(), Some("Listo: creé `hola.txt`."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_hooks_file_has_every_event() {
        let h = agy_hooks_json(EXE);
        for ev in AGY_EVENTS {
            let v = &h["nictalope"][ev];
            let cmd = if ev.ends_with("ToolUse") { &v[0]["hooks"][0]["command"] } else { &v[0]["command"] };
            assert!(cmd.as_str().unwrap().ends_with(&format!("hook --agent agy {ev}")), "{ev}");
        }
    }

    #[test]
    fn agy_skips_when_our_folder_would_be_the_main_one() {
        let dir = agy_hooks_dir();
        let after = PathBuf::from(format!("{}~", dir.to_string_lossy()));
        assert!(Agy.launch("agy", EXE, Some(&after)).is_none());
    }

    // ---- opencode

    #[test]
    fn opencode_maps_plugin_events() {
        let s = OpenCode.translate("session.start", json!({"cwd": "/w"}));
        assert_eq!(s[0].event, "SessionStart");
        assert_eq!(OpenCode.translate("prompt", json!({"sessionID": "ses_1", "cwd": "/w"}))[0].event, "UserPromptSubmit");
        let stop = OpenCode.translate("idle", json!({"sessionID": "ses_1", "cwd": "/w", "text": "Hecho."}));
        assert_eq!(stop[0].payload["last_assistant_message"], "Hecho.");

        // `execute.after` de la API V2: herramienta `edit` con `filePath`.
        let edit = json!({"sessionID": "ses_1", "tool": "edit", "status": "completed", "cwd": "/w",
            "input": {"filePath": "/w/src/app.ts", "oldString": "a", "newString": "b"}});
        assert_eq!(OpenCode.translate("tool.after", edit)[0].payload["tool_input"]["file_path"], "/w/src/app.ts");
        let read = json!({"tool": "read", "input": {"filePath": "/w/x"}, "cwd": "/w"});
        assert!(OpenCode.translate("tool.after", read).is_empty());
        let patch = json!({"tool": "apply_patch", "cwd": "/w", "input": {"patchText": "*** Begin Patch\n*** Update File: a.rs\n*** End Patch"}});
        let joined = std::path::Path::new("/w").join("a.rs").to_string_lossy().into_owned();
        assert_eq!(OpenCode.translate("tool.after", patch)[0].payload["tool_input"]["file_path"], joined.as_str());

        // `permission.hook("evaluate")`: action + resources.
        let perm = json!({"sessionID": "ses_1", "action": "bash", "resources": ["git push"], "cwd": "/w"});
        let p = OpenCode.translate("permission", perm);
        assert_eq!(p[0].event, "PermissionRequest");
        assert_eq!(p[0].payload["tool_name"], "bash");
        assert_eq!(p[0].payload["tool_input"]["command"], "git push");
    }

    #[test]
    fn opencode_permission_reply_sets_the_effect() {
        let r: Value = serde_json::from_str(&OpenCode.reply("permission", Some(&crate::bridge::allow())).unwrap()).unwrap();
        assert_eq!(r["effect"], "allow");
        let r: Value = serde_json::from_str(&OpenCode.reply("permission", Some(&crate::bridge::deny("no"))).unwrap()).unwrap();
        assert_eq!(r["effect"], "deny");
        assert_eq!(r["message"], "no");
        assert_eq!(OpenCode.reply("permission", None), None);
    }

    #[test]
    fn opencode_config_keeps_what_you_had() {
        let dir = Path::new("/d/hooks/opencode");
        let c: Value = serde_json::from_str(&opencode_config_content(None, dir)).unwrap();
        assert_eq!(c["plugin"], json!(["/d/hooks/opencode"]));
        let c: Value = serde_json::from_str(&opencode_config_content(Some(r#"{"model":"x","plugin":["otro"]}"#), dir)).unwrap();
        assert_eq!(c["model"], "x");
        assert_eq!(c["plugin"], json!(["otro", "/d/hooks/opencode"]));
        assert!(opencode_plugin_js(EXE).contains(r#"const EXE = "/Applications/nictalope.app/Contents/MacOS/nictalope""#));
    }
}
