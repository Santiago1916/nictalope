//! Mascotas: pixel art que vive en el sidebar (o sobre el terminal) y reacciona a los agentes.
//! Duerme si no pasa nada, camina mientras un agente trabaja, pregunta cuando uno te espera
//! y celebra cuando uno termina. Se pueden dibujar mascotas propias en `[[pet.custom]]`.
//!
//! Las integradas viven en `assets/pets/<nombre>.toml`:
//!
//! - `name`, `frame` (24 filas de 24 letras, mirando a la derecha, `.` transparente) y `[colors]`
//!   (una letra → `#rrggbb`).
//! - Parches que se pintan encima desde la fila `at` (en sus filas, un espacio deja el pixel de
//!   abajo y un `.` lo borra): `[blink]` (ojos cerrados), `[yawn]` (bostezo, también con los ojos
//!   cerrados), cuatro `[[walk]]` (el ciclo de pasos, solo las patas) y de dos a cuatro `[[part]]`
//!   (el gesto de la especie: la cola, las orejas, las alas).
//! - `part_mode = "fidget"` (el gesto de a ratos) o `"loop"` (todo el tiempo), `part_fps`, y
//!   `floats = true` para las que vuelan o flotan (sin pasos).
//!
//! Los ojos siguen al cursor: `E` es el blanco, `P` la pupila y `H` su brillo, y la pupila se corre
//! un pixel si cabe entera en el blanco. `scripts/pet-preview.py` valida un archivo y dibuja cada
//! pose; el test `every_sprite_file_follows_the_format` exige lo mismo.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::PI;
use std::sync::OnceLock;

use eframe::egui;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, pos2, vec2};
use serde::Deserialize;

use crate::config::{CustomPet, hex};
use crate::i18n::tf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Sleeping,
    Idle,
    Working,
    /// Un agente terminó su turno y espera tu próximo mensaje.
    Waiting,
    /// Un agente pide permiso: se despierta, tiembla y muestra un «!».
    Asking,
    /// Un agente parece trabado: camina nerviosa, con una gota de sudor.
    Worried,
    Done,
}

/// Un dibujo: filas de letras, `.` transparente.
type Grid = Vec<Vec<char>>;

/// Un parche sobre el dibujo, desde la fila `at`: un espacio deja el pixel de abajo, un `.` lo
/// borra y cualquier otra letra lo pinta.
#[derive(Clone, Debug, Default, PartialEq)]
struct Patch {
    at: usize,
    rows: Grid,
}

impl Patch {
    fn parse(at: usize, text: &str) -> Self {
        Self { at, rows: lines(text) }
    }

    fn apply(&self, g: &mut Grid) {
        for (k, row) in self.rows.iter().enumerate() {
            let Some(dst) = g.get_mut(self.at + k) else { break };
            for (c, ch) in row.iter().enumerate() {
                if *ch != ' '
                    && let Some(d) = dst.get_mut(c)
                {
                    *d = *ch;
                }
            }
        }
    }
}

/// Las filas de un bloque de texto, sin las vacías del final.
fn lines(text: &str) -> Grid {
    let mut rows: Grid = text.lines().map(|l| l.trim_end_matches('\r').chars().collect()).collect();
    while rows.last().is_some_and(|r| r.iter().all(|c| *c == ' ')) {
        rows.pop();
    }
    rows
}

/// Cómo se mueve la parte que distingue a cada especie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartMode {
    /// Un gesto cada tantos segundos (mover la cola, una oreja).
    #[default]
    Fidget,
    /// Todo el tiempo (las alas de la abeja, el borde del fantasma).
    Loop,
}

#[derive(Clone)]
pub struct Species {
    pub name: String,
    frame: Grid,
    blink: Patch,
    yawn: Option<Patch>,
    walk: Vec<Patch>,
    part: Vec<Patch>,
    part_mode: PartMode,
    part_fps: f32,
    colors: HashMap<char, Color32>,
    /// Vuela o flota (fantasma, abeja): no camina y su sombra queda lejos.
    floats: bool,
    /// Pixeles del dibujo por unidad de escala (ver [`res_for`]).
    res: f32,
    /// Los ojos siguen al cursor (las integradas; en las propias, `E`/`P` pueden ser otra cosa).
    eyes: bool,
}

/// Un archivo de `assets/pets`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpriteFile {
    name: String,
    #[serde(default)]
    floats: bool,
    #[serde(default)]
    part_mode: PartMode,
    #[serde(default = "default_part_fps")]
    part_fps: f32,
    frame: String,
    colors: BTreeMap<String, String>,
    blink: PatchFile,
    yawn: Option<PatchFile>,
    #[serde(default)]
    walk: Vec<PatchFile>,
    #[serde(default)]
    part: Vec<PatchFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchFile {
    at: usize,
    rows: String,
}

fn default_part_fps() -> f32 {
    8.0
}

/// Cuántos pixeles del dibujo van por unidad de escala: hasta 16 de alto, uno; las de 24×24 miden
/// 16 unidades (un tercio más que las de 12×12) con pixeles de 2 puntos a la escala de fábrica.
fn res_for(rows: usize) -> f32 {
    (rows as f32 / 16.0).max(1.0)
}

impl Species {
    fn from_toml(text: &str) -> Result<Self, String> {
        let f: SpriteFile = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut colors = HashMap::new();
        for (k, v) in &f.colors {
            let mut it = k.chars();
            let (Some(c), None) = (it.next(), it.next()) else {
                return Err(format!("{}: el color «{k}» debe ser una sola letra", f.name));
            };
            colors.insert(c, hex(v));
        }
        let frame = lines(&f.frame);
        if frame.is_empty() {
            return Err(format!("{}: falta el dibujo", f.name));
        }
        let patch = |p: &PatchFile| Patch::parse(p.at, &p.rows);
        Ok(Self {
            res: res_for(frame.len()),
            frame,
            blink: patch(&f.blink),
            yawn: f.yawn.as_ref().map(patch),
            walk: f.walk.iter().map(patch).collect(),
            part: f.part.iter().map(patch).collect(),
            part_mode: f.part_mode,
            part_fps: f.part_fps.clamp(1.0, 30.0),
            colors,
            floats: f.floats,
            eyes: true,
            name: f.name,
        })
    }

    pub fn from_custom(c: &CustomPet) -> Option<Self> {
        if c.frame.is_empty() {
            return None;
        }
        let frame: Grid = c.frame.iter().map(|r| r.chars().collect()).collect();
        // El parpadeo propio es el dibujo entero con los ojos cerrados: un parche desde la fila 0.
        let blink = c.blink.as_ref().map(|b| Patch { at: 0, rows: b.iter().map(|r| r.chars().collect()).collect() });
        let colors = c.colors.iter().filter_map(|(k, v)| Some((k.chars().next()?, hex(v)))).collect();
        Some(Self {
            name: c.name.clone(),
            res: res_for(frame.len()),
            frame,
            blink: blink.unwrap_or_default(),
            yawn: None,
            walk: Vec::new(),
            part: Vec::new(),
            part_mode: PartMode::Fidget,
            part_fps: default_part_fps(),
            colors,
            floats: false,
            eyes: false,
        })
    }

    fn cols(&self) -> usize {
        self.frame.iter().map(|r| r.len()).max().unwrap_or(0)
    }

    fn rows(&self) -> usize {
        self.frame.len()
    }

    /// Ancho en unidades de escala (un dibujo de 24 pixeles mide 16).
    fn width(&self) -> f32 {
        self.cols() as f32 / self.res
    }

    /// Alto en unidades de escala.
    fn height(&self) -> f32 {
        self.rows() as f32 / self.res
    }

    /// Tamaño en puntos con `scale` puntos por unidad.
    pub fn size(&self, scale: f32) -> egui::Vec2 {
        vec2(self.width() * scale, self.height() * scale)
    }

    /// La mascota quieta con los ojos abiertos como pixeles: ancho, alto y el color de cada uno, fila
    /// por fila (`None` es transparente). Para dibujarla fuera de egui (la miniatura de los avisos).
    pub fn still_pixels(&self) -> (usize, usize, Vec<Option<Color32>>) {
        let grid = self.compose(Pose::default());
        let (w, h) = (self.cols(), grid.len());
        let px =
            grid.iter().flat_map(|row| (0..w).map(move |c| row.get(c).and_then(|ch| self.colors.get(ch)).copied())).collect();
        (w, h, px)
    }

