//! Imágenes pegadas en un panel: copia privada en disco, marcadores en la pantalla y su asociación.
//!
//! Claude Code (y Codex, opencode…) no muestran la imagen que se pega: dejan un marcador como
//! `[Image #1]`. nictalope guarda su propia copia en el momento de pegar (⌃V, ⌘V o soltar un archivo)
//! y, cuando aparece en pantalla un marcador nuevo, lo asocia a esa copia para dibujar la miniatura.
//!
//! La asociación no supone que la numeración empiece en 1: el agente numera por conversación (al
//! retomar una sesión sigue desde la última). Cada imagen registrada queda «pendiente» con el número
//! más alto que se veía al pegarla, y se ata al primer marcador nuevo con un número mayor. Al cambiar
//! la sesión del agente (`/clear`, otra conversación) todo se reinicia.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Más que esto sin que aparezca su marcador: la imagen no llegó al agente (no había imagen, era un shell…).
pub const PENDING_FOR: Duration = Duration::from_secs(20);
/// Imágenes guardadas por sesión (las más viejas se borran).
pub const MAX_PER_SESSION: usize = 60;
/// Una imagen más grande que esto (en píxeles) no se copia a disco (sí se muestra su miniatura).
pub const MAX_PIXELS: usize = 50_000_000;
/// Un archivo soltado más pesado que esto no se copia.
pub const MAX_FILE_BYTES: u64 = 40 * 1024 * 1024;
/// Carpetas de sesión más viejas que esto se borran al arrancar.
pub const KEEP_FOR: Duration = Duration::from_secs(14 * 24 * 3600);
/// Tope de toda la carpeta: se borran las sesiones más viejas hasta quedar debajo.
pub const MAX_TOTAL_BYTES: u64 = 400 * 1024 * 1024;
/// Lado más largo de la miniatura que se guarda en memoria (alcanza para el tooltip en pantallas 2×).
pub const THUMB_SIDE: usize = 640;
/// Tiempo sin verse en pantalla tras el cual se suelta la miniatura/textura en memoria.
pub const IDLE_EVICT: Duration = Duration::from_secs(45);
/// Máximo de miniaturas/texturas activas en memoria por panel (se expulsan las menos recientes).
pub const MAX_CACHED_PER_PANE: usize = 8;
/// Máximo de miniaturas/texturas activas en memoria sumando todos los paneles (LRU global).
pub const MAX_CACHED_GLOBAL: usize = 24;

static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_seq() -> u64 {
    NEXT_SEQ.fetch_add(1, Ordering::Relaxed)
}

// ------------------------------------------------------------------ marcadores

/// Un marcador de imagen en una fila de la pantalla.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    /// Columnas que ocupa, `[` y `]` incluidos.
    pub cols: Range<usize>,
    /// `[Image #3]` → 3.
    pub number: Option<u32>,
    /// `[image 640x480 PNG]` → (640, 480).
    pub dims: Option<(u32, u32)>,
}

/// Palabras que abren un marcador: `[Image #1]`, `[image 1]`, `[IMG-1]`, `[Pasted image 2]`…
const WORDS: [&str; 2] = ["image", "img"];

/// Busca los marcadores de una fila (un carácter por celda, así el índice es la columna).
pub fn find_markers(row: &str) -> Vec<Marker> {
    let chars: Vec<char> = row.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '[' {
            i += 1;
            continue;
        }
        // El `]` de cierre, cerca y sin otro `[` en el medio.
        let close = chars[i + 1..].iter().take(48).position(|c| *c == ']' || *c == '[');
        match close {
            Some(n) if chars[i + 1 + n] == ']' => {
                let inner: String = chars[i + 1..i + 1 + n].iter().collect();
                if let Some((number, dims)) = parse_inner(&inner) {
                    out.push(Marker { cols: i..i + n + 2, number, dims });
                }
                i += n + 2;
            }
            Some(n) => i += n + 1,
            None => i += 1,
        }
    }
    out
}

/// Número y tamaño de un marcador.
type Parsed = (Option<u32>, Option<(u32, u32)>);

fn parse_inner(inner: &str) -> Option<Parsed> {
    let lower = inner.trim().to_lowercase();
    let body = lower.strip_prefix("pasted ").unwrap_or(&lower);
    let rest = WORDS.iter().find_map(|w| body.strip_prefix(w))?;
    // `[images are cool]` no es un marcador: después de la palabra va un separador o nada.
    if !rest.is_empty() && !rest.starts_with([' ', '#', '-', '_', ':']) {
        return None;
    }
    let rest = rest.trim_start_matches([' ', '#', '-', '_', ':']);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    let number = (!digits.is_empty() && !after.starts_with(['x', '×'])).then(|| digits.parse().ok()).flatten();
    let dims = rest.split_whitespace().find_map(parse_dims);
    (number.is_some() || dims.is_some()).then_some((number, dims))
}

/// `640x480` o `640×480`.
fn parse_dims(token: &str) -> Option<(u32, u32)> {
    let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '×');
    let (w, h) = token.split_once('x').or_else(|| token.split_once('×'))?;
    Some((w.parse().ok().filter(|w| *w > 0)?, h.parse().ok().filter(|h| *h > 0)?))
}

// ------------------------------------------------------------------ imágenes

/// Miniatura RGBA en memoria (la textura se arma con ella).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// Lo que deja el hilo que copia la imagen.
#[derive(Clone, Debug)]
pub struct Loaded {
    /// Tamaño original.
    pub size: (u32, u32),
    /// La copia en disco (None si era demasiado grande para guardarla o si falló su recarga).
    pub path: Option<PathBuf>,
    /// Tamaño de la miniatura (`w`, `h`), disponible aunque `thumb` se haya soltado.
    pub thumb_size: (usize, usize),
    /// Miniatura RGBA en memoria; se puede soltar cuando hay copia en `path` y recargar bajo demanda.
    pub thumb: Option<Thumb>,
}

