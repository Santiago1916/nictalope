//! Voice conversation mode (`[voice]`, opt-in):
//! - Native, zero-dependency text-to-speech (`Speaker`: `say` on macOS, `spd-say`/`espeak-ng` on
//!   Linux, `System.Speech` on Windows) to read agent replies and approval requests aloud.
//! - Desktop microphone dictation (`Dictation`: native `SFSpeechRecognizer` + `AVAudioEngine` on
//!   macOS, or any user-configured local `[voice] stt_cmd` such as `whisper-cli` on any OS).
//! - Markdown/code stripping and `[secrets] mask` redaction (`clean_for_speech`) so neither code
//!   blocks nor secrets are ever read aloud.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use crate::i18n::Lang;

/// Default maximum spoken length per agent reply so voice mode stays concise and natural.
pub const MAX_SPEECH_CHARS: usize = 420;

/// `[voice]` section in `config.toml`.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct VoiceConfig {
    /// Read agent replies aloud automatically when a turn finishes (`Stop`).
    pub speak_replies: bool,
    /// Read pending permission requests aloud ("Te necesitan").
    pub speak_approvals: bool,
    /// Automatically press Enter after dictating a prompt (hands-free mode).
    pub auto_send: bool,
    /// BCP-47 locale for dictation and browser TTS (empty = follow nictalope UI language).
    pub language: String,
    /// Optional OS TTS voice name (e.g. `"Paulina"`, `"Monica"`, `"Samantha"` on macOS).
    pub voice: String,
    /// Optional custom local speech-to-text command (prints transcript to stdout).
    pub stt_cmd: String,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            speak_replies: false,
            speak_approvals: false,
            auto_send: true,
            language: String::new(),
            voice: String::new(),
            stt_cmd: String::new(),
        }
    }
}

/// Resolves the BCP-47 locale to use for speech recognition and synthesis.
pub fn resolve_locale(configured: &str, ui_lang: Lang) -> String {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    match ui_lang {
        Lang::Es => "es-ES".into(),
        Lang::En => "en-US".into(),
        Lang::Pt => "pt-BR".into(),
    }
}

/// Maps a short spoken phrase to a permission approval decision (`"allow"`, `"session"`, or `"deny"`)
/// when an agent is waiting for confirmation. Returns `None` for normal prompts.
pub fn parse_voice_decision(spoken: &str) -> Option<&'static str> {
    let norm = spoken
        .trim()
        .to_lowercase()
        .replace(['.', ',', '!', '?', '¡', '¿'], "")
        .replace('í', "i")
        .replace('ó', "o")
        .replace('á', "a")
        .replace('é', "e")
        .replace('ú', "u");
    let norm = norm.trim();
    match norm {
        "si" | "permitir" | "aprobar" | "aprueba" | "dale" | "adelante" | "ok" | "yes" | "allow" | "approve" | "sim" => {
            Some("allow")
        }
        "en la sesion" | "toda la sesion" | "siempre" | "para la sesion" | "for session" | "always" | "session" | "na sessao" => {
            Some("session")
        }
        "no" | "denegar" | "rechazar" | "cancelar" | "para" | "deny" | "reject" | "cancel" | "nao" | "negar" => Some("deny"),
        _ => None,
    }
}

/// Builds a clear spoken prompt when an agent needs a decision from the user.
pub fn format_approval_speech(agent: &str, tool: &str, summary: &str, ui_lang: Lang, mask_secrets: bool) -> String {
    let clean_sum = clean_for_speech(summary, 120, mask_secrets);
    match ui_lang {
        Lang::Es => {
            if clean_sum.is_empty() {
                format!("{agent} necesita una decisión para {tool}. ¿Permitir, en la sesión o denegar?")
            } else {
                format!("{agent} necesita una decisión para {tool}: {clean_sum}. ¿Permitir, en la sesión o denegar?")
            }
        }
        Lang::En => {
            if clean_sum.is_empty() {
                format!("{agent} needs a decision for {tool}. Allow, for session, or deny?")
            } else {
                format!("{agent} needs a decision for {tool}: {clean_sum}. Allow, for session, or deny?")
            }
        }
        Lang::Pt => {
            if clean_sum.is_empty() {
                format!("{agent} precisa de uma decisão para {tool}. Permitir, na sessão ou negar?")
            } else {
                format!("{agent} precisa de uma decisão para {tool}: {clean_sum}. Permitir, na sessão ou negar?")
            }
        }
    }
}

