//! Cursor estable: qué cursor se dibuja en un panel, a partir de lo que pide el programa y del foco.
//!
//! Lo que llega cuadro a cuadro puede saltar: una TUI esconde el cursor (`ESC[?25l`) mientras se
//! redibuja y lo vuelve a mostrar enseguida, cambia de forma varias veces seguidas, o el foco de la
//! terminal dura un solo cuadro. Pintarlo tal cual hace que el cursor parpadee sin que nadie lo pidió.
//! Acá cada cosa tiene su histéresis: esconderlo, cambiarle la forma y cambiar lleno/hueco solo se
//! ven si el cambio dura un rato; mostrarlo es inmediato. Un programa que de verdad lo esconde (less,
//! vim, Claude Code con su propio cursor) lo esconde igual, apenas pasa ese rato.
//!
//! El parpadeo (`[terminal] cursor_blink`) es aparte: apagado de fábrica; prendido, alterna cada
//! [`BLINK`] y se queda fijo mientras escribes.

use std::time::{Duration, Instant};

use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::vte::ansi::CursorShape;

/// Cuánto tiene que seguir escondido el cursor para que deje de verse.
pub const HIDE_HOLD: Duration = Duration::from_millis(180);
/// Cuánto tiene que durar una forma nueva para dibujarla.
pub const SHAPE_HOLD: Duration = Duration::from_millis(150);
/// Cuánto tiene que durar un cambio de foco para pasar de lleno a hueco (o al revés).
pub const FOCUS_HOLD: Duration = Duration::from_millis(80);
/// Medio periodo del parpadeo, como las terminales comunes.
pub const BLINK: Duration = Duration::from_millis(530);

/// Un valor que solo cambia si el valor nuevo se sostiene un rato.
#[derive(Debug, Clone, Copy)]
pub struct Steady<T> {
    shown: T,
    pending: Option<(T, Instant)>,
}

impl<T: Copy + PartialEq> Steady<T> {
    pub fn new(v: T) -> Self {
        Self { shown: v, pending: None }
    }

    /// Lo que se ve ahora, dado el valor de este cuadro. `hold` es cuánto tiene que sostenerse `raw`
    /// para reemplazar al que se ve (cero = de inmediato).
    pub fn update(&mut self, raw: T, now: Instant, hold: Duration) -> T {
        if raw == self.shown {
            self.pending = None;
        } else {
            let since = match self.pending {
                Some((v, since)) if v == raw => since,
                _ => now,
            };
            if now.saturating_duration_since(since) >= hold {
                self.shown = raw;
                self.pending = None;
            } else {
                self.pending = Some((raw, since));
            }
        }
        self.shown
    }

    /// Cuánto falta para que el cambio pendiente se vea (para pedir un cuadro en ese momento).
    pub fn wait(&self, now: Instant, hold: Duration) -> Option<Duration> {
        self.pending.map(|(_, since)| hold.saturating_sub(now.saturating_duration_since(since)))
    }
}

/// Lo que dice el terminal en este cuadro.
#[derive(Debug, Clone, Copy)]
pub struct Raw {
    /// `SHOW_CURSOR` y una forma distinta de `Hidden`.
    pub visible: bool,
    pub shape: CursorShape,
    pub point: Point,
    /// El panel tiene el teclado.
    pub focused: bool,
}

/// Lo que se dibuja: forma, celda (de la pantalla, sin el desplazamiento del historial) y si va lleno.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub shape: CursorShape,
    pub point: Point,
    pub focused: bool,
}

/// Estado del cursor de un panel.
#[derive(Debug, Clone)]
pub struct Cursor {
    pub blink: bool,
    visible: Steady<bool>,
    shape: Steady<CursorShape>,
    focused: Steady<bool>,
    /// Dónde estaba la última vez que se vio: mientras se esconde un momento, se dibuja ahí (la TUI
    /// lo mueve a dibujar su spinner y lo trae de vuelta).
    point: Point,
    /// Ya se dibujó alguna vez (el primer cuadro se toma tal cual, sin esperar).
    started: bool,
}

impl Cursor {
    pub fn new(blink: bool) -> Self {
        Self {
            blink,
            visible: Steady::new(true),
            shape: Steady::new(CursorShape::Block),
            focused: Steady::new(false),
            point: Point::new(Line(0), Column(0)),
            started: false,
        }
    }

