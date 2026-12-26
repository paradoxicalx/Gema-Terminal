//! GPU-accelerated terminal grid canvas built on `iced::widget::canvas`.

use gema_core::domain::{BackspaceMode, CursorStylePref};
use gema_core::TermSize;
use gema_term::{CursorShape, RenderedCell, SearchMatch, TerminalSnapshot};
use iced::alignment;
use iced::keyboard;
use iced::mouse;
use iced::widget::canvas::{self, Action, Cache, Event, Frame, Geometry, Path, Program, Text};
use iced::widget::pane_grid;
use iced::window;
use iced::{Color, Pixels, Point, Rectangle, Renderer, Size, Theme};

use crate::input::{translate_key_event_full, KeyAction};
use crate::terminal_font::TerminalFont;
use crate::theme::{resolve_cell_color_with_theme, TerminalThemeDef};

pub const TERMINAL_PADDING_X: f32 = 6.0;
pub const TERMINAL_PADDING_Y: f32 = 4.0;
const PADDING_X: f32 = TERMINAL_PADDING_X;
const PADDING_Y: f32 = TERMINAL_PADDING_Y;

/// Computes rendered cell `(width, height)` in logical pixels from font, size and line height.
pub fn terminal_cell_metrics(font: &TerminalFont, font_size: f32, line_height: f32) -> (f32, f32) {
    let cell_width = font.cell_width(font_size);
    let lh = line_height.clamp(1.0, 2.0);
    let cell_height = (font_size * lh * 1.13).round().max(12.0);
    (cell_width, cell_height)
}

/// Events published by a [`TerminalCanvas`] back to the application state.
#[derive(Debug, Clone)]
pub enum TerminalMessage {
    Input(pane_grid::Pane, Vec<u8>),
    Copy(pane_grid::Pane),
    Paste(pane_grid::Pane),
    Find(pane_grid::Pane),
    AutocompleteShiftTab(pane_grid::Pane),
    AutocompleteMove(pane_grid::Pane, i32),
    AutocompleteAccept(pane_grid::Pane),
    AutocompleteDismiss(pane_grid::Pane),
    StartSelection(pane_grid::Pane, usize, usize),
    UpdateSelection(pane_grid::Pane, usize, usize),
    FinishSelection(pane_grid::Pane),
    Scroll(pane_grid::Pane, i32),
    Resize(pane_grid::Pane, TermSize),
    ContextMenu(pane_grid::Pane),
}

/// Autocomplete action published when a key event is consumed by the popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutocompleteKeyAction {
    ShiftTab,
    Move(i32),
    Accept,
    Dismiss,
}

/// Resolution result for a keyboard press while terminal autocomplete is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutocompleteKeyOutcome {
    PublishAndCapture(AutocompleteKeyAction),
    CaptureOnly,
    PassToTerminal,
}

/// Resolves keyboard handling for the terminal autocomplete popup to match Lintas Terminal:
/// - `Shift+Tab` enters navigation mode (and cycles forward on subsequent presses).
/// - Plain `Tab` passes through to the terminal for default shell completion.
/// - `ArrowUp`/`ArrowDown` and `Enter` are consumed only while navigating.
/// - `Escape` dismisses the popup in both passive and navigating modes.
pub fn resolve_autocomplete_key_with_modified(
    autocomplete_open: bool,
    autocomplete_navigating: bool,
    key: &keyboard::Key,
    modified_key: &keyboard::Key,
    physical_key: keyboard::key::Physical,
    modifiers: keyboard::Modifiers,
    repeat: bool,
) -> AutocompleteKeyOutcome {
    if !autocomplete_open || modifiers.control() || modifiers.alt() || modifiers.logo() {
        return AutocompleteKeyOutcome::PassToTerminal;
    }

    let is_tab = matches!(
        key.as_ref(),
        keyboard::Key::Named(keyboard::key::Named::Tab)
    ) || matches!(
        physical_key,
        keyboard::key::Physical::Code(keyboard::key::Code::Tab)
    );
    if is_tab {
        if modifiers.shift() {
            return if repeat {
                AutocompleteKeyOutcome::CaptureOnly
            } else {
                AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::ShiftTab)
            };
        }
        return AutocompleteKeyOutcome::PassToTerminal;
    }

    if modifiers.shift() {
        return AutocompleteKeyOutcome::PassToTerminal;
    }

    let nav_key = if matches!(modified_key, keyboard::Key::Unidentified) {
        key
    } else {
        modified_key
    };
    match nav_key.as_ref() {
        keyboard::Key::Named(keyboard::key::Named::Escape) => {
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Dismiss)
        }
        keyboard::Key::Named(keyboard::key::Named::ArrowDown) if autocomplete_navigating => {
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Move(1))
        }
        keyboard::Key::Named(keyboard::key::Named::ArrowUp) if autocomplete_navigating => {
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Move(-1))
        }
        keyboard::Key::Named(keyboard::key::Named::Enter) if autocomplete_navigating => {
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Accept)
        }
        _ => AutocompleteKeyOutcome::PassToTerminal,
    }
}

