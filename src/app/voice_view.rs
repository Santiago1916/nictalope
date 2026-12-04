//! Integración del modo voz (`[voice]`) en la app de escritorio y puente hacia el celular:
//! - dictado por micrófono directo al panel activo (`voice_toggle_dictation`, `voice_tick`),
//!   con resolución por voz de permisos pendientes («permitir», «en la sesión», «denegar»);
//! - lectura en voz alta de respuestas (`Stop`) y pedidos de decisión (`PermissionRequest`);
//! - modal inmersivo con círculo animado (orb) que transiciona según el estado del agente.
//!
//! Es un `Feature`: responde decisiones, manda el dictado al panel y lee las decisiones pendientes
//! a través de `Services`. Lo que se anuncia vuelve como texto para el celular; el puente con la
//! terminal remota (`voice_on_agent_reply`, `voice_on_approval`) queda en `App`.

use super::feature::{Feature, Request, Services};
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

pub(super) struct Voice {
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

impl Default for Voice {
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

impl Feature for Voice {
    fn tick(&mut self, cx: &mut Services) {
        let events: Vec<DictationEvent> = match &self.dictation {
            Some(d) => d.rx.try_iter().collect(),
            None => return,
        };
        let mut done = false;
        let mut final_text: Option<String> = None;
        for ev in events {
            match ev {
                DictationEvent::Partial(p) => self.partial = p,
                DictationEvent::Final(f) => {
                    final_text = Some(f);
                    done = true;
                }
                DictationEvent::Error(e) => {
                    self.error = Some(e);
                    done = true;
                }
            }
        }
        if done {
            self.dictation = None;
            let target = self.dictation_pane.take().or(cx.focused);
            self.partial.clear();
            if let Some(txt) = final_text.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                // Si hay una decisión pendiente y el usuario respondió por voz, la resolvemos directo.
                if !cx.approvals.is_empty()
                    && let Some(dec) = parse_voice_decision(&txt)
                {
                    cx.request(Request::AnswerApproval { index: 0, decision: dec.to_string() });
                    self.last_spoken = txt;
                    return;
                }
                if let Some(pane) = target {
                    if self.auto_send {
                        cx.request(Request::Submit { pane, text: txt });
                    } else {
                        cx.request(Request::PasteRaw { pane, text: txt });
                    }
                }
            }
        }
    }

    fn overlay(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        self.modal(ui, cx);
    }

    fn shutdown(&mut self) {
        self.speaker.stop();
        if let Some(d) = self.dictation.take() {
            d.cancel();
        }
    }
}

/// El idioma de voz: `[voice] language`, o el de la interfaz.
pub(super) fn locale(cfg: &Config, lang: Lang) -> String {
    resolve_locale(&cfg.voice.language, lang)
}

impl Voice {
    pub(super) fn init(&mut self, cfg: &Config) {
        self.speak_replies = cfg.voice.speak_replies;
        self.speak_approvals = cfg.voice.speak_approvals;
        self.auto_send = cfg.voice.auto_send;
    }

    pub(super) fn auto_send(&self) -> bool {
        self.auto_send
    }

    pub(super) fn listening(&self) -> bool {
        self.dictation.is_some()
    }

    pub(super) fn speaking_on(&self) -> bool {
        self.speak_replies || self.speak_approvals
    }

    pub(super) fn toggle_modal(&mut self) {
        self.modal_open = !self.modal_open;
    }

    /// Inicia o detiene el dictado por micrófono en el panel enfocado.
    fn toggle_dictation(&mut self, cx: &mut Services) {
        if let Some(d) = &self.dictation {
            d.finish();
            return;
        }
        let Some(pane) = cx.focused else { return };
        self.speaker.stop();
        self.error = None;
        self.partial.clear();
        let locale = locale(cx.cfg, cx.lang);
        match Dictation::start(&locale, &cx.cfg.voice.stt_cmd, cx.wake.clone()) {
            Ok(d) => {
                self.dictation = Some(d);
                self.dictation_pane = Some(pane);
            }
            Err(e) => {
                self.error = Some(e);
                self.modal_open = true;
            }
        }
    }

    /// Anuncia en voz alta la respuesta de un agente al terminar turno. Devuelve lo que hay que
    /// mandar al celular remoto (`None` si no queda nada que decir).
    fn on_agent_reply(&mut self, cx: &Services, pane: PaneId, raw: &str) -> Option<String> {
        let spoken = clean_for_speech(raw, MAX_SPEECH_CHARS, cx.cfg.secrets.mask);
        if spoken.is_empty() {
            return None;
        }
        self.last_spoken = spoken.clone();
        if self.speak_replies {
            self.speaker.speak(&spoken, &cx.cfg.voice.voice);
        }
        Some(
            json!({
                "type": "voice",
                "kind": "reply",
                "pane": pane,
                "locale": locale(cx.cfg, cx.lang),
                "text": spoken,
            })
            .to_string(),
        )
    }

    /// Anuncia en voz alta un pedido de permiso/decisión («Te necesitan»). Devuelve lo que hay que
    /// mandar al celular remoto.
    fn on_approval(&mut self, cx: &Services, pane: PaneId, agent_name: &str, tool: &str, summary: &str) -> String {
        let msg = format_approval_speech(agent_name, tool, summary, cx.lang, cx.cfg.secrets.mask);
        self.last_spoken = msg.clone();
        if self.speak_approvals {
            self.speaker.speak(&msg, &cx.cfg.voice.voice);
        }
        json!({
            "type": "voice",
            "kind": "approval",
            "pane": pane,
            "locale": locale(cx.cfg, cx.lang),
            "text": msg,
        })
        .to_string()
    }

