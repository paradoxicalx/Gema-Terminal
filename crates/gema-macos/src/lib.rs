//! The few AppKit calls that Iced has no option for. Empty on other systems.
#![cfg(target_os = "macos")]

use std::cell::Cell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSButton, NSView, NSViewFrameDidChangeNotification, NSWindow, NSWindowButton,
    NSWindowDidExitFullScreenNotification, NSWindowDidResizeNotification,
    NSWindowDidUpdateNotification, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint};
use raw_window_handle::{RawWindowHandle, WindowHandle};

/// Keeps the close, minimize and zoom buttons vertically centred in a bar of
/// `bar_height` points at the top of the window. Call it once per window.
///
/// Returns `false` if the window has no such buttons or if this is not the main
/// thread; the buttons then stay where macOS puts them.
pub fn center_window_buttons(handle: WindowHandle<'_>, bar_height: f64) -> bool {
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return false;
    };
    if MainThreadMarker::new().is_none() {
        return false;
    }
    // SAFETY: a `WindowHandle` borrows a live window, so `ns_view` points to a valid
    // NSView during this call, and views may be used because this is the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    let Some(window) = view.window() else {
        return false;
    };
    let Some(title_bar) = TitleBar::of(&window) else {
        return false;
    };
    title_bar.layout(&window, bar_height);
    keep_centred(&window, &title_bar, bar_height);
    true
}

struct TitleBar {
    /// Clips the buttons, so it has to be as high as the bar.
    container: Retained<NSView>,
    buttons: Vec<Retained<NSButton>>,
}

impl TitleBar {
    fn of(window: &NSWindow) -> Option<Self> {
        let buttons = [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ]
        .into_iter()
        .map(|kind| window.standardWindowButton(kind))
        .collect::<Option<Vec<_>>>()?;
        // SAFETY: called on the main thread; the parents are retained by the result.
        let container = unsafe { buttons[0].superview()?.superview()? };
        Some(Self { container, buttons })
    }

    fn layout(&self, window: &NSWindow, bar_height: f64) {
        // In full screen macOS shows the buttons in a separate bar of its own.
        if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return;
        }
        let window_height = window.frame().size.height;
        let mut frame = self.container.frame();
        frame.origin.y = window_height - bar_height;
        frame.size.height = bar_height;
        if self.container.frame() != frame {
            self.container.setFrame(frame);
        }
        let centre = NSPoint::new(0.0, window_height - bar_height / 2.0);
        for button in &self.buttons {
            // SAFETY: called on the main thread; the parent is retained while used.
            let Some(parent) = (unsafe { button.superview() }) else {
                continue;
            };
            let mut origin = button.frame().origin;
            origin.y =
                parent.convertPoint_fromView(centre, None).y - button.frame().size.height / 2.0;
            if button.frame().origin != origin {
                button.setFrameOrigin(origin);
            }
        }
    }
}

/// macOS puts the buttons back when the window or its title changes. This moves
/// them again before the next frame is drawn, so they do not flicker.
fn keep_centred(window: &NSWindow, title_bar: &TitleBar, bar_height: f64) {
    let weak = Weak::new(window);
    let busy = Cell::new(false);
    let moved_meanwhile = Cell::new(false);
    let again = RcBlock::new(move |_: NonNull<NSNotification>| {
        // Moving one button sends this notification again, and macOS may then put
        // another one back. The limit keeps the two from taking turns forever.
        if busy.replace(true) {
            moved_meanwhile.set(true);
            return;
        }
        if let Some(window) = weak.load() {
            for _ in 0..4 {
                moved_meanwhile.set(false);
                if let Some(title_bar) = TitleBar::of(&window) {
                    title_bar.layout(&window, bar_height);
                }
                if !moved_meanwhile.get() {
                    break;
                }
            }
        }
        busy.set(false);
    });
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: AppKit sends these notifications on the main thread, and without a queue
    // the block runs right there. It holds the window weakly, so it does nothing once
    // the window is gone.
    unsafe {
        for name in [
            NSWindowDidResizeNotification,
            NSWindowDidExitFullScreenNotification,
            // Sent after every event: catches a move that sent nothing.
            NSWindowDidUpdateNotification,
        ] {
            center.addObserverForName_object_queue_usingBlock(
                Some(name),
                Some(window),
                None,
                &again,
            );
        }
        let buttons = title_bar.buttons.iter().map(|button| -> &NSView { button });
        for view in buttons.chain([&*title_bar.container]) {
            view.setPostsFrameChangedNotifications(true);
            center.addObserverForName_object_queue_usingBlock(
                Some(NSViewFrameDidChangeNotification),
                Some(view),
                None,
                &again,
            );
        }
    }
}
