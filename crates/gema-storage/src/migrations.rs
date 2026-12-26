//! Versioned append-only SQLite migrations with secure file permissions and upgrade backups.

use std::fs;
use std::path::Path;

use gema_core::GemaError;
use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[
    // v1: Phase 1 core vault tables (metadata only — secrets stay exclusively in OS keychain)
    r#"
    CREATE TABLE groups (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        parent_id TEXT REFERENCES groups(id) ON DELETE SET NULL,
        default_username TEXT,
        default_port INTEGER,
        default_identity_id TEXT,
        theme TEXT,
        vault_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE keys (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        type TEXT NOT NULL,
        public_key TEXT NOT NULL,
        encrypted INTEGER NOT NULL DEFAULT 0,
        has_passphrase INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE identities (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        username TEXT NOT NULL,
        has_password INTEGER NOT NULL DEFAULT 0,
        key_id TEXT REFERENCES keys(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE hosts (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        address TEXT NOT NULL,
        port INTEGER,
        group_id TEXT REFERENCES groups(id) ON DELETE SET NULL,
        tags TEXT NOT NULL DEFAULT '[]',
        os_hint TEXT,
        username TEXT,
        has_password INTEGER NOT NULL DEFAULT 0,
        identity_id TEXT REFERENCES identities(id) ON DELETE SET NULL,
        key_id TEXT REFERENCES keys(id) ON DELETE SET NULL,
        jump_host_id TEXT REFERENCES hosts(id) ON DELETE SET NULL,
        theme TEXT,
        agent_forwarding INTEGER NOT NULL DEFAULT 0,
        startup_snippet_id TEXT,
        backspace TEXT NOT NULL DEFAULT 'default',
        mosh_enabled INTEGER NOT NULL DEFAULT 0,
        telnet_enabled INTEGER NOT NULL DEFAULT 0,
        telnet_port INTEGER,
        telnet_username TEXT,
        has_telnet_password INTEGER NOT NULL DEFAULT 0,
        proxy_type TEXT,
        proxy_host TEXT,
        proxy_port INTEGER,
        proxy_username TEXT,
        has_proxy_password INTEGER NOT NULL DEFAULT 0,
        favorite INTEGER NOT NULL DEFAULT 0,
        vault_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE known_hosts (
        id TEXT PRIMARY KEY,
        host TEXT NOT NULL,
        port INTEGER NOT NULL,
        key_type TEXT NOT NULL,
        fingerprint_sha256 TEXT NOT NULL,
        public_key TEXT NOT NULL,
        added_at TEXT NOT NULL,
        UNIQUE (host, port, key_type)
    );

    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );

    CREATE INDEX idx_hosts_group ON hosts(group_id);
    CREATE INDEX idx_hosts_jump_host ON hosts(jump_host_id);
    CREATE INDEX idx_hosts_vault ON hosts(vault_id);
    CREATE INDEX idx_groups_vault ON groups(vault_id);
    "#,
    // v2: Phase 2 snippets and port_forwards tables
    r#"
    CREATE TABLE snippets (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        text TEXT NOT NULL,
        tags TEXT NOT NULL DEFAULT '[]',
        vault_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX idx_snippets_label ON snippets(label);
    CREATE INDEX idx_snippets_vault ON snippets(vault_id);

    CREATE TABLE port_forwards (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        type TEXT NOT NULL,
        host_id TEXT NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
        bind_address TEXT NOT NULL DEFAULT '127.0.0.1',
        bind_port INTEGER NOT NULL,
        target_host TEXT,
        target_port INTEGER,
        auto_start INTEGER NOT NULL DEFAULT 0,
        vault_id TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX idx_port_forwards_host ON port_forwards(host_id);
    CREATE INDEX idx_port_forwards_vault ON port_forwards(vault_id);
    "#,
    // v3: Phase 4 Vault Markdown notes and session_logs metadata
    r#"
    CREATE TABLE notes (
        id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        content TEXT NOT NULL DEFAULT '',
        tags TEXT NOT NULL DEFAULT '[]',
        vault_id TEXT,
        host_id TEXT REFERENCES hosts(id) ON DELETE SET NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX idx_notes_updated ON notes(updated_at);
    CREATE INDEX idx_notes_host ON notes(host_id);
    CREATE INDEX idx_notes_vault ON notes(vault_id);

    CREATE TABLE session_logs (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL,
        session_type TEXT NOT NULL,
        host_id TEXT REFERENCES hosts(id) ON DELETE SET NULL,
        host_label TEXT NOT NULL,
        target_address TEXT NOT NULL,
        started_at TEXT NOT NULL,
        ended_at TEXT,
        byte_count INTEGER NOT NULL DEFAULT 0,
        file_path TEXT NOT NULL,
        saved INTEGER NOT NULL DEFAULT 0,
        user_email TEXT
    );
    CREATE INDEX idx_session_logs_started ON session_logs(started_at);
    CREATE INDEX idx_session_logs_session ON session_logs(session_id);
    "#,
    // v4: Phase 5 Zero-Knowledge E2EE Team Sync metadata tables (tokens/private keys stay in OS keychain)
    r#"
    CREATE TABLE team_configs (
        id TEXT PRIMARY KEY,
        server_url TEXT NOT NULL,
        user_id TEXT NOT NULL,
        email TEXT NOT NULL,
        public_key TEXT NOT NULL,
        team_id TEXT,
        team_name TEXT,
        team_role TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE team_vaults (
        id TEXT PRIMARY KEY,
        team_id TEXT NOT NULL,
        name TEXT NOT NULL,
        encrypted_key TEXT NOT NULL,
        role TEXT NOT NULL DEFAULT 'editor',
        key_epoch INTEGER NOT NULL DEFAULT 1,
        rotation_required INTEGER NOT NULL DEFAULT 0,
        last_version INTEGER NOT NULL DEFAULT 0,
        last_sync_at TEXT
    );
    CREATE INDEX idx_team_vaults_team ON team_vaults(team_id);

    CREATE TABLE sync_tombstones (
        vault_id TEXT NOT NULL,
        entity_type TEXT NOT NULL,
        entity_id TEXT NOT NULL,
        deleted_at TEXT NOT NULL,
        PRIMARY KEY (vault_id, entity_type, entity_id)
    );
    "#,
    r#"
    CREATE TABLE browser_profiles (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        url TEXT NOT NULL DEFAULT '',
        ignore_tls_errors INTEGER NOT NULL DEFAULT 0,
        tags_json TEXT NOT NULL DEFAULT '[]',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    "#,
    r#"
    ALTER TABLE hosts ADD COLUMN vnc_enabled INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE hosts ADD COLUMN vnc_port INTEGER;
    ALTER TABLE hosts ADD COLUMN has_vnc_password INTEGER NOT NULL DEFAULT 0;
    "#,
    r#"
    ALTER TABLE hosts ADD COLUMN vnc_via_ssh INTEGER NOT NULL DEFAULT 1;
    "#,
    r#"
    ALTER TABLE hosts ADD COLUMN rdp_settings TEXT NOT NULL DEFAULT '';
    CREATE TABLE IF NOT EXISTS rdp_certificates (
        host_id TEXT PRIMARY KEY,
        fingerprint TEXT NOT NULL,
        pinned_at TEXT NOT NULL
    );
    "#,
    // VNC/RDP become connections of their own. `via_host_id` has no foreign key
    // on purpose: clearing it when the SSH host is deleted would silently turn
    // a tunnelled connection into a direct, possibly unencrypted one.
    r#"
    CREATE TABLE remote_desktops (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        protocol TEXT NOT NULL,
        address TEXT NOT NULL,
        port INTEGER,
        username TEXT,
        domain TEXT,
        nla INTEGER NOT NULL DEFAULT 1,
        via_host_id TEXT,
        has_password INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    INSERT INTO remote_desktops
        (id, label, protocol, address, port, via_host_id, has_password, created_at, updated_at)
    SELECT 'vnc-' || id, label, 'vnc',
        CASE vnc_via_ssh WHEN 1 THEN '127.0.0.1' ELSE address END,
        vnc_port,
        CASE vnc_via_ssh WHEN 1 THEN id END,
        has_vnc_password, created_at, updated_at
    FROM hosts WHERE vnc_enabled = 1;
    INSERT INTO remote_desktops
        (id, label, protocol, address, port, username, domain, nla, via_host_id,
         has_password, created_at, updated_at)
    SELECT 'rdp-' || id, label, 'rdp',
        CASE COALESCE(json_extract(s, '$.viaSsh'), 1) WHEN 1 THEN '127.0.0.1' ELSE address END,
        json_extract(s, '$.port'),
        COALESCE(NULLIF(json_extract(s, '$.username'), ''), username),
        json_extract(s, '$.domain'),
        COALESCE(json_extract(s, '$.nla'), 1),
        CASE COALESCE(json_extract(s, '$.viaSsh'), 1) WHEN 1 THEN id END,
        COALESCE(json_extract(s, '$.hasPassword'), 0), created_at, updated_at
    FROM (
        SELECT *, CASE WHEN json_valid(rdp_settings) THEN rdp_settings ELSE '{}' END AS s
        FROM hosts
    ) WHERE json_extract(s, '$.enabled') = 1;
    ALTER TABLE rdp_certificates RENAME COLUMN host_id TO remote_id;
    UPDATE rdp_certificates SET remote_id = 'rdp-' || remote_id;
    ALTER TABLE hosts DROP COLUMN vnc_enabled;
    ALTER TABLE hosts DROP COLUMN vnc_port;
    ALTER TABLE hosts DROP COLUMN has_vnc_password;
    ALTER TABLE hosts DROP COLUMN vnc_via_ssh;
    ALTER TABLE hosts DROP COLUMN rdp_settings;
    "#,
];

pub(crate) fn ensure_secure_parent_dir(db_path: &Path) -> Result<(), GemaError> {
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                GemaError::Storage(format!(
                    "failed to create database directory {}: {err}",
                    parent.display()
                ))
            })?;
            set_unix_mode(parent, 0o700)?;
        }
    }
    Ok(())
}

pub(crate) fn enforce_secure_db_permissions(db_path: &Path) -> Result<(), GemaError> {
    if db_path.exists() {
        set_unix_mode(db_path, 0o600)?;
    }
    Ok(())
}

pub(crate) fn initialize_and_migrate(
    conn: &mut Connection,
    db_path: Option<&Path>,
) -> Result<(), GemaError> {
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .map_err(|err| GemaError::Storage(format!("failed to configure SQLite PRAGMAs: {err}")))?;

    let current_version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|err| GemaError::Storage(format!("failed to read SQLite user_version: {err}")))?;

    let target_version = u32::try_from(MIGRATIONS.len())
        .map_err(|_| GemaError::Storage("migration count overflow".to_string()))?;

    if current_version > target_version {
        return Err(GemaError::Storage(format!(
            "database schema version {current_version} is newer than supported version {target_version}"
        )));
    }

    if current_version > 0 && current_version < target_version {
        if let Some(path) = db_path {
            if path.exists() {
                let backup_name = format!(
                    "{}.bak-v{current_version}",
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("gema.db")
                );
                let backup_path = path.with_file_name(backup_name);
                fs::copy(path, &backup_path).map_err(|err| {
                    GemaError::Storage(format!(
                        "failed to write upgrade backup {}: {err}",
                        backup_path.display()
                    ))
                })?;
                set_unix_mode(&backup_path, 0o600)?;
            }
        }
    }

    for (idx, sql) in MIGRATIONS.iter().enumerate() {
        let version = u32::try_from(idx + 1)
            .map_err(|_| GemaError::Storage("migration index overflow".to_string()))?;
        if version <= current_version {
            continue;
        }
        let tx = conn.transaction().map_err(|err| {
            GemaError::Storage(format!("failed to start migration v{version}: {err}"))
        })?;
        tx.execute_batch(sql).map_err(|err| {
            GemaError::Storage(format!("failed to apply migration v{version}: {err}"))
        })?;
        tx.pragma_update(None, "user_version", version)
            .map_err(|err| {
                GemaError::Storage(format!("failed to bump user_version to v{version}: {err}"))
            })?;
        tx.commit().map_err(|err| {
            GemaError::Storage(format!("failed to commit migration v{version}: {err}"))
        })?;
    }

    if let Some(path) = db_path {
        enforce_secure_db_permissions(path)?;
    }

    Ok(())
}

#[cfg(unix)]
fn set_unix_mode(path: &Path, mode: u32) -> Result<(), GemaError> {
    use std::os::unix::fs::PermissionsExt;
    let perms = fs::Permissions::from_mode(mode);
    fs::set_permissions(path, perms).map_err(|err| {
        GemaError::Storage(format!(
            "failed to set permissions {mode:o} on {}: {err}",
            path.display()
        ))
    })
}

#[cfg(not(unix))]
fn set_unix_mode(_path: &Path, _mode: u32) -> Result<(), GemaError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vaults that already used VNC/RDP as host settings must keep them.
    #[test]
    fn host_level_vnc_and_rdp_settings_move_to_their_own_connections() {
        const BEFORE: usize = 8;
        let mut conn = Connection::open_in_memory().unwrap();
        for sql in &MIGRATIONS[..BEFORE] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", BEFORE as u32)
            .unwrap();
        conn.execute_batch(
            r#"
            INSERT INTO hosts (id, label, address, username, created_at, updated_at,
                               vnc_enabled, vnc_port, has_vnc_password, vnc_via_ssh, rdp_settings)
            VALUES
              ('a', 'Direct', '10.0.0.5', 'root', 't', 't', 1, 5901, 1, 0, ''),
              ('b', 'Both', '10.0.0.6', 'admin', 't', 't', 1, NULL, 0, 1,
               '{"enabled":true,"port":3390,"username":null,"domain":"CORP","viaSsh":true,"nla":false,"hasPassword":true}'),
              ('c', 'Plain', '10.0.0.7', 'root', 't', 't', 0, NULL, 0, 1, '{"enabled":false}');
            INSERT INTO rdp_certificates VALUES ('b', 'aa:bb', 't');
            "#,
        )
        .unwrap();

        initialize_and_migrate(&mut conn, None).unwrap();

        let rows: Vec<String> = conn
            .prepare(
                "SELECT id || '|' || protocol || '|' || address || '|' || COALESCE(port, '-') || '|' ||
                        COALESCE(username, '-') || '|' || COALESCE(domain, '-') || '|' || nla || '|' ||
                        COALESCE(via_host_id, '-') || '|' || has_password
                 FROM remote_desktops ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            [
                "rdp-b|rdp|127.0.0.1|3390|admin|CORP|0|b|1",
                "vnc-a|vnc|10.0.0.5|5901|-|-|1|-|1",
                "vnc-b|vnc|127.0.0.1|-|-|-|1|b|0",
            ]
        );
        let pin: String = conn
            .query_row("SELECT remote_id FROM rdp_certificates", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pin, "rdp-b");
        let hosts: i64 = conn
            .query_row("SELECT count(*) FROM hosts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(hosts, 3, "the SSH hosts themselves stay");
    }
}
