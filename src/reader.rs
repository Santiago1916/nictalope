//! Lector en markdown: las respuestas del agente, sacadas del transcript de Claude Code, para leerlas
//! con formato (la TUI corta los bloques de código y no deja copiarlos enteros). También muestra un
//! archivo `.md` con formato (⌘ + clic en su ruta en el terminal), y se recarga si el archivo cambia.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;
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
    /// Offset hasta donde se leyó el transcript (para leer solo lo nuevo cuando crece).
    pub len: u64,
    pending_prompt: Option<String>,
    pub cache: egui_commonmark::CommonMarkCache,
    pub scroll_to_top: bool,
    /// Con un archivo en vez de un transcript: su ruta, su fecha de modificación y los que se dejaron
    /// atrás siguiendo enlaces (para volver).
    pub file: Option<PathBuf>,
    modified: Option<std::time::SystemTime>,
    pub back: Vec<PathBuf>,
}

/// Lo más que se lee de un archivo markdown (uno más grande se corta, avisando).
const FILE_MAX: u64 = 2 * 1024 * 1024;

/// Si la ruta es un archivo markdown (por la extensión).
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["md", "markdown", "mdown", "mkd"].iter().any(|m| e.eq_ignore_ascii_case(m)))
}

/// El texto de un archivo markdown, cortado a [`FILE_MAX`].
fn read_markdown(path: &Path) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut bytes = Vec::new();
    f.take(FILE_MAX).read_to_end(&mut bytes).ok()?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if len > FILE_MAX {
        text.push_str("\n\n…");
    }
    Some(text)
}

/// Adónde lleva un enlace del markdown: `None` si es una dirección web, de correo o un ancla (lo
/// abre el sistema o no hace nada); si no, la ruta del archivo, relativa a `base` (la carpeta del
/// archivo que se lee o la del panel), sin el `#ancla`.
pub fn link_target(url: &str, base: Option<&Path>) -> Option<PathBuf> {
    if url.starts_with('#') || url.contains("://") && !url.starts_with("file://") || url.starts_with("mailto:") {
        return None;
    }
    let path = url.strip_prefix("file://").unwrap_or(url);
    let path = path.split('#').next().unwrap_or(path);
    if path.is_empty() {
        return None;
    }
    let path = Path::new(path);
    Some(match base {
        Some(b) if path.is_relative() => b.join(path),
        _ => path.to_path_buf(),
    })
}

impl Reader {
    pub fn new(pane: PaneId, transcript: Option<PathBuf>, fallback: Option<String>) -> Self {
        let mut r = Self {
            pane,
            transcript,
            turns: Vec::new(),
            index: 0,
            len: 0,
            pending_prompt: None,
            cache: Default::default(),
            scroll_to_top: true,
            file: None,
            modified: None,
            back: Vec::new(),
        };
        r.reload();
        if r.turns.is_empty()
            && let Some(text) = fallback.filter(|t| !t.trim().is_empty())
        {
            r.turns.push(Turn { prompt: String::new(), answer: text });
        }
        r.index = r.turns.len().saturating_sub(1);
        r
    }

    /// Un archivo markdown con formato. `None` si no se puede leer.
    pub fn from_file(pane: PaneId, path: PathBuf) -> Option<Self> {
        let mut r = Self::new(pane, None, None);
        r.load_file(path)?;
        Some(r)
    }

    /// Cambia al archivo `path` (al abrirlo o siguiendo un enlace).
    pub fn load_file(&mut self, path: PathBuf) -> Option<()> {
        let text = read_markdown(&path)?;
        self.modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        self.turns = vec![Turn { prompt: String::new(), answer: text }];
        self.index = 0;
        self.file = Some(path);
        self.cache = Default::default();
        self.scroll_to_top = true;
        Some(())
    }

    /// Vuelve al archivo de antes de seguir un enlace.
    pub fn go_back(&mut self) {
        while let Some(prev) = self.back.pop() {
            if self.load_file(prev).is_some() {
                return;
            }
        }
    }

    /// Vuelve a leer si el transcript creció (o el archivo cambió). Si estabas en el último turno,
    /// sigue en el último.
    pub fn refresh(&mut self) -> bool {
        if let Some(path) = &self.file {
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            if modified == self.modified {
                return false;
            }
            self.modified = modified;
            let Some(text) = read_markdown(path) else { return false };
            self.turns = vec![Turn { prompt: String::new(), answer: text }];
            return true;
        }
        let Some(path) = self.transcript.clone() else { return false };
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if len == self.len {
            return false;
        }
        let at_last = self.index + 1 >= self.turns.len();
        if len < self.len || self.len == 0 {
            self.reload();
        } else if !self.read_appended(&path, len) {
            return false;
        }
        if at_last && !self.turns.is_empty() {
            self.index = self.turns.len() - 1;
            self.scroll_to_top = true;
        } else if !self.turns.is_empty() {
            self.index = self.index.min(self.turns.len() - 1);
        }
        true
    }

