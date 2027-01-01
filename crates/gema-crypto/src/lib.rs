//! SSH key generation and private-key inspection for Gema Terminal.
//!
//! Secret key material and passphrases are wrapped in [`Zeroizing`] and
//! excluded from `Debug` output and logs.

pub mod export_crypto;
pub mod external_import;
pub mod sync_crypto;

pub use export_crypto::{
    derive_key, fingerprint_sha256_from_base64, new_kdf, open_value, seal_value, KdfParams,
};
pub use external_import::{decrypt_tabby_vault, xsalsa20poly1305_open_easy};

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use gema_core::domain::KeyType;
use gema_core::GemaError;
use russh::keys::key::safe_rng;
use russh::keys::ssh_key::certificate::CertType;
use russh::keys::ssh_key::LineEnding;
use russh::keys::{
    decode_secret_key, Algorithm, Certificate, EcdsaCurve, Error as KeyError, HashAlg, PrivateKey,
    PublicKey,
};
use zeroize::Zeroizing;

/// Newly generated SSH keypair ready to be stored in the OS keychain and Vault.
#[derive(Clone)]
pub struct GeneratedKeyPair {
    pub key_type: KeyType,
    pub private_key_pem: Zeroizing<String>,
    pub public_key_openssh: String,
    pub fingerprint_sha256: String,
    pub encrypted: bool,
}

impl fmt::Debug for GeneratedKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedKeyPair")
            .field("key_type", &self.key_type)
            .field("private_key_pem", &"[REDACTED]")
            .field("public_key_openssh", &self.public_key_openssh)
            .field("fingerprint_sha256", &self.fingerprint_sha256)
            .field("encrypted", &self.encrypted)
            .finish()
    }
}

/// Public metadata extracted from a valid private key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInspection {
    pub key_type: KeyType,
    pub public_key_openssh: String,
    pub fingerprint_sha256: String,
    pub encrypted: bool,
}

/// Outcome of inspecting an imported or pasted private key PEM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectOutcome {
    Ready(KeyInspection),
    NeedsPassphrase,
    Invalid(String),
}

/// Generates a new OpenSSH-formatted keypair for software key types (`ed25519`, `ecdsa`, `rsa`).
pub fn generate_ssh_key(
    key_type: KeyType,
    comment: &str,
    passphrase: Option<&str>,
) -> Result<GeneratedKeyPair, GemaError> {
    let algorithm = match key_type {
        KeyType::Ed25519 => Algorithm::Ed25519,
        KeyType::Ecdsa => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        KeyType::Rsa => Algorithm::Rsa { hash: None },
        KeyType::Ed25519Sk | KeyType::EcdsaSk => {
            return Err(GemaError::Validation(format!(
                "cannot locally generate hardware FIDO2 key type '{}'",
                key_type.as_str()
            )));
        }
    };

    let mut rng = safe_rng();
    let mut private_key = PrivateKey::random(&mut rng, algorithm)
        .map_err(|err| GemaError::Crypto(format!("failed to generate SSH key: {err}")))?;

    if !comment.trim().is_empty() {
        private_key.set_comment(comment.trim());
    }

    let public_key_openssh = private_key
        .public_key()
        .to_openssh()
        .map_err(|err| GemaError::Crypto(format!("failed to format public key: {err}")))?;
    let fingerprint_sha256 = private_key
        .public_key()
        .fingerprint(HashAlg::Sha256)
        .to_string();

    let non_empty_passphrase = passphrase.filter(|p| !p.is_empty());
    let encrypted = non_empty_passphrase.is_some();
    let export_key = if let Some(pass) = non_empty_passphrase {
        private_key
            .encrypt(&mut rng, pass)
            .map_err(|err| GemaError::Crypto(format!("failed to encrypt private key: {err}")))?
    } else {
        private_key
    };

    let pem = export_key
        .to_openssh(LineEnding::LF)
        .map_err(|err| GemaError::Crypto(format!("failed to encode OpenSSH private key: {err}")))?
        .to_string();

    Ok(GeneratedKeyPair {
        key_type,
        private_key_pem: Zeroizing::new(pem),
        public_key_openssh,
        fingerprint_sha256,
        encrypted,
    })
}

