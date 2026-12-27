//! Takes the shortcuts of a window before anything inside it.
//!
//! Widgets do not know them: a text field would type the digit of `Alt+2`, and a
//! terminal or web page would get the keys as well.

use iced::keyboard;
use iced::mouse;
use iced::widget::canvas::{self, Action, Canvas, Geometry};
use iced::widget::stack;
use iced::{window, Element, Event, Length, Rectangle, Renderer, Theme};

use crate::input::match_window_shortcut;
use crate::state::Message;

struct ShortcutLayer {
    window: window::Id,
}

impl canvas::Program<Message> for ShortcutLayer {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: &Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            repeat,
            ..
        }) = event
        else {
            return None;
        };
        let shortcut =
            match_window_shortcut(key, *physical_key, *modifiers, cfg!(target_os = "macos"))?;
        if *repeat && !shortcut.repeats() {
            return Some(Action::capture());
        }
        Some(Action::publish(Message::WindowShortcut(self.window, shortcut)).and_capture())
    }

    fn draw(
        &self,
        _state: &(),
        _renderer: &Renderer,
        _theme: &Theme,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        Vec::new()
    }
}

/// Puts the shortcuts of `window` in front of `content`. With `passed_on` they go
/// to the content instead, for a remote desktop that has the keyboard.
pub fn with_window_shortcuts<'a>(
    content: Element<'a, Message>,
    window: window::Id,
    passed_on: bool,
) -> Element<'a, Message> {
    let layer = (!passed_on).then(|| {
        // Iced drops elements without a size. This one ignores the mouse, which
        // therefore still reaches what lies below.
        Canvas::new(ShortcutLayer { window })
            .width(Length::Fixed(1.0))
            .height(Length::Fixed(1.0))
    });
    stack![content].push(layer).into()
}
