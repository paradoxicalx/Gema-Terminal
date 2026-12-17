//! GPU-accelerated terminal grid canvas built on `iced::widget::canvas`.

use gema_core::TermSize;
use gema_term::{CursorShape, RenderedCell, TerminalSnapshot};
use iced::alignment;
use iced::keyboard;
use iced::mouse;
use iced::widget::canvas::{self, Action, Cache, Event, Frame, Geometry, Path, Program, Text};
use iced::widget::pane_grid;
use iced::window;
use iced::{font, Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme};

use crate::input::{translate_key_event, KeyAction};
use crate::theme::{resolve_cell_color, Palette, TERMINAL_BG};

const PADDING_X: f32 = 8.0;
const PADDING_Y: f32 = 6.0;

/// Events published by a [`TerminalCanvas`] back to the application state.
#[derive(Debug, Clone)]
pub enum TerminalMessage {
    Focus(pane_grid::Pane),
    Input(pane_grid::Pane, Vec<u8>),
    Copy(pane_grid::Pane),
    Paste(pane_grid::Pane),
    StartSelection(pane_grid::Pane, usize, usize),
    UpdateSelection(pane_grid::Pane, usize, usize),
    Scroll(pane_grid::Pane, i32),
    Resize(pane_grid::Pane, TermSize),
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
    pub font_size: f32,
    pub snapshot: &'a TerminalSnapshot,
    pub cache: &'a Cache,
}

impl TerminalCanvas<'_> {
    fn cell_metrics(&self) -> (f32, f32) {
        let cell_width = (self.font_size * 0.6).max(6.0);
        let cell_height = (self.font_size * 1.36).round().max(12.0);
        (cell_width, cell_height)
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
                mouse::Event::CursorMoved { .. } if state.dragging => {
                    let local_pos = cursor.position_from(bounds.position())?;
                    let (col, row) = self.cell_at_position(local_pos);
                    Some(Action::publish(TerminalMessage::UpdateSelection(
                        self.pane, col, row,
                    )))
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) if state.dragging => {
                    state.dragging = false;
                    Some(Action::publish(TerminalMessage::Focus(self.pane)))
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
                modifiers,
                text,
                ..
            }) if self.is_focused => {
                match translate_key_event(
                    key,
                    *modifiers,
                    text.as_deref(),
                    cfg!(target_os = "macos"),
                ) {
                    KeyAction::Copy => {
                        Some(Action::publish(TerminalMessage::Copy(self.pane)).and_capture())
                    }
                    KeyAction::Paste => {
                        Some(Action::publish(TerminalMessage::Paste(self.pane)).and_capture())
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

        let geometry = self.cache.draw(renderer, bounds.size(), |frame| {
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), TERMINAL_BG);

            for (row_idx, row) in self.snapshot.rows.iter().enumerate() {
                let y = PADDING_Y + (row_idx as f32) * cell_height;
                draw_row_backgrounds(frame, row, y, cell_width, cell_height);
                draw_row_text(frame, row, y, cell_width, font_size);
            }

            if self.snapshot.cursor.visible {
                draw_cursor(frame, self.snapshot, cell_width, cell_height);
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
) {
    let dark_palette = Palette::dark();
    for (col_idx, cell) in row.iter().enumerate() {
        let x = PADDING_X + (col_idx as f32) * cell_width;
        let bg = if cell.selected {
            Some(dark_palette.selection_bg)
        } else if cell.inverse {
            Some(resolve_cell_color(cell.fg, true))
        } else if cell.bg != gema_term::CellColor::DefaultBg {
            Some(resolve_cell_color(cell.bg, false))
        } else {
            None
        };

        if let Some(color) = bg {
            frame.fill_rectangle(Point::new(x, y), Size::new(cell_width, cell_height), color);
        }
    }
}

fn draw_row_text(frame: &mut Frame, row: &[RenderedCell], y: f32, cell_width: f32, font_size: f32) {
    let mut col = 0;
    while col < row.len() {
        let cell = row[col];
        if cell.wide_char_spacer || cell.ch == ' ' || cell.ch == '\0' {
            col += 1;
            continue;
        }

        let fg = effective_fg(&cell);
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
                    && (effective_fg(&cur) != fg || cur.bold != bold || cur.italic != italic)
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
            font: Font {
                weight: if bold {
                    font::Weight::Bold
                } else {
                    font::Weight::Normal
                },
                style: if italic {
                    font::Style::Italic
                } else {
                    font::Style::Normal
                },
                ..Font::MONOSPACE
            },
            align_x: alignment::Horizontal::Left.into(),
            align_y: alignment::Vertical::Top,
            ..Text::default()
        });
    }
}

fn effective_fg(cell: &RenderedCell) -> Color {
    let mut color = if cell.inverse {
        resolve_cell_color(cell.bg, false)
    } else {
        resolve_cell_color(cell.fg, true)
    };
    if cell.dim {
        color.a *= 0.65;
    }
    color
}

fn draw_cursor(frame: &mut Frame, snapshot: &TerminalSnapshot, cell_width: f32, cell_height: f32) {
    let cursor_color = Palette::dark().cursor;
    let x = PADDING_X + (snapshot.cursor.col as f32) * cell_width;
    let y = PADDING_Y + (snapshot.cursor.row as f32) * cell_height;
    let rect_size = match snapshot.cursor.shape {
        CursorShape::Block | CursorShape::HollowBlock => Size::new(cell_width, cell_height),
        CursorShape::Underline => Size::new(cell_width, 2.0),
        CursorShape::Beam => Size::new(2.0, cell_height),
        CursorShape::Hidden => return,
    };
    let pos = match snapshot.cursor.shape {
        CursorShape::Underline => Point::new(x, y + cell_height - 2.0),
        _ => Point::new(x, y),
    };

    if snapshot.cursor.shape == CursorShape::HollowBlock {
        let path = Path::rectangle(pos, rect_size);
        frame.stroke(
            &path,
            canvas::Stroke::default()
                .with_color(cursor_color)
                .with_width(1.5),
        );
    } else {
        let mut color = cursor_color;
        color.a = 0.75;
        frame.fill_rectangle(pos, rect_size, color);
    }
}