#[cfg(test)]
pub fn resolve_autocomplete_key(
    autocomplete_open: bool,
    autocomplete_navigating: bool,
    key: &keyboard::Key,
    physical_key: keyboard::key::Physical,
    modifiers: keyboard::Modifiers,
    repeat: bool,
) -> AutocompleteKeyOutcome {
    resolve_autocomplete_key_with_modified(
        autocomplete_open,
        autocomplete_navigating,
        key,
        key,
        physical_key,
        modifiers,
        repeat,
    )
}

/// Internal per-canvas interaction state tracked by Iced across frames.
#[derive(Debug, Default)]
pub struct TerminalCanvasState {
    dragging: bool,
    last_grid_size: Option<TermSize>,
}

/// Canvas program rendering a [`TerminalSnapshot`] and capturing mouse/keyboard interactions.
pub struct TerminalCanvas<'a> {
    pub pane: pane_grid::Pane,
    pub is_focused: bool,
    pub autocomplete_open: bool,
    pub autocomplete_navigating: bool,
    pub font: &'a TerminalFont,
    pub font_size: f32,
    pub line_height: f32,
    pub cursor_style: CursorStylePref,
    pub cursor_blink_visible: bool,
    pub backspace: BackspaceMode,
    pub terminal_theme: &'static TerminalThemeDef,
    pub search_matches: &'a [SearchMatch],
    pub active_search_match: Option<usize>,
    pub snapshot: &'a TerminalSnapshot,
    pub cache: &'a Cache,
}

impl TerminalCanvas<'_> {
    fn cell_metrics(&self) -> (f32, f32) {
        terminal_cell_metrics(self.font, self.font_size, self.line_height)
    }

    fn grid_size_for_bounds(&self, bounds: Rectangle) -> TermSize {
        let (cell_width, cell_height) = self.cell_metrics();
        let usable_w = (bounds.width - PADDING_X * 2.0).max(cell_width);
        let usable_h = (bounds.height - PADDING_Y * 2.0).max(cell_height);
        let cols = ((usable_w / cell_width).floor() as u16).max(2);
        let rows = ((usable_h / cell_height).floor() as u16).max(1);
        TermSize::new(cols, rows).unwrap_or_default()
    }

    fn cell_at_position(&self, local_pos: Point) -> (usize, usize) {
        let (cell_width, cell_height) = self.cell_metrics();
        let col = ((local_pos.x - PADDING_X).max(0.0) / cell_width).floor() as usize;
        let row = ((local_pos.y - PADDING_Y).max(0.0) / cell_height).floor() as usize;
        let max_col = usize::from(self.snapshot.size.cols).saturating_sub(1);
        let max_row = usize::from(self.snapshot.size.rows).saturating_sub(1);
        (col.min(max_col), row.min(max_row))
    }
}

