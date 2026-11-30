//! Flujos guardados (como los workflows de Warp): un comando o una secuencia de comandos con
//! parámetros `{{nombre}}` y una descripción, que se eligen desde la barra ⌘P.
//!
//! - Tuyos: `~/.config/nictalope/workflows/*.toml` (junto a config.toml; respeta `NICTALOPE_CONFIG`).
//! - Del repo: `.nictalope/workflows/*.toml` en la carpeta del panel o alguna de arriba (hasta la raíz
//!   del repo).
//!
//! El formato está documentado en `docs/WORKFLOWS.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::layout::PaneId;

/// Un parámetro declarado en `[[arguments]]` (descripción y valor por defecto).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Argument {
    pub name: String,
    pub description: String,
    pub default: String,
}

/// Lo que se lee de cada `.toml` (un flujo suelto o una lista `[[workflows]]`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawWorkflow {
    name: String,
    description: String,
    command: String,
    steps: Vec<String>,
    confirm: Option<bool>,
    tags: Vec<String>,
    arguments: Vec<Argument>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawFile {
    #[serde(flatten)]
    single: RawWorkflow,
    workflows: Vec<RawWorkflow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// De tu carpeta de config.
    User,
    /// Del repo (`.nictalope/workflows/`).
    Project,
}

#[derive(Clone, Debug)]
pub struct Workflow {
    pub name: String,
    pub description: String,
    /// Uno o varios comandos; varios se unen con ` && ` (se corta en el primero que falle).
    pub steps: Vec<String>,
    /// `true` (por defecto): se escribe sin Enter para que lo revises; `false`: se ejecuta.
    pub confirm: bool,
    pub tags: Vec<String>,
    pub arguments: Vec<Argument>,
    pub source: Source,
    pub path: PathBuf,
}

/// Un parámetro listo para pedir: su nombre, la descripción y el valor inicial.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub description: String,
    pub default: String,
}

impl Workflow {
    /// El comando completo, con los `{{parámetros}}` sin reemplazar.
    pub fn template(&self) -> String {
        self.steps.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" && ")
    }

    /// Los parámetros en el orden en que aparecen, con lo declarado en `[[arguments]]`.
    pub fn params(&self) -> Vec<Param> {
        params_in(&self.template())
            .into_iter()
            .map(|name| {
                let arg = self.arguments.iter().find(|a| a.name == name);
                Param {
                    description: arg.map(|a| a.description.clone()).unwrap_or_default(),
                    default: arg.map(|a| a.default.clone()).unwrap_or_default(),
                    name,
                }
            })
            .collect()
    }

    /// El comando con los valores puestos (lo que falte queda como `{{nombre}}`).
    pub fn render(&self, values: &HashMap<String, String>) -> String {
        substitute(&self.template(), values)
    }
}

/// Nombre de parámetro válido: letras, números, `_` y `-`, sin empezar por número. Así no se
/// confunden con plantillas de Go (`{{.State}}`, `{{json .}}`) que usan docker o kubectl.
pub fn is_param_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_') && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// Recorre las `{{...}}` del texto: (inicio, fin, nombre) de las que son parámetros.
fn placeholders(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find("{{").map(|i| from + i) {
        let Some(close) = text[open + 2..].find("}}").map(|i| open + 2 + i) else { break };
        let inner = text[open + 2..close].trim();
        if is_param_name(inner) {
            out.push((open, close + 2, inner.to_string()));
            from = close + 2;
        } else {
            from = open + 1;
        }
    }
    out
}

