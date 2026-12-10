//! Sugerencias "prueba esto": tarjetas en el sidebar con un botón que lo aplica en el momento.
//! Los textos viven en i18n.rs (tip.<id>.title / .body / .button).

#[derive(Clone, Copy, Debug)]
pub enum TipAction {
    Theme(&'static str),
    Pet(&'static str),
    Launch(&'static str),
    SplitRight,
    OpenConfig,
    Palette,
    Search,
    QuickSelect,
    Review,
    Ship,
    NewTask,
    PrFeedback,
    Compose,
    Reader,
    Settings,
    None,
}

pub struct Tip {
    pub title: &'static str,
    pub body: &'static str,
    /// Clave del texto del botón (si la sugerencia tiene una acción).
    pub button: Option<&'static str>,
    pub action: TipAction,
}

macro_rules! tip {
    ($id:literal, $action:expr) => {
        Tip {
            title: concat!("tip.", $id, ".title"),
            body: concat!("tip.", $id, ".body"),
            button: Some(concat!("tip.", $id, ".button")),
            action: $action,
        }
    };
    ($id:literal) => {
        Tip { title: concat!("tip.", $id, ".title"), body: concat!("tip.", $id, ".body"), button: None, action: TipAction::None }
    };
}

pub const TIPS: &[Tip] = &[
    tip!("palette", TipAction::Palette),
    tip!("pet", TipAction::Pet("gato")),
    tip!("theme", TipAction::Theme("tokyo-night")),
    tip!("claude", TipAction::Launch("claude")),
    tip!("split", TipAction::SplitRight),
    tip!("search", TipAction::Search),
    tip!("links"),
    tip!("hints", TipAction::QuickSelect),
    tip!("review", TipAction::Review),
    tip!("ship", TipAction::Ship),
    tip!("tasks", TipAction::NewTask),
    tip!("prfb", TipAction::PrFeedback),
    tip!("compose", TipAction::Compose),
    tip!("reader", TipAction::Reader),
    tip!("drop_files"),
    tip!("drag"),
    tip!("cauce"),
    tip!("custom_pet", TipAction::OpenConfig),
    tip!("tokens"),
    tip!("agents", TipAction::Launch("codex")),
    tip!("edit"),
    tip!("ghost", TipAction::Pet("fantasma")),
    tip!("orchestrate"),
    tip!("layouts"),
    tip!("quick_terminal", TipAction::OpenConfig),
    tip!("settings", TipAction::Settings),
    tip!("schedule", TipAction::OpenConfig),
];

#[cfg(test)]
mod tests {
    #[test]
    fn every_tip_text_exists() {
        crate::i18n::set(crate::i18n::Lang::Es);
        for tip in super::TIPS {
            for key in [Some(tip.title), Some(tip.body), tip.button].into_iter().flatten() {
                assert_ne!(crate::i18n::t(key), key, "falta la traducción {key}");
            }
        }
    }
}
