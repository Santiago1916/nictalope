//! Guardia de secretos: reconoce API keys, tokens y claves privadas en un texto para taparlas en
//! pantalla y avisar antes de copiarlas, pegarlas o mandarlas a un agente.
//!
//! Solo patrones conocidos (prefijos de cada proveedor, PEM, JWT) y asignaciones `*_KEY=valor`
//! con un valor largo y de aspecto aleatorio: así un hash de git, un UUID o una ruta no disparan.
//! Todo es local: nada sale de la máquina.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use serde::Deserialize;

/// `[secrets]` del config.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct GuardConfig {
    /// Dibujar tapados los secretos que aparecen en el terminal.
    pub mask: bool,
    /// Pedir confirmación antes de copiar, pegar o mandar a un agente algo que trae un secreto.
    pub warn: bool,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self { mask: true, warn: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Anthropic,
    OpenAi,
    GitHub,
    Aws,
    Slack,
    Google,
    Stripe,
    PrivateKey,
    Jwt,
    /// `NOMBRE_KEY=valor`, `TOKEN: valor`, `"secret": "valor"`…
    Assignment,
}

impl Kind {
    /// El proveedor de la API key (es un nombre propio: no se traduce).
    pub fn provider(self) -> Option<&'static str> {
        Some(match self {
            Kind::Anthropic => "Anthropic",
            Kind::OpenAi => "OpenAI",
            Kind::GitHub => "GitHub",
            Kind::Aws => "AWS",
            Kind::Slack => "Slack",
            Kind::Google => "Google",
            Kind::Stripe => "Stripe",
            Kind::PrivateKey | Kind::Jwt | Kind::Assignment => return None,
        })
    }
}

/// Un secreto dentro del texto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Bytes del texto que ocupa el secreto (en una asignación, solo el valor).
    pub range: Range<usize>,
    pub kind: Kind,
    /// Bytes del comienzo que no son secretos (`ghp_`, `sk-ant-`, `AKIA`…) y se dejan ver.
    pub keep: usize,
    /// En una asignación, el nombre de la variable (`GITHUB_TOKEN`).
    pub name: String,
}

/// Caracteres que se ven al final de un secreto tapado (para reconocer cuál es).
pub const TAIL: usize = 4;
/// Carácter con el que se tapa.
pub const DOT: char = '•';

fn tok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn all(s: &str, f: impl Fn(u8) -> bool) -> bool {
    s.bytes().all(f)
}

fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

/// Un token con prefijo conocido: (tipo, bytes del prefijo que se dejan ver).
fn known(w: &str) -> Option<(Kind, usize)> {
    if let Some(rest) = w.strip_prefix("sk-ant-") {
        return (rest.len() >= 32 && all(rest, tok)).then_some((Kind::Anthropic, 7));
    }
    for p in ["sk-proj-", "sk-svcacct-", "sk-admin-"] {
        if let Some(rest) = w.strip_prefix(p) {
            return (rest.len() >= 32 && all(rest, tok)).then_some((Kind::OpenAi, p.len()));
        }
    }
    if let Some(rest) = w.strip_prefix("sk-") {
        let mixed = rest.bytes().any(|b| b.is_ascii_digit())
            && rest.bytes().any(|b| b.is_ascii_uppercase())
            && rest.bytes().any(|b| b.is_ascii_lowercase());
        return (rest.len() >= 32 && all(rest, alnum) && mixed).then_some((Kind::OpenAi, 3));
    }
    for p in ["ghp_", "gho_", "ghs_", "ghu_", "ghr_"] {
        if let Some(rest) = w.strip_prefix(p) {
            return (rest.len() >= 36 && all(rest, alnum)).then_some((Kind::GitHub, 4));
        }
    }
    if let Some(rest) = w.strip_prefix("github_pat_") {
        return (rest.len() >= 22 && all(rest, |b| alnum(b) || b == b'_')).then_some((Kind::GitHub, 11));
    }
    if (w.starts_with("AKIA") || w.starts_with("ASIA"))
        && w.len() == 20
        && all(&w[4..], |b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Some((Kind::Aws, 4));
    }
    let b = w.as_bytes();
    if w.len() >= 15 && w.starts_with("xox") && b"abposr".contains(&b[3]) && b[4] == b'-' {
        let rest = &w[5..];
        return (all(rest, |b| alnum(b) || b == b'-') && rest.bytes().any(|b| b.is_ascii_digit())).then_some((Kind::Slack, 5));
    }
    if w.starts_with("AIza") && w.len() == 39 {
        return Some((Kind::Google, 4));
    }
    for p in ["sk_live_", "rk_live_"] {
        if let Some(rest) = w.strip_prefix(p) {
            return (rest.len() >= 16 && all(rest, alnum)).then_some((Kind::Stripe, p.len()));
        }
    }
    None
}

