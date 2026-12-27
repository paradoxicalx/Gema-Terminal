//! Installs a verified package in the way of this system.

#[cfg(not(windows))]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use linux::{can_install, install};
#[cfg(windows)]
pub use windows::{can_install, install};

/// Where the Debian package puts the app; also what is started after an update.
pub const INSTALLED_BINARY: &str = "/usr/bin/gema-terminal";

/// Whether [`install`] only starts the setup program. It waits until the app has
/// quit, because Windows cannot replace a running program.
pub const QUITS_TO_INSTALL: bool = cfg!(windows);
