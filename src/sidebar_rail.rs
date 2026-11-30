//! El riel de solo íconos (`[sidebar] style = "rail"`, la distribución «Compacto»): una fila por
//! panel con el ícono o la inicial del agente en el color de su estado, un punto si tiene algo en
//! «Te necesitan» y un tooltip con lo que muestra la tarjeta del sidebar normal.
//!
//! Acá está lo que se decide sin dibujar (qué estado gana, qué glifo va, qué dice el tooltip); el
//! dibujo está en `app/sidebar_rail_view.rs`.

use crate::pane::Status;

/// El estado que pinta la fila del riel. Un panel puede estar en varios a la vez (pide permiso y
/// tiene el contexto alto): gana el primero de esta lista, el que más necesita de vos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RailState {
    /// Un pedido de permiso espera respuesta.
    Permission,
    /// El detector de atascos lo marcó (bucle de herramientas o errores repetidos).
    Stuck,
    /// Esperando tu input (ya lo viste).
    Waiting,
    /// Terminó y todavía no lo miraste.
    Done,
    /// Pasó el umbral de contexto (`[sidebar] context_warn`).
    ContextHigh,
    Working,
    Idle,
}

/// Lo que se sabe de un panel para elegir su estado en el riel.
#[derive(Clone, Copy, Debug, Default)]
pub struct Signals {
    pub permission: bool,
    pub stuck: bool,
    pub context_high: bool,
}

impl RailState {
    pub fn of(status: Status, s: Signals) -> Self {
        if s.permission {
            return RailState::Permission;
        }
        if s.stuck {
            return RailState::Stuck;
        }
        match status {
            Status::Waiting => RailState::Waiting,
            Status::Done => RailState::Done,
            _ if s.context_high => RailState::ContextHigh,
            Status::Working => RailState::Working,
            Status::Idle => RailState::Idle,
        }
    }

    /// Clave i18n del nombre del estado (el de las tarjetas cuando existe).
    pub fn label_key(self) -> &'static str {
        match self {
            RailState::Permission => "status.permission",
            RailState::Stuck => "rail.stuck",
            RailState::Waiting => "status.waiting",
            RailState::Done => "status.done",
            RailState::ContextHigh => "rail.context",
            RailState::Working => "status.working",
            RailState::Idle => "rail.idle",
        }
    }
}

/// El glifo de la fila: ✻ para Claude (como en las tarjetas), la inicial del agente para los
/// demás (C de codex, G de gemini…) y, en un shell, la inicial de su nombre (si es una ruta, la de
/// su última carpeta: `~/proyectos/carrito` → C).
pub fn glyph(agent: Option<&str>, name: &str) -> String {
    let last = name.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(name);
    match agent {
        Some("claude") => "✻".into(),
        Some(a) => initial(a).unwrap_or_else(|| "✦".into()),
        None => initial(last).or_else(|| initial(name)).unwrap_or_else(|| "›".into()),
    }
}

/// La primera letra o número, en mayúscula (salta `~/`, comillas y demás).
fn initial(s: &str) -> Option<String> {
    s.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect())
}

/// Lo que dice el tooltip de una fila: nombre, estado y lo demás de la tarjeta.
#[derive(Clone, Debug, Default)]
pub struct Tip {
    pub name: String,
    /// El estado que pinta la fila, ya traducido.
    pub state: String,
    /// El subtítulo de la tarjeta (agente, tareas, cola…), si dice algo más que el estado.
    pub sub: String,
    /// Rama (con ⧉ si es un worktree) o el commit suelto.
    pub branch: Option<String>,
    pub cost: Option<String>,
    pub profile: Option<String>,
    /// Avisos: el de atascado, el de contexto, los pedidos en «Te necesitan».
    pub notes: Vec<String>,
}

