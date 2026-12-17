//! Zero-Knowledge Team Sync cryptography wire-compatible with `Lintas-Terminal`:
//! - Auth hash: PBKDF2-HMAC-SHA256 (`100_000` rounds, 32 bytes hex)
//! - Asymmetric vault key wrapping: X25519 ECDH (SPKI/PKCS#8 DER base64) + HKDF-SHA256 + AES-256-GCM
//! - Item payloads: AES-256-GCM (`ciphertext || tag(16)` base64, 12-byte nonce)
//! - Account backup: NFKC scrypt (`N = 32768`, `r = 8`, `p = 1`) + AES-256-GCM

use std::fmt;

use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use gema_core::GemaError;
use hkdf::Hkdf;
use pbkdf2::pbkdf2_hmac;
use rand::rngs::OsRng;
use rand::RngCore;
use scrypt::{scrypt, Params as ScryptParams};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const DEFAULT_AUTH_SALT: &str = "lintas-auth-salt";
const VAULT_WRAP_INFO: &[u8] = b"lintas-vault-key-wrap";

/// ASN.1 DER SubjectPublicKeyInfo (SPKI) header for a 32-byte X25519 public key.
const X25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00,
];

/// ASN.1 DER PKCS#8 PrivateKeyInfo header for a 32-byte X25519 private key.
const X25519_PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x04, 0x22, 0x04, 0x20,
];

const BACKUP_SCRYPT_N: u32 = 1 << 15; // 32768
const BACKUP_SCRYPT_R: u32 = 8;
const BACKUP_SCRYPT_P: u32 = 1;

/// X25519 identity keypair encoded identically to Node SPKI/PKCS#8 DER base64.
#[derive(Clone)]
pub struct SyncKeyPair {
    pub public_key: String,
    pub private_key: Zeroizing<String>,
}

impl fmt::Debug for SyncKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncKeyPair")
            .field("public_key", &self.public_key)
            .field("private_key", &"[REDACTED]")
            .finish()
    }
}

/// Encrypted entity payload sent to/from the Team Sync server (`ciphertext || tag` base64 + `nonce` base64).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedPayload {
    pub ciphertext: String,
    pub nonce: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WrappedKeyBundle {
    ephemeral_public_key: String,
    nonce: String,
    tag: String,
    ciphertext: String,
}

#[derive(Serialize, Deserialize)]
struct PasswordWrappedKey {
    v: u32,
    kdf: String,
    #[serde(rename = "N")]
    n: u32,
    r: u32,
    p: u32,
    salt: String,
    nonce: String,
    tag: String,
    ciphertext: String,
}

/// Derives the 32-byte hex authentication hash using PBKDF2-HMAC-SHA256 (`100_000` iterations).
pub fn derive_auth_hash(password: &str, salt: &str) -> String {
    let mut out = Zeroizing::new([0u8; 32]);
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt.as_bytes(), 100_000, &mut *out);
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// Derives the authentication hash using Lintas server's standard salt (`"lintas-auth-salt"`).
pub fn derive_default_auth_hash(password: &str) -> String {
    derive_auth_hash(password, DEFAULT_AUTH_SALT)
}

/// Generates a fresh X25519 identity keypair in SPKI / PKCS#8 DER base64 format.
pub fn generate_user_keypair() -> SyncKeyPair {
    let mut raw_secret = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *raw_secret);
    let secret = StaticSecret::from(*raw_secret);
    let public = PublicKey::from(&secret);

    SyncKeyPair {
        public_key: encode_spki_b64(public.as_bytes()),
        private_key: encode_pkcs8_b64(&secret.to_bytes()),
    }
}

/// Derives the SPKI DER base64 public key corresponding to a PKCS#8 DER base64 private key.
pub fn public_key_from_private(private_key_b64: &str) -> Result<String, GemaError> {
    let raw_sk = decode_pkcs8_b64(private_key_b64)?;
    let secret = StaticSecret::from(*raw_sk);
    let public = PublicKey::from(&secret);
    Ok(encode_spki_b64(public.as_bytes()))
}

/// Computes the SHA-256 fingerprint of an SPKI DER base64 public key grouped in 8-hex-char chunks.
pub fn public_key_fingerprint(public_key_b64: &str) -> Result<String, GemaError> {
    let der = STANDARD
        .decode(public_key_b64.trim())
        .map_err(|_| GemaError::Crypto("invalid base64 public key".to_string()))?;
    let digest = Sha256::digest(&der);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let chunks: Vec<&str> = hex
        .as_bytes()
        .chunks(8)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect();
    Ok(chunks.join(" "))
}

