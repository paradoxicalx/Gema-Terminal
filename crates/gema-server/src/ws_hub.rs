use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio::sync::broadcast;

#[derive(Debug, Clone)]
pub struct WsHub {
    channels: Arc<Mutex<HashMap<String, broadcast::Sender<String>>>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct VaultUpdatedEnvelope<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    vault_id: &'a str,
    version: i64,
    key_epoch: u32,
}

impl Default for WsHub {
    fn default() -> Self {
        Self::new()
    }
}

impl WsHub {
    pub fn new() -> Self {
        Self {
            channels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn subscribe(&self, vault_id: &str) -> broadcast::Receiver<String> {
        let mut map = self.channels.lock().expect("ws hub lock");
        if let Some(tx) = map.get(vault_id) {
            return tx.subscribe();
        }
        let (tx, rx) = broadcast::channel(64);
        map.insert(vault_id.to_string(), tx);
        rx
    }

    pub fn notify_vault_updated(&self, vault_id: &str, version: i64, key_epoch: u32) {
        let Ok(payload) = serde_json::to_string(&VaultUpdatedEnvelope {
            kind: "vault_updated",
            vault_id,
            version,
            key_epoch,
        }) else {
            return;
        };

        let mut map = self.channels.lock().expect("ws hub lock");
        if let Some(tx) = map.get(vault_id) {
            if tx.receiver_count() == 0 {
                map.remove(vault_id);
            } else {
                let _ = tx.send(payload);
            }
        }
    }
}
