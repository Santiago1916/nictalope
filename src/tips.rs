//! Sugerencias "prueba esto": tarjetas en el sidebar con un botón que lo aplica en el momento.

#[derive(Clone, Copy, Debug)]
pub enum TipAction {
    Theme(&'static str),
    Pet(&'static str),
    Launch(&'static str),
    SplitRight,
    OpenConfig,
    None,
}

pub struct Tip {
    pub title: &'static str,
    pub body: &'static str,
    pub action: TipAction,
    pub button: &'static str,
}

pub const TIPS: &[Tip] = &[
    Tip {
        title: "Adopta otra mascota",
        body: "El gato también reacciona a tus agentes: camina cuando trabajan y celebra cuando terminan.",
        action: TipAction::Pet("gato"),
        button: "Traer al gato",
    },
    Tip {
        title: "Temas en vivo",
        body: "Pasa el mouse por los temas del selector para verlos antes de elegir. ⌘⌥T salta al siguiente.",
        action: TipAction::Theme("tokyo-night"),
        button: "Probar tokyo-night",
    },
    Tip {
        title: "Claude en una pestaña",
        body: "⌘⇧T abre Claude Code. Si cierras nictalope, la conversación vuelve sola al reabrir.",
        action: TipAction::Launch("claude"),
        button: "Abrir Claude",
    },
    Tip {
        title: "Un agente a cada lado",
        body: "⌘D divide a la derecha y ⌘⇧D abajo. ⌘⌥← y ⌘⌥→ te mueven entre paneles.",
        action: TipAction::SplitRight,
        button: "Dividir ahora",
    },
    Tip {
        title: "Pestañas lado a lado",
        body: "Arrastra una pestaña (o una sesión del sidebar) sobre el terminal y suéltala: queda en vista dividida.",
        action: TipAction::None,
        button: "",
    },
    Tip {
        title: "¿Usas cauce?",
        body: "Si un repo tiene una instancia de cauce, el sidebar muestra la tarea de cada agente y lo que espera tu decisión.",
        action: TipAction::None,
        button: "",
    },
    Tip {
        title: "Dibuja tu propia mascota",
        body: "En [[pet.custom]] cada letra es un pixel. Guarda y aparece al instante.",
        action: TipAction::OpenConfig,
        button: "Abrir config",
    },
    Tip {
        title: "Tokens a la vista",
        body: "La barra de abajo muestra el contexto y el total de tokens de la sesión de Claude enfocada.",
        action: TipAction::None,
        button: "",
    },
    Tip {
        title: "Otros agentes",
        body: "Desde «Nueva sesión» lanzas Codex, Antigravity (agy) o Gemini. Agrega los tuyos en [[launchers]].",
        action: TipAction::Launch("codex"),
        button: "Abrir Codex",
    },
    Tip {
        title: "Edita como en macOS",
        body: "⌥← y ⌥→ saltan palabras, ⌘← y ⌘→ van al inicio y al final, ⌘⌫ borra la línea.",
        action: TipAction::None,
        button: "",
    },
    Tip {
        title: "Modo fantasma",
        body: "Un fantasma que pasea por abajo del terminal: cambia place = \"terminal\" en [pet].",
        action: TipAction::Pet("fantasma"),
        button: "Traer al fantasma",
    },
];
