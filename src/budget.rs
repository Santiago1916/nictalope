//! Freno de gasto por panel: el costo de la sesión de Claude (lo manda su statusLine) contra un
//! presupuesto en USD. Al pasar `warn_at` (80 %) avisa una vez; al llegar al 100 % el panel queda
//! retenido: sus pedidos de permiso esperan en la bandeja sin que nada los apruebe solo y su cola
//! de prompts no despacha el siguiente, hasta que subas el presupuesto o elijas «seguir» para esa
//! sesión. Sin presupuesto (0) no hace nada.
//!
//! Todo lo que le escribe a un panel retenido pasa por el mismo punto (`budget_gate_send` en
//! `app/budget_view.rs`): la API `nictalope send`, la difusión, la verificación y el relevo mandan
//! el texto a la cola del panel en vez de teclearlo. Y el sumidero de todo, el outbox
//! (`tick_outbox`), vuelve a mirar el freno justo antes de pegar: lo que se agendó antes de que el
//! panel quedara retenido (la cola, `/compact`, la sugerencia del atascado, la difusión) vuelve a la
//! cola en vez de salir. Lo que viene de la cola, de un relevo o de la verificación, además, solo se
//! pega si en el panel sigue corriendo un agente: si salió y quedó el shell, el pegado y su Enter
//! se ejecutarían como comandos.
//!
//! La carrera del `Stop`: el costo llega por el statusLine, que puede venir *después* del `Stop`
//! del turno que cruzó el límite. Por eso, con presupuesto, la cola nunca despacha en el `Stop`
//! mismo: espera un statusLine posterior al `Stop` (o, como mucho, `SETTLE`, 3 s) y decide con el
//! costo que haya entonces (retiene si lo alcanzó, despacha si no). Mientras espera, lo que se
//! le mande al panel también va a la cola.
//!
//! Lo que el freno **no** hace: no corta el turno en curso. Las herramientas que Claude ya tiene
//! permitidas (reglas de la sesión, `--dangerously-skip-permissions` o modo bypass) no pasan por la
//! bandeja y siguen gastando hasta el próximo pedido de permiso o el `Stop`; ahí se frena. Un
//! agente en modo bypass podría además abrir otro agente con `nictalope split --command`: por eso
//! la API le niega `split` con comando a un panel retenido (sin comando, un shell, sí puede).
//!
//! El costo de Codex, agy y opencode llega por `AgentUsage` (el que informan o el estimado con sus
//! tokens); sin costo conocido el freno no actúa.
//! Aquí vive solo la lógica (con tests); la interfaz está en `app/budget_view.rs`.

use serde::Deserialize;
use std::time::{Duration, Instant};

/// Lo más que espera la cola, después del `Stop`, un statusLine con el costo del turno.
pub const SETTLE: Duration = Duration::from_secs(3);

/// Qué hace la cola del panel después de un `Stop` (o mientras espera el costo).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// Despacha lo siguiente.
    Go,
    /// Espera el statusLine del turno (o `SETTLE`).
    Wait,
    /// Retenido por el presupuesto: no despacha hasta que lo sueltes.
    Hold,
}

/// Tolerancia para decidir que el costo bajó (sesión nueva) y no es ruido de redondeo.
const DROP_EPS: f64 = 0.000_5;

/// `[budget]` del config.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct BudgetConfig {
    /// Presupuesto por sesión de Claude, en USD (0 = apagado). Cada panel puede tener el suyo.
    pub session_usd: f64,
    /// Fracción del presupuesto en que avisa (0.8 = 80 %). Fuera de (0, 1) no hay aviso previo.
    pub warn_at: f64,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self { session_usd: 0.0, warn_at: 0.8 }
    }
}

impl BudgetConfig {
    fn warn_fraction(&self) -> Option<f64> {
        (self.warn_at.is_finite() && self.warn_at > 0.0 && self.warn_at < 1.0).then_some(self.warn_at)
    }
}

/// Lo que hay que avisar después de un costo nuevo (una sola vez por umbral y presupuesto).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alert {
    /// Pasó `warn_at` del presupuesto.
    Warn { cost: f64, limit: f64 },
    /// Llegó al presupuesto: el panel queda retenido.
    Exhausted { cost: f64, limit: f64 },
}

