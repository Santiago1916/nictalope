//! Accesibilidad: lo que ve un lector de pantalla (VoiceOver, Narrador, Orca) de cada panel.
//!
//! La grilla de la terminal es un dibujo propio, así que egui no sabe qué texto hay. Acá se saca
//! una foto de las líneas visibles y del cursor; la vista (`app/a11y_view.rs`) la publica en el
//! árbol de AccessKit. La foto se rehace solo cuando el panel cambió (salida nueva, scroll o
//! tamaño), no en cada cuadro.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line as GridLine};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

use crate::layout::PaneId;

/// Largo máximo de un tramo de texto: AccessKit guarda los comienzos de palabra en `u8`.
pub const MAX_RUN: usize = 255;

/// `[ui] accessibility`: cuándo se publica el árbol de accesibilidad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Solo cuando un lector de pantalla (u otra herramienta de accesibilidad) lo pide.
    Auto,
    /// Desde el primer cuadro, sin esperar a que lo pidan.
    On,
    /// Nunca: ni siquiera si lo pide una herramienta del sistema.
    Off,
}

impl Mode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "yes" | "si" | "sí" => Mode::On,
            "off" | "false" | "no" => Mode::Off,
            _ => Mode::Auto,
        }
    }
}

/// Una línea visible: su texto y, por carácter, cuántos bytes ocupa, en qué columna empieza y
/// cuántas columnas usa (los caracteres anchos, como los emoji o el CJK, usan dos).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub text: String,
    pub lens: Vec<u8>,
    pub cols: Vec<u16>,
    pub widths: Vec<u8>,
}

impl Row {
    pub fn chars(&self) -> usize {
        self.lens.len()
    }

    /// Índice de carácter de una columna de la grilla (el del carácter que la cubre, o el final).
    pub fn char_at_col(&self, col: usize) -> usize {
        self.cols.iter().zip(&self.widths).position(|(&c, &w)| col < c as usize + w.max(1) as usize).unwrap_or(self.chars())
    }

    /// Tramos de a lo sumo `MAX_RUN` caracteres, como rangos de índices de carácter.
    pub fn chunks(&self) -> Vec<std::ops::Range<usize>> {
        let n = self.chars();
        if n == 0 {
            // Una línea vacía es un tramo vacío.
            return std::iter::once(0..0).collect();
        }
        (0..n).step_by(MAX_RUN).map(|s| s..(s + MAX_RUN).min(n)).collect()
    }

    /// Bytes del texto que ocupan los caracteres `range`.
    pub fn byte_range(&self, range: &std::ops::Range<usize>) -> std::ops::Range<usize> {
        let start: usize = self.lens[..range.start].iter().map(|&l| l as usize).sum();
        let len: usize = self.lens[range.clone()].iter().map(|&l| l as usize).sum();
        start..start + len
    }
}

/// Foto de la pantalla de un panel tal como se ve (con el scroll del historial aplicado).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    pub rows: Vec<Row>,
    /// Cursor como (línea visible, índice de carácter en esa línea), si está a la vista.
    pub cursor: Option<(usize, usize)>,
    /// Todo el texto visible, una línea por fila (se arma una vez por foto).
    value: String,
}

impl Screen {
    /// Todo el texto visible, una línea por fila.
    pub fn text(&self) -> &str {
        &self.value
    }
}

