//! Terminal emulation state wrapper built on `alacritty_terminal`.
//!
//! Translates raw VT/ANSI byte streams into structured grid snapshots,
//! scrollback views, text selections, and terminal metadata without
//! exposing `alacritty_terminal` internals to UI crates.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event as AlacrittyEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{
    point_to_viewport, viewport_to_point, Config as TermConfig, Term, TermMode,
};
use alacritty_terminal::vte::ansi::{
    Color as AnsiColor, CursorShape as AnsiCursorShape, NamedColor, Processor,
};
use gema_core::TermSize;

/// Options controlling [`TerminalEngine::search`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// A single match located inside the terminal grid or scrollback history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    /// Grid line index (`0..rows` for active viewport, negative for scrollback history).
    pub line: i32,
    pub start_col: usize,
    pub end_col: usize,
}

/// Color representation for a rendered terminal cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellColor {
    DefaultFg,
    DefaultBg,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Visual shape of the terminal cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Underline,
    Beam,
    HollowBlock,
    Hidden,
}

/// Snapshot of the terminal cursor state in viewport coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorState {
    pub col: usize,
    pub row: usize,
    pub visible: bool,
    pub shape: CursorShape,
}

/// Single rendered cell within a [`TerminalSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderedCell {
    pub ch: char,
    pub fg: CellColor,
    pub bg: CellColor,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub dim: bool,
    pub strikeout: bool,
    pub wide_char_spacer: bool,
    pub selected: bool,
}

impl Default for RenderedCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: CellColor::DefaultFg,
            bg: CellColor::DefaultBg,
            bold: false,
            italic: false,
            underline: false,
            inverse: false,
            dim: false,
            strikeout: false,
            wide_char_spacer: false,
            selected: false,
        }
    }
}

/// Immutable snapshot of the visible terminal viewport and metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSnapshot {
    pub size: TermSize,
    pub rows: Vec<Vec<RenderedCell>>,
    /// For each row, whether its line goes on in the next row.
    pub wrapped: Vec<bool>,
    pub cursor: CursorState,
    pub display_offset: usize,
    pub history_size: usize,
    pub is_alt_screen: bool,
    /// The program asked for the mouse and scrolls by itself.
    pub reports_wheel: bool,
    pub title: Option<String>,
}

#[derive(Clone, Default)]
struct EngineEventProxy {
    title: Arc<Mutex<Option<String>>>,
}

impl EventListener for EngineEventProxy {
    fn send_event(&self, event: AlacrittyEvent) {
        match event {
            AlacrittyEvent::Title(title) => {
                if let Ok(mut guard) = self.title.lock() {
                    *guard = Some(title);
                }
            }
            AlacrittyEvent::ResetTitle => {
                if let Ok(mut guard) = self.title.lock() {
                    *guard = None;
                }
            }
            _ => {}
        }
    }
}

struct GridDimensions {
    cols: usize,
    rows: usize,
}

