//! The text area of the file editor.
//!
//! Iced's own `text_editor` ignores the mouse outside of its area, so that a
//! selection cannot scroll, and does not tell how far it is scrolled, which the
//! line numbers have to know. This widget uses the same text engine.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::graphics::text::Editor as RawEditor;
use iced::advanced::input_method::{self, InputMethod};
use iced::advanced::text::editor::{Cursor, Line, Position, Selection};
use iced::advanced::text::{self, Editor as _, Highlighter as _, Renderer as _};
use iced::advanced::widget::{self, operation, tree, Tree};
use iced::advanced::{layout, mouse, renderer, Clipboard, Layout, Renderer as _, Shell, Widget};
use iced::widget::text_editor::{Action, Binding, Edit, KeyPress, LineEnding, Status, Style};
use iced::{
    keyboard, window, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Vector,
};

use crate::editor_commands::LineEdit;
use crate::views::code_highlight::{format_code_highlight, CodeHighlightSettings, CodeHighlighter};

/// Width of a character compared to the font size, as good as all fonts have it.
pub const MONOSPACE_ADVANCE: f32 = 0.605;
const BLINK: Duration = Duration::from_millis(500);
const DRAG_SCROLL_INTERVAL: Duration = Duration::from_millis(50);

/// The text of an editor with its cursor and scroll position.
pub struct EditorContent {
    raw: RefCell<RawEditor>,
    /// The next layout shows the cursor in the middle if it is out of view.
    centers_cursor: Cell<bool>,
}

/// The part of a text that is in view, in lines and parts of lines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibleLines {
    pub top: f32,
    pub count: f32,
}

impl EditorContent {
    pub fn with_text(text: &str) -> Self {
        Self {
            raw: RefCell::new(RawEditor::with_text(text)),
            centers_cursor: Cell::new(false),
        }
    }

    pub fn perform(&mut self, action: Action) {
        self.raw.get_mut().perform(action);
    }

    pub fn move_to(&mut self, cursor: Cursor) {
        self.raw.get_mut().move_to(cursor);
    }

    /// Selects from `start` to `end` and brings the end into view.
    pub fn select_and_show(&mut self, start: Position, end: Position) {
        // The text engine only looks for a cursor that has moved.
        for position in [start, end] {
            self.move_to(Cursor {
                position,
                selection: Some(start),
            });
        }
        self.centers_cursor.set(true);
    }

    fn lay_out(
        &self,
        size: Size,
        font_size: f32,
        line_height: f32,
        wrap: bool,
        highlighter: &mut CodeHighlighter,
    ) {
        let mut editor = self.raw.borrow_mut();
        let mut update = |editor: &mut RawEditor| {
            editor.update(
                size,
                Font::MONOSPACE,
                Pixels(font_size),
                text::LineHeight::Absolute(Pixels(line_height)),
                if wrap {
                    text::Wrapping::WordOrGlyph
                } else {
                    text::Wrapping::None
                },
                highlighter,
            );
            let scroll = editor.buffer().scroll();
            (scroll.line, scroll.vertical)
        };
        let scroll = editor.buffer().scroll();
        let before = (scroll.line, scroll.vertical);
        let after = update(&mut editor);
        // The text engine scrolls no further than to the edge of the view.
        if self.centers_cursor.take() && after != before {
            let half = (size.height / line_height / 2.0) as i32;
            let lines = if after > before { half } else { -half };
            editor.perform(Action::Scroll { lines });
            update(&mut editor);
        }
    }

    pub fn cursor(&self) -> Cursor {
        self.raw.borrow().cursor()
    }

    pub fn line_count(&self) -> usize {
        self.raw.borrow().line_count()
    }

