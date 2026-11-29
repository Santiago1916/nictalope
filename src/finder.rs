//! Buscar en el historial, detectar links y rutas `archivo:línea`, y la selección rápida con etiquetas.
//! Todo corre sobre la grilla de alacritty con su buscador por regex (también ve el historial).

use std::path::{Path, PathBuf};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

/// URLs (mismo criterio que alacritty: corta en espacios, comillas y signos que no van en un link).
const URL: &str = r#"(https?://|file://|mailto:|ssh://|git://|ftp://)[^\u{0000}-\u{001F}\u{007F}-\u{009F}<>"'\s{}\^⟨⟩`]+"#;
/// Rutas con al menos una barra o una extensión, con `:línea` y `:columna` opcionales.
const PATH: &str = r"(~|\.{1,2})?/?([A-Za-z0-9_@+\-][A-Za-z0-9_.@+\-]*/)+[A-Za-z0-9_.@+\-]+(:[0-9]+){0,2}|[A-Za-z0-9_@+\-][A-Za-z0-9_.@+\-]*\.[A-Za-z][A-Za-z0-9]{0,7}(:[0-9]+){1,2}";
/// Hashes de git y similares (se filtran después: tienen que mezclar letras y números).
const HASH: &str = r"[0-9a-f]{7,40}";
/// IPs con puerto opcional.
const IP: &str = r"[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}(:[0-9]{1,5})?";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Url,
    Path,
    Hash,
    Ip,
}

/// Algo detectado en pantalla: dónde está y qué texto tiene.
#[derive(Clone, Debug)]
pub struct Found {
    pub range: Match,
    pub text: String,
    pub kind: Kind,
}

/// Las regex ya compiladas (compilarlas cuesta; se hace una vez).
pub struct Patterns {
    url: RegexSearch,
    path: RegexSearch,
    hash: RegexSearch,
    ip: RegexSearch,
}

impl Patterns {
    pub fn new() -> Self {
        let build = |p: &str| RegexSearch::new(p).expect("regex interna válida");
        Self { url: build(URL), path: build(PATH), hash: build(HASH), ip: build(IP) }
    }

    /// Todo lo que se puede abrir o copiar en la parte visible de la terminal.
    pub fn visible<T>(&mut self, term: &Term<T>) -> Vec<Found> {
        let mut out: Vec<Found> = Vec::new();
        for (kind, regex) in
            [(Kind::Url, &mut self.url), (Kind::Path, &mut self.path), (Kind::Ip, &mut self.ip), (Kind::Hash, &mut self.hash)]
        {
            for range in visible_matches(term, regex) {
                // Lo que ya cubre un patrón anterior (una ruta dentro de un URL) no se repite.
                if out.iter().any(|f| overlaps(&f.range, &range)) {
                    continue;
                }
                let text = term.bounds_to_string(*range.start(), *range.end());
                let text = trim_punctuation(&text).to_string();
                if text.is_empty() || !accept(kind, term, &range, &text) {
                    continue;
                }
                let end = shrink_end(*range.start(), text.chars().count());
                out.push(Found { range: *range.start()..=end, text, kind });
            }
        }
        out.sort_by_key(|f| *f.range.start());
        out
    }

    /// Link o ruta bajo un punto de la grilla (para abrir con ⌘ + clic).
    pub fn at<T>(&mut self, term: &Term<T>, point: Point) -> Option<Found> {
        self.visible(term).into_iter().find(|f| f.range.contains(&point) && matches!(f.kind, Kind::Url | Kind::Path))
    }
}

impl Default for Patterns {
    fn default() -> Self {
        Self::new()
    }
}

fn overlaps(a: &Match, b: &Match) -> bool {
    a.start() <= b.end() && b.start() <= a.end()
}

/// Recorta el final del rango a `len` celdas (después de quitar la puntuación del final).
fn shrink_end(start: Point, len: usize) -> Point {
    // Las coincidencias que nos interesan son casi siempre de una sola línea; si el texto se partió
    // en dos líneas, el final exacto da igual para pintar el subrayado.
    Point::new(start.line, Column(start.column.0 + len.saturating_sub(1)))
}