impl Loaded {
    pub fn new(size: (u32, u32), path: Option<PathBuf>, thumb: Thumb) -> Self {
        let thumb_size = (thumb.w, thumb.h);
        Self { size, path, thumb_size, thumb: Some(thumb) }
    }

    /// Devuelve la miniatura en memoria o la recarga desde `path`. Si el archivo ya no existe o no
    /// se puede decodificar, limpia `path` para no reintentar leer del disco en cada cuadro.
    pub fn ensure_thumb(&mut self) -> Option<&Thumb> {
        if self.thumb.is_none() {
            let path = self.path.as_ref()?;
            match load_thumb(path) {
                Some(t) => {
                    self.thumb_size = (t.w, t.h);
                    self.thumb = Some(t);
                }
                None => {
                    self.path = None;
                    return None;
                }
            }
        }
        self.thumb.as_ref()
    }

    /// Suelta el búfer RGBA solo cuando hay respaldo en disco (`path.is_some()`).
    pub fn drop_thumb_if_backed(&mut self) -> bool {
        if self.path.is_some() { self.thumb.take().is_some() } else { false }
    }
}

#[derive(Clone, Debug)]
pub enum Shot {
    Loading,
    Ready(Loaded),
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoundTo {
    Number(u32),
    Dims((u32, u32)),
}

/// Imagen pegada en el prompt del agente que todavía no se envió.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsubmitted {
    pub idx: usize,
    hint: u32,
    bound: Option<BoundTo>,
}

impl Unsubmitted {
    /// Número de etiqueta (`#1`, `#2`…): el marcador real si ya se asoció, o el esperado mientras carga.
    pub fn number(&self) -> u32 {
        match self.bound {
            Some(BoundTo::Number(n)) => n,
            _ => self.hint,
        }
    }
}

/// Las imágenes pegadas en un panel durante una sesión del agente.
#[derive(Debug, Default)]
pub struct Pasted {
    /// Sesión del agente a la que pertenecen (si se sabe).
    pub session: Option<String>,
    /// Sube con cada reinicio: los resultados de hilos viejos se descartan.
    pub generation: u64,
    pub shots: Vec<Shot>,
    /// (índice en `shots`, número más alto visto al pegarla, cuándo).
    pending: VecDeque<(usize, u32, Instant)>,
    bound: HashMap<u32, usize>,
    max_seen: u32,
    rows: HashMap<u64, Vec<Marker>>,
    /// Entradas con miniatura o textura activa en memoria: `idx -> (última vez vista, orden monotónico)`.
    seen: HashMap<usize, (Instant, u64)>,
    /// Imágenes pegadas en el prompt actual que todavía no se enviaron.
    unsubmitted: Vec<Unsubmitted>,
}

