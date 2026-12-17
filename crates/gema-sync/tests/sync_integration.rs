//! Integration tests for `gema-sync` verifying zero-knowledge wire protocol,
//! URL security rules, multi-device password-backed recovery, and X25519 key sharing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gema_core::domain::{GroupInput, HostInput, NoteInput, SnippetInput};
use gema_core::GemaError;
use gema_crypto::sync_crypto::{generate_user_keypair, wrap_private_key_with_password};
use gema_storage::{InMemorySecretStore, VaultStore};
use gema_sync::client::{
    normalize_server_url, ApiAuthResponse, ApiEncryptedItemOutput, ApiSyncRequest, ApiSyncResponse,
    ApiTeam, ApiUser, ApiVault,
};
use gema_sync::engine::{login_account, register_account, share_vault_with_member, sync_vault_now};
use gema_sync::ws::{run_vault_ws_listener, VaultUpdateEvent};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Default)]
struct MockTeamServerState {
    items: HashMap<String, Vec<ApiEncryptedItemOutput>>,
    version: i64,
    last_shared_payload: Option<serde_json::Value>,
    registered_users: Vec<ApiUser>,
}

async fn spawn_mock_team_server() -> (String, Arc<Mutex<MockTeamServerState>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let state = Arc::new(Mutex::new(MockTeamServerState::default()));
    let state_clone = Arc::clone(&state);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = Arc::clone(&state_clone);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut content_len = 0usize;
                let mut header_end = None;

                while let Ok(n) = stream.read(&mut tmp).await {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let h_end = pos + 4;
                            header_end = Some(h_end);
                            let h_str = String::from_utf8_lossy(&buf[..h_end]);
                            for line in h_str.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(h_end) = header_end {
                        if buf.len() >= h_end + content_len {
                            break;
                        }
                    }
                }

                let h_end = header_end.unwrap_or(buf.len());
                let head = String::from_utf8_lossy(&buf[..h_end]);
                let first_line = head.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let _method = parts.next().unwrap_or("GET");
                let path = parts.next().unwrap_or("/");
                let body = &buf[h_end..];

                let (status, resp_json) = {
                    let mut st = state.lock().unwrap();
                    if path == "/api/v1/auth/register" {
                        let req: serde_json::Value = serde_json::from_slice(body).unwrap();
                        let user = ApiUser {
                            id: "user-alice".to_string(),
                            email: req["email"].as_str().unwrap().to_string(),
                            public_key: req["publicKey"].as_str().unwrap().to_string(),
                            encrypted_private_key: req["encryptedPrivateKey"]
                                .as_str()
                                .map(str::to_string),
                        };
                        st.registered_users.push(user.clone());
                        let vault = ApiVault {
                            id: "vault-default".to_string(),
                            team_id: "team-1".to_string(),
                            name: "Default Vault".to_string(),
                            encrypted_key: req["encryptedDefaultKey"].as_str().unwrap().to_string(),
                            role: Some("admin".to_string()),
                            key_epoch: Some(1),
                            rotation_required: Some(false),
                        };
                        let auth = ApiAuthResponse {
                            token: "tok-alice".to_string(),
                            user,
                            teams: vec![ApiTeam {
                                id: "team-1".to_string(),
                                name: req["teamName"].as_str().unwrap_or("Team").to_string(),
                                owner_id: "user-alice".to_string(),
                                role: "admin".to_string(),
                                invite_code: None,
                            }],
                            vaults: vec![vault],
                        };
                        ("200 OK", serde_json::to_string(&auth).unwrap())
                    } else if path == "/api/v1/auth/login" {
                        let user = st.registered_users.first().unwrap().clone();
                        let auth = ApiAuthResponse {
                            token: "tok-alice-device2".to_string(),
                            user,
                            teams: vec![ApiTeam {
                                id: "team-1".to_string(),
                                name: "Team".to_string(),
                                owner_id: "user-alice".to_string(),
                                role: "admin".to_string(),
                                invite_code: None,
                            }],
                            vaults: vec![],
                        };
                        ("200 OK", serde_json::to_string(&auth).unwrap())
                    } else if path == "/api/v1/vaults/vault-default/sync" {
                        let req: ApiSyncRequest = serde_json::from_slice(body).unwrap();
                        let mut updates = Vec::new();
                        for item in req.pushed_items {
                            st.version += 1;
                            updates.push(ApiEncryptedItemOutput {
                                id: item.id.clone(),
                                entity_type: item.entity_type,
                                version: st.version,
                                ciphertext: item.ciphertext,
                                nonce: item.nonce,
                                updated_at: "2026-01-01T00:00:00Z".to_string(),
                                deleted: item.deleted,
                            });
                        }
                        let list = st.items.entry("vault-default".to_string()).or_default();
                        for out in updates {
                            list.retain(|x| x.id != out.id);
                            list.push(out);
                        }
                        let pulled: Vec<ApiEncryptedItemOutput> = list
                            .iter()
                            .filter(|i| i.version > req.last_version)
                            .cloned()
                            .collect();
                        let resp = ApiSyncResponse {
                            current_version: st.version,
                            pulled_items: pulled,
                        };
                        ("200 OK", serde_json::to_string(&resp).unwrap())
                    } else if path == "/api/v1/vaults/vault-default/share-key" {
                        st.last_shared_payload = serde_json::from_slice(body).ok();
                        ("200 OK", "{}".to_string())
                    } else {
                        ("404 Not Found", r#"{"error":"not found"}"#.to_string())
                    }
                };

                let http_resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_json}",
                    resp_json.len()
                );
                let _ = stream.write_all(http_resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    (format!("http://{addr}"), state)
}

