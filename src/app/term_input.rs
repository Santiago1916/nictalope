//! Entrada de teclado común a los paneles de la ventana principal y a la terminal rápida:
//! traduce los eventos de egui (`Key`, `Text`, `Ime`, `Paste`, `PasteImage`, `Copy`, `Cut`)
//! a escrituras en el PTY y operaciones de portapapeles pasadas por la guardia de secretos.

use super::*;
use crate::keys::key_to_bytes;
use egui::ImeEvent;

/// Particularidades de quién entrega los eventos al panel.
#[derive(Clone, Copy, Debug)]
pub(super) struct TermInput {
    /// `Escape` sin modificadores esconde la terminal rápida cuando su shell está en el prompt.
    pub hide_on_esc: bool,
    /// Registrar imágenes pegadas o leídas con ⌃V para mostrar sus miniaturas (ventana principal).
    pub track_images: bool,
}

/// Contexto puro de traducción de un cuadro de eventos.
struct InputCtx<'a> {
    mode: TermMode,
    option_as_alt: bool,
    confirm_multiline_paste: bool,
    hide_on_esc: bool,
    track_images: bool,
    /// Hay un agente (o hooks activos) en el panel: `PasteImage` le envía `⌃V` para que la lea.
    agent_or_hook: bool,
    is_mac: bool,
    selection: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ImageClip {
    Clipboard,
    Pasted(Arc<egui::ColorImage>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Op {
    Write(Vec<u8>),
    Paste { text: String, shell_lines: bool },
    Copy(String),
    ClearSelection,
    Image(ImageClip),
    SubmitImages,
}

/// Ctrl + letra para el programa: `^C` de siempre o `CSI 99;5u` si pidió el protocolo kitty.
fn ctrl_letter(mode: TermMode, letter: u8) -> Vec<u8> {
    if mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL) {
        format!("\x1b[{};5u", letter).into_bytes()
    } else {
        vec![letter & 0x1f]
    }
}

/// Traduce la secuencia de `egui::Event` de un cuadro a operaciones en orden y si `Esc` pidió esconder.
fn translate(events: &[egui::Event], ctx: &InputCtx<'_>, mut clipboard_text: impl FnMut() -> Option<String>) -> (Vec<Op>, bool) {
    let had_ime = events.iter().any(|e| matches!(e, egui::Event::Ime(ImeEvent::Commit(_))));
    let shell = !ctx.mode.contains(TermMode::BRACKETED_PASTE);
    let multiline = |t: &str| ctx.confirm_multiline_paste && shell && t.trim_end().contains('\n');
    let mut suppress_text = false;
    let mut ops = Vec::new();
    let mut hide = false;

    for ev in events {
        match ev {
            // Lo que venía antes en el cuadro (un pegado, una copia) se atiende igual.
            egui::Event::Key { key: Key::Escape, pressed: true, modifiers, .. } if ctx.hide_on_esc && modifiers.is_none() => {
                hide = true;
                break;
            }
            // Linux/Windows: Ctrl+Shift+C copia y Ctrl+Shift+V pega (Ctrl+C queda para interrumpir).
            egui::Event::Key { key: Key::C, pressed: true, modifiers, .. }
                if !ctx.is_mac && modifiers.ctrl && modifiers.shift =>
            {
                if let Some(s) = ctx.selection {
                    ops.push(Op::Copy(s.to_string()));
                }
            }
            egui::Event::Key { key: Key::V, pressed: true, modifiers, .. }
                if !ctx.is_mac && modifiers.ctrl && modifiers.shift =>
            {
                if let Some(t) = clipboard_text() {
                    let shell_lines = multiline(&t);
                    ops.push(Op::Paste { text: t, shell_lines });
                }
            }
            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                // Solo se descarta el texto de esta misma tecla, no el que venga después en el cuadro.
                suppress_text = false;
                if let Some(bytes) = key_to_bytes(*key, modifiers, ctx.mode, ctx.option_as_alt) {
                    ops.push(Op::Write(bytes));
                    if ctx.track_images {
                        // ⌃V: el agente lee la imagen del portapapeles; nictalope guarda su copia.
                        if *key == Key::V && modifiers.ctrl && !modifiers.shift && !modifiers.alt {
                            ops.push(Op::Image(ImageClip::Clipboard));
                        }
                        // Enter sin modificadores envía el turno y Ctrl+C lo cancela (⇧⏎ y ⌥⏎ insertan salto de línea).
                        let plain_enter = *key == Key::Enter
                            && !modifiers.shift
                            && !modifiers.alt
                            && !modifiers.ctrl
                            && !modifiers.mac_cmd
                            && !modifiers.command;
                        let ctrl_c = *key == Key::C && modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd;
                        if plain_enter || ctrl_c {
                            ops.push(Op::SubmitImages);
                        }
                    }
                    // Con el protocolo kitty en «todas las teclas», la letra ya fue como escape.
                    let all_keys = ctx.mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
                    suppress_text = (modifiers.alt && ctx.option_as_alt) || modifiers.ctrl || all_keys;
                }
            }
            egui::Event::Text(t) => {
                if !std::mem::take(&mut suppress_text) && !had_ime {
                    ops.push(Op::Write(t.as_bytes().to_vec()));
                }
            }
            egui::Event::Ime(ImeEvent::Commit(t)) if !t.is_empty() => {
                ops.push(Op::Write(t.as_bytes().to_vec()));
            }
            // Solo una imagen en el portapapeles (⌘V; Ctrl+V fuera de macOS): al agente se le manda ⌃V.
            egui::Event::PasteImage(img) if ctx.track_images => {
                if ctx.agent_or_hook {
                    ops.push(Op::Write(ctrl_letter(ctx.mode, b'v')));
                }
                ops.push(Op::Image(ImageClip::Pasted(Arc::clone(img))));
            }
            egui::Event::Paste(t) => {
                let shell_lines = multiline(t);
                ops.push(Op::Paste { text: t.clone(), shell_lines });
            }
            // En macOS ⌘C/⌘X copian. En Linux/Windows egui convierte Ctrl+C y Ctrl+X en «copiar»:
            // como Windows Terminal, Ctrl+C copia si hay selección y si no interrumpe (^C); Ctrl+X va al programa.
            egui::Event::Copy => match (ctx.is_mac, ctx.selection) {
                (true, Some(s)) => ops.push(Op::Copy(s.to_string())),
                (true, None) => {}
                (false, Some(s)) => {
                    ops.push(Op::ClearSelection);
                    ops.push(Op::Copy(s.to_string()));
                }
                (false, None) => {
                    ops.push(Op::Write(ctrl_letter(ctx.mode, b'c')));
                    if ctx.track_images {
                        ops.push(Op::SubmitImages);
                    }
                }
            },
            egui::Event::Cut => {
                if ctx.is_mac {
                    if let Some(s) = ctx.selection {
                        ops.push(Op::Copy(s.to_string()));
                    }
                } else {
                    ops.push(Op::Write(ctrl_letter(ctx.mode, b'x')));
                }
            }
            _ => {}
        }
    }

    (ops, hide)
}