/// Las líneas visibles del panel, sin los espacios del final ni las líneas vacías de abajo
/// (salvo hasta la del cursor, para que su posición siga teniendo sentido).
/// `hidden`: celdas que la guardia de secretos tapa en pantalla; el lector las recibe tapadas también.
pub fn snapshot<T: EventListener>(term: &Term<T>, hidden: &[crate::secrets_guard::Hidden]) -> Screen {
    let grid = term.grid();
    let offset = grid.display_offset() as i32;
    let screen = grid.screen_lines();
    let cursor = term.grid().cursor.point;
    let cursor_row = cursor.line.0 + offset;
    let cursor_row = (0..screen as i32).contains(&cursor_row).then_some(cursor_row as usize);
    let mut rows = Vec::with_capacity(screen);
    for visible in 0..screen {
        let line = &grid[GridLine(visible as i32 - offset)];
        let mut cells = Vec::with_capacity(grid.columns());
        for c in 0..grid.columns() {
            let cell = &line[Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let mut s = String::new();
            // `Hidden.line` es la fila de la vista (como en `Pane::paint`), no la línea de la grilla.
            if hidden.iter().any(|h| h.line == visible as i32 && h.cols.contains(&c)) {
                s.push(crate::secrets_guard::DOT);
            } else {
                s.push(cell.c);
                if let Some(zw) = cell.zerowidth() {
                    s.extend(zw);
                }
            }
            cells.push((s, c, if cell.flags.contains(Flags::WIDE_CHAR) { 2u8 } else { 1u8 }));
        }
        // Sin los espacios del final, salvo los que hagan falta para llegar al cursor.
        let keep_to = if cursor_row == Some(visible) { cursor.column.0 } else { 0 };
        while cells.last().is_some_and(|(s, c, _)| s.trim().is_empty() && *c >= keep_to) {
            cells.pop();
        }
        rows.push(row_from(cells));
    }
    let last_text = rows.iter().rposition(|r| !r.text.is_empty()).map_or(0, |i| i + 1);
    rows.truncate(last_text.max(cursor_row.map_or(0, |c| c + 1)));
    let cursor = cursor_row.map(|r| (r, rows.get(r).map_or(0, |row| row.char_at_col(cursor.column.0))));
    let value = rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join("\n");
    Screen { rows, cursor, value }
}

fn row_from(cells: Vec<(String, usize, u8)>) -> Row {
    let mut row = Row::default();
    for (s, col, width) in cells {
        // Los caracteres de control o vacíos se leen como espacio.
        let s = if s.chars().all(|c| c == '\0' || c.is_control()) { " ".to_string() } else { s };
        row.lens.push(s.len().min(u8::MAX as usize) as u8);
        row.cols.push(col.min(u16::MAX as usize) as u16);
        row.widths.push(width);
        row.text.push_str(&s);
    }
    row
}

/// Comienzos de palabra (índices de carácter) dentro de un tramo, para moverse por palabras.
pub fn word_starts(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev_word = false;
    for (i, c) in text.chars().enumerate().take(MAX_RUN) {
        let word = c.is_alphanumeric() || c == '_';
        if word && !prev_word && i > 0 {
            out.push(i as u8);
        }
        prev_word = word;
    }
    out
}

/// Lo que dice si la foto de un panel sigue valiendo: salida, scroll, tamaño y cursor.
/// (cambios, scroll, columnas, filas, línea y columna del cursor, ¿secretos tapados?).
pub type Key = (u64, usize, usize, usize, i32, usize, bool);

/// La clave del panel ahora: `changes` (sube con cada salida) más el scroll, el tamaño y el cursor.
/// `masked`: si los secretos se están tapando ahora (no mientras se muestran con ⌘⌥V, ni con `mask` apagado);
/// si cambia, la foto se rehace aunque la pantalla no se haya movido.
pub fn key<T>(changes: u64, term: &Term<T>, masked: bool) -> Key {
    let g = term.grid();
    (changes, g.display_offset(), g.columns(), g.screen_lines(), g.cursor.point.line.0, g.cursor.point.column.0, masked)
}

/// Tiempo mínimo entre dos fotos del mismo panel.
pub const MIN_REBUILD: Duration = Duration::from_millis(100);

/// Fotos por panel; `rebuilds` cuenta cuántas veces hubo que rehacer alguna.
#[derive(Default)]
pub struct Cache {
    map: HashMap<PaneId, (Key, Arc<Screen>, Instant)>,
    pub rebuilds: u64,
    /// Si en el cuadro anterior el árbol estaba activo (para avisar cuando cambia).
    pub was_active: bool,
}

impl Cache {
    /// La foto del panel: la guardada si `key` no cambió, o una nueva hecha con `make`. Con salida
    /// continua se rehace a lo sumo cada `MIN_REBUILD` (un lector no lee a 60 cuadros por segundo):
    /// mientras tanto devuelve la anterior y `true`, para pedir otro cuadro más tarde.
    pub fn get(&mut self, id: PaneId, key: Key, now: Instant, make: impl FnOnce() -> Screen) -> (Arc<Screen>, bool) {
        match self.map.get(&id) {
            Some((k, s, _)) if *k == key => (s.clone(), false),
            Some((_, s, at)) if now.saturating_duration_since(*at) < MIN_REBUILD => (s.clone(), true),
            _ => {
                self.rebuilds += 1;
                let s = Arc::new(make());
                self.map.insert(id, (key, s.clone(), now));
                (s, false)
            }
        }
    }

    /// Olvida los paneles que ya no existen.
    pub fn retain(&mut self, alive: impl Fn(&PaneId) -> bool) {
        self.map.retain(|id, _| alive(id));
    }

    /// Olvida un panel cerrado aunque el árbol de accesibilidad esté inactivo.
    pub fn remove(&mut self, id: PaneId) {
        self.map.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    fn term(cols: usize, rows: usize, input: &str) -> Term<VoidListener> {
        let mut t = Term::new(Config::default(), &TermSize::new(cols, rows), VoidListener);
        let mut p: Processor<StdSyncHandler> = Processor::new();
        p.advance(&mut t, input.as_bytes());
        t
    }

    #[test]
    fn visible_text_and_cursor() {
        let t = term(20, 5, "echo hola-accesible\r\nhola-accesible\r\n$ ");
        let s = snapshot(&t, &[]);
        assert_eq!(s.text(), "echo hola-accesible\nhola-accesible\n$ ");
        // El cursor queda después de "$ ", en la tercera línea.
        assert_eq!(s.cursor, Some((2, 2)));
        assert_eq!(s.rows.len(), 3);
    }

    #[test]
    fn masked_cells_reach_the_reader_masked() {
        let t = term(20, 3, "key abcdef\r\n$ ");
        let hidden = [crate::secrets_guard::Hidden { line: 0, cols: 4..8 }];
        let s = snapshot(&t, &hidden);
        let dot = crate::secrets_guard::DOT;
        assert_eq!(s.text(), format!("key {}ef\n$ ", dot.to_string().repeat(4)));
    }

    #[test]
    fn masked_cells_follow_the_scroll() {
        use alacritty_terminal::grid::Scroll;
        let mut t = term(20, 3, "a\r\nb\r\nkey abcdef\r\nc\r\nd\r\n$ ");
        t.scroll_display(Scroll::Delta(1));
        // La fila 0 de la vista es ahora "key abcdef": ahí se tapa, aunque en la grilla sea otra línea.
        let hidden = [crate::secrets_guard::Hidden { line: 0, cols: 4..8 }];
        let s = snapshot(&t, &hidden);
        let dot = crate::secrets_guard::DOT.to_string().repeat(4);
        assert_eq!(s.text().lines().next(), Some(format!("key {dot}ef").as_str()));
    }

    #[test]
    fn empty_screen_keeps_cursor_line() {
        let t = term(10, 4, "");
        let s = snapshot(&t, &[]);
        assert_eq!(s.rows.len(), 1);
        assert_eq!(s.cursor, Some((0, 0)));
        assert_eq!(s.text(), "");
    }

    #[test]
    fn wide_chars_take_two_columns() {
        let t = term(10, 2, "a日b");
        let s = snapshot(&t, &[]);
        let row = &s.rows[0];
        assert_eq!(row.text, "a日b");
        assert_eq!(row.cols, vec![0, 1, 3]);
        assert_eq!(row.widths, vec![1, 2, 1]);
        assert_eq!(row.lens, vec![1, 3, 1]);
        // La columna 2 es la mitad derecha del carácter ancho.
        assert_eq!(row.char_at_col(2), 1);
        assert_eq!(row.char_at_col(4), 3);
        assert_eq!(s.cursor, Some((0, 3)));
    }

    #[test]
    fn long_lines_split_in_runs() {
        let line = "x".repeat(600);
        let t = term(600, 2, &line);
        let s = snapshot(&t, &[]);
        let chunks = s.rows[0].chunks();
        assert_eq!(chunks, vec![0..255, 255..510, 510..600]);
        assert_eq!(s.rows[0].byte_range(&chunks[1]), 255..510);
    }

    #[test]
    fn words_and_modes() {
        assert_eq!(word_starts("ls -la src/"), vec![4, 7]);
        assert_eq!(Mode::parse("auto"), Mode::Auto);
        assert_eq!(Mode::parse("OFF"), Mode::Off);
        assert_eq!(Mode::parse("on"), Mode::On);
        assert_eq!(Mode::parse("cualquiera"), Mode::Auto);
    }

    #[test]
    fn cache_rebuilds_only_on_change() {
        let mut c = Cache::default();
        let id = PaneId::default();
        let t0 = Instant::now();
        let later = t0 + MIN_REBUILD;
        let key = (1, 0, 80, 24, 0, 0, true);
        c.get(id, key, t0, Screen::default);
        let (_, stale) = c.get(id, key, later, || panic!("no debía rehacerse"));
        assert!(!stale);
        assert_eq!(c.rebuilds, 1);
        // Cambió, pero hace muy poco de la última foto: se queda la anterior y avisa.
        let (_, stale) = c.get(id, (2, 0, 80, 24, 0, 0, true), t0, || panic!("muy pronto"));
        assert!(stale);
        c.get(id, (2, 0, 80, 24, 0, 0, true), later, Screen::default);
        assert_eq!(c.rebuilds, 2);
        c.remove(id);
        c.get(id, (2, 0, 80, 24, 0, 0, true), later, Screen::default);
        assert_eq!(c.rebuilds, 3);
        c.retain(|_| false);
        c.get(id, key, later, Screen::default);
        assert_eq!(c.rebuilds, 4);
    }
}
