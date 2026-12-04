//! Integración del modo voz (`[voice]`) en la app de escritorio y puente hacia el celular:
//! - dictado por micrófono directo al panel activo (`voice_toggle_dictation`, `voice_tick`),
//!   con resolución por voz de permisos pendientes («permitir», «en la sesión», «denegar»);
//! - lectura en voz alta de respuestas (`Stop`) y pedidos de decisión (`PermissionRequest`);
//! - modal inmersivo con círculo animado (orb) que transiciona según el estado del agente.

use super::*;
use crate::voice::{
    Dictation, DictationEvent, MAX_SPEECH_CHARS, Speaker, clean_for_speech, format_approval_speech, parse_voice_decision,
    resolve_locale,
};
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OrbState {
    Idle,
    Listening,
    Thinking,
    Speaking,
    Decision,
}

pub(super) struct VoiceSide {
    speaker: Speaker,
    dictation: Option<Dictation>,
    dictation_pane: Option<PaneId>,
    partial: String,
    last_spoken: String,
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
            last_spoken: String::new(),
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

    fn voice_ui_lang(&self) -> Lang {
        i18n::resolve(self.lang_override.as_deref().unwrap_or(&self.cfg.ui.language))
    }

    pub(super) fn voice_locale(&self) -> String {
        resolve_locale(&self.cfg.voice.language, self.voice_ui_lang())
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
            if let Some(txt) = final_text.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                // Si hay una decisión pendiente y el usuario respondió por voz, la resolvemos directo.
                if !self.approvals.is_empty()
                    && let Some(dec) = parse_voice_decision(&txt)
                {
                    self.answer_approval(0, dec);
                    self.voice.last_spoken = txt;
                    return;
                }
                if let Some(pane) = target {
                    if self.voice.auto_send {
                        self.orch.outbox.paste_at(pane, txt, Instant::now());
                        self.tick_outbox();
                    } else if let Some(p) = self.panes.get_mut(&pane) {
                        p.paste(&txt);
                    }
                }
            }
        }
    }

    /// Anuncia en voz alta (escritorio y celular remoto) la respuesta de un agente al terminar turno.
    pub(super) fn voice_on_agent_reply(&mut self, pane: PaneId, raw: &str) {
        let spoken = clean_for_speech(raw, MAX_SPEECH_CHARS, self.cfg.secrets.mask);
        if spoken.is_empty() {
            return;
        }
        self.voice.last_spoken = spoken.clone();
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

    /// Anuncia en voz alta (escritorio y celular remoto) un pedido de permiso/decisión («Te necesitan»).
    pub(super) fn voice_on_approval(&mut self, pane: PaneId, agent_name: &str, tool: &str, summary: &str) {
        let msg = format_approval_speech(agent_name, tool, summary, self.voice_ui_lang(), self.cfg.secrets.mask);
        self.voice.last_spoken = msg.clone();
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

    /// Ventana flotante del modo voz con círculo animado (orb), decisiones y controles.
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

        let focused = self.focused_id();
        let working = focused.and_then(|id| self.panes.get(&id)).is_some_and(|p| p.status == Status::Working);
        let listening = self.voice.dictation.is_some();
        let speaking = self.voice.speaker.is_speaking();
        let has_approval = !self.approvals.is_empty();
        let orb_state = if listening {
            OrbState::Listening
        } else if has_approval {
            OrbState::Decision
        } else if speaking {
            OrbState::Speaking
        } else if working {
            OrbState::Thinking
        } else {
            OrbState::Idle
        };

        let mut open = self.voice.modal_open || listening;
        let mut toggle_mic = false;
        let mut stop_tts = false;
        let mut approval_dec: Option<&'static str> = None;

        // Mantener la animación suave del círculo mientras el modal está abierto.
        if self.cfg.ui.animations {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        egui::Window::new(t("voice.modal_title"))
            .id(Id::unique("voice_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .max_width(400.0)
            .show(&ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;

                // Círculo animado central (clic para hablar/detener).
                ui.vertical_centered(|ui| {
                    let t_sec = ui.input(|i| i.time) as f32;
                    if paint_voice_orb(ui, orb_state, t_sec, 136.0) {
                        toggle_mic = true;
                    }
                    let status_lbl = match orb_state {
                        OrbState::Listening => t("voice.listening"),
                        OrbState::Decision => t("approvals.title"),
                        OrbState::Speaking => t("voice.title"),
                        OrbState::Thinking => "…",
                        OrbState::Idle => t("voice.start_mic"),
                    };
                    ui.label(RichText::new(status_lbl).size(ui_kit::TEXT_BODY).color(self.ui.muted));
                });

                // Subtítulo en vivo (lo que dictas o lo último que respondió el agente).
                let caption = if listening && !self.voice.partial.is_empty() {
                    Some(self.voice.partial.as_str())
                } else if !self.voice.last_spoken.is_empty() {
                    Some(self.voice.last_spoken.as_str())
                } else {
                    None
                };
                if let Some(cap) = caption {
                    ui.label(RichText::new(cap).size(ui_kit::TEXT_LEAD).color(self.ui.text));
                }

                // Tarjeta de decisión pendiente directamente dentro del modo voz.
                if let Some(a) = self.approvals.first() {
                    let has_sugg = a.suggestions.as_array().is_some_and(|s| !s.is_empty());
                    egui::Frame::new()
                        .fill(lift(self.ui.surface, 0.05))
                        .stroke(Stroke::new(1.0, self.kit().warn.gamma_multiply(0.6)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("⚠ {} · {}", a.tool, a.summary))
                                    .size(ui_kit::TEXT_BODY)
                                    .color(self.ui.text),
                            );
                            ui.horizontal(|ui| {
                                if ui.button(t("approvals.allow")).clicked() {
                                    approval_dec = Some("allow");
                                }
                                if has_sugg && ui.button(t("approvals.session")).clicked() {
                                    approval_dec = Some("session");
                                }
                                if ui.button(RichText::new(t("approvals.deny")).color(self.kit().danger)).clicked() {
                                    approval_dec = Some("deny");
                                }
                            });
                        });
                }

                ui.horizontal(|ui| {
                    let kit = self.kit();
                    let (label, fill, fg) = if listening {
                        (format!("● {}", t("voice.stop_mic")), kit.danger, crate::ui_kit::ink_on(kit.danger))
                    } else {
                        (format!("◎ {}", t("voice.start_mic")), kit.accent, kit.on_accent)
                    };
                    if ui.add(egui::Button::new(RichText::new(label).color(fg)).fill(fill).min_size(vec2(150.0, 32.0))).clicked()
                    {
                        toggle_mic = true;
                    }
                    if speaking && ui.button(t("voice.mute_now")).clicked() {
                        stop_tts = true;
                    }
                });

                if let Some(err) = &self.voice.error {
                    ui.label(RichText::new(err).size(ui_kit::TEXT_BODY).color(self.kit().danger));
                }

                ui.separator();
                ui.checkbox(&mut self.voice.speak_replies, t("voice.speak_replies"));
                ui.checkbox(&mut self.voice.speak_approvals, t("voice.speak_approvals"));
                ui.checkbox(&mut self.voice.auto_send, t("voice.auto_send"));
                ui.label(RichText::new(t("voice.mobile_hint")).size(ui_kit::TEXT_SMALL).color(self.ui.muted));
            });

        if !open {
            if let Some(d) = self.voice.dictation.take() {
                d.cancel();
            }
            self.voice.modal_open = false;
        }
        if let Some(dec) = approval_dec {
            self.answer_approval(0, dec);
        }
        if toggle_mic {
            self.voice_toggle_dictation();
        }
        if stop_tts {
            self.voice.speaker.stop();
        }
    }
}

