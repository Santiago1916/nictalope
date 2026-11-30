//! Mascotas: pixel art que vive en el sidebar (o sobre el terminal) y reacciona a los agentes.
//! Duerme si no pasa nada, camina mientras un agente trabaja, pregunta cuando uno te espera
//! y celebra cuando uno termina. Se pueden dibujar mascotas propias en `[[pet.custom]]`.

use std::collections::HashMap;

use eframe::egui;
use egui::{Align2, Color32, FontId, Painter, Rect, Stroke, pos2, vec2};

use crate::config::{CustomPet, hex};
use crate::i18n::tf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Sleeping,
    Idle,
    Working,
    Waiting,
    Done,
}

#[derive(Clone)]
pub struct Species {
    pub name: String,
    frame: Vec<Vec<char>>,
    blink: Vec<Vec<char>>,
    colors: HashMap<char, Color32>,
}

impl Species {
    fn new(name: &str, frame: &[&str], blink_rows: &[(usize, &str)], colors: &[(char, &str)]) -> Self {
        let frame: Vec<Vec<char>> = frame.iter().map(|r| r.chars().collect()).collect();
        let mut blink = frame.clone();
        for (i, row) in blink_rows {
            if let Some(r) = blink.get_mut(*i) {
                *r = row.chars().collect();
            }
        }
        Self { name: name.into(), frame, blink, colors: colors.iter().map(|(c, h)| (*c, hex(h))).collect() }
    }

    pub fn from_custom(c: &CustomPet) -> Option<Self> {
        if c.frame.is_empty() {
            return None;
        }
        let frame: Vec<Vec<char>> = c.frame.iter().map(|r| r.chars().collect()).collect();
        let blink = c.blink.as_ref().map(|b| b.iter().map(|r| r.chars().collect()).collect()).unwrap_or_else(|| frame.clone());
        let colors = c.colors.iter().filter_map(|(k, v)| Some((k.chars().next()?, hex(v)))).collect();
        Some(Self { name: c.name.clone(), frame, blink, colors })
    }

    fn width(&self) -> usize {
        self.frame.iter().map(|r| r.len()).max().unwrap_or(0)
    }

    fn height(&self) -> usize {
        self.frame.len()
    }

    /// Tamaño en puntos con `scale` puntos por pixel.
    pub fn size(&self, scale: f32) -> egui::Vec2 {
        vec2(self.width() as f32 * scale, self.height() as f32 * scale)
    }

    /// Pinta la mascota quieta, con los ojos abiertos (para la tarjeta de compartir).
    pub fn paint_still(&self, painter: &Painter, origin: egui::Pos2, scale: f32) {
        self.paint_pose(painter, origin, scale, false);
    }

    /// Pinta la mascota quieta con los ojos abiertos o cerrados (el parpadeo de la bienvenida).
    pub fn paint_pose(&self, painter: &Painter, origin: egui::Pos2, scale: f32, eyes_closed: bool) {
        let frame = if eyes_closed { &self.blink } else { &self.frame };
        for (row, line) in frame.iter().enumerate() {
            for (col, ch) in line.iter().enumerate() {
                if let Some(color) = self.colors.get(ch) {
                    let p = origin + vec2(col as f32 * scale, row as f32 * scale);
                    painter.rect_filled(Rect::from_min_size(p, vec2(scale, scale)), 0.0, *color);
                }
            }
        }
    }
}

pub const BUILTIN: &[&str] = &[
    "buho", "gato", "zorro", "fantasma", "robot", "perro", "pinguino", "rana", "pulpo", "capibara", "ajolote", "mapache",
    "dragon",
];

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
        _ => return None,
    })
}

