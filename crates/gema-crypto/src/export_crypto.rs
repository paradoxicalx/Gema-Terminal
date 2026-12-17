//! Wire-compatible `.lintas.json` export encryption (`scrypt` + `AES-256-GCM`)
//! and OpenSSH SHA-256 public-key fingerprinting.

use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use gema_core::GemaError;
use rand::rngs::OsRng;
use rand::RngCore;
use scrypt::{scrypt, Params as ScryptParams};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const WRONG_PASSWORD_MSG: &str = "The password is incorrect or the file is damaged";
const DEFAULT_SCRYPT_N: u32 = 1 << 15; // 32768
const DEFAULT_SCRYPT_R: u32 = 8;
const DEFAULT_SCRYPT_P: u32 = 1;
const MIN_SCRYPT_N: u32 = 1024;
const MAX_SCRYPT_N: u32 = 1 << 20;
const MAX_SCRYPT_R: u32 = 32;
const MAX_SCRYPT_P: u32 = 16;

/// Scrypt key-derivation parameters matching Lintas Terminal `.lintas.json` exports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub name: String,
    #[serde(rename = "N")]
    pub n: u32,
    pub r: u32,
    pub p: u32,
    pub salt: String,
}

/// Generates fresh scrypt parameters with a random 16-byte salt.
pub fn new_kdf() -> KdfParams {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    KdfParams {
        name: "scrypt".to_string(),
        n: DEFAULT_SCRYPT_N,
        r: DEFAULT_SCRYPT_R,
        p: DEFAULT_SCRYPT_P,
        salt: STANDARD.encode(salt),
    }
}

/// Derives a 256-bit key using bounded scrypt parameters, rejecting malformed or unsafe KDF values.
pub fn derive_key(password: &str, kdf: &KdfParams) -> Result<Zeroizing<[u8; 32]>, GemaError> {
    if kdf.name != "scrypt"
        || !kdf.n.is_power_of_two()
        || !(MIN_SCRYPT_N..=MAX_SCRYPT_N).contains(&kdf.n)
        || !(1..=MAX_SCRYPT_R).contains(&kdf.r)
        || !(1..=MAX_SCRYPT_P).contains(&kdf.p)
    {
        return Err(GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()));
    }

    let salt_bytes = STANDARD
        .decode(kdf.salt.as_bytes())
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;
    if salt_bytes.is_empty() {
        return Err(GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()));
    }

    let log_n = u8::try_from(kdf.n.trailing_zeros())
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;
    let params = ScryptParams::new(log_n, kdf.r, kdf.p)
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;

    let mut derived = Zeroizing::new([0u8; 32]);
    scrypt(password.as_bytes(), &salt_bytes, &params, &mut *derived)
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;
    Ok(derived)
}

/// Encrypts a plaintext secret as `v1:<iv_b64>:<tag_b64>:<ct_b64>` using AES-256-GCM.
pub fn seal_value(key: &[u8; 32], plain: &str) -> Result<String, GemaError> {
    let mut iv = [0u8; 12];
    OsRng.fill_bytes(&mut iv);
    let cipher = Aes256Gcm::new(&(*key).into());
    let nonce: Nonce<aes_gcm::aes::cipher::typenum::U12> = iv.into();
    let mut buffer = Zeroizing::new(plain.as_bytes().to_vec());
    let tag = cipher
        .encrypt_inout_detached(&nonce, b"", buffer.as_mut_slice().into())
        .map_err(|_| GemaError::Crypto("failed to encrypt export secret".to_string()))?;

    Ok(format!(
        "v1:{}:{}:{}",
        STANDARD.encode(iv),
        STANDARD.encode(tag.as_slice()),
        STANDARD.encode(buffer.as_slice()),
    ))
}

/// Decrypts a `v1:<iv_b64>:<tag_b64>:<ct_b64>` AES-256-GCM payload, failing closed on tampering.
pub fn open_value(key: &[u8; 32], sealed: &str) -> Result<Zeroizing<String>, GemaError> {
    let mut parts = sealed.split(':');
    let version = parts.next();
    let iv_b64 = parts.next();
    let tag_b64 = parts.next();
    let ct_b64 = parts.next();
    if parts.next().is_some() {
        return Err(GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()));
    }

    let (Some("v1"), Some(iv_b64), Some(tag_b64), Some(ct_b64)) =
        (version, iv_b64, tag_b64, ct_b64)
    else {
        return Err(GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()));
    };
    if iv_b64.is_empty() || tag_b64.is_empty() {
        return Err(GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()));
    }

    let iv_vec = STANDARD
        .decode(iv_b64.as_bytes())
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;
    let tag_vec = STANDARD
        .decode(tag_b64.as_bytes())
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;
    let mut ct = Zeroizing::new(
        STANDARD
            .decode(ct_b64.as_bytes())
            .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?,
    );

    let iv: [u8; 12] = iv_vec
        .try_into()
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;
    let tag_bytes: [u8; 16] = tag_vec
        .try_into()
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;

    let cipher = Aes256Gcm::new(&(*key).into());
    let nonce: Nonce<aes_gcm::aes::cipher::typenum::U12> = iv.into();
    let tag: Tag<aes_gcm::aes::cipher::typenum::U16> = tag_bytes.into();
    cipher
        .decrypt_inout_detached(&nonce, b"", ct.as_mut_slice().into(), &tag)
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;

    let text = String::from_utf8(std::mem::take(&mut *ct))
        .map_err(|_| GemaError::AuthFailed(WRONG_PASSWORD_MSG.to_string()))?;
    Ok(Zeroizing::new(text))
}