/// Saca la puntuación que suele quedar pegada al final de un link (`.`, `,`, `)` sin abrir...).
pub fn trim_punctuation(s: &str) -> &str {
    let mut s = s.trim();
    loop {
        let before = s;
        s = s.trim_end_matches(['.', ',', ';', '!', '?', '\'', '"', ':']);
        for (open, close) in [('(', ')'), ('[', ']')] {
            if s.ends_with(close) && s.matches(open).count() < s.matches(close).count() {
                s = &s[..s.len() - 1];
            }
        }
        if s == before {
            return s;
        }
    }
}

fn accept<T>(kind: Kind, term: &Term<T>, range: &Match, text: &str) -> bool {
    match kind {
        Kind::Url | Kind::Ip => true,
        // Una ruta suelta como "v0.2" o "e.g" no es ruta: se exige barra o :línea.
        Kind::Path => text.contains('/') || text.contains(':'),
        Kind::Hash => {
            let mixed = text.chars().any(|c| c.is_ascii_digit()) && text.chars().any(|c| c.is_ascii_alphabetic());
            mixed && isolated(term, range)
        }
    }
}

/// Que el hash no sea parte de una palabra más larga.
fn isolated<T>(term: &Term<T>, range: &Match) -> bool {
    let grid = term.grid();
    let word = |p: Point| grid[p].c.is_ascii_alphanumeric();
    let (s, e) = (*range.start(), *range.end());
    let before = s.column.0 > 0 && word(Point::new(s.line, Column(s.column.0 - 1)));
    let after = e.column.0 + 1 < term.columns() && word(Point::new(e.line, Column(e.column.0 + 1)));
    !before && !after
}

/// Coincidencias de una regex en las líneas que se ven ahora.
pub fn visible_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> Vec<Match> {
    let offset = term.grid().display_offset() as i32;
    let lines = term.screen_lines() as i32;
    let cols = term.columns();
    if cols == 0 || lines == 0 {
        return Vec::new();
    }
    let start = Point::new(Line(-offset), Column(0));
    let end = Point::new(Line(lines - 1 - offset), Column(cols - 1));
    RegexIter::new(start, end, Direction::Right, term, regex).take(500).collect()
}

/// Escapa un texto para buscarlo tal cual con el buscador por regex.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Estado de la búsqueda en el historial (⌘F).
#[derive(Default)]
pub struct Search {
    pub open: bool,
    pub query: String,
    /// Texto con el que se armó `regex` (para recompilar solo si cambia).
    compiled: String,
    regex: Option<RegexSearch>,
    /// La coincidencia seleccionada ahora.
    pub current: Option<Match>,
    /// Total de coincidencias en todo el historial (se calcula al cambiar el texto).
    pub total: usize,
    /// Posición de `current` entre todas (1 = la más vieja).
    pub index: Option<usize>,
    pub focus: bool,
}

impl Search {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.current = None;
        self.index = None;
    }

    fn regex(&mut self) -> Option<&mut RegexSearch> {
        if self.query.is_empty() {
            self.regex = None;
            self.compiled.clear();
            return None;
        }
        if self.compiled != self.query || self.regex.is_none() {
            self.regex = RegexSearch::new(&escape(&self.query)).ok();
            self.compiled = self.query.clone();
        }
        self.regex.as_mut()
    }

    /// Recalcula el total y salta a la coincidencia más reciente (la más cercana al final).
    pub fn refresh<T>(&mut self, term: &Term<T>) {
        self.current = None;
        self.total = 0;
        let Some(regex) = self.regex() else { return };
        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());
        let total = RegexIter::new(start, end, Direction::Right, term, regex).take(10_000).count();
        let current = term.search_next(regex, end, Direction::Left, Side::Right, None);
        self.total = total;
        self.current = current;
        self.index = self.position(term);
    }

    /// Siguiente coincidencia: hacia arriba (más vieja) o hacia abajo (más nueva).
    pub fn step<T>(&mut self, term: &Term<T>, older: bool) {
        let current = self.current.clone();
        let Some(regex) = self.regex() else { return };
        let (origin, dir, side) = match (&current, older) {
            (Some(m), true) => (*m.start(), Direction::Left, Side::Left),
            (Some(m), false) => (*m.end(), Direction::Right, Side::Right),
            (None, _) => (Point::new(term.bottommost_line(), term.last_column()), Direction::Left, Side::Right),
        };
        // `search_next` incluye el origen: se corre una celda para no volver a la misma.
        let origin = match dir {
            Direction::Left => origin.sub(term, alacritty_terminal::index::Boundary::Grid, 1),
            Direction::Right => origin.add(term, alacritty_terminal::index::Boundary::Grid, 1),
        };
        if let Some(m) = term.search_next(regex, origin, dir, side, None) {
            self.current = Some(m);
        }
        self.index = self.position(term);
    }

    /// Posición (1 = la más vieja) de la coincidencia actual, para mostrar "3/17".
    pub fn position<T>(&mut self, term: &Term<T>) -> Option<usize> {
        let current = self.current.clone()?;
        let regex = self.regex()?;
        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());
        RegexIter::new(start, end, Direction::Right, term, regex)
            .take(10_000)
            .position(|m| m.start() == current.start())
            .map(|i| i + 1)
    }

    /// Coincidencias visibles (para resaltarlas todas).
    pub fn visible<T>(&mut self, term: &Term<T>) -> Vec<Match> {
        match self.regex() {
            Some(r) => visible_matches(term, r),
            None => Vec::new(),
        }
    }
}

