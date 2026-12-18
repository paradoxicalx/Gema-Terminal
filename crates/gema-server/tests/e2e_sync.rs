use std::fs;
use std::sync::Arc;
use std::time::Duration;

use gema_core::domain::{GroupInput, HostInput, NoteInput, SnippetInput};
use gema_server::auth::AuthRateLimiter;
use gema_server::config::ServerConfig;
use gema_server::db::ServerDb;
use gema_server::routes::AppState;
use gema_server::serve;
use gema_server::share_hub::ShareHub;
use gema_server::ws_hub::WsHub;
use gema_storage::{InMemorySecretStore, VaultStore};
use gema_sync::client::SyncClient;
use gema_sync::engine::{
    create_shared_vault, fetch_team_members, generate_team_invite, join_team_with_invite,
    login_account, refresh_account, register_account, share_vault_with_member, sync_vault_now,
};
use gema_sync::ws::run_vault_ws_listener;
use tempfile::TempDir;
use tokio::net::TcpListener;

async fn spawn_real_server(rate_limit: usize) -> (String, TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("gema-server.db");
    let mut cfg = ServerConfig::for_test(db_path.clone());
    cfg.auth_rate_limit_per_min = rate_limit;

    let db = ServerDb::open_file(&db_path).expect("open server db");
    let state = AppState {
        rate_limiter: AuthRateLimiter::new(cfg.auth_rate_limit_per_min),
        config: cfg,
        db,
        ws_hub: WsHub::new(),
        share_hub: ShareHub::new(),
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = serve(listener, state).await;
    });

    (format!("http://{addr}"), dir)
}

#[tokio::test]
async fn health_endpoints_invalid_login_and_auth_rate_limit() {
    let (base_url, _dir) = spawn_real_server(2).await;

    let sync_client = SyncClient::new().expect("client");
    assert!(sync_client.check_health(&base_url).await);

    let http = reqwest::Client::new();
    let hz = http
        .get(format!("{base_url}/healthz"))
        .send()
        .await
        .expect("healthz");
    assert!(hz.status().is_success());

    // Wrong credentials return 401 and exceed rate limit on the 3rd attempt (limit = 2/min).
    for expected_status in [401u16, 401u16, 429u16] {
        let resp = http
            .post(format!("{base_url}/api/v1/auth/login"))
            .json(&serde_json::json!({
                "email": "missing@example.com",
                "password": "invalid"
            }))
            .send()
            .await
            .expect("login request");
        assert_eq!(resp.status().as_u16(), expected_status);
    }
}

