//! The few AppKit calls that Iced has no option for. Empty on other systems.
#![cfg(target_os = "macos")]

use std::cell::Cell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSButton, NSView, NSViewFrameDidChangeNotification, NSWindow, NSWindowButton,
    NSWindowDidExitFullScreenNotification, NSWindowDidResizeNotification, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSNotification, NSNotificationCenter, NSPoint, NSRunLoop, NSRunLoopCommonModes,
};
use raw_window_handle::{RawWindowHandle, WindowHandle};

/// Prepares a window whose content fills the title bar for a bar of its own, which is
/// `bar_height` points high: keeps the close, minimize and zoom buttons vertically
/// centred in it, and stops macOS from moving the window when something in the bar,
/// such as a tab, is dragged. The bar has to start window drags itself. Call this
/// once per window.
///
/// Returns `false` if the window has no such buttons or if this is not the main
/// thread; the window then stays as it is.
pub fn use_own_title_bar(handle: WindowHandle<'_>, bar_height: f64) -> bool {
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
    window.setMovable(false);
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
    let busy = Rc::new(Cell::new(false));
    let layout = {
        let busy = busy.clone();
        move || {
            busy.set(true);
            if let Some(window) = weak.load() {
                if let Some(title_bar) = TitleBar::of(&window) {
                    title_bar.layout(&window, bar_height);
                }
            }
            busy.set(false);
        }
    };
    let planned = Rc::new(Cell::new(false));
    let later = {
        let (planned, layout) = (planned.clone(), layout.clone());
        RcBlock::new(move || {
            planned.set(false);
            layout();
        })
    };
    let again = RcBlock::new(move |_: NonNull<NSNotification>| {
        // Moving a view here sends the same notification again.
        if busy.get() {
            return;
        }
        layout();
        // A new title moves the zoom button once more after its notification, without
        // telling anyone. So look again when macOS is done, even if no event follows.
        if !planned.replace(true) {
            // SAFETY: the block is only used on the main thread, which is this one.
            unsafe {
                NSRunLoop::mainRunLoop()
                    .performInModes_block(&NSArray::from_slice(&[NSRunLoopCommonModes]), &later);
            }
        }
    });
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: AppKit sends these notifications on the main thread, and without a queue
    // the block runs right there. It holds the window weakly, so it does nothing once
    // the window is gone.
    unsafe {
        for name in [
            NSWindowDidResizeNotification,
            NSWindowDidExitFullScreenNotification,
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
