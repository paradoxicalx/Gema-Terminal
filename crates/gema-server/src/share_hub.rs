//! In-memory live terminal share room hub supporting View-Only and Interactive WebSocket relay.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use chrono::Utc;
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::auth::{constant_time_eq, generate_session_token, hash_token};

const MAX_SHARES_PER_USER: usize = 20;
const RING_BUFFER_CAP_BYTES: usize = 64 * 1024;
const MAX_VIEWER_INPUT_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareMode {
    ViewOnly,
    Interactive,
}

impl ShareMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ViewOnly => "view_only",
            Self::Interactive => "interactive",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareHubError {
    NotFound(&'static str),
    Forbidden(&'static str),
    Validation(&'static str),
}

pub struct CreatedShareRecord {
    pub room: Arc<ShareRoom>,
    pub host_token: String,
    pub mode: ShareMode,
    pub expires_at: String,
}

pub struct ShareRoom {
    pub id: String,
    pub owner_user_id: String,
    host_token_hash: String,
    passcode_hash: Option<String>,
    pub title: String,
    pub cols: AtomicU16,
    pub rows: AtomicU16,
    mode: Mutex<ShareMode>,
    pub expires_at: Instant,
    pub expires_at_iso: String,
    closed: AtomicBool,
    viewer_count: AtomicUsize,
    ring_buffer: Mutex<VecDeque<u8>>,
    viewer_tx: broadcast::Sender<String>,
    host_tx: broadcast::Sender<String>,
}

impl std::fmt::Debug for ShareRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShareRoom")
            .field("id", &self.id)
            .field("owner_user_id", &self.owner_user_id)
            .field("title", &self.title)
            .field("mode", &self.mode())
            .field("viewer_count", &self.viewer_count())
            .finish()
    }
}

impl ShareRoom {
    pub fn is_expired_or_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed) || Instant::now() >= self.expires_at
    }

    pub fn requires_passcode(&self) -> bool {
        self.passcode_hash.is_some()
    }

    pub fn mode(&self) -> ShareMode {
        *self.mode.lock().expect("share mode lock")
    }

    pub fn viewer_count(&self) -> usize {
        self.viewer_count.load(Ordering::Relaxed)
    }

    pub fn verify_host_token(&self, raw_token: &str) -> bool {
        let candidate = hash_token(raw_token.trim());
        constant_time_eq(candidate.as_bytes(), self.host_token_hash.as_bytes())
    }

    pub fn verify_passcode(&self, raw_passcode: Option<&str>) -> bool {
        let Some(ref expected) = self.passcode_hash else {
            return true;
        };
        let Some(candidate_raw) = raw_passcode else {
            return false;
        };
        let candidate = hash_token(candidate_raw);
        constant_time_eq(candidate.as_bytes(), expected.as_bytes())
    }

    pub fn subscribe_viewer(&self) -> broadcast::Receiver<String> {
        self.viewer_tx.subscribe()
    }

    pub fn subscribe_host(&self) -> broadcast::Receiver<String> {
        self.host_tx.subscribe()
    }

    pub fn push_output(&self, bytes: &[u8]) {
        if self.is_expired_or_closed() || bytes.is_empty() {
            return;
        }
        {
            let mut buf = self.ring_buffer.lock().expect("share ring lock");
            if bytes.len() >= RING_BUFFER_CAP_BYTES {
                buf.clear();
                buf.extend(&bytes[bytes.len() - RING_BUFFER_CAP_BYTES..]);
            } else {
                let overflow = (buf.len() + bytes.len()).saturating_sub(RING_BUFFER_CAP_BYTES);
                if overflow > 0 {
                    buf.drain(..overflow);
                }
                buf.extend(bytes.iter().copied());
            }
        }
        let payload = serde_json::json!({
            "type": "output",
            "data": STANDARD.encode(bytes),
        });
        let _ = self.viewer_tx.send(payload.to_string());
    }

    pub fn history_bytes(&self) -> Vec<u8> {
        let buf = self.ring_buffer.lock().expect("share ring lock");
        buf.iter().copied().collect()
    }

    pub fn set_size(&self, cols: u16, rows: u16) {
        let c = cols.clamp(20, 400);
        let r = rows.clamp(5, 200);
        self.cols.store(c, Ordering::Relaxed);
        self.rows.store(r, Ordering::Relaxed);
        let payload = serde_json::json!({
            "type": "resize",
            "cols": c,
            "rows": r,
        });
        let _ = self.viewer_tx.send(payload.to_string());
    }

    pub fn viewer_joined(&self) -> usize {
        let count = self.viewer_count.fetch_add(1, Ordering::Relaxed) + 1;
        let payload = serde_json::json!({
            "type": "viewers",
            "count": count,
        })
        .to_string();
        let _ = self.viewer_tx.send(payload.clone());
        let _ = self.host_tx.send(payload);
        count
    }

    pub fn viewer_left(&self) -> usize {
        let prev = self.viewer_count.fetch_sub(1, Ordering::Relaxed);
        let count = prev.saturating_sub(1);
        let payload = serde_json::json!({
            "type": "viewers",
            "count": count,
        })
        .to_string();
        let _ = self.viewer_tx.send(payload.clone());
        let _ = self.host_tx.send(payload);
        count
    }

    pub fn set_mode_internal(&self, next: ShareMode) {
        *self.mode.lock().expect("share mode lock") = next;
        let payload = serde_json::json!({
            "type": "mode",
            "mode": next.as_str(),
        })
        .to_string();
        let _ = self.viewer_tx.send(payload.clone());
        let _ = self.host_tx.send(payload);
    }

    /// Forwards browser viewer keystrokes to the host ONLY when `mode == Interactive`.
    pub fn forward_viewer_input(&self, bytes: &[u8]) -> Result<(), &'static str> {
        if self.is_expired_or_closed() {
            return Err("Share session has ended");
        }
        if self.mode() != ShareMode::Interactive {
            return Err("Session is View-Only");
        }
        if bytes.is_empty() || bytes.len() > MAX_VIEWER_INPUT_BYTES {
            return Err("Input payload size invalid");
        }
        let payload = serde_json::json!({
            "type": "input",
            "data": STANDARD.encode(bytes),
        });
        let _ = self.host_tx.send(payload.to_string());
        Ok(())
    }

    pub fn mark_ended(&self, reason: &str) {
        if self.closed.swap(true, Ordering::Relaxed) {
            return;
        }
        let payload = serde_json::json!({
            "type": "ended",
            "reason": reason,
        })
        .to_string();
        let _ = self.viewer_tx.send(payload.clone());
        let _ = self.host_tx.send(payload);
    }
}

