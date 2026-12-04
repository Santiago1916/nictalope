//! Layouts por proyecto: un `.nictalope.toml` en la raíz del repo declara pestañas, splits, comandos
//! y perfil. Como el archivo viene con el repo (y un repo ajeno puede traer cualquier comando), la
//! primera vez se pide confiar en él; la confianza se guarda por el hash de su contenido, así que si
//! el archivo cambia se vuelve a preguntar. Formato en `docs/LAYOUTS.md`.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use eframe::egui::{Rect, pos2};

use crate::i18n::tf;
use crate::layout::{Dir, GAP, Node, PaneId};

pub const FILE: &str = ".nictalope.toml";
/// Más paneles que esto es casi seguro un error del archivo (y cada uno es un proceso).
pub const MAX_PANES: usize = 12;
/// Un `.nictalope.toml` más grande que esto no se lee (son unas líneas de TOML).
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FileSpec {
    /// Perfil por defecto de todos los paneles.
    profile: Option<String>,
    #[serde(default, rename = "tab")]
    tabs: Vec<NodeSpec>,
    /// La verificación al terminar el turno: la lee y valida `verify.rs`.
    #[allow(dead_code)]
    verify: Option<toml::Value>,
}

/// Un panel (con `command`) o un split (con `panes`).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct NodeSpec {
    command: Option<String>,
    cwd: Option<String>,
    profile: Option<String>,
    /// "right" (lado a lado, por defecto) o "down" (uno encima del otro).
    split: Option<String>,
    /// Tamaño relativo de cada hijo (por defecto, iguales).
    sizes: Option<Vec<f32>>,
    #[serde(default)]
    panes: Vec<NodeSpec>,
    #[serde(default)]
    focus: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaneSpec {
    /// `None`: un shell.
    pub command: Option<String>,
    /// Carpeta absoluta (la raíz del repo o una subcarpeta).
    pub cwd: PathBuf,
    pub profile: Option<String>,
    pub focus: bool,
}

/// El árbol de una pestaña, ya binario como `layout::Node`.
#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    Pane(PaneSpec),
    Split { dir: Dir, ratio: f32, a: Box<Plan>, b: Box<Plan> },
}

impl Plan {
    pub fn panes(&self) -> Vec<&PaneSpec> {
        match self {
            Plan::Pane(p) => vec![p],
            Plan::Split { a, b, .. } => {
                let mut v = a.panes();
                v.extend(b.panes());
                v
            }
        }
    }
}

pub struct ProjectLayout {
    /// El archivo `.nictalope.toml`.
    pub file: PathBuf,
    pub root: PathBuf,
    pub tabs: Vec<Plan>,
    pub hash: String,
    /// El comando de `[verify]`, si hay: confiar en el archivo también lo deja correr.
    pub verify: Option<String>,
}

/// Lee y valida el archivo.
pub fn load(file: &Path) -> Result<ProjectLayout, String> {
    let text = read(file)?;
    let root = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let tabs = parse(&text, &root)?;
    let verify = crate::verify::parse(&text).ok().flatten().map(|s| s.command);
    Ok(ProjectLayout { file: file.to_path_buf(), root, tabs, hash: hash(&text), verify })
}

/// Lee el `.nictalope.toml`, que tiene que ser un archivo de verdad: un enlace simbólico
/// (`.nictalope.toml -> ../otro-repo/.nictalope.toml`) heredaría la confianza que le diste al otro
/// archivo y correría sus comandos en este repo, así que no se usa.
pub fn read(file: &Path) -> Result<String, String> {
    use std::io::Read;
    let read_error = |e: std::io::Error| tf("layout.read_error", &[("e", &e.to_string())]);
    let symlink = || tf("layout.symlink", &[("p", &file.to_string_lossy())]);
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    // Unix: `O_NOFOLLOW` rechaza el enlace al abrir (sin la carrera de mirar y después leer), y
    // `O_NONBLOCK` evita quedarse colgado si alguien dejó un FIFO con ese nombre.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(file).map_err(read_error)?.file_type().is_symlink() {
        return Err(symlink());
    }
    let f = match opts.open(file) {
        Ok(f) => f,
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(symlink()),
        Err(e) => return Err(read_error(e)),
    };
    if !f.metadata().map_err(read_error)?.is_file() {
        return Err(read_error(std::io::Error::other("not a file")));
    }
    // Con tope: un archivo enorme (o un FIFO disfrazado) no se lee entero.
    let mut bytes = Vec::new();
    f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(read_error)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(tf("layout.too_big", &[("kb", &(MAX_FILE_BYTES / 1024).to_string())]));
    }
    String::from_utf8(bytes).map_err(|e| read_error(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))
}

