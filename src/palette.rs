//! Barra de búsqueda rápida (Ctrl+Espacio / ⌘P): acciones, sesiones, archivos, temas, mascotas e
//! idiomas desde un solo lugar. Búsqueda difusa sin distinguir mayúsculas ni tildes.
//! Prefijos: `>` acciones, `@` sesiones, `/` archivos, `#` temas.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Align2, Color32, CornerRadius, FontId, Id, Key, Margin, Modifiers, RichText, Stroke, vec2};

use crate::i18n::{Lang, t};
use crate::keys::Action;
use crate::layout::PaneId;
use crate::ui_kit::{self, POPUP_RADIUS, TEXT_SMALL, TEXT_TINY};

#[derive(Clone, Debug)]
pub enum Choice {
    Action(Action),
    Session(PaneId),
    Launch {
        command: String,
        profile: Option<String>,
    },
    Theme(String),
    /// Una distribución de la ventana (distribution.rs).
    Distribution(&'static str),
    Pet(String),
    PetOff,
    Lang(Lang),
    File(PathBuf),
    Cauce(&'static str),
    Welcome,
    NewSecret,
    /// Copia la referencia `secret:nombre` (nunca el valor); ⌘⏎ lo borra.
    Secret(String),
    OpenMcp,
    AgySync,
    /// Acción de un plugin, revisarlo o abrir su carpeta.
    Plugin(crate::plugins::Pick),
    /// Un flujo guardado (workflows.rs).
    Workflow(Box<crate::workflows::Workflow>),
    SaveWorkflow,
    OpenWorkflows,
    /// Notas (notes.rs).
    NoteOpen(PathBuf),
    NoteNew(bool),
}

pub struct Item {
    pub choice: Choice,
    pub title: String,
    pub detail: String,
    /// Clave i18n de la categoría (cat.*).
    pub cat: &'static str,
}

pub struct Colors {
    pub bg: Color32,
    pub surface: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
}

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    pub query: String,
    sel: usize,
    focus_pending: bool,
    files: Option<(PathBuf, Instant, Vec<PathBuf>)>,
}

impl Palette {
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open = true;
            self.query.clear();
            self.sel = 0;
            self.focus_pending = true;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// Abierta o terminando su animación de cierre.
    pub fn visible(&self, ctx: &egui::Context) -> bool {
        self.open || ctx.animate_bool_with_time(Id::unique("palette-fade"), self.open, 0.12) > 0.0
    }

    /// Modo según el prefijo de la consulta.
    pub fn mode(&self) -> (Option<char>, &str) {
        let q = self.query.trim_start();
        match q.chars().next() {
            Some(c @ ('>' | '@' | '/' | '#')) => (Some(c), q[c.len_utf8()..].trim_start()),
            _ => (None, q),
        }
    }

    /// Archivos de `cwd` (cacheados unos segundos). Se saltan carpetas pesadas y ocultas.
    pub fn files(&mut self, cwd: &Path) -> Vec<PathBuf> {
        if let Some((dir, at, list)) = &self.files
            && dir == cwd
            && at.elapsed() < Duration::from_secs(20)
        {
            return list.clone();
        }
        let list = walk(cwd);
        self.files = Some((cwd.to_path_buf(), Instant::now(), list.clone()));
        list
    }