#[test]
fn normalize_server_url_enforces_https_on_public_hosts_and_allows_private_http() {
    assert_eq!(
        normalize_server_url("sync.example.com/").unwrap(),
        "https://sync.example.com"
    );
    assert_eq!(
        normalize_server_url("http://127.0.0.1:8080/").unwrap(),
        "http://127.0.0.1:8080"
    );
    assert_eq!(
        normalize_server_url("http://192.168.1.50:9000").unwrap(),
        "http://192.168.1.50:9000"
    );
    assert!(matches!(
        normalize_server_url("http://sync.public.com"),
        Err(GemaError::Validation(_))
    ));
}

#[tokio::test]
async fn two_device_zero_knowledge_register_push_login_and_pull_round_trip() {
    let (server_url, server_state) = spawn_mock_team_server().await;

    // Device A registers and creates scoped shared-vault entities
    let store_a =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store_a");
    let cfg_a = register_account(
        &store_a,
        &server_url,
        "alice@example.com",
        "StrongSyncPass!1",
        "Platform Ops",
    )
    .await
    .expect("register");
    assert_eq!(cfg_a.email, "alice@example.com");

    let vaults_a = store_a.list_team_vaults().expect("vaults");
    let vault_id = vaults_a[0].id.clone();

    let group = store_a
        .save_group(GroupInput {
            name: "ZeroKnowledgeGroup".to_string(),
            vault_id: Some(vault_id.clone()),
            ..GroupInput::default()
        })
        .expect("group");
    let _host = store_a
        .save_host(HostInput {
            label: "SecretProdBastion".to_string(),
            address: "10.99.88.77".to_string(),
            group_id: Some(group.id.clone()),
            vault_id: Some(vault_id.clone()),
            ..HostInput::default()
        })
        .expect("host");
    let _snippet = store_a
        .save_snippet(SnippetInput {
            id: None,
            label: "CheckDisk".to_string(),
            text: "df -h /var".to_string(),
            tags: vec![],
            vault_id: Some(vault_id.clone()),
        })
        .expect("snippet");
    let _note = store_a
        .save_note(NoteInput {
            title: "RunbookE2EE".to_string(),
            content: "# Secret Runbook".to_string(),
            tags: vec![],
            vault_id: Some(vault_id.clone()),
            host_id: None,
            id: None,
        })
        .expect("note");

    let push_summary = sync_vault_now(&store_a, &vault_id)
        .await
        .expect("push sync");
    assert_eq!(push_summary.pushed, 4);

    // Server must hold ONLY ciphertext with ZERO plaintext entity labels/addresses
    let server_dump = format!("{:?}", server_state.lock().unwrap().items);
    assert!(!server_dump.contains("SecretProdBastion"));
    assert!(!server_dump.contains("10.99.88.77"));
    assert!(!server_dump.contains("RunbookE2EE"));

    // Device B logs in fresh, unwraps X25519 private key from password backup, gets vault, and pulls
    let store_b =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store_b");
    let _cfg_b = login_account(
        &store_b,
        &server_url,
        "alice@example.com",
        "StrongSyncPass!1",
    )
    .await
    .expect("login");
    // Copy encrypted vault metadata as returned by /me or /register
    store_b
        .upsert_team_vault(&vaults_a[0])
        .expect("upsert vault_b");

    let pull_summary = sync_vault_now(&store_b, &vault_id)
        .await
        .expect("pull sync");
    assert_eq!(pull_summary.pulled, 4);

    assert_eq!(store_b.list_groups().unwrap()[0].name, "ZeroKnowledgeGroup");
    assert_eq!(store_b.list_hosts().unwrap()[0].label, "SecretProdBastion");
    assert_eq!(store_b.list_snippets().unwrap()[0].label, "CheckDisk");
    assert_eq!(store_b.list_notes().unwrap()[0].title, "RunbookE2EE");
}

