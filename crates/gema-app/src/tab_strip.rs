//! The tabs in the title bar. They get narrower when there are many, and scroll
//! once they would be too narrow to read. The active tab always comes into view,
//! and a button at the end lists the tabs that are not.

use iced::advanced::widget::{tree, Id, Operation, Tree};
use iced::advanced::{layout, mouse, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

pub const TAB_WIDTH: f32 = 185.0;
pub const MIN_TAB_WIDTH: f32 = 120.0;
const SPACING: f32 = 6.0;
/// The button that lists the hidden tabs.
const MORE_WIDTH: f32 = 28.0;

type OnMore<'a, Message> = Box<dyn Fn(Vec<usize>, Rectangle) -> Message + 'a>;

pub struct TabStrip<'a, Message> {
    id: Id,
    /// The tabs, and the button for the hidden ones as the last.
    children: Vec<Element<'a, Message>>,
    on_more: OnMore<'a, Message>,
    active: Option<usize>,
    height: f32,
    /// Width left free for what follows in the same row.
    reserved: f32,
}

impl<'a, Message> TabStrip<'a, Message> {
    /// Pressing `more` sends what `on_more` makes of the hidden tabs and the
    /// place of the button. The message of the button itself is not sent.
    pub fn new(
        id: Id,
        mut tabs: Vec<Element<'a, Message>>,
        more: Element<'a, Message>,
        on_more: impl Fn(Vec<usize>, Rectangle) -> Message + 'a,
        active: Option<usize>,
        height: f32,
        reserved: f32,
    ) -> Self {
        tabs.push(more);
        Self {
            id,
            children: tabs,
            on_more: Box::new(on_more),
            active,
            height,
            reserved,
        }
    }