impl App {
    /// Envía los eventos de teclado y portapapeles del cuadro al panel `id`, pasando pegados y copias
    /// por la guardia de secretos. Devuelve `true` si `Escape` pidió esconder la terminal rápida (y no
    /// quedó una confirmación abierta en su ventana).
    pub(super) fn term_input(&mut self, id: PaneId, events: &[egui::Event], opts: TermInput) -> bool {
        let Some(p) = self.panes.get(&id) else { return false };
        let mode = p.mode();
        let selection = p.selection_text();
        let agent_or_hook = opts.track_images && (self.procs.get(&id).and_then(|x| x.agent).is_some() || p.hook.is_some());
        let ctx = InputCtx {
            mode,
            option_as_alt: self.cfg.terminal.option_as_alt,
            confirm_multiline_paste: self.cfg.security.confirm_multiline_paste,
            hide_on_esc: opts.hide_on_esc,
            track_images: opts.track_images,
            agent_or_hook,
            is_mac: IS_MAC,
            selection: selection.as_deref(),
        };
        let (ops, hide) = translate(events, &ctx, platform::clipboard_text);
        if let Some(p) = self.panes.get_mut(&id) {
            p.bell = false;
        }
        for op in ops {
            match op {
                Op::Write(bytes) => {
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.write(bytes);
                    }
                }
                Op::Paste { text, shell_lines } => self.paste_guarded(id, text, shell_lines),
                Op::Copy(text) => {
                    let _ = self.copy_guarded(text);
                }
                Op::ClearSelection => {
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.clear_selection();
                    }
                }
                Op::Image(src) => {
                    let src = match src {
                        ImageClip::Clipboard => image_preview_view::ImageSource::Clipboard,
                        ImageClip::Pasted(img) => image_preview_view::ImageSource::Pasted(img),
                    };
                    self.image_pasted(id, src);
                }
                Op::SubmitImages => self.images_submitted(id),
            }
        }
        // Si lo pegado o copiado antes del Esc pide confirmación, la ventana se queda para mostrar el cuadro.
        hide && self.guard.held.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;

    fn base_ctx<'a>() -> InputCtx<'a> {
        InputCtx {
            mode: TermMode::empty(),
            option_as_alt: false,
            confirm_multiline_paste: true,
            hide_on_esc: false,
            track_images: false,
            agent_or_hook: false,
            is_mac: true,
            selection: None,
        }
    }

    fn key_down(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn key_up(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }
    }

    #[test]
    fn normal_typing_and_special_keys_write_in_order() {
        let ctx = base_ctx();
        let none = Modifiers::NONE;
        let events = [key_down(Key::H, none), egui::Event::Text("h".into()), key_up(Key::H, none), key_down(Key::Enter, none)];
        let (ops, hide) = translate(&events, &ctx, || None);
        assert!(!hide);
        assert_eq!(ops, vec![Op::Write(b"h".to_vec()), Op::Write(b"\r".to_vec())]);
    }

    #[test]
    fn suppresses_text_after_ctrl_alt_and_kitty_all_keys() {
        let ctrl = Modifiers { ctrl: true, ..Modifiers::NONE };
        let alt = Modifiers { alt: true, ..Modifiers::NONE };
        let none = Modifiers::NONE;

        // Ctrl+C descarta su propio Text, pero no una letra normal que llegue después en el mismo cuadro.
        let ctx = base_ctx();
        let events = [
            key_down(Key::C, ctrl),
            key_up(Key::C, ctrl),
            egui::Event::Text("\u{3}".into()),
            key_down(Key::A, none),
            egui::Event::Text("a".into()),
        ];
        let (ops, _) = translate(&events, &ctx, || None);
        assert_eq!(ops, vec![Op::Write(vec![0x03]), Op::Write(b"a".to_vec())]);

        // Con option_as_alt, ⌥+f manda ESC f y descarta el carácter «ƒ» de macOS.
        let mut alt_ctx = base_ctx();
        alt_ctx.option_as_alt = true;
        let events = [key_down(Key::F, alt), egui::Event::Text("ƒ".into())];
        let (ops, _) = translate(&events, &alt_ctx, || None);
        assert_eq!(ops, vec![Op::Write(b"\x1bf".to_vec())]);

        // Sin option_as_alt, ⌥+2 deja pasar «@» (teclado en español).
        let events = [key_down(Key::Num2, alt), egui::Event::Text("@".into())];
        let (ops, _) = translate(&events, &ctx, || None);
        assert_eq!(ops, vec![Op::Write(b"@".to_vec())]);

        // Con REPORT_ALL_KEYS_AS_ESC (kitty), la letra ya salió como CSI u y no duplica su Text.
        let mut kitty_ctx = base_ctx();
        kitty_ctx.mode = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC;
        let events = [key_down(Key::A, none), egui::Event::Text("a".into())];
        let (ops, _) = translate(&events, &kitty_ctx, || None);
        assert_eq!(ops, vec![Op::Write(b"\x1b[97u".to_vec())]);
    }

    #[test]
    fn ime_commit_prevents_duplicate_text_event() {
        let ctx = base_ctx();
        let events = [egui::Event::Text("ñ".into()), egui::Event::Ime(ImeEvent::Commit("ñ".into()))];
        let (ops, _) = translate(&events, &ctx, || None);
        assert_eq!(ops, vec![Op::Write("ñ".as_bytes().to_vec())]);

        // Un Preedit no bloquea texto normal, y un Commit vacío no escribe bytes vacíos.
        let events =
            [egui::Event::Ime(ImeEvent::Preedit { text: "´".into(), active_range_chars: None }), egui::Event::Text("x".into())];
        let (ops, _) = translate(&events, &ctx, || None);
        assert_eq!(ops, vec![Op::Write(b"x".to_vec())]);

        let events = [egui::Event::Ime(ImeEvent::Commit(String::new()))];
        let (ops, _) = translate(&events, &ctx, || None);
        assert!(ops.is_empty());
    }

    #[test]
    fn multiline_paste_respects_bracketed_paste_and_config() {
        // Dos líneas hacia un shell sin BRACKETED_PASTE piden confirmación.
        let ctx = base_ctx();
        let (ops, _) = translate(&[egui::Event::Paste("echo 1\necho 2".into())], &ctx, || None);
        assert_eq!(ops, vec![Op::Paste { text: "echo 1\necho 2".into(), shell_lines: true }]);

        // Una sola línea con salto final se recorta al evaluar: no cuenta como varias líneas.
        let (ops, _) = translate(&[egui::Event::Paste("echo 1\n".into())], &ctx, || None);
        assert_eq!(ops, vec![Op::Paste { text: "echo 1\n".into(), shell_lines: false }]);

        // Con BRACKETED_PASTE (un agente o editor TUI), va sin pedir confirmación de shell.
        let mut bp_ctx = base_ctx();
        bp_ctx.mode = TermMode::BRACKETED_PASTE;
        let (ops, _) = translate(&[egui::Event::Paste("echo 1\necho 2".into())], &bp_ctx, || None);
        assert_eq!(ops, vec![Op::Paste { text: "echo 1\necho 2".into(), shell_lines: false }]);

        // Si el usuario apagó confirm_multiline_paste, tampoco se marca shell_lines.
        let mut no_confirm = base_ctx();
        no_confirm.confirm_multiline_paste = false;
        let (ops, _) = translate(&[egui::Event::Paste("echo 1\necho 2".into())], &no_confirm, || None);
        assert_eq!(ops, vec![Op::Paste { text: "echo 1\necho 2".into(), shell_lines: false }]);
    }

    #[test]
    fn copy_cut_and_ctrl_shift_follow_platform_rules() {
        // macOS: ⌘C / ⌘X copian si hay selección y no mandan ^C/^X cuando no la hay.
        let mut mac = base_ctx();
        mac.is_mac = true;
        assert!(translate(&[egui::Event::Copy, egui::Event::Cut], &mac, || None).0.is_empty());
        mac.selection = Some("hola");
        let (ops, _) = translate(&[egui::Event::Copy, egui::Event::Cut], &mac, || None);
        assert_eq!(ops, vec![Op::Copy("hola".into()), Op::Copy("hola".into())]);

        // Linux/Windows: Ctrl+C sin selección manda ^C (o CSI u en kitty); con selección copia y limpia.
        let mut pc = base_ctx();
        pc.is_mac = false;
        let (ops, _) = translate(&[egui::Event::Copy, egui::Event::Cut], &pc, || None);
        assert_eq!(ops, vec![Op::Write(vec![0x03]), Op::Write(vec![0x18])]);

        pc.mode = TermMode::DISAMBIGUATE_ESC_CODES;
        let (ops, _) = translate(&[egui::Event::Copy, egui::Event::Cut], &pc, || None);
        assert_eq!(ops, vec![Op::Write(b"\x1b[99;5u".to_vec()), Op::Write(b"\x1b[120;5u".to_vec())]);

        pc.mode = TermMode::empty();
        pc.selection = Some("sel");
        let (ops, _) = translate(&[egui::Event::Copy, egui::Event::Cut], &pc, || None);
        assert_eq!(ops, vec![Op::ClearSelection, Op::Copy("sel".into()), Op::Write(vec![0x18])]);

        // Linux/Windows: Ctrl+Shift+C copia y Ctrl+Shift+V pega desde el portapapeles.
        let cs = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };
        let events = [key_down(Key::C, cs), key_down(Key::V, cs)];
        let (ops, _) = translate(&events, &pc, || Some("a\nb".into()));
        assert_eq!(ops, vec![Op::Copy("sel".into()), Op::Paste { text: "a\nb".into(), shell_lines: true },]);
    }

    #[test]
    fn escape_with_hide_on_esc_stops_loop_keeping_previous_ops() {
        let mut ctx = base_ctx();
        ctx.hide_on_esc = true;
        let none = Modifiers::NONE;
        let shift = Modifiers { shift: true, ..Modifiers::NONE };

        // Lo anterior al Esc se conserva; Esc no va al PTY y lo posterior se ignora.
        let events = [egui::Event::Paste("antes".into()), key_down(Key::Escape, none), egui::Event::Text("despues".into())];
        let (ops, hide) = translate(&events, &ctx, || None);
        assert!(hide);
        assert_eq!(ops, vec![Op::Paste { text: "antes".into(), shell_lines: false }]);

        // Shift+Esc sí tiene modificadores: va al PTY y no esconde.
        let (ops, hide) = translate(&[key_down(Key::Escape, shift)], &ctx, || None);
        assert!(!hide);
        assert_eq!(ops, vec![Op::Write(vec![0x1b])]);

        // Con hide_on_esc apagado, Esc normal va al PTY.
        ctx.hide_on_esc = false;
        let (ops, hide) = translate(&[key_down(Key::Escape, none)], &ctx, || None);
        assert!(!hide);
        assert_eq!(ops, vec![Op::Write(vec![0x1b])]);
    }

    #[test]
    fn image_events_only_tracked_on_main_window() {
        let ctrl = Modifiers { ctrl: true, ..Modifiers::NONE };
        let img = Arc::new(egui::ColorImage::filled([2, 2], Color32::WHITE));

        // En la terminal rápida (track_images = false), ⌃V solo escribe 0x16 y PasteImage se ignora.
        let quick = base_ctx();
        let events = [key_down(Key::V, ctrl), egui::Event::PasteImage(Arc::clone(&img))];
        let (ops, _) = translate(&events, &quick, || None);
        assert_eq!(ops, vec![Op::Write(vec![0x16])]);

        // En la ventana principal con un agente, ⌃V y PasteImage registran la imagen y PasteImage manda ⌃V.
        let mut main_ctx = base_ctx();
        main_ctx.track_images = true;
        main_ctx.agent_or_hook = true;
        let (ops, _) = translate(&events, &main_ctx, || None);
        assert_eq!(
            ops,
            vec![
                Op::Write(vec![0x16]),
                Op::Image(ImageClip::Clipboard),
                Op::Write(vec![0x16]),
                Op::Image(ImageClip::Pasted(img)),
            ]
        );
    }

    #[test]
    fn enter_and_ctrl_c_submit_images_but_newline_modifiers_do_not() {
        let mut ctx = base_ctx();
        ctx.track_images = true;
        let none = Modifiers::NONE;
        let shift = Modifiers { shift: true, ..none };
        let alt = Modifiers { alt: true, ..none };
        let ctrl = Modifiers { ctrl: true, ..none };

        // Shift+Enter y Alt+Enter insertan salto de línea: no limpian la tira.
        let (ops, _) = translate(&[key_down(Key::Enter, shift), key_down(Key::Enter, alt)], &ctx, || None);
        assert!(!ops.contains(&Op::SubmitImages));

        // Enter limpio y Ctrl+C sí limpian las imágenes sin enviar.
        let (ops, _) = translate(&[key_down(Key::Enter, none)], &ctx, || None);
        assert_eq!(ops, vec![Op::Write(b"\r".to_vec()), Op::SubmitImages]);

        let (ops, _) = translate(&[key_down(Key::C, ctrl)], &ctx, || None);
        assert_eq!(ops, vec![Op::Write(vec![0x03]), Op::SubmitImages]);

        // En Linux/Windows, Event::Copy sin selección es Ctrl+C (^C): también limpia. Con selección solo copia.
        ctx.is_mac = false;
        let (ops, _) = translate(&[egui::Event::Copy], &ctx, || None);
        assert_eq!(ops, vec![Op::Write(vec![0x03]), Op::SubmitImages]);
        ctx.selection = Some("texto");
        let (ops, _) = translate(&[egui::Event::Copy], &ctx, || None);
        assert!(!ops.contains(&Op::SubmitImages));
    }
}
