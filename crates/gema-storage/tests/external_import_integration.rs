use std::fs;
use std::sync::Arc;

use aes::cipher::{block_padding::Pkcs7, BlockModeEncrypt, KeyIvInit, StreamCipher};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use gema_core::domain::KeyType;
use gema_crypto::generate_ssh_key;
use gema_storage::{
    detect_local_apps, import_external_selection, parse_tabby_config, parse_termius_export,
    read_local_termius_with_key, snappy_uncompress, InMemorySecretStore, UnavailableSecretStore,
    VaultStore,
};
use poly1305::universal_hash::KeyInit;
use poly1305::Poly1305;
use salsa20::XSalsa20;
use sha2::Sha512;
use tempfile::tempdir;
use zeroize::Zeroizing;

fn seal_tabby_vault_b64(plaintext: &str, salt_hex: &str, iv_hex: &str, passphrase: &str) -> String {
    let salt = hex::decode(salt_hex).unwrap();
    let iv: [u8; 16] = hex::decode(iv_hex).unwrap().try_into().unwrap();
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::pbkdf2_hmac::<Sha512>(passphrase.as_bytes(), &salt, 100_000, &mut *key);
    let pt = plaintext.as_bytes();
    let mut buf = vec![0u8; pt.len() + 16];
    buf[..pt.len()].copy_from_slice(pt);
    type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;
    let ct = Aes256CbcEnc::new(&(*key).into(), &iv.into())
        .encrypt_padded::<Pkcs7>(&mut buf, pt.len())
        .unwrap();
    B64.encode(ct)
}

fn seal_termius_ba(plaintext: &str, nonce: &[u8; 24], key: &[u8; 32]) -> String {
    let mut cipher = XSalsa20::new(&(*key).into(), &(*nonce).into());
    let mut otk = [0u8; 32];
    cipher.apply_keystream(&mut otk);
    let mut ct = plaintext.as_bytes().to_vec();
    cipher.apply_keystream(&mut ct);
    let tag = Poly1305::new(&otk.into()).compute_unpadded(&ct);

    let mut blob = Vec::with_capacity(2 + 24 + 16 + ct.len());
    blob.push(4);
    blob.push(0);
    blob.extend_from_slice(nonce);
    blob.extend_from_slice(tag.as_slice());
    blob.extend_from_slice(&ct);
    B64.encode(blob)
}