    /// El cursor de este cuadro (`None` = no se dibuja) y, si algo cambia solo, cuándo pedir el
    /// próximo cuadro. `last_input` es la última vez que se le escribió al panel (frena el parpadeo).
    pub fn update(&mut self, raw: Raw, now: Instant, last_input: Instant) -> (Option<Look>, Option<Duration>) {
        if !self.started {
            self.started = true;
            self.visible = Steady::new(raw.visible);
            self.focused = Steady::new(raw.focused);
            if raw.visible {
                self.shape = Steady::new(raw.shape);
            }
        }
        let hide_hold = if raw.visible { Duration::ZERO } else { HIDE_HOLD };
        let visible = self.visible.update(raw.visible, now, hide_hold);
        // La forma y la posición solo se toman de cuadros con el cursor a la vista.
        if raw.visible {
            self.point = raw.point;
            self.shape.update(raw.shape, now, SHAPE_HOLD);
        }
        let focused = self.focused.update(raw.focused, now, FOCUS_HOLD);
        let mut wake = [self.visible.wait(now, hide_hold), self.shape.wait(now, SHAPE_HOLD), self.focused.wait(now, FOCUS_HOLD)]
            .into_iter()
            .flatten()
            .min();
        if !visible {
            return (None, wake);
        }
        let look = Look { shape: self.shape.shown, point: self.point, focused };
        if self.blink && focused {
            let (on, next) = blink_phase(now.saturating_duration_since(last_input));
            wake = Some(wake.map_or(next, |w| w.min(next)));
            if !on {
                return (None, wake);
            }
        }
        (Some(look), wake)
    }
}

/// Si el cursor está prendido tras `since_input` sin escribir, y cuánto falta para el próximo cambio.
/// Empieza prendido: al escribir se queda fijo y el parpadeo arranca de nuevo.
pub fn blink_phase(since_input: Duration) -> (bool, Duration) {
    let period = BLINK.as_millis();
    let ms = since_input.as_millis();
    let on = (ms / period).is_multiple_of(2);
    let next = Duration::from_millis((period - ms % period) as u64);
    (on, next)
}

