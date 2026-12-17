//! Pure-Rust decryption helpers for external vault imports (Tabby vault & Termius local IndexedDB).

use aes::cipher::{block_padding::Pkcs7, BlockModeDecrypt, KeyIvInit, StreamCipher};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use gema_core::GemaError;
use poly1305::universal_hash::KeyInit;
use poly1305::Poly1305;
use salsa20::XSalsa20;
use sha2::Sha512;
use zeroize::Zeroizing;

const TABBY_PBKDF2_ROUNDS: u32 = 100_000;

/// Decrypts an encrypted Tabby `config.yaml` `vault` payload (`PBKDF2-HMAC-SHA512` + `AES-256-CBC`).
pub fn decrypt_tabby_vault(
    data_b64: &str,
    salt_hex: &str,
    iv_hex: &str,
    passphrase: &str,
) -> Result<Zeroizing<String>, GemaError> {
    let salt = hex::decode(salt_hex.trim())
        .map_err(|_| GemaError::Crypto("Invalid Tabby vault salt".to_string()))?;
    let iv = hex::decode(iv_hex.trim())
        .map_err(|_| GemaError::Crypto("Invalid Tabby vault IV".to_string()))?;
    let iv_arr: [u8; 16] = iv
        .try_into()
        .map_err(|_| GemaError::Crypto("Invalid Tabby vault IV length".to_string()))?;

    let mut ciphertext = Zeroizing::new(
        B64.decode(data_b64.trim())
            .map_err(|_| GemaError::Crypto("Invalid Tabby vault base64 payload".to_string()))?,
    );

    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::pbkdf2_hmac::<Sha512>(passphrase.as_bytes(), &salt, TABBY_PBKDF2_ROUNDS, &mut *key);

    type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;
    let pt = Aes256CbcDec::new(&(*key).into(), &iv_arr.into())
        .decrypt_padded::<Pkcs7>(&mut ciphertext)
        .map_err(|_| GemaError::Crypto("Tabby vault decryption failed".to_string()))?;

    let text = String::from_utf8(pt.to_vec())
        .map_err(|_| GemaError::Crypto("Decrypted Tabby vault is not valid UTF-8".to_string()))?;
    Ok(Zeroizing::new(text))
}

