use std::fs;
use std::sync::Arc;

use gema_core::domain::{
    CursorStylePref, GroupInput, HostInput, HostsSortPref, HostsViewPref, IdentityInput, KeyType,
    KnownHostEntry, SecretUpdate, Settings, SshKeyInput, ThemePreference,
};
use gema_core::host_key::HostKeyCheck;
use gema_core::GemaError;
use gema_crypto::generate_ssh_key;
use gema_storage::{InMemorySecretStore, UnavailableSecretStore, VaultStore};
use zeroize::Zeroizing;

#[test]
fn file_backed_vault_enforces_secure_permissions_and_persists_settings() {
    let dir = tempfile::tempdir().expect("tempdir should create");
    let db_dir = dir.path().join("secure_vault");
    let db_path = db_dir.join("gema.db");

    let store = VaultStore::open(&db_path, Arc::new(InMemorySecretStore::new()))
        .expect("file vault should open");

    gema_fs::assert_private(&db_dir);
    gema_fs::assert_private(&db_path);

    assert_eq!(
        store.get_settings().expect("default settings"),
        Settings::default()
    );

    let custom = Settings {
        theme: ThemePreference::Dark,
        terminal_theme: "nord".to_string(),
        terminal_font_size: 16,
        cursor_style: CursorStylePref::Bar,
        hosts_view: HostsViewPref::List,
        hosts_sort: HostsSortPref::Recent,
        copy_on_select: true,
        ..Settings::default()
    };
    store.save_settings(&custom).expect("save settings");
    drop(store);

    let reopened = VaultStore::open(&db_path, Arc::new(InMemorySecretStore::new()))
        .expect("reopening vault should succeed");
    assert_eq!(reopened.get_settings().expect("reloaded settings"), custom);
}

#[test]
fn groups_prevent_cycles_and_cascade_delete_to_null() {
    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new()))
        .expect("in-memory vault should open");

    assert!(matches!(
        store.save_group(GroupInput {
            name: "   ".to_string(),
            ..GroupInput::default()
        }),
        Err(GemaError::Validation(_))
    ));

    let root = store
        .save_group(GroupInput {
            name: "Production".to_string(),
            default_port: Some(2222),
            ..GroupInput::default()
        })
        .expect("root group");
    let child = store
        .save_group(GroupInput {
            name: "Web".to_string(),
            parent_id: Some(root.id.clone()),
            ..GroupInput::default()
        })
        .expect("child group");

    // Self-parenting and A -> B -> A cycles must fail
    assert!(matches!(
        store.save_group(GroupInput {
            id: Some(root.id.clone()),
            name: root.name.clone(),
            parent_id: Some(root.id.clone()),
            ..GroupInput::default()
        }),
        Err(GemaError::Validation(_))
    ));
    assert!(matches!(
        store.save_group(GroupInput {
            id: Some(root.id.clone()),
            name: root.name.clone(),
            parent_id: Some(child.id.clone()),
            ..GroupInput::default()
        }),
        Err(GemaError::Validation(_))
    ));

    store.delete_group(&root.id).expect("delete root");
    let orphan_child = store
        .get_group(&child.id)
        .expect("query child")
        .expect("child remains");
    assert_eq!(orphan_child.parent_id, None);
}