#[derive(Debug, Clone, Default)]
pub struct ShareHub {
    rooms: Arc<Mutex<HashMap<String, Arc<ShareRoom>>>>,
}

pub struct CreateShareParams<'a> {
    pub owner_user_id: String,
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    pub mode: ShareMode,
    pub ttl_minutes: u64,
    pub passcode: Option<&'a str>,
}

impl ShareHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_share(
        &self,
        params: CreateShareParams<'_>,
    ) -> Result<CreatedShareRecord, ShareHubError> {
        let CreateShareParams {
            owner_user_id,
            title,
            cols,
            rows,
            mode,
            ttl_minutes,
            passcode,
        } = params;
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err(ShareHubError::Validation("Share title cannot be empty"));
        }

        let mut map = self.rooms.lock().expect("share hub lock");
        map.retain(|_, room| !room.is_expired_or_closed());

        let owned_count = map
            .values()
            .filter(|r| r.owner_user_id == owner_user_id)
            .count();
        if owned_count >= MAX_SHARES_PER_USER {
            return Err(ShareHubError::Validation(
                "Maximum number of active terminal shares reached",
            ));
        }

        let share_id = generate_share_id();
        let host_token = generate_session_token();
        let host_token_hash = hash_token(host_token.as_str());
        let passcode_hash = passcode
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(hash_token);

        let ttl_mins = ttl_minutes.clamp(5, 240);
        let ttl = Duration::from_secs(ttl_mins * 60);
        let expires_at = Instant::now() + ttl;
        let expires_at_iso = (Utc::now() + chrono::Duration::minutes(ttl_mins as i64))
            .format("%Y-%m-%d %H:%M UTC")
            .to_string();

        let (viewer_tx, _) = broadcast::channel(256);
        let (host_tx, _) = broadcast::channel(256);

        let room = Arc::new(ShareRoom {
            id: share_id.clone(),
            owner_user_id,
            host_token_hash,
            passcode_hash,
            title: clean_title.chars().take(120).collect(),
            cols: AtomicU16::new(cols.clamp(20, 400)),
            rows: AtomicU16::new(rows.clamp(5, 200)),
            mode: Mutex::new(mode),
            expires_at,
            expires_at_iso: expires_at_iso.clone(),
            closed: AtomicBool::new(false),
            viewer_count: AtomicUsize::new(0),
            ring_buffer: Mutex::new(VecDeque::with_capacity(4096)),
            viewer_tx,
            host_tx,
        });

        map.insert(share_id, Arc::clone(&room));
        Ok(CreatedShareRecord {
            room,
            host_token: host_token.to_string(),
            mode,
            expires_at: expires_at_iso,
        })
    }

    pub fn get_active(&self, id: &str) -> Option<Arc<ShareRoom>> {
        let mut map = self.rooms.lock().expect("share hub lock");
        let room = map.get(id)?.clone();
        if room.is_expired_or_closed() {
            room.mark_ended("Session expired");
            map.remove(id);
            return None;
        }
        Some(room)
    }

    pub fn update_mode(
        &self,
        id: &str,
        owner_user_id: &str,
        mode: ShareMode,
    ) -> Result<ShareMode, ShareHubError> {
        let room = self
            .get_active(id)
            .ok_or(ShareHubError::NotFound("Share session not found"))?;
        if room.owner_user_id != owner_user_id {
            return Err(ShareHubError::Forbidden(
                "Only the share creator can change permissions",
            ));
        }
        room.set_mode_internal(mode);
        Ok(mode)
    }

    pub fn stop_share(
        &self,
        id: &str,
        owner_user_id: Option<&str>,
        reason: &str,
    ) -> Result<(), ShareHubError> {
        let mut map = self.rooms.lock().expect("share hub lock");
        let Some(room) = map.get(id).cloned() else {
            return Err(ShareHubError::NotFound("Share session not found"));
        };
        if let Some(uid) = owner_user_id {
            if room.owner_user_id != uid {
                return Err(ShareHubError::Forbidden(
                    "Only the share creator can stop this share",
                ));
            }
        }
        room.mark_ended(reason);
        map.remove(id);
        Ok(())
    }
}