    /// Pinta la mascota quieta, con los ojos abiertos (para la tarjeta de compartir).
    pub fn paint_still(&self, painter: &Painter, origin: egui::Pos2, scale: f32) {
        self.paint_pose(painter, origin, scale, false);
    }

    /// Pinta la mascota quieta con los ojos abiertos o cerrados (el parpadeo de la bienvenida).
    pub fn paint_pose(&self, painter: &Painter, origin: egui::Pos2, scale: f32, eyes_closed: bool) {
        let px = scale / self.res;
        let grid = self.compose(Pose { eyes_closed, ..Pose::default() });
        self.paint_grid(painter, &grid, origin, px, px, false);
    }

    /// El dibujo de un cuadro: los pasos, el gesto, la mirada y los ojos cerrados o el bostezo.
    fn compose(&self, pose: Pose) -> Grid {
        let mut g = self.frame.clone();
        match pose.walk {
            Some(i) if !self.walk.is_empty() => self.walk[i % self.walk.len()].apply(&mut g),
            // Sin pasos dibujados (las propias): la fila de las patas se corre un pixel cada dos.
            Some(i) if !self.floats && i % 2 == 1 => {
                if let Some(last) = g.last_mut() {
                    last.insert(0, '.');
                    last.pop();
                }
            }
            _ => {}
        }
        if let Some(i) = pose.part
            && !self.part.is_empty()
        {
            self.part[i % self.part.len()].apply(&mut g);
        }
        match (&self.yawn, pose.yawn) {
            (Some(y), true) => y.apply(&mut g),
            (None, true) => self.blink.apply(&mut g),
            _ if pose.eyes_closed => self.blink.apply(&mut g),
            _ if self.eyes && pose.look != (0, 0) => look_at(&mut g, pose.look),
            _ => {}
        }
        g
    }

    /// Pinta `grid` con pixeles de `pw`×`ph` desde `origin`; `mirror` lo da vuelta (mira a la
    /// izquierda). Junta los pixeles seguidos del mismo color de cada fila en un solo rectángulo.
    fn paint_grid(&self, painter: &Painter, grid: &Grid, origin: Pos2, pw: f32, ph: f32, mirror: bool) {
        let w = self.cols();
        for (row, line) in grid.iter().enumerate() {
            let y = origin.y + row as f32 * ph;
            let mut run: Option<(usize, Color32)> = None;
            for sc in 0..=w {
                let color = if sc < w {
                    let c = if mirror { w - 1 - sc } else { sc };
                    line.get(c).and_then(|ch| self.colors.get(ch)).copied()
                } else {
                    None
                };
                if let Some((start, rc)) = run
                    && color != Some(rc)
                {
                    // Un pelo más grande que el pixel: sin rendijas entre pixeles a escalas fraccionarias.
                    let r = Rect::from_min_size(
                        pos2(origin.x + start as f32 * pw, y),
                        vec2((sc - start) as f32 * pw + 0.35, ph + 0.35),
                    );
                    painter.rect_filled(r, 0.0, rc);
                    run = None;
                }
                if run.is_none() {
                    run = color.map(|c| (sc, c));
                }
            }
        }
    }
}

/// El blanco del ojo, y la pupila con su brillo (se mueven juntos).
const WHITE: char = 'E';

fn is_pupil(c: char) -> bool {
    c == 'P' || c == 'H'
}

/// Corre cada pupila (`P` con su brillo `H`) un pixel hacia `(dx, dy)` si cabe entera en el
/// blanco; si no, prueba solo en x, solo en y, o la deja donde está.
fn look_at(g: &mut Grid, (dx, dy): (i32, i32)) {
    let orig = g.clone();
    let at = |y: i32, x: i32| -> Option<char> { orig.get(usize::try_from(y).ok()?)?.get(usize::try_from(x).ok()?).copied() };
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    for (y, row) in orig.iter().enumerate() {
        for (x, &c) in row.iter().enumerate() {
            let start = (y as i32, x as i32);
            if !is_pupil(c) || !seen.insert(start) {
                continue;
            }
            let mut blob = Vec::new();
            let mut stack = vec![start];
            while let Some((cy, cx)) = stack.pop() {
                blob.push((cy, cx));
                for n in [(cy + 1, cx), (cy - 1, cx), (cy, cx + 1), (cy, cx - 1)] {
                    if at(n.0, n.1).is_some_and(is_pupil) && seen.insert(n) {
                        stack.push(n);
                    }
                }
            }
            let fits =
                |sy: i32, sx: i32| blob.iter().all(|&(cy, cx)| at(cy + sy, cx + sx).is_some_and(|c| c == WHITE || is_pupil(c)));
            let (sy, sx) = [(dy, dx), (0, dx), (dy, 0)].into_iter().find(|&(a, b)| fits(a, b)).unwrap_or((0, 0));
            for &(cy, cx) in &blob {
                g[cy as usize][cx as usize] = WHITE;
            }
            for &(cy, cx) in &blob {
                g[(cy + sy) as usize][(cx + sx) as usize] = orig[cy as usize][cx as usize];
            }
        }
    }
}

pub const BUILTIN: &[&str] = &[
    "buho", "gato", "zorro", "fantasma", "robot", "perro", "pinguino", "rana", "pulpo", "capibara", "ajolote", "mapache",
    "dragon", "conejo", "panda", "tortuga", "abeja",
];

/// Los dibujos integrados, en el orden de [`BUILTIN`].
const SPRITES: &[&str] = &[
    include_str!("../assets/pets/buho.toml"),
    include_str!("../assets/pets/gato.toml"),
    include_str!("../assets/pets/zorro.toml"),
    include_str!("../assets/pets/fantasma.toml"),
    include_str!("../assets/pets/robot.toml"),
    include_str!("../assets/pets/perro.toml"),
    include_str!("../assets/pets/pinguino.toml"),
    include_str!("../assets/pets/rana.toml"),
    include_str!("../assets/pets/pulpo.toml"),
    include_str!("../assets/pets/capibara.toml"),
    include_str!("../assets/pets/ajolote.toml"),
    include_str!("../assets/pets/mapache.toml"),
    include_str!("../assets/pets/dragon.toml"),
    include_str!("../assets/pets/conejo.toml"),
    include_str!("../assets/pets/panda.toml"),
    include_str!("../assets/pets/tortuga.toml"),
    include_str!("../assets/pets/abeja.toml"),
];

/// Los dibujos integrados ya leídos (una sola vez). Uno con errores se salta; los tests lo atajan.
fn builtins() -> &'static [Species] {
    static ALL: OnceLock<Vec<Species>> = OnceLock::new();
    ALL.get_or_init(|| SPRITES.iter().filter_map(|text| Species::from_toml(text).ok()).collect())
}

/// Lo que dice cada especie al tocarla (con `{s}`, el resumen de las sesiones). Las propias hablan sin voz.
fn voice_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "buho" => "pet.say.buho",
        "gato" => "pet.say.gato",
        "zorro" => "pet.say.zorro",
        "fantasma" => "pet.say.fantasma",
        "robot" => "pet.say.robot",
        "perro" => "pet.say.perro",
        "pinguino" => "pet.say.pinguino",
        "rana" => "pet.say.rana",
        "pulpo" => "pet.say.pulpo",
        "capibara" => "pet.say.capibara",
        "ajolote" => "pet.say.ajolote",
        "mapache" => "pet.say.mapache",
        "dragon" => "pet.say.dragon",
        "conejo" => "pet.say.conejo",
        "panda" => "pet.say.panda",
        "tortuga" => "pet.say.tortuga",
        "abeja" => "pet.say.abeja",
        _ => return None,
    })
}

pub fn builtin(name: &str) -> Option<Species> {
    builtins().iter().find(|s| s.name == name).cloned()
}

/// Qué se pinta en un cuadro.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pose {
    eyes_closed: bool,
    yawn: bool,
    /// Paso del ciclo de caminata (0..4).
    walk: Option<usize>,
    /// Cuadro del gesto de la especie.
    part: Option<usize>,
    /// Adónde miran las pupilas (-1, 0 o 1 en x e y), con el dibujo mirando a la derecha.
    look: (i32, i32),
}

/// Lo que la mascota percibe de la ventana en este cuadro.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cues {
    /// Adónde mirar: la sesión que pide permiso, o el cursor.
    pub gaze: Option<Pos2>,
    /// El cursor, si está sobre la ventana (pasarlo de un lado a otro encima la acaricia).
    pub pointer: Option<Pos2>,
}

