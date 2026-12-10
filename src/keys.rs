//! Atajos configurables y traducción de teclas a secuencias de escape.

use alacritty_terminal::term::TermMode;
use eframe::egui;
use egui::{Key, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewTab,
    NewClaude,
    ClosePane,
    SplitRight,
    SplitDown,
    NextPane,
    PrevPane,
    NextTab,
    PrevTab,
    ToggleSidebar,
    ToggleRail,
    FontBigger,
    FontSmaller,
    FontReset,
    Clear,
    OpenConfig,
    NextTheme,
    Palette,
    Search,
    QuickSelect,
    Review,
    Ship,
    PrFeedback,
    Compose,
    Reader,
    Broadcast,
    ProjectLayout,
    SendToClaude,
    Record,
    Share,
    Week,
    RemoteControl,
    Metrics,
    Attempts,
    NewTask,
    CompareAttempts,
    SweepAttempts,
    PrevPrompt,
    NextPrompt,
    CopyLastOutput,
    RevealSecrets,
    Flight,
    Checkpoints,
    QuickTerminal,
    Settings,
    Schedule,
    Awake,
    Browser,
    DesignPick,
    Notes,
    SystemMetrics,
    Remote,
    Voice,
    CheckUpdates,
    GotoTab(usize),
}

impl Action {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "new_tab" => Self::NewTab,
            "new_claude" => Self::NewClaude,
            "close_pane" => Self::ClosePane,
            "split_right" => Self::SplitRight,
            "split_down" => Self::SplitDown,
            "next_pane" => Self::NextPane,
            "prev_pane" => Self::PrevPane,
            "next_tab" => Self::NextTab,
            "prev_tab" => Self::PrevTab,
            "toggle_sidebar" => Self::ToggleSidebar,
            "toggle_sidebar_rail" => Self::ToggleRail,
            "font_bigger" => Self::FontBigger,
            "font_smaller" => Self::FontSmaller,
            "font_reset" => Self::FontReset,
            "clear" => Self::Clear,
            "open_config" => Self::OpenConfig,
            "next_theme" => Self::NextTheme,
            "palette" => Self::Palette,
            "search" => Self::Search,
            "quick_select" => Self::QuickSelect,
            "review" => Self::Review,
            "ship" | "commit" => Self::Ship,
            "pr_feedback" => Self::PrFeedback,
            "compose" => Self::Compose,
            "reader" => Self::Reader,
            "broadcast" => Self::Broadcast,
            "project_layout" => Self::ProjectLayout,
            "send_to_claude" => Self::SendToClaude,
            "record" => Self::Record,
            "share" => Self::Share,
            "week" | "week_summary" => Self::Week,
            "remote_control" => Self::RemoteControl,
            "metrics" => Self::Metrics,
            "attempts" => Self::Attempts,
            "new_task" | "task" => Self::NewTask,
            "compare_attempts" => Self::CompareAttempts,
            "sweep_attempts" => Self::SweepAttempts,
            "prev_prompt" => Self::PrevPrompt,
            "next_prompt" => Self::NextPrompt,
            "copy_last_output" => Self::CopyLastOutput,
            "reveal_secrets" => Self::RevealSecrets,
            "flight" => Self::Flight,
            "checkpoints" => Self::Checkpoints,
            "quick_terminal" => Self::QuickTerminal,
            "settings" => Self::Settings,
            "schedule" => Self::Schedule,
            "awake" => Self::Awake,
            "browser" | "toggle_browser" => Self::Browser,
            "design_pick" => Self::DesignPick,
            "notes" | "toggle_notes" => Self::Notes,
            "system_metrics" | "toggle_system_metrics" => Self::SystemMetrics,
            "remote" | "toggle_remote" => Self::Remote,
            "voice" | "toggle_voice" => Self::Voice,
            "check_updates" => Self::CheckUpdates,
            _ => return None,
        })
    }

    /// Atajos que solo sirven en el terminal. Con el visor de navegador enfocado, la tecla es de la
    /// página: ⌘↑ y ⌘↓ van al principio y al final de un campo o de la página, no a otro prompt.
    pub fn terminal_only(self) -> bool {
        matches!(self, Self::PrevPrompt | Self::NextPrompt)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Combo {
    cmd: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    key: Key,
}

impl Combo {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        // La tecla es lo que va después del último '+', salvo que la tecla sea el propio '+'.
        let (mods, key) = match s.strip_suffix("++") {
            Some(m) => (m, "+"),
            None => match s.rfind('+') {
                Some(i) => (&s[..i], &s[i + 1..]),
                None => ("", s),
            },
        };
        let mut c = Combo { cmd: false, ctrl: false, alt: false, shift: false, key: parse_key(key)? };
        for m in mods.split('+').filter(|m| !m.is_empty()) {
            match m.trim().to_lowercase().as_str() {
                "cmd" | "command" | "super" | "meta" => c.cmd = true,
                "ctrl" | "control" => c.ctrl = true,
                "alt" | "opt" | "option" => c.alt = true,
                "shift" => c.shift = true,
                _ => return None,
            }
        }
        Some(c)
    }

    /// En macOS `cmd` es ⌘. En Linux y Windows no hay ⌘ y Ctrl+letra tiene que llegar al shell,
    /// así que `cmd` se vuelve Ctrl+Shift (como Windows Terminal), y `cmd+shift` agrega Alt.
    pub fn matches(&self, key: Key, m: &Modifiers) -> bool {
        let (cmd, ctrl, alt, shift, k) = self.physical(crate::platform::IS_MAC);
        k == key && ctrl == m.ctrl && alt == m.alt && shift == m.shift && (!crate::platform::IS_MAC || cmd == m.mac_cmd)
    }

    /// Las teclas que de verdad se aprietan: (⌘, Ctrl, Alt, Shift, tecla). Fuera de macOS no hay ⌘.
    pub fn physical(&self, mac: bool) -> (bool, bool, bool, bool, Key) {
        if mac {
            return (self.cmd, self.ctrl, self.alt, self.shift, self.key);
        }
        let ctrl = self.ctrl || self.cmd;
        let shift = self.shift || self.cmd;
        let alt = self.alt || (self.cmd && self.shift);
        (false, ctrl, alt, shift, self.key)
    }
}