    fn reload(&mut self) {
        let Some(path) = &self.transcript else { return };
        let Some((text, end_offset)) = read_tail_with_len(path) else { return };
        self.len = end_offset;
        let (turns, pending) = parse_state(&text);
        self.pending_prompt = pending;
        if !turns.is_empty() {
            self.turns = turns;
            self.index = self.index.min(self.turns.len() - 1);
        }
    }

    fn read_appended(&mut self, path: &Path, len: u64) -> bool {
        let Ok(mut f) = std::fs::File::open(path) else { return false };
        if f.seek(SeekFrom::Start(self.len)).is_err() {
            return false;
        }
        let mut reader = BufReader::new(f.take(len - self.len));
        let mut buf = Vec::new();
        let mut changed = false;
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 || buf.last() != Some(&b'\n') {
                break;
            }
            self.len += n as u64;
            feed_line(&mut self.turns, &mut self.pending_prompt, &String::from_utf8_lossy(&buf));
            changed = true;
        }
        changed
    }

    pub fn current(&self) -> Option<&Turn> {
        self.turns.get(self.index)
    }
}

pub(crate) fn read_tail_with_len(path: &Path) -> Option<(String, u64)> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.read_to_end(&mut buf).ok()?;
    // Si la última línea no termina en `\n` y todavía no es JSON válido (escritura a medias),
    // dejamos el offset antes de ella para releerla entera cuando llegue su salto de línea.
    let usable_end = if !buf.is_empty() && buf.last() != Some(&b'\n') {
        let line_start = buf.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        if serde_json::from_slice::<serde::de::IgnoredAny>(&buf[line_start..]).is_ok() { buf.len() } else { line_start }
    } else {
        buf.len()
    };
    let final_offset = start + usable_end as u64;
    let cut = if start > 0 { buf[..usable_end].iter().position(|&b| b == b'\n').map_or(usable_end, |i| i + 1) } else { 0 };
    let text = if cut == 0 && usable_end == buf.len() {
        String::from_utf8(buf).unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned())
    } else {
        String::from_utf8_lossy(&buf[cut..usable_end]).into_owned()
    };
    Some((text, final_offset))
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

#[derive(Deserialize)]
struct ReaderLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "isMeta", default)]
    is_meta: bool,
    #[serde(rename = "isCompactSummary", default)]
    is_compact: bool,
    message: Option<ReaderMessage>,
}

#[derive(Deserialize)]
struct ReaderMessage {
    content: Option<ContentBlocks<ReaderBlock>>,
}

/// Deserializador en streaming para `message.content` (cadena o arreglo de bloques) sin
/// `#[serde(untagged)]`, que en `serde` copia todo el árbol JSON en memoria antes de elegir variante.
pub(crate) enum ContentBlocks<B> {
    Text(String),
    Blocks(Vec<B>),
    Other,
}

