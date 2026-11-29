//! Sección «Claves» de ⚙ Ajustes: la bóveda de secretos. La lógica está en vault.rs y el acceso al
//! llavero en secrets.rs. Lo que se hace aquí se aplica al momento (no espera a «Guardar») y no pasa
//! por el borrador del panel: los valores van directo al llavero y el campo se pisa con ceros.

use super::*;
use crate::vault::{self, Hidden, Row};

/// Los campos ocultos (para soltar su estado de egui, que guarda copias para deshacer).
const NEW_VALUE: &str = "vault-new-value";
const REPLACE_VALUE: &str = "vault-replace-value";

#[derive(Default)]
pub(super) struct KeysTab {
    rows: Vec<Row>,
    loaded: bool,
    new_name: String,
    new_value: Hidden,
    /// La clave a la que se le cambia el valor, y el valor nuevo.
    replacing: Option<String>,
    replace_value: Hidden,
    /// La clave que espera confirmación para borrarse.
    deleting: Option<String>,
    /// Lo que pasó con la última acción: (salió bien, texto).
    msg: Option<(bool, String)>,
    /// Llevar el foco al campo del valor (después de «Agregar» en una que falta).
    focus_value: bool,
}

/// Lo que se pidió al dibujar (se aplica después, con `&mut App`).
pub(super) enum KeyDo {
    Add,
    Replace,
    Delete(String),
    Copy(String),
}

impl KeysTab {
    fn refresh(&mut self) {
        self.rows = vault::load();
        self.loaded = true;
    }

    /// Ganchos de demo (`NICTALOPE_DEMO_SETTINGS=keys:...`): `name=<n>` escribe el nombre, `value`
    /// pone en el campo oculto el valor de `NICTALOPE_DEMO_SECRET_VALUE` (sin mostrarlo), `replace=<n>`
    /// abre el reemplazo y `delete=<n>` la confirmación de borrado. `add`/`apply` se piden aparte.
    pub(super) fn dev_hook(&mut self, part: &str) -> Option<KeyDo> {
        let demo_value = || std::env::var("NICTALOPE_DEMO_SECRET_VALUE").unwrap_or_default();
        if let Some(n) = part.strip_prefix("name=") {
            self.new_name = n.into();
        } else if let Some(n) = part.strip_prefix("replace=") {
            self.replacing = Some(n.into());
            self.replace_value.buffer().push_str(&demo_value());
        } else if let Some(n) = part.strip_prefix("delete=") {
            self.deleting = Some(n.into());
        } else {
            match part {
                "value" => self.new_value.buffer().push_str(&demo_value()),
                "add" => return Some(KeyDo::Add),
                "apply" => return Some(KeyDo::Replace),
                "confirm" => return self.deleting.clone().map(KeyDo::Delete),
                _ => {}
            }
        }
        None
    }
}