#[tokio::test]
async fn two_device_zero_knowledge_e2e_sync_against_real_server() {
    let (base_url, db_dir) = spawn_real_server(50).await;

    // Device A registers and creates encrypted items in its default vault.
    let store_a =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store_a");
    let cfg_a = register_account(
        &store_a,
        &base_url,
        "alice@example.com",
        "StrongPass!2026",
        "InfraOps",
    )
    .await
    .expect("register alice");
    assert_eq!(cfg_a.team_name.as_deref(), Some("InfraOps"));

    let vault_id = store_a.list_team_vaults().expect("vaults")[0].id.clone();

    let group = store_a
        .save_group(GroupInput {
            name: "ZeroKnowledgeProd".to_string(),
            vault_id: Some(vault_id.clone()),
            ..GroupInput::default()
        })
        .expect("group");
    let host = store_a
        .save_host(HostInput {
            label: "BastionEUWest".to_string(),
            address: "10.77.88.99".to_string(),
            group_id: Some(group.id.clone()),
            vault_id: Some(vault_id.clone()),
            ..HostInput::default()
        })
        .expect("host");
    store_a
        .save_snippet(SnippetInput {
            id: None,
            label: "RestartNginx".to_string(),
            text: "sudo systemctl reload nginx".to_string(),
            tags: vec![],
            vault_id: Some(vault_id.clone()),
        })
        .expect("snippet");
    let note = store_a
        .save_note(NoteInput {
            id: None,
            title: "SecretRunbook".to_string(),
            content: "Root recovery procedure".to_string(),
            tags: vec![],
            vault_id: Some(vault_id.clone()),
            host_id: None,
        })
        .expect("note");

    let push_a = sync_vault_now(&store_a, &vault_id)
        .await
        .expect("push from device A");
    assert_eq!(push_a.pushed, 4);
    assert_eq!(push_a.current_version, 1);

    // Server SQLite DB must contain NO plaintext host/group/snippet/note contents.
    let db_bytes = fs::read(db_dir.path().join("gema-server.db")).expect("read sqlite file");
    let db_lossy = String::from_utf8_lossy(&db_bytes);
    for secret_str in [
        "BastionEUWest",
        "10.77.88.99",
        "ZeroKnowledgeProd",
        "RestartNginx",
        "SecretRunbook",
        "Root recovery procedure",
    ] {
        assert!(
            !db_lossy.contains(secret_str),
            "plaintext leaked to server sqlite: {secret_str}"
        );
    }

    // Device B signs in fresh, recovers X25519 private key from server backup, and pulls all 4 items.
    let store_b =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store_b");
    let _cfg_b = login_account(&store_b, &base_url, "alice@example.com", "StrongPass!2026")
        .await
        .expect("login device B");
    let pull_b = sync_vault_now(&store_b, &vault_id)
        .await
        .expect("pull on device B");
    assert_eq!(pull_b.pulled, 4);
    assert_eq!(store_b.list_hosts().unwrap()[0].label, "BastionEUWest");
    assert_eq!(store_b.list_notes().unwrap()[0].title, "SecretRunbook");

    // Device B updates host label and deletes the note, then syncs back to Device A.
    store_b
        .save_host(HostInput {
            id: Some(host.id.clone()),
            label: "BastionEUWestUpdated".to_string(),
            address: "10.77.88.99".to_string(),
            group_id: Some(group.id.clone()),
            vault_id: Some(vault_id.clone()),
            ..HostInput::default()
        })
        .expect("update host B");
    store_b.delete_note(&note.id).expect("delete note B");

    let push_b = sync_vault_now(&store_b, &vault_id)
        .await
        .expect("push from device B");
    assert_eq!(push_b.pushed, 4);
    assert_eq!(push_b.current_version, 2);

    let pull_a = sync_vault_now(&store_a, &vault_id)
        .await
        .expect("pull on device A");
    assert_eq!(pull_a.pulled, 4);
    assert_eq!(
        store_a.list_hosts().unwrap()[0].label,
        "BastionEUWestUpdated"
    );
    assert!(store_a.list_notes().unwrap().is_empty());
}