    pub fn line(&self, index: usize) -> Option<Line<'static>> {
        self.raw.borrow().line(index).map(|line| Line {
            text: line.text.into_owned().into(),
            ending: line.ending,
        })
    }

    pub fn lines(&self) -> impl Iterator<Item = Line<'static>> + '_ {
        (0..self.line_count()).filter_map(|index| self.line(index))
    }

    pub fn text(&self) -> String {
        let editor = self.raw.borrow();
        let count = editor.line_count();
        let mut text = String::new();
        for index in 0..count {
            let Some(line) = editor.line(index) else {
                break;
            };
            text.push_str(&line.text);
            if index + 1 < count {
                text.push_str(ending_text(line.ending));
            }
        }
        text
    }

    pub fn selected_text(&self) -> Option<String> {
        self.raw.borrow().copy().filter(|text| !text.is_empty())
    }

    /// Replaces the bytes from `start` to `end`. Both must be outside of line breaks.
    pub fn replace(&mut self, start: usize, end: usize, new: &str) {
        let range = Cursor {
            position: self.position_at(end),
            selection: Some(self.position_at(start)),
        };
        self.move_to(range);
        self.perform(Action::Edit(Edit::Paste(Arc::new(new.to_string()))));
    }

    fn position_at(&self, offset: usize) -> Position {
        let editor = self.raw.borrow();
        let mut rest = offset;
        let last = editor.line_count().saturating_sub(1);
        for index in 0..last {
            let Some(line) = editor.line(index) else {
                break;
            };
            if rest <= line.text.len() {
                return Position {
                    line: index,
                    column: rest,
                };
            }
            rest = rest.saturating_sub(line.text.len() + ending_text(line.ending).len());
        }
        let length = editor.line(last).map_or(0, |line| line.text.len());
        Position {
            line: last,
            column: rest.min(length),
        }
    }

    /// Replaces whole lines. Line breaks stay as they are in the file.
    pub fn apply(&mut self, edit: &LineEdit) {
        let default = self.line(0).map_or("\n", |line| ending_text(line.ending));
        let mut new = String::new();
        for (index, line) in edit.lines.iter().enumerate() {
            new.push_str(line);
            if index + 1 < edit.lines.len() {
                let kept = (index + 1 < edit.removed)
                    .then(|| self.line(edit.first + index))
                    .flatten();
                new.push_str(kept.map_or(default, |line| ending_text(line.ending)));
            }
        }
        let last = edit.first + edit.removed.saturating_sub(1);
        let end = self.line(last).map_or(0, |line| line.text.len());
        let position = |line, column| Position { line, column };
        self.move_to(Cursor {
            position: position(last, end),
            selection: Some(position(edit.first, 0)),
        });
        self.perform(Action::Edit(Edit::Paste(Arc::new(new))));
        self.move_to(edit.cursor);
    }

    /// The lines whose start is in view and how far below the top they are.
    pub fn line_tops(&self) -> Vec<(usize, f32)> {
        self.rows_in_view()
            .into_iter()
            .map(|(line, top, _)| (line, top))
            .collect()
    }

    pub fn visible_lines(&self) -> VisibleLines {
        let height = self.raw.borrow().bounds().height;
        let rows = self.rows_in_view();
        let Some((first, top, tall)) = rows.first().copied() else {
            return VisibleLines {
                top: 0.0,
                count: 0.0,
            };
        };
        let count = rows
            .iter()
            .map(|(_, top, tall)| {
                let shown = (top + tall).min(height) - top.max(0.0);
                (shown / tall).max(0.0)
            })
            .sum();
        VisibleLines {
            top: first as f32 + (-top / tall).max(0.0),
            count,
        }
    }

    /// Line, top and height of everything in view. Wrapped lines are higher.
    fn rows_in_view(&self) -> Vec<(usize, f32, f32)> {
        let editor = self.raw.borrow();
        let height = editor.bounds().height;
        let buffer = editor.buffer();
        let row = buffer.metrics().line_height;
        let scroll = buffer.scroll();
        let mut top = -scroll.vertical;
        let mut rows = Vec::new();
        for (index, line) in buffer.lines.iter().enumerate().skip(scroll.line) {
            if top >= height {
                break;
            }
            let tall = row * line.layout_opt().map_or(1, |rows| rows.len().max(1)) as f32;
            rows.push((index, top, tall));
            top += tall;
        }
        rows
    }

    /// Scrolls so that `target` is the first line. Lines that were never in view
    /// count as one row, so that wrapped text may need another step.
    pub fn scroll_to_line(&mut self, target: usize) {
        let rows = {
            let editor = self.raw.borrow();
            let buffer = editor.buffer();
            let top = buffer.scroll().line;
            let rows: usize = buffer
                .lines
                .iter()
                .skip(top.min(target))
                .take(top.abs_diff(target))
                .map(|line| line.layout_opt().map_or(1, |rows| rows.len().max(1)))
                .sum();
            if target < top {
                -(rows as i32)
            } else {
                rows as i32
            }
        };
        if rows != 0 {
            self.perform(Action::Scroll { lines: rows });
        }
    }

    fn is_selected(&self, position: Point) -> bool {
        match self.raw.borrow().selection() {
            Selection::Range(areas) => areas.iter().any(|area| area.contains(position)),
            Selection::Caret(_) => false,
        }
    }

    fn is_empty(&self) -> bool {
        self.raw.borrow().is_empty()
    }
}