/// Registro por cuadro de lo que pide el terminal y lo que se dibuja (`NICTALOPE_CURSOR_DEBUG=1`),
/// para medir de dónde viene un parpadeo. Sin la variable no cuesta más que leer un `bool`.
pub fn debug_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("NICTALOPE_CURSOR_DEBUG").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn raw(visible: bool, focused: bool) -> Raw {
        Raw { visible, shape: CursorShape::Block, point: Point::new(Line(3), Column(2)), focused }
    }

    #[test]
    fn steady_ignores_short_changes() {
        let t0 = Instant::now();
        let mut s = Steady::new(true);
        assert!(s.update(false, t0, ms(100)));
        assert!(s.update(false, t0 + ms(50), ms(100)));
        assert_eq!(s.wait(t0 + ms(50), ms(100)), Some(ms(50)));
        // Vuelve antes de tiempo: se olvida el cambio pendiente.
        assert!(s.update(true, t0 + ms(60), ms(100)));
        assert_eq!(s.wait(t0 + ms(60), ms(100)), None);
        assert!(s.update(false, t0 + ms(70), ms(100)));
        assert!(s.update(false, t0 + ms(169), ms(100)));
        assert!(!s.update(false, t0 + ms(170), ms(100)));
        assert_eq!(s.wait(t0 + ms(170), ms(100)), None);
    }

    #[test]
    fn steady_with_zero_hold_is_immediate() {
        let mut s = Steady::new(false);
        assert!(s.update(true, Instant::now(), Duration::ZERO));
    }

    #[test]
    fn focus_flipping_every_frame_keeps_the_cursor_filled() {
        let t0 = Instant::now();
        let mut c = Cursor::new(false);
        let (look, _) = c.update(raw(true, true), t0, t0);
        assert!(look.unwrap().focused, "el primer cuadro se toma tal cual");
        // Un foco que se cae y vuelve cada cuadro (60 cuadros por segundo) no lo vuelve hueco.
        for i in 1..120u64 {
            let (look, _) = c.update(raw(true, i % 2 == 0), t0 + FOCUS_HOLD + ms(i * 16), t0);
            assert!(look.unwrap().focused, "cuadro {i}");
        }
    }

    #[test]
    fn losing_focus_for_real_turns_hollow() {
        let t0 = Instant::now();
        let mut c = Cursor::new(false);
        c.update(raw(true, true), t0, t0);
        c.update(raw(true, true), t0 + FOCUS_HOLD, t0);
        let t1 = t0 + ms(500);
        let (look, wake) = c.update(raw(true, false), t1, t0);
        assert!(look.unwrap().focused);
        assert_eq!(wake, Some(FOCUS_HOLD), "pide un cuadro para cuando el cambio se vea");
        let (look, _) = c.update(raw(true, false), t1 + FOCUS_HOLD, t0);
        assert!(!look.unwrap().focused);
    }

    #[test]
    fn spinner_hiding_the_cursor_briefly_keeps_it_in_place() {
        let t0 = Instant::now();
        let mut c = Cursor::new(false);
        let home = Point::new(Line(10), Column(4));
        let at = |visible, point| Raw { visible, shape: CursorShape::Block, point, focused: true };
        c.update(at(true, home), t0, t0);
        // Cada 80 ms la TUI lo esconde, lo lleva al spinner y lo trae de vuelta.
        for i in 0..50u64 {
            let t = t0 + ms(i * 80);
            let (look, _) = c.update(at(false, Point::new(Line(0), Column(60))), t, t0);
            assert_eq!(look.map(|l| l.point), Some(home), "escondido un momento: sigue donde estaba");
            let (look, _) = c.update(at(true, home), t + ms(40), t0);
            assert_eq!(look.map(|l| l.point), Some(home));
        }
    }

    #[test]
    fn a_program_that_really_hides_it_hides_it() {
        let t0 = Instant::now();
        let mut c = Cursor::new(false);
        c.update(raw(true, true), t0, t0);
        let (look, wake) = c.update(raw(false, true), t0 + ms(10), t0);
        assert!(look.is_some());
        assert_eq!(wake, Some(HIDE_HOLD));
        let (look, wake) = c.update(raw(false, true), t0 + ms(10) + HIDE_HOLD, t0);
        assert!(look.is_none());
        assert_eq!(wake, None, "escondido y quieto: no pide cuadros");
        // Mostrarlo es inmediato.
        let (look, _) = c.update(raw(true, true), t0 + ms(1000), t0);
        assert!(look.is_some());
    }

    #[test]
    fn quick_shape_changes_are_ignored() {
        let t0 = Instant::now();
        let mut c = Cursor::new(false);
        let shaped = |shape| Raw { visible: true, shape, point: Point::new(Line(0), Column(0)), focused: true };
        c.update(shaped(CursorShape::Block), t0, t0);
        for i in 0..20u64 {
            let shape = if i % 2 == 0 { CursorShape::Beam } else { CursorShape::Block };
            let (look, _) = c.update(shaped(shape), t0 + ms(i * 30), t0);
            assert_eq!(look.unwrap().shape, CursorShape::Block);
        }
        // Un cambio que dura (vim pasa a insertar) sí se ve.
        let t1 = t0 + ms(1000);
        c.update(shaped(CursorShape::Beam), t1, t0);
        let (look, _) = c.update(shaped(CursorShape::Beam), t1 + SHAPE_HOLD, t0);
        assert_eq!(look.unwrap().shape, CursorShape::Beam);
    }

    #[test]
    fn blink_phase_alternates_and_starts_on() {
        assert_eq!(blink_phase(ms(0)), (true, BLINK));
        assert_eq!(blink_phase(ms(529)), (true, ms(1)));
        assert_eq!(blink_phase(ms(530)), (false, BLINK));
        assert_eq!(blink_phase(ms(1060)), (true, BLINK));
    }

    #[test]
    fn blink_is_off_by_default_and_stops_while_typing() {
        let t0 = Instant::now();
        let mut steady = Cursor::new(false);
        steady.update(raw(true, true), t0, t0);
        for i in 0..40u64 {
            let (look, wake) = steady.update(raw(true, true), t0 + FOCUS_HOLD + ms(i * 100), t0);
            assert!(look.is_some());
            assert_eq!(wake, None, "sin parpadeo no pide cuadros");
        }

        let mut blink = Cursor::new(true);
        blink.update(raw(true, true), t0, t0);
        blink.update(raw(true, true), t0 + FOCUS_HOLD, t0);
        let (look, _) = blink.update(raw(true, true), t0 + BLINK + ms(10), t0);
        assert!(look.is_none(), "medio periodo después se apaga");
        // Escribiendo (cada 200 ms) se queda prendido.
        for i in 0..20u64 {
            let typed = t0 + ms(2000 + i * 200);
            let (look, wake) = blink.update(raw(true, true), typed + ms(100), typed);
            assert!(look.is_some());
            assert!(wake.is_some());
        }
        // Sin foco no parpadea (queda hueco y quieto).
        let t2 = t0 + ms(10_000);
        blink.update(raw(true, false), t2, t0);
        let (look, wake) = blink.update(raw(true, false), t2 + FOCUS_HOLD, t0);
        assert!(look.is_some_and(|l| !l.focused));
        assert_eq!(wake, None);
    }
}