/// Un cuadro ya calculado: el dibujo y cómo se deforma y se mueve.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    pose: Pose,
    /// Estirada (x) y aplastada (y), alrededor de los pies.
    sx: f32,
    sy: f32,
    /// Desplazamiento vertical en medias unidades (negativo: arriba).
    dy: f32,
    /// Altura del salto (0..4), para achicar la sombra.
    lift: f32,
    /// Temblor horizontal, en unidades.
    shake: f32,
}

/// Una mascota viva: posición, dirección y lo que está haciendo.
pub struct Pet {
    pub species: Species,
    /// Posición en el carril (0..1), velocidad (carriles por segundo, con signo) y adónde va.
    x: f32,
    vel: f32,
    dir: f32,
    target: f32,
    /// Pixeles del dibujo recorridos: marca el paso del ciclo de caminata.
    stride: f32,
    /// En reposo se para un rato antes de elegir otro destino (y mira para los dos lados).
    rest_until: f64,
    next_glance: f64,
    next_blink: f64,
    blink_until: f64,
    jump_from: Option<f64>,
    /// Cuándo tocó el suelo después de un salto (para aplastarse un instante).
    land_at: Option<f64>,
    confetti_from: Option<f64>,
    /// Cuándo se dio vuelta (se afina un instante, como girando).
    turn_at: Option<f64>,
    /// Se está durmiendo (bosteza y se echa) o despertando (se levanta, bosteza y se estira).
    settle_from: Option<f64>,
    wake_from: Option<f64>,
    /// El gesto de la especie en curso, y cuándo toca el próximo.
    part_from: Option<f64>,
    next_fidget: f64,
    /// Caricias: cuánto se movió el cursor encima, y los corazones que suelta.
    rub: f32,
    last_pointer: Option<Pos2>,
    hearts_from: Option<f64>,
    /// Dónde quedó pintada en el cuadro anterior (para la mirada y las caricias).
    last_body: Rect,
    bubble: Option<Bubble>,
    rng: u64,
    last_time: f64,
    last_mood: Mood,
}

/// Un globo de diálogo.
struct Bubble {
    text: String,
    tone: Tone,
    from: f64,
    until: f64,
}

/// Cuánto dura un salto (cada uno, si son varios).
const JUMP: f32 = 0.45;
/// Cuánto dura el confeti de una tarea terminada.
const CONFETTI: f64 = 1.6;
/// Dormirse: bosteza (hasta [`YAWN`]) y se echa (hasta `SETTLE`).
const SETTLE: f32 = 1.5;
const YAWN: f32 = 0.6;
/// Despertarse: se levanta (hasta [`RISE`]), bosteza y se estira (hasta `WAKE`).
const WAKE: f32 = 1.3;
const RISE: f32 = 0.5;
/// Lo que duran los corazones de una caricia y el giro al darse vuelta.
const HEARTS: f64 = 1.4;
const TURN: f64 = 0.12;
/// Cuánto hay que mover el cursor encima (en puntos) para que cuente como caricia.
const RUB: f32 = 90.0;

/// Suave al empezar y al terminar (0..1 → 0..1).
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// La dirección (-1, 0 o 1 en x e y) de un vector, con diagonales.
fn octant(v: egui::Vec2) -> (i32, i32) {
    if v.length() < 6.0 {
        return (0, 0);
    }
    let n = v.normalized();
    let q = |a: f32| {
        if a > 0.38 {
            1
        } else if a < -0.38 {
            -1
        } else {
            0
        }
    };
    (q(n.x), q(n.y))
}