/// Decrypts a NaCl/libsodium `crypto_secretbox_open_easy` (`XSalsa20-Poly1305`) payload.
/// `ciphertext_and_tag` is `[16-byte Poly1305 MAC][ciphertext]`.
pub fn xsalsa20poly1305_open_easy(
    ciphertext_and_tag: &[u8],
    nonce: &[u8; 24],
    key: &[u8; 32],
) -> Result<Zeroizing<Vec<u8>>, GemaError> {
    if ciphertext_and_tag.len() < 16 {
        return Err(GemaError::Crypto(
            "Secretbox payload shorter than authentication tag".to_string(),
        ));
    }
    let (tag, body) = ciphertext_and_tag.split_at(16);

    let mut cipher = XSalsa20::new(&(*key).into(), &(*nonce).into());
    let mut otk = Zeroizing::new([0u8; 32]);
    cipher.apply_keystream(&mut *otk);

    let computed = Poly1305::new(&(*otk).into()).compute_unpadded(body);
    let mut diff = 0u8;
    for (a, b) in computed.as_slice().iter().zip(tag.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err(GemaError::Crypto(
            "Secretbox authentication failed".to_string(),
        ));
    }

    let mut pt = Zeroizing::new(body.to_vec());
    cipher.apply_keystream(&mut pt);
    Ok(pt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockModeEncrypt;

    fn seal_tabby_for_test(
        plaintext: &str,
        salt_hex: &str,
        iv_hex: &str,
        passphrase: &str,
    ) -> String {
        let salt = hex::decode(salt_hex).unwrap();
        let iv: [u8; 16] = hex::decode(iv_hex).unwrap().try_into().unwrap();
        let mut key = Zeroizing::new([0u8; 32]);
        pbkdf2::pbkdf2_hmac::<Sha512>(passphrase.as_bytes(), &salt, TABBY_PBKDF2_ROUNDS, &mut *key);
        let pt_bytes = plaintext.as_bytes();
        let mut buf = vec![0u8; pt_bytes.len() + 16];
        buf[..pt_bytes.len()].copy_from_slice(pt_bytes);
        type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
        let ct = Aes256CbcEnc::new(&(*key).into(), &iv.into())
            .encrypt_padded::<Pkcs7>(&mut buf, pt_bytes.len())
            .unwrap();
        B64.encode(ct)
    }

    fn seal_xsalsa_easy(plaintext: &[u8], nonce: &[u8; 24], key: &[u8; 32]) -> Vec<u8> {
        let mut cipher = XSalsa20::new(&(*key).into(), &(*nonce).into());
        let mut otk = [0u8; 32];
        cipher.apply_keystream(&mut otk);
        let mut ct = plaintext.to_vec();
        cipher.apply_keystream(&mut ct);
        let tag = Poly1305::new(&otk.into()).compute_unpadded(&ct);
        let mut out = Vec::with_capacity(16 + ct.len());
        out.extend_from_slice(tag.as_slice());
        out.extend_from_slice(&ct);
        out
    }

    #[test]
    fn tabby_vault_decrypt_round_trips_and_rejects_wrong_passphrase() {
        let salt_hex = "00112233445566778899aabbccddeeff";
        let iv_hex = "ffeeddccbbaa99887766554433221100";
        let payload = r#"{"secrets":[{"key":{"profileId":"p1"},"value":"s3cr3t!"}]}"#;
        let b64 = seal_tabby_for_test(payload, salt_hex, iv_hex, "master-pw");

        let dec = decrypt_tabby_vault(&b64, salt_hex, iv_hex, "master-pw").unwrap();
        assert_eq!(dec.as_str(), payload);
        assert!(decrypt_tabby_vault(&b64, salt_hex, iv_hex, "wrong-pw").is_err());
    }

    #[test]
    fn xsalsa20poly1305_matches_nacl_vector_and_rejects_tamper() {
        // Known NaCl crypto_secretbox test vector (Bernstein / libsodium spec)
        let key = hex::decode("1b27556473e985d462cd51197a9a46c76009549eac6474f206c4ee0844f68389")
            .unwrap();
        let nonce = hex::decode("69696ee955b62b73cd62bda875fc73d68219e0036b7a0b37").unwrap();
        let msg = hex::decode(
            "be075fc53c81f2d5cf141316ebeb0c7b5228c52a4c62cbd44b66849b64244ffce5ecbaaf33bd751a1ac728d45e6c61296cdc3c01233561f41db66cce314adb310e3be8250c46f06dceea3a7fa1348057e2f6556ad6b1318a024a838f21af1fde048977eb48f59ffd4924ca1c60902e52f0a089bc76897040e082f937763848645e0705",
        )
        .unwrap();
        let expected_box = hex::decode(
            "f3ffc7703f9400e52a7dfb4b3d3305d98e993b9f48681273c29650ba32fc76ce48332ea7164d96a4476fb8c531a1186ac0dfc17c98dce87b4da7f011ec48c97271d2c20f9b928fe2270d6fb863d51738b48eeee314a7cc8ab932164548e526ae90224368517acfeabd6bb3732bc0e9da99832b61ca01b6de56244a9e88d5f9b37973f622a43d14a6599b1f654cb45a74e355a5",
        )
        .unwrap();

        let key_arr: [u8; 32] = key.try_into().unwrap();
        let nonce_arr: [u8; 24] = nonce.try_into().unwrap();
        let opened = xsalsa20poly1305_open_easy(&expected_box, &nonce_arr, &key_arr).unwrap();
        assert_eq!(opened.as_slice(), msg.as_slice());

        // Round-trip helper and tamper checks
        let sealed = seal_xsalsa_easy(b"hello termius", &nonce_arr, &key_arr);
        let rt = xsalsa20poly1305_open_easy(&sealed, &nonce_arr, &key_arr).unwrap();
        assert_eq!(rt.as_slice(), b"hello termius");

        let mut tampered = sealed.clone();
        tampered[20] ^= 0x01;
        assert!(xsalsa20poly1305_open_easy(&tampered, &nonce_arr, &key_arr).is_err());
    }
}
