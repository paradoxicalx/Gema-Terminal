//! One line of text that ends in "…" only when its place is too narrow for it.
//! The whole text then appears when the mouse rests on it.

use std::time::{Duration, Instant};

use iced::advanced::text::{self, paragraph, Paragraph as _, Renderer as _};
use iced::advanced::widget::{tree, Id, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::{
    alignment, window, Background, Border, Color, Element, Event, Font, Length, Pixels, Point,
    Rectangle, Renderer, Shadow, Size, Theme, Vector,
};

/// How long the mouse has to rest before an explanation appears.
pub const TIP_DELAY: Duration = Duration::from_millis(500);
pub const TIP_BACKGROUND: Color = Color::from_rgb8(0x23, 0x27, 0x38);
pub const TIP_BORDER: Color = Color::from_rgb8(0x43, 0x4a, 0x68);
pub const TIP_TEXT: Color = Color::from_rgb8(0xf1, 0xf3, 0xfa);
const TIP_TEXT_SIZE: f32 = 12.0;
const TIP_PADDING: f32 = 7.0;
const TIP_GAP: f32 = 6.0;
const TIP_MAX_WIDTH: f32 = 420.0;

const TIP: Id = Id::new("tip");

type Paragraph = <Renderer as text::Renderer>::Paragraph;

pub struct FitText {
    content: String,
    size: f32,
    font: Font,
    color: Option<Color>,
}

pub fn fit_text(content: impl Into<String>) -> FitText {
    FitText {
        // A line break would show a second line below the first.
        content: content.into().replace(['\n', '\r'], " "),
        size: 13.0,
        font: Font::DEFAULT,
        color: None,
    }
}

impl FitText {
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    fn line<'a>(&self, content: &'a str) -> text::Text<&'a str, Font> {
        text::Text {
            content,
            bounds: Size::INFINITE,
            size: Pixels(self.size),
            line_height: text::LineHeight::default(),
            font: self.font,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        }
    }
}

/// The longest start of `content` that fits together with "…", or `None` when
/// all of it fits. `width` measures a text.
fn shorten(content: &str, available: f32, mut width: impl FnMut(&str) -> f32) -> Option<String> {
    // Rounding must not shorten a text that has just enough room.
    if width(content) <= available + 0.5 {
        return None;
    }
    let ends: Vec<usize> = content.char_indices().map(|(at, _)| at).collect();
    let with_dots = |count: usize| {
        let end = ends.get(count).copied().unwrap_or(content.len());
        format!("{}…", content[..end].trim_end())
    };
    let (mut fits, mut too_long) = (0, ends.len());
    while fits + 1 < too_long {
        let middle = (fits + too_long) / 2;
        if width(&with_dots(middle)) <= available + 0.5 {
            fits = middle;
        } else {
            too_long = middle;
        }
    }
    Some(with_dots(fits))
}

#[derive(PartialEq)]
struct Measured {
    content: String,
    size: f32,
    font: Font,
    available: f32,
}

#[derive(Default)]
struct State {
    measured: Option<Measured>,
    line: paragraph::Plain<Paragraph>,
    shortened: bool,
    hovered_since: Option<Instant>,
    tip_open: bool,
}

impl<Message> Widget<Message, Theme, Renderer> for FitText {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let available = limits.max().width;
        let wanted = Measured {
            content: self.content.clone(),
            size: self.size,
            font: self.font,
            available,
        };
        if state.measured.as_ref() != Some(&wanted) {
            let short = shorten(&self.content, available, |part| {
                Paragraph::with_text(self.line(part)).min_width()
            });
            state.shortened = short.is_some();
            let shown = short.as_deref().unwrap_or(&self.content);
            state.line.update(self.line(shown));
            state.measured = Some(wanted);
        }
        let height = state.line.min_height();
        layout::Node::new(limits.resolve(
            Length::Fill,
            Length::Shrink,
            Size::new(state.line.min_width(), height),
        ))
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.content);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let pressed = matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)));
        if !matches!(
            event,
            Event::Mouse(_) | Event::Window(window::Event::RedrawRequested(_))
        ) {
            return;
        }
        let visible = layout.bounds().intersection(viewport);
        let hovered = state.shortened && visible.is_some_and(|bounds| cursor.is_over(bounds));
        if !hovered || pressed {
            state.hovered_since = None;
            if std::mem::take(&mut state.tip_open) {
                shell.invalidate_layout();
                shell.request_redraw();
            }
            return;
        }
        let now = Instant::now();
        let opens_at = *state.hovered_since.get_or_insert(now) + TIP_DELAY;
        if now < opens_at {
            shell.request_redraw_at(opens_at);
        } else if !state.tip_open {
            state.tip_open = true;
            shell.invalidate_layout();
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        renderer.fill_paragraph(
            state.line.raw(),
            layout.bounds().position(),
            self.color.unwrap_or(style.text_color),
            *viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_ref::<State>();
        state.tip_open.then(|| {
            overlay::Element::new(Box::new(Tip {
                content: &self.content,
                line: Paragraph::default(),
                beside: layout.bounds() + translation,
            }))
        })
    }
}