impl Program<TerminalMessage> for TerminalCanvas<'_> {
    type State = TerminalCanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<TerminalMessage>> {
        if bounds.width > 0.0 && bounds.height > 0.0 {
            let computed = self.grid_size_for_bounds(bounds);
            if state.last_grid_size != Some(computed) {
                state.last_grid_size = Some(computed);
                return Some(Action::publish(TerminalMessage::Resize(
                    self.pane, computed,
                )));
            }
        }

        let (_, cell_height) = self.cell_metrics();
        match event {
            Event::Window(window::Event::Resized(_)) => None,
            Event::Mouse(mouse_event) => match mouse_event {
                mouse::Event::ButtonPressed(mouse::Button::Left) => {
                    let local_pos = cursor.position_in(bounds)?;
                    state.dragging = true;
                    let (col, row) = self.cell_at_position(local_pos);
                    Some(
                        Action::publish(TerminalMessage::StartSelection(self.pane, col, row))
                            .and_capture(),
                    )
                }
                mouse::Event::ButtonPressed(mouse::Button::Middle) => {
                    cursor.position_in(bounds)?;
                    Some(Action::publish(TerminalMessage::Paste(self.pane)).and_capture())
                }
                mouse::Event::ButtonPressed(mouse::Button::Right) => {
                    cursor.position_in(bounds)?;
                    Some(Action::publish(TerminalMessage::ContextMenu(self.pane)).and_capture())
                }
                mouse::Event::CursorMoved { .. } if state.dragging => {
                    let local_pos = cursor.position_from(bounds.position())?;
                    let (col, row) = self.cell_at_position(local_pos);
                    Some(Action::publish(TerminalMessage::UpdateSelection(
                        self.pane, col, row,
                    )))
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) if state.dragging => {
                    state.dragging = false;
                    Some(Action::publish(TerminalMessage::FinishSelection(self.pane)))
                }
                mouse::Event::WheelScrolled { delta } => {
                    cursor.position_in(bounds)?;
                    let lines = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => (*y * 3.0).round() as i32,
                        mouse::ScrollDelta::Pixels { y, .. } => (*y / cell_height).round() as i32,
                    };
                    if lines == 0 {
                        return None;
                    }
                    Some(Action::publish(TerminalMessage::Scroll(self.pane, lines)).and_capture())
                }
                _ => None,
            },
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                location,
                text,
                repeat,
            }) if self.is_focused => {
                match resolve_autocomplete_key_with_modified(
                    self.autocomplete_open,
                    self.autocomplete_navigating,
                    key,
                    modified_key,
                    *physical_key,
                    *modifiers,
                    *repeat,
                ) {
                    AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::ShiftTab) => {
                        return Some(
                            Action::publish(TerminalMessage::AutocompleteShiftTab(self.pane))
                                .and_capture(),
                        );
                    }
                    AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Move(
                        delta,
                    )) => {
                        return Some(
                            Action::publish(TerminalMessage::AutocompleteMove(self.pane, delta))
                                .and_capture(),
                        );
                    }
                    AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Accept) => {
                        return Some(
                            Action::publish(TerminalMessage::AutocompleteAccept(self.pane))
                                .and_capture(),
                        );
                    }
                    AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Dismiss) => {
                        return Some(
                            Action::publish(TerminalMessage::AutocompleteDismiss(self.pane))
                                .and_capture(),
                        );
                    }
                    AutocompleteKeyOutcome::CaptureOnly => {
                        return Some(Action::capture());
                    }
                    AutocompleteKeyOutcome::PassToTerminal => {}
                }

                match translate_key_event_full(
                    key,
                    modified_key,
                    *location,
                    *modifiers,
                    text.as_deref(),
                    cfg!(target_os = "macos"),
                    self.backspace,
                ) {
                    KeyAction::Copy => {
                        Some(Action::publish(TerminalMessage::Copy(self.pane)).and_capture())
                    }
                    KeyAction::Paste => {
                        Some(Action::publish(TerminalMessage::Paste(self.pane)).and_capture())
                    }
                    KeyAction::Find => {
                        Some(Action::publish(TerminalMessage::Find(self.pane)).and_capture())
                    }
                    KeyAction::Bytes(bytes) => Some(
                        Action::publish(TerminalMessage::Input(self.pane, bytes)).and_capture(),
                    ),
                    KeyAction::Ignore => None,
                }
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let (cell_width, cell_height) = self.cell_metrics();
        let font_size = self.font_size;
        let cursor_style = self.cursor_style;
        let term_theme = self.terminal_theme;

        let geometry = self.cache.draw(renderer, bounds.size(), |frame| {
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), term_theme.background);

            for (row_idx, row) in self.snapshot.rows.iter().enumerate() {
                let y = PADDING_Y + (row_idx as f32) * cell_height;
                draw_row_backgrounds(frame, row, y, cell_width, cell_height, term_theme);
                draw_row_text(
                    frame,
                    row,
                    y,
                    cell_width,
                    (self.font, font_size),
                    term_theme,
                );
            }

            if !self.search_matches.is_empty() {
                draw_search_highlights(
                    frame,
                    self.snapshot,
                    self.search_matches,
                    self.active_search_match,
                    cell_width,
                    cell_height,
                );
            }

            if self.snapshot.cursor.visible {
                draw_cursor(
                    frame,
                    self.snapshot,
                    cursor_style,
                    (self.is_focused, self.cursor_blink_visible),
                    (self.font, font_size),
                    Size::new(cell_width, cell_height),
                    term_theme,
                );
            }

            if self.snapshot.history_size > 0 && !self.snapshot.is_alt_screen {
                draw_scrollbar(frame, bounds.size(), self.snapshot, term_theme.foreground);
            }
        });

        vec![geometry]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }
}