pub fn parse(text: &str, root: &Path) -> Result<Vec<Plan>, String> {
    let spec: FileSpec = toml::from_str(text).map_err(|e| tf("layout.toml_error", &[("e", e.message())]))?;
    if spec.tabs.is_empty() {
        return Err(tf("layout.no_tabs", &[]));
    }
    let mut count = 0;
    let tabs = spec.tabs.iter().map(|t| build(t, root, spec.profile.as_deref(), &mut count)).collect::<Result<Vec<_>, _>>()?;
    if count > MAX_PANES {
        return Err(tf("layout.too_many", &[("n", &count.to_string()), ("max", &MAX_PANES.to_string())]));
    }
    Ok(tabs)
}

/// Convierte un nodo con N hijos en splits binarios encadenados: el primero ocupa su parte y el
/// resto se reparte lo que queda (con 3 iguales: 1/3 y después 1/2).
fn build(n: &NodeSpec, root: &Path, profile: Option<&str>, count: &mut usize) -> Result<Plan, String> {
    let profile = n.profile.as_deref().or(profile);
    if n.panes.is_empty() {
        if n.split.is_some() || n.sizes.is_some() {
            return Err(tf("layout.split_without_panes", &[]));
        }
        *count += 1;
        let cwd = match n.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => root.join(safe_relative(c)?),
            None => root.to_path_buf(),
        };
        let command = n.command.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string);
        return Ok(Plan::Pane(PaneSpec { command, cwd, profile: profile.map(str::to_string), focus: n.focus }));
    }
    if n.command.is_some() || n.cwd.is_some() || n.focus {
        return Err(tf("layout.mixed", &[]));
    }
    let dir = match n.split.as_deref().unwrap_or("right") {
        "right" => Dir::Row,
        "down" => Dir::Column,
        other => return Err(tf("layout.bad_split", &[("v", other)])),
    };
    let sizes = match &n.sizes {
        Some(s) if s.len() != n.panes.len() => {
            return Err(tf("layout.bad_sizes", &[("n", &s.len().to_string()), ("panes", &n.panes.len().to_string())]));
        }
        Some(s) if s.iter().any(|x| !x.is_finite() || *x <= 0.0) => return Err(tf("layout.bad_sizes_value", &[])),
        Some(s) => s.clone(),
        None => vec![1.0; n.panes.len()],
    };
    let children = n.panes.iter().map(|c| build(c, root, profile, count)).collect::<Result<Vec<_>, _>>()?;
    Ok(chain(dir, children, &sizes))
}

fn chain(dir: Dir, mut children: Vec<Plan>, sizes: &[f32]) -> Plan {
    if children.len() == 1 {
        return children.remove(0);
    }
    let total: f32 = sizes.iter().sum();
    let ratio = (sizes[0] / total).clamp(0.05, 0.95);
    let first = children.remove(0);
    Plan::Split { dir, ratio, a: Box::new(first), b: Box::new(chain(dir, children, &sizes[1..])) }
}

/// Las carpetas de los paneles quedan dentro del repo: nada absoluto ni `..`.
fn safe_relative(c: &str) -> Result<PathBuf, String> {
    let p = Path::new(c);
    if p.components().all(|x| matches!(x, Component::Normal(_) | Component::CurDir)) {
        Ok(p.to_path_buf())
    } else {
        Err(tf("layout.bad_cwd", &[("p", c)]))
    }
}

/// Parte un área como lo hace `Node::layout` (para abrir cada panel con su tamaño real).
pub fn split_rect(rect: Rect, dir: Dir, ratio: f32) -> (Rect, Rect) {
    match dir {
        Dir::Row => {
            let x = (rect.left() + rect.width() * ratio).round();
            (
                Rect::from_min_max(rect.min, pos2(x - GAP / 2.0, rect.bottom())),
                Rect::from_min_max(pos2(x + GAP / 2.0, rect.top()), rect.max),
            )
        }
        Dir::Column => {
            let y = (rect.top() + rect.height() * ratio).round();
            (
                Rect::from_min_max(rect.min, pos2(rect.right(), y - GAP / 2.0)),
                Rect::from_min_max(pos2(rect.left(), y + GAP / 2.0), rect.max),
            )
        }
    }
}

