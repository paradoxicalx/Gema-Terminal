//! GPU-accelerated terminal grid canvas built on `iced::widget::canvas`.

use std::time::{Duration, Instant};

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
use crate::terminal_links::{link_at, Link};
use crate::theme::{resolve_cell_color_with_theme, TerminalThemeDef};

pub const TERMINAL_PADDING_X: f32 = 6.0;
pub const TERMINAL_PADDING_Y: f32 = 4.0;
const PADDING_X: f32 = TERMINAL_PADDING_X;
const PADDING_Y: f32 = TERMINAL_PADDING_Y;

/// How far from the right edge the scrollbar takes clicks.
const SCROLLBAR_ZONE: f32 = 12.0;
const SCROLLBAR_MARGIN: f32 = 4.0;
const DRAG_SCROLL_INTERVAL: Duration = Duration::from_millis(50);
const MAX_DRAG_SCROLL_LINES: i32 = 10;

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
    /// The selection reached an edge: scroll, then extend it to a cell.
    ScrollSelection {
        pane: pane_grid::Pane,
        lines: i32,
        col: usize,
        row: usize,
    },
    /// The wheel turned over a cell.
    Scroll {
        pane: pane_grid::Pane,
        lines: i32,
        col: usize,
        row: usize,
    },
    /// Show the output this many lines above the newest.
    ScrollTo(pane_grid::Pane, usize),
    Resize(pane_grid::Pane, TermSize),
    /// With the address under the mouse.
    ContextMenu(pane_grid::Pane, Option<String>),
    OpenLink(String),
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
    /// Where the mouse was last while text is selected, also outside the terminal.
    drag_position: Option<Point>,
    next_drag_scroll: Option<Instant>,
    /// Where the thumb of the scrollbar is held, from its top.
    scrollbar_grab: Option<f32>,
    scrollbar_hovered: bool,
    /// The part of a line that the wheel has turned, but that was not shown yet.
    wheel_rest: f32,
    /// Ctrl or Cmd is held: a click opens the address under the mouse.
    link_key: bool,
}