/// Etiquetas cortas para la selección rápida: primero una letra, después dos.
pub fn labels(n: usize) -> Vec<String> {
    const KEYS: &str = "asdfjklghqwertyuiopzxcvbnm";
    let keys: Vec<char> = KEYS.chars().collect();
    if n <= keys.len() {
        return keys.iter().take(n).map(|c| c.to_string()).collect();
    }
    let mut out = Vec::with_capacity(n);
    'outer: for a in &keys {
        for b in &keys {
            if out.len() == n {
                break 'outer;
            }
            out.push(format!("{a}{b}"));
        }
    }
    out
}

/// Estado de la selección rápida: lo encontrado, su etiqueta y lo que se lleva tecleado.
pub struct Hints {
    pub items: Vec<(String, Found)>,
    pub typed: String,
}

pub enum HintResult {
    /// Sigue esperando letras.
    Pending,
    /// Se eligió uno: copiar (o pegar si fue con mayúscula).
    Picked(String, bool),
    /// Ninguna etiqueta empieza así.
    Cancel,
}

impl Hints {
    pub fn new(found: Vec<Found>) -> Self {
        let labels = labels(found.len());
        Self { items: labels.into_iter().zip(found).collect(), typed: String::new() }
    }

    pub fn push(&mut self, text: &str) -> HintResult {
        let paste = text.chars().any(|c| c.is_uppercase());
        self.typed.push_str(&text.to_lowercase());
        let matching: Vec<&(String, Found)> = self.items.iter().filter(|(l, _)| l.starts_with(&self.typed)).collect();
        match matching.as_slice() {
            [] => HintResult::Cancel,
            [(label, f)] if *label == self.typed => HintResult::Picked(f.text.clone(), paste),
            _ => HintResult::Pending,
        }
    }
}

/// `src/app.rs:120:4` → (ruta, línea, columna), con la ruta resuelta contra la carpeta del panel.
pub fn split_location(text: &str, cwd: Option<&Path>) -> (PathBuf, Option<u32>, Option<u32>) {
    let mut parts = text.rsplitn(3, ':').collect::<Vec<_>>();
    parts.reverse();
    let num = |s: &str| s.parse::<u32>().ok();
    let (file, line, col) = match parts.as_slice() {
        [f, l, c] if num(l).is_some() && num(c).is_some() => (f.to_string(), num(l), num(c)),
        [f, l, c] if num(c).is_some() => (format!("{f}:{l}"), num(c), None),
        [f, l] if num(l).is_some() => (f.to_string(), num(l), None),
        _ => (text.to_string(), None, None),
    };
    let path = if let Some(rest) = file.strip_prefix("~/") {
        dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(&file))
    } else {
        let p = PathBuf::from(&file);
        match (p.is_absolute(), cwd) {
            (false, Some(dir)) => dir.join(p),
            _ => p,
        }
    };
    (path, line, col)
}