/// Un JWT que empieza en `start` (`eyJ…` en cabecera y carga, y una firma): su fin.
fn jwt_at(s: &str, start: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut end = start;
    while end < b.len() && (tok(b[end]) || b[end] == b'.') {
        end += 1;
    }
    let token = s[start..end].trim_end_matches('.');
    let parts: Vec<&str> = token.split('.').collect();
    let ok = parts.len() == 3
        && parts[0].starts_with("eyJ")
        && parts[0].len() >= 10
        && parts[1].starts_with("eyJ")
        && parts[1].len() >= 10
        && parts[2].len() >= 16;
    ok.then_some(start + token.len())
}

/// Bits por carácter (entropía de Shannon).
fn entropy(s: &str) -> f64 {
    let mut counts: HashMap<char, usize> = HashMap::new();
    for c in s.chars() {
        *counts.entry(c).or_default() += 1;
    }
    let n = s.chars().count() as f64;
    counts.values().map(|&k| k as f64 / n).map(|p| -p * p.log2()).sum()
}

/// Cambios entre minúscula, mayúscula y dígito: un texto al azar salta todo el tiempo, una palabra no.
fn jumps(s: &str) -> usize {
    let class = |c: char| {
        if c.is_ascii_digit() {
            0
        } else if c.is_ascii_uppercase() {
            1
        } else if c.is_ascii_lowercase() {
            2
        } else {
            3
        }
    };
    s.chars().map(class).collect::<Vec<_>>().windows(2).filter(|w| w[0] != w[1]).count()
}

/// El nombre de la variable sugiere un secreto (`API_KEY`, `githubToken`, `client-secret`…).
fn secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD"].iter().any(|k| part.ends_with(k)))
}

/// Valor largo y de aspecto aleatorio (no una ruta, una URL, una referencia ni una palabra).
fn random_value(v: &str) -> bool {
    v.chars().count() >= 16
        && !v.starts_with(['/', '~', '.', '$', '{', '<', '%', '@'])
        && !v.contains("://")
        && !v.contains('.')
        && !v.starts_with("secret:")
        && v.chars().any(|c| c.is_ascii_digit())
        && v.chars().any(|c| c.is_ascii_alphabetic())
        && entropy(v) >= 3.3
        && jumps(v) >= 4
}

/// `NOMBRE=valor`, `NOMBRE: valor`, `"nombre": "valor"` con nombre de secreto y valor aleatorio.
fn assignments(s: &str, out: &mut Vec<Found>) {
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c != b'=' && c != b':' {
            continue;
        }
        // `==`, `::`, `:=` y `=>` son código, no asignaciones.
        if matches!(b.get(i + 1), Some(b'=' | b':' | b'>')) || (i > 0 && matches!(b[i - 1], b'=' | b':' | b'!' | b'<' | b'>')) {
            continue;
        }
        let mut j = i;
        while j > 0 && b[j - 1] == b' ' {
            j -= 1;
        }
        if j > 0 && matches!(b[j - 1], b'"' | b'\'') {
            j -= 1;
        }
        let name_end = j;
        while j > 0 && (tok(b[j - 1]) || b[j - 1] == b'.') {
            j -= 1;
        }
        let name = &s[j..name_end];
        if name.is_empty() || !secret_name(name) {
            continue;
        }
        let mut k = i + 1;
        while k < b.len() && b[k] == b' ' {
            k += 1;
        }
        if k < b.len() && matches!(b[k], b'"' | b'\'' | b'`') {
            k += 1;
        }
        let start = k;
        while k < b.len()
            && !b[k].is_ascii_whitespace()
            && !matches!(b[k], b'"' | b'\'' | b'`' | b',' | b';' | b'&' | b')' | b'(')
        {
            k += 1;
        }
        if b.get(k) == Some(&b'(') {
            continue;
        }
        let value = &s[start..k];
        if random_value(value) {
            out.push(Found { range: start..k, kind: Kind::Assignment, keep: 0, name: name.to_string() });
        }
    }
}

