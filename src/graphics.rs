//! Imágenes en la terminal: el protocolo gráfico de kitty (APC `ESC _ G … ESC \`) y sixel
//! (DCS `ESC P … q … ESC \`).
//!
//! alacritty_terminal 0.26 descarta los APC y los DCS que no conoce, así que las secuencias se
//! reconocen antes, en el lector del PTY ([`Filter`], enganchado al `shell_marks::Tracker` de
//! `record::RecPty`). Como las marcas del shell, cada imagen se **reemplaza** por algo que
//! alacritty sí guarda en la grilla: por cada fila de celdas que ocupa, un link OSC 8 con la URI
//! privada `nictalope-img:<colocación>/<fila>` sobre tantos espacios como columnas. Así la imagen
//! vive en las propias celdas: baja con el scroll, se va con el historial y desaparece con el
//! `clear` o cuando un programa escribe encima. La interfaz ([`visible`]) recorre las celdas de la
//! vista y tapa las que tienen el link con el trozo de la textura que les toca.
//!
//! - El lector va por delante de alacritty: no sabe en qué columna ni en qué fila está el cursor.
//!   Cada fila se escribe sin auto-wrap (`CSI ?7l`, para que una imagen más ancha que lo que queda
//!   de línea no la parta) y se vuelve al principio con `CSI n D`; no se usa la ranura de
//!   `ESC 7`/`ESC 8`, que es del programa. El estado real del auto-wrap se sigue en el flujo
//!   (`CSI ?7h/l`, `ESC c`) y se deja como estaba. Con el auto-wrap prendido, antes de la primera
//!   fila se escribe un espacio y se vuelve: si la línea anterior llenó todas las columnas (salto
//!   pendiente), así se baja de línea como en kitty en vez de pisar la última columna. Lo que queda
//!   impreciso, en los bordes: si la imagen llega al borde derecho (o se recorta ahí, o empieza en
//!   la última columna), volver `n` columnas cae antes de donde empezó; con `C=1` y una imagen que
//!   no cabe abajo, la vuelta (`CSI n A`) sube de más y la última línea muestra la última fila.
//!   Las celdas toman el color de fondo y el link que tenía el programa en ese momento (el link se
//!   cierra después de cada fila).
//! - El cursor se mueve como en kitty: con `C=0` (por defecto) queda a la derecha de la imagen, en
//!   su última fila (bajando con scroll si hace falta, `ESC D`); con `C=1` vuelve a donde estaba
//!   (sin scroll, con las filas recortadas al alto de la pantalla). Tras un sixel queda en la línea
//!   de abajo, en la misma columna.
//! - Topes contra programas hostiles (un `cat` de un archivo, una sesión ssh): lo que se inyecta
//!   sale de un crédito de a lo sumo [`INJECT_BUDGET`] bytes que se recarga con la entrada (4 bytes
//!   por byte) y con el tiempo (512 KiB/s); sin crédito, `ENOSPC` y la imagen no se pone. Así unos
//!   pocos bytes que piden 1000×1000 celdas, repetidos, no se multiplican (el PTY entrega de a
//!   pedazos chicos: un tope por lectura no alcanza),
//!   hay a lo sumo [`MAX_PLACEMENTS`] colocaciones vivas y [`MAX_IMAGES`] imágenes (se desalojan
//!   las más viejas; cada imagen cuenta al menos 4 KiB contra el tope de memoria), y las respuestas
//!   pendientes no pasan de [`MAX_REPLIES`].
//! - El hilo del PTY solo mide (el tamaño sale de `s`/`v`, de la cabecera del PNG o de recorrer el
//!   sixel sin pintar) y ancla; decodificar (base64, zlib, PNG, sixel) va en un hilo aparte que
//!   llena la imagen cuando termina (de un archivo, en el hilo del PTY solo se abre, se valida y se
//!   lee la cabecera). La cola de ese hilo tiene tope (más allá, `EBUSY`), salta las imágenes que
//!   ya se desalojaron y se corta al cerrar el panel. Por eso el `OK` se responde al medir: si
//!   después la decodificación falla, la imagen no aparece (kitty respondería el error). Solo una
//!   consulta `a=q` chica (hasta 256×256) se decodifica ahí mismo.
//! - El tamaño de la celda en píxeles y el de la pantalla los comparte la vista ([`Geometry`]); con
//!   ellos se pasa de los píxeles de la imagen a celdas. La imagen se dibuja en «celdas
//!   fraccionarias», así que si luego cambia la fuente sigue cubriendo las mismas celdas.
//! - Las imágenes decodificadas (RGBA) viven en un [`Store`] por panel con un tope de memoria
//!   (`[images] max_mib`): al pasarse se desalojan las más viejas. Las colocaciones cuyas celdas ya
//!   no están en la grilla se recogen con un barrido cada tanto ([`sweep`]).
//! - Archivos (`t=f`/`t=t`): por defecto solo los de la carpeta temporal cuyo nombre contiene
//!   `tty-graphics-protocol` (lo que usa `kitten icat`); cualquier otro solo con
//!   `[images] allow_files = true`. Sin eso, un contenido ajeno podría averiguar si existe un
//!   archivo y cuánto mide, o pintarlo. Se abren sin seguir enlaces y sin bloquear, se valida el
//!   descriptor abierto (solo archivos regulares, con tope) y cualquier falla da el mismo error.
//!
//! Del protocolo de kitty: `a=t/T/p/q/d`, formatos `f=24/32/100` (PNG), `t=d` (en partes con
//! `m=1`), `t=f`/`t=t`, `o=z`, recorte `x,y,w,h`, `c,r` y `C`. Se rechazan con error `t=s` (memoria
//! compartida), los placeholders Unicode (`U=1`) y las animaciones. Respuestas
//! `ESC _ G i=…;OK ESC \` salvo `q=1`/`q=2`.
//!
//! Decisión: sin dependencias nuevas. El PNG lo decodifica el crate `png` y el `o=z` `flate2`
//! (los dos ya venían en el árbol con eframe); el base64 y el sixel (`sixel.rs`) son propios y
//! chicos. `ghostty-vt` traería un emulador entero (y Zig) para usar solo esto.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::{Term, TermMode};
use serde::Deserialize;

/// Comienzo de la URI de los links con que se anclan las imágenes.
pub const URI_PREFIX: &str = "nictalope-img:";

/// Lado máximo de una imagen (como kitty), en píxeles.
pub const MAX_DIM: u32 = 10_000;

/// Filas o columnas que puede ocupar una imagen como mucho.
const MAX_CELLS: u32 = 1000;

/// Crédito máximo de bytes para inyectar en la grilla (ver [`Filter::refill`]).
pub const INJECT_BUDGET: usize = 2 << 20;

/// El crédito crece con cada byte de entrada (una imagen transmitida trae sus propios datos)…
const INJECT_PER_BYTE: usize = 4;

/// …y con el tiempo (volver a colocar una imagen ya transmitida es una orden corta).
const INJECT_PER_SEC: usize = 512 << 10;

/// Colocaciones vivas como mucho (las más viejas se desalojan).
pub const MAX_PLACEMENTS: usize = 4096;

/// Imágenes guardadas como mucho (las más viejas se desalojan).
pub const MAX_IMAGES: usize = 4096;

/// Lo mínimo que cuenta una imagen contra el tope de memoria.
const MIN_IMAGE_COST: usize = 4096;

/// Respuestas pendientes como mucho (si el programa no lee su entrada, las demás se descartan).
pub const MAX_REPLIES: usize = 64 << 10;

/// Una consulta `a=q` con menos datos que esto y una imagen de a lo sumo [`SYNC_QUERY_PIXELS`]
/// se decodifica entera ahí mismo (en el hilo del PTY); si no, alcanza con medirla.
const SYNC_QUERY: usize = 64 << 10;
const SYNC_QUERY_PIXELS: usize = 256 * 256;

/// La clave con que alacritty 0.26 registra el PTY en su `Poller` (`PTY_READ_WRITE_TOKEN`, que es
/// privado) y que su bucle mira para leer: [`Wake`] se registra con la misma. Si una versión nueva
/// la cambia, la prueba `wake_uses_the_key_of_alacrittys_pty` falla. (En Windows no hay `Wake`.)
#[cfg(unix)]
const PTY_TOKEN: usize = 0;

/// El único error para cualquier falla con un archivo (no revela si existe ni por qué falló).
const FILE_ERROR: &str = "EBADF:file not allowed or unreadable";

/// Lo que tiene que tener en el nombre un archivo temporal del protocolo (como en kitty).
const TEMP_MARK: &str = "tty-graphics-protocol";

/// Una colocación recién creada no se recoge aunque todavía no esté en la grilla (alacritty la
/// procesa justo después del lector).
const GRACE: Duration = Duration::from_secs(3);

/// Cada cuánto se barre la grilla buscando colocaciones que ya no están.
const SWEEP_EVERY: Duration = Duration::from_secs(2);

const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// `[images]` en config.toml.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct ImagesConfig {
    /// Mostrar imágenes (protocolo gráfico de kitty y sixel).
    pub enabled: bool,
    /// Memoria máxima por panel para las imágenes decodificadas, en MiB.
    pub max_mib: u32,
    /// Dejar que los programas manden imágenes como rutas a cualquier archivo (`t=f`/`t=t`), no
    /// solo a los temporales del protocolo. Prendido, un programa o un contenido ajeno (un archivo
    /// que muestres con `cat`, una sesión ssh) puede averiguar si un archivo existe y cuánto mide
    /// (por la respuesta y por cómo se dibuja), o mostrar su contenido como imagen.
    pub allow_files: bool,
}

impl Default for ImagesConfig {
    fn default() -> Self {
        Self { enabled: true, max_mib: 64, allow_files: false }
    }
}

impl ImagesConfig {
    pub fn max_bytes(&self) -> usize {
        (self.max_mib.clamp(1, 4096) as usize) << 20
    }
}

/// ¿Es uno de los links con que se anclan las imágenes? (no se pinta ni se abre como link).
pub fn is_ours(uri: &str) -> bool {
    uri.starts_with(URI_PREFIX)
}

/// `(colocación, fila)` de una URI propia.
pub fn parse_uri(uri: &str) -> Option<(u32, u32)> {
    let (k, r) = uri.strip_prefix(URI_PREFIX)?.split_once('/')?;
    Some((k.parse().ok()?, r.parse().ok()?))
}

/// Respuesta al DA1 (`CSI c`): alacritty dice VT102 (`?6c`); con imágenes se agrega el atributo 4
/// (sixel), para que los programas que lo miran lo detecten.
pub fn device_attributes(reply: String, images: bool) -> String {
    if images && reply == "\x1b[?6c" { "\x1b[?62;4;22c".into() } else { reply }
}

/// Tamaño de la celda en píxeles de pantalla y columnas/filas del panel, compartido entre la vista
/// (que lo actualiza) y el lector del PTY (que lo usa para pasar de píxeles a celdas).
#[derive(Default)]
struct GeoInner {
    cell_w: AtomicU32,
    cell_h: AtomicU32,
    cols: AtomicU32,
    rows: AtomicU32,
}

#[derive(Clone, Default)]
pub struct Geometry(Arc<GeoInner>);

impl Geometry {
    pub fn set(&self, cell_px: (f32, f32), cols: usize, rows: usize) {
        self.0.cell_w.store(cell_px.0.to_bits(), Ordering::Relaxed);
        self.0.cell_h.store(cell_px.1.to_bits(), Ordering::Relaxed);
        self.0.cols.store(cols as u32, Ordering::Relaxed);
        self.0.rows.store(rows as u32, Ordering::Relaxed);
    }

    /// Celda en píxeles (8×16 hasta que la vista la mida).
    pub fn cell(&self) -> (f32, f32) {
        let get = |a: &AtomicU32, d: f32| Some(f32::from_bits(a.load(Ordering::Relaxed))).filter(|v| *v >= 1.0).unwrap_or(d);
        (get(&self.0.cell_w, 8.0), get(&self.0.cell_h, 16.0))
    }

    /// Columnas del panel (0 = todavía no se sabe).
    pub fn cols(&self) -> u32 {
        self.0.cols.load(Ordering::Relaxed)
    }

    /// Filas del panel (0 = todavía no se sabe).
    pub fn rows(&self) -> u32 {
        self.0.rows.load(Ordering::Relaxed)
    }
}

/// Una imagen: su tamaño se sabe al anclarla; los píxeles llegan cuando termina de decodificarse.
pub struct Image {
    /// Id que le dio el programa (`i=`); 0 = anónima (sixel, o kitty sin id).
    pub client: u32,
    /// Número de kitty (`I=`); 0 = sin número.
    number: u32,
    pub w: u32,
    pub h: u32,
    /// RGBA (`w * h * 4` bytes); `None` mientras se decodifica.
    pub rgba: Option<Arc<Vec<u8>>>,
    /// Colocaciones que la usan (para soltarla sin recorrerlas todas).
    uses: u32,
}

/// Lo que cuenta una imagen contra el tope de memoria: su RGBA, y nunca menos de
/// [`MIN_IMAGE_COST`] (miles de imágenes de 1×1 tampoco son gratis).
fn image_cost(w: u32, h: u32) -> usize {
    (w as usize * h as usize * 4).max(MIN_IMAGE_COST)
}

/// Una imagen puesta en la grilla.
#[derive(Clone, Debug)]
pub struct Placement {
    /// Clave de la imagen en el [`Store`].
    pub image: u64,
    /// Tamaño dibujado, en celdas (fraccionarias).
    pub cols: f32,
    pub rows: f32,
    /// Parte de la imagen que se muestra (u0, v0, u1, v1).
    pub uv: [f32; 4],
    /// Columna donde empieza; la aprende la vista la primera vez que la ve (el lector no sabe
    /// dónde está el cursor).
    pub col0: Option<u16>,
    /// `(i, p)` de kitty si el programa le dio un id de colocación.
    client: Option<(u32, u32)>,
    born: Instant,
}

/// Imágenes y colocaciones de un panel (ver el comentario del módulo).
pub struct StoreInner {
    /// Por orden de llegada (las claves crecen): la primera es la más vieja.
    images: BTreeMap<u64, Image>,
    /// Id del programa (`i=`) -> clave.
    clients: HashMap<u32, u64>,
    /// Número de imagen de kitty (`I=`) -> clave: un espacio aparte del de los ids.
    numbers: HashMap<u32, u64>,
    /// Por orden de llegada (las claves crecen): la primera es la más vieja.
    placements: BTreeMap<u32, Placement>,
    by_client: HashMap<(u32, u32), u32>,
    /// Memoria contada para las imágenes ([`image_cost`]), aunque todavía no estén decodificadas.
    bytes: usize,
    max_bytes: usize,
    next_image: u64,
    next_place: u32,
    /// Sube con cada cambio (la vista suelta las texturas que ya no sirven).
    pub version: u64,
    last_sweep: Option<Instant>,
}

