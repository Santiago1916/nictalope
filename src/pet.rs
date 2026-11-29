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
        for (row, line) in self.frame.iter().enumerate() {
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

pub fn strip_height(species: &[Species], scale: f32) -> f32 {
    species.iter().map(|s| s.height() as f32 * scale).fold(0.0, f32::max) + 30.0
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
}