fn draw_row_backgrounds(
    frame: &mut Frame,
    row: &[RenderedCell],
    y: f32,
    cell_width: f32,
    cell_height: f32,
    theme: &TerminalThemeDef,
) {
    for (col_idx, cell) in row.iter().enumerate() {
        let x = PADDING_X + (col_idx as f32) * cell_width;
        let bg = if cell.selected {
            Some(theme.selection_bg)
        } else if cell.inverse {
            Some(resolve_cell_color_with_theme(cell.fg, theme))
        } else if cell.bg != gema_term::CellColor::DefaultBg {
            Some(resolve_cell_color_with_theme(cell.bg, theme))
        } else {
            None
        };

        if let Some(color) = bg {
            frame.fill_rectangle(Point::new(x, y), Size::new(cell_width, cell_height), color);
        }
    }
}

fn draw_search_highlights(
    frame: &mut Frame,
    snapshot: &TerminalSnapshot,
    matches: &[SearchMatch],
    active_idx: Option<usize>,
    cell_width: f32,
    cell_height: f32,
) {
    let total_rows = snapshot.rows.len() as i32;
    for (idx, m) in matches.iter().enumerate() {
        let vp_row = m.line + snapshot.display_offset as i32;
        if vp_row < 0 || vp_row >= total_rows || m.end_col <= m.start_col {
            continue;
        }
        let is_active = active_idx == Some(idx);
        let color = if is_active {
            Color::from_rgba(1.0, 0.54, 0.0, 0.58)
        } else {
            Color::from_rgba(1.0, 0.78, 0.15, 0.30)
        };
        let x = PADDING_X + (m.start_col as f32) * cell_width;
        let y = PADDING_Y + (vp_row as f32) * cell_height;
        let w = ((m.end_col - m.start_col) as f32) * cell_width;
        frame.fill_rectangle(Point::new(x, y), Size::new(w, cell_height), color);
    }
}