/// En qué punto está el panel (para pintar la tarjeta y la bandeja).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Sin presupuesto o sin costo conocido.
    Off,
    /// Por debajo del aviso.
    Under,
    /// Entre el aviso y el presupuesto.
    Warn,
    /// Llegó al presupuesto: retenido.
    Held,
    /// Pasó el presupuesto, pero elegiste «seguir» en esta sesión.
    Released,
}

/// El freno de un panel.
#[derive(Clone, Debug, Default)]
pub struct Brake {
    /// Presupuesto propio del panel: `None` usa el del config; `Some(0.0)` lo apaga en este panel.
    pub custom: Option<f64>,
    /// Sesión de Claude a la que corresponde el costo (si cambia, el freno se rearma).
    session: Option<String>,
    /// Último costo visto.
    cost: Option<f64>,
    /// Presupuesto con el que ya se avisó cada umbral: cambiarlo (subirlo) rearma los avisos.
    warned_for: Option<f64>,
    exhausted_for: Option<f64>,
    /// «Seguir» en esta sesión: no retiene ni avisa más hasta la próxima sesión.
    released: bool,
    /// La cola del panel no despachó en un `Stop` por el freno: al soltarlo sale lo siguiente.
    pub stalled: bool,
    /// Llegó un statusLine desde el `Stop` (mientras la cola espera).
    fresh: bool,
    /// La cola espera el costo del turno desde este `Stop`.
    waiting: Option<Instant>,
}

impl Brake {
    /// Presupuesto vigente en USD (0 = sin freno).
    pub fn limit(&self, cfg: &BudgetConfig) -> f64 {
        let l = self.custom.unwrap_or(cfg.session_usd);
        if l.is_finite() && l > 0.0 { l } else { 0.0 }
    }

    pub fn cost(&self) -> Option<f64> {
        self.cost
    }

    /// Llegó un costo nuevo de la sesión `session` (si el statusLine la trae).
    pub fn observe(&mut self, cfg: &BudgetConfig, session: Option<&str>, cost: f64) -> Option<Alert> {
        if !cost.is_finite() || cost < 0.0 {
            return None;
        }
        let other_session = matches!((session, self.session.as_deref()), (Some(s), Some(old)) if s != old);
        // `/clear` o una sesión nueva en el mismo panel: el costo vuelve a empezar.
        let dropped = self.cost.is_some_and(|c| cost + DROP_EPS < c);
        if other_session || dropped {
            self.rearm();
        }
        if let Some(s) = session {
            self.session = Some(s.to_string());
        }
        self.cost = Some(cost);
        self.fresh = true;
        let limit = self.limit(cfg);
        if limit <= 0.0 || self.released {
            return None;
        }
        if cost >= limit {
            if self.exhausted_for == Some(limit) {
                return None;
            }
            // Si saltó directo al 100 %, el aviso del 80 % ya no hace falta.
            self.exhausted_for = Some(limit);
            self.warned_for = Some(limit);
            return Some(Alert::Exhausted { cost, limit });
        }
        if let Some(w) = cfg.warn_fraction()
            && cost >= w * limit
            && self.warned_for != Some(limit)
        {
            self.warned_for = Some(limit);
            return Some(Alert::Warn { cost, limit });
        }
        None
    }

    /// ¿El panel está retenido? (Presupuesto vigente, costo que lo alcanzó y sin «seguir».)
    pub fn holds(&self, cfg: &BudgetConfig) -> bool {
        self.level(cfg) == Level::Held
    }

    pub fn level(&self, cfg: &BudgetConfig) -> Level {
        let limit = self.limit(cfg);
        let Some(cost) = self.cost.filter(|_| limit > 0.0) else { return Level::Off };
        if cost >= limit {
            return if self.released { Level::Released } else { Level::Held };
        }
        match cfg.warn_fraction() {
            Some(w) if cost >= w * limit => Level::Warn,
            _ => Level::Under,
        }
    }

