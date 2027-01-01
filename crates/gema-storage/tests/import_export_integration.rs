use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use gema_core::domain::{
    GroupInput, HostInput, IdentityInput, KeyType, KnownHostEntry, SecretUpdate, Settings,
    SshKeyInput, ThemePreference,
};
use gema_core::GemaError;
use gema_crypto::{generate_ssh_key, InspectOutcome};
use gema_storage::{
    export_lintas_json, import_known_hosts_text, import_lintas_json, import_ssh_config_text,
    parse_known_hosts_file, parse_ssh_config, InMemorySecretStore, UnavailableSecretStore,
    VaultStore,
};
use serde_json::Value;

#[test]
fn plain_lintas_export_omits_all_secrets_and_round_trips_metadata() {
    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let pair = generate_ssh_key(KeyType::Ed25519, "plain@test", None).expect("keygen");
    let saved_key = store
        .save_key(SshKeyInput {
            id: None,
            label: "plain-key".to_string(),
            key_type: KeyType::Ed25519,
            public_key: pair.public_key_openssh.clone(),
            private_key: pair.private_key_pem.clone(),
            encrypted: false,
            passphrase: SecretUpdate::Clear,
        })
        .expect("save key");

    let ident = store
        .save_identity(IdentityInput {
            id: None,
            label: "ops".to_string(),
            username: "deploy".to_string(),
            password: SecretUpdate::set("ident-secret-pw"),
            key_id: Some(saved_key.id.clone()),
        })
        .expect("save identity");

    let group = store
        .save_group(GroupInput {
            name: "Production".to_string(),
            default_port: Some(2222),
            default_identity_id: Some(ident.id.clone()),
            ..GroupInput::default()
        })
        .expect("save group");

    store
        .save_host(HostInput {
            label: "api-01".to_string(),
            address: "api-01.internal".to_string(),
            group_id: Some(group.id.clone()),
            password: SecretUpdate::set("host-secret-pw"),
            proxy_password: SecretUpdate::set("proxy-secret-pw"),
            ..HostInput::default()
        })
        .expect("save host");

    let key_b64 = pair
        .public_key_openssh
        .split_whitespace()
        .nth(1)
        .expect("pub base64")
        .to_string();
    store
        .upsert_known_host(&KnownHostEntry {
            host: "api-01.internal".to_string(),
            port: 2222,
            key_type: "ssh-ed25519".to_string(),
            fingerprint: pair.fingerprint_sha256.clone(),
            public_key: key_b64,
        })
        .expect("known host");

    let settings = Settings {
        theme: ThemePreference::Dark,
        terminal_font_size: 16,
        ..Settings::default()
    };
    store.save_settings(&settings).expect("save settings");

    let json = export_lintas_json(&store, None).expect("plain export");
    assert!(!json.contains("host-secret-pw"));
    assert!(!json.contains("proxy-secret-pw"));
    assert!(!json.contains("ident-secret-pw"));
    assert!(!json.contains("OPENSSH PRIVATE KEY"));

    let target = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("target");
    let report = import_lintas_json(&target, &json, None).expect("import plain");
    assert_eq!(report.imported, 4); // identity + group + host + known_host
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.item == "key plain-key" && s.reason == "exported without secrets"),
        "expected secret-less key skip: {:?}",
        report.skipped
    );

    assert_eq!(target.list_groups().expect("groups").len(), 1);
    assert_eq!(target.list_hosts().expect("hosts").len(), 1);
    assert_eq!(target.list_known_hosts().expect("known_hosts").len(), 1);
    let loaded_settings = target.get_settings().expect("settings");
    assert_eq!(loaded_settings.theme, ThemePreference::Dark);
    assert_eq!(loaded_settings.terminal_font_size, 16);
}

