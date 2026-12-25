//! Built-in browser engine for Gema Terminal: URL security policy, local Chromium CDP
//! controller (screencast + DOM/console/network inspection), and HTTP Reader fallback.

pub mod cdp;
pub mod discovery;
pub mod fallback;
pub mod url_policy;

pub use cdp::{
    decode_jpeg_to_rgba, is_ignorable_cdp_event, run_cdp_browser_session, BrowserCommand,
    BrowserConsoleEntry, BrowserContextHit, BrowserCursor, BrowserDecodedFrame, BrowserEvent,
    BrowserMouseButton, BrowserNetworkError, BrowserPageSnapshot,
};
pub use discovery::find_chromium_binary;
pub use fallback::{fetch_fallback_page, FallbackPage};
pub use url_policy::{is_blocked_browser_scheme, normalize_browser_url};