pub fn builtin(name: &str) -> Option<Species> {
    Some(match name {
        // El nictálope de la casa: ve en la oscuridad.
        "buho" => Species::new(
            "buho",
            &[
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
            ],
            &[(3, "DBBBBBBBBBBD"), (4, "DBDDBBBBDDBD"), (5, "DBBBBKKBBBBD")],
            &[
                ('D', "#2b1a0e"),
                ('B', "#8b5a2b"),
                ('L', "#d9b38c"),
                ('E', "#f4f1c9"),
                ('P', "#111111"),
                ('K', "#f0a020"),
                ('F', "#f0a020"),
            ],
        ),
        "gato" => Species::new(
            "gato",
            &[
                ".D........D.",
                "DBD......DBD",
                "DBBDDDDDDBBD",
                "DBBBSBBSBBBD",
                "DBEPBBBBEPBD",
                "DBBBBNNBBBBD",
                "DBWWBBBBWWBD",
                ".DBWWWWWWBD.",
                "..DBBBBBBD..",
                ".DBBSBBSBBD.",
                ".DBBBBBBBBD.",
                "..FF....FF..",
            ],
            &[(4, "DBDDBBBBDDBD")],
            &[
                ('D', "#231a14"),
                ('B', "#e8964a"),
                ('S', "#b8662a"),
                ('W', "#f4efe6"),
                ('E', "#9be35c"),
                ('P', "#111111"),
                ('N', "#ff8fa3"),
                ('F', "#e8964a"),
            ],
        ),
        "zorro" => Species::new(
            "zorro",
            &[
                "D..........D",
                "DOD......DOD",
                "DOOD....DOOD",
                "DOOODDDDOOOD",
                "DOOOOOOOOOOD",
                "DOEOOOOOOEOD",
                "DWWOOOOOOWWD",
                ".DWWWNNWWWD.",
                "..DWWWWWWD..",
                "..DOOOOOOD..",
                ".DOOOOOOOOD.",
                "..FF....FF..",
            ],
            &[(5, "DODOOOOOODOD")],
            &[('D', "#3a1f0f"), ('O', "#ff8c3b"), ('W', "#fff3e6"), ('E', "#111111"), ('N', "#111111"), ('F', "#3a1f0f")],
        ),
        "fantasma" => Species::new(
            "fantasma",
            &[
                "...DDDDDD...",
                "..DWWWWWWD..",
                ".DWWWWWWWWD.",
                ".DWWPWWPWWD.",
                ".DWWPWWPWWD.",
                ".DWCWWWWCWD.",
                ".DWWWMMWWWD.",
                ".DWWWWWWWWD.",
                ".DWWWWWWWWD.",
                ".DWWWWWWWWD.",
                ".DWDWWDWWDD.",
                "..D.DD.DD...",
            ],
            &[(3, ".DWWWWWWWWD."), (4, ".DWDDWWDDWD.")],
            &[('D', "#2e4a36"), ('W', "#e8fff0"), ('P', "#111111"), ('C', "#ff9db5"), ('M', "#2e4a36")],
        ),
        "robot" => Species::new(
            "robot",
            &[
                ".....AA.....",
                ".....DD.....",
                "..DDDDDDDD..",
                "..DMMMMMMD..",
                "..DMEMMEMD..",
                "..DMMMMMMD..",
                "..DMDDDDMD..",
                "..DDDDDDDD..",
                ".DMMMMMMMMD.",
                "DMDMMMMMMDMD",
                ".D.DMMMMD.D.",
                "...DD..DD...",
            ],
            &[(4, "..DMDMMDMD..")],
            &[('D', "#2b333a"), ('M', "#9aa7b0"), ('E', "#39ff7a"), ('A', "#ff3b5c")],
        ),
        // Orejas caídas y la lengua afuera: se alegra con cualquier cosa.
        "perro" => Species::new(
            "perro",
            &[
                "..DDDDDDDD..",
                ".DBBBBBBBBD.",
                "DSBBBBBBBBSD",
                "DSBEPBBEPBSD",
                "DSBBBBBBBBSD",
                "DSBBBNNBBBSD",
                ".SBWWWWWWBS.",
                "..DWWTTWWD..",
                "..DBBTTBBD..",
                ".DBBBBBBBBD.",
                ".DBBWWWWBBD.",
                "..FF....FF..",
            ],
            &[(3, "DSBDDBBDDBSD")],
            &[
                ('D', "#2a1a10"),
                ('B', "#d9a066"),
                ('S', "#8a5a2e"),
                ('W', "#f7ead6"),
                ('E', "#ffffff"),
                ('P', "#111111"),
                ('N', "#111111"),
                ('T', "#ff7a8a"),
                ('F', "#8a5a2e"),
            ],
        ),
        // De frac y con frío: todo lo dice tiritando.
        "pinguino" => Species::new(
            "pinguino",
            &[
                "....DDDD....",
                "...DKKKKD...",
                "..DKKKKKKD..",
                "..DWPWWPWD..",
                "..DWPWWPWD..",
                "..DWWOOWWD..",
                ".DKWWWWWWKD.",
                "DKKWWWWWWKKD",
                "DKDWWWWWWDKD",
                "..DWWWWWWD..",
                "..DKWWWWKD..",
                "...FF..FF...",
            ],
            &[(3, "..DWWWWWWD.."), (4, "..DPPWWPPD..")],
            &[('D', "#0b0e14"), ('K', "#3a4658"), ('W', "#f2f5f8"), ('P', "#111111"), ('O', "#ffa630"), ('F', "#ffa630")],
        ),
        // Ojos saltones arriba de la cabeza y una sonrisa de oreja a oreja.
        "rana" => Species::new(
            "rana",
            &[
                ".DDD....DDD.",
                "DEEED..DEEED",
                "DEPED..DEPED",
                "DGGGDDDDGGGD",
                "DGGGGGGGGGGD",
                "DGCGGGGGGCGD",
                "DGGDGGGGDGGD",
                ".DGGDDDDGGD.",
                "..DLLLLLLD..",
                ".DGLLLLLLGD.",
                "DGGDGGGGDGGD",
                "FFF......FFF",
            ],
            &[(1, "DGGGD..DGGGD"), (2, "DDDDD..DDDDD")],
            &[
                ('D', "#123b16"),
                ('G', "#5cc45a"),
                ('E', "#f4f7d0"),
                ('P', "#111111"),
                ('C', "#ff9db5"),
                ('L', "#c8eba0"),
                ('F', "#3f9a3f"),
            ],
        ),
        // Ocho brazos para ocho sesiones; los tentáculos se mueven al caminar.
        "pulpo" => Species::new(
            "pulpo",
            &[
                "...DDDDDD...",
                "..DBBBBBBD..",
                ".DBLBBBBBBD.",
                ".DBLBBBBBBD.",
                ".DBEKBBEKBD.",
                ".DBBBBBBBBD.",
                ".DBCBMMBCBD.",
                "..DBBBBBBD..",
                ".DBBBBBBBBD.",
                "DBDBDBBDBDBD",
                "DBDBDBBDBDBD",
                "F.F..FF..F.F",
            ],
            &[(4, ".DBDDBBDDBD.")],
            &[
                ('D', "#3a1650"),
                ('B', "#b06ad6"),
                ('L', "#e0b3f5"),
                ('E', "#ffffff"),
                ('K', "#111111"),
                ('C', "#ff8fc0"),
                ('M', "#3a1650"),
                ('F', "#8a4bb0"),
            ],
        ),
        // Nada la altera: ni los agentes, ni la naranja que lleva en la cabeza.
        "capibara" => Species::new(
            "capibara",
            &[
                ".....GO.....",
                "....OOOO....",
                ".DD.OOOO.DD.",
                "DBBDDDDDDBBD",
                "DBBBBBBBBBBD",
                "DBBKBBBBKBBD",
                "DBBKBBBBKBBD",
                "DBBBSSSSBBBD",
                "DBBSNSSNSBBD",
                ".DBSSSSSSBD.",
                ".DBBBBBBBBD.",
                "..FF....FF..",
            ],
            &[(5, "DBBBBBBBBBBD"), (6, "DBKKBBBBKKBD")],
            &[
                ('D', "#3b2414"),
                ('B', "#a8744a"),
                ('S', "#c99a6e"),
                ('N', "#2a170b"),
                ('K', "#111111"),
                ('O', "#ff9a1f"),
                ('G', "#4caf50"),
                ('F', "#7a5030"),
            ],
        ),
        // Branquias rosadas a los lados y siempre sonriendo.
        "ajolote" => Species::new(
            "ajolote",
            &[
                "..R......R..",
                "R..DDDDDD..R",
                ".RDPPPPPPDR.",
                "RDPPPPPPPPDR",
                ".DPKPPPPKPD.",
                "RDPKPPPPKPDR",
                ".DCPPMMPPCD.",
                "..DPPPPPPD..",
                "..DPLLLLPD..",
                ".DPPLLLLPPD.",
                ".DPPPPPPPPD.",
                "..FF....FF..",
            ],
            &[(4, ".DPPPPPPPPD."), (5, "RDPKKPPKKPDR")],
            &[
                ('R', "#e0457b"),
                ('D', "#9c3d5e"),
                ('P', "#ffb6cb"),
                ('K', "#1a1a1a"),
                ('M', "#9c3d5e"),
                ('C', "#ff7aa2"),
                ('L', "#ffe0ea"),
                ('F', "#f08aa8"),
            ],
        ),
        // Antifaz de ladrón: se lleva los tokens que nadie mira.
        "mapache" => Species::new(
            "mapache",
            &[
                ".D........D.",
                "DGD......DGD",
                "DGGDDDDDDGGD",
                "DGWWGGGGWWGD",
                "DKKKKGGKKKKD",
                "DKKEKGGKEKKD",
                "DGKKGWWGKKGD",
                ".DGWWNNWWGD.",
                "..DGWWWWGD..",
                ".DGGGGGGGGD.",
                ".DGGLLLLGGD.",
                "..FF....FF..",
            ],
            &[(5, "DKKKKGGKKKKD")],
            &[
                ('D', "#1e1e22"),
                ('G', "#8e8e96"),
                ('W', "#eeeeee"),
                ('K', "#2b2b31"),
                ('E', "#ffffff"),
                ('N', "#111111"),
                ('L', "#b8b8c0"),
                ('F', "#2b2b31"),
            ],
        ),
        // Cuernos, alas y panza dorada: cuida tus sesiones como un tesoro.
        "dragon" => Species::new(
            "dragon",
            &[
                ".H........H.",
                ".HH......HH.",
                "..DDDDDDDD..",
                ".DRRRRRRRRD.",
                ".DREPRREPRD.",
                ".DRRRRRRRRD.",
                "WDRRRRRRRRDW",
                "WWDRTRRTRDWW",
                "WWDYYYYYYDWW",
                ".DRYYYYYYRD.",
                ".DRRYYYYRRD.",
                "..FF....FF..",
            ],
            &[(4, ".DRDDRRDDRD.")],
            &[
                ('H', "#f5d76e"),
                ('D', "#3d0f0b"),
                ('R', "#e0453a"),
                ('E', "#ffd23f"),
                ('P', "#111111"),
                ('T', "#fff6e0"),
                ('W', "#9c2b20"),
                ('Y', "#ffcf70"),
                ('F', "#9c2b20"),
            ],
        ),
        _ => return None,
    })
}