impl StoreInner {
    fn new(max_bytes: usize) -> Self {
        Self {
            images: BTreeMap::new(),
            clients: HashMap::new(),
            numbers: HashMap::new(),
            placements: BTreeMap::new(),
            by_client: HashMap::new(),
            bytes: 0,
            max_bytes,
            next_image: 1,
            next_place: 1,
            version: 0,
            last_sweep: None,
        }
    }

    pub fn image(&self, key: u64) -> Option<&Image> {
        self.images.get(&key)
    }

    #[cfg(test)]
    pub fn has_placements(&self) -> bool {
        !self.placements.is_empty()
    }

    /// Memoria contada para las imágenes.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Reserva lugar para una imagen de `w × h`; desaloja las más viejas si no hay lugar o si ya
    /// hay [`MAX_IMAGES`]. Reemplaza a la del mismo id y a la del mismo número.
    fn add(&mut self, client: u32, number: u32, w: u32, h: u32) -> Result<u64, String> {
        let cost = image_cost(w, h);
        if cost > self.max_bytes {
            return Err("EFBIG:image is larger than the memory limit".into());
        }
        if client != 0
            && let Some(old) = self.clients.get(&client).copied()
        {
            self.remove_image(old);
        }
        if number != 0
            && let Some(old) = self.numbers.get(&number).copied()
        {
            self.remove_image(old);
        }
        while self.bytes + cost > self.max_bytes || self.images.len() >= MAX_IMAGES {
            let Some(&oldest) = self.images.keys().next() else { break };
            self.remove_image(oldest);
        }
        let key = self.next_image;
        self.next_image += 1;
        self.bytes += cost;
        if client != 0 {
            self.clients.insert(client, key);
        }
        if number != 0 {
            self.numbers.insert(number, key);
        }
        self.images.insert(key, Image { client, number, w, h, rgba: None, uses: 0 });
        self.version += 1;
        Ok(key)
    }

    /// ¿Todavía hace falta decodificar `key`? (si se desalojó o ya tiene píxeles, no).
    fn wants(&self, key: u64) -> bool {
        self.images.get(&key).is_some_and(|i| i.rgba.is_none())
    }

    /// Los píxeles decodificados de `key` (o su error: entonces la imagen se suelta).
    fn fill(&mut self, key: u64, result: Result<crate::sixel::Rgba, String>) {
        let Some(img) = self.images.get_mut(&key) else { return };
        match result {
            Ok(mut px) if px.w == img.w && px.h == img.h && px.rgba.len() == img.w as usize * img.h as usize * 4 => {
                // Lo que se cuenta contra el tope es `w × h × 4`: que eso sea también lo que ocupa.
                px.rgba.shrink_to_fit();
                img.rgba = Some(Arc::new(px.rgba));
                self.version += 1;
            }
            _ => self.remove_image(key),
        }
    }

    /// Saca la imagen de los índices (sin tocar sus colocaciones): O(1).
    fn forget(&mut self, key: u64) -> Option<Image> {
        let img = self.images.remove(&key)?;
        self.bytes -= image_cost(img.w, img.h);
        if img.client != 0 && self.clients.get(&img.client) == Some(&key) {
            self.clients.remove(&img.client);
        }
        if img.number != 0 && self.numbers.get(&img.number) == Some(&key) {
            self.numbers.remove(&img.number);
        }
        self.version += 1;
        Some(img)
    }

    fn remove_image(&mut self, key: u64) {
        let Some(img) = self.forget(key) else { return };
        if img.uses > 0 {
            let gone: Vec<u32> = self.placements.iter().filter(|(_, p)| p.image == key).map(|(k, _)| *k).collect();
            for k in gone {
                self.remove_placement(k);
            }
        }
    }

    fn remove_placement(&mut self, key: u32) {
        let Some(p) = self.placements.remove(&key) else { return };
        if let Some(c) = p.client
            && self.by_client.get(&c) == Some(&key)
        {
            self.by_client.remove(&c);
        }
        if let Some(img) = self.images.get_mut(&p.image) {
            img.uses = img.uses.saturating_sub(1);
        }
        self.version += 1;
    }

    fn place(&mut self, mut p: Placement) -> u32 {
        if let Some(c) = p.client
            && let Some(old) = self.by_client.get(&c).copied()
        {
            // Colocar de nuevo la misma `(i, p)` la mueve: la vieja se borra.
            self.remove_placement(old);
        }
        while self.placements.len() >= MAX_PLACEMENTS {
            let Some(&oldest) = self.placements.keys().next() else { break };
            self.remove_placement(oldest);
        }
        let key = self.next_place;
        self.next_place = self.next_place.checked_add(1).unwrap_or(1);
        p.born = Instant::now();
        if let Some(c) = p.client {
            self.by_client.insert(c, key);
        }
        if let Some(img) = self.images.get_mut(&p.image) {
            img.uses += 1;
        }
        self.placements.insert(key, p);
        self.version += 1;
        key
    }

    /// Imágenes anónimas (sin id ni número) sin colocaciones no se pueden volver a usar: se sueltan.
    fn drop_orphans(&mut self) {
        let orphans: Vec<u64> =
            self.images.iter().filter(|(_, i)| i.client == 0 && i.number == 0 && i.uses == 0).map(|(k, _)| *k).collect();
        for k in orphans {
            self.forget(k);
        }
    }

    /// `a=d`: `a`/`A` todas, `i`/`I` por id (y `p`), `n`/`N` por número; en mayúscula también se
    /// suelta la imagen. Las que dependen de la posición del cursor no se soportan.
    fn delete(&mut self, cmd: &Cmd) {
        let free = cmd.d.is_ascii_uppercase();
        let image = match cmd.d.to_ascii_lowercase() {
            b'a' => {
                // Todo de una vez (no imagen por imagen).
                self.placements.clear();
                self.by_client.clear();
                if free {
                    self.images.clear();
                    self.clients.clear();
                    self.numbers.clear();
                    self.bytes = 0;
                } else {
                    self.images.values_mut().for_each(|i| i.uses = 0);
                    self.drop_orphans();
                }
                self.version += 1;
                return;
            }
            b'i' => self.clients.get(&cmd.i).copied(),
            b'n' => self.numbers.get(&cmd.number).copied(),
            _ => return,
        };
        let Some(image) = image else { return };
        let gone: Vec<u32> = self
            .placements
            .iter()
            .filter(|(_, p)| p.image == image && (cmd.p == 0 || p.client.is_some_and(|c| c.1 == cmd.p)))
            .map(|(k, _)| *k)
            .collect();
        for k in gone {
            self.remove_placement(k);
        }
        if free {
            self.remove_image(image);
        }
    }
}

/// Lo que comparten el lector del PTY, el hilo que decodifica y la interfaz.
#[derive(Clone)]
pub struct Store(Arc<Mutex<StoreInner>>);

impl Store {
    pub fn new(max_bytes: usize) -> Self {
        Self(Arc::new(Mutex::new(StoreInner::new(max_bytes))))
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, StoreInner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Avisa a la interfaz que hay píxeles nuevos para pintar.
pub type Repaint = crate::waker::Waker;

/// Las imágenes de un panel: el almacén, el tamaño de celda y la configuración.
#[derive(Clone)]
pub struct Images {
    pub store: Store,
    pub geo: Geometry,
    max_bytes: usize,
    allow_files: bool,
    repaint: Repaint,
    /// Decodificar en el mismo hilo (las pruebas).
    sync: bool,
}

impl Images {
    pub fn new(cfg: &ImagesConfig, repaint: Repaint) -> Self {
        let max_bytes = cfg.max_bytes();
        Self {
            store: Store::new(max_bytes),
            geo: Geometry::default(),
            max_bytes,
            allow_files: cfg.allow_files,
            repaint,
            sync: false,
        }
    }

    /// El filtro para el lector del PTY.
    pub fn filter(&self) -> Filter {
        let worker = Worker::new(self.store.clone(), self.repaint.clone(), self.sync, self.max_bytes);
        Filter::new(self.store.clone(), self.geo.clone(), self.max_bytes, self.allow_files, worker)
    }
}

/// Un trabajo de decodificación.
type Job = Box<dyn FnOnce() -> Result<crate::sixel::Rgba, String> + Send>;

/// El hilo que decodifica (se crea con el primer trabajo). La cola tiene tope en bytes de datos
/// esperando ([`Worker::room`]); el hilo salta los trabajos de imágenes que ya se desalojaron (o
/// que ya tienen píxeles) y deja de trabajar en cuanto se suelta el filtro (el panel se cerró).
struct Worker {
    tx: Option<mpsc::Sender<(u64, usize, Job)>>,
    store: Store,
    repaint: Repaint,
    sync: bool,
    /// Bytes de datos de los trabajos en la cola.
    queued: Arc<AtomicUsize>,
    max_queued: usize,
    alive: Arc<AtomicBool>,
}

impl Worker {
    fn new(store: Store, repaint: Repaint, sync: bool, max_queued: usize) -> Self {
        let alive = Arc::new(AtomicBool::new(true));
        Self { tx: None, store, repaint, sync, queued: Arc::default(), max_queued, alive }
    }

    /// ¿Cabe en la cola un trabajo con `size` bytes de datos?
    fn room(&self, size: usize) -> Result<(), String> {
        if self.queued.load(Ordering::Relaxed).saturating_add(size) > self.max_queued {
            return Err("EBUSY:too many images waiting to be decoded".into());
        }
        Ok(())
    }

    fn submit(&mut self, key: u64, size: usize, job: Job) {
        if self.sync {
            if self.store.lock().wants(key) {
                let r = job();
                self.store.lock().fill(key, r);
            }
            return;
        }
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel::<(u64, usize, Job)>();
            let (store, repaint) = (self.store.clone(), self.repaint.clone());
            let (queued, alive) = (self.queued.clone(), self.alive.clone());
            let spawned = std::thread::Builder::new().name("nictalope-img".into()).spawn(move || {
                for (key, size, job) in rx {
                    if !alive.load(Ordering::Relaxed) {
                        break;
                    }
                    if store.lock().wants(key) {
                        let r = job();
                        store.lock().fill(key, r);
                        repaint();
                    }
                    queued.fetch_sub(size, Ordering::Relaxed);
                }
            });
            if spawned.is_err() {
                self.store.lock().fill(key, Err("no thread".into()));
                return;
            }
            self.tx = Some(tx);
        }
        self.queued.fetch_add(size, Ordering::Relaxed);
        if let Some(tx) = &self.tx
            && let Err(mpsc::SendError((key, size, _))) = tx.send((key, size, job))
        {
            self.queued.fetch_sub(size, Ordering::Relaxed);
            self.store.lock().fill(key, Err("worker gone".into()));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Que el hilo no siga con lo que quedó en la cola.
        self.alive.store(false, Ordering::Relaxed);
    }
}

/// Una orden del protocolo de kitty.
#[derive(Clone, Debug)]
struct Cmd {
    a: u8,
    q: u32,
    f: u32,
    t: u8,
    o: u8,
    m: u32,
    i: u32,
    number: u32,
    p: u32,
    s: u32,
    v: u32,
    size: u32,
    offset: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    c: u32,
    r: u32,
    cursor: u32,
    unicode: u32,
    d: u8,
    /// Solo trae `m` y `q`: es la continuación de una transmisión en partes.
    only_more: bool,
}

impl Cmd {
    fn parse(ctrl: &[u8]) -> Self {
        let mut c = Cmd {
            a: b't',
            q: 0,
            f: 32,
            t: b'd',
            o: 0,
            m: 0,
            i: 0,
            number: 0,
            p: 0,
            s: 0,
            v: 0,
            size: 0,
            offset: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            c: 0,
            r: 0,
            cursor: 0,
            unicode: 0,
            d: b'a',
            only_more: true,
        };
        for kv in ctrl.split(|&b| b == b',') {
            let Some((&k, rest)) = kv.split_first() else { continue };
            let v = rest.strip_prefix(b"=").unwrap_or_default();
            let num = v
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .fold(0u32, |n, b| n.saturating_mul(10).saturating_add((b - b'0') as u32));
            let ch = v.first().copied().unwrap_or(0);
            match k {
                b'a' => c.a = ch,
                b'q' => c.q = num,
                b'f' => c.f = num,
                b't' => c.t = ch,
                b'o' => c.o = ch,
                b'm' => c.m = num,
                b'i' => c.i = num,
                b'I' => c.number = num,
                b'p' => c.p = num,
                b's' => c.s = num,
                b'v' => c.v = num,
                b'S' => c.size = num,
                b'O' => c.offset = num,
                b'x' => c.x = num,
                b'y' => c.y = num,
                b'w' => c.w = num,
                b'h' => c.h = num,
                b'c' => c.c = num,
                b'r' => c.r = num,
                b'C' => c.cursor = num,
                b'U' => c.unicode = num,
                b'd' => c.d = ch,
                _ => {}
            }
            if k != b'm' && k != b'q' {
                c.only_more = false;
            }
        }
        c
    }
}

/// Cómo queda el cursor después de poner una imagen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    /// kitty `C=0`: a la derecha de la imagen, en su última fila.
    Right,
    /// kitty `C=1`: donde estaba.
    Stay,
    /// sixel: en la línea de abajo de la imagen, en la columna donde empezó.
    Below,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    Ground,
    Esc,
    /// `ESC [`: pasa tal cual, mirando si cambia el auto-wrap.
    Csi,
    /// `ESC _`: falta ver si es la `G` de kitty.
    ApcStart,
    Apc,
    ApcEsc,
    /// `ESC P` y los parámetros: falta ver si es la `q` de sixel.
    Dcs,
    Sixel,
    SixelEsc,
}

/// Una transmisión en partes (`m=1`) a medias.
struct Chunked {
    cmd: Cmd,
    data: Vec<u8>,
    overflow: bool,
}

/// Lo que tiene que decodificar el otro hilo.
enum Data {
    /// Texto base64 (`t=d`).
    Base64(Vec<u8>),
    /// Un archivo ya abierto y validado (`t=f`/`t=t`): se lee en el otro hilo.
    File(FileData),
}

impl Data {
    /// Bytes de datos (lo que cuenta en la cola del hilo).
    fn size(&self) -> usize {
        match self {
            Data::Base64(t) => t.len(),
            Data::File(f) => f.want as usize,
        }
    }
}

/// Reconoce las imágenes en el flujo de bytes y las reemplaza (ver el comentario del módulo).
pub struct Filter {
    st: St,
    /// Bytes retenidos de un posible comienzo (se sueltan tal cual si resulta no serlo).
    held: Vec<u8>,
    /// Parámetros del CSI que está pasando.
    csi: Vec<u8>,
    /// Auto-wrap (DECAWM) según lo que mandó el programa.
    wrap: bool,
    apc: Vec<u8>,
    overflow: bool,
    chunked: Option<Chunked>,
    sixel: Vec<u8>,
    sixel_overflow: bool,
    store: Store,
    geo: Geometry,
    max_bytes: usize,
    allow_files: bool,
    worker: Worker,
    /// Bytes que todavía se pueden inyectar y cuándo se recargó por última vez.
    budget: usize,
    refilled: Instant,
    /// Respuestas para el programa (las escribe `record::RecPty` en el PTY), enteras.
    replies: Vec<u8>,
    next_auto: u32,
}

impl Filter {
    fn new(store: Store, geo: Geometry, max_bytes: usize, allow_files: bool, worker: Worker) -> Self {
        Self {
            st: St::Ground,
            held: Vec::new(),
            csi: Vec::new(),
            wrap: true,
            apc: Vec::new(),
            overflow: false,
            chunked: None,
            sixel: Vec::new(),
            sixel_overflow: false,
            store,
            geo,
            max_bytes,
            allow_files,
            worker,
            budget: INJECT_BUDGET,
            refilled: Instant::now(),
            replies: Vec::new(),
            next_auto: 1 << 31,
        }
    }