/// Checks that `certificate` (the content of a `*-cert.pub` file) lets the owner of
/// `public_key` log in. Whether a server trusts its authority is not known here.
pub fn check_certificate(certificate: &str, public_key: &str) -> Result<(), String> {
    let certificate = Certificate::from_openssh(certificate.trim())
        .map_err(|err| format!("This is not an OpenSSH certificate ({err})"))?;
    let public_key = PublicKey::from_openssh(public_key.trim())
        .map_err(|err| format!("The public key cannot be read ({err})"))?;
    if certificate.public_key() != public_key.key_data() {
        return Err("This certificate belongs to another key".to_string());
    }
    if certificate.cert_type() != CertType::User {
        return Err("This certificate is for a server, not for a user".to_string());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    if now.is_ok_and(|now| certificate.valid_before() <= now.as_secs()) {
        return Err("This certificate has expired".to_string());
    }
    Ok(())
}

/// Inspects a private key PEM/PPK string without emitting secret material.
pub fn inspect_private_key(pem: &str, passphrase: Option<&str>) -> InspectOutcome {
    let trimmed = pem.trim();
    if trimmed.is_empty() {
        return InspectOutcome::Invalid("private key is empty".to_string());
    }

    match decode_secret_key(trimmed, None) {
        Ok(key) => build_inspection(&key, false),
        Err(KeyError::KeyIsEncrypted) => {
            let Some(pass) = passphrase.filter(|p| !p.is_empty()) else {
                return InspectOutcome::NeedsPassphrase;
            };
            match decode_secret_key(trimmed, Some(pass)) {
                Ok(key) => build_inspection(&key, true),
                Err(_) => InspectOutcome::NeedsPassphrase,
            }
        }
        Err(err) => {
            if let Some(pass) = passphrase.filter(|p| !p.is_empty()) {
                if let Ok(key) = decode_secret_key(trimmed, Some(pass)) {
                    return build_inspection(&key, true);
                }
            }
            InspectOutcome::Invalid(err.to_string())
        }
    }
}

fn build_inspection(key: &PrivateKey, encrypted: bool) -> InspectOutcome {
    let Some(key_type) = map_algorithm(key.algorithm()) else {
        return InspectOutcome::Invalid(format!(
            "unsupported key algorithm: {}",
            key.algorithm().as_str()
        ));
    };

    let Ok(public_key_openssh) = key.public_key().to_openssh() else {
        return InspectOutcome::Invalid("failed to encode public key".to_string());
    };
    let fingerprint_sha256 = key.public_key().fingerprint(HashAlg::Sha256).to_string();

    InspectOutcome::Ready(KeyInspection {
        key_type,
        public_key_openssh,
        fingerprint_sha256,
        encrypted,
    })
}

fn map_algorithm(alg: Algorithm) -> Option<KeyType> {
    match alg {
        Algorithm::Ed25519 => Some(KeyType::Ed25519),
        Algorithm::Ecdsa { .. } => Some(KeyType::Ecdsa),
        Algorithm::Rsa { .. } => Some(KeyType::Rsa),
        Algorithm::SkEd25519 => Some(KeyType::Ed25519Sk),
        Algorithm::SkEcdsaSha2NistP256 => Some(KeyType::EcdsaSk),
        _ => None,
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub mod test_utils {
    use super::*;
    use russh::keys::ssh_key::certificate::Builder;

    /// Signs `public_key` for `user` with a new authority. Returns the certificate and the
    /// public key of the authority.
    pub fn user_certificate(public_key: &str, user: &str, valid_before: u64) -> (String, String) {
        certificate(public_key, user, valid_before, CertType::User)
    }

    pub(crate) fn certificate(
        public_key: &str,
        user: &str,
        valid_before: u64,
        cert_type: CertType,
    ) -> (String, String) {
        let authority = generate_ssh_key(KeyType::Ed25519, "authority", None).expect("authority");
        let authority = PrivateKey::from_openssh(authority.private_key_pem.as_str()).expect("pem");
        let key = PublicKey::from_openssh(public_key).expect("public key");
        let mut builder =
            Builder::new([7; 32], key.key_data().clone(), 0, valid_before).expect("builder");
        builder.cert_type(cert_type).expect("type");
        builder.key_id("test").expect("key id");
        builder.valid_principal(user).expect("principal");
        let certificate = builder.sign(&authority).expect("sign");
        (
            certificate.to_openssh().expect("certificate"),
            authority.public_key().to_openssh().expect("authority key"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_must_be_valid_for_its_key() {
        let key = |name| generate_ssh_key(KeyType::Ed25519, name, None).expect("key");
        let (mine, other) = (
            key("mine").public_key_openssh,
            key("other").public_key_openssh,
        );
        let forever = i64::MAX as u64;
        let sign = |until, kind| test_utils::certificate(&mine, "deploy", until, kind).0;

        let good = sign(forever, CertType::User);
        assert_eq!(check_certificate(&format!("\n{good}\n"), &mine), Ok(()));
        let refused = |certificate: &str, public_key: &str, reason: &str| {
            let error = check_certificate(certificate, public_key).expect_err(reason);
            assert!(error.contains(reason), "{error}");
        };
        refused(&good, &other, "another key");
        refused(&sign(forever, CertType::Host), &mine, "for a server");
        refused(&sign(1_000_000, CertType::User), &mine, "expired");
        refused(&mine, &mine, "not an OpenSSH certificate");
    }

    #[test]
    fn generates_and_inspects_plain_ed25519_key() {
        let pair =
            generate_ssh_key(KeyType::Ed25519, "gema@test", None).expect("keygen should succeed");
        assert_eq!(pair.key_type, KeyType::Ed25519);
        assert!(!pair.encrypted);
        assert!(pair.public_key_openssh.starts_with("ssh-ed25519 "));
        assert!(pair.public_key_openssh.ends_with("gema@test"));
        assert!(pair.fingerprint_sha256.starts_with("SHA256:"));

        let debug_str = format!("{pair:?}");
        assert!(!debug_str.contains("PRIVATE KEY"));
        assert!(debug_str.contains("REDACTED"));

        match inspect_private_key(&pair.private_key_pem, None) {
            InspectOutcome::Ready(info) => {
                assert_eq!(info.key_type, KeyType::Ed25519);
                assert!(!info.encrypted);
                assert_eq!(info.fingerprint_sha256, pair.fingerprint_sha256);
                assert_eq!(info.public_key_openssh, pair.public_key_openssh);
            }
            other => panic!("expected Ready inspection, got {other:?}"),
        }
    }

    #[test]
    fn generates_and_inspects_encrypted_ed25519_key_requiring_passphrase() {
        let pair = generate_ssh_key(KeyType::Ed25519, "enc@test", Some("hunter2"))
            .expect("encrypted keygen should succeed");
        assert!(pair.encrypted);

        assert_eq!(
            inspect_private_key(&pair.private_key_pem, None),
            InspectOutcome::NeedsPassphrase
        );
        assert_eq!(
            inspect_private_key(&pair.private_key_pem, Some("wrong-pass")),
            InspectOutcome::NeedsPassphrase
        );

        match inspect_private_key(&pair.private_key_pem, Some("hunter2")) {
            InspectOutcome::Ready(info) => {
                assert_eq!(info.key_type, KeyType::Ed25519);
                assert!(info.encrypted);
                assert_eq!(info.fingerprint_sha256, pair.fingerprint_sha256);
            }
            other => panic!("expected Ready inspection with right passphrase, got {other:?}"),
        }
    }

    #[test]
    fn generates_ecdsa_and_rsa_keys_and_rejects_fido2_local_keygen() {
        let ecdsa = generate_ssh_key(KeyType::Ecdsa, "", None).expect("ECDSA keygen should pass");
        assert_eq!(ecdsa.key_type, KeyType::Ecdsa);
        assert!(ecdsa.public_key_openssh.starts_with("ecdsa-sha2-nistp256 "));
        assert!(matches!(
            inspect_private_key(&ecdsa.private_key_pem, None),
            InspectOutcome::Ready(KeyInspection {
                key_type: KeyType::Ecdsa,
                ..
            })
        ));

        let rsa = generate_ssh_key(KeyType::Rsa, "", None).expect("RSA keygen should pass");
        assert_eq!(rsa.key_type, KeyType::Rsa);
        assert!(rsa.public_key_openssh.starts_with("ssh-rsa "));
        assert!(matches!(
            inspect_private_key(&rsa.private_key_pem, None),
            InspectOutcome::Ready(KeyInspection {
                key_type: KeyType::Rsa,
                ..
            })
        ));

        assert!(matches!(
            generate_ssh_key(KeyType::Ed25519Sk, "", None),
            Err(GemaError::Validation(_))
        ));
    }

    #[test]
    fn rejects_invalid_or_empty_key_pem() {
        assert!(matches!(
            inspect_private_key("", None),
            InspectOutcome::Invalid(_)
        ));
        assert!(matches!(
            inspect_private_key("not a valid ssh key", None),
            InspectOutcome::Invalid(_)
        ));
    }
}