/// Prepares agent markdown/text for natural speech: redacts secrets if requested, drops fenced
/// code blocks and URLs, strips markdown punctuation, and trims cleanly to `max_chars`.
pub fn clean_for_speech(raw: &str, max_chars: usize, mask_secrets: bool) -> String {
    let base = if mask_secrets { crate::secrets_guard::redact(raw) } else { raw.to_string() };
    let mut out = String::with_capacity(base.len().min(max_chars + 64));
    let mut in_fence = false;

    for line in base.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            continue;
        }
        let cleaned = strip_markdown_line(trimmed);
        if cleaned.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&cleaned);
        if out.chars().count() >= max_chars + 80 {
            break;
        }
    }

    truncate_speech(&out, max_chars)
}

fn strip_markdown_line(line: &str) -> String {
    // Strip heading markers and list bullets.
    let s = line.trim_start_matches('#').trim_start();
    let s = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")).or_else(|| s.strip_prefix("• ")).unwrap_or(s);

    // Replace markdown links `[label](url)` with `label`.
    let mut no_links = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        no_links.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find("](") {
            let label = &after_open[..close];
            let after_mid = &after_open[close + 2..];
            if let Some(end) = after_mid.find(')') {
                no_links.push_str(label);
                rest = &after_mid[end + 1..];
                continue;
            }
        }
        no_links.push('[');
        rest = after_open;
    }
    no_links.push_str(rest);

    // Drop raw URLs and markdown emphasis/backticks.
    let mut words = Vec::new();
    for w in no_links.split_whitespace() {
        if w.starts_with("http://") || w.starts_with("https://") || w.starts_with("file://") {
            continue;
        }
        let w = w.replace(['`', '*', '_'], "");
        if !w.is_empty() {
            words.push(w);
        }
    }
    words.join(" ")
}

fn truncate_speech(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.trim().to_string();
    }
    let slice: String = text.chars().take(max_chars).collect();
    if let Some(pos) = slice.rfind(['.', '!', '?']).filter(|&p| p > slice.len() / 2) {
        return slice[..=pos].trim().to_string();
    }
    if let Some(pos) = slice.rfind(' ') {
        return format!("{}…", slice[..pos].trim());
    }
    format!("{}…", slice.trim())
}

// ------------------------------------------------------------------ native TTS

/// Interruptible OS text-to-speech handle.
#[derive(Default, Clone)]
pub struct Speaker {
    child: Arc<Mutex<Option<Child>>>,
}

impl Speaker {
    pub fn speak(&self, text: &str, voice: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.stop();
        let Some(mut child) = spawn_tts(voice) else { return };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if let Ok(mut guard) = self.child.lock() {
            *guard = Some(child);
        }
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn is_speaking(&self) -> bool {
        let Ok(mut guard) = self.child.lock() else { return false };
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(None) => return true,
                _ => *guard = None,
            }
        }
        false
    }
}

