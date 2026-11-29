//! Archivos nuevos que deja el agente (`[[outputs]]` de un plugin): un hilo mira cada pocos
//! segundos, con poco costo, los patrones de los plugins activos dentro de las carpetas de los
//! paneles abiertos y avisa de los archivos que aparecieron (o cambiaron) desde que empezó a mirar.
//!
//! Lo que ya estaba al empezar no cuenta, y un archivo se avisa cuando dejó de cambiar entre dos
//! vueltas (así no se avisa uno a medio escribir). Las carpetas y archivos ocultos solo cuentan si
//! el patrón los nombra (`.archify/**/*.html` mira dentro de `.archify`, pero no dentro de las
//! carpetas temporales `.archify-…` que deja ahí el instalador de un archivo).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Cada cuánto se mira.
const POLL: Duration = Duration::from_secs(2);
/// Entradas que se miran como mucho por carpeta y patrón (un `**` en un repo enorme no se come la máquina).
const MAX_ENTRIES: usize = 4000;
const MAX_DEPTH: usize = 8;
/// Carpetas de paneles que se miran como mucho.
const MAX_ROOTS: usize = 16;
/// Carpetas pesadas que un `*` o `**` no recorre (si el patrón las nombra, sí).
const SKIP_DIRS: &[&str] = &["node_modules", "target"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub plugin: String,
    pub glob: String,
    pub label: String,
}

/// Un archivo nuevo que encaja con el patrón de un plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub plugin: String,
    pub label: String,
    pub path: PathBuf,
}

/// Fecha de modificación y tamaño: si no cambian entre dos vueltas, el archivo está listo.
type Stamp = (Option<SystemTime>, u64);

fn has_wildcard(seg: &str) -> bool {
    seg.contains(['*', '?'])
}