    /// Dibuja la barra. Devuelve lo elegido y si se pidió la acción alternativa (⌘⏎ / Ctrl⏎).
    pub fn show(&mut self, ctx: &egui::Context, items: Vec<Item>, c: &Colors) -> Option<(Choice, bool)> {
        let fade = ctx.animate_bool_with_time(Id::unique("palette-fade"), self.open, 0.12);
        if fade <= 0.0 {
            return None;
        }
        let (mode, needle) = self.mode();
        let needle = needle.to_string();
        let mut scored: Vec<(i32, Item)> = items
            .into_iter()
            .filter(|it| match mode {
                Some('>') => matches!(
                    it.choice,
                    Choice::Action(_)
                        | Choice::Launch { .. }
                        | Choice::Welcome
                        | Choice::Cauce(_)
                        | Choice::NewSecret
                        | Choice::OpenMcp
                        | Choice::AgySync
                        | Choice::SaveWorkflow
                        | Choice::OpenWorkflows
                        | Choice::NoteNew(_)
                ),
                Some('@') => matches!(it.choice, Choice::Session(_)),
                Some('/') => matches!(it.choice, Choice::File(_)),
                Some('#') => matches!(it.choice, Choice::Theme(_)),
                _ => !matches!(it.choice, Choice::File(_)) || !needle.is_empty(),
            })
            .filter_map(|it| {
                // Archivos: solo la ruta (si no, la carpeta base coincide con todo).
                // Sesiones: también el agente y la carpeta. El resto: el nombre y su categoría.
                let hay = match it.choice {
                    Choice::File(_) => it.title.clone(),
                    Choice::Session(_) => format!("{} {}", it.title, it.detail),
                    _ => format!("{} {}", it.title, t(it.cat)),
                };
                score(&needle, &hay).map(|s| (s, it))
            })
            .collect();
        scored.sort_by_key(|s| std::cmp::Reverse(s.0));
        scored.truncate(9);
        if self.sel >= scored.len() {
            self.sel = scored.len().saturating_sub(1);
        }

        // Teclado: se consume antes de que llegue al terminal o a la caja de texto.
        let mut picked = None;
        if self.open {
            ctx.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::Escape) {
                    self.open = false;
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) && !scored.is_empty() {
                    self.sel = (self.sel + 1) % scored.len();
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) && !scored.is_empty() {
                    self.sel = (self.sel + scored.len() - 1) % scored.len();
                }
                let alt = i.consume_key(Modifiers::COMMAND, Key::Enter);
                if (alt || i.consume_key(Modifiers::NONE, Key::Enter)) && !scored.is_empty() {
                    picked = Some((self.sel, alt));
                }
            });
        }

        let screen = ctx.content_rect();
        // Fondo atenuado; un clic afuera cierra.
        let backdrop = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("palette-backdrop")));
        backdrop.rect_filled(screen, 0.0, Color32::from_black_alpha((110.0 * fade) as u8));

        let width = (screen.width() - 48.0).clamp(320.0, 640.0);
        let top = screen.top() + screen.height() * 0.14 + (1.0 - fade) * 10.0;
        let area = egui::Area::new(Id::unique("palette"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(screen.center().x - width / 2.0, top))
            .show(ctx, |ui| {
                ui.set_width(width);
                egui::Frame::new()
                    .fill(c.surface.gamma_multiply(fade))
                    .stroke(Stroke::new(1.0, c.muted.gamma_multiply(0.35 * fade)))
                    .corner_radius(CornerRadius::same(POPUP_RADIUS))
                    .inner_margin(Margin::same(12))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 10],
                        blur: 30,
                        spread: 0,
                        color: Color32::from_black_alpha((120.0 * fade) as u8),
                    })
                    .show(ui, |ui| {
                        ui.set_width(width - 24.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("⌕").size(18.0).color(c.accent));
                            let edit = egui::TextEdit::singleline(&mut self.query)
                                .id(Id::unique("palette-input"))
                                .hint_text(t("palette.hint"))
                                .font(FontId::proportional(ui_kit::TEXT_INPUT))
                                .frame(egui::Frame::new())
                                .desired_width(f32::INFINITY);
                            let r = ui.add(edit);
                            if self.focus_pending {
                                r.request_focus();
                                self.focus_pending = false;
                            }
                            if r.changed() {
                                self.sel = 0;
                            }
                        });
                        ui.add_space(6.0);
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            ui.cursor().top(),
                            Stroke::new(1.0, c.muted.gamma_multiply(0.2)),
                        );
                        ui.add_space(6.0);
                        if scored.is_empty() {
                            ui.label(RichText::new(t("palette.empty")).size(ui_kit::TEXT_BODY).color(c.muted));
                        }
                        let mut clicked = None;
                        for (i, (_, it)) in scored.iter().enumerate() {
                            let selected = i == self.sel;
                            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), egui::Sense::click());
                            if resp.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                                self.sel = i;
                            }
                            if resp.clicked() {
                                clicked = Some(i);
                            }
                            let cat = t(it.cat);
                            // Las filas se dibujan a mano: el lector de pantalla necesita su nombre.
                            resp.widget_info(|| {
                                egui::WidgetInfo::selected(egui::Role::Button, true, selected, format!("{cat}: {}", it.title))
                            });
                            let p = ui.painter();
                            if selected {
                                p.rect_filled(rect, CornerRadius::same(ui_kit::CARD_MIN_RADIUS), c.bg.gamma_multiply(0.9));
                                p.rect_filled(
                                    egui::Rect::from_min_size(rect.left_top() + vec2(0.0, 8.0), vec2(2.0, 18.0)),
                                    1.0,
                                    c.accent,
                                );
                            }
                            p.text(
                                rect.left_center() + vec2(12.0, 0.0),
                                Align2::LEFT_CENTER,
                                cat,
                                FontId::proportional(TEXT_TINY),
                                c.muted,
                            );
                            p.text(
                                rect.left_center() + vec2(104.0, 0.0),
                                Align2::LEFT_CENTER,
                                truncate(&it.title, 48),
                                FontId::proportional(ui_kit::TEXT_TITLE),
                                c.text,
                            );
                            p.text(
                                rect.right_center() - vec2(10.0, 0.0),
                                Align2::RIGHT_CENTER,
                                truncate(&it.detail, 34),
                                FontId::proportional(TEXT_SMALL),
                                c.muted,
                            );
                        }
                        ui.add_space(6.0);
                        let footer = if matches!(scored.get(self.sel).map(|s| &s.1.choice), Some(Choice::File(_))) {
                            t("palette.file_hint")
                        } else {
                            t("palette.keys")
                        };
                        ui.label(RichText::new(footer).size(TEXT_TINY).color(c.muted));
                        if let Some(i) = clicked {
                            picked = Some((i, ui.input(|i| i.modifiers.command)));
                        }
                    });
            });
        if self.open
            && ctx.input(|i| i.pointer.any_click())
            && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
            && !area.response.rect.contains(pos)
        {
            self.open = false;
        }
        if self.open {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        let (i, alt) = picked?;
        let (_, item) = scored.into_iter().nth(i)?;
        self.open = false;
        Some((item.choice, alt))
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

/// Minúsculas y sin tildes, para que "configuracion" encuentre "Configuración".
pub fn normalize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ñ' | 'Ñ' => 'n',
            'ç' | 'Ç' => 'c',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// Puntaje: primero el texto exacto (mejor si empieza una palabra), después letras en orden
/// con bonos por inicio de palabra y por letras seguidas, y castigo por los saltos.
/// `None` si no coincide; consulta vacía = coincide todo.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let nq = normalize(query.trim());
    if nq.is_empty() {
        return Some(0);
    }
    let nt = normalize(text);
    let boundary = |i: usize| i == 0 || nt[..i].ends_with([' ', '/', '-', '_', '.', ':']);
    if let Some(pos) = nt.find(&nq) {
        return Some(1000 + if boundary(pos) { 300 } else { 0 } - pos as i32 - nt.len() as i32 / 8);
    }
    let q: Vec<char> = nq.chars().filter(|c| !c.is_whitespace()).collect();
    let hay: Vec<char> = nt.chars().collect();
    let (mut qi, mut score, mut last) = (0usize, 0i32, None::<usize>);
    for (i, ch) in hay.iter().enumerate() {
        if qi < q.len() && *ch == q[qi] {
            let word_start = i == 0 || matches!(hay[i - 1], ' ' | '/' | '-' | '_' | '.' | ':');
            let gap = last.map(|l| (i - l - 1) as i32).unwrap_or(0).min(12);
            score += 10 + if word_start { 15 } else { 0 } + if gap == 0 && last.is_some() { 12 } else { 0 } - gap * 2;
            last = Some(i);
            qi += 1;
        }
    }
    (qi == q.len()).then(|| score - hay.len() as i32 / 8)
}