impl Pet {
    pub fn new(species: Species, seed: u64) -> Self {
        Self {
            species,
            x: 0.2 + (seed % 5) as f32 * 0.15,
            vel: 0.0,
            dir: 1.0,
            target: 0.5,
            stride: 0.0,
            rest_until: 0.0,
            next_glance: 3.0,
            next_blink: 2.0,
            blink_until: 0.0,
            jump_from: None,
            land_at: None,
            confetti_from: None,
            turn_at: None,
            settle_from: None,
            wake_from: None,
            part_from: None,
            next_fidget: 2.0 + (seed % 3) as f64,
            rub: 0.0,
            last_pointer: None,
            hearts_from: None,
            last_body: Rect::NOTHING,
            bubble: None,
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            last_time: 0.0,
            last_mood: Mood::Idle,
        }
    }

    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % 10_000) as f32 / 10_000.0
    }

    /// Muestra `text` en un globo, con la voz de su especie si tiene una (al tocarla).
    pub fn say(&mut self, text: String, now: f64) {
        let text = match voice_key(&self.species.name) {
            Some(k) => tf(k, &[("s", &text)]),
            None => text,
        };
        self.show(text, Tone::Chat, now);
        self.jump_from = Some(now);
    }

    /// Avisa algo que pasó (un agente pide permiso, terminó, se trabó), sin la voz de la especie.
    pub fn announce(&mut self, tone: Tone, text: String, now: f64) {
        if tone != Tone::Chat {
            self.jump_from = Some(now);
        }
        self.show(text, tone, now);
    }

    fn show(&mut self, text: String, tone: Tone, now: f64) {
        // Lo suficiente para leerlo: más largo el texto, más tiempo (y un aviso, más todavía).
        let (min, max) = if tone == Tone::Alert { (6.0, 9.0) } else { (3.0, 7.0) };
        let secs = (2.5 + text.chars().count() as f64 * 0.05).clamp(min, max);
        self.bubble = Some(Bubble { text, tone, from: now, until: now + secs });
    }

    /// ¿Tiene un globo a la vista?
    pub fn is_talking(&self, now: f64) -> bool {
        self.bubble.as_ref().is_some_and(|b| now < b.until)
    }

    pub fn size(&self, scale: f32) -> egui::Vec2 {
        self.species.size(scale)
    }

    /// Dónde quedó pintada en el último cuadro (para el clic y el menú).
    pub fn body(&self) -> Rect {
        self.last_body
    }

    /// ¿Tiene un salto, un globo, confeti, un gesto o una transición que requiera cuadros inmediatos?
    pub fn is_active_fx(&self, now: f64) -> bool {
        self.jump_from.is_some()
            || self.land_at.is_some_and(|t| now - t < 0.2)
            || self.confetti_from.is_some_and(|t| now - t < CONFETTI)
            || self.is_talking(now)
            || self.wake_from.is_some()
            || self.settle_from.is_some_and(|t| now - t < SETTLE as f64)
            || self.hearts_from.is_some_and(|t| now - t < HEARTS)
            || self.part_from.is_some()
            || self.turn_at.is_some_and(|t| now - t < TURN)
    }

    /// Avanza la animación: dónde está, hacia dónde mira y en qué pose (sin pintar nada).
    /// `span` es el ancho por el que camina, en puntos.
    fn step(&mut self, span: f32, scale: f32, mood: Mood, now: f64, cues: &Cues) -> Frame {
        let dt = (now - self.last_time).clamp(0.0, 0.25) as f32;
        self.last_time = now;
        if mood != self.last_mood {
            match mood {
                Mood::Done => {
                    self.jump_from = Some(now);
                    self.confetti_from = Some(now);
                }
                Mood::Asking => self.jump_from = Some(now),
                _ => {}
            }
            if mood == Mood::Sleeping {
                self.settle_from = Some(now);
                self.wake_from = None;
            } else {
                self.settle_from = None;
                // Un pedido de permiso o una tarea terminada la despiertan de un salto, sin bostezo.
                if self.last_mood == Mood::Sleeping && !matches!(mood, Mood::Asking | Mood::Done) {
                    self.wake_from = Some(now);
                }
            }
        }
        self.last_mood = mood;
        let waking = self.wake_from.map(|t| (now - t) as f32);
        if waking.is_some_and(|t| t >= WAKE) {
            self.wake_from = None;
        }
        let waking = waking.filter(|t| *t < WAKE);
        let settling = self.settle_from.map(|t| (now - t) as f32);
        // Echada: 1 dormida, 0 de pie.
        let lie = match (mood, settling, waking) {
            (Mood::Sleeping, Some(t), _) => ease((t - YAWN) / (SETTLE - YAWN)),
            (Mood::Sleeping, None, _) => 1.0,
            (_, _, Some(t)) => 1.0 - ease(t / RISE),
            _ => 0.0,
        };
        let yawning = settling.is_some_and(|t| mood == Mood::Sleeping && t < YAWN)
            || waking.is_some_and(|t| (RISE..WAKE - 0.15).contains(&t));

        // Caminar: rápido trabajando, nervioso si algo se trabó, de paseo (con pausas) en reposo.
        // Acelera al salir y frena al llegar, en vez de ir siempre a la misma velocidad.
        let speed = if waking.is_some() {
            0.0
        } else {
            match mood {
                Mood::Working => 0.35,
                Mood::Worried => 0.18,
                Mood::Idle => 0.07,
                _ => 0.0,
            }
        };
        let resting = mood == Mood::Idle && now < self.rest_until;
        let mut desired = 0.0;
        if speed > 0.0 && !resting {
            let d = self.target - self.x;
            if d.abs() < 0.02 {
                self.target = self.rand();
                if mood == Mood::Idle {
                    self.rest_until = now + 2.0 + self.rand() as f64 * 4.0;
                }
            } else {
                desired = d.signum() * speed * (d.abs() / 0.08).clamp(0.35, 1.0);
            }
        }
        self.vel += (desired - self.vel) * (1.0 - (-dt * 5.0).exp());
        let factor = (60.0 / span.max(60.0)) * 4.0;
        let moved = self.vel * dt * factor;
        self.x = (self.x + moved).clamp(0.0, 1.0);
        let px = scale / self.species.res;
        self.stride += moved.abs() * span / px.max(0.1);
        // Sigue dando pasos mientras frena (aunque ya no tenga adónde ir): no se desliza.
        let moving = self.vel.abs() > 0.012;
        if moving && self.vel.signum() != self.dir {
            self.dir = self.vel.signum();
            self.turn_at = Some(now);
        }
        // Parada, mira para un lado y para el otro.
        if !moving && waking.is_none() && matches!(mood, Mood::Idle | Mood::Waiting) && now > self.next_glance {
            self.dir = -self.dir;
            self.turn_at = Some(now);
            self.next_glance = now + 1.5 + self.rand() as f64 * 3.0;
        }

        // Parpadeo cada pocos segundos; dormida, ojos cerrados.
        if now > self.next_blink {
            self.blink_until = now + 0.14;
            self.next_blink = now + 2.5 + self.rand() as f64 * 3.5;
        }

        // Caricias: el cursor yendo y viniendo encima.
        match cues.pointer {
            Some(p) if self.last_body.expand(6.0).contains(p) => {
                if let Some(lp) = self.last_pointer {
                    self.rub += (p - lp).length();
                }
                self.last_pointer = Some(p);
            }
            _ => self.last_pointer = None,
        }
        self.rub *= (-dt * 1.2).exp();
        if self.rub > RUB && mood != Mood::Sleeping {
            self.rub = 0.0;
            self.hearts_from = Some(now);
            self.part_from.get_or_insert(now);
        }
        let petted = self.hearts_from.is_some_and(|t| now - t < HEARTS);

        // El gesto de la especie: de a ratos, o todo el tiempo (alas, borde del fantasma).
        let n = self.species.part.len();
        let fps = self.species.part_fps as f64;
        let part = match self.species.part_mode {
            _ if n == 0 => None,
            PartMode::Loop => {
                let pace = match mood {
                    Mood::Sleeping if self.species.floats => 0.35,
                    Mood::Sleeping => 0.0,
                    Mood::Working | Mood::Asking | Mood::Done => 1.4,
                    _ => 1.0,
                };
                (pace > 0.0).then(|| ((now * fps * pace) as usize) % n)
            }
            PartMode::Fidget => {
                if self.part_from.is_none() && mood != Mood::Sleeping && waking.is_none() && now >= self.next_fidget {
                    self.part_from = Some(now);
                }
                let i = self.part_from.map(|t0| ((now - t0) * fps) as usize);
                match i {
                    Some(i) if i < n => Some(i),
                    Some(_) => {
                        self.part_from = None;
                        // Contenta repite el gesto enseguida (el perro mueve la cola sin parar).
                        let (lo, span) = match mood {
                            Mood::Done | Mood::Asking => (0.2, 0.6),
                            Mood::Working => (1.5, 2.5),
                            _ => (3.0, 5.0),
                        };
                        self.next_fidget = now + lo + self.rand() as f64 * span;
                        None
                    }
                    None => None,
                }
            }
        };

        // Mirada: a la sesión que la necesita o al cursor; si no, hacia donde camina.
        let eye = pos2(self.last_body.center().x, self.last_body.top() + self.last_body.height() * 0.4);
        let screen = match cues.gaze {
            Some(t) if self.last_body.is_positive() => octant(t - eye),
            _ if moving => (self.dir as i32, 0),
            _ => (0, 0),
        };
        let look = (if self.dir < 0.0 { -screen.0 } else { screen.0 }, screen.1);

        let pose = Pose {
            eyes_closed: mood == Mood::Sleeping || now < self.blink_until || petted || waking.is_some_and(|t| t < RISE),
            yawn: yawning && self.species.yawn.is_some(),
            walk: (moving && !self.species.floats).then(|| ((self.stride / 5.0) as usize) % 4),
            part,
            look,
        };

        // Respira: se infla y se desinfla (más hondo dormida), anclada en los pies.
        let floats = self.species.floats;
        let breath = if mood == Mood::Sleeping { (now * 1.3).sin() as f32 * 0.035 } else { (now * 2.1).sin() as f32 * 0.018 };
        let (mut sx, mut sy) = (1.0 - breath * 0.5, 1.0 + breath);
        let mut dy = 0.0;
        if floats {
            dy += ((now * 2.4).sin() * 1.6) as f32 - 2.5 + lie * 2.0;
        } else if moving {
            // Sube y baja dos veces por ciclo de pasos.
            dy -= (self.stride / 10.0 * PI).sin().abs() * 1.2;
        }
        // Echada: más ancha y más baja.
        let flat = if floats { 0.5 } else { 1.0 };
        sx *= 1.0 + 0.07 * lie * flat;
        sy *= 1.0 - 0.13 * lie * flat;
        // Al despertar, se estira.
        if let Some(t) = waking.filter(|t| *t > RISE) {
            let s = (PI * ((t - RISE) / (WAKE - RISE)).clamp(0.0, 1.0)).sin();
            sx *= 1.0 + 0.12 * s;
            sy *= 1.0 - 0.09 * s;
        }
        // Salto: estirada mientras sube; aplastada un instante al aterrizar.
        let mut lift = 0.0;
        if let Some(t0) = self.jump_from {
            let t = (now - t0) as f32;
            let jumps = if mood == Mood::Done { 3.0 } else { 1.0 };
            if t < JUMP * jumps {
                let phase = (t % JUMP) / JUMP;
                lift = 4.0 * (1.0 - (2.0 * phase - 1.0).powi(2));
                dy -= lift * 2.0;
                if phase < 0.5 {
                    sx *= 0.94;
                    sy *= 1.07;
                }
            } else {
                self.jump_from = None;
                self.land_at = Some(now);
            }
        }
        if let Some(t) = self.land_at.filter(|t| now - t < 0.14) {
            let k = 1.0 - ((now - t) / 0.14) as f32;
            sx *= 1.0 + 0.14 * k;
            sy *= 1.0 - 0.12 * k;
        }
        // Al darse vuelta se afina un instante, como si girara.
        if let Some(t) = self.turn_at.filter(|t| now - t < TURN) {
            sx *= 1.0 - 0.35 * (1.0 - ((now - t) / TURN) as f32);
        }
        // Acariciada: rebota contenta.
        if petted {
            sy *= 1.0 + ((now * 9.0).sin().abs() * 0.04) as f32;
        }
        // Pidiendo permiso: tiembla en ráfagas cortas, para llamar la atención sin marear.
        let shake = if mood == Mood::Asking && (now % 1.6) < 0.45 { ((now * 38.0).sin() * 0.6) as f32 } else { 0.0 };
        Frame { pose, sx, sy, dy, lift, shake }
    }

    /// Avanza la animación y la pinta dentro de `lane` (su carril); el globo va en `overlay` (una
    /// capa por encima, para que no lo tape lo que se dibuje después) y puede usar todo `bounds`.
    /// Devuelve el rect de la mascota (para el clic).
    #[allow(clippy::too_many_arguments)]
    pub fn update_and_paint(
        &mut self,
        painter: &Painter,
        overlay: &Painter,
        lane: Rect,
        bounds: Rect,
        scale: f32,
        mood: Mood,
        now: f64,
        look: &Look,
        cues: &Cues,
    ) -> Rect {
        let size = self.size(scale);
        let span = (lane.width() - size.x).max(1.0);
        let f = self.step(span, scale, mood, now, cues);
        let floats = self.species.floats;

        let base_x = lane.left() + self.x * span + f.shake * scale;
        let ground = lane.bottom();

        // Sombra en el suelo: más chica cuanto más alto está.
        let air = (f.lift / 4.0).clamp(0.0, 1.0) * 0.45 + if floats { 0.35 } else { 0.0 };
        let shadow = if look.dark { Color32::from_black_alpha(90) } else { Color32::from_black_alpha(38) };
        painter.add(egui::Shape::ellipse_filled(
            pos2(base_x + size.x / 2.0, ground - scale * 0.2),
            vec2(size.x * 0.36 * (1.0 - air) * f.sx, scale * 0.75 * (1.0 - air * 0.5)),
            shadow.gamma_multiply(1.0 - air * 0.6),
        ));

        let px = scale / self.species.res;
        let (pw, ph) = (px * f.sx, px * f.sy);
        let (w, h) = (self.species.cols() as f32, self.species.rows() as f32);
        let origin = pos2(base_x + size.x / 2.0 - w * pw / 2.0, ground - h * ph + f.dy * scale * 0.5);
        let grid = self.species.compose(f.pose);
        self.species.paint_grid(painter, &grid, origin, pw, ph, self.dir < 0.0);
        let body = Rect::from_min_size(origin, vec2(w * pw, h * ph));
        self.last_body = body;

        let talking = self.is_talking(now);
        self.paint_mood(painter, body, scale, mood, now, look, talking);
        self.paint_hearts(painter, body, scale, now);
        self.paint_bubble(overlay, body, bounds, now, look);
        body
    }

    /// Corazones de pixel que suben cuando la acarician.
    fn paint_hearts(&self, painter: &Painter, body: Rect, scale: f32, now: f64) {
        const HEART: [&str; 4] = [".X.X.", "XXXXX", ".XXX.", "..X.."];
        let Some(t0) = self.hearts_from else { return };
        let s = (scale * 0.45).max(1.2);
        for i in 0..3 {
            let t = ((now - t0) as f32 - i as f32 * 0.25) / 1.0;
            if !(0.0..1.0).contains(&t) {
                continue;
            }
            let wobble = (t * 9.0 + i as f32).sin() * 2.0;
            let c = pos2(body.center().x + (i as f32 - 1.0) * body.width() * 0.3 + wobble, body.top() + 2.0 - t * 26.0);
            let color = Color32::from_rgb(255, 107, 139).gamma_multiply(1.0 - t);
            for (r, line) in HEART.iter().enumerate() {
                for (k, ch) in line.chars().enumerate() {
                    if ch == 'X' {
                        let p = c + vec2((k as f32 - 2.5) * s, (r as f32 - 2.0) * s);
                        painter.rect_filled(Rect::from_min_size(p, vec2(s, s)), 0.0, color);
                    }
                }
            }
        }
    }

    /// Los adornos de cada estado (arriba de la cabeza, o alrededor si celebra).
    #[allow(clippy::too_many_arguments)]
    fn paint_mood(&self, painter: &Painter, body: Rect, scale: f32, mood: Mood, now: f64, look: &Look, talking: bool) {
        let top = pos2(body.center().x, body.top() - 4.0);
        let small = FontId::proportional((scale * 4.0).clamp(10.0, 16.0));
        // El confeti de una tarea terminada sale aunque haya globo.
        if let Some(t0) = self.confetti_from.filter(|t| now - t < CONFETTI) {
            let t = (now - t0) as f32;
            let palette = [
                look.accent,
                look.ok,
                Color32::from_rgb(255, 205, 70),
                Color32::from_rgb(255, 120, 170),
                Color32::from_rgb(110, 190, 255),
            ];
            for i in 0..12 {
                let a = i as f32 * 0.523 + 0.3;
                let speed = 38.0 + (i * 7 % 5) as f32 * 9.0;
                let v = vec2(a.cos() * speed * 0.8, -(a.sin().abs() * speed + 30.0));
                let p = body.center() + v * t + vec2(0.0, 70.0 * t * t);
                let fade = 1.0 - (t / CONFETTI as f32);
                let s = scale * 0.8;
                painter.rect_filled(Rect::from_center_size(p, vec2(s, s)), 0.0, palette[i % palette.len()].gamma_multiply(fade));
            }
        }
        if talking {
            return;
        }
        match mood {
            Mood::Sleeping => {
                for i in 0..2 {
                    let k = ((now * 0.7) + i as f64 * 0.5).fract() as f32;
                    let p = top + vec2(body.width() * 0.3 + k * 9.0, -k * 16.0);
                    let font = FontId::proportional(small.size * (0.7 + k * 0.5));
                    painter.text(p, Align2::CENTER_BOTTOM, "z", font, look.text.gamma_multiply((1.0 - k) * 0.8));
                }
            }
            Mood::Waiting => {
                let wob = ((now * 3.0).sin() * 2.0) as f32;
                painter.text(top + vec2(0.0, wob), Align2::CENTER_BOTTOM, "?", small, look.text.gamma_multiply(0.8));
            }
            Mood::Asking => {
                // Una insignia «!» que late, del color de alerta.
                let pulse = 1.0 + ((now * 5.0).sin() * 0.08) as f32;
                let r = (scale * 2.6).clamp(7.0, 11.0) * pulse;
                let c = top + vec2(0.0, -r);
                painter.circle_filled(c, r + 3.0 * (1.0 - (now * 1.6).fract() as f32), look.alert.gamma_multiply(0.18));
                painter.circle_filled(c, r, look.alert);
                let ink = crate::ui_kit::ink_on(look.alert);
                painter.text(c, Align2::CENTER_CENTER, "!", FontId::proportional(r * 1.5), ink);
            }
            Mood::Worried => {
                // Una gota de sudor que resbala por el costado de la cabeza.
                let k = (now * 0.9).fract() as f32;
                let drop = Color32::from_rgb(110, 190, 255).gamma_multiply(1.0 - k * 0.7);
                let side = if self.dir < 0.0 { body.left() + scale } else { body.right() - scale };
                let p = pos2(side, body.top() + scale * 2.0 + k * scale * 3.0);
                painter.rect_filled(Rect::from_min_size(p, vec2(scale, scale)), 0.0, drop);
                painter.rect_filled(
                    Rect::from_min_size(p + vec2(-scale * 0.5, scale), vec2(scale * 2.0, scale * 1.5)),
                    0.0,
                    drop,
                );
            }
            Mood::Working => {
                // Tres puntitos que saltan, como alguien escribiendo.
                let r = (scale * 0.6).clamp(1.5, 3.0);
                for i in 0..3 {
                    let hop = ((now * 6.0 - i as f64 * 0.7).sin().max(0.0) * 3.0) as f32;
                    let c = top + vec2((i as f32 - 1.0) * r * 3.0, -r - hop);
                    painter.circle_filled(c, r, look.accent);
                }
            }
            Mood::Done => {
                let a = now as f32 * 2.0;
                let p = body.center() + vec2(a.cos() * body.width() * 0.75, a.sin() * body.height() * 0.5 - body.height() * 0.35);
                let twinkle = 0.55 + 0.45 * ((now * 4.0).sin() as f32).abs();
                painter.text(p, Align2::CENTER_CENTER, "✦", small, Color32::from_rgb(255, 205, 70).gamma_multiply(twinkle));
            }
            Mood::Idle => {}
        }
    }

    /// El globo: aparece con un saltito, se lee en cualquier tema y apunta a la mascota.
    fn paint_bubble(&mut self, painter: &Painter, body: Rect, bounds: Rect, now: f64, look: &Look) {
        let Some(b) = &self.bubble else { return };
        if now >= b.until {
            self.bubble = None;
            return;
        }
        let (appear, alpha) = if look.animate {
            let appear = ((now - b.from) / 0.18).clamp(0.0, 1.0) as f32;
            (appear, appear * ((b.until - now) as f32 / 0.4).min(1.0))
        } else {
            (1.0, 1.0)
        };
        let rise = (1.0 - appear) * 6.0;
        let border = match b.tone {
            Tone::Chat => look.text.gamma_multiply(0.25),
            Tone::Alert => look.alert,
            Tone::Cheer => look.ok,
        };
        let wrap = (bounds.width() - 8.0).clamp(80.0, 230.0);
        let galley = painter.layout(
            b.text.clone(),
            FontId::proportional(crate::ui_kit::TEXT_SMALL),
            look.text.gamma_multiply(alpha),
            wrap,
        );
        let pad = vec2(8.0, 5.0);
        let bsize = galley.size() + pad * 2.0;
        let tip = pos2(body.center().x, body.top() - 3.0 + rise);
        let mut bpos = pos2(tip.x - bsize.x / 2.0, tip.y - 6.0 - bsize.y);
        bpos.x = bpos.x.clamp(bounds.left() + 2.0, (bounds.right() - bsize.x - 2.0).max(bounds.left() + 2.0));
        let r = Rect::from_min_size(bpos, bsize);
        let fill = look.surface.gamma_multiply(alpha);
        let stroke = Stroke::new(if b.tone == Tone::Chat { 1.0 } else { 1.4 }, border.gamma_multiply(alpha));
        painter.rect_filled(r.translate(vec2(0.0, 2.0)), 7.0, Color32::from_black_alpha((30.0 * alpha) as u8));
        painter.rect_filled(r, 7.0, fill);
        painter.rect_stroke(r, 7.0, stroke, egui::StrokeKind::Inside);
        // La colita, del borde de abajo hacia la mascota (tapa el borde donde nace).
        let tx = tip.x.clamp(r.left() + 10.0, r.right() - 10.0);
        let (a, c) = (pos2(tx - 5.0, r.bottom() - 1.5), pos2(tx + 5.0, r.bottom() - 1.5));
        painter.add(egui::Shape::convex_polygon(vec![a, c, tip], fill, Stroke::NONE));
        painter.line_segment([pos2(a.x, r.bottom() - stroke.width / 2.0), tip], stroke);
        painter.line_segment([pos2(c.x, r.bottom() - stroke.width / 2.0), tip], stroke);
        painter.galley(bpos + pad, galley, look.text);
    }
}