fn ending_text(ending: LineEnding) -> &'static str {
    match ending {
        LineEnding::None => "\n",
        ending => ending.as_str(),
    }
}

/// Where the mouse is during a selection: how many lines to scroll by, and the
/// closest place in the text area.
fn drag_target(pointer: Point, size: Size, line_height: f32) -> (i32, Point) {
    let bottom = (size.height - 1.0).max(0.0);
    let steps = |distance: f32| 1 + (distance / (line_height * 1.5)).min(7.0) as i32;
    let lines = if pointer.y < 0.0 {
        -steps(-pointer.y)
    } else if pointer.y > bottom {
        steps(pointer.y - bottom)
    } else {
        0
    };
    (
        lines,
        Point::new(pointer.x.max(0.0), pointer.y.clamp(0.0, bottom)),
    )
}

pub struct CodeEditor<'a, Message> {
    pub id: widget::Id,
    pub content: &'a EditorContent,
    pub font_size: f32,
    pub line_height: f32,
    pub width: Length,
    pub wrap: bool,
    pub highlight: CodeHighlightSettings,
    pub style: Style,
    pub placeholder: &'a str,
    /// Off while a question covers the editor.
    pub accepts_keys: bool,
    pub on_key: Box<dyn Fn(KeyPress) -> Option<Binding<Message>> + 'a>,
    pub on_action: Box<dyn Fn(Action) -> Message + 'a>,
    /// Gets the position in the window.
    pub on_menu: Box<dyn Fn(Point) -> Message + 'a>,
}

struct Focus {
    since: Instant,
    now: Instant,
    window_focused: bool,
}

impl Focus {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            since: now,
            now,
            window_focused: true,
        }
    }

    fn shows_cursor(&self) -> bool {
        let shown = self.now.saturating_duration_since(self.since).as_millis() / BLINK.as_millis();
        self.window_focused && shown.is_multiple_of(2)
    }
}

/// A selection with the mouse that is still going on.
struct Drag {
    /// Relative to the text area, also outside of it.
    pointer: Point,
    next_scroll: Option<Instant>,
}

struct State {
    focus: Option<Focus>,
    preedit: Option<input_method::Preedit>,
    last_click: Option<mouse::Click>,
    drag: Option<Drag>,
    /// How far a horizontal scroll area has moved the editor.
    moved_by: Vector,
    partial_scroll: f32,
    highlighter: RefCell<CodeHighlighter>,
    settings: CodeHighlightSettings,
}

impl operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focus.is_some()
    }

    fn focus(&mut self) {
        self.focus = Some(Focus::new());
    }

    fn unfocus(&mut self) {
        self.focus = None;
        self.drag = None;
    }
}