/// Divide "cmd+=,cmd+," en combos respetando la coma como tecla.
pub fn parse_list(s: &str) -> Vec<Combo> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch == ',' && !cur.ends_with('+') && !cur.is_empty() {
            out.extend(Combo::parse(&cur));
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    if !cur.trim().is_empty() {
        out.extend(Combo::parse(&cur));
    }
    out
}

/// Nombre de tecla del config ("enter", "a", "f5") a la tecla de egui.
pub fn parse_key_name(k: &str) -> Option<Key> {
    parse_key(k)
}

fn parse_key(k: &str) -> Option<Key> {
    let k = k.trim();
    if let Some(key) = Key::from_name(k) {
        return Some(key);
    }
    let mut chars = k.chars();
    let upper: String = {
        let f = chars.next()?;
        f.to_uppercase().chain(chars).collect()
    };
    Key::from_name(&upper).or_else(|| Key::from_name(&k.to_uppercase()))
}

/// Traduce una tecla especial (o con Ctrl/Alt) a bytes para el PTY.
/// Devuelve `None` si la tecla debe llegar como texto normal.
pub fn key_to_bytes(key: Key, m: &Modifiers, mode: TermMode, option_as_alt: bool) -> Option<Vec<u8>> {
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    // ⌥ siempre cuenta como modificador en teclas especiales (flechas, Enter, Backspace);
    // en letras solo si `option_as_alt`, porque en teclados en español ⌥ escribe @ # | [ ] { }.
    let alt = m.alt;
    let modcode = 1 + m.shift as u8 + (alt as u8) * 2 + (m.ctrl as u8) * 4;
    let esc = |s: &str| Some(s.as_bytes().to_vec());

    // ⌘ + tecla: atajos estilo macOS para editar la línea.
    if m.mac_cmd {
        return match key {
            Key::Backspace => Some(vec![0x15]),  // borrar línea (Ctrl-U)
            Key::ArrowLeft => Some(vec![0x01]),  // inicio de línea (Ctrl-A)
            Key::ArrowRight => Some(vec![0x05]), // fin de línea (Ctrl-E)
            _ => None,
        };
    }

    // Protocolo de teclado kitty: lo pide el programa (Claude Code, neovim, helix...) y así puede
    // distinguir ⇧⏎ de ⏎, Esc de Alt, Ctrl+I de Tab. Lo que no cambia sigue por el camino de siempre.
    if mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL)
        && let Some(bytes) = kitty(key, m, mode, option_as_alt)
    {
        return Some(bytes);
    }

    let cursor = |c: char| -> Option<Vec<u8>> {
        if modcode > 1 {
            // ⌥←/⌥→ saltan palabras, como en Terminal/iTerm.
            if alt && !m.shift && !m.ctrl {
                match c {
                    'D' => return esc("\x1bb"),
                    'C' => return esc("\x1bf"),
                    _ => {}
                }
            }
            Some(format!("\x1b[1;{modcode}{c}").into_bytes())
        } else if app_cursor {
            Some(format!("\x1bO{c}").into_bytes())
        } else {
            Some(format!("\x1b[{c}").into_bytes())
        }
    };
    let tilde = |n: u8| -> Option<Vec<u8>> {
        if modcode > 1 { Some(format!("\x1b[{n};{modcode}~").into_bytes()) } else { Some(format!("\x1b[{n}~").into_bytes()) }
    };

    let bytes = match key {
        Key::ArrowUp => return cursor('A'),
        Key::ArrowDown => return cursor('B'),
        Key::ArrowRight => return cursor('C'),
        Key::ArrowLeft => return cursor('D'),
        Key::Home => return cursor('H'),
        Key::End => return cursor('F'),
        Key::PageUp => return tilde(5),
        Key::PageDown => return tilde(6),
        Key::Delete => return tilde(3),
        Key::Insert => return tilde(2),
        Key::F1 => return esc("\x1bOP"),
        Key::F2 => return esc("\x1bOQ"),
        Key::F3 => return esc("\x1bOR"),
        Key::F4 => return esc("\x1bOS"),
        Key::F5 => return tilde(15),
        Key::F6 => return tilde(17),
        Key::F7 => return tilde(18),
        Key::F8 => return tilde(19),
        Key::F9 => return tilde(20),
        Key::F10 => return tilde(21),
        Key::F11 => return tilde(23),
        Key::F12 => return tilde(24),
        Key::Enter => {
            if m.shift || alt {
                vec![0x1b, b'\r']
            } else {
                vec![b'\r']
            }
        }
        Key::Backspace => {
            if m.ctrl {
                vec![0x08]
            } else if alt {
                vec![0x1b, 0x7f]
            } else {
                vec![0x7f]
            }
        }
        Key::Tab => {
            if m.shift {
                b"\x1b[Z".to_vec()
            } else {
                vec![b'\t']
            }
        }
        Key::Escape => vec![0x1b],
        _ => {
            if m.ctrl {
                let b = ctrl_byte(key)?;
                if alt { vec![0x1b, b] } else { vec![b] }
            } else if alt && option_as_alt {
                let c = key_char(key)?;
                let c = if m.shift { c.to_ascii_uppercase() } else { c };
                vec![0x1b, c as u8]
            } else {
                return None;
            }
        }
    };
    Some(bytes)
}