#[tokio::test]
async fn admin_shares_vault_key_with_member_via_x25519_and_member_decrypts_items() {
    let (server_url, server_state) = spawn_mock_team_server().await;
    let store_admin =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store_admin");
    let _ = register_account(
        &store_admin,
        &server_url,
        "admin@example.com",
        "AdminPass!2026",
        "SecOps",
    )
    .await
    .expect("register admin");

    let vault_id = store_admin.list_team_vaults().unwrap()[0].id.clone();
    let bob = generate_user_keypair();
    let _bob_backup = wrap_private_key_with_password(&bob.private_key, "BobPass!1").unwrap();

    share_vault_with_member(
        &store_admin,
        &vault_id,
        "user-bob",
        &bob.public_key,
        "editor",
    )
    .await
    .expect("share vault key");

    let shared_payload = server_state
        .lock()
        .unwrap()
        .last_shared_payload
        .clone()
        .expect("shared payload captured");
    let encrypted_key_for_bob = shared_payload["encryptedKey"].as_str().unwrap();

    let unwrapped_for_bob =
        gema_crypto::sync_crypto::decrypt_vault_key(&bob.private_key, encrypted_key_for_bob)
            .expect("bob decrypts wrapped key");
    let unwrapped_for_admin = gema_crypto::sync_crypto::decrypt_vault_key(
        &store_admin.get_sync_private_key().unwrap().unwrap(),
        &store_admin.list_team_vaults().unwrap()[0].encrypted_key,
    )
    .expect("admin decrypts wrapped key");
    assert_eq!(unwrapped_for_bob.as_str(), unwrapped_for_admin.as_str());
}

#[tokio::test]
async fn websocket_listener_receives_vault_updated_push_and_stops_cleanly() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    use tokio_tungstenite::tungstenite::Message as WsMessage;
    use zeroize::Zeroizing;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
    let addr = listener.local_addr().expect("local addr");
    let captured_uri = Arc::new(Mutex::new(None::<String>));
    let uri_ref = Arc::clone(&captured_uri);

    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept ws client");
        let mut ws =
            tokio_tungstenite::accept_hdr_async(stream, move |req: &Request, resp: Response| {
                *uri_ref.lock().unwrap() = Some(req.uri().to_string());
                Ok(resp)
            })
            .await
            .expect("ws handshake");

        ws.send(WsMessage::Text(
            r#"{"type":"vault_updated","vaultId":"vault-ws-1","version":42,"keyEpoch":3}"#.into(),
        ))
        .await
        .expect("send ws update");
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            use futures_util::StreamExt;
            while ws.next().await.is_some() {}
        })
        .await;
    });

    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);

    let client_task = tokio::spawn(run_vault_ws_listener(
        format!("http://{addr}"),
        "vault-ws-1".to_string(),
        Zeroizing::new("jwt-secret-123".to_string()),
        ev_tx,
        cancel_rx,
    ));

    let ev = tokio::time::timeout(std::time::Duration::from_secs(3), ev_rx.recv())
        .await
        .expect("event timeout")
        .expect("event received");
    assert_eq!(
        ev,
        VaultUpdateEvent {
            vault_id: "vault-ws-1".to_string(),
            version: 42,
            key_epoch: Some(3),
        }
    );
    assert_eq!(
        captured_uri.lock().unwrap().as_deref(),
        Some("/api/v1/vaults/vault-ws-1/ws?token=jwt-secret-123")
    );

    let _ = cancel_tx.send(true);
    tokio::time::timeout(std::time::Duration::from_secs(3), client_task)
        .await
        .expect("ws listener stops cleanly")
        .expect("join ok");
    let _ = server_task.await;
}