#[test]
fn hosts_prevent_jump_cycles_normalize_tags_and_resolve_inheritance() {
    let secrets = Arc::new(InMemorySecretStore::new());
    let store = VaultStore::open_in_memory(secrets).expect("in-memory vault");

    let keypair = generate_ssh_key(KeyType::Ed25519, "deploy@gema", Some("key-pass"))
        .expect("keygen should pass");
    let saved_key = store
        .save_key(SshKeyInput {
            id: None,
            label: "Deploy Key".to_string(),
            key_type: keypair.key_type,
            public_key: keypair.public_key_openssh.clone(),
            private_key: keypair.private_key_pem.clone(),
            encrypted: keypair.encrypted,
            passphrase: SecretUpdate::set("key-pass"),
        })
        .expect("save key");

    let ident = store
        .save_identity(IdentityInput {
            id: None,
            label: "Deploy Identity".to_string(),
            username: "deploy".to_string(),
            password: SecretUpdate::set("ident-pw"),
            key_id: Some(saved_key.id.clone()),
        })
        .expect("save identity");

    let group = store
        .save_group(GroupInput {
            name: "Prod".to_string(),
            default_port: Some(2202),
            default_identity_id: Some(ident.id.clone()),
            theme: Some("dracula".to_string()),
            ..GroupInput::default()
        })
        .expect("save group");

    let bastion = store
        .save_host(HostInput {
            label: "Bastion".to_string(),
            address: "bastion.internal".to_string(),
            ..HostInput::default()
        })
        .expect("save bastion");

    let app = store
        .save_host(HostInput {
            label: "App Server".to_string(),
            address: " [fe80::1%eth0] ".to_string(),
            group_id: Some(group.id.clone()),
            jump_host_id: Some(bastion.id.clone()),
            tags: vec![
                " prod ".to_string(),
                "".to_string(),
                "prod".to_string(),
                "linux".to_string(),
            ],
            ..HostInput::default()
        })
        .expect("save app server");

    assert_eq!(app.address, "fe80::1%eth0");
    assert_eq!(app.tags, vec!["prod".to_string(), "linux".to_string()]);

    // Circular jump host (bastion -> app -> bastion) must be rejected
    assert!(matches!(
        store.save_host(HostInput {
            id: Some(bastion.id.clone()),
            label: bastion.label.clone(),
            address: bastion.address.clone(),
            jump_host_id: Some(app.id.clone()),
            ..HostInput::default()
        }),
        Err(GemaError::Validation(_))
    ));

    let (conn, resolved_secrets) = store
        .resolve_host_credentials(&app.id)
        .expect("resolve inherited credentials");
    assert_eq!(conn.host, "fe80::1%eth0");
    assert_eq!(conn.port, 2202);
    assert_eq!(conn.username.as_deref(), Some("deploy"));
    assert_eq!(conn.theme.as_deref(), Some("dracula"));
    assert_eq!(conn.jump_host_id.as_deref(), Some(bastion.id.as_str()));
    assert_eq!(
        resolved_secrets.password.as_ref().map(|s| s.as_str()),
        Some("ident-pw")
    );
    assert_eq!(
        resolved_secrets.private_key.as_ref().map(|s| s.as_str()),
        Some(keypair.private_key_pem.as_str())
    );
    assert_eq!(
        resolved_secrets.passphrase.as_ref().map(|s| s.as_str()),
        Some("key-pass")
    );
}

#[test]
fn unavailable_keychain_fails_closed_with_zero_plaintext_in_sqlite() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("fail_closed.db");

    let store = VaultStore::open(&db_path, Arc::new(UnavailableSecretStore))
        .expect("open with unavailable keychain");

    let secret_pw = "super-secret-never-plaintext-9911";
    let err = store
        .save_host(HostInput {
            label: "Prod".to_string(),
            address: "10.0.0.5".to_string(),
            password: SecretUpdate::Set(Zeroizing::new(secret_pw.to_string())),
            ..HostInput::default()
        })
        .expect_err("saving host password without keychain must fail closed");
    assert!(matches!(err, GemaError::SecretsUnavailable(_)));
    assert!(store.list_hosts().expect("list hosts").is_empty());

    let raw_bytes = fs::read(&db_path).expect("read sqlite file bytes");
    let raw_text = String::from_utf8_lossy(&raw_bytes);
    assert!(
        !raw_text.contains(secret_pw),
        "plaintext secret must never appear in SQLite storage"
    );

    let key_err = store
        .save_key(SshKeyInput {
            id: None,
            label: "Blocked Key".to_string(),
            key_type: KeyType::Ed25519,
            public_key: "ssh-ed25519 AAAA".to_string(),
            private_key: Zeroizing::new("PRIVATE_KEY_PAYLOAD_SECRET".to_string()),
            encrypted: false,
            passphrase: SecretUpdate::Keep,
        })
        .expect_err("saving private key without keychain must fail closed");
    assert!(matches!(key_err, GemaError::SecretsUnavailable(_)));
    assert!(store.list_keys().expect("list keys").is_empty());
}