/// Un nombre contra un segmento del patrón (`*` = cualquier cosa, `?` = un carácter). Los nombres
/// ocultos solo encajan con un segmento que también empieza con punto.
fn seg_match(p: &str, s: &str) -> bool {
    if s.starts_with('.') && !p.starts_with('.') {
        return false;
    }
    let (p, s): (Vec<char>, Vec<char>) = (p.chars().collect(), s.chars().collect());
    // Comparación con vuelta atrás al último `*` (lineal en la práctica).
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < s.len() {
        if i < p.len() && (p[i] == '?' || p[i] == s[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(st) = star {
            i = st + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Una ruta (en segmentos) contra un patrón (en segmentos); `**` es cualquier cantidad de carpetas
/// no ocultas.
pub fn glob_match(pat: &[&str], path: &[&str]) -> bool {
    match pat.first() {
        None => path.is_empty(),
        Some(&"**") => {
            glob_match(&pat[1..], path) || (!path.is_empty() && !path[0].starts_with('.') && glob_match(pat, &path[1..]))
        }
        Some(p) => !path.is_empty() && seg_match(p, path[0]) && glob_match(&pat[1..], &path[1..]),
    }
}

fn segments(glob: &str) -> Vec<&str> {
    glob.split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".").collect()
}

/// Los archivos de `root` que encajan con `glob`, con su sello. Empieza por la parte fija del
/// patrón (`.archify` en `.archify/**/*.html`): si esa carpeta no existe, no cuesta nada.
pub fn scan(root: &Path, glob: &str) -> Vec<(PathBuf, Stamp)> {
    let segs = segments(glob);
    let fixed = segs.iter().take_while(|s| !has_wildcard(s) && **s != "**").count();
    let rest = &segs[fixed..];
    let base = segs[..fixed].iter().fold(root.to_path_buf(), |p, s| p.join(s));
    let mut out = Vec::new();
    if rest.is_empty() {
        // Un archivo fijo, sin comodines.
        if let Ok(md) = std::fs::metadata(&base)
            && md.is_file()
        {
            out.push((base, (md.modified().ok(), md.len())));
        }
        return out;
    }
    let max_depth = if rest.contains(&"**") { MAX_DEPTH } else { rest.len() };
    let mut budget = MAX_ENTRIES;
    let mut stack: Vec<(PathBuf, Vec<String>)> = vec![(base, Vec::new())];
    while let Some((dir, rel)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if budget == 0 {
                return out;
            }
            budget -= 1;
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            let mut parts = rel.clone();
            parts.push(name.clone());
            if ft.is_dir() {
                if parts.len() < max_depth && !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                    stack.push((e.path(), parts));
                } else if parts.len() < max_depth && rest.first().is_some_and(|p| *p == name) {
                    // Una carpeta oculta o pesada que el patrón nombra tal cual.
                    stack.push((e.path(), parts));
                }
            } else if ft.is_file() {
                let view: Vec<&str> = parts.iter().map(String::as_str).collect();
                if glob_match(rest, &view)
                    && let Ok(md) = e.metadata()
                {
                    out.push((e.path(), (md.modified().ok(), md.len())));
                }
            }
        }
    }
    out
}

/// Lo que ya se vio, y lo que cambió en la última vuelta (se avisa en la siguiente si quedó igual).
#[derive(Default)]
pub struct Tracker {
    known: HashMap<PathBuf, Stamp>,
    pending: HashMap<PathBuf, Stamp>,
    /// (carpeta, patrón) que ya tienen su foto inicial.
    primed: HashSet<(PathBuf, String)>,
}

impl Tracker {
    /// Una vuelta: los archivos nuevos o cambiados que ya están quietos.
    pub fn step(&mut self, roots: &[PathBuf], patterns: &[Pattern]) -> Vec<Found> {
        let mut out = Vec::new();
        let active_roots: HashSet<&PathBuf> = roots.iter().collect();
        let active_globs: HashSet<&str> = patterns.iter().map(|p| p.glob.as_str()).collect();
        self.primed.retain(|(r, g)| active_roots.contains(r) && active_globs.contains(g.as_str()));
        // Un archivo que se ve dos veces en la misma vuelta (dos paneles en carpetas que se pisan)
        // cuenta una sola.
        let mut this_round = HashSet::new();
        let mut existing = HashSet::new();
        for root in roots {
            for pat in patterns {
                let files = scan(root, &pat.glob);
                for (p, _) in &files {
                    existing.insert(p.clone());
                }
                if self.primed.insert((root.clone(), pat.glob.clone())) {
                    // Lo que había al empezar a mirar no es nuevo.
                    for (path, st) in files {
                        self.known.entry(path).or_insert(st);
                    }
                    continue;
                }
                for (path, st) in files {
                    if self.known.get(&path) == Some(&st) || !this_round.insert(path.clone()) {
                        continue;
                    }

                    if self.pending.get(&path) == Some(&st) {
                        self.pending.remove(&path);
                        self.known.insert(path.clone(), st);
                        out.push(Found { plugin: pat.plugin.clone(), label: pat.label.clone(), path });
                    } else {
                        self.pending.insert(path, st);
                    }
                }
            }
        }
        self.known.retain(|p, _| existing.contains(p));
        self.pending.retain(|p, _| existing.contains(p));
        out
    }
}

#[derive(Default)]
struct Config {
    roots: Vec<PathBuf>,
    patterns: Vec<Pattern>,
}

/// El hilo que mira. Arranca recién cuando hay algún patrón.
pub struct Watcher {
    config: Arc<Mutex<Config>>,
    tx: Sender<Found>,
    rx: Receiver<Found>,
    ctx: eframe::egui::Context,
    started: bool,
    roots: Vec<PathBuf>,
    patterns: Vec<Pattern>,
}

impl Watcher {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { config: Arc::default(), tx, rx, ctx, started: false, roots: Vec::new(), patterns: Vec::new() }
    }

    pub fn set_patterns(&mut self, patterns: Vec<Pattern>) {
        if patterns != self.patterns {
            self.patterns = patterns;
            self.push();
        }
    }

    /// Las carpetas de los paneles abiertos (se llama en cada cuadro: sin cambios no hace nada).
    pub fn set_roots(&mut self, mut roots: Vec<PathBuf>) {
        roots.sort();
        roots.dedup();
        roots.truncate(MAX_ROOTS);
        if roots != self.roots {
            self.roots = roots;
            self.push();
        }
    }

    fn push(&mut self) {
        if let Ok(mut c) = self.config.lock() {
            c.roots = self.roots.clone();
            c.patterns = self.patterns.clone();
        }
        if !self.started && !self.patterns.is_empty() {
            self.started = true;
            let (config, tx, ctx) = (self.config.clone(), self.tx.clone(), self.ctx.clone());
            let _ = std::thread::Builder::new().name("plugin-outputs".into()).spawn(move || {
                let mut tracker = Tracker::default();
                loop {
                    let (roots, patterns) = match config.lock() {
                        Ok(c) => (c.roots.clone(), c.patterns.clone()),
                        Err(_) => return,
                    };
                    if !patterns.is_empty() {
                        for f in tracker.step(&roots, &patterns) {
                            if tx.send(f).is_err() {
                                return;
                            }
                            ctx.request_repaint();
                        }
                    }
                    std::thread::sleep(POLL);
                }
            });
        }
    }

    /// Lo que apareció desde la última vez.
    pub fn poll(&self) -> Vec<Found> {
        self.rx.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nictalope-outputs-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(root: &Path, rel: &[&str], body: &str) -> PathBuf {
        let p = rel.iter().fold(root.to_path_buf(), |p, s| p.join(s));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        p
    }

    fn m(glob: &str, path: &str) -> bool {
        glob_match(&segments(glob), &segments(path))
    }

    #[test]
    fn globs_match_like_the_shell() {
        assert!(m(".archify/**/*.html", ".archify/architecture-x-1/x.html"));
        assert!(m(".archify/**/*.html", ".archify/a/b/repo.analysis.html"));
        assert!(m(".archify/**/*.html", ".archify/x.html"), "** puede ser ninguna carpeta");
        assert!(!m(".archify/**/*.html", ".archify/a/x.json"));
        assert!(!m(".archify/**/*.html", ".archify/a/.archify-compare-1/x.html"), "las ocultas no cuentan");
        assert!(!m(".archify/**/*.html", ".archify/a/.x.html"));
        assert!(m("docs/*.md", "docs/a.md"));
        assert!(!m("docs/*.md", "docs/sub/a.md"));
        assert!(m("out/report-??.html", "out/report-01.html"));
        assert!(!m("out/report-??.html", "out/report-1.html"));
        assert!(m("*.html", "a.b.html"));
        assert!(!m("*.html", "a.html.tmp"));
    }

    #[test]
    fn only_new_and_settled_files_are_reported() {
        let root = tmp("track");
        put(&root, &[".archify", "viejo", "viejo.html"], "ya estaba");
        let pats = vec![Pattern { plugin: "archify".into(), glob: ".archify/**/*.html".into(), label: "Abrir".into() }];
        let roots = vec![root.clone()];
        let mut t = Tracker::default();
        assert!(t.step(&roots, &pats).is_empty(), "lo que había al empezar no cuenta");
        let new = put(&root, &[".archify", "architecture-demo-1", "demo.html"], "<html>");
        // Una carpeta temporal oculta (como la del instalador de Archify) y otro tipo de archivo, no.
        put(&root, &[".archify", "architecture-demo-1", ".archify-compare-x", "demo.html"], "a medias");
        put(&root, &[".archify", "architecture-demo-1", "candidate.json"], "{}");
        assert!(t.step(&roots, &pats).is_empty(), "se avisa cuando deja de cambiar");
        let found = t.step(&roots, &pats);
        assert_eq!(found, vec![Found { plugin: "archify".into(), label: "Abrir".into(), path: new.clone() }]);
        assert!(t.step(&roots, &pats).is_empty(), "una sola vez");
        // Si lo reescribe (una reparación), se vuelve a avisar.
        std::fs::write(&new, "<html> con más cosas").unwrap();
        t.step(&roots, &pats);
        assert_eq!(t.step(&roots, &pats).len(), 1);
        // Dos paneles en la misma carpeta (o en una subcarpeta): un solo aviso.
        let both = vec![root.clone(), root.clone()];
        put(&root, &[".archify", "otro", "otro.html"], "x");
        t.step(&both, &pats);
        assert_eq!(t.step(&both, &pats).len(), 1);
        // Si se borra y se recrea igual, o se cierra la carpeta, la caché se limpia sola.
        std::fs::remove_file(&new).unwrap();
        t.step(&roots, &pats);
        assert!(!t.known.contains_key(&new));
        put(&root, &[".archify", "architecture-demo-1", "demo.html"], "<html>");
        t.step(&roots, &pats);
        assert_eq!(t.step(&roots, &pats).len(), 1);
        t.step(&[], &pats);
        assert!(t.primed.is_empty() && t.known.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_missing_folder_costs_nothing_and_heavy_folders_are_skipped() {
        let root = tmp("scan");
        assert!(scan(&root, ".archify/**/*.html").is_empty());
        put(&root, &["node_modules", "pkg", "x.html"], "no");
        put(&root, &["docs", "x.html"], "sí");
        let got: Vec<PathBuf> = scan(&root, "**/*.html").into_iter().map(|(p, _)| p).collect();
        assert_eq!(got, vec![root.join("docs").join("x.html")]);
        // Un archivo fijo, sin comodines.
        assert_eq!(scan(&root, "docs/x.html").len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }
}