/// Una mascota viva: posición, dirección y lo que está haciendo.
pub struct Pet {
    pub species: Species,
    x: f32,
    dir: f32,
    target: f32,
    next_blink: f64,
    blink_until: f64,
    jump_from: Option<f64>,
    bubble: Option<(String, f64)>,
    rng: u64,
    last_time: f64,
    last_mood: Mood,
}

impl Pet {
    pub fn new(species: Species, seed: u64) -> Self {
        Self {
            species,
            x: 0.2 + (seed % 5) as f32 * 0.15,
            dir: 1.0,
            target: 0.5,
            next_blink: 2.0,
            blink_until: 0.0,
            jump_from: None,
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

    /// Muestra `text` en un globo, con la voz de su especie si tiene una.
    pub fn say(&mut self, text: String, now: f64) {
        let text = match voice_key(&self.species.name) {
            Some(k) => tf(k, &[("s", &text)]),
            None => text,
        };
        self.bubble = Some((text, now + 3.5));
        self.jump_from = Some(now);
    }

    pub fn size(&self, scale: f32) -> egui::Vec2 {
        vec2(self.species.width() as f32 * scale, self.species.height() as f32 * scale)
    }

    /// ¿Tiene un salto o globo activo que requiera animar cuadros inmediatos?
    pub fn is_active_fx(&self, now: f64) -> bool {
        self.jump_from.is_some() || self.bubble.as_ref().is_some_and(|(_, until)| now < *until)
    }

    /// Avanza la animación y la pinta dentro de `strip`. Devuelve el rect de la mascota (para el clic).
    pub fn update_and_paint(&mut self, painter: &Painter, strip: Rect, scale: f32, mood: Mood, now: f64, text: Color32) -> Rect {
        let dt = (now - self.last_time).clamp(0.0, 0.25) as f32;
        self.last_time = now;
        if mood == Mood::Done && self.last_mood != Mood::Done {
            self.jump_from = Some(now);
        }
        self.last_mood = mood;

        let size = self.size(scale);
        let span = (strip.width() - size.x).max(1.0);

        // Caminar: rápido trabajando, de paseo en reposo, quieto esperando o durmiendo.
        let speed = match mood {
            Mood::Working => 0.35,
            Mood::Idle => 0.07,
            _ => 0.0,
        };
        if speed > 0.0 {
            if (self.target - self.x).abs() < 0.02 {
                self.target = self.rand();
            }
            self.dir = if self.target > self.x { 1.0 } else { -1.0 };
            self.x = (self.x + self.dir * speed * dt * (60.0 / span.max(60.0)) * 4.0).clamp(0.0, 1.0);
        }
        let walking = speed > 0.0 && (self.target - self.x).abs() > 0.02;

        // Parpadeo cada pocos segundos; dormido, ojos cerrados.
        if now > self.next_blink {
            self.blink_until = now + 0.14;
            self.next_blink = now + 2.5 + self.rand() as f64 * 3.5;
        }
        let eyes_closed = mood == Mood::Sleeping || now < self.blink_until;

        // Movimiento vertical: respiración, saltitos al caminar y salto al celebrar o al tocarla.
        let mut dy = match mood {
            Mood::Sleeping => ((now * 1.2).sin() * 0.6) as f32,
            _ => ((now * 2.0).sin() * 0.5) as f32,
        };
        if walking {
            dy -= ((now * 10.0).sin().abs() * 1.5) as f32;
        }
        if let Some(t0) = self.jump_from {
            let t = (now - t0) as f32;
            let jumps = if mood == Mood::Done { 3.0 } else { 1.0 };
            if t < 0.45 * jumps {
                let phase = (t % 0.45) / 0.45;
                dy -= 4.0 * scale * (1.0 - (2.0 * phase - 1.0).powi(2));
            } else {
                self.jump_from = None;
            }
        }

        let base_x = strip.left() + self.x * span;
        let origin = pos2(base_x, strip.bottom() - size.y + dy * scale * 0.5);
        let frame = if eyes_closed { &self.species.blink } else { &self.species.frame };
        let step_frame = walking && ((now * 6.0) as i64) % 2 == 0;
        let w = self.species.width();
        let last = frame.len().saturating_sub(1);
        for (row, line) in frame.iter().enumerate() {
            // Paso: la fila de las patas se corre un pixel.
            let shift: i32 = if step_frame && row == last { 1 } else { 0 };
            for (col, ch) in line.iter().enumerate() {
                let Some(color) = self.species.colors.get(ch) else { continue };
                let c = col as i32 + shift;
                let c = if self.dir < 0.0 { w as i32 - 1 - c } else { c };
                let p = origin + vec2(c as f32 * scale, row as f32 * scale);
                painter.rect_filled(Rect::from_min_size(p, vec2(scale, scale)), 0.0, *color);
            }
        }
        let body = Rect::from_min_size(origin, size);

        // Adornos según el estado.
        let top = pos2(body.center().x, body.top() - 4.0);
        let small = FontId::proportional((scale * 4.0).clamp(10.0, 16.0));
        match mood {
            Mood::Sleeping => {
                let k = (now * 0.8).fract() as f32;
                let p = top + vec2(size.x * 0.35 + k * 8.0, -k * 14.0);
                painter.text(p, Align2::CENTER_BOTTOM, "z", small.clone(), text.gamma_multiply(1.0 - k));
            }
            Mood::Waiting => {
                let wob = ((now * 3.0).sin() * 2.0) as f32;
                painter.text(top + vec2(0.0, wob), Align2::CENTER_BOTTOM, "?", small.clone(), text);
            }
            Mood::Working => {
                let n = ((now * 3.0) as usize) % 4;
                painter.text(top, Align2::CENTER_BOTTOM, ".".repeat(n), small.clone(), text);
            }
            Mood::Done => {
                for i in 0..3 {
                    let a = now as f32 * 3.0 + i as f32 * 2.1;
                    let p = body.center() + vec2(a.cos() * size.x * 0.8, a.sin() * size.y * 0.6 - size.y * 0.3);
                    painter.text(p, Align2::CENTER_CENTER, "✦", small.clone(), Color32::from_rgb(255, 220, 90));
                }
            }
            Mood::Idle => {}
        }

        // Globo de diálogo al tocarla.
        if let Some((msg, until)) = &self.bubble {
            if now < *until {
                let alpha = ((*until - now) as f32 / 0.4).min(1.0);
                let galley = painter.layout_no_wrap(msg.clone(), FontId::proportional(11.0), text.gamma_multiply(alpha));
                let pad = vec2(8.0, 5.0);
                let bsize = galley.size() + pad * 2.0;
                let mut bpos = pos2(body.center().x - bsize.x / 2.0, body.top() - bsize.y - 10.0);
                bpos.x = bpos.x.clamp(strip.left(), (strip.right() - bsize.x).max(strip.left()));
                let r = Rect::from_min_size(bpos, bsize);
                let fill = Color32::from_black_alpha((200.0 * alpha) as u8);
                painter.rect_filled(r, 6.0, fill);
                painter.rect_stroke(r, 6.0, Stroke::new(1.0, text.gamma_multiply(0.4 * alpha)), egui::StrokeKind::Inside);
                painter.galley(bpos + pad, galley, text);
            } else {
                self.bubble = None;
            }
        }
        body
    }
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
    let pet_w = species.iter().map(Species::width).max().unwrap_or(1) as f32;
    let pet_h = species.iter().map(Species::height).max().unwrap_or(0) as f32;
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

/// Ícono de la app (RGBA, `n`×`n`): el búho con ojos de visión nocturna sobre un cuadrado redondeado.
pub fn app_icon(n: u32) -> Vec<u8> {
    let owl = builtin("buho").expect("buho");
    let mut colors = owl.colors.clone();
    colors.insert('E', hex("#39ff7a"));
    let nf = n as f32;
    let radius = nf * 0.22;
    let margin = nf * 0.06;
    let scale = (nf * 0.58 / owl.width() as f32).floor().max(1.0);
    let sw = owl.width() as f32 * scale;
    let sh = owl.height() as f32 * scale;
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
                if let Some(px) = owl.frame.get(row).and_then(|r| r.get(col)).and_then(|ch| colors.get(ch)) {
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

    #[test]
    fn builtin_sprites_are_rectangular_and_colored() {
        for name in BUILTIN {
            let s = builtin(name).unwrap();
            let w = s.width();
            assert!(s.frame.iter().all(|r| r.len() == w), "{name}: filas de distinto ancho");
            assert!(s.blink.iter().all(|r| r.len() == w), "{name}: parpadeo de distinto ancho");
            for ch in s.frame.iter().chain(&s.blink).flatten() {
                assert!(*ch == '.' || s.colors.contains_key(ch), "{name}: '{ch}' sin color");
            }
        }
    }

    #[test]
    fn every_builtin_has_the_same_size_and_a_visible_blink() {
        let owl = builtin("buho").unwrap();
        let mut seen = std::collections::HashSet::new();
        for name in BUILTIN {
            assert!(seen.insert(*name), "mascota repetida: {name}");
            let s = builtin(name).unwrap();
            assert_eq!(s.name, *name);
            // Todas de 12×12, cuadro abierto y parpadeo iguales de alto: así caben en la misma franja.
            assert_eq!((s.width(), s.height()), (owl.width(), owl.height()), "{name}: otro tamaño");
            assert_eq!(s.blink.len(), s.frame.len(), "{name}: parpadeo de otro alto");
            assert_ne!(s.blink, s.frame, "{name}: no cierra los ojos");
            // Cada letra con color se usa en el dibujo (si no, es una paleta con errores de tipeo).
            for ch in s.colors.keys() {
                assert!(s.frame.iter().chain(&s.blink).flatten().any(|c| c == ch), "{name}: color '{ch}' sin usar");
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
        // El sidebar de fábrica (250 px) deja unos 234 de ancho para la franja; mascotas de 12 px a escala 3.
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
}