/// Teclas en el formato `CSI código ; modificadores u` del protocolo de kitty.
/// Devuelve `None` cuando la tecla va igual que sin el protocolo (texto sin Ctrl, flechas, F5...).
fn kitty(key: Key, m: &Modifiers, mode: TermMode, option_as_alt: bool) -> Option<Vec<u8>> {
    let all_keys = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    let mods = |alt: bool| 1 + m.shift as u8 + (alt as u8) * 2 + (m.ctrl as u8) * 4;
    let csi_u =
        |code: u32, mods: u8| if mods > 1 { format!("\x1b[{code};{mods}u") } else { format!("\x1b[{code}u") }.into_bytes();
    let special = match key {
        Key::Enter => Some(13),
        Key::Tab => Some(9),
        Key::Backspace => Some(127),
        Key::Escape => Some(27),
        _ => None,
    };
    if let Some(code) = special {
        // ⌥ siempre es modificador en estas teclas.
        let md = mods(m.alt);
        // Esc va siempre como CSI 27 u: así el programa no lo confunde con el inicio de una secuencia.
        return (code == 27 || md > 1 || all_keys).then(|| csi_u(code, md));
    }
    let c = if key == Key::Space { ' ' } else { key_char(key)? };
    // En letras ⌥ solo es modificador con option_as_alt (si no, escribe @ # | en teclado español).
    let alt = m.alt && option_as_alt;
    (all_keys || m.ctrl || alt).then(|| csi_u(c as u32, mods(alt)))
}

fn key_char(key: Key) -> Option<char> {
    let name = key.symbol_or_name();
    let mut chars = name.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(c.to_ascii_lowercase())
}