/// Computes an OpenSSH-compatible `SHA256:<base64-no-pad>` fingerprint from a base64 public key blob.
pub fn fingerprint_sha256_from_base64(key_base64: &str) -> Result<String, GemaError> {
    let trimmed = key_base64.trim();
    if trimmed.is_empty() {
        return Err(GemaError::Validation(
            "public key base64 payload cannot be empty".to_string(),
        ));
    }
    let decoded = STANDARD
        .decode(trimmed.as_bytes())
        .map_err(|err| GemaError::Validation(format!("invalid public key base64: {err}")))?;
    if decoded.is_empty() {
        return Err(GemaError::Validation(
            "public key payload cannot be empty".to_string(),
        ));
    }
    let digest = Sha256::digest(&decoded);
    Ok(format!("SHA256:{}", STANDARD_NO_PAD.encode(digest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_normal_unicode_and_empty_strings() {
        let kdf = KdfParams {
            name: "scrypt".to_string(),
            n: 1024,
            r: 8,
            p: 1,
            salt: STANDARD.encode([7u8; 16]),
        };
        let key = derive_key("correct horse battery staple", &kdf).expect("scrypt should derive");

        for plain in ["hello-secret", "rahasia 🔐 — utf8", ""] {
            let sealed = seal_value(&key, plain).expect("seal should succeed");
            assert!(sealed.starts_with("v1:"));
            let opened = open_value(&key, &sealed).expect("open should succeed");
            assert_eq!(opened.as_str(), plain);
        }
    }

    #[test]
    fn wrong_password_and_tampered_payloads_fail_closed() {
        let kdf = KdfParams {
            name: "scrypt".to_string(),
            n: 1024,
            r: 8,
            p: 1,
            salt: STANDARD.encode([9u8; 16]),
        };
        let right_key = derive_key("right-pass", &kdf).expect("right key");
        let wrong_key = derive_key("wrong-pass", &kdf).expect("wrong key");

        let sealed = seal_value(&right_key, "top-secret").expect("seal");
        assert!(matches!(
            open_value(&wrong_key, &sealed),
            Err(GemaError::AuthFailed(_))
        ));

        let parts: Vec<&str> = sealed.split(':').collect();
        assert_eq!(parts.len(), 4);

        let wrong_version = format!("v2:{}:{}:{}", parts[1], parts[2], parts[3]);
        assert!(matches!(
            open_value(&right_key, &wrong_version),
            Err(GemaError::AuthFailed(_))
        ));

        let mut tag_bytes = STANDARD.decode(parts[2]).expect("tag b64");
        tag_bytes[0] ^= 0xff;
        let bad_tag = format!(
            "v1:{}:{}:{}",
            parts[1],
            STANDARD.encode(tag_bytes),
            parts[3]
        );
        assert!(matches!(
            open_value(&right_key, &bad_tag),
            Err(GemaError::AuthFailed(_))
        ));

        let mut ct_bytes = STANDARD.decode(parts[3]).expect("ct b64");
        ct_bytes[0] ^= 0x01;
        let bad_ct = format!("v1:{}:{}:{}", parts[1], parts[2], STANDARD.encode(ct_bytes));
        assert!(matches!(
            open_value(&right_key, &bad_ct),
            Err(GemaError::AuthFailed(_))
        ));

        assert!(matches!(
            open_value(&right_key, "malformed"),
            Err(GemaError::AuthFailed(_))
        ));
    }

    #[test]
    fn rejects_out_of_bounds_kdf_parameters() {
        let base_salt = STANDARD.encode([3u8; 16]);
        let bad_cases = [
            KdfParams {
                name: "argon2".to_string(),
                n: 1024,
                r: 8,
                p: 1,
                salt: base_salt.clone(),
            },
            KdfParams {
                name: "scrypt".to_string(),
                n: 512,
                r: 8,
                p: 1,
                salt: base_salt.clone(),
            },
            KdfParams {
                name: "scrypt".to_string(),
                n: 2_097_152,
                r: 8,
                p: 1,
                salt: base_salt.clone(),
            },
            KdfParams {
                name: "scrypt".to_string(),
                n: 3000,
                r: 8,
                p: 1,
                salt: base_salt.clone(),
            },
            KdfParams {
                name: "scrypt".to_string(),
                n: 1024,
                r: 0,
                p: 1,
                salt: base_salt.clone(),
            },
            KdfParams {
                name: "scrypt".to_string(),
                n: 1024,
                r: 33,
                p: 1,
                salt: base_salt.clone(),
            },
            KdfParams {
                name: "scrypt".to_string(),
                n: 1024,
                r: 8,
                p: 17,
                salt: base_salt,
            },
            KdfParams {
                name: "scrypt".to_string(),
                n: 1024,
                r: 8,
                p: 1,
                salt: String::new(),
            },
        ];

        for params in bad_cases {
            assert!(
                matches!(derive_key("pw", &params), Err(GemaError::AuthFailed(_))),
                "expected invalid params to be rejected: {params:?}"
            );
        }
    }

    #[test]
    fn computes_openssh_sha256_fingerprint_from_base64() {
        // Known Ed25519 key pair generated locally; verify consistency against ssh-key's HashAlg::Sha256.
        let pair = crate::generate_ssh_key(gema_core::domain::KeyType::Ed25519, "fp-test", None)
            .expect("keygen");
        let key_b64 = pair
            .public_key_openssh
            .split_whitespace()
            .nth(1)
            .expect("openssh public key base64");
        let computed = fingerprint_sha256_from_base64(key_b64).expect("fingerprint");
        assert_eq!(computed, pair.fingerprint_sha256);

        assert!(fingerprint_sha256_from_base64("").is_err());
        assert!(fingerprint_sha256_from_base64("not!valid!b64").is_err());
    }
}
