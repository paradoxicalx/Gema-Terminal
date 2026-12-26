//! Headless remote-desktop session adapters (VNC first).
//!
//! The UI layer consumes [`RemoteEvent`]s, keeps a [`Framebuffer`] up to date
//! and sends [`RemoteInput`]s back. Nothing here logs pixels, keystrokes or
//! credentials.

mod cursor;
pub mod framebuffer;
mod pacer;
pub mod rdp;
pub mod vnc;

pub use cursor::CursorShape;
pub use framebuffer::{Framebuffer, Rect};
pub use rdp::{CertificateCheck, RdpCertificate, RdpConfig, RdpConnectError, RdpSession};
pub use vnc::{PasswordFuture, PasswordPrompt, VncAuth, VncConfig, VncConnectError, VncSession};

/// Something the remote side asked the client to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteEvent {
    /// The remote desktop now has this size; the framebuffer must be recreated.
    Resize {
        width: u16,
        height: u16,
    },
    /// New pixels for `rect`, tightly packed RGBA (`rect.width * rect.height * 4` bytes).
    Frame {
        rect: Rect,
        rgba: Vec<u8>,
    },
    /// Copy the pixels at `src` to `dst` within the existing framebuffer.
    Copy {
        dst: Rect,
        src: Rect,
    },
    /// Remote clipboard text. Untrusted: the UI must opt in before using it.
    Clipboard(String),
    /// The pointer's shape, to be drawn locally; the server leaves it out of the
    /// picture. `None` when it is hidden or unusable: show the normal pointer.
    Cursor(Option<CursorShape>),
    Bell,
    /// The session ended. `Some(reason)` when it ended because of an error.
    Disconnected(Option<String>),
}

/// Input forwarded from the UI to the remote desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteInput {
    /// X11 keysym press or release.
    Key {
        keysym: u32,
        down: bool,
    },
    /// Pointer position in remote pixels and RFB button mask (bit 0 = left).
    Pointer {
        x: u16,
        y: u16,
        buttons: u8,
    },
    Clipboard(String),
    /// Ask the server to resize the desktop to this size (needs server support).
    Resize {
        width: u16,
        height: u16,
    },
    /// Ask for a full, non-incremental repaint.
    Refresh,
}
