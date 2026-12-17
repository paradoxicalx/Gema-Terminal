//! Pure domain primitives, models, credential inheritance, quick-connect parser,
//! and strict host-key verification rules for Gema Terminal.
//!
//! This crate intentionally performs no I/O so it can be shared cleanly
//! across headless storage, protocol engines, and the native GUI.

pub mod ansi;
pub mod autocomplete;
pub mod credentials;
pub mod domain;
pub mod host_key;
pub mod metrics;
pub mod quick_connect;
pub mod snippets;

use thiserror::Error;

/// Dimensions of a terminal grid in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
}

impl TermSize {
    /// Creates a validated terminal size, rejecting zero dimensions.
    pub fn new(cols: u16, rows: u16) -> Result<Self, GemaError> {
        if cols == 0 || rows == 0 {
            return Err(GemaError::InvalidTerminalSize { cols, rows });
        }
        Ok(Self { cols, rows })
    }
}

impl Default for TermSize {
    fn default() -> Self {
        Self { cols: 80, rows: 24 }
    }
}

/// Events emitted by an active terminal session (PTY, SSH, or other protocols).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    Output(Vec<u8>),
    TitleChanged(String),
    Exited(Option<i32>),
    Error(String),
}

/// Outcome of a strict host-key verification check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyDecision {
    Accept,
    Reject,
}

/// Public host-key identity presented by a remote SSH server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyFingerprint {
    pub algorithm: String,
    pub sha256: String,
    pub key_base64: String,
}

/// Core error type shared across Gema backend and protocol crates.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GemaError {
    #[error("invalid terminal size: {cols}x{rows} (columns and rows must be > 0)")]
    InvalidTerminalSize { cols: u16, rows: u16 },

    #[error("validation error: {0}")]
    Validation(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("OS keychain is unavailable: {0}")]
    SecretsUnavailable(String),

    #[error("cryptography error: {0}")]
    Crypto(String),

    #[error("PTY error: {0}")]
    Pty(String),

    #[error("SSH error: {0}")]
    Ssh(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("I/O error: {0}")]
    Io(String),

    #[error("permission denied: {0}")]
    Permission(String),

    #[error("host key rejected for {host}:{port} ({fingerprint})")]
    HostKeyRejected {
        host: String,
        port: u16,
        fingerprint: String,
    },

    #[error("authentication failed: {0}")]
    AuthFailed(String),

    #[error("session channel is closed")]
    ChannelClosed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_size_default_is_80x24() {
        assert_eq!(TermSize::default(), TermSize { cols: 80, rows: 24 });
    }

    #[test]
    fn term_size_accepts_positive_dimensions() {
        let size = TermSize::new(120, 40).expect("positive dimensions should succeed");
        assert_eq!(size.cols, 120);
        assert_eq!(size.rows, 40);
    }

    #[test]
    fn term_size_rejects_zero_dimensions() {
        assert_eq!(
            TermSize::new(0, 24),
            Err(GemaError::InvalidTerminalSize { cols: 0, rows: 24 })
        );
        assert_eq!(
            TermSize::new(80, 0),
            Err(GemaError::InvalidTerminalSize { cols: 80, rows: 0 })
        );
        assert_eq!(
            TermSize::new(0, 0),
            Err(GemaError::InvalidTerminalSize { cols: 0, rows: 0 })
        );
    }

    #[test]
    fn error_messages_are_descriptive_and_redact_nothing_unneeded() {
        let size_err = GemaError::InvalidTerminalSize { cols: 0, rows: 10 };
        assert!(size_err.to_string().contains("0x10"));

        let host_err = GemaError::HostKeyRejected {
            host: "prod.example.com".to_string(),
            port: 2222,
            fingerprint: "SHA256:abc123".to_string(),
        };
        let msg = host_err.to_string();
        assert!(msg.contains("prod.example.com:2222"));
        assert!(msg.contains("SHA256:abc123"));

        assert_eq!(
            GemaError::ChannelClosed.to_string(),
            "session channel is closed"
        );
    }
}