    fn count(&self) -> usize {
        self.children.len() - 1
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
    /// How far the tabs are scrolled. They are shown at the nearest whole tab.
    offset: f32,
    shown: Option<Shown>,
    /// Whether there are hidden tabs, and with them the button.
    more: bool,
}

/// The part of the strip that shows tabs.
fn tabs_area(bounds: Rectangle, more: bool) -> Rectangle {
    let button = if more { MORE_WIDTH + SPACING } else { 0.0 };
    Rectangle {
        width: (bounds.width - button).max(0.0),
        ..bounds
    }
}

/// The tabs that are not completely in view.
fn hidden_tabs(tabs: impl Iterator<Item = Rectangle>, area: Rectangle) -> Vec<usize> {
    tabs.enumerate()
        .filter(|(_, tab)| tab.x < area.x - 0.5 || tab.x + tab.width > area.x + area.width + 0.5)
        .map(|(index, _)| index)
        .collect()
}

fn tab_width(available: f32, count: usize) -> f32 {
    let gaps = SPACING * count.saturating_sub(1) as f32;
    ((available - gaps) / count.max(1) as f32).clamp(MIN_TAB_WIDTH, TAB_WIDTH)
}

/// The width of a tab when only some of them fit: whole ones fill the view.
fn tab_width_when_scrolled(view: f32) -> f32 {
    let fit = ((view + SPACING) / (MIN_TAB_WIDTH + SPACING))
        .floor()
        .max(1.0);
    (view - SPACING * (fit - 1.0)) / fit
}

fn content_width(tab: f32, count: usize) -> f32 {
    tab * count as f32 + SPACING * count.saturating_sub(1) as f32
}

/// The offset closest to `offset` that shows the tab from `start` to `end`.
fn reveal(offset: f32, start: f32, end: f32, view: f32) -> f32 {
    offset.max(end - view).min(start)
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
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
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
        let count = self.count();
        let available = (limits.max().width - self.reserved).max(0.0);
        let mut tab = tab_width(available, count);
        let more = content_width(tab, count) > available + 0.5;
        let strip_width = content_width(tab, count).min(available);
        let bounds = Rectangle::with_size(Size::new(strip_width, self.height));
        let width = tabs_area(bounds, more).width;
        if more {
            tab = tab_width_when_scrolled(width);
        }
        let content = content_width(tab, count);

        let state = tree.state.downcast_mut::<State>();
        state.more = more;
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
        let step = tab + SPACING;
        let offset = (state.offset / step).round() * step;

        let tab_limits = layout::Limits::new(Size::ZERO, Size::new(tab, self.height));
        let more_limits = layout::Limits::new(Size::ZERO, Size::new(MORE_WIDTH, self.height));
        let nodes = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .enumerate()
            .map(|(index, (element, tree))| {
                let (limits, x) = if index < count {
                    (&tab_limits, index as f32 * (tab + SPACING) - offset)
                } else {
                    (&more_limits, width + SPACING)
                };
                let node = element.as_widget_mut().layout(tree, renderer, limits);
                let y = (self.height - node.size().height) / 2.0;
                node.move_to(Point::new(x, y))
            })
            .collect();
        layout::Node::with_children(bounds.size(), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let more = tree.state.downcast_ref::<State>().more;
        let shown = self.count() + usize::from(more);
        operation.container(Some(&self.id), tabs_area(layout.bounds(), more));
        operation.traverse(&mut |operation| {
            for ((tab, tree), layout) in self.children[..shown]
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
        let more = tree.state.downcast_ref::<State>().more;
        let area = tabs_area(bounds, more);
        let count = self.count();
        if let Some(button_layout) = layout.children().last().filter(|_| more) {
            let mut pressed = Vec::new();
            let mut button_shell = Shell::new(&mut pressed);
            self.children[count].as_widget_mut().update(
                &mut tree.children[count],
                event,
                button_layout,
                cursor,
                renderer,
                clipboard,
                &mut button_shell,
                viewport,
            );
            let on_more = &self.on_more;
            shell.merge(button_shell, |_| {
                let tabs = layout.children().take(count).map(|tab| tab.bounds());
                on_more(hidden_tabs(tabs, area), button_layout.bounds())
            });
        }
        let Some(viewport) = area.intersection(viewport) else {
            return;
        };
        let inside = cursor_inside(cursor, area);
        for ((tab, tree), layout) in self.children[..count]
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
        let tab = layout
            .children()
            .next()
            .map_or(TAB_WIDTH, |tab| tab.bounds().width);
        let step = tab + SPACING;
        let (x, y) = match *delta {
            mouse::ScrollDelta::Lines { x, y } => (x * step, y * step),
            mouse::ScrollDelta::Pixels { x, y } => (x, y),
        };
        // An ordinary wheel only turns up and down.
        let movement = if x.abs() > y.abs() { x } else { y };
        let furthest = (content_width(tab, count) - area.width).max(0.0);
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
        let more = tree.state.downcast_ref::<State>().more;
        let inside = cursor_inside(cursor, tabs_area(layout.bounds(), more));
        let count = self.count();
        self.children[..count + usize::from(more)]
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .enumerate()
            .map(|(index, ((tab, tree), layout))| {
                let cursor = if index < count { inside } else { cursor };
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
        let more = tree.state.downcast_ref::<State>().more;
        let area = tabs_area(bounds, more);
        let count = self.count();
        if let Some(layout) = layout.children().last().filter(|_| more) {
            self.children[count].as_widget().draw(
                &tree.children[count],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        }
        let Some(clip) = area.intersection(viewport) else {
            return;
        };
        let cursor = cursor_inside(cursor, area);
        renderer.with_layer(clip, |renderer| {
            for ((tab, tree), layout) in self.children[..count]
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
        let more = tree.state.downcast_ref::<State>().more;
        let shown = self.count() + usize::from(more);
        overlay::from_children(
            &mut self.children[..shown],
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
        assert_eq!(reveal(50.0, 126.0, 246.0, 300.0), 50.0);
        // To the right and to the left.
        assert_eq!(reveal(0.0, 504.0, 624.0, 300.0), 324.0);
        assert_eq!(reveal(400.0, 126.0, 246.0, 300.0), 126.0);
    }

    #[test]
    fn whole_tabs_fill_the_view_when_some_are_hidden() {
        for view in [100.0, 130.0, 260.0, 300.0, 555.0, 1200.0] {
            let tab = tab_width_when_scrolled(view);
            let fit = ((view + SPACING) / (tab + SPACING)).round();
            assert!((content_width(tab, fit as usize) - view).abs() < 0.01);
            assert!(tab >= MIN_TAB_WIDTH.min(view), "{tab} in {view}");
        }
    }
}