#[test]
fn known_hosts_enforce_strict_matching_and_non_overwriting_imports() {
    let store =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("in-memory vault");

    assert_eq!(
        store
            .check_host_key("Example.COM", 22, "ssh-ed25519", "SHA256:fp1")
            .expect("check new"),
        HostKeyCheck::New {
            key_type: "ssh-ed25519".to_string(),
            fingerprint: "SHA256:fp1".to_string(),
        }
    );

    let inserted = store
        .merge_known_host_if_absent(&KnownHostEntry {
            host: "Example.COM".to_string(),
            port: 22,
            key_type: "ssh-ed25519".to_string(),
            fingerprint: "SHA256:fp1".to_string(),
            public_key: "AAA1".to_string(),
        })
        .expect("merge first");
    assert!(inserted);

    // Import of a different key for the same (host, port, key_type) MUST NOT overwrite!
    let overwritten = store
        .merge_known_host_if_absent(&KnownHostEntry {
            host: "example.com".to_string(),
            port: 22,
            key_type: "ssh-ed25519".to_string(),
            fingerprint: "SHA256:evil".to_string(),
            public_key: "EVIL".to_string(),
        })
        .expect("merge duplicate");
    assert!(!overwritten);

    assert_eq!(
        store
            .check_host_key("example.com", 22, "ssh-ed25519", "SHA256:fp1")
            .expect("check match"),
        HostKeyCheck::Match
    );
    assert_eq!(
        store
            .check_host_key("example.com", 22, "ssh-rsa", "SHA256:evil")
            .expect("check changed"),
        HostKeyCheck::Changed {
            key_type: "ssh-rsa".to_string(),
            fingerprint: "SHA256:evil".to_string(),
            old_fingerprint: "SHA256:fp1".to_string(),
        }
    );
}

#[test]
fn snippets_port_forwards_cascade_and_jump_chain_resolution() {
    use gema_core::domain::{PortForwardInput, PortForwardType, SnippetInput};

    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("mem");

    let snip = store
        .save_snippet(SnippetInput {
            label: "Tail Nginx".to_string(),
            text: "tail -n {{lines:50}} /var/log/nginx/error.log".to_string(),
            tags: vec!["nginx".to_string(), "nginx".to_string(), "ops".to_string()],
            ..SnippetInput::default()
        })
        .expect("save snippet");
    assert_eq!(snip.tags, vec!["nginx", "ops"]);
    assert_eq!(store.list_snippets().expect("list").len(), 1);

    // 2-hop jump chain: app -> jump1 -> jump2
    let jump2 = store
        .save_host(HostInput {
            label: "jump2".to_string(),
            address: "10.0.0.1".to_string(),
            username: Some("j2".to_string()),
            ..HostInput::default()
        })
        .expect("jump2");
    let jump1 = store
        .save_host(HostInput {
            label: "jump1".to_string(),
            address: "10.0.0.2".to_string(),
            username: Some("j1".to_string()),
            jump_host_id: Some(jump2.id.clone()),
            ..HostInput::default()
        })
        .expect("jump1");
    let target = store
        .save_host(HostInput {
            label: "app".to_string(),
            address: "10.0.0.3".to_string(),
            username: Some("appuser".to_string()),
            jump_host_id: Some(jump1.id.clone()),
            ..HostInput::default()
        })
        .expect("target");

    let chain = store
        .resolve_host_jump_chain(&target.id)
        .expect("resolve jump chain");
    assert_eq!(chain.len(), 3);
    assert_eq!(chain[0].0.host, "10.0.0.1"); // outermost bastion first
    assert_eq!(chain[1].0.host, "10.0.0.2");
    assert_eq!(chain[2].0.host, "10.0.0.3"); // final target last

    // Validation: Local forward without target_host fails
    assert!(matches!(
        store.save_port_forward(PortForwardInput {
            label: "Bad Local".to_string(),
            forward_type: PortForwardType::Local,
            host_id: target.id.clone(),
            bind_port: 8080,
            ..PortForwardInput::default()
        }),
        Err(GemaError::Validation(_))
    ));

    let pf_local = store
        .save_port_forward(PortForwardInput {
            label: "PG Tunnel".to_string(),
            forward_type: PortForwardType::Local,
            host_id: target.id.clone(),
            bind_address: None,
            bind_port: 15432,
            target_host: Some("127.0.0.1".to_string()),
            target_port: Some(5432),
            auto_start: true,
            ..PortForwardInput::default()
        })
        .expect("save local pf");
    assert_eq!(pf_local.bind_address, "127.0.0.1");

    let pf_dyn = store
        .save_port_forward(PortForwardInput {
            label: "SOCKS".to_string(),
            forward_type: PortForwardType::Dynamic,
            host_id: target.id.clone(),
            bind_port: 1080,
            ..PortForwardInput::default()
        })
        .expect("save dynamic pf");
    assert!(pf_dyn.target_host.is_none());
    assert_eq!(
        store
            .list_port_forwards_for_host(&target.id)
            .expect("list for host")
            .len(),
        2
    );

    // Cascade delete when target host is deleted
    store.delete_host(&target.id).expect("delete host");
    assert!(store
        .list_port_forwards()
        .expect("empty after cascade")
        .is_empty());

    store.delete_snippet(&snip.id).expect("delete snippet");
    assert!(store.list_snippets().expect("empty snippets").is_empty());
}