fn generate_share_id() -> String {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rnd = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut rnd);
    rnd.iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_room_enforces_view_only_passcode_ring_buffer_and_instant_revoke() {
        let hub = ShareHub::new();
        let created = hub
            .create_share(CreateShareParams {
                owner_user_id: "user-1".into(),
                title: "prod-web".into(),
                cols: 100,
                rows: 32,
                mode: ShareMode::ViewOnly,
                ttl_minutes: 30,
                passcode: Some("pin-123"),
            })
            .expect("create share");
        let room = created.room;

        assert!(room.verify_host_token(&created.host_token));
        assert!(!room.verify_host_token("wrong-token"));
        assert!(!room.verify_passcode(None));
        assert!(!room.verify_passcode(Some("wrong")));
        assert!(room.verify_passcode(Some("pin-123")));

        let mut host_rx = room.subscribe_host();
        assert!(room.forward_viewer_input(b"ls\r").is_err());
        assert!(host_rx.try_recv().is_err());

        room.push_output(b"Welcome\r\n");
        assert_eq!(room.history_bytes(), b"Welcome\r\n");

        // Non-owner cannot change mode
        assert_eq!(
            hub.update_mode(&room.id, "other-user", ShareMode::Interactive),
            Err(ShareHubError::Forbidden(
                "Only the share creator can change permissions"
            ))
        );

        // Owner enables interactive mode
        assert_eq!(
            hub.update_mode(&room.id, "user-1", ShareMode::Interactive),
            Ok(ShareMode::Interactive)
        );
        let mode_ev = host_rx.try_recv().expect("mode frame");
        assert!(mode_ev.contains("\"interactive\""));

        room.forward_viewer_input(b"whoami\r")
            .expect("interactive allows input");
        let input_ev = host_rx.try_recv().expect("input frame");
        assert!(input_ev.contains("\"input\""));

        hub.stop_share(&room.id, Some("user-1"), "Stopped by owner")
            .expect("stop");
        assert!(hub.get_active(&room.id).is_none());
    }
}