/// Los nombres de los parámetros, sin repetir y en orden de aparición.
pub fn params_in(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (_, _, name) in placeholders(text) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Reemplaza cada `{{nombre}}` por su valor (tal cual, sin comillas: si el valor puede llevar
/// espacios, pon las comillas en la plantilla). Los que no tienen valor quedan como estaban.
pub fn substitute(text: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end, name) in placeholders(text) {
        if let Some(v) = values.get(&name) {
            out.push_str(&text[last..start]);
            out.push_str(v);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

pub fn user_dir() -> PathBuf {
    config::config_path().parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")).join("workflows")
}

/// `.nictalope/workflows/` en la carpeta o alguna de arriba, sin pasar de la raíz del repo.
pub fn project_dir(cwd: &Path) -> Option<PathBuf> {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        let wf = d.join(".nictalope/workflows");
        if wf.is_dir() {
            return Some(wf);
        }
        if d.join(".git").exists() {
            return None;
        }
        dir = d.parent();
    }
    None
}

/// Lee un `.toml`: un flujo suelto (`command`/`steps` arriba) o varios en `[[workflows]]`.
pub fn parse_file(text: &str, path: &Path, source: Source) -> Result<Vec<Workflow>, String> {
    let raw: RawFile = toml::from_str(text).map_err(|e| e.to_string())?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut list = raw.workflows;
    if !raw.single.command.trim().is_empty() || !raw.single.steps.is_empty() {
        list.insert(0, raw.single);
    }
    let out: Vec<Workflow> = list
        .into_iter()
        .filter_map(|r| {
            let mut steps = r.steps;
            if !r.command.trim().is_empty() {
                steps.insert(0, r.command);
            }
            steps.retain(|s| !s.trim().is_empty());
            if steps.is_empty() {
                return None;
            }
            Some(Workflow {
                name: if r.name.trim().is_empty() { stem.clone() } else { r.name.trim().to_string() },
                description: r.description.trim().to_string(),
                steps,
                confirm: r.confirm.unwrap_or(true),
                tags: r.tags,
                arguments: r.arguments,
                source,
                path: path.to_path_buf(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err("sin command ni steps".into());
    }
    Ok(out)
}

fn read_dir(dir: &Path, source: Source, out: &mut Vec<Workflow>, errors: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect();
    files.sort();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        match parse_file(&text, &f, source) {
            Ok(list) => out.extend(list),
            Err(e) => errors.push(format!("{}: {e}", f.file_name().unwrap_or_default().to_string_lossy())),
        }
    }
}

/// Los flujos del repo (primero) y los tuyos; también los archivos que no se pudieron leer.
pub fn library(cwd: Option<&Path>) -> (Vec<Workflow>, Vec<String>) {
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    if let Some(dir) = cwd.and_then(project_dir) {
        read_dir(&dir, Source::Project, &mut out, &mut errors);
    }
    read_dir(&user_dir(), Source::User, &mut out, &mut errors);
    (out, errors)
}

/// Nombre de archivo a partir del nombre del flujo (`Nueva rama` -> `nueva-rama`).
pub fn file_slug(name: &str) -> String {
    let s: String = crate::palette::normalize(name)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if s.is_empty() { "flujo".into() } else { s }
}

#[derive(Serialize)]
struct SavedWorkflow<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    description: &'a str,
    command: &'a str,
    confirm: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    arguments: Vec<Argument>,
}

/// Guarda un flujo nuevo en `dir` sin pisar otro (agrega `-2`, `-3`...). Devuelve la ruta.
pub fn save(dir: &Path, name: &str, description: &str, command: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    let command = command.trim();
    if name.is_empty() || command.is_empty() {
        return Err("falta el nombre o el comando".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let arguments = params_in(command).into_iter().map(|n| Argument { name: n, ..Default::default() }).collect();
    let body = toml::to_string(&SavedWorkflow { name, description: description.trim(), command, confirm: true, arguments })
        .map_err(|e| e.to_string())?;
    let base = file_slug(name);
    let mut path = dir.join(format!("{base}.toml"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{base}-{n}.toml"));
        n += 1;
    }
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Lee a lo sumo los últimos `max` bytes de un archivo sin cargar el resto en memoria.
fn read_tail_bytes(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(max);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// El último comando del historial del shell (zsh o bash). zsh lo escribe al cerrarse, así que
/// para un shell abierto puede ser de una sesión anterior: el diálogo lo deja editar.
pub fn last_history_command() -> Option<String> {
    let home = dirs::home_dir()?;
    let mut candidates: Vec<PathBuf> = std::env::var_os("HISTFILE").map(PathBuf::from).into_iter().collect();
    candidates.extend([home.join(".zsh_history"), home.join(".bash_history")]);
    let newest =
        candidates.into_iter().filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p))).max_by_key(|(t, _)| *t)?.1;
    let tail = read_tail_bytes(&newest, 64 * 1024)?;
    last_entry(&unmetafy(&tail))
}

/// zsh guarda los bytes «raros» como 0x83 seguido del byte xor 32.
fn unmetafy(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut it = bytes.iter();
    while let Some(&b) = it.next() {
        if b == 0x83 {
            if let Some(&n) = it.next() {
                out.push(n ^ 32);
            }
        } else {
            out.push(b);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// La última entrada de un historial: formato extendido de zsh (`: 1700000000:0;comando`, con
/// `\` al final de las líneas que siguen) o una línea por comando.
pub fn last_entry(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let extended = |l: &str| l.starts_with(": ") && l.contains(';');
    let is_zsh = lines.iter().any(|l| extended(l));
    let mut i = lines.len();
    while i > 0 {
        i -= 1;
        let l = lines[i].trim_end();
        if l.is_empty() {
            continue;
        }
        if is_zsh {
            // Se sube hasta el inicio de la entrada.
            let mut start = i;
            while start > 0 && !extended(lines[start]) {
                start -= 1;
            }
            let first = lines[start].split_once(';').map(|(_, c)| c).unwrap_or(lines[start]);
            let mut cmd = vec![first];
            cmd.extend(lines[start + 1..=i].iter().copied());
            let joined = cmd.iter().map(|l| l.strip_suffix('\\').unwrap_or(l)).collect::<Vec<_>>().join("\n");
            let joined = joined.trim().to_string();
            return (!joined.is_empty()).then_some(joined);
        }
        return Some(l.trim().to_string());
    }
    None
}

// ------------------------------------------------------------------ estado de la interfaz

/// Diálogo de parámetros de un flujo elegido en la barra.
pub struct RunDialog {
    pub workflow: Workflow,
    pub pane: PaneId,
    pub values: Vec<(Param, String)>,
    pub focus: bool,
}

impl RunDialog {
    pub fn new(workflow: Workflow, pane: PaneId) -> Self {
        let values = workflow.params().into_iter().map(|p| (p.clone(), p.default)).collect();
        Self { workflow, pane, values, focus: true }
    }

    pub fn rendered(&self) -> String {
        let map = self.values.iter().map(|(p, v)| (p.name.clone(), v.clone())).collect();
        self.workflow.render(&map)
    }
}

/// Diálogo para guardar un comando como flujo.
#[derive(Default)]
pub struct SaveDialog {
    pub name: String,
    pub description: String,
    pub command: String,
    /// Guardarlo en el repo (`.nictalope/workflows/`) en vez de en tu config.
    pub in_repo: bool,
    /// Raíz del repo del panel, si hay.
    pub repo: Option<PathBuf>,
    pub error: Option<String>,
    pub focus: bool,
}

#[derive(Default)]
pub struct State {
    pub run: Option<RunDialog>,
    pub save: Option<SaveDialog>,
    cache: Option<(Option<PathBuf>, Instant, Vec<Workflow>)>,
}

impl State {
    /// La biblioteca para la barra (se relee cada pocos segundos, no en cada cuadro).
    pub fn list(&mut self, cwd: Option<&Path>) -> &[Workflow] {
        let fresh =
            self.cache.as_ref().is_some_and(|(dir, at, _)| dir.as_deref() == cwd && at.elapsed() < Duration::from_secs(3));
        if !fresh {
            let (list, _) = library(cwd);
            self.cache = Some((cwd.map(Path::to_path_buf), Instant::now(), list));
        }
        self.cache.as_ref().map(|c| c.2.as_slice()).unwrap_or_default()
    }

    pub fn invalidate(&mut self) {
        self.cache = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_params_in_order_and_skips_go_templates() {
        let t =
            "git commit -m \"{{mensaje}}\" && git push origin {{ rama }} && docker inspect -f '{{.State}}' {{rama}} {{json .}}";
        assert_eq!(params_in(t), vec!["mensaje", "rama"]);
        assert!(is_param_name("rama_2"));
        assert!(is_param_name("año"));
        assert!(!is_param_name("2x"));
        assert!(!is_param_name(".State"));
        assert!(!is_param_name(""));
        assert_eq!(params_in("sin nada {{ }} {{"), Vec::<String>::new());
    }

    #[test]
    fn substitutes_known_values_only() {
        let mut v = HashMap::new();
        v.insert("rama".to_string(), "feat/x".to_string());
        assert_eq!(
            substitute("git switch -c {{rama}} && echo {{ rama }} {{otro}}", &v),
            "git switch -c feat/x && echo feat/x {{otro}}"
        );
        assert_eq!(substitute("docker ps --format '{{.ID}}'", &v), "docker ps --format '{{.ID}}'");
        // El valor se pone tal cual aunque traiga llaves.
        v.insert("rama".into(), "{{rama}}".into());
        assert_eq!(substitute("a {{rama}} b", &v), "a {{rama}} b");
    }

    #[test]
    fn parses_single_and_list_files() {
        let single = r#"
name = "Nueva rama"
description = "Rama desde develop"
steps = ["git fetch", "git switch -c {{rama}} origin/develop"]
confirm = false

[[arguments]]
name = "rama"
description = "Nombre de la rama"
default = "feat/"
"#;
        let wf = parse_file(single, Path::new("/x/nueva.toml"), Source::User).unwrap();
        assert_eq!(wf.len(), 1);
        let w = &wf[0];
        assert_eq!(w.template(), "git fetch && git switch -c {{rama}} origin/develop");
        assert!(!w.confirm);
        assert_eq!(
            w.params(),
            vec![Param { name: "rama".into(), description: "Nombre de la rama".into(), default: "feat/".into() }]
        );

        let list = r#"
[[workflows]]
command = "ls -la {{carpeta}}"

[[workflows]]
name = "Vacío"
"#;
        let wf = parse_file(list, Path::new("/x/varios.toml"), Source::Project).unwrap();
        assert_eq!(wf.len(), 1, "el que no tiene comando se salta");
        assert_eq!(wf[0].name, "varios", "sin nombre usa el del archivo");
        assert!(wf[0].confirm, "confirm es true por defecto");
        assert!(parse_file("name = \"x\"", Path::new("/x/y.toml"), Source::User).is_err());
        assert!(parse_file("command = [", Path::new("/x/y.toml"), Source::User).is_err());
    }

    #[test]
    fn saves_without_overwriting_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("nictalope-wf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = save(&dir, "Desplegar a producción", "", "make deploy ENV={{entorno}}").unwrap();
        let b = save(&dir, "Desplegar a producción", "otra", "make deploy").unwrap();
        assert_eq!(a.file_name().unwrap(), "desplegar-a-produccion.toml");
        assert_eq!(b.file_name().unwrap(), "desplegar-a-produccion-2.toml");
        let (mut out, mut errors) = (Vec::new(), Vec::new());
        read_dir(&dir, Source::User, &mut out, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(out.len(), 2);
        let first = out.iter().find(|w| w.path == a).unwrap();
        assert_eq!(first.params()[0].name, "entorno");
        assert!(first.confirm);
        assert!(save(&dir, " ", "", "x").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn project_dir_stops_at_the_repo_root() {
        let root = std::env::temp_dir().join(format!("nictalope-wfp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        std::fs::create_dir_all(root.join("repo/.nictalope/workflows")).unwrap();
        std::fs::create_dir_all(root.join("repo/src/a")).unwrap();
        assert_eq!(project_dir(&root.join("repo/src/a")), Some(root.join("repo/.nictalope/workflows")));
        std::fs::create_dir_all(root.join("otro/.git")).unwrap();
        assert_eq!(project_dir(&root.join("otro")), None);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn reads_the_last_history_entry() {
        assert_eq!(last_entry(": 1700000000:0;ls\n: 1700000001:0;git status\n").as_deref(), Some("git status"));
        assert_eq!(last_entry(": 1:0;echo uno \\\ndos\n").as_deref(), Some("echo uno \ndos"));
        assert_eq!(last_entry("ls\ncargo test\n\n").as_deref(), Some("cargo test"));
        assert_eq!(last_entry(""), None);
        assert_eq!(unmetafy(&[b'x', 0x83, b'a' ^ 32]), "xa");

        let path = std::env::temp_dir().join(format!("nictalope-hist-{}", uuid::Uuid::new_v4().simple()));
        let mut big = "echo viejo\n".repeat(10_000);
        big.push_str(": 1700000099:0;cargo check\n");
        std::fs::write(&path, &big).unwrap();
        let tail = read_tail_bytes(&path, 64 * 1024).unwrap();
        assert_eq!(tail.len(), 64 * 1024);
        assert_eq!(last_entry(&unmetafy(&tail)).as_deref(), Some("cargo check"));
        let _ = std::fs::remove_file(&path);
    }
}