impl<Message> CodeEditor<'_, Message> {
    fn highlight_text(&self, state: &State, theme: &iced::Theme) {
        self.content.raw.borrow_mut().highlight(
            Font::MONOSPACE,
            &mut *state.highlighter.borrow_mut(),
            |highlight| format_code_highlight(highlight, theme),
        );
    }

    fn apply(&self, binding: Binding<Message>, state: &mut State, shell: &mut Shell<'_, Message>) {
        let action = match binding {
            Binding::Unfocus => {
                operation::Focusable::unfocus(state);
                return;
            }
            Binding::Custom(message) => return shell.publish(message),
            Binding::Sequence(sequence) => {
                for binding in sequence {
                    self.apply(binding, state, shell);
                }
                return;
            }
            // `on_key` turns these into messages of their own.
            Binding::Copy | Binding::Cut | Binding::Paste => return,
            Binding::Move(motion) => Action::Move(motion),
            Binding::Select(motion) => Action::Select(motion),
            Binding::SelectWord => Action::SelectWord,
            Binding::SelectLine => Action::SelectLine,
            Binding::SelectAll => Action::SelectAll,
            Binding::Insert(c) => Action::Edit(Edit::Insert(c)),
            Binding::Enter => Action::Edit(Edit::Enter),
            Binding::Backspace => Action::Edit(Edit::Backspace),
            Binding::Delete => Action::Edit(Edit::Delete),
        };
        shell.publish((self.on_action)(action));
    }

    fn update_mouse(
        &self,
        state: &mut State,
        event: &mouse::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let Some(position) = cursor.position_in(bounds) else {
                    operation::Focusable::unfocus(state);
                    return;
                };
                let click = mouse::Click::new(position, mouse::Button::Left, state.last_click);
                let action = match click.kind() {
                    mouse::click::Kind::Single => {
                        state.drag = Some(Drag {
                            pointer: position,
                            next_scroll: None,
                        });
                        Action::Click(position)
                    }
                    mouse::click::Kind::Double => Action::SelectWord,
                    mouse::click::Kind::Triple => Action::SelectLine,
                };
                state.focus = Some(Focus::new());
                state.last_click = Some(click);
                shell.publish((self.on_action)(action));
                shell.capture_event();
            }
            mouse::Event::ButtonPressed(mouse::Button::Right) => {
                let (Some(position), Some(absolute)) =
                    (cursor.position_in(bounds), cursor.position())
                else {
                    return;
                };
                state.focus = Some(Focus::new());
                if !self.content.is_selected(position) {
                    shell.publish((self.on_action)(Action::Click(position)));
                }
                shell.publish((self.on_menu)(absolute - state.moved_by));
                shell.capture_event();
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => state.drag = None,
            mouse::Event::CursorMoved { position } => {
                // Outside of a scroll area only the event knows the position.
                if let Some(inside) = cursor.position() {
                    state.moved_by = inside - *position;
                }
                let Some(drag) = &mut state.drag else {
                    return;
                };
                drag.pointer = *position + state.moved_by - (bounds.position() - Point::ORIGIN);
                let (lines, target) = drag_target(drag.pointer, bounds.size(), self.line_height);
                if lines == 0 {
                    drag.next_scroll = None;
                }
                shell.publish((self.on_action)(Action::Drag(target)));
                shell.request_redraw();
            }
            mouse::Event::WheelScrolled { delta } if cursor.is_over(bounds) => {
                let lines = match delta {
                    mouse::ScrollDelta::Lines { y, .. } if *y != 0.0 => {
                        -y.signum() * (y.abs() * 4.0).max(1.0)
                    }
                    mouse::ScrollDelta::Lines { .. } => 0.0,
                    mouse::ScrollDelta::Pixels { y, .. } => -y / 4.0,
                } + state.partial_scroll;
                state.partial_scroll = lines.fract();
                if lines.trunc() != 0.0 {
                    shell.publish((self.on_action)(Action::Scroll {
                        lines: lines as i32,
                    }));
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    /// Goes on scrolling while the mouse is held above or below the text.
    fn scroll_with_drag(
        &self,
        state: &mut State,
        now: Instant,
        size: Size,
        shell: &mut Shell<'_, Message>,
    ) {
        let Some(drag) = &mut state.drag else {
            return;
        };
        let (lines, target) = drag_target(drag.pointer, size, self.line_height);
        if lines == 0 {
            return;
        }
        if drag.next_scroll.is_none_or(|next| now >= next) {
            // Selects up to the edge first: the text engine keeps the cursor in
            // view, so a scroll that hid it would be taken back.
            shell.publish((self.on_action)(Action::Drag(target)));
            shell.publish((self.on_action)(Action::Scroll { lines }));
            drag.next_scroll = Some(now + DRAG_SCROLL_INTERVAL);
        }
        if let Some(next) = drag.next_scroll {
            shell.request_redraw_at(next);
        }
    }

    fn input_method<'b>(&self, state: &'b State, bounds: Rectangle) -> InputMethod<&'b str> {
        if !self.accepts_keys || !state.focus.as_ref().is_some_and(|f| f.window_focused) {
            return InputMethod::Disabled;
        }
        let position = match self.content.raw.borrow().selection() {
            Selection::Caret(position) => position,
            Selection::Range(areas) => areas.first().copied().unwrap_or_default().position(),
        };
        InputMethod::Enabled {
            cursor: Rectangle::new(
                position + (bounds.position() - Point::ORIGIN),
                Size::new(1.0, self.line_height),
            ),
            purpose: input_method::Purpose::Normal,
            preedit: state.preedit.as_ref().map(input_method::Preedit::as_ref),
        }
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for CodeEditor<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            focus: None,
            preedit: None,
            last_click: None,
            drag: None,
            moved_by: Vector::ZERO,
            partial_scroll: 0.0,
            highlighter: RefCell::new(CodeHighlighter::new(&self.highlight)),
            settings: self.highlight,
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let highlighter = state.highlighter.get_mut();
        if state.settings != self.highlight {
            highlighter.update(&self.highlight);
            state.settings = self.highlight;
        }
        let size = limits.width(self.width).height(Length::Fill).max();
        self.content.lay_out(
            size,
            self.font_size,
            self.line_height,
            self.wrap,
            highlighter,
        );
        layout::Node::new(size)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        match event {
            Event::Window(window::Event::Unfocused) => {
                state.drag = None;
                if let Some(focus) = &mut state.focus {
                    focus.window_focused = false;
                }
            }
            Event::Window(window::Event::Focused) => {
                if state.focus.is_some() {
                    state.focus = Some(Focus::new());
                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                self.scroll_with_drag(state, *now, bounds.size(), shell);
                if let Some(focus) = &mut state.focus {
                    if focus.window_focused {
                        focus.now = *now;
                        let shown = now.saturating_duration_since(focus.since).as_millis();
                        let left = BLINK.as_millis() - shown % BLINK.as_millis();
                        shell.request_redraw_at(*now + Duration::from_millis(left as u64));
                    }
                }
                shell.request_input_method(&self.input_method(state, bounds));
            }
            Event::Mouse(event) => self.update_mouse(state, event, bounds, cursor, shell),
            Event::InputMethod(event) if state.focus.is_some() && self.accepts_keys => {
                match event {
                    input_method::Event::Opened => {
                        state.preedit = Some(input_method::Preedit::new());
                    }
                    input_method::Event::Closed => state.preedit = None,
                    input_method::Event::Preedit(content, selection) => {
                        state.preedit = Some(input_method::Preedit {
                            content: content.clone(),
                            selection: selection.clone(),
                            text_size: Some(Pixels(self.font_size)),
                        });
                    }
                    input_method::Event::Commit(text) => {
                        shell.publish((self.on_action)(Action::Edit(Edit::Paste(Arc::new(
                            text.clone(),
                        )))));
                    }
                }
                shell.request_redraw();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                modifiers,
                text,
                ..
            }) if state.focus.is_some() && self.accepts_keys => {
                let binding = (self.on_key)(KeyPress {
                    key: key.clone(),
                    modified_key: modified_key.clone(),
                    physical_key: *physical_key,
                    modifiers: *modifiers,
                    text: text.clone(),
                    status: Status::Focused {
                        is_hovered: cursor.is_over(bounds),
                    },
                });
                if let Some(binding) = binding {
                    if !matches!(binding, Binding::Unfocus) {
                        shell.capture_event();
                    }
                    self.apply(binding, state, shell);
                    if let Some(focus) = &mut state.focus {
                        focus.since = Instant::now();
                    }
                }
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        _defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        self.highlight_text(state, theme);

        let fill = |renderer: &mut iced::Renderer, area: Rectangle, background| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: area,
                    ..renderer::Quad::default()
                },
                background,
            );
        };
        fill(renderer, bounds, self.style.background);

        let line_height = text::LineHeight::Absolute(Pixels(self.line_height));
        if self.content.is_empty() {
            renderer.fill_text(
                text::Text {
                    content: self.placeholder.to_string(),
                    bounds: bounds.size(),
                    size: Pixels(self.font_size),
                    line_height,
                    font: Font::MONOSPACE,
                    align_x: text::Alignment::Default,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: text::Shaping::Advanced,
                    wrapping: text::Wrapping::None,
                },
                bounds.position(),
                self.style.placeholder,
                bounds,
            );
        } else {
            // The software renderer clips only what is larger than the clip area;
            // without this, half rows would stick out at the top.
            let clip = Rectangle {
                y: bounds.y + 0.01,
                height: (bounds.height - 0.01).max(0.0),
                ..bounds
            };
            renderer.fill_editor(
                &self.content.raw.borrow(),
                bounds.position(),
                self.style.value,
                clip,
            );
        }

        let offset = bounds.position() - Point::ORIGIN;
        match self.content.raw.borrow().selection() {
            Selection::Caret(position) => {
                let caret = Rectangle::new(position + offset, Size::new(1.0, self.line_height));
                let shown = state.focus.as_ref().is_some_and(Focus::shows_cursor);
                if let Some(caret) = bounds.intersection(&caret).filter(|_| shown) {
                    fill(renderer, caret, self.style.value.into());
                }
            }
            // Stays visible without the keyboard, for the menu and the search.
            Selection::Range(areas) => {
                for area in areas {
                    if let Some(area) = bounds.intersection(&(area + offset)) {
                        fill(renderer, area, self.style.selection.into());
                    }
                }
            }
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        operation.focusable(Some(&self.id), layout.bounds(), state);
    }
}