    /// Sube el presupuesto del panel `add` USD sobre el vigente. Los avisos se rearman solos
    /// (van atados al presupuesto con que se dieron).
    pub fn raise(&mut self, cfg: &BudgetConfig, add: f64) {
        if !add.is_finite() || add <= 0.0 {
            return;
        }
        let base = match self.limit(cfg) {
            // Sin presupuesto no hay nada que subir: se parte del costo actual.
            0.0 => self.cost.unwrap_or(0.0),
            l => l,
        };
        self.custom = Some(round_cents(base + add));
    }

    /// Presupuesto propio del panel (`None`: el del config).
    pub fn set_custom(&mut self, usd: Option<f64>) {
        self.custom = usd.filter(|v| v.is_finite()).map(|v| round_cents(v.max(0.0)));
    }

    /// «Seguir» en esta sesión: no retiene hasta que empiece otra.
    pub fn release(&mut self) {
        self.released = true;
    }

    /// ¿La cola está esperando el costo del turno?
    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Llegó el `Stop` del agente: ¿la cola despacha ya, espera el costo o queda retenida?
    pub fn on_stop(&mut self, cfg: &BudgetConfig, now: Instant) -> Gate {
        if self.holds(cfg) {
            self.stalled = true;
            return Gate::Hold;
        }
        let limit = self.limit(cfg);
        // Sin presupuesto, con «seguir» o sin ningún costo conocido (no es Claude) el freno no actúa.
        if limit <= 0.0 || self.released || self.cost.is_none() {
            return Gate::Go;
        }
        // El costo del turno puede llegar después del `Stop`: se espera un statusLine nuevo.
        self.fresh = false;
        self.waiting = Some(now);
        Gate::Wait
    }

    /// Cada cuadro, mientras la cola espera: decide en cuanto llega el statusLine o pasa `SETTLE`.
    pub fn settle(&mut self, cfg: &BudgetConfig, now: Instant) -> Gate {
        let Some(at) = self.waiting else { return Gate::Go };
        if self.holds(cfg) {
            self.waiting = None;
            self.stalled = true;
            return Gate::Hold;
        }
        if self.fresh || now.saturating_duration_since(at) >= SETTLE {
            self.waiting = None;
            return Gate::Go;
        }
        Gate::Wait
    }

    fn rearm(&mut self) {
        self.warned_for = None;
        self.exhausted_for = None;
        self.released = false;
    }
}