/// Pinta el visualizador propio de nictalope: un iris nocturno / eclipse sonar con 24 marcas
/// radiales rotatorias, arcos orbitales contrarrotatorios y pupila luminosa.
fn paint_voice_orb(ui: &mut egui::Ui, state: OrbState, t: f32, side: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let painter = ui.painter();
    let center = rect.center();
    let (iris, speed, amp) = match state {
        OrbState::Idle => (Color32::from_rgb(74, 222, 128), 0.7, 0.025),
        OrbState::Listening => (Color32::from_rgb(74, 222, 128), 3.6, 0.08),
        OrbState::Thinking => (Color32::from_rgb(56, 189, 248), 2.8, 0.045),
        OrbState::Speaking => (Color32::from_rgb(52, 211, 153), 4.8, 0.09),
        OrbState::Decision => (Color32::from_rgb(245, 158, 11), 4.0, 0.075),
    };
    let pulse = 1.0 + (t * speed).sin() * amp;
    let core_r = (side * 0.25) * pulse;
    let ring_r = side * 0.37;
    let tick_in = side * 0.41;
    let tick_out = side * 0.47;

    // Halo nocturno suave + onda sonar al escuchar/hablar/decidir.
    painter.circle_filled(center, side * 0.46, iris.gamma_multiply(0.10));
    if matches!(state, OrbState::Listening | OrbState::Speaking | OrbState::Decision) {
        let wave = (t * 0.85).fract();
        let wr = core_r + wave * (side * 0.24);
        painter.circle_stroke(center, wr, Stroke::new(1.4, iris.gamma_multiply((1.0 - wave) * 0.55)));
    }

    // 24 marcas radiales de astrolabio/sonar girando suavemente.
    let tick_rot = t * (speed * 0.14);
    for i in 0..24 {
        let a = tick_rot + (i as f32) * std::f32::consts::TAU / 24.0;
        let len_in = if i % 3 == 0 { tick_in - 3.0 } else { tick_in };
        let dir = vec2(a.cos(), a.sin());
        let alpha = if i % 3 == 0 { 0.65 } else { 0.30 };
        painter.line_segment([center + dir * len_in, center + dir * tick_out], Stroke::new(1.3, iris.gamma_multiply(alpha)));
    }

    // Dos arcos orbitales contrarrotatorios.
    for (arc_r, dir_sign, alpha, width) in [(ring_r, 1.0f32, 0.85f32, 1.8f32), (ring_r * 0.84, -1.35, 0.45, 1.2)] {
        let base_a = t * speed * 0.45 * dir_sign;
        for seg in 0..2 {
            let start = base_a + seg as f32 * std::f32::consts::PI;
            let pts: Vec<egui::Pos2> = (0..=14)
                .map(|k| {
                    let a = start + (k as f32 / 14.0) * 1.45;
                    center + vec2(a.cos() * arc_r, a.sin() * arc_r)
                })
                .collect();
            painter.add(egui::Shape::line(pts, Stroke::new(width, iris.gamma_multiply(alpha))));
        }
    }

    // Núcleo obsidiana con contorno de eclipse e iris nocturno.
    painter.circle_filled(center, core_r, Color32::from_rgb(7, 9, 10));
    painter.circle_stroke(center, core_r, Stroke::new(2.0, iris));
    // Ojo geométrico (rombo suavizado) + pupila central.
    let ew = core_r * 0.68;
    let eh = core_r * 0.36;
    let eye = vec![
        center + vec2(-ew, 0.0),
        center + vec2(0.0, -eh),
        center + vec2(ew, 0.0),
        center + vec2(0.0, eh),
        center + vec2(-ew, 0.0),
    ];
    painter.add(egui::Shape::line(eye, Stroke::new(1.3, iris.gamma_multiply(0.75))));
    painter.circle_filled(center, core_r * 0.24, iris.gamma_multiply(0.88));
    painter.circle_filled(center, core_r * 0.11, Color32::from_rgb(5, 5, 7));
    resp.clicked()
}