impl Dimensions for GridDimensions {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// One turn of the wheel in the form that the program asked for. Empty when that
/// form cannot express the position.
fn wheel_report(mode: TermMode, up: bool, col: usize, row: usize) -> Vec<u8> {
    let button: u8 = if up { 64 } else { 65 };
    if mode.contains(TermMode::SGR_MOUSE) {
        return format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes();
    }
    let mut report = vec![0x1b, b'[', b'M', 32 + button];
    for position in [col, row] {
        let value = position + 33;
        if let Ok(byte) = u8::try_from(value) {
            if byte < 0x80 || !mode.contains(TermMode::UTF8_MOUSE) {
                report.push(byte);
                continue;
            }
        }
        // Two bytes are the most that this form knows.
        match u32::try_from(value).ok().and_then(char::from_u32) {
            Some(c) if mode.contains(TermMode::UTF8_MOUSE) && value < 0x800 => {
                report.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            _ => return Vec::new(),
        }
    }
    report
}

/// Stateful terminal emulator wrapping `alacritty_terminal::Term`.
pub struct TerminalEngine {
    term: Term<EngineEventProxy>,
    processor: Processor,
    size: TermSize,
    event_proxy: EngineEventProxy,
}

impl TerminalEngine {
    /// Creates a new terminal engine with the given grid dimensions and scrollback capacity.
    pub fn new(size: TermSize, scrollback_lines: usize) -> Self {
        let config = TermConfig {
            scrolling_history: scrollback_lines,
            ..TermConfig::default()
        };
        let dims = GridDimensions {
            cols: usize::from(size.cols),
            rows: usize::from(size.rows),
        };
        let event_proxy = EngineEventProxy::default();
        let term = Term::new(config, &dims, event_proxy.clone());

        Self {
            term,
            processor: Processor::new(),
            size,
            event_proxy,
        }
    }

    /// Feeds raw VT/ANSI bytes from a PTY or remote stream into the terminal parser.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
    }

    /// Resizes the terminal grid and reflows/adjusts rows according to `alacritty_terminal`.
    pub fn resize(&mut self, size: TermSize) {
        self.size = size;
        let dims = GridDimensions {
            cols: usize::from(size.cols),
            rows: usize::from(size.rows),
        };
        self.term.resize(dims);
    }

    /// Scrolls the viewport by `delta` lines (positive scrolls up into history, negative down).
    pub fn scroll_display(&mut self, delta: i32) {
        self.term.scroll_display(Scroll::Delta(delta));
    }

    /// What to send to the program when the wheel turns over a cell (positive is
    /// up), or `None` when the wheel belongs to the scrollback.
    pub fn wheel_input(&self, lines: i32, col: usize, row: usize) -> Option<Vec<u8>> {
        let mode = *self.term.mode();
        let up = lines > 0;
        let once = if mode.intersects(TermMode::MOUSE_MODE) {
            wheel_report(mode, up, col, row)
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let prefix = if mode.contains(TermMode::APP_CURSOR) {
                b'O'
            } else {
                b'['
            };
            vec![0x1b, prefix, if up { b'A' } else { b'B' }]
        } else {
            return None;
        };
        Some(once.repeat(lines.unsigned_abs() as usize))
    }

    /// Scrolls the viewport `offset` lines up from the newest output.
    pub fn scroll_to_offset(&mut self, offset: usize) {
        let target = offset.min(self.term.history_size()) as i32;
        let current = self.term.grid().display_offset() as i32;
        self.scroll_display(target - current);
    }

    /// Scrolls the viewport so `line` (`0..rows` active, `< 0` scrollback) becomes visible.
    pub fn scroll_to_line(&mut self, line: i32) {
        let rows = usize::from(self.size.rows);
        if rows == 0 {
            return;
        }
        let current = self.term.grid().display_offset();
        let vp = line + current as i32;
        if vp >= 0 && vp < rows as i32 {
            return;
        }
        let target = ((rows as i32 / 3) - line).max(0) as usize;
        let clamped = target.min(self.term.history_size());
        let delta = clamped as i32 - current as i32;
        if delta != 0 {
            self.term.scroll_display(Scroll::Delta(delta));
        }
    }

    /// Searches both scrollback history and visible screen lines for `query`.
    pub fn search(&self, query: &str, options: SearchOptions) -> Result<Vec<SearchMatch>, String> {
        if query.is_empty() {
            return Ok(Vec::new());
        }

        let base_pattern = if options.regex {
            query.to_string()
        } else {
            regex::escape(query)
        };
        let pattern = if options.whole_word {
            format!(r"\b(?:{base_pattern})\b")
        } else {
            base_pattern
        };

        let re = regex::RegexBuilder::new(&pattern)
            .case_insensitive(!options.case_sensitive)
            .size_limit(1 << 20)
            .build()
            .map_err(|err| err.to_string())?;

        let grid = self.term.grid();
        let history_len = self.term.history_size() as i32;
        let screen_rows = i32::from(self.size.rows);
        let num_cols = usize::from(self.size.cols);

        let mut matches = Vec::new();
        let mut line_text = String::with_capacity(num_cols);
        let mut spans: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(num_cols);

        for line_idx in -history_len..screen_rows {
            line_text.clear();
            spans.clear();
            let row = &grid[Line(line_idx)];
            for col_idx in 0..num_cols {
                let cell = &row[Column(col_idx)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    if let Some(last) = spans.last_mut() {
                        last.3 = col_idx + 1;
                    }
                    continue;
                }
                let byte_start = line_text.len();
                line_text.push(cell.c);
                let byte_end = line_text.len();
                spans.push((byte_start, byte_end, col_idx, col_idx + 1));
            }

            let trimmed_len = line_text.trim_end_matches(' ').len();
            if trimmed_len == 0 {
                continue;
            }
            let search_slice = &line_text[..trimmed_len];

            for found in re.find_iter(search_slice) {
                if found.start() == found.end() {
                    continue;
                }
                let mut start_col = None;
                let mut end_col = 0;
                for &(b_start, b_end, c_start, c_end) in &spans {
                    if b_end <= found.start() {
                        continue;
                    }
                    if b_start >= found.end() {
                        break;
                    }
                    if start_col.is_none() {
                        start_col = Some(c_start);
                    }
                    end_col = c_end;
                }
                if let Some(start_col) = start_col {
                    matches.push(SearchMatch {
                        line: line_idx,
                        start_col,
                        end_col,
                    });
                }
            }
        }

        Ok(matches)
    }

    /// Starts a simple text selection at viewport cell `(col, row)`.
    pub fn start_selection(&mut self, col: usize, row: usize) {
        let point = self.clamped_viewport_point(col, row);
        self.term.selection = Some(Selection::new(SelectionType::Simple, point, Side::Left));
    }

    /// Extends the active text selection to viewport cell `(col, row)`. The cells at
    /// both ends belong to it, also when it goes backwards.
    pub fn update_selection(&mut self, col: usize, row: usize) {
        let point = self.clamped_viewport_point(col, row);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, Side::Right);
            selection.include_all();
        }
    }

    /// Clears any active text selection.
    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// Returns the currently selected text, if any.
    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    /// Captures an immutable snapshot of the current visible grid and terminal state.
    pub fn snapshot(&self) -> TerminalSnapshot {
        let num_cols = usize::from(self.size.cols);
        let num_rows = usize::from(self.size.rows);
        let mut rows = vec![vec![RenderedCell::default(); num_cols]; num_rows];
        let mut wrapped = vec![false; num_rows];

        let content = self.term.renderable_content();
        let display_offset = content.display_offset;
        let cursor_shape = map_cursor_shape(content.cursor.shape);

        for indexed in content.display_iter {
            if let Some(vp) = point_to_viewport(display_offset, indexed.point) {
                if vp.line < num_rows && vp.column.0 < num_cols {
                    let flags = indexed.cell.flags;
                    wrapped[vp.line] |= flags.contains(Flags::WRAPLINE);
                    let selected = content.selection.is_some_and(|range| {
                        range.contains_cell(&indexed, content.cursor.point, content.cursor.shape)
                    });

                    rows[vp.line][vp.column.0] = RenderedCell {
                        ch: indexed.cell.c,
                        fg: resolve_color(indexed.cell.fg, content.colors, true),
                        bg: resolve_color(indexed.cell.bg, content.colors, false),
                        bold: flags.contains(Flags::BOLD),
                        italic: flags.contains(Flags::ITALIC),
                        underline: flags.intersects(Flags::ALL_UNDERLINES),
                        inverse: flags.contains(Flags::INVERSE),
                        dim: flags.contains(Flags::DIM),
                        strikeout: flags.contains(Flags::STRIKEOUT),
                        wide_char_spacer: flags
                            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER),
                        selected,
                    };
                }
            }
        }

        let cursor = match point_to_viewport(display_offset, content.cursor.point) {
            Some(vp) if vp.line < num_rows && vp.column.0 < num_cols => CursorState {
                col: vp.column.0,
                row: vp.line,
                visible: cursor_shape != CursorShape::Hidden,
                shape: cursor_shape,
            },
            _ => CursorState {
                col: 0,
                row: 0,
                visible: false,
                shape: CursorShape::Hidden,
            },
        };

        let title = self
            .event_proxy
            .title
            .lock()
            .ok()
            .and_then(|guard| guard.clone());

        TerminalSnapshot {
            size: self.size,
            rows,
            wrapped,
            cursor,
            display_offset,
            history_size: self.term.history_size(),
            is_alt_screen: content.mode.contains(TermMode::ALT_SCREEN),
            reports_wheel: content.mode.intersects(TermMode::MOUSE_MODE),
            title,
        }
    }

    /// Extracts trimmed lines of visible viewport text joined by `\n`.
    pub fn visible_text(&self) -> String {
        let snap = self.snapshot();
        snap.rows
            .iter()
            .map(|row| {
                let mut line = String::new();
                for cell in row {
                    if !cell.wide_char_spacer {
                        line.push(cell.ch);
                    }
                }
                line.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Extracts up to `max_lines` (capped at 500) trailing lines across scrollback
    /// history and the active screen, trimmed and joined by `\n`.
    pub fn scrollback_text(&self, max_lines: usize) -> String {
        let cap = max_lines.min(500);
        if cap == 0 {
            return String::new();
        }
        let grid = self.term.grid();
        let history_len = i32::try_from(self.term.history_size()).unwrap_or(i32::MAX);
        let screen_rows = i32::from(self.size.rows);
        let num_cols = usize::from(self.size.cols);

        let mut lines = Vec::new();
        for line_idx in -history_len..screen_rows {
            let row = &grid[Line(line_idx)];
            let mut line = String::with_capacity(num_cols);
            for col_idx in 0..num_cols {
                let cell = &row[Column(col_idx)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                line.push(cell.c);
            }
            lines.push(line.trim_end().to_string());
        }

        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }

        let start = lines.len().saturating_sub(cap);
        lines[start..].join("\n")
    }

    fn clamped_viewport_point(&self, col: usize, row: usize) -> alacritty_terminal::index::Point {
        let max_col = usize::from(self.size.cols).saturating_sub(1);
        let max_row = usize::from(self.size.rows).saturating_sub(1);
        let vp_point = Point::new(row.min(max_row), Column(col.min(max_col)));
        viewport_to_point(self.term.grid().display_offset(), vp_point)
    }
}

fn map_cursor_shape(shape: AnsiCursorShape) -> CursorShape {
    match shape {
        AnsiCursorShape::Block => CursorShape::Block,
        AnsiCursorShape::Underline => CursorShape::Underline,
        AnsiCursorShape::Beam => CursorShape::Beam,
        AnsiCursorShape::HollowBlock => CursorShape::HollowBlock,
        AnsiCursorShape::Hidden => CursorShape::Hidden,
    }
}

fn resolve_color(color: AnsiColor, colors: &Colors, is_fg: bool) -> CellColor {
    match color {
        AnsiColor::Spec(rgb) => CellColor::Rgb(rgb.r, rgb.g, rgb.b),
        AnsiColor::Indexed(idx) => {
            if let Some(rgb) = colors[usize::from(idx)] {
                CellColor::Rgb(rgb.r, rgb.g, rgb.b)
            } else {
                CellColor::Indexed(idx)
            }
        }
        AnsiColor::Named(named) => {
            if let Some(rgb) = colors[named] {
                return CellColor::Rgb(rgb.r, rgb.g, rgb.b);
            }
            match named {
                NamedColor::Foreground
                | NamedColor::BrightForeground
                | NamedColor::DimForeground => CellColor::DefaultFg,
                NamedColor::Background => CellColor::DefaultBg,
                NamedColor::Cursor => {
                    if is_fg {
                        CellColor::DefaultFg
                    } else {
                        CellColor::DefaultBg
                    }
                }
                other => {
                    let idx = other as usize;
                    if let Ok(byte) = u8::try_from(idx) {
                        CellColor::Indexed(byte)
                    } else if is_fg {
                        CellColor::DefaultFg
                    } else {
                        CellColor::DefaultBg
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_size(cols: u16, rows: u16) -> TermSize {
        TermSize::new(cols, rows).expect("valid test dimensions")
    }

    #[test]
    fn renders_basic_ascii_and_cursor_position() {
        let mut engine = TerminalEngine::new(test_size(20, 5), 100);
        engine.feed(b"hello\r\nworld");

        let snap = engine.snapshot();
        let row0: String = snap.rows[0].iter().take(5).map(|c| c.ch).collect();
        let row1: String = snap.rows[1].iter().take(5).map(|c| c.ch).collect();
        assert_eq!(row0, "hello");
        assert_eq!(row1, "world");
        assert_eq!(snap.cursor.row, 1);
        assert_eq!(snap.cursor.col, 5);
        assert!(snap.cursor.visible);
    }

    #[test]
    fn captures_truecolor_attributes() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        engine.feed(b"\x1b[38;2;255;128;64m\x1b[48;2;10;20;30m\x1b[1mX");

        let snap = engine.snapshot();
        let cell = snap.rows[0][0];
        assert_eq!(cell.ch, 'X');
        assert_eq!(cell.fg, CellColor::Rgb(255, 128, 64));
        assert_eq!(cell.bg, CellColor::Rgb(10, 20, 30));
        assert!(cell.bold);
    }

    #[test]
    fn handles_unicode_and_wide_characters() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        engine.feed("A中B".as_bytes());

        let snap = engine.snapshot();
        assert_eq!(snap.rows[0][0].ch, 'A');
        assert_eq!(snap.rows[0][1].ch, '中');
        assert!(snap.rows[0][2].wide_char_spacer);
        assert_eq!(snap.rows[0][3].ch, 'B');
        assert!(engine.visible_text().starts_with("A中B"));
    }

    #[test]
    fn retains_scrollback_and_scrolls_viewport() {
        let mut engine = TerminalEngine::new(test_size(20, 3), 50);
        for i in 1..=10 {
            engine.feed(format!("line-{i}\r\n").as_bytes());
        }

        let bottom = engine.snapshot();
        assert_eq!(bottom.display_offset, 0);
        assert!(bottom.history_size >= 7);
        assert!(engine.visible_text().contains("line-10"));

        engine.scroll_display(5);
        let scrolled = engine.snapshot();
        assert_eq!(scrolled.display_offset, 5);
        assert!(engine.visible_text().contains("line-4"));
    }

    #[test]
    fn supports_text_selection_and_extraction() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        engine.feed(b"alpha beta gamma");

        engine.start_selection(6, 0);
        engine.update_selection(9, 0);

        assert_eq!(engine.selected_text().as_deref(), Some("beta"));

        let snap = engine.snapshot();
        assert!(!snap.rows[0][5].selected);
        assert!(snap.rows[0][6].selected);
        assert!(snap.rows[0][9].selected);
        assert!(!snap.rows[0][10].selected);

        engine.clear_selection();
        assert_eq!(engine.selected_text(), None);
    }

    #[test]
    fn the_wheel_belongs_to_the_scrollback_at_a_prompt() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        assert_eq!(engine.wheel_input(3, 0, 0), None);
        assert!(!engine.snapshot().reports_wheel);

        // The program left the full screen and gave the mouse back.
        engine.feed(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?1000l\x1b[?1006l\x1b[?1049l");
        assert_eq!(engine.wheel_input(3, 0, 0), None);
        assert!(!engine.snapshot().reports_wheel);
    }

    #[test]
    fn the_wheel_sends_arrow_keys_to_a_full_screen_program() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        engine.feed(b"\x1b[?1049h");
        assert!(!engine.snapshot().reports_wheel);
        assert_eq!(engine.wheel_input(2, 0, 0).unwrap(), b"\x1b[A\x1b[A");
        assert_eq!(engine.wheel_input(-1, 0, 0).unwrap(), b"\x1b[B");

        // Application cursor keys, as less and vim ask for.
        engine.feed(b"\x1b[?1h");
        assert_eq!(engine.wheel_input(-2, 0, 0).unwrap(), b"\x1bOB\x1bOB");

        // The program refused this.
        engine.feed(b"\x1b[?1007l");
        assert_eq!(engine.wheel_input(1, 0, 0), None);
    }

    #[test]
    fn the_wheel_is_reported_to_a_program_that_asked_for_the_mouse() {
        for mode in ["1000", "1002", "1003"] {
            let mut engine = TerminalEngine::new(test_size(300, 4), 100);
            engine.feed(format!("\x1b[?1049h\x1b[?{mode}h\x1b[?1006h").as_bytes());
            assert!(engine.snapshot().reports_wheel);
            assert_eq!(
                engine.wheel_input(2, 9, 2).unwrap(),
                b"\x1b[<64;10;3M\x1b[<64;10;3M"
            );
            assert_eq!(engine.wheel_input(-1, 250, 0).unwrap(), b"\x1b[<65;251;1M");
        }
    }

    #[test]
    fn older_mouse_reports_leave_out_what_they_cannot_express() {
        let mut engine = TerminalEngine::new(test_size(300, 4), 100);
        engine.feed(b"\x1b[?1000h");
        assert_eq!(engine.wheel_input(1, 9, 2).unwrap(), b"\x1b[M`*#");
        assert_eq!(engine.wheel_input(-1, 222, 0).unwrap(), b"\x1b[Ma\xff!");
        assert_eq!(engine.wheel_input(1, 223, 0).unwrap(), b"");

        engine.feed(b"\x1b[?1005h");
        assert_eq!(
            engine.wheel_input(1, 223, 0).unwrap(),
            "\x1b[M`\u{100}!".as_bytes()
        );
    }

    #[test]
    fn toggles_alternate_screen_buffer() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        engine.feed(b"primary");
        assert!(!engine.snapshot().is_alt_screen);

        engine.feed(b"\x1b[?1049h");
        assert!(engine.snapshot().is_alt_screen);

        engine.feed(b"\x1b[?1049l");
        assert!(!engine.snapshot().is_alt_screen);
        assert!(engine.visible_text().contains("primary"));
    }

    #[test]
    fn updates_dimensions_on_resize_and_captures_title() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        engine.feed(b"\x1b]0;gema-title\x07");

        engine.resize(test_size(40, 10));
        let snap = engine.snapshot();
        assert_eq!(snap.size, test_size(40, 10));
        assert_eq!(snap.rows.len(), 10);
        assert_eq!(snap.rows[0].len(), 40);
        assert_eq!(snap.title.as_deref(), Some("gema-title"));
    }

    #[test]
    fn searches_literal_case_whole_word_and_regex_matches() {
        let mut engine = TerminalEngine::new(test_size(40, 5), 100);
        engine.feed(b"Error foo foobar FOO error-42");

        let default_matches = engine
            .search("foo", SearchOptions::default())
            .expect("search literal");
        assert_eq!(default_matches.len(), 3);
        assert_eq!(default_matches[0].start_col, 6);
        assert_eq!(default_matches[0].end_col, 9);

        let whole = engine
            .search(
                "foo",
                SearchOptions {
                    case_sensitive: true,
                    whole_word: true,
                    regex: false,
                },
            )
            .expect("whole word");
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].start_col, 6);

        let regex = engine
            .search(
                r"error-\d+",
                SearchOptions {
                    case_sensitive: false,
                    whole_word: false,
                    regex: true,
                },
            )
            .expect("regex");
        assert_eq!(regex.len(), 1);
        assert_eq!(regex[0].start_col, 21);
        assert_eq!(regex[0].end_col, 29);
    }

    #[test]
    fn searches_scrollback_history_and_scrolls_to_match() {
        let mut engine = TerminalEngine::new(test_size(30, 4), 100);
        for i in 1..=15 {
            engine.feed(format!("line-{i:02}-payload\r\n").as_bytes());
        }

        let matches = engine
            .search("line-02-payload", SearchOptions::default())
            .expect("history search");
        assert_eq!(matches.len(), 1);
        assert!(matches[0].line < 0);

        engine.scroll_to_line(matches[0].line);
        assert!(engine.snapshot().display_offset > 0);
        assert!(engine.visible_text().contains("line-02-payload"));

        let bottom = engine
            .search("line-15-payload", SearchOptions::default())
            .expect("active search");
        assert_eq!(bottom.len(), 1);
        engine.scroll_to_line(bottom[0].line);
        assert!(engine.visible_text().contains("line-15-payload"));
    }

    #[test]
    fn rejects_invalid_regex_cleanly() {
        let engine = TerminalEngine::new(test_size(20, 4), 50);
        let err = engine.search(
            "[unclosed",
            SearchOptions {
                case_sensitive: false,
                whole_word: false,
                regex: true,
            },
        );
        assert!(err.is_err());
    }

    #[test]
    fn extracts_scrollback_text_beyond_visible_viewport() {
        let mut engine = TerminalEngine::new(test_size(40, 10), 200);
        for i in 1..=80 {
            engine.feed(format!("entry-{i:03}\r\n").as_bytes());
        }

        let visible = engine.visible_text();
        assert!(!visible.contains("entry-040"));

        let sb = engine.scrollback_text(50);
        let extracted: Vec<&str> = sb.lines().collect();
        assert_eq!(extracted.len(), 50);
        assert_eq!(extracted.first().copied(), Some("entry-031"));
        assert_eq!(extracted.last().copied(), Some("entry-080"));
        assert_eq!(engine.scrollback_text(0), "");
    }

    #[test]
    fn a_selection_includes_both_ends_in_every_direction() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        engine.feed(b"hello world\r\nsecond");
        let mut select = |from: (usize, usize), to: (usize, usize)| {
            engine.start_selection(from.0, from.1);
            engine.update_selection(to.0, to.1);
            engine.selected_text().unwrap_or_default()
        };
        assert_eq!(select((0, 0), (4, 0)), "hello");
        assert_eq!(select((4, 0), (0, 0)), "hello");
        assert_eq!(select((2, 1), (6, 0)), "world\nsec");
        assert_eq!(select((3, 0), (3, 0)), "l");

        // The mouse goes past the start and comes back.
        engine.start_selection(4, 0);
        engine.update_selection(0, 0);
        engine.update_selection(6, 0);
        assert_eq!(engine.selected_text().as_deref(), Some("o w"));

        engine.start_selection(4, 0);
        assert_eq!(engine.selected_text().unwrap_or_default(), "");
    }

    #[test]
    fn a_selection_grows_while_the_view_scrolls() {
        let mut engine = TerminalEngine::new(test_size(20, 4), 100);
        for i in 1..=15 {
            engine.feed(format!("line-{i:02}\r\n").as_bytes());
        }
        engine.start_selection(6, 2);
        for _ in 0..12 {
            engine.scroll_display(1);
            engine.update_selection(0, 0);
        }
        let text = engine.selected_text().unwrap();
        assert!(text.starts_with("line-01\nline-02\n"), "{text}");
        assert!(text.ends_with("line-15"), "{text}");

        engine.scroll_to_offset(5);
        assert_eq!(engine.snapshot().display_offset, 5);
        engine.scroll_to_offset(1000);
        assert_eq!(engine.snapshot().display_offset, 12);
        engine.scroll_to_offset(0);
        assert_eq!(engine.snapshot().display_offset, 0);
    }
}