    /// No hay nada a medias: un pedazo sin ESC pasa tal cual.
    pub fn idle(&self) -> bool {
        self.st == St::Ground
    }

    /// Escribe las respuestas pendientes. Lo que el PTY no acepta queda para la próxima, salvo una
    /// respuesta empezada: esa se termina ahí mismo (para que no se mezcle con lo que se teclea).
    pub fn flush_replies<W: Write>(&mut self, w: &mut W) {
        let mut started = false;
        let mut tries = 0;
        while !self.replies.is_empty() {
            match w.write(&self.replies) {
                Ok(n) if n > 0 => {
                    self.replies.drain(..n);
                    // ¿Quedó una respuesta por la mitad? (cada una termina en ST).
                    started = !self.replies.is_empty() && !self.replies.starts_with(b"\x1b_G");
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ if started && tries < 100 => {
                    tries += 1;
                    std::thread::yield_now();
                }
                _ if started => {
                    // No hay caso: se descarta el resto de esa respuesta.
                    let end = self.replies.windows(2).position(|w| w == b"\x1b\\").map(|i| i + 2).unwrap_or(self.replies.len());
                    self.replies.drain(..end);
                    started = false;
                }
                _ => break,
            }
        }
        let _ = w.flush();
    }

    /// Tope del texto base64 que se junta (lo justo para `max_bytes` de RGBA crudo).
    fn payload_cap(&self) -> usize {
        self.max_bytes / 3 * 4 + 4096
    }

    /// Recarga el crédito de inyección por la entrada `n` y el tiempo que pasó.
    fn refill(&mut self, n: usize) {
        let now = Instant::now();
        let secs = now.saturating_duration_since(self.refilled).as_secs_f64();
        self.refilled = now;
        let by_time = (secs * INJECT_PER_SEC as f64).min(INJECT_BUDGET as f64) as usize;
        self.budget = self.budget.saturating_add(n.saturating_mul(INJECT_PER_BYTE)).saturating_add(by_time).min(INJECT_BUDGET);
    }

    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) {
        self.refill(input.len());
        let mut i = 0;
        while i < input.len() {
            let rest = &input[i..];
            match self.st {
                St::Ground => match rest.iter().position(|&b| b == ESC) {
                    Some(n) => {
                        out.extend_from_slice(&rest[..n]);
                        self.held.push(ESC);
                        self.st = St::Esc;
                        i += n + 1;
                    }
                    None => {
                        out.extend_from_slice(rest);
                        return;
                    }
                },
                // El cuerpo de un APC o de un sixel se junta de a bloques, no byte a byte.
                St::Apc | St::Sixel => {
                    let n = rest.iter().position(|&b| matches!(b, ESC | CAN | SUB)).unwrap_or(rest.len());
                    self.collect(&rest[..n]);
                    i += n;
                    if let Some(&b) = rest.get(n) {
                        i += 1;
                        if b == ESC {
                            self.st = if self.st == St::Apc { St::ApcEsc } else { St::SixelEsc };
                        } else {
                            // CAN y SUB cancelan la secuencia: se descarta.
                            self.abort();
                        }
                    }
                }
                _ => {
                    self.byte(input[i], out);
                    i += 1;
                }
            }
        }
    }

    /// Junta el cuerpo de un APC o de un sixel; pasado el tope se sigue consumiendo pero no se
    /// guarda (las claves del principio del APC sí, para poder responder el error).
    fn collect(&mut self, chunk: &[u8]) {
        if self.st == St::Apc {
            let room = self.payload_cap().saturating_sub(self.apc.len());
            self.overflow |= chunk.len() > room;
            self.apc.extend_from_slice(&chunk[..chunk.len().min(room)]);
        } else {
            let room = self.max_bytes.saturating_sub(self.sixel.len());
            self.sixel_overflow |= chunk.len() > room;
            self.sixel.extend_from_slice(&chunk[..chunk.len().min(room)]);
        }
    }

    fn byte(&mut self, b: u8, out: &mut Vec<u8>) {
        match self.st {
            St::Ground => {
                if b == ESC {
                    self.held.push(b);
                    self.st = St::Esc;
                } else {
                    out.push(b);
                }
            }
            St::Esc if b == b'_' => {
                self.held.push(b);
                self.st = St::ApcStart;
            }
            St::Esc if b == b'P' => {
                self.held.push(b);
                self.st = St::Dcs;
            }
            St::Esc if b == b'[' => {
                out.append(&mut self.held);
                out.push(b);
                self.csi.clear();
                self.st = St::Csi;
            }
            St::Esc if b == b'c' => {
                // RIS: alacritty vuelve a los modos por defecto (auto-wrap prendido).
                self.wrap = true;
                self.release(b, out);
            }
            St::Csi => match b {
                0x20..=0x3f => {
                    if self.csi.len() < 64 {
                        self.csi.push(b);
                    }
                    out.push(b);
                }
                0x40..=0x7e => {
                    out.push(b);
                    self.csi_done(b);
                    self.st = St::Ground;
                }
                // ESC, CAN y SUB cortan el CSI (como en vte); ESC empieza otra secuencia.
                ESC | CAN | SUB => {
                    self.st = St::Ground;
                    self.byte(b, out);
                }
                _ => out.push(b),
            },
            St::ApcStart if b == b'G' => {
                self.held.clear();
                self.apc.clear();
                self.overflow = false;
                self.st = St::Apc;
            }
            St::Dcs if (b.is_ascii_digit() || b == b';') && self.held.len() < 64 => self.held.push(b),
            St::Dcs if b == b'q' => {
                self.held.clear();
                self.sixel.clear();
                self.sixel_overflow = false;
                self.st = St::Sixel;
            }
            St::Esc | St::ApcStart | St::Dcs => self.release(b, out),
            St::ApcEsc | St::SixelEsc => {
                if self.st == St::ApcEsc {
                    self.dispatch_apc(out);
                } else {
                    self.dispatch_sixel(out);
                }
                self.st = St::Ground;
                if b != b'\\' {
                    // El ESC empezó otra secuencia.
                    self.held.push(ESC);
                    self.st = St::Esc;
                    self.byte(b, out);
                }
            }
            St::Apc | St::Sixel => self.collect(&[b]),
        }
    }

    /// Terminó un CSI: `CSI ? … 7 … h/l` cambia el auto-wrap.
    fn csi_done(&mut self, fin: u8) {
        if !matches!(fin, b'h' | b'l') {
            return;
        }
        let Some(params) = self.csi.strip_prefix(b"?") else { return };
        if params.split(|&b| b == b';').any(|p| p == b"7") {
            self.wrap = fin == b'h';
        }
    }

    /// No era una imagen: lo retenido sale tal cual y el byte se procesa de nuevo desde cero.
    fn release(&mut self, b: u8, out: &mut Vec<u8>) {
        out.append(&mut self.held);
        self.st = St::Ground;
        if b == ESC {
            self.held.push(b);
            self.st = St::Esc;
        } else {
            out.push(b);
        }
    }

    fn abort(&mut self) {
        self.apc.clear();
        self.sixel.clear();
        self.held.clear();
        self.st = St::Ground;
    }

    fn dispatch_sixel(&mut self, out: &mut Vec<u8>) {
        let data = std::mem::take(&mut self.sixel);
        if std::mem::take(&mut self.sixel_overflow) {
            return;
        }
        // Acá solo se mide (sin pintar); la decodificación va en el otro hilo.
        let Some((w, h)) = crate::sixel::measure(&data, self.max_bytes) else { return };
        let size = data.len();
        if self.worker.room(size).is_err() {
            return;
        }
        let cmd = Cmd::parse(b"");
        let store = self.store.clone();
        let mut s = store.lock();
        let Ok(key) = s.add(0, 0, w, h) else { return };
        if self.place(&mut s, key, &cmd, Move::Below, out).is_err() {
            s.remove_image(key);
            return;
        }
        drop(s);
        let max = self.max_bytes;
        self.worker.submit(
            key,
            size,
            Box::new(move || crate::sixel::decode(&data, max).ok_or_else(|| "EINVAL:empty sixel".to_string())),
        );
    }

    fn dispatch_apc(&mut self, out: &mut Vec<u8>) {
        let body = std::mem::take(&mut self.apc);
        let overflow = std::mem::take(&mut self.overflow);
        let (ctrl, payload) = match body.iter().position(|&b| b == b';') {
            Some(n) => (&body[..n], &body[n + 1..]),
            None => (&body[..], &[][..]),
        };
        let cmd = Cmd::parse(ctrl);
        let cap = self.payload_cap();
        if let Some(ch) = self.chunked.as_mut()
            && cmd.only_more
        {
            ch.overflow |= overflow || ch.data.len() + payload.len() > cap;
            if !ch.overflow {
                ch.data.extend_from_slice(payload);
            }
            if cmd.m == 0 {
                let mut ch = self.chunked.take().expect("hay una transmisión a medias");
                if cmd.q != 0 {
                    ch.cmd.q = cmd.q;
                }
                self.run(ch.cmd, ch.data, ch.overflow, out);
            }
            return;
        }
        // Una orden nueva corta la transmisión a medias que hubiera.
        self.chunked = None;
        if cmd.m == 1 {
            self.chunked = Some(Chunked { cmd, data: payload.to_vec(), overflow });
            return;
        }
        let payload = payload.to_vec();
        self.run(cmd, payload, overflow, out);
    }

    fn run(&mut self, mut cmd: Cmd, payload: Vec<u8>, overflow: bool, out: &mut Vec<u8>) {
        // Con número de imagen y sin id, se le asigna un id que no use el programa.
        if cmd.i == 0 && cmd.number != 0 && matches!(cmd.a, b't' | b'T') {
            let s = self.store.lock();
            while self.next_auto == 0 || s.clients.contains_key(&self.next_auto) {
                self.next_auto = self.next_auto.wrapping_add(1).max(1 << 31);
            }
            cmd.i = self.next_auto;
            self.next_auto = self.next_auto.wrapping_add(1).max(1 << 31);
        }
        let result = match cmd.a {
            b'q' => self.query(&cmd, payload, overflow),
            b't' | b'T' => self.transmit(&cmd, payload, overflow, out),
            b'p' => self.put(&cmd, out),
            b'd' => {
                self.store.lock().delete(&cmd);
                Ok(false)
            }
            b'f' | b'a' | b'c' => Err("ENOTSUP:animation is not supported".into()),
            _ => Err("EINVAL:unknown action".into()),
        };
        self.reply(&cmd, result);
    }

    /// `a=q`: se mide y, si es chica de verdad (la consulta de `kitten icat` es de 1×1), se
    /// decodifica entera; si no, alcanza con haberla medido.
    fn query(&mut self, cmd: &Cmd, payload: Vec<u8>, overflow: bool) -> Result<bool, String> {
        let ((w, h), job, size) = self.probe(cmd, payload, overflow)?;
        if w as usize * h as usize <= SYNC_QUERY_PIXELS && size <= SYNC_QUERY {
            job()?;
        }
        Ok(true)
    }

    fn transmit(&mut self, cmd: &Cmd, payload: Vec<u8>, overflow: bool, out: &mut Vec<u8>) -> Result<bool, String> {
        let ((w, h), job, size) = self.probe(cmd, payload, overflow)?;
        if cmd.i == 0 && cmd.number == 0 && cmd.a == b't' {
            // Sin id nadie podría colocarla después: no se guarda.
            return Ok(true);
        }
        self.worker.room(size)?;
        // Agregar y colocar bajo el mismo candado: el barrido no puede soltarla en el medio.
        let store = self.store.clone();
        let mut s = store.lock();
        let key = s.add(cmd.i, cmd.number, w, h)?;
        if cmd.a == b'T' {
            let mv = if cmd.cursor == 1 { Move::Stay } else { Move::Right };
            if let Err(e) = self.place(&mut s, key, cmd, mv, out) {
                if cmd.i == 0 && cmd.number == 0 {
                    s.remove_image(key);
                }
                return Err(e);
            }
        }
        drop(s);
        self.worker.submit(key, size, job);
        Ok(true)
    }

    fn put(&mut self, cmd: &Cmd, out: &mut Vec<u8>) -> Result<bool, String> {
        let store = self.store.clone();
        let mut s = store.lock();
        let key = if cmd.i != 0 { s.clients.get(&cmd.i) } else { s.numbers.get(&cmd.number) }.copied();
        let key = key.filter(|k| s.images.contains_key(k)).ok_or_else(|| "ENOENT:image not found".to_string())?;
        let mv = if cmd.cursor == 1 { Move::Stay } else { Move::Right };
        self.place(&mut s, key, cmd, mv, out)?;
        Ok(true)
    }