fn spawn_tts(voice: &str) -> Option<Child> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("/usr/bin/say");
        if !voice.trim().is_empty() {
            cmd.args(["-v", voice.trim()]);
        }
        cmd.args(["-f", "-"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn().ok()
    }
    #[cfg(target_os = "linux")]
    {
        let _ = voice;
        for (bin, args) in [("spd-say", &["-e"][..]), ("espeak-ng", &["--stdin"][..]), ("espeak", &["--stdin"][..])] {
            if let Ok(child) =
                Command::new(bin).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
            {
                return Some(child);
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let _ = voice;
        let ps = "Add-Type -AssemblyName System.Speech; $t=[Console]::In.ReadToEnd(); $s=New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.Speak($t)";
        Command::new("powershell")
            .args(["-NoProfile", "-Command", ps])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    }
}

// ------------------------------------------------------------------ desktop STT

#[derive(Debug, Clone)]
pub enum DictationEvent {
    Partial(String),
    Final(String),
    Error(String),
}

/// Active desktop microphone dictation session.
pub struct Dictation {
    pub rx: Receiver<DictationEvent>,
    stop_tx: Mutex<Option<std::process::ChildStdin>>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Dictation {
    /// Starts listening from the desktop microphone.
    /// Uses `[voice] stt_cmd` if configured; otherwise native macOS `SFSpeechRecognizer`.
    pub fn start(locale: &str, stt_cmd: &str, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let mut child = if !stt_cmd.trim().is_empty() { spawn_custom_stt(stt_cmd)? } else { spawn_native_stt(locale)? };
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("no stdout on speech recognizer")?;
        let stderr = child.stderr.take();
        let child_arc = Arc::new(Mutex::new(Some(child)));
        let child_ref = child_arc.clone();
        let (tx, rx) = mpsc::channel();

        std::thread::Builder::new()
            .name("nictalope-voice-stt".into())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                let mut last_partial = String::new();
                let mut got_final = false;
                for line in reader.lines().map_while(Result::ok) {
                    if let Some(p) = line.strip_prefix("PARTIAL:") {
                        last_partial = p.trim().to_string();
                        let _ = tx.send(DictationEvent::Partial(last_partial.clone()));
                        wake();
                    } else if let Some(f) = line.strip_prefix("FINAL:") {
                        got_final = true;
                        let _ = tx.send(DictationEvent::Final(f.trim().to_string()));
                        wake();
                    } else if let Some(e) = line.strip_prefix("ERR:") {
                        got_final = true;
                        let _ = tx.send(DictationEvent::Error(e.trim().to_string()));
                        wake();
                    } else if !line.trim().is_empty() {
                        last_partial = line.trim().to_string();
                    }
                }
                if !got_final {
                    if !last_partial.is_empty() {
                        let _ = tx.send(DictationEvent::Final(last_partial));
                    } else if let Some(mut se) = stderr {
                        let mut err = String::new();
                        let _ = std::io::Read::read_to_string(&mut se, &mut err);
                        if !err.trim().is_empty() {
                            let _ = tx.send(DictationEvent::Error(err.lines().next().unwrap_or("").trim().to_string()));
                        } else {
                            let _ = tx.send(DictationEvent::Final(String::new()));
                        }
                    } else {
                        let _ = tx.send(DictationEvent::Final(String::new()));
                    }
                    wake();
                }
                if let Ok(mut g) = child_ref.lock()
                    && let Some(mut c) = g.take()
                {
                    let _ = c.wait();
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Self { rx, stop_tx: Mutex::new(stdin), child: child_arc })
    }

    /// Signals the recognizer to finish and emit its `Final` transcript.
    pub fn finish(&self) {
        if let Ok(mut g) = self.stop_tx.lock()
            && let Some(mut stdin) = g.take()
        {
            let _ = stdin.write_all(b"stop\n");
            let _ = stdin.flush();
            drop(stdin);
        }
    }

    /// Forcefully cancels dictation without waiting.
    pub fn cancel(&self) {
        let _ = self.stop_tx.lock().map(|mut g| g.take());
        if let Ok(mut g) = self.child.lock()
            && let Some(mut c) = g.take()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn spawn_custom_stt(cmd_str: &str) -> Result<Child, String> {
    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", cmd_str]);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd_str]);
        c
    };
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
const MACOS_STT_SWIFT: &str = r#"
import Foundation
import AVFoundation
import Speech

setbuf(stdout, nil)
let args = CommandLine.arguments
let isFileMode = args.count > 2 && args[1] == "--file"
let filePath = isFileMode ? args[2] : ""
let localeId = isFileMode ? (args.count > 3 ? args[3] : "es-ES") : (args.count > 1 ? args[1] : "es-ES")
let sem = DispatchSemaphore(value: 0)
var authStatus: SFSpeechRecognizerAuthorizationStatus = .notDetermined
SFSpeechRecognizer.requestAuthorization { status in
    authStatus = status
    sem.signal()
}
sem.wait()
guard authStatus == .authorized else {
    print("ERR:Permiso de reconocimiento de voz denegado en macOS (Ajustes del Sistema > Privacidad > Reconocimiento de voz).")
    exit(1)
}
guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: localeId)), recognizer.isAvailable else {
    print("ERR:Reconocedor de voz no disponible para \(localeId).")
    exit(1)
}

if isFileMode {
    let url = URL(fileURLWithPath: filePath)
    let req = SFSpeechURLRecognitionRequest(url: url)
    let fileSem = DispatchSemaphore(value: 0)
    var best = ""
    var done = false
    recognizer.recognitionTask(with: req) { result, error in
        if let r = result {
            best = r.bestTranscription.formattedString
            if r.isFinal && !done {
                done = true
                print("FINAL:\(best)")
                fileSem.signal()
            }
        }
        if let _ = error, !done {
            done = true
            print("FINAL:\(best)")
            fileSem.signal()
        }
    }
    _ = fileSem.wait(timeout: .now() + 25.0)
    if !done { print("FINAL:\(best)") }
    exit(0)
}

let engine = AVAudioEngine()
let request = SFSpeechAudioBufferRecognitionRequest()
request.shouldReportPartialResults = true
let inputNode = engine.inputNode
let format = inputNode.outputFormat(forBus: 0)
inputNode.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
    request.append(buffer)
}

var latest = ""
let doneSem = DispatchSemaphore(value: 0)
var finished = false

let task = recognizer.recognitionTask(with: request) { result, error in
    if let r = result {
        latest = r.bestTranscription.formattedString
        print("PARTIAL:\(latest)")
        if r.isFinal && !finished {
            finished = true
            print("FINAL:\(latest)")
            doneSem.signal()
        }
    }
    if let _ = error, !finished {
        finished = true
        print("FINAL:\(latest)")
        doneSem.signal()
    }
}

engine.prepare()
do {
    try engine.start()
} catch {
    print("ERR:No se pudo abrir el micrófono: \(error.localizedDescription)")
    exit(1)
}

DispatchQueue.global().async {
    _ = readLine()
    engine.stop()
    inputNode.removeTap(onBus: 0)
    request.endAudio()
    DispatchQueue.global().asyncAfter(deadline: .now() + 1.5) {
        if !finished {
            finished = true
            task.cancel()
            print("FINAL:\(latest)")
            doneSem.signal()
        }
    }
}

doneSem.wait()
"#;

#[cfg(target_os = "macos")]
const MACOS_VOICE_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>io.github.santiago1916.nictalope.voice</string>
  <key>CFBundleName</key><string>nictalope-voice</string>
  <key>CFBundleExecutable</key><string>nictalope-voice</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSUIElement</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>nictalope usa el micrófono para dictar prompts a tus agentes de IA.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>nictalope usa el reconocimiento de voz para transcribir lo que dictas.</string>
</dict>
</plist>
"#;

#[cfg(target_os = "macos")]
const MACOS_VOICE_VER: &str = "v2";

/// Transcribes a recorded audio file (m4a/mp4/webm/wav) locally on macOS using `NictalopeVoice.app`
/// (`SFSpeechURLRecognitionRequest`). Used when a mobile browser (like iOS Safari) sends recorded
/// audio via `POST /voice` instead of Web Speech API.
pub fn transcribe_file(path: &std::path::Path, locale: &str) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let bin = ensure_macos_voice_helper()?;
        let out = Command::new(bin)
            .args(["--file", &path.to_string_lossy(), locale])
            .output()
            .map_err(|e| format!("no se pudo transcribir audio: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if let Some(f) = line.strip_prefix("FINAL:") {
                return Ok(f.trim().to_string());
            }
            if let Some(e) = line.strip_prefix("ERR:") {
                return Err(e.trim().to_string());
            }
        }
        Err("no se pudo reconocer texto en el audio".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, locale);
        Err("La transcripción de audio en servidor solo está disponible en macOS por ahora.".into())
    }
}