#[test]
fn password_encrypted_lintas_export_round_trips_secrets_and_hierarchy() {
    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let pair =
        generate_ssh_key(KeyType::Ed25519, "enc@test", Some("key-pass-123")).expect("keygen");
    let key = store
        .save_key(SshKeyInput {
            id: None,
            label: "deploy-key".to_string(),
            key_type: KeyType::Ed25519,
            public_key: pair.public_key_openssh.clone(),
            private_key: pair.private_key_pem.clone(),
            encrypted: true,
            passphrase: SecretUpdate::set("key-pass-123"),
        })
        .expect("save key");
    let (certificate, _) = gema_crypto::test_utils::user_certificate(
        &pair.public_key_openssh,
        "deploy",
        i64::MAX as u64,
    );
    store
        .set_key_certificate(&key.id, &certificate)
        .expect("certificate");

    let ident = store
        .save_identity(IdentityInput {
            id: None,
            label: "ops-id".to_string(),
            username: "ops".to_string(),
            password: SecretUpdate::set("ops-pw"),
            key_id: Some(key.id.clone()),
        })
        .expect("save identity");

    let parent_group = store
        .save_group(GroupInput {
            name: "Cloud".to_string(),
            default_username: Some("cloudadmin".to_string()),
            ..GroupInput::default()
        })
        .expect("parent group");
    let child_group = store
        .save_group(GroupInput {
            name: "Edge".to_string(),
            parent_id: Some(parent_group.id.clone()),
            ..GroupInput::default()
        })
        .expect("child group");

    let bastion = store
        .save_host(HostInput {
            label: "bastion".to_string(),
            address: "bastion.example.com".to_string(),
            username: Some("jump".to_string()),
            password: SecretUpdate::set("bastion-pw"),
            ..HostInput::default()
        })
        .expect("bastion");

    let target_host = store
        .save_host(HostInput {
            label: "app".to_string(),
            address: "10.0.1.50".to_string(),
            group_id: Some(child_group.id.clone()),
            jump_host_id: Some(bastion.id.clone()),
            tags: vec!["prod".to_string(), "web".to_string()],
            identity_id: Some(ident.id.clone()),
            password: SecretUpdate::set("app-pw"),
            ..HostInput::default()
        })
        .expect("app host");

    let encrypted_json =
        export_lintas_json(&store, Some("archive-pass")).expect("encrypted export");
    assert!(!encrypted_json.contains("key-pass-123"));
    assert!(!encrypted_json.contains("ops-pw"));
    assert!(!encrypted_json.contains("bastion-pw"));
    assert!(!encrypted_json.contains("app-pw"));
    assert!(!encrypted_json.contains("OPENSSH PRIVATE KEY"));

    // Reject missing or wrong password
    assert!(matches!(
        import_lintas_json(
            &VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("tmp"),
            &encrypted_json,
            None,
        ),
        Err(GemaError::AuthFailed(_))
    ));
    assert!(matches!(
        import_lintas_json(
            &VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("tmp"),
            &encrypted_json,
            Some("wrong-archive-pass"),
        ),
        Err(GemaError::AuthFailed(_))
    ));

    let dest = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("dest");
    let report =
        import_lintas_json(&dest, &encrypted_json, Some("archive-pass")).expect("encrypted import");
    assert!(
        report.skipped.is_empty(),
        "unexpected skipped: {:?}",
        report.skipped
    );
    assert_eq!(report.imported, 6); // 1 key + 1 identity + 2 groups + 2 hosts

    let restored = dest.get_key(&key.id).expect("get key").expect("key");
    assert_eq!(restored.certificate.as_deref(), Some(certificate.as_str()));
    let restored_key = dest.get_key_secrets(&key.id).expect("key secrets");
    assert_eq!(
        restored_key.private_key.as_str(),
        pair.private_key_pem.as_str()
    );
    assert_eq!(
        restored_key.passphrase.as_deref().map(String::as_str),
        Some("key-pass-123")
    );
    assert!(matches!(
        gema_crypto::inspect_private_key(
            restored_key.private_key.as_str(),
            restored_key.passphrase.as_deref().map(String::as_str),
        ),
        InspectOutcome::Ready(_)
    ));

    let restored_host = dest
        .get_host(&target_host.id)
        .expect("get host")
        .expect("exists");
    assert_eq!(
        restored_host.jump_host_id.as_deref(),
        Some(bastion.id.as_str())
    );
    assert_eq!(restored_host.tags, vec!["prod", "web"]);

    let (_conn, secrets) = dest
        .resolve_host_credentials(&target_host.id)
        .expect("resolve restored creds");
    assert_eq!(
        secrets.password.as_deref().map(String::as_str),
        Some("app-pw")
    );
    assert_eq!(
        secrets.private_key.as_deref().map(String::as_str),
        Some(pair.private_key_pem.as_str())
    );
    assert_eq!(
        secrets.passphrase.as_deref().map(String::as_str),
        Some("key-pass-123")
    );
}

