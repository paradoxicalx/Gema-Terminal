//! Arrangements that keep every button in view when there is little room.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

enum Arrangement {
    /// Header, body and footer. Only the body gives way, so it has to scroll.
    Dialog,
    /// Two groups at both ends of a line, or on two lines when they do not fit.
    Ends { spacing: f32 },
}

pub struct Frame<'a, Message> {
    children: Vec<Element<'a, Message>>,
    arrangement: Arrangement,
}

pub fn dialog_frame<'a, Message>(
    header: impl Into<Element<'a, Message>>,
    body: impl Into<Element<'a, Message>>,
    footer: impl Into<Element<'a, Message>>,
) -> Frame<'a, Message> {
    Frame {
        children: vec![header.into(), body.into(), footer.into()],
        arrangement: Arrangement::Dialog,
    }
}

pub fn ends_row<'a, Message>(
    left: impl Into<Element<'a, Message>>,
    right: impl Into<Element<'a, Message>>,
    spacing: f32,
) -> Frame<'a, Message> {
    Frame {
        children: vec![left.into(), right.into()],
        arrangement: Arrangement::Ends { spacing },
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Frame<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        let children = &mut self.children;
        let mut place = |index: usize, height: f32| {
            let limits = layout::Limits::new(Size::ZERO, Size::new(max.width, height.max(0.0)));
            children[index]
                .as_widget_mut()
                .layout(&mut tree.children[index], renderer, &limits)
        };
        match self.arrangement {
            Arrangement::Dialog => {
                let header = place(0, max.height);
                let top = header.size().height;
                let footer = place(2, max.height - top);
                let body = place(1, max.height - top - footer.size().height);
                let bottom = top + body.size().height;
                let height = bottom + footer.size().height;
                layout::Node::with_children(
                    Size::new(max.width, height),
                    vec![
                        header,
                        body.move_to(Point::new(0.0, top)),
                        footer.move_to(Point::new(0.0, bottom)),
                    ],
                )
            }
            Arrangement::Ends { spacing } => {
                let left = place(0, max.height);
                let right = place(1, max.height);
                let (a, b) = (left.size(), right.size());
                let one_line = a.width + spacing + b.width <= max.width;
                let (height, left_y, right_y) = if one_line {
                    let height = a.height.max(b.height);
                    (height, (height - a.height) / 2.0, (height - b.height) / 2.0)
                } else {
                    (a.height + spacing + b.height, 0.0, a.height + spacing)
                };
                let right_x = (max.width - b.width).max(0.0);
                layout::Node::with_children(
                    Size::new(max.width, height),
                    vec![
                        left.move_to(Point::new(0.0, left_y)),
                        right.move_to(Point::new(right_x, right_y)),
                    ],
                )
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, tree), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(tree, layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        for ((child, tree), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, tree), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for ((child, tree), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            child
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Frame<'a, Message>> for Element<'a, Message> {
    fn from(frame: Frame<'a, Message>) -> Self {
        Element::new(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::widget::Id;
    use iced::widget::{container, space};

    fn block(id: &'static str, width: f32, height: f32) -> Element<'static, ()> {
        container(space::horizontal())
            .id(Id::new(id))
            .width(width)
            .height(height)
            .into()
    }

    fn bounds(ui: &mut iced_test::Simulator<'_, ()>, id: &'static str) -> Rectangle {
        ui.find(Id::new(id)).expect(id).bounds()
    }

    #[test]
    fn a_long_dialog_keeps_its_buttons() {
        for (body, body_height) in [(1000.0, 200.0), (120.0, 120.0)] {
            let frame = dialog_frame(
                block("header", 50.0, 40.0),
                container(block("inner", 50.0, body)).id(Id::new("body")),
                block("footer", 50.0, 60.0),
            );
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), [400.0, 300.0], frame);
            assert_eq!(bounds(&mut ui, "body").height, body_height);
            let footer = bounds(&mut ui, "footer");
            assert_eq!((footer.y, footer.height), (40.0 + body_height, 60.0));
        }
    }

    #[test]
    fn groups_take_two_lines_only_when_they_do_not_fit() {
        for (width, right) in [(310.0, (210.0, 0.0)), (250.0, (150.0, 40.0))] {
            let frame = ends_row(
                block("left", 200.0, 30.0),
                block("right", 100.0, 30.0),
                10.0,
            );
            let mut ui =
                iced_test::Simulator::with_size(iced::Settings::default(), [width, 300.0], frame);
            let left = bounds(&mut ui, "left");
            assert_eq!((left.x, left.y), (0.0, 0.0));
            let shown = bounds(&mut ui, "right");
            assert_eq!((shown.x, shown.y), right);
        }
    }
}