    /// Pone la imagen `key` en el cursor: anota la colocación e inyecta las celdas con el link
    /// (con el almacén ya tomado por quien llama).
    fn place(&mut self, s: &mut StoreInner, key: u64, cmd: &Cmd, mv: Move, out: &mut Vec<u8>) -> Result<(), String> {
        if cmd.unicode != 0 {
            return Err("EINVAL:unicode placeholders are not supported".into());
        }
        let (w, h) = s.images.get(&key).map(|i| (i.w, i.h)).ok_or_else(|| "ENOENT:image not found".to_string())?;
        let (sx, sy) = (cmd.x.min(w), cmd.y.min(h));
        let sw = if cmd.w == 0 { w - sx } else { cmd.w.min(w - sx) };
        let sh = if cmd.h == 0 { h - sy } else { cmd.h.min(h - sy) };
        if sw == 0 || sh == 0 {
            return Err("EINVAL:empty source rectangle".into());
        }
        let size = cells(sw, sh, self.geo.cell(), cmd.c, cmd.r);
        let (cols, mut rows) = (size.0.ceil() as u32, size.1.ceil() as u32);
        let (term_cols, term_rows) = (self.geo.cols(), self.geo.rows());
        if mv == Move::Stay && term_rows > 0 {
            // Sin scroll, lo que no entra en la pantalla no se escribe.
            rows = rows.min(term_rows);
        }
        let width = if term_cols > 0 { cols.min(term_cols) } else { cols };
        let cost = anchor_cost(rows, width);
        if cost > self.budget {
            return Err("ENOSPC:too much image output at once".into());
        }
        self.budget -= cost;
        let uv = [sx as f32 / w as f32, sy as f32 / h as f32, (sx + sw) as f32 / w as f32, (sy + sh) as f32 / h as f32];
        let client = (cmd.i != 0 && cmd.p != 0).then_some((cmd.i, cmd.p));
        let placement = Placement { image: key, cols: size.0, rows: size.1, uv, col0: None, client, born: Instant::now() };
        let pkey = s.place(placement);
        anchor(out, pkey, rows, width, cols, mv, self.wrap);
        Ok(())
    }

    /// Mide lo transmitido (en este hilo: barato) y arma el trabajo que lo decodifica.
    fn probe(&self, cmd: &Cmd, payload: Vec<u8>, overflow: bool) -> Result<((u32, u32), Job, usize), String> {
        if overflow {
            return Err("EFBIG:transmission is too large".into());
        }
        if cmd.unicode != 0 {
            return Err("EINVAL:unicode placeholders are not supported".into());
        }
        let data = match cmd.t {
            b'd' => Data::Base64(payload),
            b'f' | b't' => {
                let path = b64(&payload).ok_or_else(|| "EINVAL:bad base64".to_string())?;
                Data::File(open_file(&path, cmd, self.max_bytes, self.allow_files)?)
            }
            b's' => return Err("EINVAL:shared memory is not supported".into()),
            _ => return Err("EINVAL:unknown transmission medium".into()),
        };
        if !matches!(cmd.o, 0 | b'z') {
            return Err("EINVAL:unknown compression".into());
        }
        let max = self.max_bytes;
        let mut data = data;
        let (w, h) = match cmd.f {
            24 | 32 => (cmd.s, cmd.v),
            100 => {
                // La cabecera del PNG: la firma, el largo y el tipo del IHDR, ancho y alto (de un
                // archivo se lee solo el principio; el resto, en el otro hilo).
                let head = match &mut data {
                    Data::Base64(t) => b64(&t[..t.len().min(8192)]).ok_or_else(|| "EINVAL:bad base64".to_string())?,
                    Data::File(f) => f.head(6144).ok_or_else(|| FILE_ERROR.to_string())?,
                };
                let head = if cmd.o == b'z' { inflate_prefix(&head, 24) } else { head };
                png_size(&head).ok_or_else(|| "EINVAL:bad png".to_string())?
            }
            _ => return Err("EINVAL:unknown format".into()),
        };
        check_size(w, h, max)?;
        let size = data.size().max(1);
        let (f, s, v, o) = (cmd.f, cmd.s, cmd.v, cmd.o);
        let job: Job = Box::new(move || {
            let bytes = match data {
                Data::Base64(t) => b64(&t).ok_or_else(|| "EINVAL:bad base64".to_string())?,
                Data::File(f) => f.read_all().ok_or_else(|| FILE_ERROR.to_string())?,
            };
            // Lo descomprimido nunca pasa de lo que la imagen puede necesitar: los píxeles crudos
            // miden justo `s × v × bpp`, y un PNG no ocupa más que sus píxeles más el encabezado y
            // un byte de filtro por fila. Así una bomba zlib chica no infla 64 MiB por imagen.
            let need = match f {
                24 => w as usize * h as usize * 3,
                32 => w as usize * h as usize * 4,
                _ => w as usize * h as usize * 8 + h as usize + PNG_SLACK,
            };
            let bytes = if o == b'z' { inflate(&bytes, need.min(max))? } else { bytes };
            let img = decode(f, s, v, bytes, max)?;
            if (img.w, img.h) != (w, h) {
                return Err("EINVAL:size changed".into());
            }
            Ok(img)
        });
        Ok(((w, h), job, size))
    }

    fn reply(&mut self, cmd: &Cmd, result: Result<bool, String>) {
        if cmd.i == 0 && cmd.number == 0 {
            return;
        }
        let msg = match result {
            Ok(false) => return,
            Ok(true) if cmd.q >= 1 => return,
            Err(_) if cmd.q >= 2 => return,
            Ok(true) => "OK".to_string(),
            Err(e) => e,
        };
        let mut r = format!("\x1b_Gi={}", cmd.i);
        if cmd.number != 0 {
            r.push_str(&format!(",I={}", cmd.number));
        }
        if cmd.p != 0 {
            r.push_str(&format!(",p={}", cmd.p));
        }
        r.push_str(&format!(";{msg}\x1b\\"));
        if self.replies.len() + r.len() <= MAX_REPLIES {
            self.replies.extend_from_slice(r.as_bytes());
        }
    }
}

/// Tamaño dibujado en celdas (fraccionarias) de `w × h` píxeles; `c`/`r` (si vienen) lo fuerzan
/// y, si viene solo uno, el otro sale de la proporción de la imagen.
fn cells(w: u32, h: u32, cell: (f32, f32), c: u32, r: u32) -> (f32, f32) {
    let (fw, fh) = (w as f32 / cell.0, h as f32 / cell.1);
    let max = MAX_CELLS as f32;
    let (cols, rows) = match (c, r) {
        (0, 0) => (fw, fh),
        (c, 0) => (c as f32, c as f32 * fh / fw),
        (0, r) => (r as f32 * fw / fh, r as f32),
        (c, r) => (c as f32, r as f32),
    };
    (cols.clamp(0.01, max), rows.clamp(0.01, max))
}

/// Bytes que inyecta [`anchor`] como mucho.
fn anchor_cost(rows: u32, width: u32) -> usize {
    rows.clamp(1, MAX_CELLS) as usize * (64 + width.max(1) as usize) + 16
}

/// Las celdas de una colocación: por cada fila, un link propio sobre `width` espacios, y de vuelta
/// al principio con movimientos relativos (ver el comentario del módulo). `cols` es el ancho de
/// verdad (para mover el cursor); `wrap`, el auto-wrap que tiene el programa.
fn anchor(out: &mut Vec<u8>, key: u32, rows: u32, width: u32, cols: u32, mv: Move, wrap: bool) {
    let rows = rows.clamp(1, MAX_CELLS);
    let width = width.max(1);
    if wrap {
        // Si el cursor quedó con el salto de línea pendiente (la línea anterior llenó todas las
        // columnas), un espacio lo resuelve: baja a la línea siguiente como haría kitty. Si no,
        // el espacio cae en la primera celda de la imagen y se vuelve a ella.
        out.extend_from_slice(b" \x1b[D");
    }
    for r in 0..rows {
        if r > 0 {
            // Bajar: con scroll (IND) salvo con `C=1`, que no puede mover la pantalla.
            out.extend_from_slice(if mv == Move::Stay { b"\x1b[B" } else { b"\x1bD" });
        }
        if wrap {
            out.extend_from_slice(b"\x1b[?7l");
        }
        out.extend_from_slice(format!("\x1b]8;;{URI_PREFIX}{key}/{r}\x07").as_bytes());
        out.resize(out.len() + width as usize, b' ');
        out.extend_from_slice(format!("\x1b]8;;\x07\x1b[{width}D").as_bytes());
        if wrap {
            out.extend_from_slice(b"\x1b[?7h");
        }
    }
    match mv {
        Move::Right => out.extend_from_slice(format!("\x1b[{}C", cols.clamp(1, MAX_CELLS)).as_bytes()),
        Move::Below => out.extend_from_slice(b"\x1bD"),
        Move::Stay if rows > 1 => out.extend_from_slice(format!("\x1b[{}A", rows - 1).as_bytes()),
        Move::Stay => {}
    }
}

/// Base64 estándar; el relleno `=` es opcional y se ignoran los espacios y saltos de línea.
fn b64(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Lo que un PNG puede ocupar de más sobre sus píxeles (encabezado, paleta, trozos auxiliares).
const PNG_SLACK: usize = 1 << 20;

fn inflate(data: &[u8], max: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| "EINVAL:bad zlib data".to_string())?;
    if out.len() > max {
        return Err("EFBIG:decompressed data is too large".into());
    }
    Ok(out)
}

/// Los primeros `n` bytes descomprimidos (lo que se pueda, aunque el resto falte).
fn inflate_prefix(data: &[u8], n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut dec = flate2::read::ZlibDecoder::new(data).take(n as u64);
    let mut buf = [0u8; 64];
    while let Ok(k) = dec.read(&mut buf) {
        if k == 0 {
            break;
        }
        out.extend_from_slice(&buf[..k]);
    }
    out
}

/// Ancho y alto de un PNG según su cabecera.
fn png_size(head: &[u8]) -> Option<(u32, u32)> {
    if head.len() < 24 || &head[..8] != b"\x89PNG\r\n\x1a\n" || &head[12..16] != b"IHDR" {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    Some((be(16), be(20)))
}

fn check_size(w: u32, h: u32, max: usize) -> Result<(), String> {
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err(format!("EINVAL:bad image size {w}x{h}"));
    }
    if w as usize * h as usize * 4 > max {
        return Err("EFBIG:image is larger than the memory limit".into());
    }
    Ok(())
}

/// Pixeles crudos (`f=24`/`32`) o PNG (`f=100`) a RGBA.
fn decode(f: u32, s: u32, v: u32, data: Vec<u8>, max: usize) -> Result<crate::sixel::Rgba, String> {
    match f {
        24 | 32 => {
            check_size(s, v, max)?;
            let bpp = if f == 24 { 3 } else { 4 };
            let need = s as usize * v as usize * bpp;
            if data.len() < need {
                return Err("ENODATA:not enough pixel data".into());
            }
            let rgba = if f == 32 {
                let mut d = data;
                d.truncate(need);
                // `truncate` no devuelve la capacidad: sin esto la imagen guardaría todo el payload.
                d.shrink_to_fit();
                d
            } else {
                let mut out = Vec::with_capacity(s as usize * v as usize * 4);
                for p in data[..need].as_chunks::<3>().0 {
                    out.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
                out
            };
            Ok(crate::sixel::Rgba { w: s, h: v, rgba })
        }
        100 => {
            let limits = png::Limits { bytes: max.saturating_mul(2) };
            let mut dec = png::Decoder::new_with_limits(io::Cursor::new(&data), limits);
            dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            let mut reader = dec.read_info().map_err(|e| format!("EINVAL:bad png: {e}"))?;
            let (w, h) = reader.info().size();
            check_size(w, h, max)?;
            let size = reader.output_buffer_size().ok_or_else(|| "EFBIG:png is too large".to_string())?;
            let mut buf = vec![0; size];
            let frame = reader.next_frame(&mut buf).map_err(|e| format!("EINVAL:bad png: {e}"))?;
            buf.truncate(frame.buffer_size());
            let px = (w * h) as usize;
            let rgba = match frame.color_type {
                png::ColorType::Rgba => buf,
                png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
                png::ColorType::GrayscaleAlpha => buf.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
                png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
                png::ColorType::Indexed => return Err("EINVAL:unexpanded palette".into()),
            };
            if rgba.len() < px * 4 {
                return Err("ENODATA:truncated png".into());
            }
            Ok(crate::sixel::Rgba { w, h, rgba })
        }
        _ => Err("EINVAL:unknown format".into()),
    }
}

/// Carpetas temporales donde puede estar un archivo del protocolo.
fn temp_dirs() -> Vec<PathBuf> {
    let tmp = std::env::temp_dir();
    let mut dirs = vec![PathBuf::from("/tmp"), PathBuf::from("/private/tmp"), PathBuf::from("/dev/shm")];
    // La forma canónica (en macOS `/var/...` es `/private/var/...`): solo se resuelve la carpeta.
    if let Ok(real) = std::fs::canonicalize(&tmp) {
        dirs.push(real);
    }
    dirs.push(tmp);
    dirs
}

/// ¿Un temporal del protocolo? Solo mirando la ruta (sin tocar el disco).
fn is_protocol_temp(path: &Path) -> bool {
    let named = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(TEMP_MARK));
    named && path.parent().is_some_and(|p| temp_dirs().iter().any(|d| d == p))
}

/// ¿Se puede abrir esta ruta? Solo mirando la ruta: absoluta, sin `.` ni `..`, de un disco local
/// (en Windows, nada de rutas de red), fuera de `/proc`, `/sys` y `/dev`, y temporal del protocolo
/// salvo que la configuración permita cualquier archivo.
fn path_allowed(path: &Path, allow_files: bool) -> bool {
    if !path.is_absolute() {
        return false;
    }
    for c in path.components() {
        match c {
            Component::CurDir | Component::ParentDir => return false,
            Component::Prefix(p) => {
                use std::path::Prefix;
                if !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                    return false;
                }
            }
            _ => {}
        }
    }
    let special = ["/proc", "/sys", "/dev"].iter().any(|p| path.starts_with(p)) && !path.starts_with("/dev/shm");
    !special && (allow_files || is_protocol_temp(path))
}

/// Un temporal del protocolo (`t=t`) que se borra al soltarlo: pase lo que pase con él.
struct TempGuard(Option<PathBuf>);

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Un archivo abierto y validado; el contenido se lee después (en el otro hilo).
struct FileData {
    file: std::fs::File,
    offset: u64,
    want: u64,
    _temp: TempGuard,
}

impl FileData {
    /// Los primeros `n` bytes (para la cabecera).
    fn head(&mut self, n: usize) -> Option<Vec<u8>> {
        self.file.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut data = Vec::new();
        (&mut self.file).take(self.want.min(n as u64)).read_to_end(&mut data).ok()?;
        Some(data)
    }