fn push_varint32(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push(((v & 0x7f) as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn push_zigzag(out: &mut Vec<u8>, v: i64) {
    let u = ((v << 1) ^ (v >> 63)) as u64;
    let mut x = u;
    while x >= 0x80 {
        out.push(((x & 0x7f) as u8) | 0x80);
        x >>= 7;
    }
    out.push(x as u8);
}

fn build_wal_file(records: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let mut batch = Vec::new();
    batch.extend_from_slice(&100u64.to_le_bytes());
    batch.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for (k, v) in records {
        batch.push(1); // kTypeValue
        push_varint32(&mut batch, k.len() as u32);
        batch.extend_from_slice(k);
        push_varint32(&mut batch, v.len() as u32);
        batch.extend_from_slice(v);
    }
    let mut wal = Vec::with_capacity(7 + batch.len());
    wal.extend_from_slice(&0u32.to_le_bytes()); // crc ignored by reader
    wal.extend_from_slice(&(batch.len() as u16).to_le_bytes());
    wal.push(1); // kFullType
    wal.extend_from_slice(&batch);
    wal
}

#[test]
fn parses_termius_json_and_csv_fallback() {
    let generated = generate_ssh_key(KeyType::Ed25519, "test", None).unwrap();
    let pem_json = serde_json::to_string(generated.private_key_pem.as_str()).unwrap();
    let json = format!(
        r#"{{
            "identities": [
                {{ "id": "ident-1", "username": "deploy", "password": "pw-from-ident" }}
            ],
            "keys": [
                {{ "id": "key-1", "label": "prod-ed25519", "private_key": {pem_json} }}
            ],
            "hosts": [
                {{
                    "id": "h-bastion",
                    "label": "Bastion",
                    "address": "bastion.example.com",
                    "port": 22,
                    "username": "ops",
                    "key_id": "key-1"
                }},
                {{
                    "id": "h-app",
                    "label": "App Server",
                    "address": "10.0.1.50",
                    "ssh_config": {{ "port": 2222, "identity_id": "ident-1" }},
                    "proxy_jump": "Bastion",
                    "tags": ["prod", "web"]
                }}
            ]
        }}"#
    );

    let preview = parse_termius_export(&json);
    assert_eq!(preview.keys.len(), 1);
    assert_eq!(preview.keys[0].label, "prod-ed25519");
    assert_eq!(preview.hosts.len(), 2);
    assert_eq!(
        preview.hosts[0].identity_file.as_deref(),
        Some("prod-ed25519")
    );
    assert_eq!(preview.hosts[1].port, 2222);
    assert_eq!(preview.hosts[1].username.as_deref(), Some("deploy"));
    assert!(preview.hosts[1].has_password);
    assert_eq!(
        preview.hosts[1].password.as_ref().map(|p| p.as_str()),
        Some("pw-from-ident")
    );
    assert_eq!(preview.hosts[1].proxy_jump.as_deref(), Some("Bastion"));
    assert_eq!(preview.hosts[1].tags, vec!["prod", "web"]);

    // Termius CSV fallback
    let csv = "Groups,Label,Tags,Hostname/IP,Protocol,Port,Username,Password\n\
               prod,DB Primary,db;postgres,10.0.2.10,SSH,5422,postgres,db-pass\n";
    let csv_preview = parse_termius_export(csv);
    assert_eq!(csv_preview.hosts.len(), 1);
    assert_eq!(csv_preview.hosts[0].label, "DB Primary");
    assert_eq!(csv_preview.hosts[0].address, "10.0.2.10");
    assert_eq!(csv_preview.hosts[0].port, 5422);
    assert_eq!(csv_preview.hosts[0].username.as_deref(), Some("postgres"));
    assert!(csv_preview.hosts[0].has_password);
}

#[test]
fn parses_tabby_yaml_and_unlocks_encrypted_vault() {
    let salt_hex = "11223344556677889900aabbccddeeff";
    let iv_hex = "00112233445566778899aabbccddeeff";
    let vault_json = r#"{"secrets":[{"key":{"profileId":"prof-web"},"value":"tabby-secret-pw"}]}"#;
    let vault_data = seal_tabby_vault_b64(vault_json, salt_hex, iv_hex, "tabby-master");

    let yaml = format!(
        r#"
version: 7
profiles:
  - id: prof-bastion
    type: ssh
    name: Tabby Bastion
    options:
      host: jump.example.org
      port: 22
      user: ubuntu
      privateKeys:
        - ~/.ssh/id_ed25519
  - id: prof-web
    type: ssh
    name: "Web #1"
    options:
      host: 10.20.30.40
      port: 2202
      user: www
      jumpHost: Tabby Bastion
  - id: prof-local
    type: local
    name: Local Shell
vault:
  data: "{vault_data}"
  salt: "{salt_hex}"
  iv: "{iv_hex}"
"#
    );

    // Without passphrase: stays locked, hosts still visible without secret
    let locked = parse_tabby_config(&yaml, None);
    assert!(locked.needs_vault_passphrase);
    assert_eq!(locked.hosts.len(), 2);
    assert_eq!(locked.keys.len(), 1);
    assert_eq!(locked.keys[0].key_type, "OpenSSH (Tabby)");
    assert!(!locked.hosts[1].has_password);

    // Wrong passphrase: stays locked
    let wrong = parse_tabby_config(&yaml, Some("wrong-pw"));
    assert!(wrong.needs_vault_passphrase);
    assert!(!wrong.hosts[1].has_password);

    // Correct passphrase: unlocks vault & populates profile password
    let unlocked = parse_tabby_config(&yaml, Some("tabby-master"));
    assert!(!unlocked.needs_vault_passphrase);
    assert_eq!(unlocked.hosts[1].label, "Web #1");
    assert_eq!(unlocked.hosts[1].port, 2202);
    assert_eq!(
        unlocked.hosts[1].proxy_jump.as_deref(),
        Some("Tabby Bastion")
    );
    assert!(unlocked.hosts[1].has_password);
    assert_eq!(
        unlocked.hosts[1].password.as_ref().map(|p| p.as_str()),
        Some("tabby-secret-pw")
    );
}

#[test]
fn reads_termius_leveldb_v8_and_detects_local_apps() {
    let dir = tempdir().unwrap();
    let tabby_path = dir.path().join("config.yaml");
    fs::write(
        &tabby_path,
        "profiles:\n  - type: ssh\n    name: LocalTabbyHost\n    options:\n      host: 192.168.1.5\n",
    )
    .unwrap();

    let termius_dir = dir.path().join("termius.leveldb");
    fs::create_dir_all(&termius_dir).unwrap();

    let detected = detect_local_apps(Some(&tabby_path), Some(&termius_dir));
    assert!(detected.tabby.detected);
    assert_eq!(detected.tabby.host_count, Some(1));
    assert!(detected.termius.detected);

    // Build synthetic Chromium IDB LevelDB records in 000003.log
    let key = [0x42u8; 32];
    let nonce1 = [0x11u8; 24];
    let nonce2 = [0x22u8; 24];
    let nonce3 = [0x33u8; 24];

    // Record 1: identity #7
    let enc_pw = seal_termius_ba("termius-db-pw", &nonce1, &key);
    let mut v_ident = Vec::new();
    v_ident.extend_from_slice(b"/api/v3/terminal/identity/7/");
    v_ident.extend_from_slice(b"username\"");
    push_varint32(&mut v_ident, 5);
    v_ident.extend_from_slice(b"alice");
    v_ident.extend_from_slice(b"password\"");
    push_varint32(&mut v_ident, enc_pw.len() as u32);
    v_ident.extend_from_slice(enc_pw.as_bytes());

    // Record 2: ssh config #9 referencing identity #7 and port 2222
    let mut v_cfg = Vec::new();
    v_cfg.extend_from_slice(b"/api/v3/terminal/ssh/config/9/");
    v_cfg.extend_from_slice(b"identityoidI");
    push_zigzag(&mut v_cfg, 7);
    v_cfg.extend_from_slice(b"portI");
    push_zigzag(&mut v_cfg, 2222);

    // Record 3: host #12 with encrypted address and label, referencing ssh_config #9
    let enc_addr = seal_termius_ba("10.50.60.70", &nonce2, &key);
    let mut v_host = Vec::new();
    v_host.extend_from_slice(b"/api/v3/terminal/host/12/");
    v_host.extend_from_slice(b"address\"");
    push_varint32(&mut v_host, enc_addr.len() as u32);
    v_host.extend_from_slice(enc_addr.as_bytes());
    v_host.extend_from_slice(b"label\"");
    push_varint32(&mut v_host, 9);
    v_host.extend_from_slice(b"Prod Core");
    v_host.extend_from_slice(b"ssh_configoidI");
    push_zigzag(&mut v_host, 9);

    // Record 4: standalone encrypted key JSON
    let generated = generate_ssh_key(KeyType::Ed25519, "test", None).unwrap();
    let key_json = serde_json::json!({
        "id": "k99",
        "label": "id_termius",
        "private_key": generated.private_key_pem.as_str(),
    })
    .to_string();
    let enc_key_rec = seal_termius_ba(&key_json, &nonce3, &key);

    let wal = build_wal_file(&[
        (b"k1".to_vec(), v_ident),
        (b"k2".to_vec(), v_cfg),
        (b"k3".to_vec(), v_host),
        (b"k4".to_vec(), enc_key_rec.into_bytes()),
    ]);
    fs::write(termius_dir.join("000003.log"), wal).unwrap();

    let preview = read_local_termius_with_key(&termius_dir, &key).unwrap();
    assert_eq!(preview.hosts.len(), 1);
    assert_eq!(preview.hosts[0].label, "Prod Core");
    assert_eq!(preview.hosts[0].address, "10.50.60.70");
    assert_eq!(preview.hosts[0].port, 2222);
    assert_eq!(preview.hosts[0].username.as_deref(), Some("alice"));
    assert!(preview.hosts[0].has_password);
    assert_eq!(
        preview.hosts[0].password.as_ref().map(|p| p.as_str()),
        Some("termius-db-pw")
    );
    assert_eq!(preview.keys.len(), 1);
    assert_eq!(preview.keys[0].label, "id_termius");

    // Verify Snappy literal block decompression directly
    let snappy_literal = [5u8, (4 << 2), b'h', b'e', b'l', b'l', b'o'];
    assert_eq!(snappy_uncompress(&snappy_literal).unwrap(), b"hello");
}

#[test]
fn commits_external_hosts_keys_passwords_and_jump_hosts_into_vault() {
    let generated = generate_ssh_key(KeyType::Ed25519, "test", None).unwrap();
    let pem_json = serde_json::to_string(generated.private_key_pem.as_str()).unwrap();
    let preview = parse_termius_export(&format!(
        r#"{{
            "keys": [{{ "id": "k1", "label": "edge-key", "private_key": {pem_json} }}],
            "hosts": [
                {{ "id": "h1", "label": "JumpBox", "address": "jump.internal", "username": "jump", "key_id": "k1" }},
                {{ "id": "h2", "label": "InternalDB", "address": "db.internal", "port": 2222, "username": "dba", "password": "secret-db-password", "proxy_jump": "JumpBox" }}
            ]
        }}"#
    ));

    let secrets = Arc::new(InMemorySecretStore::default());
    let store = VaultStore::open_in_memory(secrets).unwrap();
    let report =
        import_external_selection(&store, &preview.hosts, &preview.keys, None, None).unwrap();
    assert_eq!(report.keys_imported, 1);
    assert_eq!(report.hosts_imported, 2);
    assert_eq!(report.duplicates_skipped, 0);

    let keys = store.list_keys().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].key_type, KeyType::Ed25519);

    let hosts = store.list_hosts().unwrap();
    assert_eq!(hosts.len(), 2);
    let jump = hosts.iter().find(|h| h.label == "JumpBox").unwrap();
    let db = hosts.iter().find(|h| h.label == "InternalDB").unwrap();
    assert_eq!(jump.key_id.as_deref(), Some(keys[0].id.as_str()));
    assert_eq!(db.jump_host_id.as_deref(), Some(jump.id.as_str()));

    let db_secrets = store.get_host_secrets(&db.id).unwrap();
    assert_eq!(
        db_secrets.password.as_ref().map(|p| p.as_str()),
        Some("secret-db-password")
    );

    // Re-importing same hosts skips duplicates
    let dup_report =
        import_external_selection(&store, &preview.hosts, &preview.keys, None, None).unwrap();
    assert_eq!(dup_report.hosts_imported, 0);
    assert_eq!(dup_report.duplicates_skipped, 2);

    // Unavailable keychain fails closed for passwords without losing host metadata
    let locked_store = VaultStore::open_in_memory(Arc::new(UnavailableSecretStore)).unwrap();
    let locked_report =
        import_external_selection(&locked_store, &preview.hosts, &preview.keys, None, None)
            .unwrap();
    assert_eq!(locked_report.hosts_imported, 2);
    assert!(!locked_report.warnings.is_empty());
    assert_eq!(locked_store.list_hosts().unwrap().len(), 2);
}