    /// Ventana flotante del modo voz con círculo animado (orb), decisiones y controles.
    fn modal(&mut self, ui: &mut egui::Ui, cx: &mut Services) {
        if !self.modal_open && self.dictation.is_none() {
            return;
        }
        let ctx = ui.ctx().clone();
        if self.modal_open && ctx.input(|i| i.key_pressed(Key::Escape)) {
            if let Some(d) = self.dictation.take() {
                d.cancel();
            }
            self.modal_open = false;
            return;
        }

        let working = cx.focused.and_then(|id| cx.panes.get(id)).is_some_and(|p| p.status == Status::Working);
        let listening = self.dictation.is_some();
        let speaking = self.speaker.is_speaking();
        let has_approval = !cx.approvals.is_empty();
        let (look, kit) = (cx.look, cx.kit());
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

        let mut open = self.modal_open || listening;
        let mut toggle_mic = false;
        let mut stop_tts = false;
        let mut approval_dec: Option<&'static str> = None;

        // Mantener la animación suave del círculo mientras el modal está abierto.
        if cx.cfg.ui.animations {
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
                    ui.label(RichText::new(status_lbl).size(13.0).color(look.muted));
                });

                // Subtítulo en vivo (lo que dictas o lo último que respondió el agente).
                let caption = if listening && !self.partial.is_empty() {
                    Some(self.partial.as_str())
                } else if !self.last_spoken.is_empty() {
                    Some(self.last_spoken.as_str())
                } else {
                    None
                };
                if let Some(cap) = caption {
                    ui.label(RichText::new(cap).size(12.5).color(look.text));
                }

                // Tarjeta de decisión pendiente directamente dentro del modo voz.
                if let Some(a) = cx.approvals.first() {
                    let has_sugg = a.suggestions.as_array().is_some_and(|s| !s.is_empty());
                    egui::Frame::new()
                        .fill(lift(look.surface, 0.05))
                        .stroke(Stroke::new(1.0, kit.warn.gamma_multiply(0.6)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(format!("⚠ {} · {}", a.tool, a.summary)).size(12.0).color(look.text));
                            ui.horizontal(|ui| {
                                if ui.button(t("approvals.allow")).clicked() {
                                    approval_dec = Some("allow");
                                }
                                if has_sugg && ui.button(t("approvals.session")).clicked() {
                                    approval_dec = Some("session");
                                }
                                if ui.button(RichText::new(t("approvals.deny")).color(kit.danger)).clicked() {
                                    approval_dec = Some("deny");
                                }
                            });
                        });
                }

                ui.horizontal(|ui| {
                    let (label, fill, fg) = if listening {
                        (format!("● {}", t("voice.stop_mic")), kit.danger, Color32::WHITE)
                    } else {
                        (format!("◎ {}", t("voice.start_mic")), look.accent, Color32::from_rgb(5, 46, 22))
                    };
                    if ui.add(egui::Button::new(RichText::new(label).color(fg)).fill(fill).min_size(vec2(150.0, 32.0))).clicked()
                    {
                        toggle_mic = true;
                    }
                    if speaking && ui.button(t("voice.mute_now")).clicked() {
                        stop_tts = true;
                    }
                });

                if let Some(err) = &self.error {
                    ui.label(RichText::new(err).size(12.0).color(kit.danger));
                }

                ui.separator();
                ui.checkbox(&mut self.speak_replies, t("voice.speak_replies"));
                ui.checkbox(&mut self.speak_approvals, t("voice.speak_approvals"));
                ui.checkbox(&mut self.auto_send, t("voice.auto_send"));
                ui.label(RichText::new(t("voice.mobile_hint")).size(11.5).color(look.muted));
            });

        if !open {
            if let Some(d) = self.dictation.take() {
                d.cancel();
            }
            self.modal_open = false;
        }
        if let Some(dec) = approval_dec {
            cx.request(Request::AnswerApproval { index: 0, decision: dec.to_string() });
        }
        if toggle_mic {
            self.toggle_dictation(cx);
        }
        if stop_tts {
            self.speaker.stop();
        }
    }
}

/// El puente entre la voz y la terminal remota, que todavía vive en `App`.
impl App {
    pub(super) fn voice_locale(&self) -> String {
        locale(&self.cfg, i18n::resolve(self.lang_override.as_deref().unwrap_or(&self.cfg.ui.language)))
    }

    pub(super) fn voice_auto_send(&self) -> bool {
        self.features.voice.auto_send()
    }

    /// Anuncia en voz alta (escritorio y celular remoto) la respuesta de un agente al terminar turno.
    pub(super) fn voice_on_agent_reply(&mut self, pane: PaneId, raw: &str) {
        if let Some(payload) = self.with_features(|fs, cx| fs.voice.on_agent_reply(cx, pane, raw)) {
            self.remote_broadcast_voice(payload);
        }
    }

    /// Anuncia en voz alta (escritorio y celular remoto) un pedido de permiso/decisión («Te necesitan»).
    pub(super) fn voice_on_approval(&mut self, pane: PaneId, agent_name: &str, tool: &str, summary: &str) {
        let payload = self.with_features(|fs, cx| fs.voice.on_approval(cx, pane, agent_name, tool, summary));
        self.remote_broadcast_voice(payload);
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