    fn read_all(mut self) -> Option<Vec<u8>> {
        self.file.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut data = Vec::with_capacity(self.want as usize);
        (&mut self.file).take(self.want).read_to_end(&mut data).ok()?;
        Some(data)
    }
}

/// `t=f`/`t=t`: abre el archivo con cuidado (ver el comentario del módulo) y valida el descriptor;
/// leerlo queda para el otro hilo. Cualquier falla da el mismo error; un `t=t` temporal del
/// protocolo se borra aunque falle.
fn open_file(raw: &[u8], cmd: &Cmd, max: usize, allow_files: bool) -> Result<FileData, String> {
    let Ok(text) = std::str::from_utf8(raw) else { return Err(FILE_ERROR.into()) };
    let path = PathBuf::from(text);
    if !path_allowed(&path, allow_files) {
        return Err(FILE_ERROR.into());
    }
    let temp = TempGuard((cmd.t == b't' && is_protocol_temp(&path)).then(|| path.clone()));
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Sin seguir un enlace al final de la ruta y sin quedarse esperando (FIFO, dispositivos).
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = opts.open(&path).map_err(|_| FILE_ERROR.to_string())?;
    let meta = file.metadata().map_err(|_| FILE_ERROR.to_string())?;
    if !meta.is_file() {
        return Err(FILE_ERROR.into());
    }
    // Un enlace duro en el temporal compartido (otro usuario lo crea con el nombre del protocolo
    // apuntando a un archivo tuyo) pasa `O_NOFOLLOW`: solo se aceptan archivos propios y sin otros
    // nombres.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid no falla ni tiene precondiciones.
        let me = unsafe { libc::getuid() };
        if meta.nlink() != 1 || meta.uid() != me {
            return Err(FILE_ERROR.into());
        }
    }
    let available = meta.len().saturating_sub(cmd.offset as u64);
    let want = if cmd.size > 0 { (cmd.size as u64).min(available) } else { available };
    if want > max as u64 {
        return Err(FILE_ERROR.into());
    }
    Ok(FileData { file, offset: cmd.offset as u64, want, _temp: temp })
}

/// Despierta el bucle de alacritty para que vuelva a leer cuando quedó salida retenida que no cupo
/// en su búfer: alacritty solo lee cuando el PTY tiene datos, así que sin esto lo retenido se
/// quedaría esperando la próxima salida del programa. Es un socket que se registra en el mismo
/// `Poller` con la clave del PTY. En Windows no hay (lo retenido sale con la próxima salida).
#[derive(Default)]
pub struct Wake {
    #[cfg(unix)]
    pair: Option<(std::os::unix::net::UnixStream, std::os::unix::net::UnixStream)>,
    signaled: bool,
}

impl Wake {
    /// Lo registra junto al PTY, con la clave del PTY ([`PTY_TOKEN`]: alacritty la fija aunque
    /// `interest` traiga otra).
    ///
    /// # Safety
    /// El mismo contrato que `Poller::add_with_mode`: se borra con [`Wake::deregister`] antes de
    /// soltarlo.
    #[allow(unused_variables)]
    pub unsafe fn register(&mut self, poller: &polling::Poller, interest: polling::Event, mode: polling::PollMode) {
        #[cfg(unix)]
        {
            let Ok((a, b)) = std::os::unix::net::UnixStream::pair() else { return };
            if a.set_nonblocking(true).is_err() || b.set_nonblocking(true).is_err() {
                return;
            }
            let ev = polling::Event::readable(PTY_TOKEN);
            // SAFETY: `a` vive en `self.pair` hasta `deregister`.
            if unsafe { poller.add_with_mode(&a, ev, mode) }.is_ok() {
                self.pair = Some((a, b));
            }
        }
    }

    #[allow(unused_variables)]
    pub fn deregister(&mut self, poller: &polling::Poller) {
        #[cfg(unix)]
        if let Some((a, _)) = self.pair.take() {
            let _ = poller.delete(&a);
        }
    }

    /// Se va a leer: se apaga el aviso.
    pub fn clear(&mut self) {
        let was = std::mem::take(&mut self.signaled);
        #[cfg(unix)]
        if was && let Some((a, _)) = &mut self.pair {
            let mut buf = [0u8; 64];
            while matches!(a.read(&mut buf), Ok(n) if n > 0) {}
        }
        #[cfg(not(unix))]
        let _ = was;
    }

    /// Quedó algo retenido: que el bucle vuelva a leer.
    pub fn ping(&mut self) {
        #[cfg(unix)]
        if !self.signaled
            && let Some((_, b)) = &mut self.pair
        {
            self.signaled = b.write(&[1]).is_ok();
        }
    }
}

/// Un trozo de imagen para pintar: rectángulo en celdas (desde la esquina de la vista) y su UV.
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    pub image: u64,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub uv: [f32; 4],
}

/// Lo que hay que pintar en la vista: cada tramo de celdas con un link propio, recortado a lo que
/// cubre la imagen (las que todavía se decodifican no se pintan). Anota la columna de las
/// colocaciones que ve por primera vez.
pub fn visible<T>(term: &Term<T>, store: &mut StoreInner) -> Vec<Draw> {
    if store.placements.is_empty() {
        return Vec::new();
    }
    let grid = term.grid();
    let offset = grid.display_offset() as i32;
    let cols = grid.columns();
    // (línea de la vista, primera columna, última, colocación, fila de la imagen)
    let mut runs: Vec<(usize, usize, usize, u32, u32)> = Vec::new();
    for vl in 0..grid.screen_lines() {
        let row = &grid[Line(vl as i32 - offset)];
        let ours = |c: usize| {
            let cell = &row[Column(c)];
            cell.extra.as_ref()?;
            cell.hyperlink().and_then(|h| parse_uri(h.uri()))
        };
        let mut c = 0;
        while c < cols {
            let Some(id) = ours(c) else {
                c += 1;
                continue;
            };
            let start = c;
            while c + 1 < cols && ours(c + 1) == Some(id) {
                c += 1;
            }
            runs.push((vl, start, c, id.0, id.1));
            c += 1;
        }
    }
    // La primera vez que se ve una colocación, su columna es la del tramo más a la izquierda.
    let mut first: HashMap<u32, u16> = HashMap::new();
    for &(_, start, _, key, _) in &runs {
        if store.placements.get(&key).is_some_and(|p| p.col0.is_none()) {
            let c = start.min(u16::MAX as usize) as u16;
            first.entry(key).and_modify(|v| *v = (*v).min(c)).or_insert(c);
        }
    }
    for (key, c) in first {
        if let Some(p) = store.placements.get_mut(&key) {
            p.col0 = Some(c);
        }
    }
    let mut out = Vec::new();
    for (vl, start, end, key, r) in runs {
        let Some(p) = store.placements.get(&key) else { continue };
        if store.images.get(&p.image).is_none_or(|i| i.rgba.is_none()) {
            continue;
        }
        let col0 = p.col0.unwrap_or(0) as f32;
        let lx0 = (start as f32 - col0).max(0.0);
        let lx1 = (end as f32 + 1.0 - col0).min(p.cols);
        let ly0 = r as f32;
        let ly1 = (r as f32 + 1.0).min(p.rows);
        if lx0 >= lx1 || ly0 >= ly1 {
            continue;
        }
        let [u0, v0, u1, v1] = p.uv;
        let u = |x: f32| u0 + x / p.cols * (u1 - u0);
        let v = |y: f32| v0 + y / p.rows * (v1 - v0);
        out.push(Draw {
            image: p.image,
            x0: col0 + lx0,
            x1: col0 + lx1,
            y0: vl as f32,
            y1: vl as f32 + (ly1 - ly0),
            uv: [u(lx0), v(ly0), u(lx1), v(ly1)],
        });
    }
    out
}

/// Recoge las colocaciones cuyas celdas ya no están en la grilla (historial incluido) y las
/// imágenes anónimas que quedan sin colocar. Se salta mientras la pantalla alternativa está activa
/// (la principal no se puede recorrer) y si no pasó [`SWEEP_EVERY`] desde la última vez.
pub fn sweep<T>(term: &Term<T>, store: &mut StoreInner, now: Instant) {
    if store.placements.is_empty() || term.mode().contains(TermMode::ALT_SCREEN) {
        return;
    }
    if store.last_sweep.is_some_and(|t| now.saturating_duration_since(t) < SWEEP_EVERY) {
        return;
    }
    store.last_sweep = Some(now);
    let grid = term.grid();
    let (top, bottom, cols) = (-(grid.history_size() as i32), grid.screen_lines() as i32, grid.columns());
    let mut present = HashSet::new();
    // De abajo hacia arriba (lo reciente está abajo) y hasta encontrarlas todas; cada tramo con el
    // mismo link se mira una sola vez.
    'rows: for l in (top..bottom).rev() {
        let row = &grid[Line(l)];
        let mut last = None;
        for c in 0..cols {
            let cell = &row[Column(c)];
            if cell.extra.is_none() {
                last = None;
                continue;
            }
            let link = cell.hyperlink();
            if link.is_none() || link == last {
                continue;
            }
            // Solo cuentan las vivas (pueden quedar celdas de colocaciones ya borradas).
            if let Some((key, _)) = link.as_ref().and_then(|h| parse_uri(h.uri()))
                && store.placements.contains_key(&key)
            {
                present.insert(key);
                if present.len() >= store.placements.len() {
                    break 'rows;
                }
            }
            last = link;
        }
    }
    let gone: Vec<u32> = store
        .placements
        .iter()
        .filter(|(k, p)| !present.contains(k) && now.saturating_duration_since(p.born) >= GRACE)
        .map(|(k, _)| *k)
        .collect();
    if gone.is_empty() {
        return;
    }
    for k in gone {
        store.remove_placement(k);
    }
    store.drop_orphans();
}

