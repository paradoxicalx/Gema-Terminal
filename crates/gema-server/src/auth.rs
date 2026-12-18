use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use pbkdf2::pbkdf2_hmac;
use rand::RngCore as _;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const PASSWORD_SCHEME: &str = "pbkdf2_sha256";
const PASSWORD_ITERS: u32 = 210_000;

pub fn hash_password(raw: &str) -> Result<String, &'static str> {
    if raw.is_empty() {
        return Err("Password cannot be empty");
    }
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);

    let mut derived = Zeroizing::new([0u8; 32]);
    pbkdf2_hmac::<Sha256>(raw.as_bytes(), &salt, PASSWORD_ITERS, &mut *derived);

    let salt_b64 = URL_SAFE_NO_PAD.encode(salt);
    let hash_b64 = URL_SAFE_NO_PAD.encode(*derived);
    Ok(format!(
        "{PASSWORD_SCHEME}${PASSWORD_ITERS}${salt_b64}${hash_b64}"
    ))
}

pub fn verify_password(raw: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    let Some(scheme) = parts.next() else {
        return false;
    };
    let Some(iter_str) = parts.next() else {
        return false;
    };
    let Some(salt_b64) = parts.next() else {
        return false;
    };
    let Some(hash_b64) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || scheme != PASSWORD_SCHEME {
        return false;
    }
    let Ok(iters) = iter_str.parse::<u32>() else {
        return false;
    };
    if iters < 10_000 {
        return false;
    }
    let Ok(salt) = URL_SAFE_NO_PAD.decode(salt_b64) else {
        return false;
    };
    let Ok(expected) = URL_SAFE_NO_PAD.decode(hash_b64) else {
        return false;
    };
    if expected.is_empty() {
        return false;
    }

    let mut derived = Zeroizing::new(vec![0u8; expected.len()]);
    pbkdf2_hmac::<Sha256>(raw.as_bytes(), &salt, iters, &mut derived);
    constant_time_eq(&derived, &expected)
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn generate_session_token() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    rand::thread_rng().fill_bytes(&mut *bytes);
    Zeroizing::new(URL_SAFE_NO_PAD.encode(*bytes))
}

pub fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    hex::encode(digest)
}

pub fn generate_invite_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut raw = [0u8; 12];
    let mut rnd = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut rnd);
    for (idx, b) in rnd.iter().enumerate() {
        raw[idx] = ALPHABET[(*b as usize) % ALPHABET.len()];
    }
    let s = String::from_utf8_lossy(&raw);
    format!("GEMA-{}-{}-{}", &s[0..4], &s[4..8], &s[8..12])
}

#[derive(Debug, Clone)]
pub struct AuthRateLimiter {
    limit_per_min: usize,
    buckets: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
}

impl AuthRateLimiter {
    pub fn new(limit_per_min: usize) -> Self {
        Self {
            limit_per_min,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn allow(&self, key: &str) -> bool {
        if self.limit_per_min == 0 {
            return true;
        }
        let now = Instant::now();
        let cutoff = now.checked_sub(Duration::from_secs(60)).unwrap_or(now);
        let Ok(mut map) = self.buckets.lock() else {
            return true;
        };

        // Prune idle buckets periodically so memory stays bounded under varied emails/keys.
        if map.len() > 2048 {
            map.retain(|_, queue| {
                while queue.front().is_some_and(|t| *t < cutoff) {
                    queue.pop_front();
                }
                !queue.is_empty()
            });
        }

        let queue = map.entry(key.to_string()).or_default();
        while queue.front().is_some_and(|t| *t < cutoff) {
            queue.pop_front();
        }
        if queue.len() >= self.limit_per_min {
            return false;
        }
        queue.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_and_verify_round_trip_and_reject_mismatch() {
        let hashed = hash_password("client-auth-hash-123").expect("hash");
        assert!(hashed.starts_with("pbkdf2_sha256$210000$"));
        assert!(verify_password("client-auth-hash-123", &hashed));
        assert!(!verify_password("wrong-hash", &hashed));
        assert!(!verify_password("client-auth-hash-123", "invalid-format"));
    }

    #[test]
    fn session_tokens_are_unique_and_hashed_deterministically() {
        let t1 = generate_session_token();
        let t2 = generate_session_token();
        assert_ne!(t1.as_str(), t2.as_str());
        assert!(t1.len() >= 40);
        assert_eq!(hash_token(t1.as_str()), hash_token(t1.as_str()));
        assert_ne!(hash_token(t1.as_str()), hash_token(t2.as_str()));
    }

    #[test]
    fn rate_limiter_enforces_per_minute_quota_per_key() {
        let limiter = AuthRateLimiter::new(3);
        assert!(limiter.allow("alice@example.com"));
        assert!(limiter.allow("alice@example.com"));
        assert!(limiter.allow("alice@example.com"));
        assert!(!limiter.allow("alice@example.com"));
        // Separate key keeps independent budget
        assert!(limiter.allow("bob@example.com"));
    }
}
