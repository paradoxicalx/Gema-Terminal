//! A row in a file list of the SFTP screen.
//!
//! Unlike a button it reacts when the mouse is pressed and not when it is
//! released, because pressing a file can also be the start of a drag.

use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{layout, renderer, Clipboard, Layout, Renderer as _, Shell, Widget};
use iced::{mouse, touch, Color, Element, Event, Length, Rectangle, Size};

pub struct FileRow<'a, Message> {
    pub content: Element<'a, Message>,
    pub background: Color,
    pub hovered_background: Color,
    pub on_press: Message,
    pub on_right_press: Message,
    /// Sent with `true` when the mouse enters the row and `false` when it leaves.
    pub on_hover: Option<fn(String, bool) -> Message>,
    pub path: String,
    /// Whether files are being dragged.
    pub dragging: bool,
}

#[derive(Default)]
struct State {
    is_hovered: bool,
}

impl<Message: Clone> Widget<Message, iced::Theme, iced::Renderer> for FileRow<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        let is_hovered = cursor.is_over(layout.bounds());
        if state.is_hovered != is_hovered {
            state.is_hovered = is_hovered;
            shell.request_redraw();
            if let Some(on_hover) = self.on_hover {
                shell.publish(on_hover(self.path.clone(), is_hovered));
            }
        }
        if !is_hovered || shell.is_event_captured() {
            return;
        }
        let message = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => &self.on_press,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => &self.on_right_press,
            _ => return,
        };
        shell.publish(message.clone());
        shell.capture_event();
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let color = if tree.state.downcast_ref::<State>().is_hovered {
            self.hovered_background
        } else {
            self.background
        };
        if color.a > 0.0 && bounds.intersects(viewport) {
            let quad = renderer::Quad {
                bounds,
                ..renderer::Quad::default()
            };
            renderer.fill_quad(quad, color);
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            mouse::Interaction::None
        } else if self.dragging {
            mouse::Interaction::Grabbing
        } else {
            mouse::Interaction::Pointer
        }
    }
}

impl<'a, Message: Clone + 'a> From<FileRow<'a, Message>> for Element<'a, Message> {
    fn from(row: FileRow<'a, Message>) -> Self {
        Element::new(row)
    }
}
