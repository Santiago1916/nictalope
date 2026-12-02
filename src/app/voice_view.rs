//! Integración del modo voz (`[voice]`) en la app de escritorio y puente hacia el celular:
//! - dictado por micrófono directo al panel activo (`voice_toggle_dictation`, `voice_tick`);
//! - lectura en voz alta de respuestas (`Stop`) y pedidos de permiso (`PermissionRequest`);
//! - modal/popover compacto con controles de micrófono, lectura en voz alta y auto-envío.

use super::*;
use crate::voice::{Dictation, DictationEvent, MAX_SPEECH_CHARS, Speaker, clean_for_speech, resolve_locale};
use serde_json::json;

pub(super) struct VoiceSide {
    speaker: Speaker,
    dictation: Option<Dictation>,
    dictation_pane: Option<PaneId>,
    partial: String,
    modal_open: bool,
    speak_replies: bool,
    speak_approvals: bool,
    auto_send: bool,
    error: Option<String>,
}

impl Default for VoiceSide {
    fn default() -> Self {
        Self {
            speaker: Speaker::default(),
            dictation: None,
            dictation_pane: None,
            partial: String::new(),
            modal_open: false,
            speak_replies: false,
            speak_approvals: false,
            auto_send: true,
            error: None,
        }
    }
}

impl App {
    pub(super) fn voice_init(&mut self) {
        self.voice.speak_replies = self.cfg.voice.speak_replies;
        self.voice.speak_approvals = self.cfg.voice.speak_approvals;
        self.voice.auto_send = self.cfg.voice.auto_send;
    }

    pub(super) fn voice_locale(&self) -> String {
        let lang = i18n::resolve(self.lang_override.as_deref().unwrap_or(&self.cfg.ui.language));
        resolve_locale(&self.cfg.voice.language, lang)
    }

    pub(super) fn voice_auto_send(&self) -> bool {
        self.voice.auto_send
    }

    pub(super) fn voice_listening(&self) -> bool {
        self.voice.dictation.is_some()
    }

    pub(super) fn voice_speaking_on(&self) -> bool {
        self.voice.speak_replies || self.voice.speak_approvals
    }

    pub(super) fn toggle_voice_modal(&mut self) {
        self.voice.modal_open = !self.voice.modal_open;
    }

    /// Inicia o detiene el dictado por micrófono en el panel enfocado.
    pub(super) fn voice_toggle_dictation(&mut self) {
        if let Some(d) = &self.voice.dictation {
            d.finish();
            return;
        }
        let Some(pane) = self.focused_id() else { return };
        self.voice.speaker.stop();
        self.voice.error = None;
        self.voice.partial.clear();
        let locale = self.voice_locale();
        let ctx = self.ctx.clone();
        let wake = Arc::new(move || ctx.request_repaint());
        match Dictation::start(&locale, &self.cfg.voice.stt_cmd, wake) {
            Ok(d) => {
                self.voice.dictation = Some(d);
                self.voice.dictation_pane = Some(pane);
            }
            Err(e) => {
                self.voice.error = Some(e);
                self.voice.modal_open = true;
            }
        }
    }

    pub(super) fn voice_tick(&mut self) {
        let events: Vec<DictationEvent> = match &self.voice.dictation {
            Some(d) => d.rx.try_iter().collect(),
            None => return,
        };
        let mut done = false;
        let mut final_text: Option<String> = None;
        for ev in events {
            match ev {
                DictationEvent::Partial(p) => self.voice.partial = p,
                DictationEvent::Final(f) => {
                    final_text = Some(f);
                    done = true;
                }
                DictationEvent::Error(e) => {
                    self.voice.error = Some(e);
                    done = true;
                }
            }
        }
        if done {
            self.voice.dictation = None;
            let target = self.voice.dictation_pane.take().or_else(|| self.focused_id());
            self.voice.partial.clear();
            if let Some(txt) = final_text.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
                && let Some(pane) = target
            {
                if self.voice.auto_send {
                    self.orch.outbox.paste_at(pane, txt, Instant::now());
                    self.tick_outbox();
                } else if let Some(p) = self.panes.get_mut(&pane) {
                    p.paste(&txt);
                }
            }
        }
    }