/// Whole lines to scroll now. A slow touchpad needs several events for one line.
fn wheel_lines(rest: &mut f32, turned: f32) -> i32 {
    if turned * *rest < 0.0 {
        *rest = 0.0;
    }
    *rest += turned;
    let lines = rest.trunc();
    *rest -= lines;
    lines as i32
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

    fn link_under(&self, cursor: mouse::Cursor, bounds: Rectangle) -> Option<Link> {
        let cell = self.cell_at_position(cursor.position_in(bounds)?);
        link_at(self.snapshot, cell, |cell| {
            is_readable(cell, self.terminal_theme)
        })
    }

    fn is_over_scrollbar(&self, local_pos: Point, size: Size) -> bool {
        local_pos.x >= size.width - SCROLLBAR_ZONE && scrollbar_thumb(size, self.snapshot).is_some()
    }

    /// Scrolls so that the thumb is where the mouse holds it.
    fn drag_scrollbar(&self, y: f32, grab: f32, size: Size) -> Option<Action<TerminalMessage>> {
        let thumb = scrollbar_thumb(size, self.snapshot)?;
        let room = scrollbar_track(size) - thumb.height;
        let from_top = if room > 0.0 {
            ((y - grab - SCROLLBAR_MARGIN) / room).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let offset = ((1.0 - from_top) * self.snapshot.history_size as f32).round() as usize;
        Some(Action::publish(TerminalMessage::ScrollTo(
            self.pane, offset,
        )))
    }

    /// Scrolls while the mouse holds a selection at the top or bottom edge or past
    /// it. The edges count because a mouse cannot leave a maximized window.
    fn drag_scroll(
        &self,
        state: &mut TerminalCanvasState,
        now: Instant,
        size: Size,
    ) -> Option<Action<TerminalMessage>> {
        let position = state.drag_position.filter(|_| state.dragging)?;
        let above = PADDING_Y - position.y;
        let below = position.y - (size.height - PADDING_Y);
        let snapshot = self.snapshot;
        let (distance, direction) =
            if above > 0.0 && snapshot.display_offset < snapshot.history_size {
                (above, 1)
            } else if below > 0.0 && snapshot.display_offset > 0 {
                (below, -1)
            } else {
                return None;
            };
        if let Some(next) = state.next_drag_scroll.filter(|next| *next > now) {
            return Some(Action::request_redraw_at(next));
        }
        state.next_drag_scroll = Some(now + DRAG_SCROLL_INTERVAL);
        let (_, cell_height) = self.cell_metrics();
        let lines = (1 + (distance / cell_height) as i32).min(MAX_DRAG_SCROLL_LINES);
        let (col, row) = self.cell_at_position(position);
        Some(Action::publish(TerminalMessage::ScrollSelection {
            pane: self.pane,
            lines: lines * direction,
            col,
            row,
        }))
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
            // Compare with the session itself: Iced hands `state` on to the next
            // terminal that is shown in the same place.
            let computed = self.grid_size_for_bounds(bounds);
            if self.snapshot.size != computed {
                return Some(Action::publish(TerminalMessage::Resize(
                    self.pane, computed,
                )));
            }
        }

        let (_, cell_height) = self.cell_metrics();
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                self.drag_scroll(state, *now, bounds.size())
            }
            Event::Mouse(mouse_event) => match mouse_event {
                mouse::Event::ButtonPressed(mouse::Button::Left) => {
                    let local_pos = cursor.position_in(bounds)?;
                    if self.is_over_scrollbar(local_pos, bounds.size()) {
                        let thumb = scrollbar_thumb(bounds.size(), self.snapshot)?;
                        let in_thumb = local_pos.y - thumb.y;
                        // A click next to the thumb brings its middle there.
                        let grab = if (0.0..=thumb.height).contains(&in_thumb) {
                            in_thumb
                        } else {
                            thumb.height / 2.0
                        };
                        state.scrollbar_grab = Some(grab);
                        return self
                            .drag_scrollbar(local_pos.y, grab, bounds.size())
                            .map(Action::and_capture);
                    }
                    if state.link_key {
                        if let Some(link) = self.link_under(cursor, bounds) {
                            return Some(
                                Action::publish(TerminalMessage::OpenLink(link.url)).and_capture(),
                            );
                        }
                    }
                    state.dragging = true;
                    state.drag_position = None;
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
                    let url = self.link_under(cursor, bounds).map(|link| link.url);
                    Some(
                        Action::publish(TerminalMessage::ContextMenu(self.pane, url)).and_capture(),
                    )
                }
                mouse::Event::CursorMoved { .. } if state.scrollbar_grab.is_some() => {
                    let local_pos = cursor.position_from(bounds.position())?;
                    self.drag_scrollbar(local_pos.y, state.scrollbar_grab?, bounds.size())
                }
                mouse::Event::ButtonReleased(mouse::Button::Left)
                    if state.scrollbar_grab.is_some() =>
                {
                    state.scrollbar_grab = None;
                    Some(Action::request_redraw())
                }
                mouse::Event::CursorMoved { .. } if state.dragging => {
                    let local_pos = cursor.position_from(bounds.position())?;
                    state.drag_position = Some(local_pos);
                    let (col, row) = self.cell_at_position(local_pos);
                    Some(Action::publish(TerminalMessage::UpdateSelection(
                        self.pane, col, row,
                    )))
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) if state.dragging => {
                    state.dragging = false;
                    Some(Action::publish(TerminalMessage::FinishSelection(self.pane)))
                }
                mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft => {
                    let hovered = cursor
                        .position_in(bounds)
                        .is_some_and(|pos| self.is_over_scrollbar(pos, bounds.size()));
                    let changed = hovered != state.scrollbar_hovered;
                    state.scrollbar_hovered = hovered;
                    (changed || state.link_key).then(Action::request_redraw)
                }
                mouse::Event::WheelScrolled { delta } => {
                    let (col, row) = self.cell_at_position(cursor.position_in(bounds)?);
                    let turned = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => *y * 3.0,
                        mouse::ScrollDelta::Pixels { y, .. } => *y / cell_height,
                    };
                    // A program that scrolls by itself decides how far one notch goes.
                    let turned = if self.snapshot.reports_wheel {
                        turned / 3.0
                    } else {
                        turned
                    };
                    let lines = wheel_lines(&mut state.wheel_rest, turned);
                    if lines == 0 {
                        return None;
                    }
                    let scroll = TerminalMessage::Scroll {
                        pane: self.pane,
                        lines,
                        col,
                        row,
                    };
                    Some(Action::publish(scroll).and_capture())
                }
                _ => None,
            },
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                let before = state.link_key;
                state.link_key = modifiers.command();
                (before != state.link_key).then(Action::request_redraw)
            }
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
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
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
        });

        let mut layers = vec![geometry];
        if state.link_key && !state.dragging {
            if let Some(link) = self.link_under(cursor, bounds) {
                let mut frame = Frame::new(renderer, bounds.size());
                for (row, start, end) in link.spans {
                    let x = PADDING_X + start as f32 * cell_width;
                    let y = PADDING_Y + (row + 1) as f32 * cell_height - 2.0;
                    let size = Size::new((end - start) as f32 * cell_width, 1.0);
                    frame.fill_rectangle(Point::new(x, y), size, term_theme.foreground);
                }
                layers.push(frame.into_geometry());
            }
        }
        if let Some(thumb) = scrollbar_thumb(bounds.size(), self.snapshot) {
            // Not in the cache, because it changes under the mouse.
            let mut frame = Frame::new(renderer, bounds.size());
            let held = state.scrollbar_grab.is_some();
            let is_active = held || state.scrollbar_hovered;
            draw_scrollbar(&mut frame, thumb, is_active, term_theme.foreground);
            layers.push(frame.into_geometry());
        }
        layers
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let over_scrollbar = !state.dragging
            && cursor
                .position_in(bounds)
                .is_some_and(|pos| self.is_over_scrollbar(pos, bounds.size()));
        if over_scrollbar || state.scrollbar_grab.is_some() {
            mouse::Interaction::Idle
        } else if state.link_key && self.link_under(cursor, bounds).is_some() {
            mouse::Interaction::Pointer
        } else if cursor.is_over(bounds) {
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

/// Whether a letter stands out from what is behind it.
fn is_readable(cell: &RenderedCell, theme: &TerminalThemeDef) -> bool {
    let text = effective_fg(cell, theme);
    let behind = resolve_cell_color_with_theme(if cell.inverse { cell.fg } else { cell.bg }, theme);
    let mix = |text_part: f32, behind_part: f32| behind_part + (text_part - behind_part) * text.a;
    let shown = Color::from_rgb(
        mix(text.r, behind.r),
        mix(text.g, behind.g),
        mix(text.b, behind.b),
    );
    let (a, b) = (shown.relative_luminance(), behind.relative_luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05) >= READABLE_CONTRAST
}

/// The contrast, as WCAG measures it, below which text is too easy to overlook.
const READABLE_CONTRAST: f32 = 2.0;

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

fn scrollbar_track(size: Size) -> f32 {
    (size.height - SCROLLBAR_MARGIN * 2.0).max(20.0)
}

/// Where the thumb of the scrollbar is, if there is anything to scroll.
fn scrollbar_thumb(size: Size, snapshot: &TerminalSnapshot) -> Option<Rectangle> {
    if snapshot.history_size == 0 || snapshot.is_alt_screen {
        return None;
    }
    let history = snapshot.history_size as f32;
    let visible = f32::from(snapshot.size.rows).max(1.0);
    let track = scrollbar_track(size);
    let height = (visible / (visible + history) * track).max(24.0).min(track);
    let from_top = 1.0 - (snapshot.display_offset as f32 / history).clamp(0.0, 1.0);
    let width = 4.0;
    Some(Rectangle {
        x: (size.width - width - 3.0).max(0.0),
        y: SCROLLBAR_MARGIN + from_top * (track - height),
        width,
        height,
    })
}

fn draw_scrollbar(frame: &mut Frame, thumb: Rectangle, is_active: bool, fg_color: Color) {
    // Wider and clearer under the mouse, so that it looks like something to hold.
    let (extra, alpha) = if is_active { (3.0, 0.5) } else { (0.0, 0.26) };
    let position = Point::new(thumb.x - extra, thumb.y);
    let size = Size::new(thumb.width + extra, thumb.height);
    let path = Path::rounded_rectangle(position, size, (size.width / 2.0).into());
    let color = Color {
        a: alpha,
        ..fg_color
    };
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
        with_scrolled_canvas(font, 0, 0, check);
    }

    fn with_scrolled_canvas(
        font: &TerminalFont,
        display_offset: usize,
        history_size: usize,
        check: impl FnOnce(TerminalCanvas<'_>),
    ) {
        let snapshot = TerminalSnapshot {
            size: TermSize::new(80, 24).unwrap(),
            rows: Vec::new(),
            wrapped: Vec::new(),
            cursor: gema_term::CursorState {
                col: 0,
                row: 0,
                visible: true,
                shape: CursorShape::Block,
            },
            display_offset,
            history_size,
            is_alt_screen: false,
            reports_wheel: false,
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
    fn a_click_opens_a_link_only_while_the_key_is_held() {
        let mut engine = gema_term::TerminalEngine::new(TermSize::new(80, 24).unwrap(), 100);
        engine.feed(b"https://example.com/a");
        let snapshot = engine.snapshot();
        with_canvas(&TerminalFont::bundled(), |canvas| {
            let canvas = TerminalCanvas {
                snapshot: &snapshot,
                ..canvas
            };
            let (width, height) = canvas.cell_metrics();
            let bounds = Rectangle::with_size(Size::new(
                width * 80.5 + PADDING_X * 2.0,
                height * 24.5 + PADDING_Y * 2.0,
            ));
            let over_link = mouse::Cursor::Available(Point::new(20.0, 10.0));
            let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
            let mut state = TerminalCanvasState::default();
            let click = |state: &mut TerminalCanvasState, cursor| {
                let action = canvas
                    .update(state, &press, bounds, cursor)
                    .expect("action");
                action.into_inner().0
            };
            assert!(matches!(
                click(&mut state, over_link),
                Some(TerminalMessage::StartSelection(..))
            ));
            let key = Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::COMMAND));
            state = TerminalCanvasState::default();
            let _ = canvas.update(&mut state, &key, bounds, over_link);
            let opened = click(&mut state, over_link);
            assert!(
                matches!(&opened, Some(TerminalMessage::OpenLink(url)) if url == "https://example.com/a"),
                "{opened:?}"
            );
            let beside = mouse::Cursor::Available(Point::new(20.0, 60.0));
            assert!(matches!(
                click(&mut state, beside),
                Some(TerminalMessage::StartSelection(..))
            ));
        });
    }

    #[test]
    fn default_text_is_readable_and_text_like_the_background_is_not() {
        for theme in crate::theme::TERMINAL_THEMES {
            let mut engine = gema_term::TerminalEngine::new(TermSize::new(20, 2).unwrap(), 100);
            let back = theme.background.into_rgba8();
            engine.feed(
                format!(
                    "a\x1b[38;2;{};{};{}mb\x1b[0;2mc",
                    back[0],
                    back[1].max(2) - 2,
                    back[2]
                )
                .as_bytes(),
            );
            let row = &engine.snapshot().rows[0];
            assert!(is_readable(&row[0], theme), "{}", theme.id);
            assert!(!is_readable(&row[1], theme), "{}", theme.id);
            assert!(is_readable(&row[2], theme), "{}", theme.id);
        }
    }

    #[test]
    fn faint_colours_are_not_readable() {
        let theme = &crate::theme::TERMINAL_THEMES[0];
        for (text, behind, readable) in [
            ("0;0;128", "0;0;0", false),
            ("255;255;160", "255;255;255", false),
            ("60;60;60", "20;20;20", false),
            ("90;160;255", "0;0;0", true),
            ("0;0;200", "255;255;255", true),
        ] {
            let mut engine = gema_term::TerminalEngine::new(TermSize::new(9, 2).unwrap(), 10);
            engine.feed(format!("\x1b[38;2;{text};48;2;{behind}mx").as_bytes());
            let cell = &engine.snapshot().rows[0][0];
            assert_eq!(is_readable(cell, theme), readable, "{text} on {behind}");
        }
    }

    #[test]
    fn slow_touchpad_scrolling_adds_up_to_lines() {
        let mut rest = 0.0;
        let moved: Vec<i32> = (0..8).map(|_| wheel_lines(&mut rest, 0.25)).collect();
        assert_eq!(moved, [0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(wheel_lines(&mut rest, 0.75), 0);
        // Turning back does not first have to undo the rest.
        assert_eq!(wheel_lines(&mut rest, -1.0), -1);
        assert_eq!(wheel_lines(&mut rest, 3.0), 3);
    }

    #[test]
    fn one_notch_is_one_report_or_three_lines() {
        with_canvas(&TerminalFont::bundled(), |canvas| {
            let (width, height) = canvas.cell_metrics();
            let bounds = Rectangle::with_size(Size::new(
                width * 80.5 + PADDING_X * 2.0,
                height * 24.5 + PADDING_Y * 2.0,
            ));
            let over = mouse::Cursor::Available(Point::new(
                PADDING_X + width * 4.5,
                PADDING_Y + height * 2.5,
            ));
            for (reports_wheel, expected) in [(false, 3), (true, 1)] {
                let snapshot = TerminalSnapshot {
                    reports_wheel,
                    ..canvas.snapshot.clone()
                };
                let canvas = TerminalCanvas {
                    snapshot: &snapshot,
                    ..canvas
                };
                for delta in [
                    mouse::ScrollDelta::Lines { x: 0.0, y: 1.0 },
                    mouse::ScrollDelta::Pixels {
                        x: 0.0,
                        y: height * 3.01,
                    },
                ] {
                    let turn = Event::Mouse(mouse::Event::WheelScrolled { delta });
                    let mut state = TerminalCanvasState::default();
                    let action = canvas.update(&mut state, &turn, bounds, over);
                    match action.expect("action").into_inner().0 {
                        Some(TerminalMessage::Scroll {
                            lines, col, row, ..
                        }) => assert_eq!((lines, col, row), (expected, 4, 2)),
                        other => panic!("{other:?}"),
                    }
                }
            }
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

    const BOUNDS: Rectangle = Rectangle {
        x: 100.0,
        y: 50.0,
        width: 690.0,
        height: 464.0,
    };

    /// Sends an event with the mouse at a position in the terminal.
    fn send(
        canvas: &TerminalCanvas<'_>,
        state: &mut TerminalCanvasState,
        (x, y): (f32, f32),
        event: Event,
    ) -> (Option<TerminalMessage>, window::RedrawRequest) {
        // Otherwise the terminal asks for its size first.
        assert_eq!(canvas.grid_size_for_bounds(BOUNDS), canvas.snapshot.size);
        let position = Point::new(BOUNDS.x + x, BOUNDS.y + y);
        let cursor = mouse::Cursor::Available(position);
        canvas.update(state, &event, BOUNDS, cursor).map_or(
            (None, window::RedrawRequest::Wait),
            |action| {
                let (message, redraw, _) = action.into_inner();
                (message, redraw)
            },
        )
    }

    fn left(pressed: bool) -> Event {
        Event::Mouse(if pressed {
            mouse::Event::ButtonPressed(mouse::Button::Left)
        } else {
            mouse::Event::ButtonReleased(mouse::Button::Left)
        })
    }

    fn moved() -> Event {
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::ORIGIN,
        })
    }

    #[test]
    fn selecting_past_an_edge_scrolls_until_the_button_is_released() {
        let start = Instant::now();
        let redraw = |ms| {
            Event::Window(window::Event::RedrawRequested(
                start + Duration::from_millis(ms),
            ))
        };
        let scrolled = |message| match message {
            Some(TerminalMessage::ScrollSelection { lines, row, .. }) => Some((lines, row)),
            _ => None,
        };
        with_scrolled_canvas(&TerminalFont::bundled(), 50, 100, |canvas| {
            let mut state = TerminalCanvasState::default();
            let above = (200.0, -10.0);
            send(&canvas, &mut state, (200.0, 100.0), left(true));
            send(&canvas, &mut state, (200.0, 120.0), moved());
            assert_eq!(
                scrolled(send(&canvas, &mut state, (200.0, 120.0), redraw(0)).0),
                None,
                "the mouse is inside"
            );

            send(&canvas, &mut state, above, moved());
            // The mouse is held still from here on.
            assert_eq!(
                scrolled(send(&canvas, &mut state, above, redraw(0)).0),
                Some((1, 0))
            );
            let (message, next) = send(&canvas, &mut state, above, redraw(10));
            assert!(message.is_none(), "too early");
            assert!(matches!(next, window::RedrawRequest::At(_)), "{next:?}");
            assert_eq!(
                scrolled(send(&canvas, &mut state, above, redraw(60)).0),
                Some((1, 0))
            );
            // Further away is faster.
            let far = (200.0, -80.0);
            send(&canvas, &mut state, far, moved());
            let (lines, _) = scrolled(send(&canvas, &mut state, far, redraw(200)).0).unwrap();
            assert!(lines > 2, "{lines}");

            // The last pixels of a window at the bottom of the screen.
            let bottom = (200.0, BOUNDS.height - 1.0);
            send(&canvas, &mut state, bottom, moved());
            assert_eq!(
                scrolled(send(&canvas, &mut state, bottom, redraw(300)).0),
                Some((-1, 23))
            );

            send(&canvas, &mut state, bottom, left(false));
            assert!(send(&canvas, &mut state, bottom, redraw(400)).0.is_none());
        });

        // Nothing is left to scroll to.
        with_scrolled_canvas(&TerminalFont::bundled(), 100, 100, |canvas| {
            let mut state = TerminalCanvasState::default();
            send(&canvas, &mut state, (200.0, 100.0), left(true));
            send(&canvas, &mut state, (200.0, -10.0), moved());
            let (message, next) = send(&canvas, &mut state, (200.0, -10.0), redraw(0));
            assert!(message.is_none() && matches!(next, window::RedrawRequest::Wait));
        });
    }

    #[test]
    fn the_scrollbar_can_be_clicked_and_dragged() {
        let target = |message| match message {
            Some(TerminalMessage::ScrollTo(_, offset)) => Some(offset),
            _ => None,
        };
        let x = BOUNDS.width - 5.0;
        with_scrolled_canvas(&TerminalFont::bundled(), 0, 1000, |canvas| {
            let mut state = TerminalCanvasState::default();
            // On the track: jumps there, and follows the mouse to the ends.
            let middle = (x, BOUNDS.height / 2.0);
            assert_eq!(
                target(send(&canvas, &mut state, middle, left(true)).0),
                Some(500)
            );
            assert_eq!(
                target(send(&canvas, &mut state, (300.0, -50.0), moved()).0),
                Some(1000)
            );
            assert_eq!(
                target(send(&canvas, &mut state, (x, 900.0), moved()).0),
                Some(0)
            );
            assert!(send(&canvas, &mut state, middle, left(false)).0.is_none());
            assert!(target(send(&canvas, &mut state, middle, moved()).0).is_none());

            // On the thumb: it stays under the mouse.
            let thumb = (x, BOUNDS.height - 8.0);
            assert_eq!(
                target(send(&canvas, &mut state, thumb, left(true)).0),
                Some(0)
            );
            send(&canvas, &mut state, thumb, left(false));

            // Text next to it can still be selected.
            assert!(matches!(
                send(&canvas, &mut state, (x - 20.0, 100.0), left(true)).0,
                Some(TerminalMessage::StartSelection(..))
            ));
        });
        // Without a scrollbar its place belongs to the text.
        with_canvas(&TerminalFont::bundled(), |canvas| {
            let mut state = TerminalCanvasState::default();
            assert!(matches!(
                send(&canvas, &mut state, (x, 100.0), left(true)).0,
                Some(TerminalMessage::StartSelection(..))
            ));
        });
    }
}
