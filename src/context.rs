//! Semáforo de contexto: cuándo la tarjeta de un panel avisa que su ventana de contexto se está
//! llenando (y ofrece mandarle `/compact`), y cuándo conviene esperar para mandarlo.
//!
//! El porcentaje sale del statusLine de Claude Code (`context_window.used_percentage`), que llega
//! por el puente a `HookState.quota.context_pct`.

/// Umbral de fábrica (`[sidebar] context_warn`).
pub const DEFAULT_THRESHOLD: u8 = 80;

/// El comando que se le manda al agente para compactar la conversación.
pub const COMPACT: &str = "/compact";

/// El porcentaje (redondeado, de 0 a 100) si el panel pasó el umbral; `None` si no hay dato o no
/// llega. Un umbral de 0 apaga el aviso; uno mayor que 100 se toma como 100.
pub fn warn(pct: Option<f64>, threshold: u8) -> Option<u8> {
    let pct = pct.filter(|p| p.is_finite())?;
    if threshold == 0 {
        return None;
    }
    let threshold = f64::from(threshold.min(100));
    (pct >= threshold).then(|| pct.round().clamp(0.0, 100.0) as u8)
}

/// Qué puede hacer el botón de `/compact` según el estado del agente.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compact {
    /// Se puede mandar ya.
    Ready,
    /// El agente está trabajando: el `/compact` se mezclaría con lo que hace.
    Busy,
    /// Ya está compactando.
    Running,
}

pub fn compact_state(working: bool, compacting: bool) -> Compact {
    if compacting {
        Compact::Running
    } else if working {
        Compact::Busy
    } else {
        Compact::Ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_from_the_threshold_up() {
        assert_eq!(warn(None, 80), None);
        assert_eq!(warn(Some(79.4), 80), None);
        assert_eq!(warn(Some(80.0), 80), Some(80));
        assert_eq!(warn(Some(86.6), 80), Some(87));
        // Umbral propio.
        assert_eq!(warn(Some(60.0), 50), Some(60));
        assert_eq!(warn(Some(60.0), 70), None);
        // 0 lo apaga; arriba de 100 solo avisa con la ventana llena.
        assert_eq!(warn(Some(99.0), 0), None);
        assert_eq!(warn(Some(99.0), 200), None);
        assert_eq!(warn(Some(100.0), 200), Some(100));
        // Datos raros del statusLine no rompen nada.
        assert_eq!(warn(Some(f64::NAN), 80), None);
        assert_eq!(warn(Some(130.0), 80), Some(100));
    }

    #[test]
    fn compact_waits_for_the_agent() {
        assert_eq!(compact_state(false, false), Compact::Ready);
        assert_eq!(compact_state(true, false), Compact::Busy);
        assert_eq!(compact_state(true, true), Compact::Running);
        assert_eq!(compact_state(false, true), Compact::Running);
    }
}