fn text_hash(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl Pasted {
    pub fn new(session: Option<String>) -> Self {
        Self { session, ..Default::default() }
    }

    /// Sin imágenes no hay nada que buscar en la pantalla.
    pub fn is_empty(&self) -> bool {
        self.shots.iter().all(|s| matches!(s, Shot::Failed))
    }

    /// Los marcadores de una fila, con caché por texto (la pantalla casi no cambia entre cuadros).
    pub fn markers(&mut self, row: &str) -> &[Marker] {
        if self.rows.len() > 1024 {
            self.rows.clear();
        }
        // Lo barato primero: sin `[` no hay marcador.
        let key = if row.contains('[') { text_hash(row) } else { 0 };
        self.rows.entry(key).or_insert_with(|| if key == 0 { Vec::new() } else { find_markers(row) })
    }

    /// Una imagen nueva, pegada cuando el número más alto visible era `visible_max`.
    pub fn begin(&mut self, visible_max: u32, now: Instant) -> usize {
        let floor = visible_max.max(self.max_seen).max(self.bound.keys().copied().max().unwrap_or(0));
        let hint = self.unsubmitted.last().map(|u| u.number().max(floor) + 1).unwrap_or(floor + 1);
        self.shots.push(Shot::Loading);
        let idx = self.shots.len() - 1;
        self.pending.push_back((idx, floor, now));
        self.unsubmitted.push(Unsubmitted { idx, hint, bound: None });
        idx
    }

    /// El hilo terminó: la imagen está lista o no había imagen.
    pub fn finish(&mut self, idx: usize, result: Option<Loaded>) {
        self.finish_at(idx, result, Instant::now());
    }

    /// Como [`Self::finish`], registrando `now` como instante inicial en la caché LRU.
    pub fn finish_at(&mut self, idx: usize, result: Option<Loaded>, now: Instant) {
        let Some(shot) = self.shots.get_mut(idx) else { return };
        match result {
            Some(l) => {
                *shot = Shot::Ready(l);
                self.seen.insert(idx, (now, next_seq()));
            }
            None => {
                *shot = Shot::Failed;
                self.pending.retain(|(i, _, _)| *i != idx);
                self.bound.retain(|_, i| *i != idx);
                self.seen.remove(&idx);
                self.unsubmitted.retain(|u| u.idx != idx);
            }
        }
    }

    /// Marca la imagen `idx` como vista en `now` (para conservar su textura/miniatura en la caché LRU).
    pub fn touch(&mut self, idx: usize, now: Instant) {
        if matches!(self.shots.get(idx), Some(Shot::Ready(_))) {
            self.seen.insert(idx, (now, next_seq()));
        }
    }

    /// Asegura que `idx` tenga su `Thumb` en memoria (recargándola de disco si se expulsó) y actualiza su uso LRU.
    pub fn ensure_thumb(&mut self, idx: usize, now: Instant) -> Option<&Thumb> {
        let Shot::Ready(l) = self.shots.get_mut(idx)? else { return None };
        if l.ensure_thumb().is_none() {
            self.seen.remove(&idx);
            return None;
        }
        self.seen.insert(idx, (now, next_seq()));
        let Shot::Ready(l) = &self.shots[idx] else { unreachable!() };
        l.thumb.as_ref()
    }

    /// Suelta el búfer RGBA una vez creada la `TextureHandle` si hay respaldo en disco, manteniendo
    /// la entrada en `seen` para que la textura siga sujeta al tope LRU y a `IDLE_EVICT`.
    pub fn release_rgba(&mut self, idx: usize) {
        if let Some(Shot::Ready(l)) = self.shots.get_mut(idx) {
            l.drop_thumb_if_backed();
        }
    }

    #[cfg(test)]
    pub fn cached_len(&self) -> usize {
        self.seen.len()
    }

    fn is_protected(&self, idx: usize) -> bool {
        self.pending.iter().any(|(i, _, _)| *i == idx) || self.unsubmitted.iter().any(|u| u.idx == idx)
    }

    fn evict_slot(&mut self, idx: usize) {
        self.seen.remove(&idx);
        if let Some(Shot::Ready(l)) = self.shots.get_mut(idx) {
            l.drop_thumb_if_backed();
        }
    }

    /// Expulsa las miniaturas/texturas inactivas (`IDLE_EVICT`) y aplica el tope LRU del panel (`MAX_CACHED_PER_PANE`).
    /// Devuelve los índices expulsados para liberar también sus texturas.
    pub fn evict(&mut self, now: Instant) -> Vec<usize> {
        let mut idle: Vec<(Instant, u64, usize)> = self
            .seen
            .iter()
            .filter(|&(&idx, &(at, _))| now.saturating_duration_since(at) >= IDLE_EVICT && !self.is_protected(idx))
            .map(|(&idx, &(at, seq))| (at, seq, idx))
            .collect();
        idle.sort_unstable();
        let mut out = Vec::new();
        for (_, _, idx) in idle {
            self.evict_slot(idx);
            out.push(idx);
        }
        if self.seen.len() > MAX_CACHED_PER_PANE {
            let mut entries: Vec<(Instant, u64, usize)> = self.seen.iter().map(|(&idx, &(at, seq))| (at, seq, idx)).collect();
            entries.sort_unstable();
            for (_, _, idx) in entries.into_iter().take(self.seen.len() - MAX_CACHED_PER_PANE) {
                self.evict_slot(idx);
                out.push(idx);
            }
        }
        out
    }

    /// Tiempo restante hasta que venza por inactividad la entrada fuera de pantalla más antigua.
    pub fn next_idle_evict(&self, now: Instant) -> Option<Duration> {
        self.seen
            .iter()
            .filter(|&(&idx, &(at, _))| at < now && !self.is_protected(idx))
            .map(|(_, &(at, _))| IDLE_EVICT.saturating_sub(now.saturating_duration_since(at)))
            .min()
    }

    /// Ata los marcadores nuevos de la pantalla a las imágenes pendientes, en orden.
    #[cfg(test)]
    pub fn bind(&mut self, visible: &[Marker], now: Instant) {
        self.bind_at(visible, true, now);
    }

    /// Ata los marcadores visibles y actualiza las imágenes sin enviar. Si `at_bottom` es cierto
    /// (`display_offset == 0`) y un marcador ya atado desaparece antes de enviar (p. ej. Backspace),
    /// se retira de las imágenes sin enviar.
    pub fn bind_at(&mut self, visible: &[Marker], at_bottom: bool, now: Instant) {
        let mut expired = Vec::new();
        self.pending.retain(|&(idx, _, at)| {
            let keep = now.saturating_duration_since(at) < PENDING_FOR;
            if !keep {
                expired.push(idx);
            }
            keep
        });
        if !expired.is_empty() {
            self.unsubmitted.retain(|u| u.bound.is_some() || !expired.contains(&u.idx));
        }
        let mut numbers: Vec<u32> = visible.iter().filter_map(|m| m.number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        for n in &numbers {
            if self.bound.contains_key(n) {
                continue;
            }
            match self.pending.front() {
                Some(&(idx, floor, _)) if *n > floor => {
                    self.pending.pop_front();
                    self.bound.insert(*n, idx);
                    if let Some(u) = self.unsubmitted.iter_mut().find(|u| u.idx == idx) {
                        u.bound = Some(BoundTo::Number(*n));
                    }
                }
                _ => {}
            }
        }
        // Los marcadores con tamaño (`[image 640x480 PNG]`) se atan por el tamaño, no por el número.
        for m in visible.iter().filter(|m| m.number.is_none()) {
            let Some(d) = m.dims else { continue };
            if let Some(pos) = self.pending.iter().position(|(i, _, _)| self.size_of(*i) == Some(d)) {
                let (idx, _, _) = self.pending.remove(pos).unwrap();
                if let Some(u) = self.unsubmitted.iter_mut().find(|u| u.idx == idx) {
                    u.bound = Some(BoundTo::Dims(d));
                }
            }
        }
        if let Some(n) = numbers.last() {
            self.max_seen = self.max_seen.max(*n);
        }
        if at_bottom {
            self.unsubmitted.retain(|u| match u.bound {
                None => true,
                Some(BoundTo::Number(n)) => numbers.binary_search(&n).is_ok(),
                Some(BoundTo::Dims(d)) => visible.iter().any(|m| m.number.is_none() && m.dims == Some(d)),
            });
        }
    }

    /// El prompt se envió (o se canceló): las imágenes ya no están pendientes en la tira inferior.
    pub fn submit(&mut self) {
        self.unsubmitted.clear();
    }

    /// Imágenes actualmente en el prompt sin enviar (en el orden en que se pegaron).
    pub fn unsubmitted(&self) -> &[Unsubmitted] {
        &self.unsubmitted
    }

    /// ¿Queda alguna imagen sin enviar (`Loading` o `Ready`) en el prompt actual?
    pub fn has_unsubmitted(&self) -> bool {
        self.unsubmitted.iter().any(|u| matches!(self.shots.get(u.idx), Some(Shot::Loading | Shot::Ready(_))))
    }

    fn size_of(&self, idx: usize) -> Option<(u32, u32)> {
        match self.shots.get(idx)? {
            Shot::Ready(l) => Some(l.size),
            _ => None,
        }
    }

    /// La imagen de un marcador (índice en `shots`), si ya se sabe.
    pub fn shot_for(&self, m: &Marker) -> Option<usize> {
        if let Some(n) = m.number {
            return self.bound.get(&n).copied();
        }
        let d = m.dims?;
        (0..self.shots.len()).rev().find(|i| self.size_of(*i) == Some(d))
    }

    /// Otra sesión del agente: la numeración vuelve a empezar.
    pub fn reset(&mut self, session: Option<String>) {
        *self = Self { session, generation: self.generation + 1, ..Default::default() };
    }

    /// ¿Hay imágenes pegadas que todavía no tienen marcador? (el hilo aún no termina o el agente no respondió).
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

/// Distancia máxima en filas para fusionar repeticiones seguidas del mismo marcador (p. ej. Claude Code
/// imprime `❯ [Image #2] …` y debajo `⎿  [Image #2]`).
pub const DEDUP_ROW_SPAN: usize = 6;

/// Apariciones agrupadas de una misma imagen en la grilla visible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineGroup {
    pub idx: usize,
    pub number: Option<u32>,
    /// Primera aparición `(fila, columnas)`, donde se ancla la única miniatura flotante.
    pub primary: (usize, Range<usize>),
    /// Todas las apariciones del grupo (incluyendo `primary`), para subrayarlas y activar el tooltip.
    pub spans: Vec<(usize, Range<usize>)>,
    /// `false` cuando la imagen sigue en la tira inferior sin enviar (`image_strip`), para no duplicarla.
    pub floating: bool,
}

/// Agrupa marcadores cercanos del mismo `idx` para no pintar dos miniaturas solapadas por turno.
pub fn group_inline_markers(resolved: Vec<(usize, Marker, usize)>, strip_indices: &[usize]) -> Vec<InlineGroup> {
    let mut groups: Vec<InlineGroup> = Vec::new();
    for (row, marker, idx) in resolved {
        if let Some(g) = groups.iter_mut().rev().find(|g| g.idx == idx)
            && let Some((last_row, _)) = g.spans.last()
            && row.saturating_sub(*last_row) <= DEDUP_ROW_SPAN
        {
            g.spans.push((row, marker.cols));
            if g.number.is_none() {
                g.number = marker.number;
            }
            continue;
        }
        let span = (row, marker.cols);
        groups.push(InlineGroup {
            idx,
            number: marker.number,
            primary: span.clone(),
            spans: vec![span],
            floating: !strip_indices.contains(&idx),
        });
    }
    groups
}

/// Aplica la expulsión por inactividad y por panel en cada uno, y luego el tope global
/// (`MAX_CACHED_GLOBAL`) entre todos los paneles expulsando las entradas menos recientemente vistas.
pub fn evict_all<'a, K: Copy + Ord>(panes: impl IntoIterator<Item = (K, &'a mut Pasted)>, now: Instant) -> Vec<(K, usize)> {
    let mut panes: Vec<(K, &mut Pasted)> = panes.into_iter().collect();
    panes.sort_by_key(|(k, _)| *k);
    let mut out = Vec::new();
    for (k, store) in &mut panes {
        for idx in store.evict(now) {
            out.push((*k, idx));
        }
    }
    let total: usize = panes.iter().map(|(_, s)| s.seen.len()).sum();
    if total > MAX_CACHED_GLOBAL {
        let mut global: Vec<(Instant, u64, usize, usize)> = panes
            .iter()
            .enumerate()
            .flat_map(|(pos, (_, s))| s.seen.iter().map(move |(&idx, &(at, seq))| (at, seq, pos, idx)))
            .collect();
        global.sort_unstable();
        for (_, _, pos, idx) in global.into_iter().take(total - MAX_CACHED_GLOBAL) {
            let (k, ref mut store) = panes[pos];
            store.evict_slot(idx);
            out.push((k, idx));
        }
    }
    out
}