impl<'a, Message: 'a> From<CodeEditor<'a, Message>> for Element<'a, Message> {
    fn from(editor: CodeEditor<'a, Message>) -> Self {
        Self::new(editor)
    }
}

/// Draws the numbers of the lines in view next to their text.
pub struct LineNumbers<'a> {
    pub content: &'a EditorContent,
    pub font_size: f32,
    pub line_height: f32,
    pub color: iced::Color,
    pub current_color: iced::Color,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for LineNumbers<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let current = self.content.cursor().position.line;
        // Padded instead of aligned to the right: the software renderer looks for
        // changes of aligned text in the wrong place and would keep old numbers.
        let digits = self.content.line_count().max(10).ilog10() as usize + 1;
        let width = digits as f32 * self.font_size * MONOSPACE_ADVANCE;
        let left = (bounds.x + bounds.width - width).max(bounds.x);
        for (line, top) in self.content.line_tops() {
            let color = if line == current {
                self.current_color
            } else {
                self.color
            };
            renderer.fill_text(
                text::Text {
                    content: format!("{:>digits$}", line + 1),
                    bounds: Size::new(bounds.width, self.line_height),
                    size: Pixels(self.font_size),
                    line_height: text::LineHeight::Absolute(Pixels(self.line_height)),
                    font: Font::MONOSPACE,
                    align_x: text::Alignment::Default,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: text::Shaping::Basic,
                    wrapping: text::Wrapping::None,
                },
                Point::new(left, bounds.y + top),
                color,
                bounds,
            );
        }
    }
}