/// Compiles and caches `<data_dir>/voice/NictalopeVoice.app` with `Info.plist` privacy keys so
/// macOS TCC prompts cleanly instead of aborting an unbundled `swift` process.
#[cfg(target_os = "macos")]
fn ensure_macos_voice_helper() -> Result<std::path::PathBuf, String> {
    let base = crate::config::data_dir().join("voice");
    let app = base.join("NictalopeVoice.app");
    let contents = app.join("Contents");
    let macos = contents.join("MacOS");
    let bin = macos.join("nictalope-voice");
    let stamp = base.join("helper.ver");
    if bin.exists() && std::fs::read_to_string(&stamp).ok().as_deref() == Some(MACOS_VOICE_VER) {
        return Ok(bin);
    }
    std::fs::create_dir_all(&macos).map_err(|e| format!("no se pudo crear carpeta de voz: {e}"))?;
    std::fs::write(contents.join("Info.plist"), MACOS_VOICE_PLIST)
        .map_err(|e| format!("no se pudo escribir Info.plist de voz: {e}"))?;
    let src = base.join("nictalope_voice.swift");
    std::fs::write(&src, MACOS_STT_SWIFT).map_err(|e| format!("no se pudo escribir helper Swift: {e}"))?;
    let out = Command::new("/usr/bin/swiftc")
        .arg(&src)
        .arg("-o")
        .arg(&bin)
        .output()
        .map_err(|e| format!("no se pudo ejecutar swiftc: {e}"))?;
    let _ = std::fs::remove_file(&src);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("falló la compilación del helper de voz: {}", err.lines().next().unwrap_or("")));
    }
    let _ = Command::new("/usr/bin/codesign").args(["--force", "--deep", "--sign", "-"]).arg(&app).output();
    let _ = std::fs::write(&stamp, MACOS_VOICE_VER);
    Ok(bin)
}