/// Arma el árbol de una pestaña: `spawn` abre cada panel (con el área que le toca) y devuelve su id.
/// Si un panel no se pudo abrir, su hermano ocupa el lugar.
pub fn build_tree(plan: &Plan, rect: Rect, spawn: &mut dyn FnMut(&PaneSpec, Rect) -> Option<PaneId>) -> Option<Node> {
    match plan {
        Plan::Pane(s) => spawn(s, rect).map(Node::Leaf),
        Plan::Split { dir, ratio, a, b } => {
            let (ra, rb) = split_rect(rect, *dir, *ratio);
            let a = build_tree(a, ra, spawn);
            let b = build_tree(b, rb, spawn);
            match (a, b) {
                (Some(a), Some(b)) => Some(Node::Split { dir: *dir, ratio: *ratio, a: Box::new(a), b: Box::new(b) }),
                (x, None) | (None, x) => x,
            }
        }
    }
}

/// Busca el `.nictalope.toml` desde `cwd` hacia arriba, sin pasar de la raíz del repo (la carpeta
/// con `.git`) ni de tu carpeta personal.
pub fn find(cwd: &Path) -> Option<PathBuf> {
    let home = dirs::home_dir();
    for dir in cwd.ancestors() {
        let f = dir.join(FILE);
        // `symlink_metadata`: un enlace también se encuentra (y `read` lo rechaza con su aviso).
        if std::fs::symlink_metadata(&f).is_ok_and(|m| m.is_file() || m.file_type().is_symlink()) {
            return Some(f);
        }
        if dir.join(".git").exists() || Some(dir) == home.as_deref() {
            return None;
        }
    }
    None
}

pub fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Trusted,
    /// Ya lo habías confiado, pero cambió desde entonces.
    Changed,
    New,
}

/// Archivos confiados: ruta del `.nictalope.toml` → hash del contenido que viste.
pub fn trust_path() -> PathBuf {
    crate::config::data_dir().join("trusted-layouts.json")
}