impl<'a, Message: 'a> From<LineNumbers<'a>> for Element<'a, Message> {
    fn from(numbers: LineNumbers<'a>) -> Self {
        Self::new(numbers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laid_out(text: &str, size: Size, wrap: bool) -> EditorContent {
        let content = EditorContent::with_text(text);
        lay_out(&content, size, wrap);
        content
    }

    fn lay_out(content: &EditorContent, size: Size, wrap: bool) {
        let settings = CodeHighlightSettings {
            language: crate::views::code_highlight::CodeLanguage::PlainText,
            dark: true,
        };
        content.raw.borrow_mut().update(
            size,
            Font::MONOSPACE,
            Pixels(13.0),
            text::LineHeight::Absolute(Pixels(20.0)),
            if wrap {
                text::Wrapping::WordOrGlyph
            } else {
                text::Wrapping::None
            },
            &mut CodeHighlighter::new(&settings),
        );
    }

    fn numbered(count: usize) -> String {
        let lines: Vec<String> = (1..=count).map(|i| format!("line {i}")).collect();
        lines.join("\n")
    }

    #[test]
    fn line_numbers_follow_the_text_at_every_scroll_position() {
        let size = Size::new(400.0, 105.0);
        let mut content = laid_out(&numbered(100), size, false);
        assert_eq!(content.line_tops()[..2], [(0, 0.0), (1, 20.0)]);
        content.perform(Action::Scroll { lines: 10 });
        lay_out(&content, size, false);
        assert_eq!(content.line_tops()[0], (10, 0.0));
        // At the end the last line touches the bottom, so the first one is cut.
        content.perform(Action::Scroll { lines: 500 });
        lay_out(&content, size, false);
        let tops = content.line_tops();
        assert_eq!((tops[0], tops[5]), ((94, -15.0), (99, 85.0)));
        let view = content.visible_lines();
        assert!((view.top + view.count - 100.0).abs() < 0.01, "{view:?}");
    }

    #[test]
    fn line_numbers_leave_room_for_wrapped_lines() {
        let text = format!("{}\nsecond\nthird", "word ".repeat(40));
        let size = Size::new(200.0, 400.0);
        let mut content = laid_out(&text, size, true);
        let tops = content.line_tops();
        let rows = tops[1].1 / 20.0;
        assert!(rows >= 3.0, "{tops:?}");
        assert_eq!(tops[2].1, tops[1].1 + 20.0);
        // Scrolled into the middle of the wrapped line.
        let size = Size::new(200.0, 60.0);
        lay_out(&content, size, true);
        content.perform(Action::Scroll { lines: 1 });
        lay_out(&content, size, true);
        assert_eq!(content.line_tops()[0], (0, -20.0));
        content.scroll_to_line(1);
        assert!(content.raw.borrow().buffer().scroll().vertical > 0.0);
    }

    #[test]
    fn the_mouse_scrolls_only_outside_and_faster_further_away() {
        let size = Size::new(100.0, 200.0);
        let at = |y| drag_target(Point::new(-5.0, y), size, 20.0);
        assert_eq!(at(50.0), (0, Point::new(0.0, 50.0)));
        assert_eq!(at(-1.0), (-1, Point::new(0.0, 0.0)));
        assert_eq!(at(205.0), (1, Point::new(0.0, 199.0)));
        assert!(at(300.0).0 > 2);
        assert_eq!(at(9000.0).0, 8);
        // An area without a height must not panic.
        assert_eq!(
            drag_target(Point::ORIGIN, Size::ZERO, 20.0).1,
            Point::ORIGIN
        );
    }

    #[test]
    fn replacing_lines_keeps_windows_line_breaks() {
        let mut content = EditorContent::with_text("a\r\nb\r\nc");
        let cursor = Cursor {
            position: Position { line: 1, column: 1 },
            selection: None,
        };
        let lines: Vec<String> = content.lines().map(|l| l.text.into_owned()).collect();
        for (edit, text) in [
            (
                crate::editor_commands::duplicate_lines(&lines, cursor),
                "a\r\nb\r\nb\r\nc",
            ),
            (
                crate::editor_commands::move_lines(&lines, cursor, false),
                "a\r\nc\r\nb",
            ),
            (
                crate::editor_commands::delete_lines(&lines, cursor),
                "a\r\nc",
            ),
        ] {
            content = EditorContent::with_text("a\r\nb\r\nc");
            let edit = edit.expect("an edit");
            content.apply(&edit);
            assert_eq!(content.text(), text);
            assert_eq!(content.cursor(), edit.cursor);
        }
        content = EditorContent::with_text("a\r\né\r\nc");
        content.replace(3, 7, "x");
        assert_eq!(content.text(), "a\r\nxc");
    }
}