impl App {
    /// La sección: cómo funciona, la lista (guardadas y faltantes) y el formulario para agregar.
    pub(super) fn settings_keys(&self, ui: &mut egui::Ui, k: &mut KeysTab) -> Option<KeyDo> {
        if !k.loaded {
            k.refresh();
        }
        let (text, muted, accent, warn, surface) =
            (self.ui.text, self.ui.muted, self.ui.accent, self.ui.working, self.ui.surface);
        let red = Color32::from_rgb(229, 112, 122);
        let mut todo = None;
        ui.label(RichText::new(t("vault.hint")).size(11.0).color(muted));
        ui.add_space(4.0);
        ui.label(RichText::new(format!("⚠ {}", t("vault.warn"))).size(10.5).color(warn));
        ui.add_space(4.0);
        ui.label(RichText::new(format!("⚡ {}", t("vault.instant"))).size(10.5).color(accent));
        if let Some((ok, m)) = &k.msg {
            ui.add_space(4.0);
            ui.label(RichText::new(m).size(11.0).color(if *ok { accent } else { red }));
        }
        ui.add_space(8.0);
        ui.label(RichText::new(t("vault.saved")).size(12.5).strong().color(text));
        if !k.rows.iter().any(|r| r.stored) {
            ui.label(RichText::new(t("vault.none")).size(11.0).color(muted));
        }
        let rows = k.rows.clone();
        for row in &rows {
            ui.add_space(4.0);
            egui::Frame::new().fill(surface).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 8)).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    self.key_row(ui, row, k, &mut todo);
                },
            );
        }

        ui.add_space(12.0);
        ui.label(RichText::new(t("vault.add")).size(12.5).strong().color(text));
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("vault.name_label")).size(11.0).color(muted));
            let r = ui.add(egui::TextEdit::singleline(&mut k.new_name).hint_text("gitlab").desired_width(150.0));
            a11y_view::name_node(ui.ctx(), r.id, None, || t("vault.name_a11y").into(), None);
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("vault.value_label")).size(11.0).color(muted));
            let r = ui.add(
                egui::TextEdit::singleline(k.new_value.buffer()).id(Id::unique(NEW_VALUE)).password(true).desired_width(210.0),
            );
            a11y_view::name_node(ui.ctx(), r.id, None, || t("vault.value_a11y").into(), None);
            if std::mem::take(&mut k.focus_value) {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let name = vault::normalize(&k.new_name);
            let exists = k.rows.iter().any(|r| r.stored && r.name == name);
            let label = if exists { t("vault.replace_save") } else { t("vault.save") };
            let ready = !name.is_empty() && !k.new_value.is_empty();
            if ui.add_enabled(ready, egui::Button::new(RichText::new(label).size(11.5))).clicked() || (enter && ready) {
                todo = Some(KeyDo::Add);
            }
        });
        let name = vault::normalize(&k.new_name);
        if !name.is_empty() && !crate::secrets::valid_name(&name) {
            ui.label(RichText::new(t("vault.bad_name")).size(10.5).color(warn));
        } else if k.rows.iter().any(|r| r.stored && r.name == name) {
            ui.label(RichText::new(tf("vault.exists", &[("name", &name)])).size(10.5).color(warn));
        }
        ui.add_space(6.0);
        ui.label(RichText::new(t("vault.cli")).size(10.5).color(muted));
        todo
    }

    /// Una fila: nombre, dónde se usa y sus botones (o el aviso de que falta).
    fn key_row(&self, ui: &mut egui::Ui, row: &Row, k: &mut KeysTab, todo: &mut Option<KeyDo>) {
        let (text, muted, warn) = (self.ui.text, self.ui.muted, self.ui.working);
        let red = Color32::from_rgb(229, 112, 122);
        ui.horizontal(|ui| {
            let icon = if row.stored { "🔑" } else { "⚠" };
            let color = if row.stored { text } else { warn };
            ui.label(RichText::new(format!("{icon} {}", row.name)).size(12.5).strong().color(color));
            if !row.stored {
                ui.label(RichText::new(t("vault.missing")).size(10.5).color(warn));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let small = |s: &str| egui::Button::new(RichText::new(s).size(11.0));
                if !row.stored {
                    let r = ui.add(small(t("vault.add_missing")));
                    let name = row.name.clone();
                    a11y_view::name_node(
                        ui.ctx(),
                        r.id,
                        Some(Role::Button),
                        || tf("vault.add_missing_a11y", &[("name", &name)]),
                        None,
                    );
                    if r.clicked() {
                        k.new_name = row.name.clone();
                        k.focus_value = true;
                    }
                    return;
                }
                let r = ui.add(small(t("vault.delete")));
                let name = row.name.clone();
                a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || tf("vault.delete_a11y", &[("name", &name)]), None);
                if r.clicked() {
                    k.deleting = Some(row.name.clone());
                    k.replacing = None;
                    k.replace_value.wipe();
                }
                let r = ui.add(small(t("vault.replace")));
                a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || tf("vault.replace_a11y", &[("name", &name)]), None);
                if r.clicked() {
                    k.replacing = Some(row.name.clone());
                    k.deleting = None;
                    k.replace_value.wipe();
                }
                let r = ui.add(small(t("vault.copy")));
                a11y_view::name_node(ui.ctx(), r.id, Some(Role::Button), || tf("vault.copy_a11y", &[("name", &name)]), None);
                if r.clicked() {
                    *todo = Some(KeyDo::Copy(row.name.clone()));
                }
                r.on_hover_text(vault::reference(&row.name));
            });
        });
        if !row.note.is_empty() {
            ui.label(RichText::new(&row.note).size(10.5).color(muted));
        }
        let uses = if row.uses.is_empty() {
            t("vault.unused").to_string()
        } else {
            let places: Vec<String> = row.uses.iter().map(vault::Place::label).collect();
            tf("vault.used_in", &[("places", &places.join(" · "))])
        };
        ui.label(RichText::new(uses).size(10.5).color(muted));

        if k.replacing.as_deref() == Some(row.name.as_str()) {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("vault.new_value")).size(11.0).color(muted));
                let r = ui.add(
                    egui::TextEdit::singleline(k.replace_value.buffer())
                        .id(Id::unique(REPLACE_VALUE))
                        .password(true)
                        .desired_width(170.0),
                );
                let name = row.name.clone();
                a11y_view::name_node(ui.ctx(), r.id, None, || tf("vault.new_value_a11y", &[("name", &name)]), None);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let ready = !k.replace_value.is_empty();
                if ui.add_enabled(ready, egui::Button::new(RichText::new(t("vault.apply")).size(11.0))).clicked()
                    || (enter && ready)
                {
                    *todo = Some(KeyDo::Replace);
                }
                if ui.button(RichText::new(t("common.cancel")).size(11.0)).clicked() {
                    k.replacing = None;
                    k.replace_value.wipe();
                }
            });
        }
        if k.deleting.as_deref() == Some(row.name.as_str()) {
            ui.add_space(4.0);
            let body = if row.uses.is_empty() {
                t("vault.delete_unused").to_string()
            } else {
                tf("vault.delete_used", &[("n", &row.uses.len().to_string())])
            };
            ui.label(RichText::new(body).size(11.0).color(if row.uses.is_empty() { text } else { red }));
            ui.horizontal(|ui| {
                let del = egui::Button::new(RichText::new(t("vault.delete_ok")).size(11.0).color(Color32::WHITE)).fill(red);
                if ui.add(del).clicked() {
                    *todo = Some(KeyDo::Delete(row.name.clone()));
                }
                if ui.button(RichText::new(t("common.cancel")).size(11.0)).clicked() {
                    k.deleting = None;
                }
            });
        }
    }

    /// Hace lo pedido contra el llavero (al momento) y deja los campos ocultos vacíos.
    pub(super) fn keys_apply(&mut self, k: &mut KeysTab, d: KeyDo) {
        let result = match d {
            KeyDo::Add => {
                let replacing = crate::secrets::exists(&vault::normalize(&k.new_name));
                let note = vault::note_of(&vault::normalize(&k.new_name));
                match vault::store(&k.new_name, &mut k.new_value, &note) {
                    Ok(name) => {
                        k.new_name.clear();
                        let key = if replacing { "vault.replaced" } else { "vault.added" };
                        Ok(tf(key, &[("name", &name)]))
                    }
                    Err(e) => Err(e),
                }
            }
            KeyDo::Replace => {
                let Some(name) = k.replacing.clone() else { return };
                match vault::store(&name, &mut k.replace_value, &vault::note_of(&name)) {
                    Ok(name) => {
                        k.replacing = None;
                        Ok(tf("vault.replaced", &[("name", &name)]))
                    }
                    Err(e) => Err(e),
                }
            }
            KeyDo::Delete(name) => {
                k.deleting = None;
                crate::secrets::delete(&name).map(|_| tf("vault.deleted", &[("name", &name)]))
            }
            KeyDo::Copy(name) => {
                self.ctx.copy_text(vault::reference(&name));
                Ok(tf("secret.copied", &[("name", &name)]))
            }
        };
        // egui guarda copias del texto para deshacer: se sueltan junto con el campo.
        if k.new_value.is_empty() {
            self.ctx.data_mut(|m| m.remove::<egui::text_edit::TextEditState>(Id::unique(NEW_VALUE)));
        }
        if k.replace_value.is_empty() {
            self.ctx.data_mut(|m| m.remove::<egui::text_edit::TextEditState>(Id::unique(REPLACE_VALUE)));
        }
        k.refresh();
        match result {
            Ok(m) => {
                self.toast(m.clone());
                k.msg = Some((true, m));
            }
            Err(e) => k.msg = Some((false, tf("secret.error", &[("e", &e)]))),
        }
    }

    /// Al cerrar el panel: el estado de egui de los campos ocultos también se va.
    pub(super) fn keys_forget(&self) {
        for id in [NEW_VALUE, REPLACE_VALUE] {
            self.ctx.data_mut(|m| m.remove::<egui::text_edit::TextEditState>(Id::unique(id)));
        }
    }
}