/// El cuerpo de las claves privadas PEM (entre `-----BEGIN … PRIVATE KEY-----` y su `-----END`).
fn private_keys(s: &str, out: &mut Vec<Found>) {
    let mut from = 0;
    while let Some(at) = s[from..].find("-----BEGIN ").map(|i| from + i) {
        let label_start = at + "-----BEGIN ".len();
        let Some(label_len) = s[label_start..].find("-----") else { break };
        let header_end = label_start + label_len + 5;
        if !s[label_start..label_start + label_len].contains("PRIVATE KEY") {
            from = header_end;
            continue;
        }
        let body_end = s[header_end..].find("-----END").map(|i| header_end + i).unwrap_or(s.len());
        let body = &s[header_end..body_end];
        let lead = body.len() - body.trim_start().len();
        let (start, end) = (header_end + lead, header_end + body.trim_end().len());
        if end > start {
            out.push(Found { range: start..end, kind: Kind::PrivateKey, keep: 0, name: String::new() });
        }
        from = body_end.max(header_end);
    }
}

/// Todos los secretos del texto, en orden y sin solaparse.
pub fn find(s: &str) -> Vec<Found> {
    let mut out = Vec::new();
    private_keys(s, &mut out);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !tok(b[i]) || (i > 0 && tok(b[i - 1])) {
            i += 1;
            continue;
        }
        if s[i..].starts_with("eyJ")
            && let Some(end) = jwt_at(s, i)
        {
            out.push(Found { range: i..end, kind: Kind::Jwt, keep: 3, name: String::new() });
            i = end;
            continue;
        }
        let mut j = i;
        while j < b.len() && tok(b[j]) {
            j += 1;
        }
        if let Some((kind, keep)) = known(&s[i..j]) {
            out.push(Found { range: i..j, kind, keep, name: String::new() });
        }
        i = j;
    }
    let mut extra = Vec::new();
    assignments(s, &mut extra);
    for f in extra {
        if !out.iter().any(|o| o.range.start < f.range.end && f.range.start < o.range.end) {
            out.push(f);
        }
    }
    out.sort_by_key(|f| f.range.start);
    out
}

pub fn contains(s: &str) -> bool {
    !find(s).is_empty()
}

/// Caracteres (índices de `char`, no bytes) que se tapan: todo el secreto menos su prefijo y los
/// últimos `TAIL` (si es corto, se tapa entero salvo el prefijo). Los espacios y saltos de línea
/// se respetan, para que un PEM tapado conserve sus líneas.
pub fn hidden_chars(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for f in find(s) {
        let first = s[..f.range.start].chars().count();
        let body: Vec<(usize, char)> = s[f.range.clone()].chars().enumerate().collect();
        let keep = s[f.range.start..f.range.start + f.keep].chars().count();
        let solid: Vec<usize> = body.iter().filter(|(_, c)| !c.is_whitespace()).map(|(i, _)| *i).collect();
        let n = solid.len();
        let tail = if n.saturating_sub(keep) > 2 * TAIL { TAIL } else { 0 };
        let mut run: Option<Range<usize>> = None;
        for &i in solid.iter().skip(keep).take(n.saturating_sub(keep + tail)) {
            let at = first + i;
            run = match run {
                Some(r) if r.end == at => Some(r.start..at + 1),
                Some(r) => {
                    out.push(r);
                    Some(at..at + 1)
                }
                None => Some(at..at + 1),
            };
        }
        out.extend(run);
    }
    out
}

/// El texto con los secretos tapados (`ghp_••••…a1b2`).
pub fn redact(s: &str) -> String {
    let hidden = hidden_chars(s);
    if hidden.is_empty() {
        return s.to_string();
    }
    s.chars().enumerate().map(|(i, c)| if hidden.iter().any(|r| r.contains(&i)) { DOT } else { c }).collect()
}

/// Celdas tapadas de una fila de la pantalla (fila del viewport, columnas).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hidden {
    pub line: i32,
    pub cols: Range<usize>,
}