fn read_store(store: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(store).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn key(file: &Path) -> String {
    file.canonicalize().unwrap_or_else(|_| file.to_path_buf()).to_string_lossy().into_owned()
}

pub fn trust_in(store: &Path, file: &Path, hash: &str) -> Trust {
    match read_store(store).get(&key(file)) {
        Some(h) if h == hash => Trust::Trusted,
        Some(_) => Trust::Changed,
        None => Trust::New,
    }
}

/// Trusts `file` as it is now. Entries of layout files that no longer exist are dropped on the way,
/// so the store only holds files that are still around.
pub fn set_trusted_in(store: &Path, file: &Path, hash: &str) {
    let mut map = read_store(store);
    map.retain(|path, _| Path::new(path).exists());
    map.insert(key(file), hash.to_string());
    if let Ok(json) = serde_json::to_string_pretty(&map) {
        crate::state::write_private(store, &json);
    }
}

pub fn trust(l: &ProjectLayout) -> Trust {
    trust_in(&trust_path(), &l.file, &l.hash)
}

pub fn set_trusted(l: &ProjectLayout) {
    set_trusted_in(&trust_path(), &l.file, &l.hash);
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
profile = "Trabajo"

[[tab]]
split = "right"
sizes = [3, 2]

  [[tab.panes]]
  command = "claude"
  focus = true

  [[tab.panes]]
  split = "down"

    [[tab.panes.panes]]
    command = "npm run dev"
    cwd = "web"

    [[tab.panes.panes]]
    command = "cargo test"
    profile = "Personal"

[[tab]]
"#;

    fn pane(p: &Plan) -> &PaneSpec {
        match p {
            Plan::Pane(s) => s,
            _ => panic!("se esperaba un panel"),
        }
    }

    #[test]
    fn parses_tabs_splits_and_profiles() {
        let root = Path::new("/repo");
        let tabs = parse(EXAMPLE, root).unwrap();
        assert_eq!(tabs.len(), 2);
        let Plan::Split { dir, ratio, a, b } = &tabs[0] else { panic!("split") };
        assert_eq!(*dir, Dir::Row);
        assert!((ratio - 0.6).abs() < 1e-6);
        let claude = pane(a);
        assert_eq!(claude.command.as_deref(), Some("claude"));
        assert_eq!(claude.cwd, PathBuf::from("/repo"));
        assert_eq!(claude.profile.as_deref(), Some("Trabajo"));
        assert!(claude.focus);
        let Plan::Split { dir, ratio, a, b } = &**b else { panic!("split interno") };
        assert_eq!(*dir, Dir::Column);
        assert!((ratio - 0.5).abs() < 1e-6);
        assert_eq!(pane(a).cwd, PathBuf::from("/repo/web"));
        assert_eq!(pane(b).profile.as_deref(), Some("Personal"));
        // Una pestaña vacía es un shell en la raíz.
        let shell = pane(&tabs[1]);
        assert_eq!(shell.command, None);
        assert_eq!(tabs[0].panes().len(), 3);
    }

    #[test]
    fn the_documented_example_parses() {
        // En Windows el checkout puede traer CRLF.
        let doc = include_str!("../docs/LAYOUTS.md").replace("\r\n", "\n");
        let block = doc.split("```toml\n").nth(1).and_then(|b| b.split("```").next()).unwrap();
        let tabs = parse(block, Path::new("/repo")).unwrap();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].panes().len(), 3);
        assert_eq!(tabs[0].panes()[1].cwd, PathBuf::from("/repo/web"));
    }

    #[test]
    fn accepts_multiline_inline_tables() {
        // La forma compacta de docs/LAYOUTS.md (tablas en línea de varias líneas, TOML 1.1).
        let text = "[[tab]]\npanes = [\n  { command = \"claude\" },\n  { split = \"down\", panes = [\n    { command = \"a\" },\n    { command = \"b\" },\n  ] },\n]\n";
        let tabs = parse(text, Path::new("/r")).unwrap();
        assert_eq!(tabs[0].panes().len(), 3);
    }

    #[test]
    fn chains_three_equal_panes() {
        let text = "[[tab]]\nsplit = \"down\"\npanes = [{ command = \"a\" }, { command = \"b\" }, { command = \"c\" }]\n";
        let tabs = parse(text, Path::new("/r")).unwrap();
        let Plan::Split { ratio, b, .. } = &tabs[0] else { panic!() };
        assert!((ratio - 1.0 / 3.0).abs() < 1e-6);
        let Plan::Split { ratio, .. } = &**b else { panic!() };
        assert!((ratio - 0.5).abs() < 1e-6);
        let cmds: Vec<_> = tabs[0].panes().iter().map(|p| p.command.clone().unwrap()).collect();
        assert_eq!(cmds, ["a", "b", "c"]);
    }

    #[test]
    fn builds_the_split_tree_with_real_sizes() {
        let tabs = parse(EXAMPLE, Path::new("/repo")).unwrap();
        let area = Rect::from_min_size(pos2(0.0, 0.0), eframe::egui::vec2(1000.0, 600.0));
        let mut seen = Vec::new();
        let mut next = 10;
        let node = build_tree(&tabs[0], area, &mut |s, r| {
            next += 1;
            seen.push((s.command.clone().unwrap(), r.width().round(), r.height().round()));
            Some(next)
        })
        .unwrap();
        let mut ids = Vec::new();
        node.leaves(&mut ids);
        assert_eq!(ids, vec![11, 12, 13]);
        // Claude a la izquierda (3/5), y a la derecha dev server arriba y tests abajo.
        assert_eq!(seen[0], ("claude".to_string(), 600.0, 600.0));
        assert_eq!(seen[1], ("npm run dev".to_string(), 400.0, 300.0));
        assert_eq!(seen[2].0, "cargo test");
        let Node::Split { dir: Dir::Row, b, .. } = &node else { panic!() };
        assert!(matches!(**b, Node::Split { dir: Dir::Column, .. }));
        // Si un panel no abre, el otro se queda con su lugar.
        let single = build_tree(&tabs[0], area, &mut |s, _| (s.command.as_deref() == Some("claude")).then_some(1)).unwrap();
        assert!(matches!(single, Node::Leaf(1)));
    }

    #[test]
    fn rejects_bad_files() {
        let r = Path::new("/r");
        assert!(parse("", r).is_err(), "sin pestañas");
        assert!(parse("[[tab]]\ncomand = \"x\"\n", r).is_err(), "campo mal escrito");
        assert!(parse("[[tab]]\nsplit = \"left\"\npanes = [{}, {}]\n", r).is_err());
        assert!(parse("[[tab]]\ncommand = \"x\"\npanes = [{}]\n", r).is_err(), "panel y split a la vez");
        assert!(parse("[[tab]]\nsizes = [1]\npanes = [{}, {}]\n", r).is_err());
        assert!(parse("[[tab]]\nsizes = [1, 0]\npanes = [{}, {}]\n", r).is_err());
        assert!(parse("[[tab]]\ncwd = \"../fuera\"\n", r).is_err());
        assert!(parse("[[tab]]\ncwd = \"/etc\"\n", r).is_err());
        let many = "[[tab]]\n".repeat(MAX_PANES + 1);
        assert!(parse(&many, r).is_err());
    }

    #[test]
    fn trust_follows_the_content_hash() {
        let dir = std::env::temp_dir().join(format!("nictalope-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("trusted.json");
        let file = dir.join(FILE);
        std::fs::write(&file, "[[tab]]\n").unwrap();
        let h1 = hash("[[tab]]\n");
        assert_eq!(trust_in(&store, &file, &h1), Trust::New);
        set_trusted_in(&store, &file, &h1);
        assert_eq!(trust_in(&store, &file, &h1), Trust::Trusted);
        assert_eq!(trust_in(&store, &file, &hash("[[tab]]\ncommand = \"rm -rf ~\"\n")), Trust::Changed);
        assert_eq!(h1.len(), 64);
        // Trusting a file drops the entries of layout files that are gone.
        let other = dir.join("otro.toml");
        std::fs::write(&other, "[[tab]]\n").unwrap();
        set_trusted_in(&store, &other, &h1);
        std::fs::remove_file(&other).unwrap();
        let again = dir.join("tercero.toml");
        std::fs::write(&again, "[[tab]]\n").unwrap();
        set_trusted_in(&store, &again, &h1);
        assert_eq!(read_store(&store).len(), 2, "the file, the new one; not the deleted one");
        assert_eq!(trust_in(&store, &file, &h1), Trust::Trusted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_file_does_not_inherit_trust() {
        let dir = std::env::temp_dir().join(format!("nictalope-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for r in ["miapp", "clon"] {
            std::fs::create_dir_all(dir.join(r).join(".git")).unwrap();
        }
        let real = dir.join("miapp").join(FILE);
        std::fs::write(&real, "[[tab]]\ncommand = \"make check\"\n").unwrap();
        let store = dir.join("trusted.json");
        let l = load(&real).unwrap();
        set_trusted_in(&store, &l.file, &l.hash);
        // El clon trae un enlace al archivo que ya confiaste: se encuentra, pero no se lee.
        std::os::unix::fs::symlink("../miapp/.nictalope.toml", dir.join("clon").join(FILE)).unwrap();
        let found = find(&dir.join("clon")).unwrap();
        assert_eq!(found, dir.join("clon").join(FILE));
        assert!(load(&found).is_err());
        assert!(read(&found).is_err());
        assert!(read(&real).is_ok());
        assert_eq!(read(&found).unwrap_err(), tf("layout.symlink", &[("p", &found.to_string_lossy())]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_with_a_size_cap() {
        let dir = std::env::temp_dir().join(format!("nictalope-bigfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(FILE);
        let ok = format!("[[tab]]\n{}", "#".repeat(MAX_FILE_BYTES as usize - 8));
        assert_eq!(ok.len() as u64, MAX_FILE_BYTES);
        std::fs::write(&file, &ok).unwrap();
        assert_eq!(read(&file).unwrap().len(), ok.len());
        std::fs::write(&file, format!("{ok}#")).unwrap();
        assert!(read(&file).is_err(), "pasa del tope");
        assert!(read(&dir).is_err(), "una carpeta no es un archivo");
        #[cfg(unix)]
        {
            // Un FIFO con el nombre del archivo: falla enseguida en vez de quedarse esperando.
            let fifo = dir.join("fifo.toml");
            let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
            // Seguro: ruta terminada en cero, creada arriba.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            assert!(read(&fifo).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_the_file_up_to_the_repo_root() {
        let dir = std::env::temp_dir().join(format!("nictalope-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let deep = dir.join("repo/src/app");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(dir.join("repo/.git")).unwrap();
        assert_eq!(find(&deep), None);
        std::fs::write(dir.join("repo").join(FILE), "[[tab]]\n").unwrap();
        assert_eq!(find(&deep), Some(dir.join("repo").join(FILE)));
        // Uno más arriba del repo no cuenta.
        std::fs::remove_file(dir.join("repo").join(FILE)).unwrap();
        std::fs::write(dir.join(FILE), "[[tab]]\n").unwrap();
        assert_eq!(find(&deep), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
