//! Lector en markdown: las respuestas del agente, sacadas del transcript de Claude Code, para leerlas
//! con formato (la TUI corta los bloques de código y no deja copiarlos enteros).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::layout::PaneId;

/// Solo se lee el final del transcript (las conversaciones largas pesan decenas de MB).
const TAIL_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    /// Lo que escribiste.
    pub prompt: String,
    /// El texto de las respuestas del agente en ese turno (sin herramientas ni razonamiento).
    pub answer: String,
}

pub struct Reader {
    pub pane: PaneId,
    pub transcript: Option<PathBuf>,
    pub turns: Vec<Turn>,
    /// Turno que se está viendo.
    pub index: usize,
    /// Tamaño del transcript la última vez que se leyó (para recargar cuando crece).
    pub len: u64,
    pub cache: egui_commonmark::CommonMarkCache,
    pub scroll_to_top: bool,
}

impl Reader {
    pub fn new(pane: PaneId, transcript: Option<PathBuf>, fallback: Option<String>) -> Self {
        let mut r =
            Self { pane, transcript, turns: Vec::new(), index: 0, len: 0, cache: Default::default(), scroll_to_top: true };
        r.reload();
        if r.turns.is_empty()
            && let Some(text) = fallback.filter(|t| !t.trim().is_empty())
        {
            r.turns.push(Turn { prompt: String::new(), answer: text });
        }
        r.index = r.turns.len().saturating_sub(1);
        r
    }

    /// Vuelve a leer si el transcript creció. Si estabas en el último turno, sigue en el último.
    pub fn refresh(&mut self) -> bool {
        let Some(path) = &self.transcript else { return false };
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if len == self.len {
            return false;
        }
        let at_last = self.index + 1 >= self.turns.len();
        self.reload();
        if at_last {
            self.index = self.turns.len().saturating_sub(1);
            self.scroll_to_top = true;
        }
        true
    }

    fn reload(&mut self) {
        let Some(path) = &self.transcript else { return };
        self.len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if let Some(text) = read_tail(path) {
            let turns = parse(&text);
            if !turns.is_empty() {
                self.turns = turns;
                self.index = self.index.min(self.turns.len() - 1);
            }
        }
    }

    pub fn current(&self) -> Option<&Turn> {
        self.turns.get(self.index)
    }
}

pub(crate) fn read_tail(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        // La primera línea quedó cortada.
        let cut = text.find('\n').map(|i| i + 1).unwrap_or(text.len());
        text.drain(..cut);
    }
    Some(text)
}

/// Texto de un `content` que puede ser una cadena o una lista de bloques.
pub(crate) fn text_blocks(content: &Value) -> Vec<String> {
    match content {
        Value::String(s) => vec![s.clone()],
        Value::Array(items) => {
            items.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str().map(str::to_string)).collect()
        }
        _ => Vec::new(),
    }
}

/// Mensajes de usuario que no escribiste tú: comandos locales, avisos y recordatorios del sistema.
pub(crate) fn is_noise(text: &str) -> bool {
    let t = text.trim_start();
    t.is_empty()
        || t.starts_with("<command-")
        || t.starts_with("<local-command")
        || t.starts_with("<system-reminder>")
        || t.starts_with("Caveat:")
        || t.starts_with("[Request interrupted")
}

/// Arma los turnos (prompt → respuesta) de las líneas JSONL del transcript.
pub fn parse(jsonl: &str) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for line in jsonl.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        // Los subagentes y los mensajes internos no son parte de la conversación que ves.
        if v["isSidechain"] == true || v["isMeta"] == true || v["isCompactSummary"] == true {
            continue;
        }
        match v["type"].as_str() {
            Some("user") => {
                // Los resultados de herramientas también llegan como "user": no abren turno.
                let prompt = text_blocks(&v["message"]["content"]).join("\n\n");
                if !is_noise(&prompt) {
                    turns.push(Turn { prompt: prompt.trim().to_string(), answer: String::new() });
                }
            }
            Some("assistant") => {
                let Some(turn) = turns.last_mut() else { continue };
                for t in text_blocks(&v["message"]["content"]) {
                    let t = t.trim();
                    // Claude repite el mismo bloque en varias líneas mientras transmite.
                    if t.is_empty() || turn.answer.ends_with(t) {
                        continue;
                    }
                    if !turn.answer.is_empty() {
                        turn.answer.push_str("\n\n");
                    }
                    turn.answer.push_str(t);
                }
            }
            _ => {}
        }
    }
    turns.retain(|t| !t.answer.is_empty());
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_turns_from_a_transcript() {
        let jsonl = [
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"user","isMeta":true,"message":{"content":"Caveat: algo"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"Explica el carrito"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"…"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Voy a leerlo."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"..."}]}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"de un subagente"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"```rust\nfn total() {}\n```"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"```rust\nfn total() {}\n```"}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"text","text":"¿Y los cupones?"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Están en **descuentos.rs**."}]}}"#,
            r#"{"type":"user","message":{"content":"sin respuesta todavía"}}"#,
            "línea rota {",
        ]
        .join("\n");
        let turns = parse(&jsonl);
        assert_eq!(
            turns,
            vec![
                Turn { prompt: "Explica el carrito".into(), answer: "Voy a leerlo.\n\n```rust\nfn total() {}\n```".into() },
                Turn { prompt: "¿Y los cupones?".into(), answer: "Están en **descuentos.rs**.".into() },
            ]
        );
    }

    #[test]
    fn falls_back_to_the_last_message() {
        let r = Reader::new(1, None, Some("**hola**".into()));
        assert_eq!(r.current().map(|t| t.answer.as_str()), Some("**hola**"));
        assert_eq!(Reader::new(1, None, None).turns.len(), 0);
    }
}