/// Clave de la caché por panel: (cambios, scroll, columnas, filas, ¿mostrar temporalmente?).
type PaneViewKey = (u64, usize, usize, usize, bool);

/// Lo que tapa la grilla: caché por fila (por su texto), caché por panel quieto y el «mostrar unos segundos».
#[derive(Default)]
pub struct Screen {
    cache: HashMap<u64, Vec<Range<usize>>>,
    panes: HashMap<u64, (PaneViewKey, std::sync::Arc<[Hidden]>)>,
    revealed_until: Option<Instant>,
}

/// Cuántas filas se miran hacia arriba buscando el `-----BEGIN` de una clave a medio ver.
const PEM_LOOKBACK: i32 = 80;

fn text_hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Una fila completa de base64 (el cuerpo de una clave PEM).
fn base64_row(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 40 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
}

fn pem_marker(s: &str) -> Option<bool> {
    if s.contains("-----BEGIN ") && s.contains("PRIVATE KEY-----") {
        Some(true)
    } else if s.contains("-----END ") {
        Some(false)
    } else {
        None
    }
}

impl Screen {
    pub fn reveal(&mut self, d: Duration) {
        self.revealed_until = Some(Instant::now() + d);
    }

    pub fn hide(&mut self) {
        self.revealed_until = None;
    }

    pub fn forget_pane(&mut self, pane: u64) {
        self.panes.remove(&pane);
    }

    /// Versión con caché por panel: si `changes`, el scroll, el tamaño y el estado de ocultamiento
    /// no cambiaron desde el último cuadro, devuelve la tajada anterior en O(1) sin recorrer celdas.
    pub fn hidden_cells_cached<T>(&mut self, pane: u64, changes: u64, term: &Term<T>, enabled: bool) -> std::sync::Arc<[Hidden]> {
        let revealed = self.revealed().is_some();
        if !enabled || revealed {
            return std::sync::Arc::from(&[][..]);
        }
        let key = (changes, term.grid().display_offset(), term.columns(), term.screen_lines(), revealed);
        if let Some((k, cached)) = self.panes.get(&pane)
            && *k == key
        {
            return cached.clone();
        }
        if self.panes.len() > 128 {
            self.panes.clear();
        }
        let fresh: std::sync::Arc<[Hidden]> = self.hidden_cells(term, enabled).into();
        self.panes.insert(pane, (key, fresh.clone()));
        fresh
    }

    /// Mientras se muestran: hasta cuándo.
    pub fn revealed(&self) -> Option<Instant> {
        self.revealed_until.filter(|t| *t > Instant::now())
    }

    fn row_hidden(&mut self, text: &str) -> Vec<Range<usize>> {
        let key = text_hash(text);
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        if self.cache.len() > 4096 {
            self.cache.clear();
        }
        let v = hidden_chars(text);
        self.cache.insert(key, v.clone());
        v
    }