    /// Anuncia en voz alta (escritorio y celular remoto) la respuesta de un agente al terminar turno.
    pub(super) fn voice_on_agent_reply(&self, pane: PaneId, raw: &str) {
        let spoken = clean_for_speech(raw, MAX_SPEECH_CHARS, self.cfg.secrets.mask);
        if spoken.is_empty() {
            return;
        }
        if self.voice.speak_replies {
            self.voice.speaker.speak(&spoken, &self.cfg.voice.voice);
        }
        let payload = json!({
            "type": "voice",
            "kind": "reply",
            "pane": pane,
            "locale": self.voice_locale(),
            "text": spoken,
        })
        .to_string();
        self.remote_broadcast_voice(payload);
    }

    /// Anuncia en voz alta (escritorio y celular remoto) un pedido de permiso («Te necesitan»).
    pub(super) fn voice_on_approval(&self, pane: PaneId, agent_name: &str, tool: &str) {
        let msg = tf("approvals.notify", &[("agent", agent_name), ("tool", tool)]);
        if self.voice.speak_approvals {
            self.voice.speaker.speak(&msg, &self.cfg.voice.voice);
        }
        let payload = json!({
            "type": "voice",
            "kind": "approval",
            "pane": pane,
            "locale": self.voice_locale(),
            "text": msg,
        })
        .to_string();
        self.remote_broadcast_voice(payload);
    }

    pub(super) fn voice_shutdown(&mut self) {
        self.voice.speaker.stop();
        if let Some(d) = self.voice.dictation.take() {
            d.cancel();
        }
    }

    /// Ventana flotante del modo voz: dictado en vivo + opciones de lectura en voz alta.
    pub(super) fn voice_modal(&mut self, ui: &mut egui::Ui) {
        if !self.voice.modal_open && self.voice.dictation.is_none() {
            return;
        }
        let ctx = ui.ctx().clone();
        if self.voice.modal_open && ctx.input(|i| i.key_pressed(Key::Escape)) {
            if let Some(d) = self.voice.dictation.take() {
                d.cancel();
            }
            self.voice.modal_open = false;
            return;
        }

        let mut open = self.voice.modal_open || self.voice.dictation.is_some();
        let mut toggle_mic = false;
        let mut stop_tts = false;

        egui::Window::new(t("voice.modal_title"))
            .id(Id::unique("voice_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .max_width(400.0)
            .show(&ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let listening = self.voice.dictation.is_some();

                ui.horizontal(|ui| {
                    let (label, fill, fg) = if listening {
                        (format!("⏹ {}", t("voice.stop_mic")), self.kit().danger, Color32::WHITE)
                    } else {
                        (format!("🎙 {}", t("voice.start_mic")), self.ui.accent, Color32::from_rgb(5, 46, 22))
                    };
                    if ui.add(egui::Button::new(RichText::new(label).color(fg)).fill(fill).min_size(vec2(150.0, 32.0))).clicked()
                    {
                        toggle_mic = true;
                    }
                    if self.voice.speaker.is_speaking() && ui.button(t("voice.mute_now")).clicked() {
                        stop_tts = true;
                    }
                });

                if listening {
                    let preview = if self.voice.partial.is_empty() { t("voice.listening") } else { &self.voice.partial };
                    ui.label(RichText::new(preview).size(13.0).color(self.ui.text));
                }

                if let Some(err) = &self.voice.error {
                    ui.label(RichText::new(err).size(12.0).color(self.kit().danger));
                }

                ui.separator();
                ui.checkbox(&mut self.voice.speak_replies, t("voice.speak_replies"));
                ui.checkbox(&mut self.voice.speak_approvals, t("voice.speak_approvals"));
                ui.checkbox(&mut self.voice.auto_send, t("voice.auto_send"));
                ui.label(RichText::new(t("voice.mobile_hint")).size(11.5).color(self.ui.muted));
            });

        if !open {
            if let Some(d) = self.voice.dictation.take() {
                d.cancel();
            }
            self.voice.modal_open = false;
        }
        if toggle_mic {
            self.voice_toggle_dictation();
        }
        if stop_tts {
            self.voice.speaker.stop();
        }
    }
}