fn round_cents(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// `$1.23`, con más decimales si el monto es chico (los centavos de una sesión corta).
pub fn usd(v: f64) -> String {
    if v.abs() < 0.995 && v != 0.0 { format!("${v:.3}") } else { format!("${v:.2}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(usd: f64) -> BudgetConfig {
        BudgetConfig { session_usd: usd, warn_at: 0.8 }
    }

    fn warn(cost: f64, limit: f64) -> Option<Alert> {
        Some(Alert::Warn { cost, limit })
    }

    fn out(cost: f64, limit: f64) -> Option<Alert> {
        Some(Alert::Exhausted { cost, limit })
    }

    #[test]
    fn without_budget_nothing_happens() {
        let c = cfg(0.0);
        let mut b = Brake::default();
        for cost in [0.1, 5.0, 500.0] {
            assert_eq!(b.observe(&c, Some("s"), cost), None);
        }
        assert!(!b.holds(&c));
        assert_eq!(b.level(&c), Level::Off);
        // Tampoco con un presupuesto negativo o roto.
        for bad in [-1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Brake::default().limit(&cfg(bad)), 0.0);
        }
    }

    #[test]
    fn warns_once_at_80_percent() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        assert_eq!(b.observe(&c, Some("s"), 0.5), None);
        assert_eq!(b.level(&c), Level::Under);
        assert_eq!(b.observe(&c, Some("s"), 0.8), warn(0.8, 1.0));
        assert_eq!(b.observe(&c, Some("s"), 0.85), None);
        assert_eq!(b.observe(&c, Some("s"), 0.99), None);
        assert_eq!(b.level(&c), Level::Warn);
        assert!(!b.holds(&c));
    }

    #[test]
    fn holds_once_at_100_percent() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        b.observe(&c, Some("s"), 0.9);
        assert_eq!(b.observe(&c, Some("s"), 1.0), out(1.0, 1.0));
        assert!(b.holds(&c));
        assert_eq!(b.observe(&c, Some("s"), 1.2), None);
        assert_eq!(b.observe(&c, Some("s"), 1.4), None);
        assert!(b.holds(&c));
    }

    #[test]
    fn jumping_past_both_thresholds_only_says_exhausted() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        assert_eq!(b.observe(&c, Some("s"), 0.1), None);
        assert_eq!(b.observe(&c, Some("s"), 1.3), out(1.3, 1.0));
        assert_eq!(b.observe(&c, Some("s"), 1.5), None);
    }

    #[test]
    fn raising_the_budget_releases_and_rearms() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        b.observe(&c, Some("s"), 1.05);
        assert!(b.holds(&c));
        b.raise(&c, 1.0);
        assert_eq!(b.limit(&c), 2.0);
        assert!(!b.holds(&c));
        assert_eq!(b.observe(&c, Some("s"), 1.2), None);
        assert_eq!(b.observe(&c, Some("s"), 1.6), warn(1.6, 2.0));
        assert_eq!(b.observe(&c, Some("s"), 2.0), out(2.0, 2.0));
        assert!(b.holds(&c));
        // Subirlo poco suelta por un rato: el siguiente costo lo vuelve a retener (otro umbral, otro aviso).
        b.raise(&c, 0.01);
        assert!(!b.holds(&c));
        assert_eq!(b.observe(&c, Some("s"), 2.02), out(2.02, 2.01));
        assert!(b.holds(&c));
        // Sumas raras no cambian nada.
        b.raise(&c, -3.0);
        b.raise(&c, f64::NAN);
        assert_eq!(b.limit(&c), 2.01);
    }

    #[test]
    fn continue_lasts_until_the_session_changes() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        b.observe(&c, Some("a"), 1.1);
        b.release();
        assert!(!b.holds(&c));
        assert_eq!(b.level(&c), Level::Released);
        assert_eq!(b.observe(&c, Some("a"), 3.0), None);
        assert!(!b.holds(&c));
        // Otra sesión en el mismo panel: el freno vuelve a mirar desde cero.
        assert_eq!(b.observe(&c, Some("b"), 0.2), None);
        assert_eq!(b.observe(&c, Some("b"), 0.8), warn(0.8, 1.0));
        assert_eq!(b.observe(&c, Some("b"), 1.0), out(1.0, 1.0));
        assert!(b.holds(&c));
    }

    #[test]
    fn a_cost_that_drops_means_a_new_session() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        // Sin id de sesión (statusLine viejo): la baja del costo basta.
        b.observe(&c, None, 0.9);
        b.observe(&c, None, 1.2);
        b.release();
        assert_eq!(b.observe(&c, None, 0.05), None);
        assert_eq!(b.level(&c), Level::Under);
        assert_eq!(b.observe(&c, None, 0.85), warn(0.85, 1.0));
        // El ruido de redondeo no cuenta como baja.
        assert_eq!(b.observe(&c, None, 0.8499), None);
    }

    #[test]
    fn the_pane_budget_wins_over_the_config() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        b.set_custom(Some(0.5));
        assert_eq!(b.observe(&c, Some("s"), 0.5), out(0.5, 0.5));
        // 0 en el panel: sin freno aunque el config tenga uno.
        b.set_custom(Some(0.0));
        assert!(!b.holds(&c));
        assert_eq!(b.observe(&c, Some("s"), 9.0), None);
        // Presupuesto solo en el panel, sin el del config.
        let off = cfg(0.0);
        let mut p = Brake::default();
        p.set_custom(Some(2.0));
        assert_eq!(p.observe(&off, Some("s"), 2.5), out(2.5, 2.0));
        p.set_custom(None);
        assert!(!p.holds(&off));
    }

    #[test]
    fn changing_the_config_rearms_and_releases() {
        let mut b = Brake::default();
        b.observe(&cfg(1.0), Some("s"), 1.1);
        assert!(b.holds(&cfg(1.0)));
        assert!(!b.holds(&cfg(2.0)));
        assert_eq!(b.observe(&cfg(2.0), Some("s"), 1.7), warn(1.7, 2.0));
    }

    #[test]
    fn warn_at_out_of_range_skips_the_warning_only() {
        for w in [0.0, 1.0, 1.5, -0.2, f64::NAN] {
            let c = BudgetConfig { session_usd: 1.0, warn_at: w };
            let mut b = Brake::default();
            assert_eq!(b.observe(&c, Some("s"), 0.95), None, "warn_at = {w}");
            assert_eq!(b.observe(&c, Some("s"), 1.0), out(1.0, 1.0), "warn_at = {w}");
        }
    }

    #[test]
    fn broken_costs_are_ignored() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        b.observe(&c, Some("s"), 0.5);
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(b.observe(&c, Some("s"), bad), None);
        }
        assert_eq!(b.cost(), Some(0.5));
        // Sin costo conocido el freno no retiene.
        assert!(!Brake::default().holds(&c));
    }

    #[test]
    fn stop_never_waits_without_a_brake() {
        let now = Instant::now();
        // Sin presupuesto o sin costo conocido (Codex, agy…) despacha en el acto.
        let mut off = Brake::default();
        off.observe(&cfg(0.0), Some("s"), 50.0);
        assert_eq!(off.on_stop(&cfg(0.0), now), Gate::Go);
        assert_eq!(Brake::default().on_stop(&cfg(1.0), now), Gate::Go);
        assert!(!off.waiting());
    }

    #[test]
    fn stop_waits_for_a_statusline_after_it() {
        let c = cfg(1.0);
        let now = Instant::now();
        let mut b = Brake::default();
        // Lejos del límite y con statusLines en el turno, igual espera uno posterior al Stop.
        b.observe(&c, Some("s"), 0.3);
        assert_eq!(b.on_stop(&c, now), Gate::Wait);
        assert!(b.waiting());
        assert_eq!(b.settle(&c, now + Duration::from_millis(500)), Gate::Wait);
        b.observe(&c, Some("s"), 0.31);
        assert_eq!(b.settle(&c, now + Duration::from_millis(600)), Gate::Go);
        assert!(!b.waiting());
    }

    #[test]
    fn a_late_statusline_that_crosses_the_limit_holds() {
        let c = cfg(1.0);
        let now = Instant::now();
        let mut b = Brake::default();
        // Aunque el último costo conocido esté lejos del límite.
        b.observe(&c, Some("s"), 0.5);
        assert_eq!(b.on_stop(&c, now), Gate::Wait);
        assert_eq!(b.observe(&c, Some("s"), 1.4), out(1.4, 1.0));
        assert_eq!(b.settle(&c, now + Duration::from_millis(200)), Gate::Hold);
        assert!(b.stalled && !b.waiting());
        assert_eq!(b.on_stop(&c, now), Gate::Hold);
    }

    #[test]
    fn without_a_new_statusline_it_goes_after_settle() {
        let c = cfg(1.0);
        let now = Instant::now();
        let mut b = Brake::default();
        b.observe(&c, Some("s"), 0.95);
        assert_eq!(b.on_stop(&c, now), Gate::Wait);
        assert_eq!(b.settle(&c, now + SETTLE - Duration::from_millis(1)), Gate::Wait);
        assert_eq!(b.settle(&c, now + SETTLE), Gate::Go);
    }

    #[test]
    fn continue_skips_the_wait() {
        let c = cfg(1.0);
        let mut b = Brake::default();
        b.observe(&c, Some("s"), 1.5);
        b.release();
        assert_eq!(b.on_stop(&c, Instant::now()), Gate::Go);
    }

    #[test]
    fn formats_usd() {
        assert_eq!(usd(1.0), "$1.00");
        assert_eq!(usd(12.345), "$12.35");
        assert_eq!(usd(0.123), "$0.123");
        assert_eq!(usd(0.0), "$0.00");
    }

    #[test]
    fn config_parses_from_toml() {
        let c: BudgetConfig = toml::from_str("session_usd = 2.5").unwrap();
        assert_eq!(c, BudgetConfig { session_usd: 2.5, warn_at: 0.8 });
    }
}