// ------------------------------------------------------------------ disco

/// `<datos>/pasted-images`.
pub fn base_dir(data: &Path) -> PathBuf {
    data.join("pasted-images")
}

/// Nombre seguro para la carpeta de una sesión.
pub fn session_dir(base: &Path, key: &str) -> PathBuf {
    let clean: String = key.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(64).collect();
    base.join(if clean.is_empty() { "sin-sesion".to_string() } else { clean })
}

/// Crea la carpeta con permisos privados (solo el usuario).
/// También la de arriba (`pasted-images`), que guarda las de todas las sesiones.
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let private = std::fs::Permissions::from_mode(0o700);
        if let Some(parent) = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "pasted-images")) {
            std::fs::set_permissions(parent, private.clone())?;
        }
        std::fs::set_permissions(dir, private)?;
    }
    Ok(())
}

/// Escribe un archivo que solo el usuario puede leer.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(bytes)
}

/// Un nombre nuevo en la carpeta de la sesión; deja como mucho `MAX_PER_SESSION` imágenes.
pub fn next_file(dir: &Path) -> PathBuf {
    let mut files = list_files(dir);
    files.sort_by_key(|(_, t, _)| *t);
    while files.len() >= MAX_PER_SESSION {
        let (p, _, _) = files.remove(0);
        let _ = std::fs::remove_file(p);
    }
    let ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let mut n = 0;
    loop {
        let p = dir.join(format!("{ms}-{n}.png"));
        if !p.exists() {
            return p;
        }
        n += 1;
    }
}

fn list_files(dir: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (e.path(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))
        })
        .collect()
}

/// Limpieza al arrancar: fuera las sesiones viejas y, si la carpeta pesa demasiado, las más antiguas.
/// `keep` es la carpeta en uso (nunca se borra).
pub fn cleanup(base: &Path, now: SystemTime, keep: Option<&Path>) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    let mut dirs: Vec<(PathBuf, SystemTime, u64)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            let files = list_files(&e.path());
            let newest = files.iter().map(|(_, t, _)| *t).max().unwrap_or(SystemTime::UNIX_EPOCH);
            (e.path(), newest, files.iter().map(|(_, _, s)| s).sum())
        })
        .collect();
    dirs.retain(|(p, newest, _)| {
        let old = now.duration_since(*newest).is_ok_and(|age| age > KEEP_FOR);
        if old && Some(p.as_path()) != keep {
            let _ = std::fs::remove_dir_all(p);
            return false;
        }
        true
    });
    dirs.sort_by_key(|(_, t, _)| *t);
    let mut total: u64 = dirs.iter().map(|(_, _, s)| s).sum();
    for (p, _, size) in dirs {
        if total <= MAX_TOTAL_BYTES {
            break;
        }
        if Some(p.as_path()) != keep {
            let _ = std::fs::remove_dir_all(&p);
            total = total.saturating_sub(size);
        }
    }
}