/// El tono de un globo: cambia el color del borde.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Lo que cuenta al tocarla.
    Chat,
    /// Un agente te necesita.
    Alert,
    /// Algo salió bien.
    Cheer,
}

/// Los colores del tema con los que se pintan los globos y los adornos.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub text: Color32,
    pub surface: Color32,
    pub accent: Color32,
    pub alert: Color32,
    pub ok: Color32,
    /// Tema oscuro: la sombra en el suelo va más marcada.
    pub dark: bool,
    /// Con las animaciones apagadas el globo aparece y se va de golpe.
    pub animate: bool,
}

/// Resuelve los nombres de la config a especies (incluidas o dibujadas por el usuario).
pub fn resolve(names: &[String], custom: &[CustomPet]) -> Vec<Species> {
    names
        .iter()
        .filter_map(|n| builtin(n).or_else(|| custom.iter().find(|c| &c.name == n).and_then(Species::from_custom)))
        .collect()
}

/// La escala más chica a la que se achican las mascotas para entrar (por debajo cuesta verlas).
pub const MIN_SCALE: f32 = 2.0;
/// Cuántas filas se arman como mucho cuando no entran en una.
const MAX_ROWS: usize = 3;
/// Lugar arriba de la franja para los adornos y el salto.
const STRIP_TOP: f32 = 30.0;
/// Separación entre filas (para los adornos de la de abajo).
const ROW_GAP: f32 = 14.0;

