//! Real-time WebSocket revision push listener wire-compatible with the Lintas Go Team Server
//! (`/api/v1/vaults/{vaultId}/ws?token=...`).

use std::fmt::Write as _;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use gema_core::GemaError;
use serde::Deserialize;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use zeroize::Zeroizing;

use crate::client::normalize_server_url;

const BACKOFF_SECS: &[u64] = &[2, 4, 8, 15, 30];

/// Notification pushed by the Go Team Server when a shared vault's encrypted items or
/// key epoch advances.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultUpdateEvent {
    pub vault_id: String,
    pub version: i64,
    pub key_epoch: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawWsEnvelope {
    #[serde(rename = "type")]
    kind: String,
    vault_id: String,
    version: i64,
    #[serde(default)]
    key_epoch: Option<u32>,
}

/// Validates inputs and builds the `ws://` or `wss://` endpoint URL with percent-encoded JWT
/// wrapped in [`Zeroizing`] so tokens never linger in logs or heap memory.
pub fn build_vault_ws_url(
    server_url: &str,
    vault_id: &str,
    token: &str,
) -> Result<Zeroizing<String>, GemaError> {
    let base = normalize_server_url(server_url)?;
    let vid = vault_id.trim();
    if vid.is_empty()
        || !vid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(GemaError::Validation(
            "Invalid vault ID for WebSocket sync subscription".to_string(),
        ));
    }
    let tok = token.trim();
    if tok.is_empty() {
        return Err(GemaError::Validation(
            "Sync bearer token is empty".to_string(),
        ));
    }

    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err(GemaError::Validation(
            "Unsupported server URL scheme".to_string(),
        ));
    };

    let encoded = percent_encode_query_component(tok);
    Ok(Zeroizing::new(format!(
        "{ws_base}/api/v1/vaults/{vid}/ws?token={}",
        encoded.as_str()
    )))
}

/// Parses a JSON WebSocket frame emitted by the Go Team Server (`vault_updated`).
pub fn parse_ws_notification(raw: &str) -> Option<VaultUpdateEvent> {
    let parsed: RawWsEnvelope = serde_json::from_str(raw.trim()).ok()?;
    if parsed.kind != "vault_updated" || parsed.vault_id.trim().is_empty() {
        return None;
    }
    Some(VaultUpdateEvent {
        vault_id: parsed.vault_id,
        version: parsed.version,
        key_epoch: parsed.key_epoch,
    })
}

/// Long-running per-vault WebSocket listener with capped exponential backoff (`2s..30s`)
/// and graceful shutdown via `cancel_rx`.
pub async fn run_vault_ws_listener(
    server_url: String,
    vault_id: String,
    token: Zeroizing<String>,
    tx: mpsc::UnboundedSender<VaultUpdateEvent>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let mut attempt: usize = 0;

    loop {
        if *cancel_rx.borrow() {
            break;
        }

        let ws_url = match build_vault_ws_url(&server_url, &vault_id, token.as_str()) {
            Ok(url) => url,
            Err(err) => {
                tracing::warn!(vault_id = %vault_id, error = %err, "stopping invalid WS sync listener");
                break;
            }
        };

        let connect_fut = connect_async(ws_url.as_str());
        let connect_res = tokio::select! {
            res = connect_fut => Some(res),
            _ = cancel_rx.changed() => None,
        };
        drop(ws_url);

        let Some(res) = connect_res else {
            break;
        };

        match res {
            Ok((mut ws_stream, _resp)) => {
                attempt = 0;
                tracing::debug!(vault_id = %vault_id, "team sync WebSocket connected");
                loop {
                    let next_msg = tokio::select! {
                        frame = ws_stream.next() => frame,
                        _ = cancel_rx.changed() => {
                            let _ = ws_stream.close(None).await;
                            return;
                        }
                    };
                    match next_msg {
                        Some(Ok(WsMessage::Text(text))) => {
                            if let Some(ev) = parse_ws_notification(&text) {
                                if tx.send(ev).is_err() {
                                    return;
                                }
                            }
                        }
                        Some(Ok(WsMessage::Ping(payload))) => {
                            let _ = ws_stream.send(WsMessage::Pong(payload)).await;
                        }
                        Some(Ok(WsMessage::Close(_))) | None => break,
                        Some(Ok(_)) => {}
                        Some(Err(err)) => {
                            tracing::debug!(vault_id = %vault_id, error = %err, "team sync WebSocket closed");
                            break;
                        }
                    }
                }
            }
            Err(_) => {
                tracing::debug!(vault_id = %vault_id, "team sync WebSocket connection attempt failed; backing off");
            }
        }

        if *cancel_rx.borrow() {
            break;
        }

        let wait_secs = BACKOFF_SECS[attempt.min(BACKOFF_SECS.len() - 1)];
        attempt = attempt.saturating_add(1);
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {}
            _ = cancel_rx.changed() => break,
        }
    }
}

pub(crate) fn percent_encode_query_component(input: &str) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(input.len() + 8));
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(&mut *out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_wss_and_ws_urls_with_encoded_token() {
        let wss = build_vault_ws_url("https://sync.example.com/", "vault-1", "a+b/c=d")
            .expect("valid https url");
        assert_eq!(
            wss.as_str(),
            "wss://sync.example.com/api/v1/vaults/vault-1/ws?token=a%2Bb%2Fc%3Dd"
        );

        let ws = build_vault_ws_url("http://127.0.0.1:8080", "vault_2", "jwt-token")
            .expect("private http allowed");
        assert_eq!(
            ws.as_str(),
            "ws://127.0.0.1:8080/api/v1/vaults/vault_2/ws?token=jwt-token"
        );

        assert!(build_vault_ws_url("https://sync.example.com", "../bad", "tok").is_err());
        assert!(build_vault_ws_url("https://sync.example.com", "v1", "").is_err());
    }

    #[test]
    fn parses_vault_updated_notifications() {
        let ev = parse_ws_notification(
            r#"{"type":"vault_updated","vaultId":"v-1","version":7,"keyEpoch":2}"#,
        )
        .expect("parses vault_updated");
        assert_eq!(
            ev,
            VaultUpdateEvent {
                vault_id: "v-1".into(),
                version: 7,
                key_epoch: Some(2),
            }
        );

        assert!(parse_ws_notification(r#"{"type":"ping"}"#).is_none());
    }
}