fn ctrl_byte(key: Key) -> Option<u8> {
    Some(match key {
        Key::Space => 0x00,
        Key::OpenBracket => 0x1b,
        Key::Backslash => 0x1c,
        Key::CloseBracket => 0x1d,
        Key::Slash | Key::Minus => 0x1f,
        _ => {
            let c = key_char(key)?;
            if c.is_ascii_lowercase() { (c as u8) & 0x1f } else { return None }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_jumps_leave_cmd_arrows_to_a_focused_page() {
        let mac = crate::platform::IS_MAC;
        let keymap: Vec<(Action, Combo)> = crate::config::default_keys(mac)
            .into_iter()
            .filter_map(|(name, combos)| Some((Action::from_name(name)?, combos)))
            .flat_map(|(a, combos)| parse_list(combos).into_iter().map(move |c| (a, c)))
            .collect();
        for key in [Key::ArrowUp, Key::ArrowDown] {
            // What `cmd+<flecha>` really presses on this system (⌘ on macOS, Ctrl+Shift elsewhere).
            let (cmd, ctrl, alt, shift, _) = Combo::parse("cmd+up").expect("combo").physical(mac);
            let mods = Modifiers { mac_cmd: cmd, command: cmd || ctrl, ctrl, alt, shift };
            let a = keymap.iter().find(|(_, c)| c.matches(key, &mods)).map(|(a, _)| *a);
            assert!(a.is_some_and(Action::terminal_only), "⌘{key:?} es {a:?}: tiene que quedarle a la página");
        }
        for name in ["palette", "clear", "browser", "next_pane", "close_pane"] {
            assert!(!Action::from_name(name).unwrap().terminal_only(), "{name} sigue siendo de nictalope");
        }
    }

    #[test]
    fn parses_lists_with_comma_and_plus_keys() {
        assert_eq!(parse_list("cmd+=,cmd+shift+=").len(), 2);
        assert_eq!(parse_list("cmd+,").len(), 1);
        assert_eq!(parse_list("cmd+alt+right").len(), 1);
        assert!(Combo::parse("hyper+x").is_none());
    }

    #[test]
    fn maps_control_and_cursor_keys() {
        let ctrl = Modifiers { ctrl: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::C, &ctrl, TermMode::empty(), false), Some(vec![3]));
        let none = Modifiers::default();
        assert_eq!(key_to_bytes(Key::ArrowUp, &none, TermMode::APP_CURSOR, false), Some(b"\x1bOA".to_vec()));
        assert_eq!(key_to_bytes(Key::A, &none, TermMode::empty(), false), None);
        // ⌥ + letra no se traduce salvo option_as_alt (teclado español).
        let alt = Modifiers { alt: true, ..Default::default() };
        assert_eq!(key_to_bytes(Key::Num2, &alt, TermMode::empty(), false), None);
        assert_eq!(key_to_bytes(Key::ArrowLeft, &alt, TermMode::empty(), false), Some(b"\x1bb".to_vec()));
    }

    #[test]
    fn kitty_protocol_disambiguates_keys() {
        let k = TermMode::DISAMBIGUATE_ESC_CODES;
        let none = Modifiers::default();
        let shift = Modifiers { shift: true, ..Default::default() };
        let ctrl = Modifiers { ctrl: true, ..Default::default() };
        let alt = Modifiers { alt: true, ..Default::default() };
        // ⇧⏎ por fin distinto de ⏎ (salto de línea en Claude Code).
        assert_eq!(key_to_bytes(Key::Enter, &shift, k, false), Some(b"\x1b[13;2u".to_vec()));
        assert_eq!(key_to_bytes(Key::Enter, &none, k, false), Some(b"\r".to_vec()));
        assert_eq!(key_to_bytes(Key::Escape, &none, k, false), Some(b"\x1b[27u".to_vec()));
        assert_eq!(key_to_bytes(Key::C, &ctrl, k, false), Some(b"\x1b[99;5u".to_vec()));
        assert_eq!(key_to_bytes(Key::Tab, &ctrl, k, false), Some(b"\x1b[9;5u".to_vec()));
        // El texto normal y las flechas no cambian; ⌥+2 sigue escribiendo @ en teclado español.
        assert_eq!(key_to_bytes(Key::A, &shift, k, false), None);
        assert_eq!(key_to_bytes(Key::Num2, &alt, k, false), None);
        assert_eq!(key_to_bytes(Key::ArrowUp, &none, k, false), Some(b"\x1b[A".to_vec()));
        // Con «todas las teclas como escape», también las letras.
        let all = k | TermMode::REPORT_ALL_KEYS_AS_ESC;
        assert_eq!(key_to_bytes(Key::A, &none, all, false), Some(b"\x1b[97u".to_vec()));
        assert_eq!(key_to_bytes(Key::Enter, &none, all, false), Some(b"\x1b[13u".to_vec()));
        // Sin el protocolo, ⇧⏎ sigue como antes.
        assert_eq!(key_to_bytes(Key::Enter, &shift, TermMode::empty(), false), Some(b"\x1b\r".to_vec()));
    }
}