/// Texto para pegar rutas soltadas en la terminal: escapadas como lo hace el Terminal de macOS.
pub fn quote_dropped(paths: &[PathBuf]) -> String {
    let mut out = Vec::new();
    for p in paths {
        let s = p.to_string_lossy();
        if cfg!(windows) {
            out.push(if s.contains(' ') { format!("\"{s}\"") } else { s.to_string() });
        } else {
            let mut q = String::new();
            for c in s.chars() {
                if " \\'\"()[]{}&;|<>*?$`!#~".contains(c) {
                    q.push('\\');
                }
                q.push(c);
            }
            out.push(q);
        }
    }
    format!("{} ", out.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn term_with(text: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(80, 10), VoidListener);
        let mut parser: Processor<StdSyncHandler> = Processor::new();
        parser.advance(&mut term, text.replace('\n', "\r\n").as_bytes());
        term
    }

    #[test]
    fn detects_urls_paths_and_hashes() {
        let term = term_with("mira https://github.com/x/y. y src/app.rs:120:4 commit 1a0995a listo\n127.0.0.1:8080");
        let found = Patterns::new().visible(&term);
        let texts: Vec<(&str, Kind)> = found.iter().map(|f| (f.text.as_str(), f.kind)).collect();
        assert!(texts.contains(&("https://github.com/x/y", Kind::Url)), "{texts:?}");
        assert!(texts.contains(&("src/app.rs:120:4", Kind::Path)), "{texts:?}");
        assert!(texts.contains(&("1a0995a", Kind::Hash)), "{texts:?}");
        assert!(texts.contains(&("127.0.0.1:8080", Kind::Ip)), "{texts:?}");
    }

    #[test]
    fn plain_words_are_not_paths_or_hashes() {
        let term = term_with("version v0.2 lista, e.g. deadbeef facade 1234567");
        let found = Patterns::new().visible(&term);
        assert!(found.is_empty(), "{:?}", found.iter().map(|f| &f.text).collect::<Vec<_>>());
    }

    #[test]
    fn search_finds_and_steps_through_matches() {
        let term = term_with("error uno\nnada\nerror dos\nerror tres");
        let mut s = Search { query: "error".into(), ..Default::default() };
        s.refresh(&term);
        assert_eq!(s.total, 3);
        // Arranca por la más reciente.
        assert_eq!(s.current.as_ref().unwrap().start().line, Line(3));
        s.step(&term, true);
        assert_eq!(s.current.as_ref().unwrap().start().line, Line(2));
        s.step(&term, true);
        assert_eq!(s.current.as_ref().unwrap().start().line, Line(0));
        assert_eq!(s.position(&term), Some(1));
        s.step(&term, false);
        assert_eq!(s.current.as_ref().unwrap().start().line, Line(2));
    }

    #[test]
    fn search_is_literal() {
        let term = term_with("a.b axb");
        let mut s = Search { query: "a.b".into(), ..Default::default() };
        s.refresh(&term);
        assert_eq!(s.total, 1);
    }

    #[test]
    fn locations() {
        let cwd = Path::new("/repo");
        assert_eq!(split_location("src/a.rs:12:3", Some(cwd)), (PathBuf::from("/repo/src/a.rs"), Some(12), Some(3)));
        assert_eq!(split_location("/x/b.rs:7", Some(cwd)), (PathBuf::from("/x/b.rs"), Some(7), None));
        assert_eq!(split_location("c.rs", None), (PathBuf::from("c.rs"), None, None));
    }

    #[test]
    fn hint_labels_and_picking() {
        assert_eq!(labels(3), vec!["a", "s", "d"]);
        assert_eq!(labels(30).len(), 30);
        assert_eq!(labels(30)[0], "aa");
        let term = term_with("1a0995a y 262f6ee");
        let mut h = Hints::new(Patterns::new().visible(&term));
        assert!(matches!(h.push("S"), HintResult::Picked(t, true) if t == "262f6ee"));
    }

    #[test]
    fn dropped_paths_are_escaped() {
        if !cfg!(windows) {
            assert_eq!(quote_dropped(&[PathBuf::from("/a/mi foto.png")]), "/a/mi\\ foto.png ");
        }
        assert_eq!(trim_punctuation("https://x.y/(a)."), "https://x.y/(a)");
        assert_eq!(trim_punctuation("https://x.y/a),"), "https://x.y/a");
    }
}