fn spawn_native_stt(locale: &str) -> Result<Child, String> {
    #[cfg(target_os = "macos")]
    {
        let bin = ensure_macos_voice_helper()?;
        let mut cmd = Command::new(bin);
        cmd.arg(locale).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.spawn().map_err(|e| format!("no se pudo iniciar el dictado de macOS: {e}"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = locale;
        Err("Configura [voice] stt_cmd (p. ej. whisper-cli) o usa el micrófono desde la terminal remota.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_markdown_code_and_urls_for_speech() {
        let md = "## Listo\n- Revisé [app.rs](file:///tmp/app.rs) y corrí `cargo test`.\n```rust\nfn secret() {}\n```\nVer https://example.com/a/b para más.";
        let got = clean_for_speech(md, 400, false);
        assert_eq!(got, "Listo Revisé app.rs y corrí cargo test. Ver para más.");
    }

    #[test]
    fn redacts_secrets_before_speaking() {
        let msg = "Usé la clave sk-proj-abcdefghijklmnopqrstuvwxyz1234567890 para probar.";
        let got = clean_for_speech(msg, 400, true);
        assert!(!got.contains("abcdefgh"), "secret leaked into speech: {got}");
        assert!(got.contains('•'), "expected redaction bullets: {got}");
    }

    #[test]
    fn truncates_on_sentence_boundary() {
        let long = "Primera frase corta. Segunda frase también corta. Tercera frase que ya pasa el límite configurado por bastante texto extra.";
        let got = clean_for_speech(long, 60, false);
        assert_eq!(got, "Primera frase corta. Segunda frase también corta.");
    }

    #[test]
    fn resolves_locale_from_config_or_ui_lang() {
        assert_eq!(resolve_locale("", Lang::Es), "es-ES");
        assert_eq!(resolve_locale("", Lang::En), "en-US");
        assert_eq!(resolve_locale("", Lang::Pt), "pt-BR");
        assert_eq!(resolve_locale("es-CO", Lang::En), "es-CO");
    }

    #[test]
    fn parses_voice_decisions_and_formats_approval_speech() {
        assert_eq!(parse_voice_decision("Sí, permitir!"), None);
        assert_eq!(parse_voice_decision("¡Sí!"), Some("allow"));
        assert_eq!(parse_voice_decision("Permitir."), Some("allow"));
        assert_eq!(parse_voice_decision("En la sesión"), Some("session"));
        assert_eq!(parse_voice_decision("Denegar"), Some("deny"));
        assert_eq!(parse_voice_decision("revisa el archivo main.rs"), None);

        let spoken = format_approval_speech("Claude", "Bash", "git status", Lang::Es, true);
        assert!(spoken.contains("Claude necesita una decisión para Bash: git status"));
        assert!(spoken.contains("¿Permitir, en la sesión o denegar?"));
    }
}