/// Cómo se reparten las mascotas en la franja: cada una tiene su carril del ancho de la fila
/// dividido por las que van en ella, para no encimarse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripLayout {
    /// Puntos por pixel del dibujo.
    pub scale: f32,
    pub rows: usize,
    /// Mascotas en cada fila (la última puede tener menos).
    pub per_row: usize,
    count: usize,
    /// Alto del dibujo en pixeles (el más alto).
    pet_h: f32,
}

impl StripLayout {
    /// Alto de la franja entera.
    pub fn height(&self) -> f32 {
        let rows = self.rows.max(1) as f32;
        STRIP_TOP + rows * self.pet_h * self.scale + (rows - 1.0) * ROW_GAP
    }

    /// El carril de la mascota `i` dentro de `strip` (pintada abajo del carril, con sus adornos encima).
    pub fn lane(&self, strip: Rect, i: usize) -> Rect {
        let per_row = self.per_row.max(1);
        let (row, col) = (i / per_row, i % per_row);
        let in_row = self.count.saturating_sub(row * per_row).clamp(1, per_row);
        let w = strip.width() / in_row as f32;
        let row_h = self.pet_h * self.scale;
        let bottom = strip.top() + STRIP_TOP + row as f32 * (row_h + ROW_GAP) + row_h;
        let top = if row == 0 { strip.top() } else { bottom - row_h - STRIP_TOP };
        Rect::from_min_max(pos2(strip.left() + w * col as f32, top), pos2(strip.left() + w * (col + 1) as f32, bottom))
    }
}

/// El reparto de `species` en una franja de ancho `width` con la escala de la config `scale`.
pub fn strip_layout(species: &[Species], width: f32, scale: f32) -> StripLayout {
    let pet_w = species.iter().map(Species::width).fold(1.0, f32::max);
    let pet_h = species.iter().map(Species::height).fold(0.0, f32::max);
    layout_for(species.len(), pet_w, pet_h, width, scale)
}

/// Primero se achican (de a medio punto, hasta [`MIN_SCALE`]) y, si así tampoco entran, se reparten
/// en más filas. Nunca más grandes que `scale`.
fn layout_for(count: usize, pet_w: f32, pet_h: f32, width: f32, scale: f32) -> StripLayout {
    let scale = scale.clamp(1.0, 8.0);
    let min = MIN_SCALE.min(scale);
    let n = count.max(1);
    let fit = |per_row: usize| {
        let lane = width / per_row as f32;
        ((lane / pet_w.max(1.0) * 2.0).floor() / 2.0).min(scale)
    };
    let mut best = None;
    for rows in 1..=MAX_ROWS.min(n) {
        let per_row = n.div_ceil(rows);
        let s = fit(per_row);
        best = Some((rows, per_row, s.max(min)));
        if s >= min {
            break;
        }
    }
    let (rows, per_row, scale) = best.unwrap_or((1, n, scale));
    StripLayout { scale, rows, per_row, count, pet_h }
}

/// El búho de 12×12 del ícono de la app (el de siempre: el ícono no cambia con los dibujos nuevos).
const ICON_OWL: [&str; 12] = [
    "..D......D..",
    ".DBD....DBD.",
    ".DBBBBBBBBD.",
    "DBEEBBBBEEBD",
    "DBEPEBBEPEBD",
    "DBEEBKKBEEBD",
    "DBBBBKKBBBBD",
    "DBLLLLLLLLBD",
    "DBLLBLLBLLBD",
    ".DBLLLLLLBD.",
    "..DBBBBBBD..",
    "...FF..FF...",
];

/// Los colores del búho del ícono, con ojos de visión nocturna.
fn icon_color(ch: char) -> Option<Color32> {
    Some(hex(match ch {
        'D' => "#2b1a0e",
        'B' => "#8b5a2b",
        'L' => "#d9b38c",
        'E' => "#39ff7a",
        'P' => "#111111",
        'K' | 'F' => "#f0a020",
        _ => return None,
    }))
}