impl Tip {
    /// Las líneas debajo del nombre (el nombre va aparte, en negrita).
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![self.state.clone()];
        let sub = self.sub.trim();
        if !sub.is_empty() && !sub.eq_ignore_ascii_case(self.state.trim()) {
            out.push(sub.to_string());
        }
        let mut meta = Vec::new();
        if let Some(b) = &self.branch {
            meta.push(format!("⎇ {b}"));
        }
        if let Some(c) = &self.cost {
            meta.push(c.clone());
        }
        if let Some(p) = &self.profile {
            meta.push(format!("● {p}"));
        }
        if !meta.is_empty() {
            out.push(meta.join("  ·  "));
        }
        out.extend(self.notes.iter().cloned());
        out
    }

    /// El nombre accesible de la fila: «nombre, estado», como las tarjetas.
    pub fn a11y(&self) -> String {
        format!("{}, {}", self.name, self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_that_needs_you_most_wins() {
        let none = Signals::default();
        let all = Signals { permission: true, stuck: true, context_high: true };
        assert_eq!(RailState::of(Status::Working, all), RailState::Permission);
        assert_eq!(RailState::of(Status::Waiting, Signals { permission: false, ..all }), RailState::Stuck);
        // Esperándote o listo ganan al contexto alto; trabajando o inactivo, no.
        let ctx = Signals { context_high: true, ..none };
        assert_eq!(RailState::of(Status::Waiting, ctx), RailState::Waiting);
        assert_eq!(RailState::of(Status::Done, ctx), RailState::Done);
        assert_eq!(RailState::of(Status::Working, ctx), RailState::ContextHigh);
        assert_eq!(RailState::of(Status::Idle, ctx), RailState::ContextHigh);
        assert_eq!(RailState::of(Status::Working, none), RailState::Working);
        assert_eq!(RailState::of(Status::Idle, none), RailState::Idle);
        // El orden del enum es el de prioridad.
        assert!(RailState::Permission < RailState::Stuck && RailState::ContextHigh < RailState::Working);
    }

    #[test]
    fn every_state_has_a_label_in_every_language() {
        let states = [
            RailState::Permission,
            RailState::Stuck,
            RailState::Waiting,
            RailState::Done,
            RailState::ContextHigh,
            RailState::Working,
            RailState::Idle,
        ];
        for lang in crate::i18n::Lang::ALL {
            crate::i18n::set(lang);
            for s in states {
                assert_ne!(crate::i18n::t(s.label_key()), s.label_key(), "{s:?} sin traducción");
            }
        }
        crate::i18n::set(crate::i18n::Lang::Es);
    }

    #[test]
    fn glyph_is_the_agent_icon_or_an_initial() {
        assert_eq!(glyph(Some("claude"), "refactor"), "✻");
        assert_eq!(glyph(Some("codex"), "refactor"), "C");
        assert_eq!(glyph(Some("gemini"), "x"), "G");
        assert_eq!(glyph(None, "~/carrito"), "C");
        assert_eq!(glyph(None, "/private/tmp/tienda-web/"), "T");
        assert_eq!(glyph(None, "npm run dev"), "N");
        assert_eq!(glyph(None, "ñandú"), "Ñ");
        assert_eq!(glyph(None, "~/"), "›");
        assert_eq!(glyph(Some(""), "x"), "✦");
    }

    #[test]
    fn tooltip_shows_what_the_card_shows() {
        let tip = Tip {
            name: "refactor carrito".into(),
            state: "Trabajando".into(),
            sub: "claude · Trabajando · tareas 2/5".into(),
            branch: Some("feat/cupones ⧉".into()),
            cost: Some("$1.25".into()),
            profile: None,
            notes: vec!["contexto 91 %".into()],
        };
        assert_eq!(
            tip.lines(),
            vec!["Trabajando", "claude · Trabajando · tareas 2/5", "⎇ feat/cupones ⧉  ·  $1.25", "contexto 91 %"]
        );
        assert_eq!(tip.a11y(), "refactor carrito, Trabajando");
        // Un subtítulo que solo repite el estado no se muestra dos veces; sin git ni costo, sin esa línea.
        let plain = Tip { name: "zsh".into(), state: "inactivo".into(), sub: "Inactivo".into(), ..Default::default() };
        assert_eq!(plain.lines(), vec!["inactivo"]);
    }
}