/// Generates a random 256-bit vault symmetric key encoded as base64.
pub fn generate_vault_key() -> Zeroizing<String> {
    let mut key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *key);
    Zeroizing::new(STANDARD.encode(*key))
}

/// Wraps a base64 vault key for `recipient_public_key_b64` using ephemeral X25519 + HKDF-SHA256 + AES-256-GCM.
pub fn encrypt_vault_key(
    recipient_public_key_b64: &str,
    vault_key_b64: &str,
) -> Result<String, GemaError> {
    let recipient_raw = decode_spki_b64(recipient_public_key_b64)?;
    let recipient_pub = PublicKey::from(recipient_raw);

    let mut eph_bytes = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *eph_bytes);
    let eph_secret = StaticSecret::from(*eph_bytes);
    let eph_pub = PublicKey::from(&eph_secret);
    let eph_spki_der = build_spki_der(eph_pub.as_bytes());

    let shared = Zeroizing::new(*eph_secret.diffie_hellman(&recipient_pub).as_bytes());
    let wrapping_key = derive_wrap_key(&eph_spki_der, &*shared)?;

    let (nonce, ciphertext, tag) = aes_gcm_seal(&wrapping_key, vault_key_b64.as_bytes())?;

    let bundle = WrappedKeyBundle {
        ephemeral_public_key: STANDARD.encode(&eph_spki_der),
        nonce: STANDARD.encode(nonce),
        tag: STANDARD.encode(tag),
        ciphertext: STANDARD.encode(&ciphertext),
    };
    serde_json::to_string(&bundle)
        .map_err(|err| GemaError::Crypto(format!("failed to serialize wrapped key: {err}")))
}

/// Unwraps an X25519-wrapped vault key using the user's PKCS#8 DER base64 private key.
pub fn decrypt_vault_key(
    user_private_key_b64: &str,
    encrypted_key_json: &str,
) -> Result<Zeroizing<String>, GemaError> {
    let bundle: WrappedKeyBundle = serde_json::from_str(encrypted_key_json)
        .map_err(|_| GemaError::Crypto("invalid wrapped vault key bundle".to_string()))?;

    let user_sk_raw = decode_pkcs8_b64(user_private_key_b64)?;
    let user_secret = StaticSecret::from(*user_sk_raw);

    let eph_spki_der = STANDARD
        .decode(bundle.ephemeral_public_key.as_bytes())
        .map_err(|_| GemaError::Crypto("invalid ephemeral public key encoding".to_string()))?;
    let eph_raw = decode_spki_der(&eph_spki_der)?;
    let eph_pub = PublicKey::from(eph_raw);

    let shared = Zeroizing::new(*user_secret.diffie_hellman(&eph_pub).as_bytes());
    let wrapping_key = derive_wrap_key(&eph_spki_der, &*shared)?;

    let nonce = STANDARD
        .decode(bundle.nonce.as_bytes())
        .map_err(|_| GemaError::Crypto("invalid wrapped key nonce".to_string()))?;
    let tag = STANDARD
        .decode(bundle.tag.as_bytes())
        .map_err(|_| GemaError::Crypto("invalid wrapped key tag".to_string()))?;
    let ciphertext = STANDARD
        .decode(bundle.ciphertext.as_bytes())
        .map_err(|_| GemaError::Crypto("invalid wrapped key ciphertext".to_string()))?;

    let plain = aes_gcm_open(&wrapping_key, &nonce, &tag, &ciphertext)?;
    String::from_utf8(plain.to_vec())
        .map(Zeroizing::new)
        .map_err(|_| GemaError::Crypto("unwrapped vault key is not valid UTF-8".to_string()))
}

/// Encrypts any JSON-serializable entity using the 32-byte base64 vault key (`ciphertext || tag` base64).
pub fn encrypt_payload<T: Serialize>(
    vault_key_b64: &str,
    data: &T,
) -> Result<EncryptedPayload, GemaError> {
    let key = decode_vault_key_bytes(vault_key_b64)?;
    let plaintext = Zeroizing::new(
        serde_json::to_vec(data)
            .map_err(|err| GemaError::Crypto(format!("failed to serialize sync item: {err}")))?,
    );
    let (nonce, mut ciphertext, tag) = aes_gcm_seal(&key, &plaintext)?;
    ciphertext.extend_from_slice(&tag);
    Ok(EncryptedPayload {
        ciphertext: STANDARD.encode(&ciphertext),
        nonce: STANDARD.encode(nonce),
    })
}