fn draw_row_text(
    frame: &mut Frame,
    row: &[RenderedCell],
    y: f32,
    cell_width: f32,
    (font, font_size): (&TerminalFont, f32),
    theme: &TerminalThemeDef,
) {
    let mut col = 0;
    while col < row.len() {
        let cell = row[col];
        if cell.wide_char_spacer || cell.ch == ' ' || cell.ch == '\0' {
            col += 1;
            continue;
        }

        let fg = effective_fg(&cell, theme);
        let bold = cell.bold;
        let italic = cell.italic;
        let start_col = col;
        let mut run = String::new();

        if cell.ch.is_ascii() {
            while col < row.len() {
                let cur = row[col];
                if cur.wide_char_spacer || !cur.ch.is_ascii() || cur.ch == '\0' {
                    break;
                }
                if cur.ch != ' '
                    && (effective_fg(&cur, theme) != fg || cur.bold != bold || cur.italic != italic)
                {
                    break;
                }
                run.push(cur.ch);
                col += 1;
            }
        } else {
            run.push(cell.ch);
            col += 1;
        }

        let trimmed = run.trim_end();
        if trimmed.is_empty() {
            continue;
        }

        let x = PADDING_X + (start_col as f32) * cell_width;
        frame.fill_text(Text {
            content: trimmed.to_string(),
            position: Point::new(x, y),
            color: fg,
            size: Pixels(font_size),
            font: font.font_for(cell.ch, bold, italic),
            align_x: alignment::Horizontal::Left.into(),
            align_y: alignment::Vertical::Top,
            ..Text::default()
        });
    }
}

fn effective_fg(cell: &RenderedCell, theme: &TerminalThemeDef) -> Color {
    let mut color = if cell.inverse {
        resolve_cell_color_with_theme(cell.bg, theme)
    } else {
        resolve_cell_color_with_theme(cell.fg, theme)
    };
    if cell.dim {
        color.a *= 0.65;
    }
    color
}

fn draw_cursor(
    frame: &mut Frame,
    snapshot: &TerminalSnapshot,
    cursor_style: CursorStylePref,
    (is_focused, blink_visible): (bool, bool),
    (font, font_size): (&TerminalFont, f32),
    cell: Size,
    term_theme: &TerminalThemeDef,
) {
    let cell_width = cell.width;
    let cell_height = cell.height;
    let cursor_color = term_theme.cursor;
    let inverted_fg = term_theme.background;
    if snapshot.cursor.shape == CursorShape::Hidden {
        return;
    }
    if is_focused && !blink_visible {
        return;
    }

    let effective_shape = if !is_focused || snapshot.cursor.shape == CursorShape::HollowBlock {
        CursorShape::HollowBlock
    } else {
        match cursor_style {
            CursorStylePref::Block => CursorShape::Block,
            CursorStylePref::Bar => CursorShape::Beam,
            CursorStylePref::Underline => CursorShape::Underline,
        }
    };

    let x = PADDING_X + (snapshot.cursor.col as f32) * cell_width;
    let y = PADDING_Y + (snapshot.cursor.row as f32) * cell_height;
    let rect_size = match effective_shape {
        CursorShape::Block | CursorShape::HollowBlock => Size::new(cell_width, cell_height),
        CursorShape::Underline => Size::new(cell_width, 2.0),
        CursorShape::Beam => Size::new(2.0, cell_height),
        CursorShape::Hidden => return,
    };
    let pos = match effective_shape {
        CursorShape::Underline => Point::new(x, y + cell_height - 2.0),
        _ => Point::new(x, y),
    };

    if effective_shape == CursorShape::HollowBlock {
        let mut hollow_col = cursor_color;
        hollow_col.a = 0.7;
        let path = Path::rectangle(pos, rect_size);
        frame.stroke(
            &path,
            canvas::Stroke::default()
                .with_color(hollow_col)
                .with_width(1.5),
        );
    } else if effective_shape == CursorShape::Block {
        frame.fill_rectangle(pos, rect_size, cursor_color);
        if let Some(cell) = snapshot
            .rows
            .get(snapshot.cursor.row)
            .and_then(|r| r.get(snapshot.cursor.col))
        {
            if !cell.ch.is_whitespace() {
                frame.fill_text(Text {
                    content: cell.ch.to_string(),
                    position: Point::new(x, y),
                    color: inverted_fg,
                    size: Pixels(font_size),
                    font: font.font_for(cell.ch, false, false),
                    align_x: alignment::Horizontal::Left.into(),
                    align_y: alignment::Vertical::Top,
                    ..Text::default()
                });
            }
        }
    } else {
        frame.fill_rectangle(pos, rect_size, cursor_color);
    }
}