/// Lista de archivos para la búsqueda: hasta 5 niveles y 4000 archivos.
fn walk(root: &Path) -> Vec<PathBuf> {
    const SKIP: &[&str] =
        &["node_modules", "target", "dist", "build", ".next", "venv", ".venv", "__pycache__", "vendor", ".cache", "Pods"];
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let hidden = name.starts_with('.') && !matches!(name.as_str(), ".github" | ".claude");
                if depth < 5 && !hidden && !SKIP.contains(&name.as_str()) {
                    stack.push((path, depth + 1));
                }
            } else if ft.is_file() && !name.starts_with(".DS_Store") {
                out.push(path);
                if out.len() >= 4000 {
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_ignores_case_and_accents_and_prefers_word_starts() {
        assert!(score("config", "Abrir la configuración").is_some());
        assert!(score("cfg", "Abrir la configuración").is_some());
        assert!(score("zzz", "Nueva pestaña").is_none());
        let start = score("np", "Nueva pestaña").unwrap();
        let middle = score("np", "panel nuevo compartido").unwrap();
        assert!(start > middle);
        // El texto exacto gana a las letras sueltas.
        assert!(score("tema", "Siguiente tema").unwrap() > score("tema", "Tamaño de letra normal").unwrap_or(0));
        assert!(score("pale", "src/palette.rs").unwrap() > score("pale", "src/pane.rs").unwrap_or(0));
        assert_eq!(score("", "lo que sea"), Some(0));
    }

    #[test]
    fn prefixes_select_a_mode() {
        let mut p = Palette { query: "/src main".into(), ..Default::default() };
        assert_eq!(p.mode(), (Some('/'), "src main"));
        p.query = "tema".into();
        assert_eq!(p.mode(), (None, "tema"));
    }
}