#[test]
fn lint_import_recomputes_forged_fingerprints_and_never_overwrites_trusted_known_hosts() {
    let source = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("source");
    let trusted_pair = generate_ssh_key(KeyType::Ed25519, "trusted", None).expect("trusted");
    let other_pair = generate_ssh_key(KeyType::Ed25519, "other", None).expect("other");

    let trusted_b64 = trusted_pair
        .public_key_openssh
        .split_whitespace()
        .nth(1)
        .expect("b64")
        .to_string();
    let other_b64 = other_pair
        .public_key_openssh
        .split_whitespace()
        .nth(1)
        .expect("b64")
        .to_string();

    source
        .upsert_known_host(&KnownHostEntry {
            host: "prod.example.com".to_string(),
            port: 22,
            key_type: "ssh-ed25519".to_string(),
            fingerprint: other_pair.fingerprint_sha256.clone(),
            public_key: other_b64.clone(),
        })
        .expect("seed export source");

    let exported = export_lintas_json(&source, None).expect("export");
    // Forge the fingerprint field in JSON to a fake value.
    let mut doc: Value = serde_json::from_str(&exported).expect("parse json");
    doc["data"]["knownHosts"][0]["fingerprint"] = Value::String("SHA256:FORGED-VALUE".to_string());
    let forged_json = serde_json::to_string(&doc).expect("reserialize");

    // On a fresh vault, importing recomputes SHA-256 from publicKey (ignoring forged fingerprint).
    let fresh = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("fresh");
    import_lintas_json(&fresh, &forged_json, None).expect("import forged");
    let stored = fresh
        .find_known_hosts("prod.example.com", 22)
        .expect("find known");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].fingerprint, other_pair.fingerprint_sha256);

    // On a vault with an existing trusted key, importing NEVER overwrites it.
    let guarded =
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("guarded");
    guarded
        .upsert_known_host(&KnownHostEntry {
            host: "prod.example.com".to_string(),
            port: 22,
            key_type: "ssh-ed25519".to_string(),
            fingerprint: trusted_pair.fingerprint_sha256.clone(),
            public_key: trusted_b64,
        })
        .expect("trusted");

    let report = import_lintas_json(&guarded, &forged_json, None).expect("import into guarded");
    assert!(report
        .skipped
        .iter()
        .any(|s| s.reason == "existing trusted host key preserved"));
    let still_trusted = guarded
        .find_known_hosts("prod.example.com", 22)
        .expect("still trusted");
    assert_eq!(
        still_trusted[0].fingerprint,
        trusted_pair.fingerprint_sha256
    );
}

#[test]
fn import_into_unavailable_keychain_fails_closed_for_secrets_without_losing_metadata() {
    let source = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("source");
    let pair = generate_ssh_key(KeyType::Ed25519, "k", None).expect("keygen");
    source
        .save_key(SshKeyInput {
            id: None,
            label: "k1".to_string(),
            key_type: KeyType::Ed25519,
            public_key: pair.public_key_openssh,
            private_key: pair.private_key_pem,
            encrypted: false,
            passphrase: SecretUpdate::Clear,
        })
        .expect("save key");
    source
        .save_identity(IdentityInput {
            id: None,
            label: "id1".to_string(),
            username: "admin".to_string(),
            password: SecretUpdate::set("id-secret"),
            key_id: None,
        })
        .expect("save identity");
    source
        .save_host(HostInput {
            label: "srv1".to_string(),
            address: "10.1.2.3".to_string(),
            password: SecretUpdate::set("srv-secret"),
            ..HostInput::default()
        })
        .expect("save host");

    let encrypted = export_lintas_json(&source, Some("pw")).expect("export");
    let locked =
        VaultStore::open_in_memory(Arc::new(UnavailableSecretStore)).expect("locked store");
    let report = import_lintas_json(&locked, &encrypted, Some("pw")).expect("graceful import");

    assert!(report.skipped.iter().any(|s| s.item == "key k1"));
    assert!(report.skipped.iter().any(|s| s.item == "identity id1"));
    assert!(report.skipped.iter().any(|s| s.item == "host srv1"));

    let hosts = locked.list_hosts().expect("hosts preserved");
    assert_eq!(hosts.len(), 1);
    assert!(!hosts[0].has_password);
}

