//! Strict OpenSSH-style host-key verification rules matching `Lintas-Terminal`.

use crate::domain::KnownHost;

/// Result of checking a presented server host key against stored trusted entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyCheck {
    Match,
    New {
        key_type: String,
        fingerprint: String,
    },
    Changed {
        key_type: String,
        fingerprint: String,
        old_fingerprint: String,
    },
}

/// Evaluates a server host key against all stored trusted entries for `(host, port)`.
///
/// Any known host presenting a fingerprint that matches **none** of its trusted keys
/// is always treated as [`HostKeyCheck::Changed`]—even if the server switched key types.
pub fn check_host_key(known: &[KnownHost], key_type: &str, fingerprint: &str) -> HostKeyCheck {
    if known.iter().any(|entry| entry.fingerprint == fingerprint) {
        return HostKeyCheck::Match;
    }

    if known.is_empty() {
        return HostKeyCheck::New {
            key_type: key_type.to_string(),
            fingerprint: fingerprint.to_string(),
        };
    }

    let previous = known
        .iter()
        .find(|entry| entry.key_type == key_type)
        .unwrap_or(&known[0]);

    HostKeyCheck::Changed {
        key_type: key_type.to_string(),
        fingerprint: fingerprint.to_string(),
        old_fingerprint: previous.fingerprint.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(key_type: &str, fingerprint: &str) -> KnownHost {
        KnownHost {
            id: "kh1".to_string(),
            host: "server.local".to_string(),
            port: 22,
            key_type: key_type.to_string(),
            fingerprint: fingerprint.to_string(),
            public_key: "AAAA".to_string(),
            added_at: String::new(),
        }
    }

    #[test]
    fn unknown_host_returns_new() {
        assert_eq!(
            check_host_key(&[], "ssh-ed25519", "SHA256:new"),
            HostKeyCheck::New {
                key_type: "ssh-ed25519".to_string(),
                fingerprint: "SHA256:new".to_string(),
            }
        );
    }

    #[test]
    fn matching_fingerprint_returns_match() {
        let entries = vec![
            known("ssh-rsa", "SHA256:rsa1"),
            known("ssh-ed25519", "SHA256:ed1"),
        ];
        assert_eq!(
            check_host_key(&entries, "ssh-ed25519", "SHA256:ed1"),
            HostKeyCheck::Match
        );
    }

    #[test]
    fn mismatched_fingerprint_always_returns_changed_even_on_different_key_type() {
        let entries = vec![known("ssh-ed25519", "SHA256:trusted")];
        assert_eq!(
            check_host_key(&entries, "ssh-rsa", "SHA256:attacker"),
            HostKeyCheck::Changed {
                key_type: "ssh-rsa".to_string(),
                fingerprint: "SHA256:attacker".to_string(),
                old_fingerprint: "SHA256:trusted".to_string(),
            }
        );
    }
}