#[tokio::test]
async fn team_invite_key_share_role_enforcement_and_live_websocket_push() {
    let (base_url, _dir) = spawn_real_server(50).await;

    // 1. Alice creates team & shared vault, and generates an invite code.
    let store_alice =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store_alice");
    let cfg_alice = register_account(
        &store_alice,
        &base_url,
        "alice@team.local",
        "AlicePass!2026",
        "CorePlatform",
    )
    .await
    .expect("register alice");
    let team_id = cfg_alice.team_id.clone().expect("team id");
    let shared_vault = create_shared_vault(&store_alice, &team_id, "ProdVault")
        .await
        .expect("create shared vault");
    let invite_code = generate_team_invite(&store_alice, &team_id)
        .await
        .expect("invite code");
    assert!(invite_code.starts_with("GEMA-"));

    // 2. Bob registers separately and joins Alice's team via the invite code.
    let store_bob =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store_bob");
    let _ = register_account(&store_bob, &base_url, "bob@team.local", "BobPass!2026", "")
        .await
        .expect("register bob");
    let joined_name = join_team_with_invite(&store_bob, &invite_code)
        .await
        .expect("bob joins team");
    assert_eq!(joined_name, "CorePlatform");

    // 3. Alice lists team members, finds Bob, and shares ProdVault key as "viewer".
    let members = fetch_team_members(&store_alice, &team_id)
        .await
        .expect("list team members");
    let bob_member = members
        .into_iter()
        .find(|m| m.email == "bob@team.local")
        .expect("bob in team members");

    share_vault_with_member(
        &store_alice,
        &shared_vault.id,
        &bob_member.id,
        &bob_member.public_key,
        "viewer",
    )
    .await
    .expect("share vault key with bob as viewer");

    // Bob refreshes account and now receives ProdVault encrypted key!
    let (_cfg_bob, bob_vaults) = refresh_account(&store_bob).await.expect("bob refresh");
    assert!(bob_vaults
        .iter()
        .any(|v| v.id == shared_vault.id && v.role.as_str() == "viewer"));

    // 4. Bob starts live WebSocket listener on ProdVault.
    let bob_token = store_bob.get_sync_token().unwrap().unwrap();
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let ws_task = tokio::spawn(run_vault_ws_listener(
        base_url.clone(),
        shared_vault.id.clone(),
        bob_token,
        ev_tx,
        cancel_rx,
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;

    // 5. Alice adds a host to ProdVault and syncs -> Bob receives WebSocket push event!
    store_alice
        .save_host(HostInput {
            label: "SharedDbPrimary".to_string(),
            address: "10.20.30.40".to_string(),
            vault_id: Some(shared_vault.id.clone()),
            ..HostInput::default()
        })
        .expect("save host alice");
    let push = sync_vault_now(&store_alice, &shared_vault.id)
        .await
        .expect("alice push");
    assert_eq!(push.pushed, 1);

    let ws_event = tokio::time::timeout(Duration::from_secs(3), ev_rx.recv())
        .await
        .expect("ws push timeout")
        .expect("ws event");
    assert_eq!(ws_event.vault_id, shared_vault.id);
    assert_eq!(ws_event.version, 1);

    // Bob pulls and decrypts SharedDbPrimary.
    let bob_pull = sync_vault_now(&store_bob, &shared_vault.id)
        .await
        .expect("bob pull");
    assert_eq!(bob_pull.pulled, 1);
    assert!(store_bob
        .list_hosts()
        .unwrap()
        .iter()
        .any(|h| h.label == "SharedDbPrimary"));

    // 6. Viewer cannot push writes: client skips push AND server rejects direct push with 403 Forbidden.
    store_bob
        .save_host(HostInput {
            label: "BobPendingHost".to_string(),
            address: "10.20.30.99".to_string(),
            vault_id: Some(shared_vault.id.clone()),
            ..HostInput::default()
        })
        .expect("local host bob");
    let viewer_sync = sync_vault_now(&store_bob, &shared_vault.id)
        .await
        .expect("viewer sync succeeds as pull-only");
    assert_eq!(viewer_sync.pushed, 0);

    let bob_tok = store_bob.get_sync_token().unwrap().unwrap();
    let direct_push_err = SyncClient::new()
        .expect("client")
        .sync_vault(
            &base_url,
            bob_tok.as_str(),
            &shared_vault.id,
            &gema_sync::client::ApiSyncRequest {
                last_version: 1,
                pushed_items: vec![gema_sync::client::ApiEncryptedItemInput {
                    id: "forged-item".to_string(),
                    entity_type: "host".to_string(),
                    ciphertext: "AAAA".to_string(),
                    nonce: "BBBB".to_string(),
                    deleted: false,
                }],
                key_epoch: Some(1),
            },
        )
        .await
        .expect_err("direct viewer push must be rejected with 403");
    assert!(
        direct_push_err.to_string().contains("Read-only"),
        "unexpected error: {direct_push_err}"
    );

    // 7. Alice upgrades Bob to "editor" -> Bob's pending host pushes cleanly!
    share_vault_with_member(
        &store_alice,
        &shared_vault.id,
        &bob_member.id,
        &bob_member.public_key,
        "editor",
    )
    .await
    .expect("upgrade bob to editor");
    let _ = refresh_account(&store_bob).await.expect("bob refresh role");
    let editor_push = sync_vault_now(&store_bob, &shared_vault.id)
        .await
        .expect("bob push as editor");
    assert_eq!(editor_push.pushed, 2);
    assert_eq!(editor_push.current_version, 2);

    let _ = cancel_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_task).await;
}