// ------------------------------------------------------------------ PNG

/// PNG RGBA (compresión rápida: una captura retina no debe tardar).
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Decodifica un PNG a RGBA de 8 bits.
pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("PNG demasiado grande")?];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let px = info.width as usize * info.height as usize;
    if px > MAX_PIXELS * 2 {
        return Err("PNG demasiado grande".into());
    }
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("PNG con paleta sin expandir".into()),
    };
    Ok((info.width, info.height, rgba))
}

/// Achica (promediando cada bloque) hasta que el lado más largo quepa en `side`.
pub fn thumbnail(w: usize, h: usize, rgba: &[u8], side: usize) -> Thumb {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return Thumb { w: 1, h: 1, rgba: vec![0; 4] };
    }
    let scale = (w.max(h) as f64 / side as f64).max(1.0);
    let (tw, th) = (((w as f64 / scale).round() as usize).max(1), ((h as f64 / scale).round() as usize).max(1));
    if (tw, th) == (w, h) {
        return Thumb { w, h, rgba: rgba[..w * h * 4].to_vec() };
    }
    let mut out = Vec::with_capacity(tw * th * 4);
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut acc = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = (y * w + x) * 4;
                    for (a, v) in acc.iter_mut().zip(&rgba[p..p + 4]) {
                        *a += *v as u64;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u64;
            out.extend(acc.iter().map(|a| (a / n) as u8));
        }
    }
    Thumb { w: tw, h: th, rgba: out }
}

/// Lee el PNG guardado en `path`, lo decodifica y reconstruye su miniatura (`THUMB_SIDE`).
pub fn load_thumb(path: &Path) -> Option<Thumb> {
    let bytes = std::fs::read(path).ok()?;
    let (w, h, rgba) = decode_png(&bytes).ok()?;
    Some(thumbnail(w as usize, h as usize, &rgba, THUMB_SIDE))
}

/// Guarda una imagen RGBA (del portapapeles) en la carpeta y arma su miniatura.
pub fn save_rgba(dir: &Path, w: usize, h: usize, rgba: &[u8]) -> Option<Loaded> {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let thumb = thumbnail(w, h, rgba, THUMB_SIDE);
    let path = (w * h <= MAX_PIXELS)
        .then(|| {
            let bytes = encode_png(w as u32, h as u32, &rgba[..w * h * 4]).ok()?;
            private_dir(dir).ok()?;
            let p = next_file(dir);
            write_private(&p, &bytes).ok()?;
            Some(p)
        })
        .flatten();
    Some(Loaded::new((w as u32, h as u32), path, thumb))
}

/// ¿Parece una imagen por la extensión? (lo que se suelta sobre el panel).
pub fn is_image_path(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "tif" | "tiff" | "bmp")
}