/// Ícono de la app (RGBA, `n`×`n`): el búho con ojos de visión nocturna sobre un cuadrado redondeado.
pub fn app_icon(n: u32) -> Vec<u8> {
    let (ow, oh) = (ICON_OWL[0].len() as f32, ICON_OWL.len() as f32);
    let nf = n as f32;
    let radius = nf * 0.22;
    let margin = nf * 0.06;
    let scale = (nf * 0.58 / ow).floor().max(1.0);
    let sw = ow * scale;
    let sh = oh * scale;
    let ox = (nf - sw) / 2.0;
    let oy = (nf - sh) / 2.0 + nf * 0.02;
    let bg = hex("#050806");
    let rim = hex("#39ff7a");
    let mut out = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distancia al borde del cuadrado redondeado (negativa adentro).
            let qx = (fx - nf / 2.0).abs() - (nf / 2.0 - margin - radius);
            let qy = (fy - nf / 2.0).abs() - (nf / 2.0 - margin - radius);
            let d = (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)) - radius;
            if d > 1.0 {
                continue;
            }
            let alpha = (1.0 - d).clamp(0.0, 1.0);
            // Fondo con un leve brillo verde hacia el centro y un borde fino.
            let center = 1.0 - ((fx - nf / 2.0).hypot(fy - nf / 2.0) / (nf * 0.7)).min(1.0);
            let mut c = [bg.r() as f32 + 18.0 * center, bg.g() as f32 + 40.0 * center, bg.b() as f32 + 22.0 * center];
            if d > -nf * 0.012 {
                let k = 0.55;
                c = [
                    c[0] * (1.0 - k) + rim.r() as f32 * k,
                    c[1] * (1.0 - k) + rim.g() as f32 * k,
                    c[2] * (1.0 - k) + rim.b() as f32 * k,
                ];
            }
            let (sx, sy) = ((fx - ox) / scale, (fy - oy) / scale);
            if sx >= 0.0 && sy >= 0.0 {
                let (col, row) = (sx as usize, sy as usize);
                if let Some(px) = ICON_OWL.get(row).and_then(|r| r.chars().nth(col)).and_then(icon_color) {
                    c = [px.r() as f32, px.g() as f32, px.b() as f32];
                }
            }
            let i = ((y * n + x) * 4) as usize;
            out[i] = c[0].min(255.0) as u8;
            out[i + 1] = c[1].min(255.0) as u8;
            out[i + 2] = c[2].min(255.0) as u8;
            out[i + 3] = (alpha * 255.0) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(rows: &[&str]) -> Grid {
        rows.iter().map(|r| r.chars().collect()).collect()
    }

    fn eyes(g: &Grid) -> usize {
        g.iter().flatten().filter(|c| matches!(c, 'E' | 'P' | 'H')).count()
    }

    /// Cada archivo de `assets/pets` se lee, se llama como su lugar en [`BUILTIN`] y respeta el
    /// formato: 24×24, todas las letras con color, parches dentro del dibujo, cuatro pasos (las que
    /// caminan), de dos a cuatro cuadros de gesto, bostezo, y un parpadeo que tapa los ojos.
    #[test]
    fn every_sprite_file_follows_the_format() {
        assert_eq!(SPRITES.len(), BUILTIN.len());
        for (name, text) in BUILTIN.iter().zip(SPRITES) {
            let s = Species::from_toml(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(s.name, *name, "el archivo de {name} dice llamarse {}", s.name);
            assert_eq!((s.cols(), s.rows()), (24, 24), "{name}: el dibujo mide {}×{}", s.cols(), s.rows());
            assert!(s.frame.iter().all(|r| r.len() == 24), "{name}: filas de distinto ancho");
            let patches: Vec<(&str, &Patch)> = std::iter::once(("blink", &s.blink))
                .chain(s.yawn.iter().map(|p| ("yawn", p)))
                .chain(s.walk.iter().map(|p| ("walk", p)))
                .chain(s.part.iter().map(|p| ("part", p)))
                .collect();
            for (kind, p) in &patches {
                assert!(p.at + p.rows.len() <= 24, "{name}: {kind} se pasa del alto");
                assert!(p.rows.iter().all(|r| r.len() <= 24), "{name}: {kind} se pasa del ancho");
            }
            let painted = s.frame.iter().flatten().chain(patches.iter().flat_map(|(_, p)| p.rows.iter().flatten()));
            for ch in painted {
                assert!(matches!(ch, '.' | ' ') || s.colors.contains_key(ch), "{name}: '{ch}' sin color");
            }
            assert!(s.yawn.is_some(), "{name}: sin bostezo");
            assert!(s.floats || s.walk.len() == 4, "{name}: {} pasos en vez de 4", s.walk.len());
            assert!((2..=4).contains(&s.part.len()), "{name}: {} cuadros de gesto", s.part.len());
            assert!(eyes(&s.frame) > 0, "{name}: sin ojos (E/P)");
            for pose in [Pose { eyes_closed: true, ..Pose::default() }, Pose { yawn: true, ..Pose::default() }] {
                assert!(!s.compose(pose).iter().flatten().any(|c| is_pupil(*c)), "{name}: {pose:?} deja pupilas a la vista");
            }
            assert!(s.floats || s.frame[23].iter().any(|c| *c != '.'), "{name}: no toca el suelo");
        }
    }

    /// Las pupilas de cada una se mueven a los dos lados: los ojos siguen al cursor.
    #[test]
    fn every_builtin_looks_left_and_right() {
        for name in BUILTIN {
            let s = builtin(name).unwrap();
            let still = s.compose(Pose::default());
            for dx in [-1, 1] {
                let moved = s.compose(Pose { look: (dx, 0), ..Pose::default() });
                assert_ne!(moved, still, "{name}: las pupilas no miran a {dx}");
                assert_eq!(eyes(&moved), eyes(&still), "{name}: mirar a {dx} come pixeles del ojo");
            }
        }
    }

    #[test]
    fn config_names_find_every_builtin_and_its_voice() {
        let names: Vec<String> = BUILTIN.iter().map(|s| s.to_string()).collect();
        let found = resolve(&names, &[]);
        assert_eq!(found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), BUILTIN);
        // Un nombre desconocido se ignora.
        assert!(resolve(&["unicornio".into()], &[]).is_empty());
        for name in BUILTIN {
            let key = voice_key(name).unwrap_or_else(|| panic!("{name}: sin voz"));
            assert!(crate::i18n::t(key).contains("{s}"), "{name}: la voz no incluye el resumen");
        }
        // Todas del mismo tamaño: 16 unidades, pixeles de 2 puntos a la escala de fábrica.
        for s in &found {
            assert_eq!(s.size(3.0), vec2(48.0, 48.0), "{}", s.name);
        }
    }

    #[test]
    fn a_pupil_moves_inside_the_white_and_stays_when_it_does_not_fit() {
        let mut g = grid(&[".EEEE.", ".EHPE.", ".EPPE.", "......"]);
        look_at(&mut g, (1, 0));
        assert_eq!(g, grid(&[".EEEE.", ".EEHP.", ".EEPP.", "......"]));
        // Abajo no hay blanco: mira solo a la derecha... y más a la derecha tampoco cabe.
        let mut g = grid(&[".EEEE.", ".EEHP.", ".EEPP.", "......"]);
        look_at(&mut g, (1, 1));
        assert_eq!(g, grid(&[".EEEE.", ".EEHP.", ".EEPP.", "......"]));
        // Arriba sí: se corre entera, con su brillo.
        let mut g = grid(&[".EEEE.", ".EHPE.", ".EPPE.", "......"]);
        look_at(&mut g, (0, -1));
        assert_eq!(g, grid(&[".EHPE.", ".EPPE.", ".EEEE.", "......"]));
    }

    #[test]
    fn patches_keep_with_spaces_and_erase_with_dots() {
        let mut g = grid(&["abc", "def"]);
        Patch::parse(1, " x.\n").apply(&mut g);
        assert_eq!(g, grid(&["abc", "dx."]));
    }

    #[test]
    fn a_custom_pet_keeps_its_size_and_steps_by_shifting_its_feet() {
        let c = CustomPet {
            name: "slime".into(),
            frame: vec!["..GG..".into(), ".GGGG.".into(), "G.GG.G".into()],
            blink: None,
            colors: [("G".to_string(), "#33cc66".to_string())].into_iter().collect(),
        };
        let s = Species::from_custom(&c).unwrap();
        assert_eq!(s.size(3.0), vec2(18.0, 9.0));
        let step = s.compose(Pose { walk: Some(1), ..Pose::default() });
        assert_eq!(step[2], ".G.GG.".chars().collect::<Vec<_>>());
        assert_eq!(s.compose(Pose { walk: Some(0), ..Pose::default() }), s.frame);
    }

    /// Un búho sin parpadeos al azar (que no se confundan con los ojos cerrados de una pose).
    fn owl() -> Pet {
        let mut p = Pet::new(builtin("buho").unwrap(), 1);
        p.next_blink = 1e9;
        p
    }

    /// Dormirse: bosteza, después se echa; despertarse: se levanta, bosteza y se estira.
    #[test]
    fn it_yawns_and_lies_down_to_sleep_and_stretches_when_it_wakes() {
        let mut p = owl();
        let cues = Cues::default();
        p.step(200.0, 3.0, Mood::Idle, 0.0, &cues);
        let f = p.step(200.0, 3.0, Mood::Sleeping, 0.2, &cues);
        assert!(f.pose.yawn, "al dormirse bosteza");
        let asleep = p.step(200.0, 3.0, Mood::Sleeping, 3.0, &cues);
        assert!(!asleep.pose.yawn && asleep.pose.eyes_closed);
        assert!(asleep.sy < 0.93 && asleep.sx > 1.03, "echada: {asleep:?}");
        let rising = p.step(200.0, 3.0, Mood::Idle, 3.1, &cues);
        assert!(rising.pose.eyes_closed && rising.sy < 1.0);
        let yawn = p.step(200.0, 3.0, Mood::Idle, 3.1 + 0.7, &cues);
        assert!(yawn.pose.yawn && yawn.sx > 1.05, "se estira bostezando: {yawn:?}");
        let awake = p.step(200.0, 3.0, Mood::Idle, 3.1 + 2.0, &cues);
        assert!(!awake.pose.yawn && !awake.pose.eyes_closed);
        assert!(!p.is_active_fx(5.2) || p.part_from.is_some());
    }

    /// Un permiso la despierta de un salto, sin bostezar.
    #[test]
    fn a_permission_request_wakes_it_with_a_jump() {
        let mut p = owl();
        let cues = Cues::default();
        p.step(200.0, 3.0, Mood::Sleeping, 0.0, &cues);
        p.step(200.0, 3.0, Mood::Sleeping, 3.0, &cues);
        let f = p.step(200.0, 3.0, Mood::Asking, 3.1, &cues);
        assert!(!f.pose.yawn && !f.pose.eyes_closed);
        let f = p.step(200.0, 3.0, Mood::Asking, 3.1 + JUMP as f64 / 2.0, &cues);
        assert!(f.lift > 3.0, "en el medio del salto: {f:?}");
    }

    /// Trabajando camina: acelera de a poco, el ciclo de pasos avanza y mira hacia donde va.
    #[test]
    fn walking_eases_in_and_cycles_its_steps() {
        let mut p = owl();
        let cues = Cues::default();
        p.target = 0.9;
        p.x = 0.1;
        p.step(200.0, 3.0, Mood::Working, 0.0, &cues);
        let first = p.step(200.0, 3.0, Mood::Working, 1.0 / 60.0, &cues);
        assert!(p.vel > 0.0 && p.vel < 0.35 * 0.5, "acelera de a poco: {}", p.vel);
        let mut steps = HashSet::new();
        let mut t = 1.0 / 60.0;
        for _ in 0..120 {
            t += 1.0 / 60.0;
            let f = p.step(200.0, 3.0, Mood::Working, t, &cues);
            steps.extend(f.pose.walk);
            if f.pose.walk.is_some() {
                assert_eq!(f.pose.look, (1, 0), "mira hacia adelante");
            }
        }
        assert_eq!(steps.len(), 4, "recorre los cuatro pasos: {steps:?} (primero {first:?})");
    }

    /// Los ojos siguen al cursor, también cuando está dada vuelta.
    #[test]
    fn the_eyes_follow_the_cursor_on_either_side() {
        let mut p = owl();
        p.last_body = Rect::from_min_size(pos2(100.0, 100.0), vec2(36.0, 36.0));
        let at = |x: f32, y: f32| Cues { gaze: Some(pos2(x, y)), pointer: None };
        let f = p.step(200.0, 3.0, Mood::Waiting, 0.0, &at(400.0, 114.0));
        assert_eq!(f.pose.look, (1, 0));
        let f = p.step(200.0, 3.0, Mood::Waiting, 0.01, &at(118.0, -300.0));
        assert_eq!(f.pose.look, (0, -1));
        p.dir = -1.0;
        let f = p.step(200.0, 3.0, Mood::Waiting, 0.02, &at(400.0, 114.0));
        assert_eq!(f.pose.look, (-1, 0), "mirando a la izquierda, el cursor a la derecha queda atrás");
    }

    /// Pasar el cursor de un lado a otro encima la acaricia: cierra los ojos y suelta corazones.
    #[test]
    fn rubbing_it_with_the_cursor_makes_it_happy() {
        let mut p = owl();
        p.last_body = Rect::from_min_size(pos2(100.0, 100.0), vec2(36.0, 36.0));
        let mut t = 0.0;
        for i in 0..30 {
            t += 1.0 / 30.0;
            let x = if i % 2 == 0 { 104.0 } else { 130.0 };
            p.step(200.0, 3.0, Mood::Idle, t, &Cues { gaze: None, pointer: Some(pos2(x, 118.0)) });
        }
        assert!(p.hearts_from.is_some());
        let f = p.step(200.0, 3.0, Mood::Idle, t + 0.1, &Cues::default());
        assert!(f.pose.eyes_closed);
        // Pasar de largo (el cursor fuera de ella) no cuenta.
        let mut q = owl();
        q.last_body = p.last_body;
        for i in 0..30 {
            let x = if i % 2 == 0 { 300.0 } else { 340.0 };
            q.step(200.0, 3.0, Mood::Idle, i as f64 / 30.0, &Cues { gaze: None, pointer: Some(pos2(x, 118.0)) });
        }
        assert!(q.hearts_from.is_none());
    }

    /// Ninguna mascota se sale de su carril (así no se enciman) y los carriles no se pisan.
    fn assert_no_overlap(l: &StripLayout, n: usize, width: f32) {
        let strip = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, l.height()));
        let lanes: Vec<Rect> = (0..n).map(|i| l.lane(strip, i)).collect();
        for (i, a) in lanes.iter().enumerate() {
            assert!(a.width() + 0.01 >= 12.0 * l.scale, "carril {i} más angosto que la mascota: {l:?}");
            assert!(strip.expand(0.01).contains_rect(*a), "carril {i} fuera de la franja");
            for b in &lanes[i + 1..] {
                assert!(a.intersect(*b).area() < 0.01 || a.bottom() <= b.top() + STRIP_TOP, "carriles encimados: {l:?}");
            }
        }
    }

    #[test]
    fn many_pets_shrink_then_wrap_in_the_default_sidebar() {
        // El sidebar de fábrica (250 px) deja unos 234 de ancho para la franja; mascotas de 12 unidades a escala 3.
        let w = 234.0;
        let at = |n| layout_for(n, 12.0, 12.0, w, 3.0);
        // Hasta 6 entran a escala 3, en una fila.
        assert_eq!((at(6).scale, at(6).rows), (3.0, 1));
        // Con más, primero se achican (de a medio punto) sin bajar del mínimo legible.
        assert_eq!((at(7).scale, at(7).rows), (2.5, 1));
        assert_eq!((at(9).scale, at(9).rows), (2.0, 1));
        // Las 13: dos filas (7 y 6) a 2,5 en vez de 13 diminutas encimadas.
        let all = at(13);
        assert_eq!((all.rows, all.per_row, all.scale), (2, 7, 2.5));
        assert!(all.height() > at(6).height());
        for n in 1..=13 {
            let l = at(n);
            assert!(l.scale >= MIN_SCALE && l.scale <= 3.0, "{n}: {l:?}");
            assert_no_overlap(&l, n, w);
        }
        // La última fila reparte su ancho entre las que tiene.
        let strip = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, all.height()));
        assert!((all.lane(strip, 12).width() - w / 6.0).abs() < 0.01);
        assert!(all.lane(strip, 7).top() > all.lane(strip, 0).top());
    }

    #[test]
    fn the_layout_never_grows_past_the_config_and_handles_few_pets() {
        // Con sitio de sobra queda la escala de la config, y una escala chica elegida se respeta.
        assert_eq!(layout_for(2, 12.0, 12.0, 460.0, 3.0).scale, 3.0);
        assert_eq!(layout_for(13, 12.0, 12.0, 234.0, 1.5).scale, 1.5);
        // Sin mascotas no se rompe nada.
        let none = layout_for(0, 1.0, 0.0, 234.0, 3.0);
        assert_eq!(none.rows, 1);
        // Muy angosto: hasta tres filas, sin bajar del mínimo.
        let narrow = layout_for(13, 12.0, 12.0, 120.0, 3.0);
        assert_eq!((narrow.rows, narrow.scale), (3, 2.0));
    }

    #[test]
    fn the_app_icon_keeps_the_classic_owl() {
        let icon = app_icon(64);
        assert_eq!(icon.len(), 64 * 64 * 4);
        // Los ojos verdes de visión nocturna siguen ahí.
        assert!(icon.chunks(4).any(|p| p[..3] == [0x39, 0xff, 0x7a]));
    }
}