/// Decrypts an entity payload produced by Lintas/Gema (`ciphertext || tag(16)` base64 + `nonce` base64).
pub fn decrypt_payload<T: DeserializeOwned>(
    vault_key_b64: &str,
    ciphertext_b64: &str,
    nonce_b64: &str,
) -> Result<T, GemaError> {
    let key = decode_vault_key_bytes(vault_key_b64)?;
    let nonce = STANDARD
        .decode(nonce_b64.as_bytes())
        .map_err(|_| GemaError::Crypto("invalid payload nonce".to_string()))?;
    let combined = STANDARD
        .decode(ciphertext_b64.as_bytes())
        .map_err(|_| GemaError::Crypto("invalid payload ciphertext".to_string()))?;
    if combined.len() < 16 {
        return Err(GemaError::Crypto("encrypted payload too short".to_string()));
    }
    let (ct, tag) = combined.split_at(combined.len() - 16);
    let plain = aes_gcm_open(&key, &nonce, tag, ct)?;
    serde_json::from_slice(&plain)
        .map_err(|err| GemaError::Crypto(format!("decrypted payload JSON invalid: {err}")))
}

/// Wraps the user's X25519 private key with an NFKC scrypt-derived key for multi-device login backup.
pub fn wrap_private_key_with_password(
    private_key_b64: &str,
    password: &str,
) -> Result<String, GemaError> {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    let key = derive_backup_scrypt_key(
        password,
        &salt,
        BACKUP_SCRYPT_N,
        BACKUP_SCRYPT_R,
        BACKUP_SCRYPT_P,
    )?;
    let (nonce, ciphertext, tag) = aes_gcm_seal(&key, private_key_b64.as_bytes())?;
    let bundle = PasswordWrappedKey {
        v: 1,
        kdf: "scrypt".to_string(),
        n: BACKUP_SCRYPT_N,
        r: BACKUP_SCRYPT_R,
        p: BACKUP_SCRYPT_P,
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
        tag: STANDARD.encode(tag),
        ciphertext: STANDARD.encode(&ciphertext),
    };
    serde_json::to_string(&bundle)
        .map_err(|err| GemaError::Crypto(format!("failed to encode private key backup: {err}")))
}

/// Unwraps a password-backed X25519 private key backup, validating KDF bounds strictly.
pub fn unwrap_private_key_with_password(
    wrapped_json: &str,
    password: &str,
) -> Result<Zeroizing<String>, GemaError> {
    let b: PasswordWrappedKey = serde_json::from_str(wrapped_json)
        .map_err(|_| GemaError::AuthFailed("Unsupported key backup format".to_string()))?;
    if b.v != 1
        || b.kdf != "scrypt"
        || !b.n.is_power_of_two()
        || !(1024..=(1 << 20)).contains(&b.n)
        || !(1..=32).contains(&b.r)
        || !(1..=16).contains(&b.p)
    {
        return Err(GemaError::AuthFailed(
            "Unsupported key backup format".to_string(),
        ));
    }

    let salt = STANDARD
        .decode(b.salt.as_bytes())
        .map_err(|_| GemaError::AuthFailed("Invalid key backup salt".to_string()))?;
    let nonce = STANDARD
        .decode(b.nonce.as_bytes())
        .map_err(|_| GemaError::AuthFailed("Invalid key backup nonce".to_string()))?;
    let tag = STANDARD
        .decode(b.tag.as_bytes())
        .map_err(|_| GemaError::AuthFailed("Invalid key backup tag".to_string()))?;
    let ciphertext = STANDARD
        .decode(b.ciphertext.as_bytes())
        .map_err(|_| GemaError::AuthFailed("Invalid key backup ciphertext".to_string()))?;

    let key = derive_backup_scrypt_key(password, &salt, b.n, b.r, b.p)?;
    let plain = aes_gcm_open(&key, &nonce, &tag, &ciphertext).map_err(|_| {
        GemaError::AuthFailed("Incorrect password or damaged key backup".to_string())
    })?;
    String::from_utf8(plain.to_vec())
        .map(Zeroizing::new)
        .map_err(|_| GemaError::AuthFailed("Recovered private key is not valid UTF-8".to_string()))
}

