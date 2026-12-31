//! The tabs in the title bar. They get narrower when there are many, and scroll
//! once they would be too narrow to read. The active tab always comes into view.

use iced::advanced::widget::{tree, Id, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

pub const TAB_WIDTH: f32 = 185.0;
pub const MIN_TAB_WIDTH: f32 = 120.0;
const SPACING: f32 = 6.0;
/// How much of the next tab shows beside the active one, as a sign of more tabs.
const PEEK: f32 = 24.0;
const WHEEL_STEP: f32 = 60.0;

pub struct TabStrip<'a, Message> {
    id: Id,
    tabs: Vec<Element<'a, Message>>,
    active: Option<usize>,
    height: f32,
    /// Width left free for what follows in the same row.
    reserved: f32,
}

impl<'a, Message> TabStrip<'a, Message> {
    pub fn new(
        id: Id,
        tabs: Vec<Element<'a, Message>>,
        active: Option<usize>,
        height: f32,
        reserved: f32,
    ) -> Self {
        Self {
            id,
            tabs,
            active,
            height,
            reserved,
        }
    }
}

/// What the view was scrolled for. Scrolling by hand holds until this changes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown {
    active: Option<usize>,
    count: usize,
    width: f32,
}

#[derive(Debug, Default)]
struct State {
    offset: f32,
    shown: Option<Shown>,
}

fn tab_width(available: f32, count: usize) -> f32 {
    let gaps = SPACING * count.saturating_sub(1) as f32;
    ((available - gaps) / count.max(1) as f32).clamp(MIN_TAB_WIDTH, TAB_WIDTH)
}

fn content_width(tab: f32, count: usize) -> f32 {
    tab * count as f32 + SPACING * count.saturating_sub(1) as f32
}

/// The offset closest to `offset` that shows the tab from `start` to `end`.
fn reveal(offset: f32, start: f32, end: f32, view: f32) -> f32 {
    let peek = PEEK.min((view - (end - start)).max(0.0) / 2.0);
    // The start of a tab counts more than its end when the view is too small.
    offset.max(end + peek - view).min(start - peek)
}

/// A pointer beside the strip must not reach the tabs that are scrolled away.
fn cursor_inside(cursor: mouse::Cursor, bounds: Rectangle) -> mouse::Cursor {
    if cursor.is_over(bounds) {
        cursor
    } else {
        cursor.levitate()
    }
}

impl<Message> Widget<Message, Theme, Renderer> for TabStrip<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.tabs.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.tabs);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let count = self.tabs.len();
        let available = (limits.max().width - self.reserved).max(0.0);
        let tab = tab_width(available, count);
        let content = content_width(tab, count);
        let width = content.min(available);

        let state = tree.state.downcast_mut::<State>();
        let shown = Shown {
            active: self.active,
            count,
            width,
        };
        if state.shown != Some(shown) {
            state.shown = Some(shown);
            if let Some(active) = self.active {
                let start = active as f32 * (tab + SPACING);
                state.offset = reveal(state.offset, start, start + tab, width);
            }
        }
        state.offset = state.offset.clamp(0.0, (content - width).max(0.0));
        let offset = state.offset;

        let limits = layout::Limits::new(Size::ZERO, Size::new(tab, self.height));
        let nodes = self
            .tabs
            .iter_mut()
            .zip(&mut tree.children)
            .enumerate()
            .map(|(index, (element, tree))| {
                let node = element.as_widget_mut().layout(tree, renderer, &limits);
                let y = (self.height - node.size().height) / 2.0;
                node.move_to(Point::new(index as f32 * (tab + SPACING) - offset, y))
            })
            .collect();
        layout::Node::with_children(Size::new(width, self.height), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(Some(&self.id), layout.bounds());
        operation.traverse(&mut |operation| {
            for ((tab, tree), layout) in self
                .tabs
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                tab.as_widget_mut()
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
        let bounds = layout.bounds();
        let Some(viewport) = bounds.intersection(viewport) else {
            return;
        };
        let inside = cursor_inside(cursor, bounds);
        for ((tab, tree), layout) in self
            .tabs
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            tab.as_widget_mut().update(
                tree, event, layout, inside, renderer, clipboard, shell, &viewport,
            );
        }
        if shell.is_event_captured() || !cursor.is_over(bounds) {
            return;
        }
        let Event::Mouse(mouse::Event::WheelScrolled { delta }) = event else {
            return;
        };
        let (x, y) = match *delta {
            mouse::ScrollDelta::Lines { x, y } => (x * WHEEL_STEP, y * WHEEL_STEP),
            mouse::ScrollDelta::Pixels { x, y } => (x, y),
        };
        // An ordinary wheel only turns up and down.
        let movement = if x.abs() > y.abs() { x } else { y };
        let count = self.tabs.len();
        let tab = layout
            .children()
            .next()
            .map_or(TAB_WIDTH, |tab| tab.bounds().width);
        let furthest = (content_width(tab, count) - bounds.width).max(0.0);
        let state = tree.state.downcast_mut::<State>();
        let offset = (state.offset - movement).clamp(0.0, furthest);
        if offset != state.offset {
            state.offset = offset;
            shell.capture_event();
            shell.invalidate_layout();
            shell.request_redraw();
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
        let cursor = cursor_inside(cursor, layout.bounds());
        self.tabs
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((tab, tree), layout)| {
                tab.as_widget()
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
        use iced::advanced::Renderer as _;

        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let cursor = cursor_inside(cursor, bounds);
        renderer.with_layer(clip, |renderer| {
            for ((tab, tree), layout) in self
                .tabs
                .iter()
                .zip(&tree.children)
                .zip(layout.children())
                .filter(|(_, layout)| layout.bounds().intersects(&clip))
            {
                tab.as_widget()
                    .draw(tree, renderer, theme, style, layout, cursor, &clip);
            }
        });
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
            &mut self.tabs,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<TabStrip<'a, Message>> for Element<'a, Message> {
    fn from(strip: TabStrip<'a, Message>) -> Self {
        Element::new(strip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_shrink_to_a_readable_width_and_no_further() {
        assert_eq!(tab_width(1000.0, 1), TAB_WIDTH);
        assert_eq!(tab_width(1000.0, 5), TAB_WIDTH);
        let seven = tab_width(1000.0, 7);
        assert!((content_width(seven, 7) - 1000.0).abs() < 0.01);
        assert_eq!(tab_width(1000.0, 30), MIN_TAB_WIDTH);
        assert_eq!(tab_width(0.0, 0), MIN_TAB_WIDTH);
        assert_eq!(content_width(MIN_TAB_WIDTH, 0), 0.0);
    }

    #[test]
    fn the_view_moves_only_as_far_as_needed() {
        // In view already, with a part of both neighbours.
        assert_eq!(reveal(50.0, 126.0, 246.0, 300.0), 50.0);
        // To the right, to the left, and in a view smaller than a tab.
        assert_eq!(reveal(0.0, 504.0, 624.0, 300.0), 348.0);
        assert_eq!(reveal(400.0, 126.0, 246.0, 300.0), 102.0);
        assert_eq!(reveal(0.0, 126.0, 246.0, 60.0), 126.0);
    }
}