/// Copia un archivo de imagen soltado. Los PNG se copian tal cual; en macOS los demás formatos se
/// convierten con `sips` (viene con el sistema). En Linux y Windows solo PNG.
pub fn save_file(dir: &Path, src: &Path) -> Option<Loaded> {
    let meta = std::fs::metadata(src).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    private_dir(dir).ok()?;
    let dest = next_file(dir);
    let bytes = std::fs::read(src).ok()?;
    let png_bytes = if bytes.starts_with(b"\x89PNG") {
        write_private(&dest, &bytes).ok()?;
        bytes
    } else if cfg!(target_os = "macos") {
        let ok = std::process::Command::new("sips")
            .args(["-s", "format", "png"])
            .arg(src)
            .arg("--out")
            .arg(&dest)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            let _ = std::fs::remove_file(&dest);
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::read(&dest).ok()?
    } else {
        return None;
    };
    let Ok((w, h, rgba)) = decode_png(&png_bytes) else {
        let _ = std::fs::remove_file(&dest);
        return None;
    };
    let thumb = thumbnail(w as usize, h as usize, &rgba, THUMB_SIDE);
    Some(Loaded::new((w, h), Some(dest), thumb))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Found = (Range<usize>, Option<u32>, Option<(u32, u32)>);

    fn m(row: &str) -> Vec<Found> {
        find_markers(row).into_iter().map(|m| (m.cols, m.number, m.dims)).collect()
    }

    #[test]
    fn detects_marker_forms() {
        assert_eq!(m("> [Image #1] mira esto"), vec![(2..12, Some(1), None)]);
        assert_eq!(m("[image 2]"), vec![(0..9, Some(2), None)]);
        assert_eq!(m("[IMG-3] - [IMG-4]"), vec![(0..7, Some(3), None), (10..17, Some(4), None)]);
        assert_eq!(m("[Pasted image 12]"), vec![(0..17, Some(12), None)]);
        assert_eq!(m("[Image 5]"), vec![(0..9, Some(5), None)]);
        assert_eq!(m("[img#6]"), vec![(0..7, Some(6), None)]);
        assert_eq!(m("[image 640x480 PNG]"), vec![(0..19, None, Some((640, 480)))]);
        assert_eq!(m("[Image #2 1024×768]"), vec![(0..19, Some(2), Some((1024, 768)))]);
    }

    #[test]
    fn ignores_things_that_are_not_markers() {
        assert!(m("[images are cool]").is_empty());
        assert!(m("[Image]").is_empty());
        assert!(m("[Pasted text #1 +20 lines]").is_empty());
        assert!(m("[imagination 3]").is_empty());
        assert!(m("[Image #1").is_empty());
        assert!(m("array[image[1]]").is_empty());
        assert!(m("sin corchetes Image #1").is_empty());
    }

    #[test]
    fn columns_count_cells_not_bytes() {
        // Un carácter por celda: la ñ y el emoji ocupan su índice, no sus bytes.
        assert_eq!(m("ñandú [Image #1]"), vec![(6..16, Some(1), None)]);
    }

    fn ready(p: &mut Pasted, idx: usize, size: (u32, u32)) {
        p.finish(idx, Some(Loaded::new(size, None, Thumb { w: 1, h: 1, rgba: vec![0; 4] })));
    }

    fn marker(n: u32) -> Marker {
        Marker { cols: 0..10, number: Some(n), dims: None }
    }

    #[test]
    fn binds_new_numbers_in_order() {
        let now = Instant::now();
        let mut p = Pasted::default();
        assert!(p.is_empty());
        let a = p.begin(0, now);
        let b = p.begin(0, now);
        ready(&mut p, a, (10, 10));
        ready(&mut p, b, (20, 20));
        p.bind(&[marker(2), marker(1)], now);
        assert_eq!(p.shot_for(&marker(1)), Some(a));
        assert_eq!(p.shot_for(&marker(2)), Some(b));
        assert_eq!(p.pending(), 0);
        // Un tercero sigue la cuenta de la conversación.
        let c = p.begin(2, now);
        p.bind(&[marker(1), marker(2), marker(3)], now);
        assert_eq!(p.shot_for(&marker(3)), Some(c));
    }

    #[test]
    fn resumed_session_does_not_bind_old_markers() {
        // Al retomar, el historial ya muestra [Image #4]: la imagen nueva será la #5.
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(4, now);
        p.bind(&[marker(4)], now);
        assert_eq!(p.shot_for(&marker(4)), None);
        p.bind(&[marker(4), marker(5)], now);
        assert_eq!(p.shot_for(&marker(5)), Some(a));
    }

    #[test]
    fn failed_or_stale_pastes_do_not_bind() {
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(0, now);
        p.finish(a, None);
        assert!(p.is_empty());
        p.bind(&[marker(1)], now);
        assert_eq!(p.shot_for(&marker(1)), None);
        let b = p.begin(0, now);
        p.bind(&[marker(1)], now + PENDING_FOR + Duration::from_secs(1));
        assert_eq!(p.shot_for(&marker(1)), None);
        assert_ne!(a, b);
    }

    #[test]
    fn reset_starts_numbering_again() {
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(0, now);
        ready(&mut p, a, (10, 10));
        p.bind(&[marker(1)], now);
        let g = p.generation;
        p.reset(Some("nueva".into()));
        assert!(p.is_empty());
        assert_eq!(p.generation, g + 1);
        assert_eq!(p.shot_for(&marker(1)), None);
        let b = p.begin(0, now);
        p.bind(&[marker(1)], now);
        assert_eq!(p.shot_for(&marker(1)), Some(b));
    }

    #[test]
    fn dims_markers_match_by_size() {
        let now = Instant::now();
        let mut p = Pasted::default();
        let a = p.begin(0, now);
        ready(&mut p, a, (640, 480));
        let mk = Marker { cols: 0..19, number: None, dims: Some((640, 480)) };
        p.bind(std::slice::from_ref(&mk), now);
        assert_eq!(p.pending(), 0);
        assert_eq!(p.shot_for(&mk), Some(a));
        assert_eq!(p.shot_for(&Marker { dims: Some((1, 1)), ..mk }), None);
    }

    #[test]
    fn row_cache_returns_same_markers() {
        let mut p = Pasted::default();
        assert_eq!(p.markers("[Image #1]").len(), 1);
        assert_eq!(p.markers("[Image #1]").len(), 1);
        assert!(p.markers("nada").is_empty());
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nictalope-pasted-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn saves_private_png_and_thumbnail() {
        let base = tmp("save");
        let dir = session_dir(&base, "abc-123/../x");
        assert!(dir.ends_with("abc-123x"));
        let rgba: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 256) as u8, 10, 20, 255]).collect();
        let l = save_rgba(&dir, 40, 20, &rgba).unwrap();
        assert_eq!(l.size, (40, 20));
        let path = l.path.unwrap();
        let (w, h, back) = decode_png(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!((w, h), (40, 20));
        assert_eq!(back, rgba);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // Un archivo soltado (PNG) también se copia.
        let copy = save_file(&dir, &path).unwrap();
        assert_ne!(copy.path.as_ref(), Some(&path));
        assert_eq!(copy.size, (40, 20));
        assert!(save_file(&dir, &dir.join("no-existe.png")).is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn thumbnail_fits_and_averages() {
        let rgba: Vec<u8> = (0..4 * 2).flat_map(|i| if i % 2 == 0 { [0, 0, 0, 255] } else { [200, 200, 200, 255] }).collect();
        let t = thumbnail(4, 2, &rgba, 2);
        assert_eq!((t.w, t.h), (2, 1));
        assert_eq!(&t.rgba[..4], &[100, 100, 100, 255]);
        let same = thumbnail(4, 2, &rgba, 10);
        assert_eq!((same.w, same.h), (4, 2));
    }

    #[test]
    fn keeps_at_most_max_per_session() {
        let dir = tmp("cap");
        private_dir(&dir).unwrap();
        for i in 0..MAX_PER_SESSION + 5 {
            write_private(&dir.join(format!("{i:04}.png")), b"x").unwrap();
        }
        let _ = next_file(&dir);
        assert_eq!(list_files(&dir).len(), MAX_PER_SESSION - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_drops_old_sessions_but_keeps_current() {
        let base = tmp("cleanup");
        let (old, cur) = (base.join("vieja"), base.join("actual"));
        for d in [&old, &cur] {
            private_dir(d).unwrap();
            write_private(&d.join("1.png"), b"x").unwrap();
        }
        // Dentro de un mes, las dos son viejas: se borra la que no está en uso.
        let later = SystemTime::now() + KEEP_FOR + Duration::from_secs(3600);
        cleanup(&base, later, Some(&cur));
        assert!(!old.exists());
        assert!(cur.exists());
        // Hoy no se borra nada.
        cleanup(&base, SystemTime::now(), None);
        assert!(cur.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn backed_loaded(dir: &Path, tag: usize) -> Loaded {
        private_dir(dir).unwrap();
        let path = dir.join(format!("shot-{tag}.png"));
        let px = [tag as u8, 40, 90, 255];
        let bytes = encode_png(1, 1, &px).unwrap();
        write_private(&path, &bytes).unwrap();
        Loaded::new((1, 1), Some(path), Thumb { w: 1, h: 1, rgba: px.to_vec() })
    }

    fn thumb_present(p: &Pasted, idx: usize) -> bool {
        matches!(p.shots.get(idx), Some(Shot::Ready(l)) if l.thumb.is_some())
    }

    #[test]
    fn evicts_idle_shots_while_preserving_pending_and_unbacked() {
        let dir = tmp("evict-idle");
        let t0 = Instant::now();
        let mut p = Pasted::default();

        let a = p.begin(0, t0);
        let unbacked = p.begin(0, t0);
        p.finish_at(a, Some(backed_loaded(&dir, 1)), t0);
        p.finish_at(unbacked, Some(Loaded::new((8000, 8000), None, Thumb { w: 2, h: 2, rgba: vec![7; 16] })), t0);
        p.bind(&[marker(1), marker(2)], t0);

        // Mientras el prompt sigue sin enviar, ni siquiera pasado IDLE_EVICT se expulsan.
        assert!(p.evict(t0 + IDLE_EVICT).is_empty());
        p.submit();

        // Una tercera sigue pendiente (sin marcador todavía): no debe expulsarse por inactividad.
        let pending_idx = p.begin(2, t0 + IDLE_EVICT - Duration::from_secs(5));
        p.finish_at(pending_idx, Some(backed_loaded(&dir, 3)), t0);

        // Antes de IDLE_EVICT sigue en memoria.
        assert!(p.evict(t0 + IDLE_EVICT - Duration::from_secs(1)).is_empty());
        assert!(thumb_present(&p, a));

        // Cumplido IDLE_EVICT: `a` suelta su RGBA, `pending_idx` se conserva y `unbacked` nunca pierde su Thumb.
        let evicted = p.evict(t0 + IDLE_EVICT);
        assert_eq!(evicted, vec![a, unbacked]);
        assert!(!thumb_present(&p, a));
        assert!(thumb_present(&p, pending_idx));
        assert!(thumb_present(&p, unbacked));
        assert_eq!(p.cached_len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evicts_lru_beyond_per_pane_limit() {
        let dir = tmp("evict-pane");
        let t0 = Instant::now();
        let mut p = Pasted::default();
        let count = MAX_CACHED_PER_PANE + 3;
        let mut markers = Vec::new();
        for i in 0..count {
            let at = t0 + Duration::from_millis(i as u64);
            let idx = p.begin(0, at);
            p.finish_at(idx, Some(backed_loaded(&dir, i)), at);
            markers.push(marker(i as u32 + 1));
        }
        p.bind(&markers, t0);

        // Se vuelven a ver 0 y 1: las tres menos recientes pasan a ser 2, 3 y 4.
        let recent = t0 + Duration::from_secs(1);
        p.touch(0, recent);
        p.touch(1, recent);

        let evicted = p.evict(recent);
        assert_eq!(evicted, vec![2, 3, 4]);
        assert_eq!(p.cached_len(), MAX_CACHED_PER_PANE);
        for i in 0..count {
            assert_eq!(thumb_present(&p, i), ![2, 3, 4].contains(&i), "shot {i}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evicts_lru_globally_across_multiple_panes() {
        let dir = tmp("evict-global");
        let t0 = Instant::now();
        let mut panes = [Pasted::default(), Pasted::default(), Pasted::default(), Pasted::default()];

        // 4 paneles × 8 = 32 imágenes (ningún panel supera MAX_CACHED_PER_PANE, pero el total supera MAX_CACHED_GLOBAL = 24).
        let mut step = 0u64;
        for (pi_idx, pane) in panes.iter_mut().enumerate() {
            let mut mks = Vec::new();
            for j in 0..MAX_CACHED_PER_PANE {
                let at = t0 + Duration::from_millis(step);
                step += 1;
                let idx = pane.begin(0, at);
                pane.finish_at(idx, Some(backed_loaded(&dir, pi_idx * 100 + j)), at);
                mks.push(marker(j as u32 + 1));
            }
            pane.bind(&mks, t0);
        }

        // Las dos primeras del panel 0 se ven recién: sobreviven y caen las 6 siguientes del panel 0 y 2 del panel 1.
        let recent = t0 + Duration::from_secs(2);
        panes[0].touch(0, recent);
        panes[0].touch(1, recent);

        let evicted = evict_all(panes.iter_mut().enumerate(), recent);
        let total: usize = panes.iter().map(Pasted::cached_len).sum();
        assert_eq!(total, MAX_CACHED_GLOBAL);
        assert_eq!(evicted, vec![(0, 2), (0, 3), (0, 4), (0, 5), (0, 6), (0, 7), (1, 0), (1, 1)]);
        assert!(thumb_present(&panes[0], 0) && thumb_present(&panes[0], 1));
        assert!(!thumb_present(&panes[0], 2) && !thumb_present(&panes[1], 0));
        assert!(thumb_present(&panes[1], 2) && thumb_present(&panes[3], 7));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reloads_evicted_thumbnail_from_disk_and_marks_missing_png_once() {
        let dir = tmp("reload");
        let t0 = Instant::now();
        let rgba: Vec<u8> = (0..32 * 16).flat_map(|i| [(i % 251) as u8, ((i * 3) % 251) as u8, 90, 255]).collect();
        let loaded = save_rgba(&dir, 32, 16, &rgba).unwrap();
        let png_path = loaded.path.clone().unwrap();
        let png_bytes = std::fs::read(&png_path).unwrap();
        let expected = loaded.thumb.clone().unwrap();
        assert_eq!(loaded.thumb_size, (32, 16));

        let mut p = Pasted::default();
        let idx = p.begin(0, t0);
        p.finish_at(idx, Some(loaded), t0);
        p.bind(&[marker(1)], t0);
        p.submit();

        // Se expulsa por inactividad: desaparece el RGBA pero quedan `thumb_size` y `path`.
        let t1 = t0 + IDLE_EVICT;
        assert_eq!(p.evict(t1), vec![idx]);
        assert!(!thumb_present(&p, idx));
        let Shot::Ready(l) = &p.shots[idx] else { panic!("expected ready") };
        assert_eq!(l.thumb_size, (32, 16));
        assert!(l.path.is_some());

        // Al volver a verse en pantalla se recarga del PNG real con idénticas dimensiones y píxeles.
        let reloaded = p.ensure_thumb(idx, t1).unwrap();
        assert_eq!((reloaded.w, reloaded.h), (expected.w, expected.h));
        assert_eq!(reloaded.rgba, expected.rgba);
        assert_eq!(p.cached_len(), 1);

        // Si se vuelve a expulsar y el PNG fue borrado, devuelve None y limpia `path` (no reintenta en bucle).
        let t2 = t1 + IDLE_EVICT;
        assert_eq!(p.evict(t2), vec![idx]);
        std::fs::remove_file(&png_path).unwrap();
        assert!(p.ensure_thumb(idx, t2).is_none());
        assert_eq!(p.cached_len(), 0);
        let Shot::Ready(l) = &p.shots[idx] else { panic!("expected ready") };
        assert!(l.path.is_none());

        // Aunque reaparezca un archivo en esa ruta, no vuelve a tocar el disco en cuadros posteriores.
        write_private(&png_path, &png_bytes).unwrap();
        assert!(p.ensure_thumb(idx, t2 + Duration::from_millis(16)).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsubmitted_lifecycle_tracks_pastes_deletions_and_submits() {
        let now = Instant::now();
        let mut p = Pasted::default();
        assert!(!p.has_unsubmitted());

        // Se pegan dos imágenes: ambas aparecen en la tira antes de que el agente pinte marcadores.
        let a = p.begin(0, now);
        let b = p.begin(0, now);
        assert!(p.has_unsubmitted());
        let strip: Vec<(usize, u32)> = p.unsubmitted().iter().map(|u| (u.idx, u.number())).collect();
        assert_eq!(strip, vec![(a, 1), (b, 2)]);

        // Antes de que aparezca el marcador por primera vez, bind sin marcadores las conserva.
        p.bind_at(&[], true, now);
        assert_eq!(p.unsubmitted().len(), 2);

        ready(&mut p, a, (10, 10));
        ready(&mut p, b, (20, 20));
        // Aparecen [Image #1] y [Image #2] en la línea del prompt: quedan atadas pero siguen sin enviar.
        p.bind_at(&[marker(1), marker(2)], true, now);
        assert_eq!(p.pending(), 0);
        let strip: Vec<(usize, u32)> = p.unsubmitted().iter().map(|u| (u.idx, u.number())).collect();
        assert_eq!(strip, vec![(a, 1), (b, 2)]);

        // Si el usuario hace scroll hacia arriba (`at_bottom = false`), aunque no se vean los marcadores no se quitan.
        p.bind_at(&[], false, now);
        assert_eq!(p.unsubmitted().len(), 2);

        // En el fondo del scroll (`at_bottom = true`), si borra [Image #2] con Backspace desaparece solo esa de la tira.
        p.bind_at(&[marker(1)], true, now);
        let strip: Vec<(usize, u32)> = p.unsubmitted().iter().map(|u| (u.idx, u.number())).collect();
        assert_eq!(strip, vec![(a, 1)]);

        // Enviar el prompt limpia la tira aunque [Image #1] siga visible en el historial.
        p.submit();
        assert!(!p.has_unsubmitted());
        assert!(p.unsubmitted().is_empty());
        p.bind_at(&[marker(1)], true, now);
        assert!(p.unsubmitted().is_empty());

        // Una imagen nueva tras enviar muestra únicamente la nueva en la tira.
        let c = p.begin(2, now);
        ready(&mut p, c, (30, 30));
        p.bind_at(&[marker(1), marker(3)], true, now);
        let strip: Vec<(usize, u32)> = p.unsubmitted().iter().map(|u| (u.idx, u.number())).collect();
        assert_eq!(strip, vec![(c, 3)]);

        // Si un pegado falla o vence PENDING_FOR sin marcador, también sale de la tira.
        p.submit();
        let failed = p.begin(3, now);
        p.finish(failed, None);
        assert!(!p.has_unsubmitted());

        let stale = p.begin(3, now);
        ready(&mut p, stale, (40, 40));
        assert!(p.has_unsubmitted());
        p.bind_at(&[], true, now + PENDING_FOR + Duration::from_secs(1));
        assert!(!p.has_unsubmitted());
    }

    #[test]
    fn group_inline_markers_deduplicates_echoed_attachment_row_and_strip() {
        let m2_prompt = Marker { cols: 2..12, number: Some(2), dims: None };
        let m2_attach = Marker { cols: 5..15, number: Some(2), dims: None };
        let m3_prompt = Marker { cols: 2..12, number: Some(3), dims: None };

        // `❯ [Image #2] texto` en fila 10 y `⎿  [Image #2]` en fila 11 producen un solo grupo flotante.
        let groups = group_inline_markers(vec![(10, m2_prompt.clone(), 0), (11, m2_attach, 0), (18, m3_prompt, 1)], &[1]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].idx, 0);
        assert!(groups[0].floating);
        assert_eq!(groups[0].primary, (10, 2..12));
        assert_eq!(groups[0].spans.len(), 2);

        // La imagen 1 sigue en la tira inferior (`strip_indices = &[1]`): no dibuja miniatura flotante encima.
        assert_eq!(groups[1].idx, 1);
        assert!(!groups[1].floating);
    }
}