    /// Las celdas que se dibujan tapadas en lo que hoy está a la vista. Solo se escanean las filas
    /// visibles (unidas si una línea larga se partió); una fila que no cambió sale de la caché.
    pub fn hidden_cells<T>(&mut self, term: &Term<T>, enabled: bool) -> Vec<Hidden> {
        if !enabled || self.revealed().is_some() {
            return Vec::new();
        }
        let grid = term.grid();
        let (rows, cols) = (term.screen_lines() as i32, term.columns());
        if cols == 0 || rows == 0 {
            return Vec::new();
        }
        let offset = grid.display_offset() as i32;
        let history = grid.history_size() as i32;
        let top = -offset;
        let wraps = |l: i32| grid[Line(l)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let row_text = |l: i32| -> String { (0..cols).map(|c| grid[Line(l)][Column(c)].c).collect() };
        let mut line = top;
        while line > -history && top - line < 20 && wraps(line - 1) {
            line -= 1;
        }
        // ¿Arranca la vista en medio de una clave privada? Se busca su `BEGIN` más arriba.
        let mut in_pem = false;
        if base64_row(&row_text(top)) {
            let mut l = top - 1;
            while l >= -history && top - l <= PEM_LOOKBACK {
                if let Some(open) = pem_marker(&row_text(l)) {
                    in_pem = open;
                    break;
                }
                l -= 1;
            }
        }
        let mut out: Vec<Hidden> = Vec::new();
        let mut push = |l: i32, c: usize| {
            let vl = l + offset;
            if !(0..rows).contains(&vl) {
                return;
            }
            match out.last_mut() {
                Some(h) if h.line == vl && h.cols.end == c => h.cols.end = c + 1,
                _ => out.push(Hidden { line: vl, cols: c..c + 1 }),
            }
        };
        let mut text = String::with_capacity(cols);
        let mut map: Vec<(i32, usize)> = Vec::with_capacity(cols);
        while line < top + rows {
            text.clear();
            map.clear();
            loop {
                let row = &grid[Line(line)];
                for c in 0..cols {
                    let cell = &row[Column(c)];
                    if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                        continue;
                    }
                    text.push(cell.c);
                    map.push((line, c));
                }
                let more = wraps(line);
                line += 1;
                if !more || line >= top + rows {
                    break;
                }
            }
            match pem_marker(&text) {
                Some(open) => in_pem = open,
                None if in_pem => {
                    for (i, ch) in text.chars().enumerate() {
                        if !ch.is_whitespace() {
                            push(map[i].0, map[i].1);
                        }
                    }
                    continue;
                }
                None => {}
            }
            for r in self.row_hidden(&text) {
                for i in r {
                    if let Some(&(l, c)) = map.get(i) {
                        push(l, c);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Valores inventados, armados en tiempo de ejecución para que el código fuente no tenga nada
    // con forma de secreto real (los escáneres de secretos de GitHub también miran los tests).
    fn fake(prefix: &[&str], body: &str) -> String {
        let mut s = prefix.concat();
        s.push_str(body);
        s
    }

    const B36: &str = "Zx8Qm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye2Ua4";

    fn kinds(s: &str) -> Vec<Kind> {
        find(s).into_iter().map(|f| f.kind).collect()
    }

    #[test]
    fn known_prefixes() {
        let gh = fake(&["gh", "p_"], B36);
        assert_eq!(kinds(&format!("token: {gh} listo")), vec![Kind::GitHub]);
        assert_eq!(kinds(&fake(&["github", "_pat_"], "11ABCDEFG0123456789_abcdefghijXYZ")), vec![Kind::GitHub]);
        assert_eq!(kinds(&fake(&["sk-", "ant-"], "api03-Zx8Qm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye2Ua4-AA")), vec![Kind::Anthropic]);
        assert_eq!(kinds(&fake(&["sk-", "proj-"], B36)), vec![Kind::OpenAi]);
        assert_eq!(kinds(&fake(&["sk-"], "Zx8Qm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye2Ua4Bc6De8")), vec![Kind::OpenAi]);
        assert_eq!(kinds(&fake(&["AK", "IA"], "Q7ZX3M2LP4VN6RT9")), vec![Kind::Aws]);
        assert_eq!(kinds(&fake(&["xo", "xb-"], "1234567890-0987654321-Zx8Qm2Lp4Vn6")), vec![Kind::Slack]);
        assert_eq!(kinds(&fake(&["AI", "za"], "Sy-Zx8Qm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye")), vec![Kind::Google]);
        assert_eq!(kinds(&fake(&["sk", "_live_"], "Zx8Qm2Lp4Vn6Rt9Ks1Hd3")), vec![Kind::Stripe]);
        assert_eq!(kinds(&fake(&["rk", "_live_"], "Zx8Qm2Lp4Vn6Rt9Ks1Hd3")), vec![Kind::Stripe]);
    }

    #[test]
    fn jwt_and_private_keys() {
        let jwt = fake(&["ey", "J"], "hbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NSJ9.c2lnbmF0dXJhLWZhbHNhLTEyMzQ1Ng");
        assert_eq!(kinds(&format!("Authorization: Bearer {jwt}")), vec![Kind::Jwt]);
        let pem = format!(
            "{}\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQ\nQm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye2Ua4\n{}\n",
            ["-----BEGIN ", "PRIVATE KEY-----"].concat(),
            ["-----END ", "PRIVATE KEY-----"].concat()
        );
        let f = find(&pem);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].kind, Kind::PrivateKey);
        assert!(pem[f[0].range.clone()].starts_with("MIIE") && pem[f[0].range.clone()].ends_with("Ua4"));
        // Las claves públicas no son secretas.
        assert!(
            find("-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA\n-----END PUBLIC KEY-----").is_empty()
        );
    }

    #[test]
    fn assignments_with_random_values() {
        let v = "Xk9fQ2mZ7vL4pR8sT1wY6bN3cH5jD0gA";
        for text in [
            format!("export API_KEY={v}"),
            format!("GITHUB_TOKEN=\"{v}\""),
            format!("\"clientSecret\": \"{v}\","),
            format!("db_password: {v}"),
        ] {
            let f = find(&text);
            assert_eq!(f.len(), 1, "{text}");
            assert_eq!(&text[f[0].range.clone()], v);
            assert_eq!(f[0].kind, Kind::Assignment);
        }
        assert_eq!(find(&format!("GITHUB_TOKEN={v}"))[0].name, "GITHUB_TOKEN");
    }

    #[test]
    fn no_false_positives() {
        for text in [
            "commit 3f2a9c1b7e4d8a6f0c5b2e9d1a7f4c8b3e6d0a2f",
            "id 550e8400-e29b-41d4-a716-446655440000",
            "/Users/demo/.ssh/id_ed25519 y ~/proyectos/nictalope/src/secrets_guard.rs",
            "API_KEY=changeme",
            "SECRET_NAME=production_environment_value",
            "TOKEN_PATH=/var/run/secrets/kubernetes.io/serviceaccount/token",
            "api_key = settings.load_api_key_from_disk(path)",
            "if token == expected_token_value_123 {",
            "MY_KEY=${{ secrets.DEPLOY_KEY_2024_PRODUCTION }}",
            "OPENAI_API_KEY=secret:openai-trabajo",
            "desk-Zx8Qm2Lp4Vn6Rt9Ks1Hd3Fg5Jb7Wc0Ye2Ua4",
            "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            "https://example.com/docs?page=2&lang=es",
            "eyJ es el comienzo de un JWT, pero esto no es uno.",
        ] {
            assert!(find(text).is_empty(), "disparó: {text}");
        }
    }

    #[test]
    fn redact_keeps_prefix_and_tail() {
        let gh = fake(&["gh", "p_"], B36);
        let r = redact(&format!("clave {gh} fin"));
        assert!(r.starts_with("clave ghp_•"));
        assert!(r.ends_with("•2Ua4 fin"));
        assert!(!contains(&r));
        assert_eq!(r.chars().count(), format!("clave {gh} fin").chars().count());
        let aws = fake(&["AK", "IA"], "Q7ZX3M2LP4VN6RT9");
        assert_eq!(redact(&aws), format!("AKIA{}6RT9", "•".repeat(12)));
        assert_eq!(redact("nada que tapar"), "nada que tapar");
    }

    #[test]
    fn hidden_chars_are_char_indices() {
        let gh = fake(&["gh", "p_"], B36);
        let text = format!("ñandú {gh}");
        let h = hidden_chars(&text);
        assert_eq!(h, vec![10..10 + 32]);
    }

    #[test]
    fn screen_masks_visible_rows_and_reveals() {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::term::{Config, test::TermSize};
        use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
        let mut term = Term::new(Config::default(), &TermSize::new(30, 4), VoidListener);
        let mut parser: Processor<StdSyncHandler> = Processor::new();
        let gh = fake(&["gh", "p_"], B36);
        // 40 caracteres en 30 columnas: el token se parte en dos filas.
        parser.advance(&mut term, format!("ok\r\n{gh}").as_bytes());
        let mut screen = Screen::default();
        let hidden = screen.hidden_cells(&term, true);
        assert_eq!(hidden, vec![Hidden { line: 1, cols: 4..30 }, Hidden { line: 2, cols: 0..6 }]);
        assert_eq!(screen.cache.len(), 3);
        assert!(screen.hidden_cells(&term, false).is_empty());
        screen.reveal(Duration::from_secs(5));
        assert!(screen.hidden_cells(&term, true).is_empty());
        screen.hide();
        assert_eq!(screen.hidden_cells(&term, true).len(), 2);

        let a = screen.hidden_cells_cached(7, 1, &term, true);
        let b = screen.hidden_cells_cached(7, 1, &term, true);
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        let c = screen.hidden_cells_cached(7, 2, &term, true);
        assert!(!std::sync::Arc::ptr_eq(&a, &c));
        screen.forget_pane(7);
        assert!(!screen.panes.contains_key(&7));
    }
}