impl<'de, B: Deserialize<'de>> Deserialize<'de> for ContentBlocks<B> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V<B>(std::marker::PhantomData<B>);
        impl<'de, B: Deserialize<'de>> serde::de::Visitor<'de> for V<B> {
            type Value = ContentBlocks<B>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("string or array of blocks")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ContentBlocks::Text(v.to_string()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(ContentBlocks::Text(v))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(16));
                while let Some(item) = seq.next_element::<B>()? {
                    out.push(item);
                }
                Ok(ContentBlocks::Blocks(out))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(ContentBlocks::Other)
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(ContentBlocks::Other)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
                Ok(ContentBlocks::Other)
            }
        }
        deserializer.deserialize_any(V(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
struct ReaderBlock {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
}

fn content_texts(content: Option<ContentBlocks<ReaderBlock>>) -> Vec<String> {
    match content {
        Some(ContentBlocks::Text(s)) => vec![s],
        Some(ContentBlocks::Blocks(items)) => {
            items.into_iter().filter(|b| b.kind.as_deref() == Some("text")).filter_map(|b| b.text).collect()
        }
        _ => Vec::new(),
    }
}

fn feed_line(turns: &mut Vec<Turn>, pending_prompt: &mut Option<String>, line: &str) {
    if !line.contains("\"user\"") && !line.contains("\"assistant\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<ReaderLine>(line) else { return };
    // Los subagentes y los mensajes internos no son parte de la conversación que ves.
    if v.is_sidechain || v.is_meta || v.is_compact {
        return;
    }
    let content = v.message.and_then(|m| m.content);
    match v.kind.as_deref() {
        Some("user") => {
            // Los resultados de herramientas también llegan como "user": no abren turno.
            let prompt = content_texts(content).join("\n\n");
            if !is_noise(&prompt) {
                *pending_prompt = Some(prompt.trim().to_string());
            }
        }
        Some("assistant") => {
            for t in content_texts(content) {
                let t = t.trim();
                if t.is_empty() {
                    continue;
                }
                if let Some(prompt) = pending_prompt.take() {
                    turns.push(Turn { prompt, answer: String::new() });
                }
                let Some(turn) = turns.last_mut() else { continue };
                // Claude repite el mismo bloque en varias líneas mientras transmite.
                if turn.answer.ends_with(t) {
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

fn parse_state(jsonl: &str) -> (Vec<Turn>, Option<String>) {
    let mut turns: Vec<Turn> = Vec::new();
    let mut pending: Option<String> = None;
    for line in jsonl.lines() {
        feed_line(&mut turns, &mut pending, line);
    }
    (turns, pending)
}

/// Arma los turnos (prompt → respuesta) de las líneas JSONL del transcript.
#[cfg(test)]
pub fn parse(jsonl: &str) -> Vec<Turn> {
    parse_state(jsonl).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_files_are_recognized_by_extension() {
        assert!(is_markdown(Path::new("docs/IDEAS.md")));
        assert!(is_markdown(Path::new("README.MARKDOWN")));
        assert!(!is_markdown(Path::new("src/main.rs")));
        assert!(!is_markdown(Path::new("md")));
    }

    #[test]
    fn links_resolve_from_the_file_folder() {
        let base = Path::new("/repo");
        assert_eq!(link_target("docs/IDEAS.md", Some(base)), Some(PathBuf::from("/repo/docs/IDEAS.md")));
        assert_eq!(link_target("../x.md#parte", Some(Path::new("/repo/docs"))), Some(PathBuf::from("/repo/docs/../x.md")));
        assert_eq!(link_target("/abs/a.md", Some(base)), Some(PathBuf::from("/abs/a.md")));
        assert_eq!(link_target("file:///abs/b.md", Some(base)), Some(PathBuf::from("/abs/b.md")));
        assert_eq!(link_target("https://example.com/a.md", Some(base)), None);
        assert_eq!(link_target("mailto:a@b.c", Some(base)), None);
        assert_eq!(link_target("#seccion", Some(base)), None);
    }

    #[test]
    fn a_markdown_file_opens_and_reloads_when_it_changes() {
        let dir = std::env::temp_dir().join(format!("nictalope-reader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("NOTAS.md");
        std::fs::write(&path, "# Uno").unwrap();
        let mut r = Reader::from_file(1, path.clone()).expect("readable");
        assert_eq!(r.current().map(|t| t.answer.as_str()), Some("# Uno"));
        assert!(!r.refresh(), "unchanged");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "# Dos").unwrap();
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(2)).unwrap();
        assert!(r.refresh());
        assert_eq!(r.current().map(|t| t.answer.as_str()), Some("# Dos"));
        assert!(Reader::from_file(1, dir.join("no-existe.md")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn incremental_refresh_appends_turns_without_full_reload() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("nictalope-reader-inc-{}", uuid::Uuid::new_v4().simple()));
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, r#"{{"type":"user","message":{{"content":"Hola"}}}}"#).unwrap();
        writeln!(f, r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Mundo"}}]}}}}"#).unwrap();
        writeln!(f, r#"{{"type":"user","message":{{"content":"Segundo turno"}}}}"#).unwrap();
        drop(f);

        let mut r = Reader::new(1, Some(path.clone()), None);
        assert_eq!(r.turns.len(), 1);
        assert!(!r.refresh());

        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Respuesta 2"}}]}}}}"#).unwrap();
        drop(f);

        assert!(r.refresh());
        assert_eq!(r.turns.len(), 2);
        assert_eq!(r.turns[1].prompt, "Segundo turno");
        assert_eq!(r.turns[1].answer, "Respuesta 2");
        let _ = std::fs::remove_file(&path);
    }
}
