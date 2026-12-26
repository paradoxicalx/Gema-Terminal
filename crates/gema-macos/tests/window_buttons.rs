//! Checks the window buttons of a real (hidden) macOS window.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    use std::ptr::NonNull;

    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSWindow, NSWindowButton, NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString};
    use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, WindowHandle};

    const BAR: f64 = 42.0;

    /// Distance from the top edge of the window to the middle of each button.
    fn middles(window: &NSWindow) -> Vec<f64> {
        [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ]
        .into_iter()
        .map(|kind| {
            let button = window.standardWindowButton(kind).expect("button");
            let rect = button.convertRect_toView(button.bounds(), None);
            window.frame().size.height - rect.origin.y - rect.size.height / 2.0
        })
        .collect()
    }

    let mtm = MainThreadMarker::new().expect("main thread");
    let _app = NSApplication::sharedApplication(mtm);
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0));
    // SAFETY: a plain window on the main thread; `Retained` owns it, so it must not
    // release itself when it closes.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    window.setTitlebarAppearsTransparent(true);

    let centred = |when: &str| {
        window.layoutIfNeeded();
        // Like an app that is idle: no event follows that would correct anything.
        NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
        let middles = middles(&window);
        println!("{when}: {middles:?}");
        assert!(
            middles.iter().all(|y| (y - BAR / 2.0).abs() <= 0.5),
            "{when}: {middles:?}"
        );
    };
    let before = middles(&window);
    println!("as macOS places them: {before:?}");
    assert!(before.iter().all(|y| *y < 18.0), "nothing to correct");

    let view = window.contentView().expect("content view");
    let raw = AppKitWindowHandle::new(NonNull::from(&*view).cast());
    // SAFETY: `view` outlives the handle.
    let handle = unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(raw)) };
    assert!(gema_macos::use_own_title_bar(handle, BAR));

    centred("at first");
    window.setContentSize(NSSize::new(1000.0, 700.0));
    centred("after growing");
    window.setContentSize(NSSize::new(500.0, 400.0));
    centred("after shrinking");
    window.setTitle(&NSString::from_str("Gema Terminal — Settings"));
    centred("after a new title");
    window.setStyleMask(style & !NSWindowStyleMask::Resizable);
    window.setStyleMask(style);
    centred("after a new style");
    window.orderFront(None);
    window.displayIfNeeded();
    centred("on screen");
}