fn derive_backup_scrypt_key(
    password: &str,
    salt: &[u8],
    n: u32,
    r: u32,
    p: u32,
) -> Result<Zeroizing<[u8; 32]>, GemaError> {
    let normalized: String = password.nfkc().collect();
    let log_n = u8::try_from(n.trailing_zeros())
        .map_err(|_| GemaError::AuthFailed("Invalid scrypt N".to_string()))?;
    let params = ScryptParams::new(log_n, r, p)
        .map_err(|_| GemaError::AuthFailed("Invalid scrypt parameters".to_string()))?;
    let mut key = Zeroizing::new([0u8; 32]);
    scrypt(normalized.as_bytes(), salt, &params, &mut *key)
        .map_err(|_| GemaError::AuthFailed("Failed to derive backup decryption key".to_string()))?;
    Ok(key)
}

fn derive_wrap_key(salt: &[u8], shared_secret: &[u8]) -> Result<Zeroizing<[u8; 32]>, GemaError> {
    let hk = Hkdf::<Sha256>::new(Some(salt), shared_secret);
    let mut wrapping_key = Zeroizing::new([0u8; 32]);
    hk.expand(VAULT_WRAP_INFO, &mut *wrapping_key)
        .map_err(|_| GemaError::Crypto("HKDF expand failed".to_string()))?;
    Ok(wrapping_key)
}

fn decode_vault_key_bytes(vault_key_b64: &str) -> Result<Zeroizing<[u8; 32]>, GemaError> {
    let raw = Zeroizing::new(
        STANDARD
            .decode(vault_key_b64.trim().as_bytes())
            .map_err(|_| GemaError::Crypto("invalid base64 vault key".to_string()))?,
    );
    if raw.len() != 32 {
        return Err(GemaError::Crypto("vault key must be 32 bytes".to_string()));
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&raw);
    Ok(key)
}

fn build_spki_der(raw_pub: &[u8; 32]) -> Vec<u8> {
    let mut der = Vec::with_capacity(X25519_SPKI_PREFIX.len() + 32);
    der.extend_from_slice(&X25519_SPKI_PREFIX);
    der.extend_from_slice(raw_pub);
    der
}

fn encode_spki_b64(raw_pub: &[u8; 32]) -> String {
    STANDARD.encode(build_spki_der(raw_pub))
}