impl<'a, Message: 'a> From<FitText> for Element<'a, Message> {
    fn from(text: FitText) -> Self {
        Element::new(text)
    }
}

struct Tip<'a> {
    content: &'a str,
    line: Paragraph,
    beside: Rectangle,
}

/// Below `beside`, or above it when there is no room.
fn tip_position(beside: Rectangle, tip: Size, window: Size) -> Point {
    let x = beside.x.min(window.width - tip.width - 4.0).max(4.0);
    let below = beside.y + beside.height + TIP_GAP;
    let y = if below + tip.height <= window.height {
        below
    } else {
        (beside.y - TIP_GAP - tip.height).max(0.0)
    };
    Point::new(x, y)
}

impl<Message> overlay::Overlay<Message, Theme, Renderer> for Tip<'_> {
    fn operate(&mut self, layout: Layout<'_>, _renderer: &Renderer, operation: &mut dyn Operation) {
        operation.container(Some(&TIP), layout.bounds());
    }

    fn layout(&mut self, _renderer: &Renderer, window: Size) -> layout::Node {
        let width = TIP_MAX_WIDTH.min(window.width - 2.0 * TIP_PADDING - 8.0);
        self.line = Paragraph::with_text(text::Text {
            content: self.content,
            bounds: Size::new(width.max(1.0), f32::INFINITY),
            size: Pixels(TIP_TEXT_SIZE),
            line_height: text::LineHeight::default(),
            font: Font::DEFAULT,
            align_x: text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::WordOrGlyph,
        });
        let text = self.line.min_bounds();
        let tip = Size::new(
            text.width + 2.0 * TIP_PADDING,
            text.height + 2.0 * TIP_PADDING,
        );
        layout::Node::new(tip).move_to(tip_position(self.beside, tip, window))
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        use iced::advanced::Renderer as _;

        let bounds = layout.bounds();
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    color: TIP_BORDER,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                shadow: Shadow::default(),
                ..renderer::Quad::default()
            },
            Background::Color(TIP_BACKGROUND),
        );
        renderer.fill_paragraph(
            &self.line,
            bounds.position() + Vector::new(TIP_PADDING, TIP_PADDING),
            TIP_TEXT,
            bounds,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is one wide.
    fn width(text: &str) -> f32 {
        text.chars().count() as f32
    }

    #[test]
    fn text_is_only_shortened_when_it_does_not_fit() {
        assert_eq!(shorten("server", 6.0, width), None);
        assert_eq!(shorten("server", 5.0, width).unwrap(), "serv…");
        assert_eq!(shorten("пример-сервер", 5.0, width).unwrap(), "прим…");
        assert_eq!(shorten("web server", 5.0, width).unwrap(), "web…");
        assert_eq!(shorten("server", 0.0, width).unwrap(), "…");
        assert_eq!(shorten("", 0.0, width), None);
    }

    #[test]
    fn the_full_text_appears_inside_the_window() {
        let window = Size::new(300.0, 200.0);
        let tip = Size::new(100.0, 30.0);
        let at = |x, y| Rectangle::new(Point::new(x, y), Size::new(50.0, 20.0));
        assert_eq!(
            tip_position(at(20.0, 10.0), tip, window),
            Point::new(20.0, 36.0)
        );
        assert_eq!(
            tip_position(at(260.0, 170.0), tip, window),
            Point::new(196.0, 134.0)
        );
    }

    #[test]
    fn the_full_text_appears_after_resting_on_a_shortened_one() {
        let long = "a server with quite a long name";
        for (width, opens) in [(80.0, true), (400.0, false)] {
            let content = iced::widget::container(fit_text(long)).width(width);
            let mut ui: iced_test::Simulator<'_, ()> =
                iced_test::Simulator::with_size(iced::Settings::default(), [500.0, 200.0], content);
            let rest = |ui: &mut iced_test::Simulator<'_, ()>| {
                ui.simulate([Event::Window(
                    window::Event::RedrawRequested(Instant::now()),
                )]);
            };
            ui.point_at(Point::new(10.0, 5.0));
            rest(&mut ui);
            assert!(ui.find(TIP).is_err());
            std::thread::sleep(TIP_DELAY + Duration::from_millis(20));
            rest(&mut ui);
            assert_eq!(ui.find(TIP).is_ok(), opens, "{width}");
            ui.point_at(Point::new(10.0, 150.0));
            rest(&mut ui);
            assert!(ui.find(TIP).is_err());
        }
    }
}