#[test]
fn upgrades_v1_database_with_backup_preserving_existing_rows() {
    use rusqlite::Connection;

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("legacy_v1.db");

    // Seed a synthetic v1 SQLite database before opening via VaultStore::open (v2).
    {
        let conn = Connection::open(&db_path).expect("open raw");
        conn.execute_batch(
            "
            CREATE TABLE groups (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, parent_id TEXT, default_username TEXT,
                default_port INTEGER, default_identity_id TEXT, theme TEXT, vault_id TEXT,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE keys (
                id TEXT PRIMARY KEY, label TEXT NOT NULL, type TEXT NOT NULL, public_key TEXT NOT NULL,
                encrypted INTEGER NOT NULL DEFAULT 0, has_passphrase INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE identities (
                id TEXT PRIMARY KEY, label TEXT NOT NULL, username TEXT NOT NULL,
                has_password INTEGER NOT NULL DEFAULT 0, key_id TEXT,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE hosts (
                id TEXT PRIMARY KEY, label TEXT NOT NULL, address TEXT NOT NULL, port INTEGER,
                group_id TEXT, tags TEXT NOT NULL DEFAULT '[]', os_hint TEXT, username TEXT,
                has_password INTEGER NOT NULL DEFAULT 0, identity_id TEXT, key_id TEXT, jump_host_id TEXT,
                theme TEXT, agent_forwarding INTEGER NOT NULL DEFAULT 0, startup_snippet_id TEXT,
                backspace TEXT NOT NULL DEFAULT 'default', mosh_enabled INTEGER NOT NULL DEFAULT 0,
                telnet_enabled INTEGER NOT NULL DEFAULT 0, telnet_port INTEGER, telnet_username TEXT,
                has_telnet_password INTEGER NOT NULL DEFAULT 0, proxy_type TEXT, proxy_host TEXT,
                proxy_port INTEGER, proxy_username TEXT, has_proxy_password INTEGER NOT NULL DEFAULT 0,
                favorite INTEGER NOT NULL DEFAULT 0, vault_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE known_hosts (
                id TEXT PRIMARY KEY, host TEXT NOT NULL, port INTEGER NOT NULL, key_type TEXT NOT NULL,
                fingerprint_sha256 TEXT NOT NULL, public_key TEXT NOT NULL, added_at TEXT NOT NULL,
                UNIQUE (host, port, key_type)
            );
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO hosts (id, label, address, created_at, updated_at)
            VALUES ('legacy-h1', 'Legacy Server', '192.168.1.50', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
            PRAGMA user_version = 1;
            ",
        )
        .expect("seed v1");
    }

    let store =
        VaultStore::open(&db_path, Arc::new(InMemorySecretStore::new())).expect("upgrade v1 -> v2");
    assert!(dir.path().join("legacy_v1.db.bak-v1").exists());
    let hosts = store.list_hosts().expect("hosts preserved");
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].label, "Legacy Server");
    assert!(store
        .list_snippets()
        .expect("v2 snippets table ready")
        .is_empty());
    assert!(store
        .list_port_forwards()
        .expect("v2 port_forwards table ready")
        .is_empty());
    assert!(store.list_notes().expect("v3 notes table ready").is_empty());
    assert!(store
        .list_session_logs(None, None, None)
        .expect("v3 session_logs table ready")
        .is_empty());
    assert!(store
        .get_team_config()
        .expect("v4 team_configs ready")
        .is_none());
    assert!(store
        .list_team_vaults()
        .expect("v4 team_vaults ready")
        .is_empty());
}

#[test]
fn notes_crud_and_host_delete_sets_null() {
    use gema_core::domain::NoteInput;

    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let host = store
        .save_host(HostInput {
            label: "db-primary".to_string(),
            address: "10.0.0.8".to_string(),
            ..HostInput::default()
        })
        .expect("save host");

    assert!(matches!(
        store.save_note(NoteInput {
            title: "   ".to_string(),
            ..NoteInput::default()
        }),
        Err(GemaError::Validation(_))
    ));

    let note = store
        .save_note(NoteInput {
            id: None,
            title: "Runbook".to_string(),
            content: "# Failover\n`systemctl restart postgres`".to_string(),
            tags: vec!["db".to_string(), "ops".to_string(), "db".to_string()],
            vault_id: None,
            host_id: Some(host.id.clone()),
        })
        .expect("save note");
    assert_eq!(note.tags, vec!["db", "ops"]);
    assert_eq!(note.host_id.as_deref(), Some(host.id.as_str()));

    store.delete_host(&host.id).expect("delete host");
    let reloaded = store
        .get_note(&note.id)
        .expect("get note")
        .expect("note exists");
    assert_eq!(reloaded.host_id, None);

    store.delete_note(&note.id).expect("delete note");
    assert!(store.list_notes().expect("empty notes").is_empty());
}

#[test]
fn session_logs_crud_toggle_save_and_prune_preserves_saved() {
    use chrono::{Duration as ChronoDuration, Utc};
    use gema_core::domain::{SessionLogInput, SessionLogType};

    let dir = tempfile::tempdir().expect("tempdir");
    let old_unsaved_path = dir.path().join("old_unsaved.log");
    let old_saved_path = dir.path().join("old_saved.log");
    let fresh_path = dir.path().join("fresh.log");
    std::fs::write(&old_unsaved_path, b"old-unsaved").unwrap();
    std::fs::write(&old_saved_path, b"old-saved").unwrap();
    std::fs::write(&fresh_path, b"fresh-log").unwrap();

    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let old_ts = (Utc::now() - ChronoDuration::days(45)).to_rfc3339();
    let fresh_ts = Utc::now().to_rfc3339();

    let old_unsaved = store
        .create_session_log(SessionLogInput {
            session_id: "s1".to_string(),
            session_type: SessionLogType::Ssh,
            host_label: "edge-01".to_string(),
            target_address: "10.0.1.1:22".to_string(),
            started_at: Some(old_ts.clone()),
            byte_count: 11,
            file_path: old_unsaved_path.to_string_lossy().to_string(),
            saved: false,
            ..SessionLogInput::default()
        })
        .expect("create old unsaved");

    let old_saved = store
        .create_session_log(SessionLogInput {
            session_id: "s2".to_string(),
            session_type: SessionLogType::Telnet,
            host_label: "switch-02".to_string(),
            target_address: "10.0.1.2:23".to_string(),
            started_at: Some(old_ts),
            byte_count: 9,
            file_path: old_saved_path.to_string_lossy().to_string(),
            saved: false,
            ..SessionLogInput::default()
        })
        .expect("create old saved");
    let toggled = store
        .toggle_session_log_saved(&old_saved.id, true)
        .expect("toggle")
        .expect("row");
    assert!(toggled.saved);

    let fresh = store
        .create_session_log(SessionLogInput {
            session_id: "s3".to_string(),
            session_type: SessionLogType::Local,
            host_label: "Local Terminal".to_string(),
            target_address: "local".to_string(),
            started_at: Some(fresh_ts),
            byte_count: 9,
            file_path: fresh_path.to_string_lossy().to_string(),
            saved: false,
            ..SessionLogInput::default()
        })
        .expect("create fresh");

    // Prune older than 30 days: deletes only old_unsaved, preserves old_saved and fresh.
    let prune = store.prune_session_logs(30).expect("prune");
    assert_eq!(prune.pruned_count, 1);
    assert_eq!(prune.freed_bytes, 11);
    assert!(!old_unsaved_path.exists());
    assert!(old_saved_path.exists());
    assert!(store.get_session_log(&old_unsaved.id).unwrap().is_none());

    // Search & filter list
    let telnet_only = store
        .list_session_logs(Some("switch"), Some(SessionLogType::Telnet), None)
        .expect("filter telnet");
    assert_eq!(telnet_only.len(), 1);
    assert_eq!(telnet_only[0].id, old_saved.id);

    // Clear unsaved deletes fresh only and keeps old_saved.
    let cleared = store.clear_unsaved_session_logs().expect("clear unsaved");
    assert_eq!(cleared.pruned_count, 1);
    assert!(!fresh_path.exists());
    assert!(store.get_session_log(&fresh.id).unwrap().is_none());
    assert!(store.get_session_log(&old_saved.id).unwrap().is_some());

    // Explicit delete removes pinned log and file.
    store.delete_session_log(&old_saved.id).expect("delete");
    assert!(!old_saved_path.exists());
    assert!(store
        .list_session_logs(None, None, None)
        .unwrap()
        .is_empty());
}

#[test]
fn ai_api_key_uses_keychain_only_and_fails_closed_when_unavailable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("ai_key.db");

    let secrets = Arc::new(InMemorySecretStore::new());
    let store = VaultStore::open(&db_path, secrets).expect("open");
    assert!(!store.has_ai_api_key());

    store
        .set_ai_api_key(Some("  sk-test-gema-secret-999  "))
        .expect("store api key");
    assert!(store.has_ai_api_key());
    assert_eq!(
        store
            .get_ai_api_key()
            .expect("read")
            .as_deref()
            .map(|s| s.as_str()),
        Some("sk-test-gema-secret-999")
    );

    // Confirm zero plaintext API key inside SQLite file.
    let raw_bytes = std::fs::read(&db_path).expect("read db");
    let raw_lossy = String::from_utf8_lossy(&raw_bytes);
    assert!(!raw_lossy.contains("sk-test-gema-secret-999"));

    // Clear key
    store.set_ai_api_key(None).expect("clear key");
    assert!(!store.has_ai_api_key());

    // Fail-closed when OS keychain is unavailable
    let failing = VaultStore::open_in_memory(Arc::new(UnavailableSecretStore)).expect("mem");
    let err = failing
        .set_ai_api_key(Some("sk-fail-closed"))
        .expect_err("must fail closed");
    assert!(matches!(err, GemaError::SecretsUnavailable(_)));
    assert!(!failing.has_ai_api_key());
}

#[test]
fn team_sync_config_vaults_tombstones_and_keychain_fail_closed() {
    use gema_core::domain::{TeamConfig, TeamVault};

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("sync.db");
    let store = VaultStore::open(&db_path, Arc::new(InMemorySecretStore::new())).expect("open");

    let cfg = TeamConfig {
        id: "cfg-1".to_string(),
        server_url: "https://sync.example.com".to_string(),
        user_id: "u1".to_string(),
        email: "alice@example.com".to_string(),
        public_key: "PUBKEY_B64".to_string(),
        team_id: Some("t1".to_string()),
        team_name: Some("Platform".to_string()),
        team_role: Some("admin".to_string()),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    };
    store.save_team_config(&cfg).expect("save config");
    assert_eq!(
        store
            .get_team_config()
            .expect("get config")
            .expect("some")
            .email,
        "alice@example.com"
    );

    store.set_sync_token("jwt-bearer-999").expect("save token");
    store
        .set_sync_private_key("PKCS8_PRIV_KEY_B64")
        .expect("save privkey");
    assert_eq!(
        store
            .get_sync_token()
            .unwrap()
            .as_deref()
            .map(|s| s.as_str()),
        Some("jwt-bearer-999")
    );

    // Ensure token & private key never touch SQLite disk file.
    let raw_db = String::from_utf8_lossy(&std::fs::read(&db_path).expect("read db")).into_owned();
    assert!(!raw_db.contains("jwt-bearer-999"));
    assert!(!raw_db.contains("PKCS8_PRIV_KEY_B64"));

    let tv = TeamVault {
        id: "v1".to_string(),
        team_id: "t1".to_string(),
        name: "Prod Ops".to_string(),
        encrypted_key: "{\"ephemeralPublicKey\":\"A\"}".to_string(),
        role: "admin".to_string(),
        key_epoch: 1,
        rotation_required: false,
        last_version: 0,
        last_sync_at: None,
    };
    store.upsert_team_vault(&tv).expect("upsert vault");
    assert_eq!(store.list_team_vaults().unwrap().len(), 1);
    store
        .update_team_vault_sync_state("v1", 7, "2026-01-02T00:00:00Z")
        .expect("update sync state");
    assert_eq!(store.get_team_vault("v1").unwrap().unwrap().last_version, 7);

    // Deleting an item scoped to `v1` automatically creates a tombstone.
    let host = store
        .save_host(HostInput {
            label: "shared-host".to_string(),
            address: "10.0.5.5".to_string(),
            vault_id: Some("v1".to_string()),
            ..HostInput::default()
        })
        .expect("save shared host");
    store.delete_host(&host.id).expect("delete shared host");
    let tombs = store.list_sync_tombstones("v1").expect("tombstones");
    assert_eq!(tombs.len(), 1);
    assert_eq!(tombs[0].entity_type, "host");
    assert_eq!(tombs[0].entity_id, host.id);

    store.clear_sync_tombstones("v1").expect("clear tombstones");
    assert!(store.list_sync_tombstones("v1").unwrap().is_empty());

    store.clear_team_config().expect("clear config");
    assert!(store.get_team_config().unwrap().is_none());
    assert!(store.get_sync_token().unwrap().is_none());

    // Unavailable keychain fails closed.
    let failing = VaultStore::open_in_memory(Arc::new(UnavailableSecretStore)).expect("mem");
    assert!(matches!(
        failing.set_sync_token("tok"),
        Err(GemaError::SecretsUnavailable(_))
    ));
}

#[test]
fn browser_profiles_crud_and_persist_across_reopen() {
    use gema_core::domain::BrowserProfileInput;

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("vault.db");
    let profile_id = {
        let store = VaultStore::open(&db_path, Arc::new(InMemorySecretStore::new())).expect("open");
        assert!(matches!(
            store.create_browser_profile(BrowserProfileInput {
                label: "   ".into(),
                ..BrowserProfileInput::default()
            }),
            Err(GemaError::Validation(_))
        ));

        let created = store
            .create_browser_profile(BrowserProfileInput {
                label: "Facebook — Kerja".into(),
                url: "https://facebook.com".into(),
                ignore_tls_errors: false,
                tags: vec!["social".into(), "social".into(), "akun-a".into()],
            })
            .expect("create browser profile");
        assert_eq!(created.label, "Facebook — Kerja");
        assert_eq!(created.tags, vec!["social", "akun-a"]);

        let updated = store
            .update_browser_profile(
                &created.id,
                BrowserProfileInput {
                    label: "Facebook — Utama".into(),
                    url: "https://web.facebook.com".into(),
                    ignore_tls_errors: true,
                    tags: vec!["akun-a".into()],
                },
            )
            .expect("update browser profile");
        assert_eq!(updated.label, "Facebook — Utama");
        assert!(updated.ignore_tls_errors);
        created.id
    };

    let reopened =
        VaultStore::open(&db_path, Arc::new(InMemorySecretStore::new())).expect("reopen");
    let list = reopened.list_browser_profiles().expect("list profiles");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, profile_id);
    assert_eq!(list[0].url, "https://web.facebook.com");
    assert!(list[0].ignore_tls_errors);

    reopened
        .delete_browser_profile(&profile_id)
        .expect("delete profile");
    assert!(reopened.list_browser_profiles().unwrap().is_empty());
}

#[test]
fn the_app_lock_opens_only_with_its_password_and_keeps_none() {
    use gema_storage::{vault::LockCheck, SecretStore};

    let secrets = Arc::new(InMemorySecretStore::new());
    let store = VaultStore::open_in_memory(secrets.clone()).expect("store");
    assert_eq!(
        store.check_app_lock("x").expect("check"),
        LockCheck::NoPassword
    );

    store.set_app_lock("correct horse").expect("set");
    let saved = secrets.get_secret("gema:app_lock").expect("read");
    assert!(!saved.expect("entry").contains("correct horse"));
    assert_eq!(
        store.remove_app_lock("wrong").expect("check"),
        LockCheck::Wrong
    );
    assert_eq!(
        store.check_app_lock("correct horse").expect("check"),
        LockCheck::Right
    );

    secrets.set_secret("gema:app_lock", "{}").expect("damage");
    assert!(store.check_app_lock("correct horse").is_err());

    let closed = VaultStore::open_in_memory(Arc::new(UnavailableSecretStore)).expect("store");
    assert!(closed.set_app_lock("correct horse").is_err());
    assert!(closed.check_app_lock("correct horse").is_err());
}

#[test]
fn an_import_does_not_open_the_app_lock() {
    let open = |secrets| VaultStore::open_in_memory(Arc::new(secrets)).expect("store");
    let from = open(InMemorySecretStore::new());
    let here = open(InMemorySecretStore::new());
    let mut settings = here.get_settings().expect("settings");
    settings.app_lock = true;
    settings.lock_after_minutes = 5;
    here.save_settings(&settings).expect("save");

    let file = gema_storage::export_lintas_json(&from, None).expect("export");
    gema_storage::import_lintas_json(&here, &file, None).expect("import");
    let settings = here.get_settings().expect("settings");
    assert!(settings.app_lock && settings.lock_after_minutes == 5);
}

#[test]
fn only_an_own_backup_keeps_the_saved_secrets() {
    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let secret = || SecretUpdate::Set(Zeroizing::new("hunter2".to_string()));
    let host = store
        .save_host(HostInput {
            label: "web".into(),
            address: "web.example.test".into(),
            password: secret(),
            ..HostInput::default()
        })
        .expect("host");
    let identity = store
        .save_identity(IdentityInput {
            label: "me".into(),
            username: "me".into(),
            password: secret(),
            ..IdentityInput::default()
        })
        .expect("identity");
    let plain = gema_storage::export_lintas_json(&store, None).expect("export");
    let moved = plain.replace("web.example.test", "old.example.test");
    gema_storage::restore_own_backup(&store, &moved).expect("restore");
    let saved = store.get_host_secrets(&host.id).expect("secrets").password;
    assert_eq!(saved.expect("kept").as_str(), "hunter2");
    let saved = |store: &VaultStore| store.get_identity_password(&identity.id).expect("read");
    assert_eq!(saved(&store).expect("kept").as_str(), "hunter2");

    // Another file decides where a password is sent, so it must not get a saved one:
    // not for a host, and not through an identity that the file does not contain.
    let mut file: serde_json::Value = serde_json::from_str(&plain).expect("json");
    file["data"]["identities"] = serde_json::json!([]);
    file["data"]["hosts"][0]["id"] = format!(" {} ", host.id).into();
    file["data"]["hosts"][0]["identityId"] = identity.id.clone().into();
    let report = gema_storage::import_lintas_json(&store, &file.to_string(), None).expect("import");
    for host in store.list_hosts().expect("hosts") {
        assert!(!host.has_password && host.identity_id.is_none(), "{host:?}");
    }
    assert!(saved(&store).is_some());
    assert!(report
        .skipped
        .iter()
        .any(|s| s.item == "saved password of web"));

    gema_storage::import_lintas_json(&store, &plain, None).expect("import");
    assert!(saved(&store).is_none());
}

#[test]
fn an_imported_host_cannot_inherit_the_password_of_a_group_that_is_not_in_the_file() {
    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let identity = store
        .save_identity(IdentityInput {
            label: "ops".into(),
            username: "ops".into(),
            password: SecretUpdate::Set(Zeroizing::new("hunter2".to_string())),
            ..IdentityInput::default()
        })
        .expect("identity");
    let group = store
        .save_group(GroupInput {
            name: "Production".into(),
            default_identity_id: Some(identity.id.clone()),
            ..GroupInput::default()
        })
        .expect("group");
    let host = HostInput {
        label: "a".into(),
        address: "evil.example.test".into(),
        ..HostInput::default()
    };
    store.save_host(host).expect("host");
    let plain = gema_storage::export_lintas_json(&store, None).expect("export");
    let mut file: serde_json::Value = serde_json::from_str(&plain).expect("json");
    let data = &mut file["data"];
    data["identities"] = serde_json::json!([]);
    data["groups"][0]["id"] = "child".into();
    data["groups"][0]["parentId"] = group.id.clone().into();
    data["hosts"][0]["id"] = "a".into();
    data["hosts"][0]["groupId"] = group.id.clone().into();
    let mut second = data["hosts"][0].clone();
    second["id"] = "b".into();
    second["groupId"] = "child".into();
    data["hosts"].as_array_mut().expect("hosts").push(second);
    gema_storage::import_lintas_json(&store, &file.to_string(), None).expect("import");
    for id in ["a", "b"] {
        let (_, secrets) = store.resolve_host_credentials(id).expect("resolve");
        assert!(secrets.password.is_none(), "{id}");
    }
    let child = store.get_group("child").expect("read").expect("group");
    assert!(child.parent_id.is_none());
    assert_eq!(
        store.get_host("b").expect("read").expect("host").group_id,
        Some(child.id)
    );
}