#[test]
fn parses_and_imports_openssh_config_with_includes_wildcards_negation_and_proxy_jump() {
    let home = PathBuf::from("/home/tester");
    let mut files: HashMap<PathBuf, String> = HashMap::new();
    let bastion_pair = generate_ssh_key(KeyType::Ed25519, "bastion", None).expect("keygen");
    files.insert(
        home.join(".ssh/id_bastion"),
        bastion_pair.private_key_pem.to_string(),
    );
    files.insert(
        home.join(".ssh/conf.d/prod.conf"),
        r#"
Host app-prod
    HostName 10.20.30.40
    Port 2222
    ProxyJump bastion
"#
        .to_string(),
    );

    let config_text = r#"
# Top comment
Include conf.d/prod.conf
Include conf.d/*.conf
Include missing.conf

Match host *.internal
    User ignored

Host bastion
    HostName bastion.example.com
    User jumpuser
    IdentityFile ~/.ssh/id_bastion

Host web-* !web-test
    User webops

Host web-01
    HostName %h.corp.local
"#;

    let read_fn = |p: &Path| files.get(p).cloned();
    let parsed = parse_ssh_config(config_text, &home, read_fn);
    assert_eq!(parsed.hosts.len(), 3);
    assert_eq!(parsed.hosts[0].alias, "app-prod");
    assert_eq!(parsed.hosts[0].port, Some(2222));
    assert_eq!(parsed.hosts[0].proxy_jump.as_deref(), Some("bastion"));
    assert_eq!(parsed.hosts[1].alias, "bastion");
    assert_eq!(parsed.hosts[1].user.as_deref(), Some("jumpuser"));
    assert_eq!(parsed.hosts[2].alias, "web-01");
    assert_eq!(parsed.hosts[2].host_name, "web-01.corp.local");
    assert_eq!(parsed.hosts[2].user.as_deref(), Some("webops"));

    assert!(parsed
        .skipped
        .iter()
        .any(|s| s.item == "Include conf.d/*.conf"));
    assert!(parsed
        .skipped
        .iter()
        .any(|s| s.item == "Include missing.conf"));
    assert!(parsed.skipped.iter().any(|s| s.item.starts_with("Match ")));

    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let report = import_ssh_config_text(&store, config_text, &home, read_fn).expect("import ssh");
    // 3 hosts + 1 private key
    assert_eq!(report.imported, 4);

    let hosts = store.list_hosts().expect("hosts");
    let bastion = hosts
        .iter()
        .find(|h| h.label == "bastion")
        .expect("bastion");
    let app_prod = hosts
        .iter()
        .find(|h| h.label == "app-prod")
        .expect("app-prod");
    assert_eq!(app_prod.jump_host_id.as_deref(), Some(bastion.id.as_str()));
    assert!(bastion.key_id.is_some());
}

#[test]
fn parses_and_imports_openssh_known_hosts_without_overwriting_trusted_keys() {
    let b64_one = STANDARD.encode(b"public-key-blob-one");
    let b64_two = STANDARD.encode(b"public-key-blob-two");
    let b64_conflict = STANDARD.encode(b"public-key-blob-attacker");

    let text = format!(
        "# comment\n\
         @cert-authority *.corp ssh-ed25519 {b64_one}\n\
         |1|hashed|value ssh-ed25519 {b64_one}\n\
         malformed line\n\
         *.wildcard.org ssh-ed25519 {b64_one}\n\
         [db.local]:2222,10.0.0.5 ssh-ed25519 {b64_one}\n\
         edge.local ssh-rsa {b64_two}\n"
    );

    let parsed = parse_known_hosts_file(&text);
    assert_eq!(parsed.entries.len(), 3);
    assert_eq!(parsed.entries[0].host, "db.local");
    assert_eq!(parsed.entries[0].port, 2222);
    assert_eq!(parsed.entries[1].host, "10.0.0.5");
    assert_eq!(parsed.entries[1].port, 22);
    assert_eq!(parsed.entries[2].host, "edge.local");
    assert_eq!(parsed.skipped.len(), 4);

    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let report = import_known_hosts_text(&store, &text).expect("import known_hosts");
    assert_eq!(report.imported, 3);

    let conflict_text = format!("edge.local ssh-rsa {b64_conflict}\n");
    let conflict_report = import_known_hosts_text(&store, &conflict_text).expect("import conflict");
    assert_eq!(conflict_report.imported, 0);
    assert!(conflict_report
        .skipped
        .iter()
        .any(|s| s.reason == "existing trusted host key preserved"));
}

#[test]
fn lintas_json_round_trips_snippets_and_port_forwards() {
    use gema_core::domain::{PortForwardInput, PortForwardType, SnippetInput};

    let source = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("source");
    let host = source
        .save_host(HostInput {
            label: "web-01".to_string(),
            address: "10.10.0.5".to_string(),
            ..HostInput::default()
        })
        .expect("save host");
    let snip = source
        .save_snippet(SnippetInput {
            label: "Check Disk".to_string(),
            text: "df -h {{mount:/}}".to_string(),
            tags: vec!["sys".to_string()],
            ..SnippetInput::default()
        })
        .expect("save snippet");
    let pf = source
        .save_port_forward(PortForwardInput {
            label: "Admin Web".to_string(),
            forward_type: PortForwardType::Local,
            host_id: host.id.clone(),
            bind_port: 8443,
            target_host: Some("127.0.0.1".to_string()),
            target_port: Some(443),
            auto_start: true,
            ..PortForwardInput::default()
        })
        .expect("save pf");

    let json = export_lintas_json(&source, None).expect("export");
    let dest = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("dest");
    let report = import_lintas_json(&dest, &json, None).expect("import");
    assert_eq!(report.imported, 3); // 1 host + 1 snippet + 1 port forward

    let restored_snip = dest.get_snippet(&snip.id).expect("get").expect("exists");
    assert_eq!(restored_snip.text, "df -h {{mount:/}}");

    let restored_pf = dest.get_port_forward(&pf.id).expect("get").expect("exists");
    assert_eq!(restored_pf.bind_port, 8443);
    assert!(restored_pf.auto_start);
}

#[test]
fn lintas_json_round_trips_notes() {
    use gema_core::domain::NoteInput;

    let source = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("source");
    let host = source
        .save_host(HostInput {
            label: "api-node".to_string(),
            address: "10.20.0.10".to_string(),
            ..HostInput::default()
        })
        .expect("save host");
    let note = source
        .save_note(NoteInput {
            id: None,
            title: "Deploy Checklist".to_string(),
            content: "## Steps\n1. Run migrations\n2. Restart systemd".to_string(),
            tags: vec!["deploy".to_string()],
            vault_id: None,
            host_id: Some(host.id.clone()),
        })
        .expect("save note");

    let json = export_lintas_json(&source, None).expect("export");
    let dest = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("dest");
    let report = import_lintas_json(&dest, &json, None).expect("import");
    assert_eq!(report.imported, 2); // 1 host + 1 note

    let restored = dest.get_note(&note.id).expect("get").expect("exists");
    assert_eq!(restored.title, "Deploy Checklist");
    assert_eq!(restored.host_id.as_deref(), Some(host.id.as_str()));
    assert_eq!(restored.tags, vec!["deploy"]);
}