/// Si algún lado pasa de `max` (el tope de textura), la imagen reducida (vecino más cercano);
/// `None` si ya cabe (se sube tal cual, sin copiarla).
pub fn fit(w: u32, h: u32, rgba: &[u8], max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let max = max.max(1);
    if w <= max && h <= max {
        return None;
    }
    let scale = (max as f64 / w as f64).min(max as f64 / h as f64);
    let (nw, nh) = (((w as f64 * scale) as u32).clamp(1, max), ((h as f64 * scale) as u32).clamp(1, max));
    let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
    for y in 0..nh {
        let sy = (y as u64 * h as u64 / nh as u64) as usize;
        for x in 0..nw {
            let sx = (x as u64 * w as u64 / nw as u64) as usize;
            let i = (sy * w as usize + sx) * 4;
            out.extend_from_slice(&rgba[i..i + 4]);
        }
    }
    Some((nw, nh, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config as TermConfig;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    const MIB: usize = 1 << 20;

    fn b64enc(data: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in data.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    fn apc(ctrl: &str, data: &[u8]) -> Vec<u8> {
        format!("\x1b_G{ctrl};{}\x1b\\", b64enc(data)).into_bytes()
    }

    fn png_bytes(w: u32, h: u32, color: png::ColorType, px: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(px).unwrap();
        out
    }

    fn images_with(max: usize, allow_files: bool, sync: bool) -> Images {
        let imgs = Images {
            store: Store::new(max),
            geo: Geometry::default(),
            max_bytes: max,
            allow_files,
            repaint: Arc::new(|| {}),
            sync,
        };
        imgs.geo.set((10.0, 20.0), 80, 24);
        imgs
    }

    fn images(max: usize) -> Images {
        images_with(max, false, true)
    }

    fn run(f: &mut Filter, chunks: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for c in chunks {
            f.feed(c, &mut out);
        }
        out
    }

    fn reply(f: &mut Filter) -> String {
        String::from_utf8(std::mem::take(&mut f.replies)).unwrap()
    }

    fn pixels(imgs: &Images, client: u32) -> Vec<u8> {
        let st = imgs.store.lock();
        let img = st.image(*st.clients.get(&client).expect("imagen con ese id")).unwrap();
        img.rgba.as_deref().expect("ya decodificada").clone()
    }

    #[test]
    fn base64_with_and_without_padding() {
        assert_eq!(b64(b"aG9sYQ==").unwrap(), b"hola");
        assert_eq!(b64(b"aG9sYQ").unwrap(), b"hola");
        assert_eq!(b64(b"aG9s\nYQ").unwrap(), b"hola");
        assert_eq!(b64(b"").unwrap(), b"");
        assert_eq!(b64(b"a*b"), None);
        assert_eq!(b64(b64enc(&[0, 255, 7, 9]).as_bytes()).unwrap(), [0, 255, 7, 9]);
    }

    #[test]
    fn other_escapes_pass_untouched() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let s: &[u8] = b"hola \x1b[31mrojo\x1b]8;;http://x\x07link\x1b]8;;\x07 \x1b_Xotro\x1b\\ \x1bP$qm\x1b\\ \x1bP1;2+q\x1b\\ \x1b7fin\x1b[?7l\x1b[?2004h\x1bc\x1b[1\x1b[2J";
        assert_eq!(run(&mut f, &[s]), s);
        assert!(f.idle());
        assert!(!imgs.store.lock().has_placements());
    }

    #[test]
    fn apc_split_between_reads_gives_the_same_result() {
        let imgs = images(MIB);
        let mut whole = b"antes ".to_vec();
        whole.extend(apc("a=T,f=24,s=2,v=1,i=7", &[255, 0, 0, 0, 255, 0]));
        whole.extend_from_slice(b" despues");
        let want = run(&mut imgs.filter(), &[&whole]);
        assert!(want.starts_with(b"antes  \x1b[D\x1b[?7l") && want.ends_with(b" despues"));
        for cut in 0..whole.len() {
            let imgs = images(MIB);
            let mut f = imgs.filter();
            assert_eq!(run(&mut f, &[&whole[..cut], &whole[cut..]]), want, "corte en {cut}");
            assert_eq!(reply(&mut f), "\x1b_Gi=7;OK\x1b\\");
        }
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let bytes: Vec<&[u8]> = whole.chunks(1).collect();
        assert_eq!(run(&mut f, &bytes), want);
        assert_eq!(pixels(&imgs, 7), [255, 0, 0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn chunked_transmission() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let px: Vec<u8> = (0..4 * 3 * 2).map(|i| i as u8).collect();
        let enc = b64enc(&px);
        let (a, rest) = enc.split_at(8);
        let (b, c) = rest.split_at(12);
        let s = format!("\x1b_Ga=T,f=32,s=3,v=2,i=5,m=1;{a}\x1b\\\x1b_Gm=1;{b}\x1b\\\x1b_Gm=0;{c}\x1b\\");
        let out = run(&mut f, &[s.as_bytes()]);
        assert_eq!(reply(&mut f), "\x1b_Gi=5;OK\x1b\\", "una sola respuesta, al final");
        assert!(String::from_utf8_lossy(&out).contains("nictalope-img:"));
        assert_eq!(pixels(&imgs, 5), px);
    }

    #[test]
    fn png_rgb_rgba_and_compression() {
        let max = MIB;
        let rgba = png_bytes(2, 1, png::ColorType::Rgba, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(png_size(&rgba), Some((2, 1)));
        assert_eq!(decode(100, 0, 0, rgba, max).unwrap().rgba, [1, 2, 3, 4, 5, 6, 7, 8]);
        let rgb = png_bytes(1, 2, png::ColorType::Rgb, &[9, 8, 7, 6, 5, 4]);
        let img = decode(100, 0, 0, rgb, max).unwrap();
        assert_eq!((img.w, img.h, img.rgba), (1, 2, vec![9, 8, 7, 255, 6, 5, 4, 255]));
        let gray = png_bytes(1, 1, png::ColorType::Grayscale, &[100]);
        assert_eq!(decode(100, 0, 0, gray, max).unwrap().rgba, [100, 100, 100, 255]);
        // Lo guardado ocupa lo que se cuenta contra el tope, no todo el payload.
        assert_eq!(decode(32, 1, 1, vec![7; 1 << 20], max).unwrap().rgba.capacity(), 4);
        // Una bomba zlib no se infla más allá de lo que la imagen necesita.
        let bomb = {
            use std::io::Write as _;
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
            z.write_all(&vec![0; 8 << 20]).unwrap();
            z.finish().unwrap()
        };
        assert!(bomb.len() < 64 << 10);
        assert!(inflate(&bomb, 4).unwrap_err().starts_with("EFBIG"));
        assert_eq!(decode(24, 1, 1, vec![1, 2, 3], max).unwrap().rgba, [1, 2, 3, 255]);
        assert!(decode(32, 2, 2, vec![0; 15], max).unwrap_err().starts_with("ENODATA"));
        assert!(decode(100, 0, 0, b"no es png".to_vec(), max).unwrap_err().starts_with("EINVAL"));
        assert!(decode(7, 1, 1, vec![0; 4], max).is_err());
        assert_eq!(png_size(b"\x89PNG\r\n\x1a\n"), None);

        // `o=z`: zlib, también con PNG (el tamaño sale de descomprimir solo el principio).
        let z = |data: &[u8]| {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(data).unwrap();
            z.finish().unwrap()
        };
        let imgs = images(MIB);
        let mut f = imgs.filter();
        run(&mut f, &[&apc("a=t,f=32,s=1,v=1,o=z,i=3", &z(&[10, 20, 30, 40]))]);
        assert_eq!(reply(&mut f), "\x1b_Gi=3;OK\x1b\\");
        assert_eq!(pixels(&imgs, 3), [10, 20, 30, 40]);
        let png = png_bytes(2, 1, png::ColorType::Rgba, &[1, 2, 3, 4, 5, 6, 7, 8]);
        run(&mut f, &[&apc("a=t,f=100,o=z,i=4", &z(&png))]);
        assert_eq!(reply(&mut f), "\x1b_Gi=4;OK\x1b\\");
        assert_eq!(pixels(&imgs, 4), [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn query_quiet_and_errors() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        // La consulta de `kitten icat`: responde y no guarda nada.
        let out = run(&mut f, &[b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c"]);
        assert_eq!(out, b"\x1b[c");
        assert_eq!(reply(&mut f), "\x1b_Gi=31;OK\x1b\\");
        assert_eq!(imgs.store.lock().bytes(), 0);
        // Una consulta chica se decodifica entera: datos de menos dan error.
        run(&mut f, &[b"\x1b_Gi=33,s=2,v=2,a=q,f=24;AAAA\x1b\\"]);
        assert!(reply(&mut f).starts_with("\x1b_Gi=33;ENODATA"));
        // Memoria compartida: error. q=1 calla el OK pero no los errores; q=2 calla todo.
        run(&mut f, &[b"\x1b_Gi=32,s=1,v=1,a=q,t=s,f=24;AAAA\x1b\\"]);
        assert!(reply(&mut f).starts_with("\x1b_Gi=32;EINVAL"));
        run(&mut f, &[&apc("a=t,q=1,f=24,s=1,v=1,i=1", &[0, 0, 0])]);
        assert_eq!(reply(&mut f), "");
        run(&mut f, &[b"\x1b_Ga=p,q=1,i=999\x1b\\"]);
        assert!(reply(&mut f).starts_with("\x1b_Gi=999;ENOENT"));
        run(&mut f, &[b"\x1b_Ga=p,q=2,i=999\x1b\\", b"\x1b_Ga=T,q=2,f=100,i=4;bm8=\x1b\\"]);
        assert_eq!(reply(&mut f), "");
        // Sin id no se responde; con número se asigna uno.
        run(&mut f, &[&apc("a=t,f=24,s=1,v=1", &[0, 0, 0])]);
        assert_eq!(reply(&mut f), "");
        run(&mut f, &[&apc("a=t,f=24,s=1,v=1,I=12", &[0, 0, 0])]);
        let r = reply(&mut f);
        assert!(r.contains(",I=12;OK") && !r.starts_with("\x1b_Gi=0"), "{r:?}");
        // Animaciones y placeholders Unicode: no.
        run(&mut f, &[b"\x1b_Ga=f,i=1;\x1b\\"]);
        assert!(reply(&mut f).contains("ENOTSUP"));
        run(&mut f, &[&apc("a=T,U=1,f=24,s=1,v=1,i=8", &[0, 0, 0])]);
        assert!(reply(&mut f).contains("EINVAL:unicode"));
    }

    #[test]
    fn automatic_ids_do_not_clash_with_the_programs() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        // El programa ya usa el primer id automático.
        run(&mut f, &[&apc("a=t,f=24,s=1,v=1,i=2147483648", &[1, 2, 3])]);
        run(&mut f, &[&apc("a=t,f=24,s=1,v=1,I=5", &[4, 5, 6])]);
        let r = reply(&mut f);
        assert!(!r.contains("i=2147483648,I=5"), "{r:?}");
        assert_eq!(pixels(&imgs, 2147483648), [1, 2, 3, 255], "la del programa sigue");
        // Y por número se coloca la que corresponde.
        run(&mut f, &[b"\x1b_Ga=p,I=5\x1b\\"]);
        let st = imgs.store.lock();
        let p = st.placements.values().next().unwrap();
        assert_eq!(&st.image(p.image).unwrap().rgba.as_deref().unwrap()[..], &[4, 5, 6, 255]);
    }

    #[test]
    fn many_tiny_numbered_images_stay_cheap() {
        // El escenario de la revisión: 100.000 imágenes de 1×1 con número y después borrar todo.
        let imgs = images(64 << 20);
        let mut f = imgs.filter();
        let mut input = Vec::new();
        for n in 1..=100_000 {
            input.extend(apc(&format!("a=t,I={n},f=32,s=1,v=1,q=2"), &[1, 2, 3, 4]));
        }
        input.extend_from_slice(b"\x1b_Ga=d,d=A\x1b\\");
        let t0 = Instant::now();
        let mut out = Vec::new();
        for c in input.chunks(64 << 10) {
            f.feed(c, &mut out);
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "{:?}", t0.elapsed());
        assert_eq!(imgs.store.lock().images.len(), 0);
        // Tope de cantidad: nunca más de MAX_IMAGES aunque cada una cueste poco.
        for n in 1..=(MAX_IMAGES as u32 + 100) {
            run(&mut f, &[&apc(&format!("a=t,I={n},f=32,s=1,v=1,q=2"), &[1, 2, 3, 4])]);
        }
        let st = imgs.store.lock();
        assert_eq!(st.images.len(), MAX_IMAGES);
        assert_eq!(st.bytes(), MAX_IMAGES * MIN_IMAGE_COST, "cada una cuenta al menos 4 KiB");
        assert!(!st.numbers.contains_key(&1) && st.numbers.contains_key(&(MAX_IMAGES as u32 + 100)));
        drop(st);
        // Reenviar con el mismo número (sin id) reemplaza a la vieja.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        run(&mut f, &[&apc("a=t,I=7,f=32,s=1,v=1", &[1, 1, 1, 1]), &apc("a=t,I=7,f=32,s=1,v=1", &[2, 2, 2, 2])]);
        let st = imgs.store.lock();
        assert_eq!(st.images.len(), 1);
        assert_eq!(&st.image(st.numbers[&7]).unwrap().rgba.as_deref().unwrap()[..], &[2, 2, 2, 2]);
    }

    #[test]
    fn the_decoding_queue_is_bounded_and_skips_stale_work() {
        use std::sync::atomic::AtomicUsize;
        let store = Store::new(MIB);
        let mut w = Worker::new(store.clone(), Arc::new(|| {}), false, 1000);
        // Un trabajo que espera: la cola queda ocupada con sus 800 bytes.
        let (go, wait) = mpsc::channel::<()>();
        let key = store.lock().add(1, 0, 1, 1).unwrap();
        w.submit(
            key,
            800,
            Box::new(move || {
                let _ = wait.recv();
                Ok(crate::sixel::Rgba { w: 1, h: 1, rgba: vec![9; 4] })
            }),
        );
        assert!(w.room(100).is_ok());
        assert!(w.room(300).unwrap_err().starts_with("EBUSY"));
        // Un trabajo de una imagen ya desalojada no se hace.
        let ran = Arc::new(AtomicUsize::new(0));
        let gone = store.lock().add(2, 0, 1, 1).unwrap();
        store.lock().remove_image(gone);
        let r = ran.clone();
        w.submit(
            gone,
            100,
            Box::new(move || {
                r.fetch_add(1, Ordering::Relaxed);
                Err("no".into())
            }),
        );
        go.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while w.queued.load(Ordering::Relaxed) > 0 {
            assert!(Instant::now() < deadline, "la cola no se vació");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(ran.load(Ordering::Relaxed), 0, "se saltó la desalojada");
        assert!(store.lock().image(key).unwrap().rgba.is_some());
        // Al soltar el filtro (el panel se cerró), lo que quedó en la cola no se hace.
        let (go, wait) = mpsc::channel::<()>();
        let k1 = store.lock().add(3, 0, 1, 1).unwrap();
        let k2 = store.lock().add(4, 0, 1, 1).unwrap();
        w.submit(
            k1,
            1,
            Box::new(move || {
                let _ = wait.recv();
                Err("x".into())
            }),
        );
        let r = ran.clone();
        w.submit(
            k2,
            1,
            Box::new(move || {
                r.fetch_add(1, Ordering::Relaxed);
                Err("x".into())
            }),
        );
        drop(w);
        // Si el hilo ve el corte antes de tomar `k1`, lo suelta sin correrlo y con él se va `wait`:
        // el envío falla, y eso también es soltar la cola. No es un error.
        let _ = go.send(());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(ran.load(Ordering::Relaxed), 0, "cortado al soltarlo");
    }

    #[test]
    fn big_queries_are_only_measured() {
        // Una consulta de 4096×4096 no se decodifica en el hilo del PTY: alcanza con la cabecera
        // (los datos de después están rotos y aun así responde OK); una chica sí se decodifica.
        let head = |w: u32, h: u32| {
            let mut p = png_bytes(w, h, png::ColorType::Grayscale, &vec![0; (w * h) as usize]);
            p.truncate(40);
            p.extend_from_slice(&[0xAB; 64]);
            p
        };
        let imgs = images(64 << 20);
        let mut f = imgs.filter();
        let t0 = Instant::now();
        run(&mut f, &[&apc("a=q,f=100,i=1", &head(4096, 4096))]);
        assert_eq!(reply(&mut f), "\x1b_Gi=1;OK\x1b\\");
        assert!(t0.elapsed() < Duration::from_secs(2));
        run(&mut f, &[&apc("a=q,f=100,i=2", &head(16, 16))]);
        assert!(reply(&mut f).starts_with("\x1b_Gi=2;EINVAL"));
    }

    #[test]
    fn pending_wrap_moves_to_the_next_line_first() {
        // La línea anterior llenó las 20 columnas: la imagen va en la línea de abajo, sin pisar la
        // última columna.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = vec![b'a'; 20];
        s.extend(apc("a=T,f=32,s=10,v=20", &[1; 10 * 20 * 4]));
        let term = term_with(4, 20, 100, &run(&mut f, &[&s]));
        assert_eq!(term.grid()[Line(0)][Column(19)].c, 'a');
        assert_eq!(uri_at(&term, 0, 19), None);
        assert_eq!(uri_at(&term, 1, 0).map(|u| u.1), Some(0));
    }

    #[test]
    fn memory_limit_evicts_the_oldest() {
        // Tope de 10.000 bytes: cada imagen cuenta al menos 4 KiB, así que tres no entran juntas.
        let imgs = images(10_000);
        let mut f = imgs.filter();
        for i in 1..=3 {
            run(&mut f, &[&apc(&format!("a=t,f=32,s=10,v=1,i={i}"), &[i as u8; 40])]);
        }
        let st = imgs.store.lock();
        assert_eq!(st.bytes(), 2 * MIN_IMAGE_COST);
        assert!(!st.clients.contains_key(&1) && st.clients.contains_key(&2) && st.clients.contains_key(&3));
        drop(st);
        // Una sola más grande que el tope: EFBIG, y lo que había sigue.
        run(&mut f, &[&apc("a=t,f=32,s=60,v=50,i=9", &[0; 4])]);
        assert!(reply(&mut f).contains("i=9;EFBIG"));
        assert_eq!(imgs.store.lock().bytes(), 2 * MIN_IMAGE_COST);
        // Desalojar una imagen se lleva sus colocaciones.
        let mut st = imgs.store.lock();
        let k = st.clients[&2];
        st.place(Placement {
            image: k,
            cols: 1.0,
            rows: 1.0,
            uv: [0.0, 0.0, 1.0, 1.0],
            col0: None,
            client: None,
            born: Instant::now(),
        });
        st.remove_image(k);
        assert!(!st.has_placements());
    }

    #[test]
    fn pixels_to_cells() {
        // Celda de 10×20: 25×45 px son 2.5×2.25 celdas, que ocupan 3×3.
        assert_eq!(cells(25, 45, (10.0, 20.0), 0, 0), (2.5, 2.25));
        assert_eq!(cells(25, 45, (10.0, 20.0), 5, 4), (5.0, 4.0));
        // Solo columnas: las filas salen de la proporción.
        assert_eq!(cells(20, 40, (10.0, 20.0), 4, 0), (4.0, 4.0));
        assert_eq!(cells(20, 40, (10.0, 20.0), 0, 1), (1.0, 1.0));
        assert_eq!(cells(MAX_DIM, MAX_DIM, (1.0, 1.0), 0, 0), (MAX_CELLS as f32, MAX_CELLS as f32));
    }

    fn term_with(rows: usize, cols: usize, history: usize, bytes: &[u8]) -> Term<VoidListener> {
        let cfg = TermConfig { scrolling_history: history, ..Default::default() };
        let mut term = Term::new(cfg, &TermSize::new(cols, rows), VoidListener);
        feed_term(&mut term, bytes);
        term
    }

    fn feed_term(term: &mut Term<VoidListener>, bytes: &[u8]) {
        let mut parser: Processor = Processor::new();
        parser.advance(term, bytes);
    }

    fn uri_at(term: &Term<VoidListener>, line: i32, col: usize) -> Option<(u32, u32)> {
        term.grid()[Line(line)][Column(col)].hyperlink().and_then(|h| parse_uri(h.uri()))
    }

    #[test]
    fn injection_fills_cells_and_moves_the_cursor_like_kitty() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        // 25×45 px con celdas de 10×20: 3 columnas y 3 filas.
        let mut s = b"ab".to_vec();
        s.extend(apc("a=T,f=32,s=25,v=45", &[200; 25 * 45 * 4]));
        s.extend_from_slice(b"X");
        let out = run(&mut f, &[&s]);
        let term = term_with(10, 20, 100, &out);
        for r in 0..3 {
            for c in 2..5 {
                assert_eq!(uri_at(&term, r, c).map(|u| u.1), Some(r as u32), "fila {r} col {c}");
            }
            assert_eq!(uri_at(&term, r, 5), None);
            assert_eq!(uri_at(&term, r, 1), None);
        }
        // C=0: el cursor queda a la derecha de la imagen, en su última fila (ahí cayó la X).
        assert_eq!(term.grid()[Line(2)][Column(5)].c, 'X');
        assert_eq!(term.grid()[Line(0)][Column(1)].c, 'b');

        // C=1: vuelve a donde estaba y no hay scroll.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = b"\x1b[2;1Hz".to_vec();
        s.extend(apc("a=T,f=32,s=10,v=60,C=1", &[9; 10 * 60 * 4]));
        s.extend_from_slice(b"Y");
        let term = term_with(6, 20, 100, &run(&mut f, &[&s]));
        assert_eq!(term.grid()[Line(1)][Column(1)].c, 'Y');
        assert_eq!(term.grid().history_size(), 0, "sin scroll");
        assert_eq!(uri_at(&term, 2, 1).map(|u| u.1), Some(1));
        assert_eq!(uri_at(&term, 3, 1).map(|u| u.1), Some(2));

        // Una imagen más ancha que lo que queda de línea no parte la fila.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = b"\x1b[1;18H".to_vec();
        s.extend(apc("a=T,f=32,s=100,v=20", &[1; 100 * 20 * 4]));
        let term = term_with(4, 20, 100, &run(&mut f, &[&s]));
        assert_eq!(uri_at(&term, 0, 19).map(|u| u.1), Some(0));
        assert_eq!(uri_at(&term, 1, 0), None, "sin salto de línea");
    }

    #[test]
    fn the_programs_saved_cursor_and_autowrap_are_kept() {
        // El patrón de crossterm/yazi: guardar, ir a otro lado, poner con C=1 y volver.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = b"\x1b[5;10H\x1b7\x1b[1;1H".to_vec();
        s.extend(apc("a=T,f=32,s=20,v=40,C=1", &[3; 20 * 40 * 4]));
        s.extend_from_slice(b"\x1b8X");
        let term = term_with(10, 20, 100, &run(&mut f, &[&s]));
        assert_eq!(term.grid()[Line(4)][Column(9)].c, 'X', "ESC 8 vuelve a donde guardó el programa");
        assert_eq!(uri_at(&term, 1, 1).map(|u| u.1), Some(1));

        // Con el auto-wrap apagado por el programa, sigue apagado después de la imagen.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = b"\x1b[?7l".to_vec();
        s.extend(apc("a=T,f=32,s=10,v=20", &[3; 10 * 20 * 4]));
        s.extend_from_slice(&[b'z'; 30]);
        let out = run(&mut f, &[&s]);
        assert!(!String::from_utf8_lossy(&out).contains("\x1b[?7h"));
        let term = term_with(4, 20, 100, &out);
        assert_eq!(term.grid()[Line(1)][Column(0)].c, ' ', "no partió la línea");
        // Y prendido (lo normal), sigue prendido; `ESC c` lo vuelve a prender.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = apc("a=T,f=32,s=10,v=20", &[3; 10 * 20 * 4]);
        s.extend_from_slice(&[b'z'; 30]);
        let term = term_with(4, 20, 100, &run(&mut f, &[&s]));
        assert_eq!(term.grid()[Line(1)][Column(0)].c, 'z', "partió la línea");
        run(&mut f, &[b"\x1b[?25;7l"]);
        assert!(!f.wrap);
        run(&mut f, &[b"\x1bc"]);
        assert!(f.wrap);
    }

    #[test]
    fn repeated_huge_placements_are_bounded() {
        // Una imagen 1×1 y luego 28 bytes que piden 1000×1000 celdas, muchas veces.
        let imgs = images(MIB);
        let mut f = imgs.filter();
        run(&mut f, &[&apc("a=t,f=24,s=1,v=1,i=1", &[0, 0, 0])]);
        let one: &[u8] = b"\x1b_Ga=p,i=1,c=1000,r=1000,q=2\x1b\\";
        let input = one.repeat(10_000);
        let mut out = Vec::new();
        f.feed(&input, &mut out);
        assert!(out.len() <= INJECT_BUDGET + 4096, "{} bytes inyectados", out.len());
        // En pedazos chicos (como entrega el PTY) el crédito no se recarga entero en cada uno.
        let mut out = Vec::new();
        for c in input.chunks(1024) {
            f.feed(c, &mut out);
        }
        let allowed = input.len() * (INJECT_PER_BYTE + 1) + INJECT_BUDGET;
        assert!(out.len() <= allowed, "{} bytes para {} de entrada", out.len(), input.len());
        // Sin q=2 se ve el error.
        let mut out = Vec::new();
        f.feed(&b"\x1b_Ga=p,i=1,c=1000,r=1000\x1b\\".repeat(100), &mut out);
        assert!(out.len() <= INJECT_BUDGET + 4096);
        assert!(reply(&mut f).contains("ENOSPC"));
        // Las colocaciones vivas tienen tope (las viejas se desalojan).
        for _ in 0..10 {
            f.budget = INJECT_BUDGET;
            let mut out = Vec::new();
            f.feed(&b"\x1b_Ga=p,i=1,c=1,r=1,q=2\x1b\\".repeat(1000), &mut out);
        }
        assert!(imgs.store.lock().placements.len() <= MAX_PLACEMENTS);
        // Con C=1 las filas se recortan al alto de la pantalla (24 en estas pruebas).
        f.budget = INJECT_BUDGET;
        let mut out = Vec::new();
        f.feed(b"\x1b_Ga=p,i=1,c=2,r=1000,C=1,q=2\x1b\\", &mut out);
        assert_eq!(String::from_utf8_lossy(&out).matches("nictalope-img:").count(), 24);
    }

    /// Una entrada que entrega de a pedazos.
    struct Chunks(Vec<Vec<u8>>);
    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let c = &mut self.0[0];
            let k = c.len().min(buf.len());
            buf[..k].copy_from_slice(&c[..k]);
            c.drain(..k);
            if c.is_empty() {
                self.0.remove(0);
            }
            Ok(k)
        }
    }

    #[test]
    fn tracker_delivers_everything_through_small_buffers() {
        // Con la inyección más grande que el búfer, lo retenido sale en las lecturas siguientes.
        let imgs = images(MIB);
        let mut input = apc("a=T,f=32,s=200,v=200", &[5; 200 * 200 * 4]);
        input.extend_from_slice(b"\x1b]133;A\x07$ fin");
        let mut want = Vec::new();
        imgs.filter().feed(&input, &mut want);
        let mut marks_out = Vec::new();
        crate::shell_marks::Filter::default().feed(&want, &mut marks_out, &mut Vec::new());
        let mut t = crate::shell_marks::Tracker::default();
        t.graphics = Some(images(MIB).filter());
        let mut src = Chunks(input.chunks(4096).map(<[u8]>::to_vec).collect());
        let mut got = Vec::new();
        let mut buf = [0u8; 256];
        for _ in 0..1_000_000 {
            match t.read(&mut src, &mut buf, |_| {}) {
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(_) if src.0.is_empty() => break,
                Err(_) => {}
            }
        }
        assert_eq!(got, marks_out);
    }

    #[test]
    fn amplification_through_the_tracker_is_bounded() {
        // El escenario de la revisión, como llegaría de un `cat`: 1 MiB de órdenes de 30 bytes
        // que piden 1000×1000 celdas cada una (antes: más de 8000 veces la entrada).
        let mut t = crate::shell_marks::Tracker::default();
        t.graphics = Some(images(MIB).filter());
        let mut input = apc("a=t,f=24,s=1,v=1,i=1", &[0, 0, 0]);
        let one: &[u8] = b"\x1b_Ga=p,i=1,c=1000,r=1000,q=2\x1b\\";
        input.extend(one.repeat((MIB / one.len()) + 1));
        // El PTY entrega de a pedazos chicos.
        let mut src = Chunks(input.chunks(1024).map(<[u8]>::to_vec).collect());
        let mut buf = vec![0u8; MIB];
        let (mut total, mut reads) = (0usize, 0usize);
        loop {
            match t.read(&mut src, &mut buf, |_| {}) {
                Ok(n) => total += n,
                Err(_) if src.0.is_empty() => break,
                Err(_) => {}
            }
            reads += 1;
            assert!(reads < 100_000);
        }
        // Acotado por la entrada, no por la cantidad de lecturas (antes: más de 8000 veces).
        let allowed = input.len() * (INJECT_PER_BYTE + 1) + INJECT_BUDGET + 4096;
        assert!(total <= allowed, "{total} bytes para {} de entrada", input.len());
    }

    #[cfg(unix)]
    #[test]
    fn wake_uses_the_key_of_alacrittys_pty() {
        // alacritty registra el PTY con su clave propia aunque se le pida otra: tiene que ser la
        // que usa `Wake`.
        use alacritty_terminal::event::WindowSize;
        use alacritty_terminal::tty::{self, EventedReadWrite, Options, Shell};
        let opts =
            Options { shell: Some(Shell::new("/bin/sh".into(), vec!["-c".into(), "echo hola".into()])), ..Default::default() };
        let ws = WindowSize { num_lines: 5, num_cols: 20, cell_width: 8, cell_height: 16 };
        let mut pty = tty::new(&opts, ws, 0).unwrap();
        let poller = Arc::new(polling::Poller::new().unwrap());
        unsafe { pty.register(&poller, polling::Event::readable(12345), polling::PollMode::Level) }.unwrap();
        let mut keys = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !keys.contains(&PTY_TOKEN) && Instant::now() < deadline {
            let mut events = polling::Events::new();
            poller.wait(&mut events, Some(Duration::from_millis(200))).unwrap();
            keys.extend(events.iter().filter(|e| e.readable).map(|e| e.key));
        }
        assert!(keys.contains(&PTY_TOKEN), "claves vistas: {keys:?}");
        assert!(!keys.contains(&12345));
        let _ = pty.deregister(&poller);
        // Soltar el `Pty` espera al hijo tras mandarle SIGHUP (y en macOS puede quedarse ahí): el
        // shell termina solo con su `echo`.
        std::mem::forget(pty);
    }

    #[cfg(unix)]
    #[test]
    fn wake_makes_the_poller_return() {
        let poller = polling::Poller::new().unwrap();
        let mut w = Wake::default();
        unsafe { w.register(&poller, polling::Event::readable(0), polling::PollMode::Level) };
        let mut events = polling::Events::new();
        poller.wait(&mut events, Some(Duration::from_millis(10))).unwrap();
        assert!(events.is_empty(), "sin aviso no despierta");
        w.ping();
        events.clear();
        poller.wait(&mut events, Some(Duration::from_secs(2))).unwrap();
        assert_eq!(events.iter().next().map(|e| (e.key, e.readable)), Some((0, true)));
        w.clear();
        events.clear();
        poller.wait(&mut events, Some(Duration::from_millis(10))).unwrap();
        assert!(events.is_empty(), "apagado, no vuelve a despertar");
        w.deregister(&poller);
    }

    #[test]
    fn transmit_then_put_and_replace_placement() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = apc("a=t,f=24,s=10,v=20,i=2", &[5; 10 * 20 * 3]);
        s.extend_from_slice(b"\x1b_Ga=p,i=2,p=1\x1b\\\r\n\x1b_Ga=p,i=2,p=1,c=2\x1b\\");
        run(&mut f, &[&s]);
        assert_eq!(reply(&mut f), "\x1b_Gi=2;OK\x1b\\\x1b_Gi=2,p=1;OK\x1b\\\x1b_Gi=2,p=1;OK\x1b\\");
        let st = imgs.store.lock();
        assert_eq!(st.placements.len(), 1, "colocar la misma (i, p) mueve la imagen");
        assert_eq!(st.placements.values().next().unwrap().cols, 2.0);
        drop(st);
        // a=d,d=i borra las colocaciones; d=I también la imagen.
        run(&mut f, &[b"\x1b_Ga=d,d=i,i=2\x1b\\"]);
        let st = imgs.store.lock();
        assert!(!st.has_placements() && st.bytes() > 0);
        drop(st);
        run(&mut f, &[b"\x1b_Ga=d,d=I,i=2\x1b\\"]);
        assert_eq!(imgs.store.lock().bytes(), 0);
        assert_eq!(reply(&mut f), "", "borrar no responde");
    }

    #[test]
    fn images_follow_the_scroll_and_vanish_with_clear() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = b"$ icat\r\n".to_vec();
        s.extend(apc("a=T,f=32,s=20,v=40,i=1", &[7; 20 * 40 * 4]));
        s.extend_from_slice(b"\r\n$ ");
        let mut term = term_with(6, 20, 100, &run(&mut f, &[&s]));
        let mut st = imgs.store.lock();
        let draws = visible(&term, &mut st);
        // 2×2 celdas desde la línea 1, columna 0.
        assert_eq!(draws.len(), 2);
        assert_eq!((draws[0].x0, draws[0].y0, draws[0].x1, draws[0].y1), (0.0, 1.0, 2.0, 2.0));
        assert_eq!(draws[0].uv, [0.0, 0.0, 1.0, 0.5]);
        assert_eq!(draws[1].uv, [0.0, 0.5, 1.0, 1.0]);
        drop(st);

        // Diez líneas más: la imagen sube al historial; al subir la vista vuelve a verse.
        feed_term(&mut term, &b"x\r\n".repeat(10));
        let mut st = imgs.store.lock();
        assert!(visible(&term, &mut st).is_empty());
        term.scroll_display(alacritty_terminal::grid::Scroll::Delta(7));
        let draws = visible(&term, &mut st);
        assert_eq!(draws.iter().map(|d| d.y0).collect::<Vec<_>>(), vec![0.0, 1.0]);
        term.scroll_display(alacritty_terminal::grid::Scroll::Bottom);

        // Barrido: mientras está en el historial no se recoge.
        let later = Instant::now() + GRACE + SWEEP_EVERY;
        sweep(&term, &mut st, later);
        assert!(st.has_placements());
        drop(st);
        // clear + borrar historial: se va de la grilla y el barrido la suelta.
        feed_term(&mut term, b"\x1b[H\x1b[2J\x1b[3J");
        let mut st = imgs.store.lock();
        assert!(visible(&term, &mut st).is_empty());
        sweep(&term, &mut st, later + SWEEP_EVERY);
        assert!(!st.has_placements());
        // Con id, la imagen se queda (se puede volver a colocar).
        assert!(st.bytes() > 0);
    }

    #[test]
    fn sweep_keeps_live_placements_behind_stale_cells() {
        // A queda arriba en el historial; debajo, celdas de colocaciones ya borradas (a=d).
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let mut s = apc("a=T,f=24,s=10,v=20,i=1", &[1; 10 * 20 * 3]);
        s.extend_from_slice(b"\r\n");
        s.extend_from_slice(&b"x\r\n".repeat(20));
        for _ in 0..3 {
            s.extend(apc("a=T,f=24,s=10,v=20,i=2", &[2; 10 * 20 * 3]));
            s.extend_from_slice(b"\r\n");
        }
        s.extend_from_slice(b"\x1b_Ga=d,d=I,i=2\x1b\\");
        let term = term_with(6, 20, 100, &run(&mut f, &[&s]));
        let mut st = imgs.store.lock();
        assert_eq!(st.placements.len(), 1);
        sweep(&term, &mut st, Instant::now() + GRACE + SWEEP_EVERY);
        assert_eq!(st.placements.len(), 1, "A sigue en el historial");
    }

    #[test]
    fn decoding_happens_in_another_thread() {
        let imgs = images_with(MIB, false, false);
        let mut f = imgs.filter();
        let png = png_bytes(3, 2, png::ColorType::Rgb, &[9; 18]);
        let out = run(&mut f, &[&apc("a=T,f=100,i=6", &png)]);
        // El anclaje y el OK no esperan a la decodificación.
        assert!(String::from_utf8_lossy(&out).contains("nictalope-img:"));
        assert_eq!(reply(&mut f), "\x1b_Gi=6;OK\x1b\\");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let ready = {
                let st = imgs.store.lock();
                st.image(st.clients[&6]).is_some_and(|i| i.rgba.is_some())
            };
            if ready {
                break;
            }
            assert!(Instant::now() < deadline, "no se decodificó");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(&pixels(&imgs, 6)[..4], &[9, 9, 9, 255]);
        // Un PNG que se rompe después de la cabecera: la imagen se suelta (sin pintar basura).
        let mut bad = png_bytes(3, 2, png::ColorType::Rgb, &[9; 18]);
        bad.truncate(40);
        run(&mut f, &[&apc("a=T,f=100,i=7", &bad)]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while imgs.store.lock().clients.contains_key(&7) {
            assert!(Instant::now() < deadline, "no se soltó");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn sixel_is_decoded_and_anchored() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        // 2×12 px: con celdas de 10×20 ocupa 1×1; el cursor queda en la línea de abajo.
        let s: &[u8] = b"ab\x1bP0;1;0q\"1;1;2;12#1;2;100;0;0~~-~~\x1b\\Z";
        let mut want: Option<Vec<u8>> = None;
        for cut in [0, 3, 9, 20, s.len() - 2] {
            let imgs = images(MIB);
            let mut f = imgs.filter();
            let out = run(&mut f, &[&s[..cut], &s[cut..]]);
            assert!(want.as_ref().is_none_or(|w| *w == out), "corte en {cut}");
            want = Some(out);
        }
        let out = run(&mut f, &[s]);
        let term = term_with(5, 20, 100, &out);
        assert_eq!(uri_at(&term, 0, 2).map(|u| u.1), Some(0));
        assert_eq!(term.grid()[Line(1)][Column(2)].c, 'Z');
        let st = imgs.store.lock();
        let img = st.images.values().next().unwrap();
        assert_eq!((img.w, img.h, &img.rgba.as_deref().unwrap()[..4]), (2, 12, &[255, 0, 0, 255][..]));
    }

    fn file_reply(f: &mut Filter, ctrl: &str, path: &Path) -> String {
        run(f, &[&apc(ctrl, path.to_str().unwrap().as_bytes())]);
        reply(f)
    }

    #[test]
    fn files_only_from_the_protocol_temp_folder_by_default() {
        let tmp = std::env::temp_dir();
        let png = png_bytes(1, 1, png::ColorType::Rgba, &[1, 2, 3, 4]);
        let ok = |i: u32| format!("\x1b_Gi={i};OK\x1b\\");
        let generic = |i: u32| format!("\x1b_Gi={i};{FILE_ERROR}\x1b\\");
        let imgs = images(MIB);
        let mut f = imgs.filter();

        // Lo que usa `kitten icat`: un temporal con el nombre del protocolo. t=f no lo borra; t=t sí.
        let named = tmp.join(format!("{TEMP_MARK}-{}.png", uuid::Uuid::new_v4()));
        std::fs::write(&named, &png).unwrap();
        assert_eq!(file_reply(&mut f, "a=t,t=f,f=100,i=1", &named), ok(1));
        assert!(named.exists());
        assert_eq!(file_reply(&mut f, "a=t,t=t,f=100,i=2", &named), ok(2));
        assert!(!named.exists(), "t=t temporal se borra");

        // Fuera de eso, el mismo error exista o no el archivo (sin abrirlo).
        let real = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let missing = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("no-existe.png");
        assert_eq!(file_reply(&mut f, "a=t,t=f,f=100,i=3", &real), generic(3));
        assert_eq!(file_reply(&mut f, "a=t,t=f,f=100,i=3", &missing), generic(3));
        let plain = tmp.join(format!("nictalope-img-{}.png", uuid::Uuid::new_v4()));
        std::fs::write(&plain, &png).unwrap();
        assert_eq!(file_reply(&mut f, "a=t,t=t,f=100,i=4", &plain), generic(4));
        assert!(plain.exists(), "un temporal sin el nombre del protocolo no se toca");
        assert_eq!(file_reply(&mut f, "a=t,t=f,f=100,i=5", Path::new("rel/a.png")), generic(5));
        let dotted = tmp.join("x").join("..").join(format!("{TEMP_MARK}-y.png"));
        assert_eq!(file_reply(&mut f, "a=t,t=f,f=100,i=6", &dotted), generic(6));

        // Un t=t del protocolo que no se puede usar se borra igual (muy grande, o una carpeta).
        let big = tmp.join(format!("{TEMP_MARK}-{}.bin", uuid::Uuid::new_v4()));
        std::fs::write(&big, vec![0u8; 2000]).unwrap();
        let small = images(1000);
        let mut g = small.filter();
        assert_eq!(file_reply(&mut g, "a=t,t=t,f=32,s=1,v=1,i=7", &big), generic(7));
        assert!(!big.exists());

        #[cfg(unix)]
        {
            // Un FIFO no traba el hilo ni se lee; un enlace no se sigue.
            let fifo = tmp.join(format!("{TEMP_MARK}-{}.fifo", uuid::Uuid::new_v4()));
            let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            assert_eq!(file_reply(&mut f, "a=t,t=f,f=100,i=8", &fifo), generic(8));
            let _ = std::fs::remove_file(&fifo);
            let link = tmp.join(format!("{TEMP_MARK}-{}.png", uuid::Uuid::new_v4()));
            std::os::unix::fs::symlink(&plain, &link).unwrap();
            assert_eq!(file_reply(&mut f, "a=t,t=f,f=100,i=9", &link), generic(9));
            let _ = std::fs::remove_file(&link);
        }

        // Con `allow_files`, cualquier archivo regular (con tope, y S/O para un tramo).
        let open = images_with(MIB, true, true);
        let mut h = open.filter();
        assert_eq!(file_reply(&mut h, "a=t,t=t,f=100,i=10", &plain), ok(10));
        assert!(plain.exists(), "t=t fuera del temporal del protocolo no se borra");
        assert_eq!(file_reply(&mut h, "a=t,t=f,f=100,i=11", &tmp), generic(11));
        let raw = tmp.join(format!("nictalope-img-{}.bin", uuid::Uuid::new_v4()));
        std::fs::write(&raw, [0u8, 0, 0, 0, 7, 8, 9]).unwrap();
        assert_eq!(file_reply(&mut h, "a=t,t=f,f=24,s=1,v=1,S=3,O=4,i=12", &raw), ok(12));
        assert_eq!(pixels(&open, 12), [7, 8, 9, 255]);
        let _ = std::fs::remove_file(&plain);
        let _ = std::fs::remove_file(&raw);
    }

    #[test]
    fn replies_are_capped_and_never_half_written() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        let q = b"\x1b_Gi=31,s=1,v=1,a=q,f=24;AAAA\x1b\\".repeat(10_000);
        run(&mut f, &[&q]);
        assert!(f.replies.len() <= MAX_REPLIES);
        // Un PTY que acepta 5 bytes y después nada: la respuesta empezada se termina o se
        // descarta; lo que queda empieza en una respuesta entera.
        struct Stingy(usize);
        impl Write for Stingy {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.0 == 0 {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                let n = self.0.min(buf.len());
                self.0 -= n;
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        f.flush_replies(&mut Stingy(5));
        assert!(f.replies.starts_with(b"\x1b_G"));
        let before = f.replies.len();
        f.flush_replies(&mut Stingy(0));
        assert_eq!(f.replies.len(), before, "sin lugar no se escribe nada");
    }

    #[test]
    fn garbage_and_giant_sizes_do_not_blow_up() {
        let imgs = images(MIB);
        let mut f = imgs.filter();
        // Tamaños gigantes declarados, base64 roto, órdenes vacías.
        run(&mut f, &[b"\x1b_Ga=T,f=32,s=4294967295,v=4294967295,i=1;AAAA\x1b\\"]);
        assert!(reply(&mut f).contains("EINVAL:bad image size"));
        run(&mut f, &[b"\x1b_Ga=T,f=32,s=1000,v=1000,i=2;AAAA\x1b\\"]);
        assert!(reply(&mut f).contains("EFBIG"));
        run(&mut f, &[b"\x1b_Ga=q,f=32,s=1,v=1,i=3;!!!\x1b\\", b"\x1b_G\x1b\\", b"\x1b_G;\x1b\\", b"\x1b_G,,,=,a\x1b\\"]);
        assert!(reply(&mut f).contains("bad base64"));
        // Un APC enorme sin terminar no crece sin fin: al terminar, EFBIG.
        let mut s = b"\x1b_Ga=T,f=100,i=4;".to_vec();
        s.extend(std::iter::repeat_n(b'A', 3 * MIB));
        run(&mut f, &[&s]);
        assert!(f.apc.len() <= f.payload_cap());
        run(&mut f, &[b"\x1b\\ok"]);
        assert!(reply(&mut f).contains("i=4;EFBIG"));
        // CAN corta la secuencia; lo que sigue se ve.
        assert_eq!(run(&mut f, &[b"\x1b_Ga=T;AAAA\x18hola"]), b"hola");
        // Bytes al azar (deterministas) no hacen pánico.
        let mut x = 0x2545_f491_u32;
        let noise: Vec<u8> = (0..200_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                [0x1b, b'_', b'G', b'P', b'q', b'\\', b';', b'=', b'a', b'T', b'#', b'~', b'-', b'!', b'['][(x % 15) as usize]
                    .wrapping_add(if x.is_multiple_of(31) { (x >> 8) as u8 } else { 0 })
            })
            .collect();
        for c in noise.chunks(97) {
            let mut out = Vec::new();
            f.feed(c, &mut out);
        }
        // Una imagen enorme de verdad (sixel ancho) queda dentro del tope.
        let mut sx = b"\x1bPq".to_vec();
        sx.extend_from_slice(&b"!9999~-".repeat(200));
        sx.extend_from_slice(b"\x1b\\");
        run(&mut f, &[&sx]);
        assert!(imgs.store.lock().bytes() <= MIB);
    }

    #[test]
    fn helpers() {
        assert_eq!(parse_uri("nictalope-img:12/3"), Some((12, 3)));
        assert_eq!(parse_uri("nictalope-img:x/3"), None);
        assert_eq!(parse_uri("nictalope:prompt"), None);
        assert!(is_ours("nictalope-img:1/0") && !is_ours("https://x"));
        assert_eq!(device_attributes("\x1b[?6c".into(), true), "\x1b[?62;4;22c");
        assert_eq!(device_attributes("\x1b[?6c".into(), false), "\x1b[?6c");
        assert_eq!(device_attributes("\x1b[>0;2600;1c".into(), true), "\x1b[>0;2600;1c");
        let (w, h, px) = fit(4, 2, &[1; 32], 2).unwrap();
        assert_eq!((w, h, px.len()), (2, 1, 8));
        assert_eq!(fit(2, 2, &[3; 16], 8), None, "si cabe no se copia");
        let g = Geometry::default();
        assert_eq!(g.cell(), (8.0, 16.0));
        g.set((9.5, 19.0), 120, 40);
        assert_eq!((g.cell(), g.cols(), g.rows()), ((9.5, 19.0), 120, 40));
        assert_eq!(ImagesConfig::default().max_bytes(), 64 << 20);
        assert!(!ImagesConfig::default().allow_files);
        assert!(path_allowed(&std::env::temp_dir().join(format!("{TEMP_MARK}-a")), false));
        assert!(!path_allowed(&std::env::temp_dir().join("otro"), false));
        assert!(!path_allowed(Path::new("/proc/self/mem"), true));
        assert!(path_allowed(Path::new("/dev/shm/x"), true) || cfg!(windows));
    }
}