fn decode_spki_der(der: &[u8]) -> Result<[u8; 32], GemaError> {
    if der.len() != X25519_SPKI_PREFIX.len() + 32 || !der.starts_with(&X25519_SPKI_PREFIX) {
        return Err(GemaError::Crypto(
            "expected X25519 SPKI DER public key".to_string(),
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&der[X25519_SPKI_PREFIX.len()..]);
    Ok(out)
}

fn decode_spki_b64(b64: &str) -> Result<[u8; 32], GemaError> {
    let der = STANDARD
        .decode(b64.trim().as_bytes())
        .map_err(|_| GemaError::Crypto("invalid base64 public key".to_string()))?;
    decode_spki_der(&der)
}

fn encode_pkcs8_b64(raw_sk: &[u8; 32]) -> Zeroizing<String> {
    let mut der = Zeroizing::new(Vec::with_capacity(X25519_PKCS8_PREFIX.len() + 32));
    der.extend_from_slice(&X25519_PKCS8_PREFIX);
    der.extend_from_slice(raw_sk);
    Zeroizing::new(STANDARD.encode(&*der))
}

fn decode_pkcs8_b64(b64: &str) -> Result<Zeroizing<[u8; 32]>, GemaError> {
    let der = Zeroizing::new(
        STANDARD
            .decode(b64.trim().as_bytes())
            .map_err(|_| GemaError::Crypto("invalid base64 private key".to_string()))?,
    );
    if der.len() != X25519_PKCS8_PREFIX.len() + 32 || !der.starts_with(&X25519_PKCS8_PREFIX) {
        return Err(GemaError::Crypto(
            "expected X25519 PKCS#8 DER private key".to_string(),
        ));
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&der[X25519_PKCS8_PREFIX.len()..]);
    Ok(out)
}

type SealedAesGcm = ([u8; 12], Vec<u8>, [u8; 16]);

fn aes_gcm_seal(key: &[u8; 32], plain: &[u8]) -> Result<SealedAesGcm, GemaError> {
    let mut iv = [0u8; 12];
    OsRng.fill_bytes(&mut iv);
    let cipher = Aes256Gcm::new(&(*key).into());
    let nonce: Nonce<aes_gcm::aes::cipher::typenum::U12> = iv.into();
    let mut buffer = Zeroizing::new(plain.to_vec());
    let tag = cipher
        .encrypt_inout_detached(&nonce, b"", buffer.as_mut_slice().into())
        .map_err(|_| GemaError::Crypto("AES-256-GCM encryption failed".to_string()))?;
    let mut tag_bytes = [0u8; 16];
    tag_bytes.copy_from_slice(tag.as_slice());
    Ok((iv, buffer.to_vec(), tag_bytes))
}

fn aes_gcm_open(
    key: &[u8; 32],
    iv: &[u8],
    tag_slice: &[u8],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, GemaError> {
    if iv.len() != 12 || tag_slice.len() != 16 {
        return Err(GemaError::Crypto(
            "invalid AES-256-GCM nonce or tag".to_string(),
        ));
    }
    let cipher = Aes256Gcm::new(&(*key).into());
    let mut iv_arr = [0u8; 12];
    iv_arr.copy_from_slice(iv);
    let nonce: Nonce<aes_gcm::aes::cipher::typenum::U12> = iv_arr.into();
    let mut tag_arr = [0u8; 16];
    tag_arr.copy_from_slice(tag_slice);
    let tag: Tag<aes_gcm::aes::cipher::typenum::U16> = tag_arr.into();
    let mut buffer = Zeroizing::new(ciphertext.to_vec());
    cipher
        .decrypt_inout_detached(&nonce, b"", buffer.as_mut_slice().into(), &tag)
        .map_err(|_| GemaError::Crypto("AES-256-GCM decryption failed".to_string()))?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_hash_is_deterministic_64_hex_chars() {
        let h1 = derive_default_auth_hash("correct-horse-battery-staple");
        let h2 = derive_auth_hash("correct-horse-battery-staple", "lintas-auth-salt");
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 64);
        assert_ne!(h1, derive_default_auth_hash("wrong-password"));
    }

    #[test]
    fn keypair_der_fingerprint_and_vault_key_wrap_unwrap_round_trip() {
        let alice = generate_user_keypair();
        let bob = generate_user_keypair();
        assert_eq!(
            public_key_from_private(&alice.private_key).expect("derive pub"),
            alice.public_key
        );
        let fp = public_key_fingerprint(&alice.public_key).expect("fp");
        assert_eq!(fp.split(' ').count(), 8);

        let vault_key = generate_vault_key();
        let wrapped_for_bob =
            encrypt_vault_key(&bob.public_key, &vault_key).expect("wrap vault key");

        let unwrapped = decrypt_vault_key(&bob.private_key, &wrapped_for_bob).expect("unwrap");
        assert_eq!(unwrapped.as_str(), vault_key.as_str());

        assert!(decrypt_vault_key(&alice.private_key, &wrapped_for_bob).is_err());
    }

    #[test]
    fn payload_encrypt_decrypt_round_trips_and_rejects_tamper() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct ItemDto {
            label: String,
            port: u16,
        }

        let vault_key = generate_vault_key();
        let original = ItemDto {
            label: "prod-bastion".to_string(),
            port: 2222,
        };
        let enc = encrypt_payload(&vault_key, &original).expect("encrypt");
        let dec: ItemDto =
            decrypt_payload(&vault_key, &enc.ciphertext, &enc.nonce).expect("decrypt");
        assert_eq!(dec, original);

        let mut tampered_bytes = STANDARD.decode(&enc.ciphertext).unwrap();
        tampered_bytes[0] ^= 0xff;
        let tampered_b64 = STANDARD.encode(tampered_bytes);
        assert!(decrypt_payload::<ItemDto>(&vault_key, &tampered_b64, &enc.nonce).is_err());
    }

    #[test]
    fn password_wrapped_key_backup_round_trips_and_rejects_bad_kdf_or_password() {
        let pair = generate_user_keypair();
        let backup =
            wrap_private_key_with_password(&pair.private_key, "MySecretSyncPass!99").expect("wrap");

        let recovered =
            unwrap_private_key_with_password(&backup, "MySecretSyncPass!99").expect("unwrap");
        assert_eq!(recovered.as_str(), pair.private_key.as_str());

        assert!(unwrap_private_key_with_password(&backup, "wrong-password").is_err());

        let bad_kdf = r#"{"v":1,"kdf":"scrypt","N":33554432,"r":8,"p":1,"salt":"AAAA","nonce":"AAAA","tag":"AAAA","ciphertext":"AAAA"}"#;
        assert!(unwrap_private_key_with_password(bad_kdf, "pw").is_err());
    }
}