fn draw_scrollbar(
    frame: &mut Frame,
    bounds_size: Size,
    snapshot: &TerminalSnapshot,
    fg_color: Color,
) {
    let visible_rows = f32::from(snapshot.size.rows).max(1.0);
    let total_rows = visible_rows + (snapshot.history_size as f32);
    let track_h = (bounds_size.height - 8.0).max(20.0);
    let thumb_h = ((visible_rows / total_rows) * track_h).clamp(24.0, track_h);
    let scroll_frac = 1.0
        - (snapshot.display_offset as f32 / (snapshot.history_size as f32).max(1.0))
            .clamp(0.0, 1.0);
    let y = 4.0 + scroll_frac * (track_h - thumb_h);
    let thumb_w = 4.0;
    let x = (bounds_size.width - thumb_w - 3.0).max(0.0);
    let mut color = fg_color;
    color.a = 0.26;
    let path = Path::rounded_rectangle(Point::new(x, y), Size::new(thumb_w, thumb_h), 2.0.into());
    frame.fill(&path, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{
        key::{Code, Named, Physical},
        Key, Modifiers,
    };

    fn with_canvas(font: &TerminalFont, check: impl FnOnce(TerminalCanvas<'_>)) {
        let snapshot = TerminalSnapshot {
            size: TermSize::new(80, 24).unwrap(),
            rows: Vec::new(),
            cursor: gema_term::CursorState {
                col: 0,
                row: 0,
                visible: true,
                shape: CursorShape::Block,
            },
            display_offset: 0,
            history_size: 0,
            is_alt_screen: false,
            title: None,
        };
        check(TerminalCanvas {
            pane: pane_grid::State::new(()).1,
            is_focused: true,
            autocomplete_open: false,
            autocomplete_navigating: false,
            font,
            font_size: 14.0,
            line_height: 1.2,
            cursor_style: CursorStylePref::Block,
            cursor_blink_visible: true,
            backspace: BackspaceMode::default(),
            terminal_theme: &crate::theme::TERMINAL_THEMES[0],
            search_matches: &[],
            active_search_match: None,
            snapshot: &snapshot,
            cache: &Cache::new(),
        });
    }

    #[test]
    fn columns_and_mouse_positions_follow_the_width_of_the_font() {
        // 700 pixels between the paddings: 100 cells of 7 px or 83 of 8.4 px.
        let bounds = Rectangle::with_size(Size::new(700.5 + PADDING_X * 2.0, 400.0));
        let mouse = Point::new(PADDING_X + 73.0, PADDING_Y + 1.0);
        with_canvas(&crate::terminal_font::tests::narrow_font(), |canvas| {
            assert_eq!(canvas.grid_size_for_bounds(bounds).cols, 100);
            assert_eq!(canvas.cell_at_position(mouse), (10, 0));
        });
        with_canvas(&TerminalFont::bundled(), |canvas| {
            assert_eq!(canvas.grid_size_for_bounds(bounds).cols, 83);
            assert_eq!(canvas.cell_at_position(mouse), (8, 0));
        });
    }

    #[test]
    fn autocomplete_key_resolution_passes_through_when_closed() {
        assert_eq!(
            resolve_autocomplete_key(
                false,
                false,
                &Key::Named(Named::Tab),
                Physical::Code(Code::Tab),
                Modifiers::SHIFT,
                false,
            ),
            AutocompleteKeyOutcome::PassToTerminal
        );
        assert_eq!(
            resolve_autocomplete_key(
                false,
                true,
                &Key::Named(Named::ArrowDown),
                Physical::Code(Code::ArrowDown),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PassToTerminal
        );
    }

    #[test]
    fn autocomplete_passive_mode_passes_tab_arrows_and_enter_to_terminal() {
        for (key, code) in [
            (Key::Named(Named::Tab), Code::Tab),
            (Key::Named(Named::ArrowDown), Code::ArrowDown),
            (Key::Named(Named::ArrowUp), Code::ArrowUp),
            (Key::Named(Named::Enter), Code::Enter),
        ] {
            assert_eq!(
                resolve_autocomplete_key(
                    true,
                    false,
                    &key,
                    Physical::Code(code),
                    Modifiers::NONE,
                    false,
                ),
                AutocompleteKeyOutcome::PassToTerminal,
                "expected {code:?} to pass through in passive mode"
            );
        }

        assert_eq!(
            resolve_autocomplete_key(
                true,
                false,
                &Key::Named(Named::Escape),
                Physical::Code(Code::Escape),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Dismiss)
        );
    }

    #[test]
    fn autocomplete_shift_tab_enters_and_cycles_navigation_and_captures_repeat() {
        assert_eq!(
            resolve_autocomplete_key(
                true,
                false,
                &Key::Named(Named::Tab),
                Physical::Code(Code::Tab),
                Modifiers::SHIFT,
                false,
            ),
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::ShiftTab)
        );
        // Physical Code::Tab fallback handles X11 ISO_Left_Tab where Named::Tab may not match.
        assert_eq!(
            resolve_autocomplete_key(
                true,
                false,
                &Key::Unidentified,
                Physical::Code(Code::Tab),
                Modifiers::SHIFT,
                false,
            ),
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::ShiftTab)
        );
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Named(Named::Tab),
                Physical::Code(Code::Tab),
                Modifiers::SHIFT,
                true,
            ),
            AutocompleteKeyOutcome::CaptureOnly
        );
    }

    #[test]
    fn autocomplete_navigating_mode_consumes_arrows_enter_and_escape_but_passes_plain_tab() {
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Named(Named::ArrowDown),
                Physical::Code(Code::ArrowDown),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Move(1))
        );
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Named(Named::ArrowUp),
                Physical::Code(Code::ArrowUp),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Move(-1))
        );
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Named(Named::Enter),
                Physical::Code(Code::Enter),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Accept)
        );
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Named(Named::Escape),
                Physical::Code(Code::Escape),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PublishAndCapture(AutocompleteKeyAction::Dismiss)
        );
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Named(Named::Tab),
                Physical::Code(Code::Tab),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PassToTerminal
        );
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Character("a".into()),
                Physical::Code(Code::KeyA),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PassToTerminal
        );
    }

    #[test]
    fn autocomplete_ignores_modified_shortcuts_and_shift_arrows() {
        for mods in [Modifiers::CTRL, Modifiers::ALT, Modifiers::LOGO] {
            assert_eq!(
                resolve_autocomplete_key(
                    true,
                    true,
                    &Key::Named(Named::Tab),
                    Physical::Code(Code::Tab),
                    mods | Modifiers::SHIFT,
                    false,
                ),
                AutocompleteKeyOutcome::PassToTerminal
            );
        }
        assert_eq!(
            resolve_autocomplete_key(
                true,
                true,
                &Key::Named(Named::ArrowDown),
                Physical::Code(Code::ArrowDown),
                Modifiers::SHIFT,
                false,
            ),
            AutocompleteKeyOutcome::PassToTerminal
        );
    }

    #[test]
    fn autocomplete_ignores_numpad_digits_when_numlock_on() {
        assert_eq!(
            resolve_autocomplete_key_with_modified(
                true,
                true,
                &Key::Named(Named::ArrowUp),
                &Key::Character("8".into()),
                Physical::Code(Code::Numpad8),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PassToTerminal
        );
        assert_eq!(
            resolve_autocomplete_key_with_modified(
                true,
                true,
                &Key::Named(Named::ArrowDown),
                &Key::Character("2".into()),
                Physical::Code(Code::Numpad2),
                Modifiers::NONE,
                false,
            ),
            AutocompleteKeyOutcome::PassToTerminal
        );
    }
}
