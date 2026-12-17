//! Termius & Tabby external host/key importers, local auto-detection, encrypted Tabby
//! vault unlocking, and pure-Rust Chromium IndexedDB LevelDB reader for Termius.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use gema_core::domain::{BackspaceMode, HostInput, Id, SecretUpdate, SshKeyInput};
use gema_core::quick_connect::normalize_host_address;
use gema_core::GemaError;
use gema_crypto::{
    decrypt_tabby_vault, inspect_private_key, xsalsa20poly1305_open_easy, InspectOutcome,
};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::VaultStore;

const MAX_EXTERNAL_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_KEY_FILE_BYTES: u64 = 1024 * 1024;
const MAX_LEVELDB_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SNAPPY_UNCOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
const SSTABLE_MAGIC: [u8; 8] = [0x57, 0xfb, 0x80, 0x8b, 0x24, 0x75, 0x47, 0xdb];
const LEVELDB_LOG_BLOCK_SIZE: usize = 32_768;

/// Host entry parsed from an external source prior to importing into the Vault.
#[derive(Clone)]
pub struct ExternalPreviewHost {
    pub id: String,
    pub label: String,
    pub address: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<Zeroizing<String>>,
    pub has_password: bool,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
    pub os_hint: Option<String>,
    pub tags: Vec<String>,
}

impl fmt::Debug for ExternalPreviewHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExternalPreviewHost")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("address", &self.address)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("has_password", &self.has_password)
            .field("identity_file", &self.identity_file)
            .field("proxy_jump", &self.proxy_jump)
            .field("os_hint", &self.os_hint)
            .field("tags", &self.tags)
            .finish()
    }
}

/// SSH key entry parsed from an external source (either inline PEM or local file reference).
#[derive(Clone)]
pub struct ExternalPreviewKey {
    pub id: String,
    pub label: String,
    pub path: String,
    pub key_type: String,
    pub private_key: Option<Zeroizing<String>>,
    pub passphrase: Option<Zeroizing<String>>,
}

impl fmt::Debug for ExternalPreviewKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExternalPreviewKey")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("path", &self.path)
            .field("key_type", &self.key_type)
            .field(
                "private_key",
                &self.private_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "passphrase",
                &self.passphrase.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

/// Preview result produced by Termius / Tabby parsers and local auto-importers.
#[derive(Debug, Clone, Default)]
pub struct ExternalImportPreview {
    pub hosts: Vec<ExternalPreviewHost>,
    pub keys: Vec<ExternalPreviewKey>,
    pub needs_vault_passphrase: bool,
}

/// Presence information for a locally installed terminal application on this machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectedLocalApp {
    pub detected: bool,
    pub path: Option<PathBuf>,
    pub host_count: Option<usize>,
}

/// Local installations detected for 1-click direct import.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectedLocalApps {
    pub termius: DetectedLocalApp,
    pub tabby: DetectedLocalApp,
}

/// Summary returned after committing selected external hosts and SSH keys into [`VaultStore`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalCommitReport {
    pub hosts_imported: usize,
    pub keys_imported: usize,
    pub duplicates_skipped: usize,
    pub warnings: Vec<String>,
}

fn home_dir_path() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Returns the default platform path for Tabby's `config.yaml`.
pub fn default_tabby_config_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home_dir_path().join("Library/Application Support/tabby/config.yaml")
    }
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir_path().join("AppData/Roaming"));
        appdata.join("tabby/config.yaml")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        home_dir_path().join(".config/tabby/config.yaml")
    }
}

/// Returns the default platform path for Termius's IndexedDB LevelDB directory.
pub fn default_termius_db_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home_dir_path()
            .join("Library/Application Support/Termius/IndexedDB/file__0.indexeddb.leveldb")
    }
    #[cfg(target_os = "windows")]
    {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir_path().join("AppData/Roaming"));
        appdata.join("Termius/IndexedDB/file__0.indexeddb.leveldb")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir_path().join(".config"));
        xdg.join("Termius/IndexedDB/file__0.indexeddb.leveldb")
    }
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> Result<String, GemaError> {
    let meta = fs::metadata(path).map_err(|err| {
        GemaError::Storage(format!("Failed to inspect {}: {err}", path.display()))
    })?;
    if !meta.is_file() {
        return Err(GemaError::Validation(format!(
            "Not a regular file: {}",
            path.display()
        )));
    }
    if meta.len() > max_bytes {
        return Err(GemaError::Validation(format!(
            "File {} exceeds maximum size limit ({max_bytes} bytes)",
            path.display()
        )));
    }
    fs::read_to_string(path)
        .map_err(|err| GemaError::Storage(format!("Failed to read {}: {err}", path.display())))
}

/// Checks whether local Termius IndexedDB or Tabby `config.yaml` exist on this machine.
pub fn detect_local_apps(
    tabby_override: Option<&Path>,
    termius_override: Option<&Path>,
) -> DetectedLocalApps {
    let tabby_path = tabby_override
        .map(Path::to_path_buf)
        .unwrap_or_else(default_tabby_config_path);
    let termius_path = termius_override
        .map(Path::to_path_buf)
        .unwrap_or_else(default_termius_db_path);

    let mut out = DetectedLocalApps::default();

    if tabby_path.is_file() {
        let host_count = read_bounded_utf8(&tabby_path, MAX_EXTERNAL_FILE_BYTES)
            .ok()
            .map(|text| parse_tabby_config(&text, None).hosts.len());
        out.tabby = DetectedLocalApp {
            detected: true,
            path: Some(tabby_path),
            host_count,
        };
    }

    if termius_path.is_dir() {
        out.termius = DetectedLocalApp {
            detected: true,
            path: Some(termius_path),
            host_count: None,
        };
    }

    out
}

// ---------------------------------------------------------------------------
// Termius JSON & CSV export parser
// ---------------------------------------------------------------------------

fn value_nonempty_str(v: &Value, keys: &[&str]) -> Option<String> {
    let obj = v.as_object()?;
    for k in keys {
        if let Some(val) = obj.get(*k) {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    None
}

fn value_id_str(v: &Value, keys: &[&str]) -> Option<String> {
    let obj = v.as_object()?;
    for k in keys {
        if let Some(val) = obj.get(*k) {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            } else if let Some(n) = val.as_u64() {
                return Some(n.to_string());
            } else if let Some(n) = val.as_i64() {
                return Some(n.to_string());
            }
        }
    }
    None
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                current.push('"');
                chars.next();
            } else {
                in_quotes = !in_quotes;
            }
        } else if c == ',' && !in_quotes {
            fields.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(c);
        }
    }
    fields.push(current.trim().to_string());
    fields
}

fn parse_termius_csv_fallback(text: &str) -> Vec<ExternalPreviewHost> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header_raw) = lines.next() else {
        return Vec::new();
    };
    let headers: Vec<String> = parse_csv_line(header_raw)
        .into_iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();

    let find_col = |names: &[&str]| -> Option<usize> {
        headers.iter().position(|h| names.iter().any(|n| h == *n))
    };

    let idx_addr = find_col(&["hostname/ip", "hostname", "address", "host", "ip"]);
    let idx_label = find_col(&["label", "name", "alias", "title"]);
    let idx_port = find_col(&["port"]);
    let idx_user = find_col(&["username", "user", "login"]);
    let idx_pass = find_col(&["password"]);
    let idx_tags = find_col(&["tags", "tag", "groups", "group"]);

    let mut out = Vec::new();
    for (idx, raw) in lines.enumerate() {
        let cols = parse_csv_line(raw);
        let get = |pos: Option<usize>| -> String {
            pos.and_then(|i| cols.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let address = idx_addr
            .and_then(|i| cols.get(i))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                cols.get(1)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();
        if address.is_empty() {
            continue;
        }
        let label = {
            let l = get(idx_label);
            if l.is_empty() {
                address.clone()
            } else {
                l
            }
        };
        let port = get(idx_port)
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .unwrap_or(22);
        let username = {
            let u = get(idx_user);
            (!u.is_empty()).then_some(u)
        };
        let password = {
            let p = get(idx_pass);
            (!p.is_empty()).then(|| Zeroizing::new(p))
        };
        let tags: Vec<String> = get(idx_tags)
            .split([';', ','])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        out.push(ExternalPreviewHost {
            id: format!("termius-csv-{idx}-{address}"),
            label,
            address,
            port,
            username,
            has_password: password.is_some(),
            password,
            identity_file: None,
            proxy_jump: None,
            os_hint: None,
            tags,
        });
    }
    out
}

/// Parses a Termius JSON export (or Termius CSV export fallback) into [`ExternalImportPreview`].
pub fn parse_termius_export(text: &str) -> ExternalImportPreview {
    let trimmed = text.trim().trim_start_matches('\u{feff}');
    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.contains(',')
            && (lower.contains("hostname") || lower.contains("address") || lower.contains("host"))
        {
            return ExternalImportPreview {
                hosts: parse_termius_csv_fallback(trimmed),
                keys: Vec::new(),
                needs_vault_passphrase: false,
            };
        }
        return ExternalImportPreview::default();
    };

    #[derive(Clone)]
    struct IdentEntry {
        username: Option<String>,
        password: Option<Zeroizing<String>>,
    }

    let mut identities_map: HashMap<String, IdentEntry> = HashMap::new();
    if let Some(idents) = parsed.get("identities").and_then(Value::as_array) {
        for ident in idents {
            let id = value_id_str(ident, &["id"]);
            let label = value_nonempty_str(ident, &["label", "name"]);
            let username = value_nonempty_str(ident, &["username", "user_name", "user", "login"]);
            let password = value_nonempty_str(ident, &["password"]).map(Zeroizing::new);
            let entry = IdentEntry {
                username: username.clone(),
                password,
            };
            if let Some(id) = id {
                identities_map.insert(id, entry.clone());
            }
            if let Some(lbl) = label {
                identities_map.insert(lbl, entry.clone());
            }
            if let Some(usr) = username {
                identities_map.insert(usr, entry);
            }
        }
    }

    let mut keys = Vec::new();
    let mut key_map: HashMap<String, ExternalPreviewKey> = HashMap::new();
    if let Some(raw_keys) = parsed.get("keys").and_then(Value::as_array) {
        for raw_key in raw_keys {
            let priv_pem = value_nonempty_str(raw_key, &["private_key", "privateKey"]);
            let Some(priv_pem) = priv_pem else {
                continue;
            };
            let label = value_nonempty_str(raw_key, &["label", "name", "id"])
                .unwrap_or_else(|| "key".to_string());
            let key_id = value_id_str(raw_key, &["id"]).unwrap_or_else(|| label.clone());
            let passphrase = value_nonempty_str(raw_key, &["passphrase"]).map(Zeroizing::new);
            let key_type =
                match inspect_private_key(&priv_pem, passphrase.as_deref().map(String::as_str)) {
                    InspectOutcome::Ready(info) => format!("{:?}", info.key_type),
                    InspectOutcome::NeedsPassphrase => "OpenSSH (Encrypted)".to_string(),
                    InspectOutcome::Invalid(_) => "unknown".to_string(),
                };
            let pk = ExternalPreviewKey {
                id: key_id.clone(),
                label: label.clone(),
                path: label,
                key_type,
                private_key: Some(Zeroizing::new(priv_pem)),
                passphrase,
            };
            key_map.insert(key_id, pk.clone());
            keys.push(pk);
        }
    }

    let raw_hosts: Vec<&Value> = if let Some(arr) = parsed.as_array() {
        arr.iter().collect()
    } else if let Some(arr) = parsed.get("hosts").and_then(Value::as_array) {
        arr.iter().collect()
    } else {
        Vec::new()
    };

    let mut hosts = Vec::with_capacity(raw_hosts.len());
    for (idx, item) in raw_hosts.into_iter().enumerate() {
        let Some(address) = value_nonempty_str(item, &["address", "hostname", "host", "ip"]) else {
            continue;
        };
        let label = value_nonempty_str(item, &["label", "name", "alias", "ascii_alias"])
            .unwrap_or_else(|| address.clone());
        let ssh_cfg = item.get("ssh_config").or_else(|| item.get("sshConfig"));
        let port = item
            .get("port")
            .or_else(|| ssh_cfg.and_then(|c| c.get("port")))
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|&p| p > 0)
            .unwrap_or(22);

        let cred_obj = item
            .get("credentials")
            .or_else(|| item.get("identity"))
            .or_else(|| ssh_cfg.and_then(|c| c.get("identity")))
            .or_else(|| ssh_cfg.and_then(|c| c.get("credentials")));

        let ident_id = value_id_str(
            item,
            &[
                "identity_id",
                "identityId",
                "visible_identity_id",
                "visibleIdentityId",
            ],
        )
        .or_else(|| ssh_cfg.and_then(|cfg| value_id_str(cfg, &["identity_id", "identityId"])));

        let cred_user = cred_obj
            .and_then(|c| value_nonempty_str(c, &["username", "user_name", "user", "login"]));
        let cred_pass = cred_obj
            .and_then(|c| value_nonempty_str(c, &["password"]))
            .map(Zeroizing::new);

        let username = value_nonempty_str(item, &["username", "user_name", "user", "login"])
            .or(cred_user)
            .or_else(|| {
                ident_id
                    .as_ref()
                    .and_then(|id| identities_map.get(id))
                    .and_then(|e| e.username.clone())
            });

        let password = value_nonempty_str(item, &["password"])
            .map(Zeroizing::new)
            .or(cred_pass)
            .or_else(|| {
                ident_id
                    .as_ref()
                    .and_then(|id| identities_map.get(id))
                    .and_then(|e| e.password.clone())
            })
            .or_else(|| {
                username
                    .as_ref()
                    .and_then(|u| identities_map.get(u))
                    .and_then(|e| e.password.clone())
            });

        let key_ref = value_id_str(item, &["key_id", "keyId"])
            .or_else(|| ssh_cfg.and_then(|cfg| value_id_str(cfg, &["key_id", "keyId"])));
        let identity_file = value_nonempty_str(item, &["identity_file", "identityFile"])
            .or_else(|| key_ref.and_then(|kr| key_map.get(&kr).map(|k| k.path.clone())));
        let proxy_jump = value_nonempty_str(item, &["proxy_jump", "proxyJump"]);

        let tags = item
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| {
                        t.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let id = value_id_str(item, &["id"]).unwrap_or_else(|| format!("termius-{idx}-{address}"));

        hosts.push(ExternalPreviewHost {
            id,
            label,
            address,
            port,
            username,
            has_password: password.is_some(),
            password,
            identity_file,
            proxy_jump,
            os_hint: None,
            tags,
        });
    }

    ExternalImportPreview {
        hosts,
        keys,
        needs_vault_passphrase: false,
    }
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust YAML AST + Tabby `config.yaml` parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum YamlVal {
    Null,
    Scalar(String),
    Seq(Vec<YamlVal>),
    Map(Vec<(String, YamlVal)>),
}

impl YamlVal {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Scalar(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_seq(&self) -> Option<&[YamlVal]> {
        match self {
            Self::Seq(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&YamlVal> {
        match self {
            Self::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct YamlLine {
    indent: usize,
    text: String,
}

fn strip_yaml_comment(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            if b == b'\'' {
                in_single = true;
            } else if b == b'"' {
                in_double = true;
            } else if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
                return raw[..i].trim_end();
            }
        }
        i += 1;
    }
    raw.trim_end()
}

fn unquote_yaml_scalar(raw: &str) -> YamlVal {
    let s = raw.trim();
    if s.is_empty() || s == "null" || s == "~" {
        return YamlVal::Null;
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return YamlVal::Scalar(out);
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        let inner = &s[1..s.len() - 1];
        return YamlVal::Scalar(inner.replace("''", "'"));
    }
    if s.starts_with('[') && s.ends_with(']') {
        let inner = s[1..s.len() - 1].trim();
        if inner.is_empty() {
            return YamlVal::Seq(Vec::new());
        }
        let items = split_flow_items(inner)
            .into_iter()
            .map(unquote_yaml_scalar)
            .collect();
        return YamlVal::Seq(items);
    }
    if s.starts_with('{') && s.ends_with('}') {
        let inner = s[1..s.len() - 1].trim();
        if inner.is_empty() {
            return YamlVal::Map(Vec::new());
        }
        let mut pairs = Vec::new();
        for part in split_flow_items(inner) {
            if let Some((k, v)) = split_yaml_key_val(part) {
                pairs.push((unquote_key(k), unquote_yaml_scalar(v)));
            }
        }
        return YamlVal::Map(pairs);
    }
    YamlVal::Scalar(s.to_string())
}

fn split_flow_items(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            match b {
                b'\'' => in_single = true,
                b'"' => in_double = true,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    out.push(s[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start <= s.len() {
        let tail = s[start..].trim();
        if !tail.is_empty() {
            out.push(tail);
        }
    }
    out
}

fn unquote_key(raw: &str) -> String {
    match unquote_yaml_scalar(raw) {
        YamlVal::Scalar(s) => s,
        _ => raw.trim().to_string(),
    }
}

fn split_yaml_key_val(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
        } else if in_double {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_double = false;
            }
        } else {
            if b == b'\'' {
                in_single = true;
            } else if b == b'"' {
                in_double = true;
            } else if b == b':' {
                let after_is_delim = i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace();
                if after_is_delim {
                    let key = s[..i].trim();
                    let val = s[i + 1..].trim();
                    if !key.is_empty() {
                        return Some((key, val));
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn preprocess_yaml_lines(text: &str) -> Vec<YamlLine> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let no_comment = strip_yaml_comment(raw);
        let trimmed = no_comment.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
            continue;
        }
        let indent = no_comment.len() - no_comment.trim_start_matches(' ').len();
        out.push(YamlLine {
            indent,
            text: trimmed.to_string(),
        });
    }
    out
}

fn parse_yaml_block(lines: &[YamlLine], pos: &mut usize, min_indent: usize) -> YamlVal {
    if *pos >= lines.len() || lines[*pos].indent < min_indent {
        return YamlVal::Null;
    }
    let block_indent = lines[*pos].indent;
    if lines[*pos].text == "-" || lines[*pos].text.starts_with("- ") {
        parse_yaml_seq(lines, pos, block_indent)
    } else if split_yaml_key_val(&lines[*pos].text).is_some() {
        parse_yaml_map(lines, pos, block_indent)
    } else {
        let val = unquote_yaml_scalar(&lines[*pos].text);
        *pos += 1;
        val
    }
}

fn parse_yaml_seq(lines: &[YamlLine], pos: &mut usize, seq_indent: usize) -> YamlVal {
    let mut items = Vec::new();
    while *pos < lines.len() {
        let line = &lines[*pos];
        if line.indent < seq_indent {
            break;
        }
        if line.indent > seq_indent {
            break;
        }
        let rest = if line.text == "-" {
            ""
        } else if let Some(after) = line.text.strip_prefix("- ") {
            after.trim()
        } else {
            break;
        };

        if rest.is_empty() {
            *pos += 1;
            let child = parse_yaml_block(lines, pos, seq_indent + 1);
            items.push(child);
        } else if let Some((k, v)) = split_yaml_key_val(rest) {
            // Inline `- key: val` starts a map whose subsequent keys sit at indent > seq_indent.
            let mut map_entries = Vec::new();
            let key_indent = line.indent + 2;
            *pos += 1;
            if v.is_empty() {
                let child = parse_yaml_block(lines, pos, key_indent + 1);
                map_entries.push((unquote_key(k), child));
            } else {
                map_entries.push((unquote_key(k), unquote_yaml_scalar(v)));
            }
            while *pos < lines.len() && lines[*pos].indent >= key_indent {
                let next = &lines[*pos];
                if next.indent > key_indent {
                    // Unexpected extra indent; consume or break cleanly.
                    break;
                }
                if next.text == "-" || next.text.starts_with("- ") {
                    break;
                }
                if let Some((nk, nv)) = split_yaml_key_val(&next.text) {
                    *pos += 1;
                    if nv.is_empty() {
                        let child = parse_yaml_block(lines, pos, key_indent + 1);
                        map_entries.push((unquote_key(nk), child));
                    } else {
                        map_entries.push((unquote_key(nk), unquote_yaml_scalar(nv)));
                    }
                } else {
                    break;
                }
            }
            items.push(YamlVal::Map(map_entries));
        } else {
            items.push(unquote_yaml_scalar(rest));
            *pos += 1;
        }
    }
    YamlVal::Seq(items)
}

fn parse_yaml_map(lines: &[YamlLine], pos: &mut usize, map_indent: usize) -> YamlVal {
    let mut entries = Vec::new();
    while *pos < lines.len() {
        let line = &lines[*pos];
        if line.indent != map_indent {
            break;
        }
        if line.text == "-" || line.text.starts_with("- ") {
            break;
        }
        let Some((k, v)) = split_yaml_key_val(&line.text) else {
            *pos += 1;
            continue;
        };
        *pos += 1;
        if v.is_empty() {
            let child = if *pos < lines.len()
                && (lines[*pos].indent > map_indent
                    || (lines[*pos].indent == map_indent
                        && (lines[*pos].text == "-" || lines[*pos].text.starts_with("- "))))
            {
                let child_indent = lines[*pos].indent;
                parse_yaml_block(lines, pos, child_indent)
            } else {
                YamlVal::Null
            };
            entries.push((unquote_key(k), child));
        } else {
            entries.push((unquote_key(k), unquote_yaml_scalar(v)));
        }
    }
    YamlVal::Map(entries)
}

fn parse_yaml_doc(text: &str) -> YamlVal {
    let lines = preprocess_yaml_lines(text);
    let mut pos = 0;
    parse_yaml_block(&lines, &mut pos, 0)
}

/// Parses a Tabby `config.yaml` export (including encrypted Tabby Vault secrets if `vault_passphrase`
/// is supplied) into [`ExternalImportPreview`].
pub fn parse_tabby_config(text: &str, vault_passphrase: Option<&str>) -> ExternalImportPreview {
    let doc = parse_yaml_doc(text);

    let vault_node = doc.get("vault");
    let vault_data = vault_node
        .and_then(|v| v.get("data"))
        .and_then(YamlVal::as_str);
    let vault_salt = vault_node
        .and_then(|v| v.get("salt"))
        .and_then(YamlVal::as_str);
    let vault_iv = vault_node
        .and_then(|v| v.get("iv"))
        .and_then(YamlVal::as_str);

    let has_vault = matches!(
        (vault_data, vault_salt, vault_iv),
        (Some(d), Some(s), Some(i)) if !d.trim().is_empty() && !s.trim().is_empty() && !i.trim().is_empty()
    );
    let mut needs_vault_passphrase = has_vault;
    let mut secrets_by_profile_id: HashMap<String, Zeroizing<String>> = HashMap::new();

    if has_vault {
        if let (Some(pw), Some(d), Some(s), Some(iv)) = (
            vault_passphrase.filter(|p| !p.is_empty()),
            vault_data,
            vault_salt,
            vault_iv,
        ) {
            if let Ok(decrypted_json) = decrypt_tabby_vault(d, s, iv, pw) {
                if let Ok(vault_obj) = serde_json::from_str::<Value>(decrypted_json.as_str()) {
                    needs_vault_passphrase = false;
                    if let Some(arr) = vault_obj.get("secrets").and_then(Value::as_array) {
                        for item in arr {
                            let Some(val) = item.get("value").and_then(Value::as_str) else {
                                continue;
                            };
                            let profile_id = match item.get("key") {
                                Some(Value::Object(kobj)) => kobj
                                    .get("profileId")
                                    .or_else(|| kobj.get("id"))
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                                Some(Value::String(s)) => Some(s.clone()),
                                _ => None,
                            };
                            if let Some(pid) = profile_id {
                                secrets_by_profile_id.insert(pid, Zeroizing::new(val.to_string()));
                            }
                        }
                    } else if let Some(obj) = vault_obj.get("secrets").and_then(Value::as_object) {
                        for (k, v) in obj {
                            if let Some(s) = v.as_str() {
                                secrets_by_profile_id
                                    .insert(k.clone(), Zeroizing::new(s.to_string()));
                            }
                        }
                    }
                }
            }
        }
    }

    let raw_profiles = doc
        .get("profiles")
        .and_then(YamlVal::as_seq)
        .or_else(|| {
            doc.get("ssh")
                .and_then(|s| s.get("profiles"))
                .and_then(YamlVal::as_seq)
        })
        .unwrap_or(&[]);

    let mut hosts = Vec::new();
    let mut keys = Vec::new();
    let mut key_seen = HashSet::new();

    for (idx, prof) in raw_profiles.iter().enumerate() {
        let opts = prof.get("options").unwrap_or(prof);
        let p_type = prof.get("type").and_then(YamlVal::as_str).unwrap_or("");
        let has_host_field = opts
            .get("host")
            .or_else(|| opts.get("hostname"))
            .and_then(YamlVal::as_str)
            .is_some();
        if p_type != "ssh" && !has_host_field {
            continue;
        }
        let Some(address) = opts
            .get("host")
            .or_else(|| opts.get("hostname"))
            .or_else(|| opts.get("address"))
            .and_then(YamlVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            continue;
        };

        let label = prof
            .get("name")
            .or_else(|| opts.get("name"))
            .and_then(YamlVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| address.clone());

        let port = opts
            .get("port")
            .and_then(YamlVal::as_str)
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(22);

        let username = opts
            .get("user")
            .or_else(|| opts.get("username"))
            .and_then(YamlVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let p_id = prof
            .get("id")
            .and_then(YamlVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut password = opts
            .get("password")
            .and_then(YamlVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Zeroizing::new(s.to_string()));
        if password.is_none() {
            if let Some(pid) = &p_id {
                if let Some(secret) = secrets_by_profile_id.get(pid) {
                    password = Some(secret.clone());
                }
            }
        }

        let mut priv_keys = Vec::new();
        if let Some(seq) = opts.get("privateKeys").and_then(YamlVal::as_seq) {
            for item in seq {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    priv_keys.push(s.to_string());
                }
            }
        } else if let Some(s) = opts
            .get("privateKey")
            .or_else(|| opts.get("privateKeys"))
            .and_then(YamlVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            priv_keys.push(s.to_string());
        }

        let identity_file = priv_keys.first().cloned();
        for p_str in priv_keys {
            if key_seen.insert(p_str.clone()) {
                let lbl = Path::new(&p_str)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&p_str)
                    .to_string();
                keys.push(ExternalPreviewKey {
                    id: p_str.clone(),
                    label: lbl,
                    path: p_str,
                    key_type: "OpenSSH (Tabby)".to_string(),
                    private_key: None,
                    passphrase: None,
                });
            }
        }

        let proxy_jump = opts
            .get("jumpHost")
            .and_then(YamlVal::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        hosts.push(ExternalPreviewHost {
            id: p_id.unwrap_or_else(|| format!("tabby-{idx}-{address}")),
            label,
            address,
            port,
            username,
            has_password: password.is_some(),
            password,
            identity_file,
            proxy_jump,
            os_hint: None,
            tags: Vec::new(),
        });
    }

    ExternalImportPreview {
        hosts,
        keys,
        needs_vault_passphrase,
    }
}

fn lookup_tabby_os_keychain(
    host: &str,
    port: u16,
    user: Option<&str>,
) -> Option<Zeroizing<String>> {
    let svc = format!("ssh@{host}:{port}");
    if let Some(u) = user.filter(|u| !u.is_empty()) {
        if let Ok(entry) = keyring::Entry::new(&svc, u) {
            if let Ok(pw) = entry.get_password() {
                if !pw.is_empty() {
                    return Some(Zeroizing::new(pw));
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut cmd = std::process::Command::new("secret-tool");
        cmd.args(["lookup", "service", &svc]);
        if let Some(u) = user.filter(|u| !u.is_empty()) {
            cmd.args(["account", u]);
        }
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let pw = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !pw.is_empty() {
                    return Some(Zeroizing::new(pw));
                }
            }
        }
    }
    None
}

/// Reads local Tabby `config.yaml` and enriches SSH hosts with passwords from OS keychain
/// (`ssh@<host>:<port>`) when not already unlocked via Tabby vault.
pub fn read_local_tabby(
    tabby_path: Option<&Path>,
    vault_passphrase: Option<&str>,
) -> Result<ExternalImportPreview, GemaError> {
    let path = tabby_path
        .map(Path::to_path_buf)
        .unwrap_or_else(default_tabby_config_path);
    if !path.is_file() {
        return Err(GemaError::Storage(format!(
            "Tabby configuration file not found at: {}",
            path.display()
        )));
    }
    let content = read_bounded_utf8(&path, MAX_EXTERNAL_FILE_BYTES)?;
    let mut preview = parse_tabby_config(&content, vault_passphrase);
    for host in &mut preview.hosts {
        if host.password.is_none() && !host.address.is_empty() {
            if let Some(pw) =
                lookup_tabby_os_keychain(&host.address, host.port, host.username.as_deref())
            {
                host.password = Some(pw);
                host.has_password = true;
            }
        }
    }
    Ok(preview)
}

// ---------------------------------------------------------------------------
// Pure-Rust Chromium IndexedDB LevelDB + Snappy Reader + Termius Decoders
// ---------------------------------------------------------------------------

fn read_varint32(buf: &[u8], off: usize) -> Option<(u32, usize)> {
    let mut res = 0u32;
    let mut shift = 0u32;
    let mut p = off;
    while p < buf.len() && shift < 35 {
        let b = buf[p];
        p += 1;
        res |= u32::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some((res, p));
        }
        shift += 7;
    }
    None
}

fn read_varint64(buf: &[u8], off: usize) -> Option<(u64, usize)> {
    let mut res = 0u64;
    let mut shift = 0u32;
    let mut p = off;
    while p < buf.len() && shift < 70 {
        let b = buf[p];
        p += 1;
        res |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some((res, p));
        }
        shift += 7;
    }
    None
}

fn read_zigzag_varint(buf: &[u8], off: usize) -> Option<i64> {
    let (u, _) = read_varint64(buf, off)?;
    let signed = ((u >> 1) as i64) ^ -((u & 1) as i64);
    Some(signed)
}

/// Decompresses a Snappy-compressed LevelDB data/index block (bounded to 16 MiB).
pub fn snappy_uncompress(input: &[u8]) -> Result<Vec<u8>, GemaError> {
    let (target_len_u32, mut ip) = read_varint32(input, 0)
        .ok_or_else(|| GemaError::Storage("Invalid Snappy length header".to_string()))?;
    let target_len = target_len_u32 as usize;
    if target_len > MAX_SNAPPY_UNCOMPRESSED_BYTES {
        return Err(GemaError::Validation(
            "Snappy block exceeds safety limit".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(target_len);
    while ip < input.len() {
        let tag = input[ip];
        let kind = tag & 0x03;
        if kind == 0 {
            let mut lit_len = usize::from(tag >> 2) + 1;
            ip += 1;
            if lit_len > 60 {
                let extra = lit_len - 60;
                if ip + extra > input.len() {
                    return Err(GemaError::Storage("Truncated Snappy literal".to_string()));
                }
                let mut acc = 0usize;
                for i in 0..extra {
                    acc |= usize::from(input[ip + i]) << (8 * i);
                }
                lit_len = acc
                    .checked_add(1)
                    .ok_or_else(|| GemaError::Storage("Snappy literal overflow".to_string()))?;
                ip += extra;
            }
            if ip + lit_len > input.len() || out.len() + lit_len > target_len {
                return Err(GemaError::Storage(
                    "Snappy literal out of bounds".to_string(),
                ));
            }
            out.extend_from_slice(&input[ip..ip + lit_len]);
            ip += lit_len;
        } else {
            let (copy_len, offset) = match kind {
                1 => {
                    if ip + 1 >= input.len() {
                        return Err(GemaError::Storage("Truncated Snappy copy1".to_string()));
                    }
                    let clen = usize::from((tag >> 2) & 0x07) + 4;
                    let off = (usize::from(tag >> 5) << 8) | usize::from(input[ip + 1]);
                    ip += 2;
                    (clen, off)
                }
                2 => {
                    if ip + 2 >= input.len() {
                        return Err(GemaError::Storage("Truncated Snappy copy2".to_string()));
                    }
                    let clen = usize::from(tag >> 2) + 1;
                    let off = usize::from(u16::from_le_bytes([input[ip + 1], input[ip + 2]]));
                    ip += 3;
                    (clen, off)
                }
                _ => {
                    if ip + 4 >= input.len() {
                        return Err(GemaError::Storage("Truncated Snappy copy4".to_string()));
                    }
                    let clen = usize::from(tag >> 2) + 1;
                    let off = u32::from_le_bytes([
                        input[ip + 1],
                        input[ip + 2],
                        input[ip + 3],
                        input[ip + 4],
                    ]) as usize;
                    ip += 5;
                    (clen, off)
                }
            };
            if offset == 0 || offset > out.len() || out.len() + copy_len > target_len {
                return Err(GemaError::Storage("Invalid Snappy copy offset".to_string()));
            }
            for _ in 0..copy_len {
                let b = out[out.len() - offset];
                out.push(b);
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct RawLevelDbRecord {
    user_key: Vec<u8>,
    seq: u64,
    rec_type: u8,
    value: Vec<u8>,
}

fn read_sstable_block(file: &[u8], off: u64, size: u64) -> Option<Vec<u8>> {
    let off = usize::try_from(off).ok()?;
    let size = usize::try_from(size).ok()?;
    let end = off.checked_add(size)?;
    if end >= file.len() {
        return None;
    }
    let raw = &file[off..end];
    let comp_type = file[end];
    match comp_type {
        0 => Some(raw.to_vec()),
        1 => snappy_uncompress(raw).ok(),
        _ => None,
    }
}

fn parse_sstable_block_entries(block: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    if block.len() < 4 {
        return Vec::new();
    }
    let num_restarts = u32::from_le_bytes([
        block[block.len() - 4],
        block[block.len() - 3],
        block[block.len() - 2],
        block[block.len() - 1],
    ]) as usize;
    let footer_bytes = match num_restarts.checked_mul(4).and_then(|n| n.checked_add(4)) {
        Some(n) if n <= block.len() => n,
        _ => return Vec::new(),
    };
    let restarts_start = block.len() - footer_bytes;
    let mut p = 0usize;
    let mut last_key = Vec::new();
    let mut entries = Vec::new();
    while p < restarts_start {
        let Some((shared, np)) = read_varint32(block, p) else {
            break;
        };
        let Some((non_shared, np2)) = read_varint32(block, np) else {
            break;
        };
        let Some((val_len, np3)) = read_varint32(block, np2) else {
            break;
        };
        let shared = shared as usize;
        let non_shared = non_shared as usize;
        let val_len = val_len as usize;
        if shared > last_key.len() || np3 + non_shared + val_len > restarts_start {
            break;
        }
        let mut full_key = Vec::with_capacity(shared + non_shared);
        full_key.extend_from_slice(&last_key[..shared]);
        full_key.extend_from_slice(&block[np3..np3 + non_shared]);
        let val_start = np3 + non_shared;
        let value = block[val_start..val_start + val_len].to_vec();
        p = val_start + val_len;
        last_key = full_key.clone();
        entries.push((full_key, value));
    }
    entries
}

fn read_sstable(file: &[u8], out: &mut Vec<RawLevelDbRecord>) {
    if file.len() < 48 {
        return;
    }
    let footer = &file[file.len() - 48..];
    if footer[40..48] != SSTABLE_MAGIC {
        return;
    }
    let mut p = 0usize;
    let Some((_, np)) = read_varint64(footer, p) else {
        return;
    };
    p = np;
    let Some((_, np)) = read_varint64(footer, p) else {
        return;
    };
    p = np;
    let Some((index_off, np)) = read_varint64(footer, p) else {
        return;
    };
    p = np;
    let Some((index_size, _)) = read_varint64(footer, p) else {
        return;
    };
    let Some(index_block) = read_sstable_block(file, index_off, index_size) else {
        return;
    };
    for (_, handle) in parse_sstable_block_entries(&index_block) {
        let Some((d_off, q1)) = read_varint64(&handle, 0) else {
            continue;
        };
        let Some((d_size, _)) = read_varint64(&handle, q1) else {
            continue;
        };
        let Some(data_block) = read_sstable_block(file, d_off, d_size) else {
            continue;
        };
        for (key, value) in parse_sstable_block_entries(&data_block) {
            if key.len() < 8 {
                continue;
            }
            let split = key.len() - 8;
            let user_key = key[..split].to_vec();
            let trailer = u64::from_le_bytes([
                key[split],
                key[split + 1],
                key[split + 2],
                key[split + 3],
                key[split + 4],
                key[split + 5],
                key[split + 6],
                key[split + 7],
            ]);
            let rec_type = (trailer & 0xff) as u8;
            let seq = trailer >> 8;
            out.push(RawLevelDbRecord {
                user_key,
                seq,
                rec_type,
                value,
            });
        }
    }
}

fn flush_wal_batch(buf: &[u8], out: &mut Vec<RawLevelDbRecord>) {
    if buf.len() < 12 {
        return;
    }
    let mut seq = u64::from_le_bytes([
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
    ]);
    let count = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let mut p = 12usize;
    for _ in 0..count {
        if p >= buf.len() {
            break;
        }
        let rec_type = buf[p];
        p += 1;
        let Some((k_len, np)) = read_varint32(buf, p) else {
            break;
        };
        let k_len = k_len as usize;
        if np + k_len > buf.len() {
            break;
        }
        let user_key = buf[np..np + k_len].to_vec();
        p = np + k_len;
        let value = if rec_type == 1 {
            let Some((v_len, vp)) = read_varint32(buf, p) else {
                break;
            };
            let v_len = v_len as usize;
            if vp + v_len > buf.len() {
                break;
            }
            p = vp + v_len;
            buf[vp..vp + v_len].to_vec()
        } else {
            Vec::new()
        };
        out.push(RawLevelDbRecord {
            user_key,
            seq,
            rec_type,
            value,
        });
        seq = seq.saturating_add(1);
    }
}

fn read_wal_log(file: &[u8], out: &mut Vec<RawLevelDbRecord>) {
    let mut pending: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    while pos + 7 <= file.len() {
        let block_end = (pos + LEVELDB_LOG_BLOCK_SIZE).min(file.len());
        let mut bp = pos;
        while bp + 7 <= block_end {
            let len = u16::from_le_bytes([file[bp + 4], file[bp + 5]]) as usize;
            let rtype = file[bp + 6];
            let d_start = bp + 7;
            if rtype == 0 || d_start + len > block_end {
                break;
            }
            let data = &file[d_start..d_start + len];
            match rtype {
                1 => {
                    flush_wal_batch(data, out);
                    pending.clear();
                }
                2 => {
                    pending.clear();
                    pending.extend_from_slice(data);
                }
                3 => {
                    pending.extend_from_slice(data);
                }
                4 => {
                    pending.extend_from_slice(data);
                    flush_wal_batch(&pending, out);
                    pending.clear();
                }
                _ => {}
            }
            bp = d_start + len;
        }
        pos = block_end;
    }
}

/// Reads a Chromium IndexedDB LevelDB directory (`.ldb`/`.sst` + `.log`) and returns all live
/// `(value, seq)` records with the highest sequence number per user key.
pub fn read_current_leveldb_records(db_dir: &Path) -> Result<Vec<(Vec<u8>, u64)>, GemaError> {
    let entries = fs::read_dir(db_dir).map_err(|err| {
        GemaError::Storage(format!(
            "Failed to read LevelDB directory {}: {err}",
            db_dir.display()
        ))
    })?;
    let mut sstable_paths = Vec::new();
    let mut log_paths = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_LEVELDB_FILE_BYTES {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("ldb") | Some("sst") => sstable_paths.push(path),
            Some("log") => log_paths.push(path),
            _ => {}
        }
    }
    sstable_paths.sort();
    log_paths.sort();

    let mut records = Vec::new();
    for p in sstable_paths {
        if let Ok(bytes) = fs::read(&p) {
            read_sstable(&bytes, &mut records);
        }
    }
    for p in log_paths {
        if let Ok(bytes) = fs::read(&p) {
            read_wal_log(&bytes, &mut records);
        }
    }

    let mut winners: HashMap<Vec<u8>, RawLevelDbRecord> = HashMap::new();
    for r in records {
        match winners.get(&r.user_key) {
            Some(prev) if prev.seq >= r.seq => {}
            _ => {
                winners.insert(r.user_key.clone(), r);
            }
        }
    }

    Ok(winners
        .into_values()
        .filter(|r| r.rec_type == 1)
        .map(|r| (r.value, r.seq))
        .collect())
}

fn find_bytes(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.is_empty() || start + needle.len() > haystack.len() {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|rel| start + rel)
}

fn read_v8_string_at(buf: &[u8], offset: usize) -> Option<String> {
    if offset >= buf.len() {
        return None;
    }
    match buf[offset] {
        0x22 | 0x27 => {
            let (len, start) = read_varint32(buf, offset + 1)?;
            let end = start.checked_add(len as usize)?;
            if end <= buf.len() {
                Some(String::from_utf8_lossy(&buf[start..end]).into_owned())
            } else {
                None
            }
        }
        0x63 => {
            let (len, start) = read_varint32(buf, offset + 1)?;
            let end = start.checked_add(len as usize)?;
            if end <= buf.len() {
                let units: Vec<u16> = buf[start..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                Some(String::from_utf16_lossy(&units))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn decrypt_termius_field(b64: &str, key: &[u8; 32]) -> Option<Zeroizing<String>> {
    if !b64.starts_with("BA") {
        return None;
    }
    let raw = Zeroizing::new(B64.decode(b64).ok()?);
    if raw.len() < 27 || raw[0] != 4 {
        return None;
    }
    let nonce: [u8; 24] = raw[2..26].try_into().ok()?;
    let pt = xsalsa20poly1305_open_easy(&raw[26..], &nonce, key).ok()?;
    String::from_utf8(pt.to_vec()).ok().map(Zeroizing::new)
}

fn scan_ba_tokens(bytes: &[u8], min_len: usize) -> Vec<&str> {
    let is_b64 = |b: u8| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=';
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'B' && bytes[i + 1] == b'A' && is_b64(bytes[i + 2]) {
            let start = i;
            let mut end = i + 2;
            while end < bytes.len() && is_b64(bytes[end]) {
                end += 1;
            }
            if end - start >= min_len {
                if let Ok(s) = std::str::from_utf8(&bytes[start..end]) {
                    out.push(s);
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn extract_v8_property(buf: &[u8], prop_name: &str, key: &[u8; 32]) -> Option<Zeroizing<String>> {
    let mut marker = Vec::with_capacity(prop_name.len() + 1);
    marker.extend_from_slice(prop_name.as_bytes());
    marker.push(b'"');
    if let Some(idx) = find_bytes(buf, &marker, 0) {
        if let Some(raw_val) = read_v8_string_at(buf, idx + marker.len() - 1) {
            if raw_val.starts_with("BA") {
                if let Some(dec) = decrypt_termius_field(&raw_val, key) {
                    return Some(dec);
                }
            } else {
                return Some(Zeroizing::new(raw_val));
            }
        }
    }

    if let Some(prop_idx) = find_bytes(buf, prop_name.as_bytes(), 0) {
        let end = (prop_idx + 300).min(buf.len());
        for tok in scan_ba_tokens(&buf[prop_idx..end], 22) {
            if let Some(dec) = decrypt_termius_field(tok, key) {
                return Some(dec);
            }
        }
    }
    None
}

fn extract_trailing_digits_after(buf: &[u8], marker: &[u8]) -> Option<String> {
    let idx = find_bytes(buf, marker, 0)?;
    let mut p = idx + marker.len();
    let mut digits = String::new();
    while p < buf.len() && buf[p].is_ascii_digit() {
        digits.push(char::from(buf[p]));
        p += 1;
    }
    if !digits.is_empty() && p < buf.len() && buf[p] == b'/' {
        Some(digits)
    } else {
        None
    }
}

fn extract_nested_id(buf: &[u8], parent_marker: &[u8]) -> Option<String> {
    let idx = find_bytes(buf, parent_marker, 0)?;
    let search_end = (idx + 20).min(buf.len());
    let id_idx = find_bytes(&buf[..search_end], b"idI", idx)?;
    let val = read_zigzag_varint(buf, id_idx + 3)?;
    Some(val.to_string())
}

fn lookup_termius_local_key() -> Option<Zeroizing<[u8; 32]>> {
    for svc in ["termius-app", "Termius"] {
        if let Ok(entry) = keyring::Entry::new(svc, "localKey") {
            if let Ok(b64) = entry.get_password() {
                if let Ok(raw) = B64.decode(b64.trim()) {
                    if let Ok(arr) = <[u8; 32]>::try_from(raw) {
                        return Some(Zeroizing::new(arr));
                    }
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    for svc in ["termius-app", "Termius"] {
        if let Ok(out) = std::process::Command::new("secret-tool")
            .args(["lookup", "service", svc, "account", "localKey"])
            .output()
        {
            if out.status.success() {
                let b64 = String::from_utf8_lossy(&out.stdout);
                if let Ok(raw) = B64.decode(b64.trim()) {
                    if let Ok(arr) = <[u8; 32]>::try_from(raw) {
                        return Some(Zeroizing::new(arr));
                    }
                }
            }
        }
    }
    None
}

/// Reads and decrypts Termius's local Chromium IndexedDB LevelDB directory using a provided 32-byte key.
pub fn read_local_termius_with_key(
    termius_db_path: &Path,
    key: &[u8; 32],
) -> Result<ExternalImportPreview, GemaError> {
    if !termius_db_path.is_dir() {
        return Err(GemaError::Storage(format!(
            "Termius LevelDB not found at: {}",
            termius_db_path.display()
        )));
    }
    let records = read_current_leveldb_records(termius_db_path)?;

    #[derive(Clone)]
    struct IdentRec {
        username: Option<String>,
        password: Option<Zeroizing<String>>,
        key_id: Option<String>,
    }

    #[derive(Clone)]
    struct KeyRec {
        id: String,
        label: Option<String>,
        private_key: Zeroizing<String>,
        passphrase: Option<Zeroizing<String>>,
    }

    #[derive(Clone)]
    struct SshCfgRec {
        ident_id: Option<String>,
        port: u16,
        key_id: Option<String>,
    }

    struct StructuredHost {
        host_id: Option<String>,
        address: String,
        label: String,
        cfg_id: Option<String>,
        direct_ident_id: Option<String>,
        direct_user: Option<String>,
    }

    let mut identities_by_id: HashMap<String, IdentRec> = HashMap::new();
    let mut identities_by_user: Vec<(String, Zeroizing<String>)> = Vec::new();
    let mut keys_by_id: HashMap<String, KeyRec> = HashMap::new();
    let mut ssh_configs_by_id: HashMap<String, SshCfgRec> = HashMap::new();
    let mut structured_hosts: Vec<StructuredHost> = Vec::new();
    let mut raw_conns: Vec<Value> = Vec::new();

    for (value, _seq) in records {
        if let Some(id) = extract_trailing_digits_after(&value, b"/api/v3/terminal/identity/") {
            let username = extract_v8_property(&value, "username", key)
                .or_else(|| extract_v8_property(&value, "user_name", key))
                .or_else(|| extract_v8_property(&value, "user", key))
                .map(|z| z.as_str().trim().to_string())
                .filter(|s| !s.is_empty());
            let password = extract_v8_property(&value, "password", key);
            let key_id = extract_nested_id(&value, b"ssh_keyo");
            if let (Some(usr), Some(pw)) = (&username, &password) {
                identities_by_user.push((usr.clone(), pw.clone()));
            }
            identities_by_id.insert(
                id,
                IdentRec {
                    username,
                    password,
                    key_id,
                },
            );
        }

        if let Some(cfg_id) = extract_trailing_digits_after(&value, b"/api/v3/terminal/ssh/config/")
        {
            let ident_id = extract_nested_id(&value, b"identityo");
            let mut port = 22u16;
            if let Some(pidx) = find_bytes(&value, b"portI", 0) {
                if let Some(decoded) = read_zigzag_varint(&value, pidx + 5) {
                    if (1..=65535).contains(&decoded) {
                        port = decoded as u16;
                    }
                }
            }
            let key_id = extract_nested_id(&value, b"ssh_keyo");
            ssh_configs_by_id.insert(
                cfg_id,
                SshCfgRec {
                    ident_id,
                    port,
                    key_id,
                },
            );
        }

        if find_bytes(&value, b"/api/v3/terminal/host/", 0).is_some() {
            let host_id = extract_trailing_digits_after(&value, b"/api/v3/terminal/host/");
            let address = extract_v8_property(&value, "address", key)
                .map(|z| z.as_str().trim().to_string())
                .filter(|s| !s.is_empty());
            let label = extract_v8_property(&value, "label", key)
                .map(|z| z.as_str().trim().to_string())
                .filter(|s| !s.is_empty());
            let direct_user = extract_v8_property(&value, "username", key)
                .or_else(|| extract_v8_property(&value, "user_name", key))
                .or_else(|| extract_v8_property(&value, "user", key))
                .map(|z| z.as_str().trim().to_string())
                .filter(|s| !s.is_empty());
            let cfg_id = extract_nested_id(&value, b"ssh_configo");
            let direct_ident_id = extract_nested_id(&value, b"identityo");

            if let Some(addr) = address {
                structured_hosts.push(StructuredHost {
                    host_id,
                    label: label.unwrap_or_else(|| addr.clone()),
                    address: addr,
                    cfg_id,
                    direct_ident_id,
                    direct_user,
                });
            }
        }

        for tok in scan_ba_tokens(&value, 32) {
            let Some(decrypted) = decrypt_termius_field(tok, key) else {
                continue;
            };
            if decrypted.trim_start().starts_with('{') {
                let Ok(obj) = serde_json::from_str::<Value>(decrypted.as_str()) else {
                    continue;
                };
                if let (Some(u), Some(pw)) = (
                    value_nonempty_str(&obj, &["username", "user_name", "user"]),
                    obj.get("password").and_then(Value::as_str),
                ) {
                    identities_by_user.push((u, Zeroizing::new(pw.to_string())));
                }
                if let (Some(priv_pem), Some(kid)) = (
                    value_nonempty_str(&obj, &["private_key"]),
                    value_id_str(&obj, &["id"]),
                ) {
                    let lbl = value_nonempty_str(&obj, &["label"]);
                    let pass = value_nonempty_str(&obj, &["passphrase"]).map(Zeroizing::new);
                    keys_by_id.insert(
                        kid.clone(),
                        KeyRec {
                            id: kid,
                            label: lbl,
                            private_key: Zeroizing::new(priv_pem),
                            passphrase: pass,
                        },
                    );
                }
                if value_nonempty_str(&obj, &["host"]).is_some()
                    && (obj.get("user_name").is_some()
                        || obj.get("username").is_some()
                        || obj.get("user").is_some()
                        || obj.get("connection_type").is_some())
                {
                    raw_conns.push(obj);
                }
            } else if decrypted.contains("PRIVATE KEY") {
                let key_id = format!("key-{}", keys_by_id.len() + 1);
                keys_by_id.insert(
                    key_id.clone(),
                    KeyRec {
                        id: key_id.clone(),
                        label: Some(key_id),
                        private_key: decrypted,
                        passphrase: None,
                    },
                );
            }
        }
    }

    let lookup_user_pw = |user: &str| -> Option<Zeroizing<String>> {
        identities_by_user
            .iter()
            .find(|(u, _)| u == user)
            .map(|(_, pw)| pw.clone())
    };

    let mut resolved: HashMap<String, ExternalPreviewHost> = HashMap::new();
    for sh in structured_hosts {
        let cfg = sh.cfg_id.as_ref().and_then(|id| ssh_configs_by_id.get(id));
        let port = cfg.map(|c| c.port).unwrap_or(22);
        let ident_id = cfg
            .and_then(|c| c.ident_id.clone())
            .or(sh.direct_ident_id.clone());
        let ident = ident_id.as_ref().and_then(|id| identities_by_id.get(id));
        let key_ref = cfg
            .and_then(|c| c.key_id.clone())
            .or_else(|| ident.and_then(|i| i.key_id.clone()));
        let identity_file = key_ref.and_then(|kr| {
            keys_by_id.get(&kr).map(|k| {
                k.label
                    .clone()
                    .unwrap_or_else(|| format!("termius-key-{kr}"))
            })
        });

        let username = sh
            .direct_user
            .or_else(|| ident.and_then(|i| i.username.clone()));
        let mut password = ident.and_then(|i| i.password.clone());
        if password.is_none() {
            if let Some(u) = &username {
                password = lookup_user_pw(u);
            }
        }
        let host_key = sh
            .host_id
            .as_ref()
            .map(|hid| format!("hid:{hid}"))
            .unwrap_or_else(|| {
                format!(
                    "addr:{}:{}:{}",
                    sh.address.to_ascii_lowercase(),
                    port,
                    username.as_deref().unwrap_or("")
                )
            });

        resolved.insert(
            host_key,
            ExternalPreviewHost {
                id: format!(
                    "termius-{}-{}",
                    sh.host_id.unwrap_or_else(|| sh.address.clone()),
                    port
                ),
                label: sh.label,
                address: sh.address,
                port,
                username,
                has_password: password.is_some(),
                password,
                identity_file,
                proxy_jump: None,
                os_hint: None,
                tags: Vec::new(),
            },
        );
    }

    for conn in raw_conns {
        let Some(address) = value_nonempty_str(&conn, &["host"]) else {
            continue;
        };
        let port = conn
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|&p| p > 0)
            .unwrap_or(22);
        let username = value_nonempty_str(&conn, &["user_name", "username", "user"]);
        let host_id = value_id_str(&conn, &["host_id"]);
        let vis_id = value_id_str(&conn, &["visible_identity_id"]);

        let addr_lower = address.to_ascii_lowercase();
        let matched_key = host_id
            .as_ref()
            .and_then(|hid| {
                let k = format!("hid:{hid}");
                resolved.contains_key(&k).then_some(k)
            })
            .or_else(|| {
                let k1 = format!(
                    "addr:{addr_lower}:{port}:{}",
                    username.as_deref().unwrap_or("")
                );
                if resolved.contains_key(&k1) {
                    return Some(k1);
                }
                let k2 = format!("addr:{addr_lower}:{port}:");
                if resolved.contains_key(&k2) {
                    return Some(k2);
                }
                resolved
                    .iter()
                    .find(|(_, h)| h.address.eq_ignore_ascii_case(&address) && h.port == port)
                    .map(|(k, _)| k.clone())
            });

        if let Some(mk) = matched_key {
            if let Some(existing) = resolved.get_mut(&mk) {
                if existing.username.is_none() {
                    existing.username = username.clone();
                }
                if existing.password.is_none() {
                    let mut pw = vis_id
                        .as_ref()
                        .and_then(|vid| identities_by_id.get(vid))
                        .and_then(|i| i.password.clone());
                    if pw.is_none() {
                        if let Some(u) = &existing.username {
                            pw = lookup_user_pw(u);
                        }
                    }
                    if pw.is_some() {
                        existing.password = pw;
                        existing.has_password = true;
                    }
                }
            }
        } else {
            let mut pw = vis_id
                .as_ref()
                .and_then(|vid| identities_by_id.get(vid))
                .and_then(|i| i.password.clone());
            if pw.is_none() {
                if let Some(u) = &username {
                    pw = lookup_user_pw(u);
                }
            }
            let identity_file = value_id_str(&conn, &["key_id"]).and_then(|kid| {
                keys_by_id.get(&kid).map(|k| {
                    k.label
                        .clone()
                        .unwrap_or_else(|| format!("termius-key-{kid}"))
                })
            });
            let label =
                value_nonempty_str(&conn, &["title", "label"]).unwrap_or_else(|| address.clone());
            let gk = host_id
                .as_ref()
                .map(|hid| format!("hid:{hid}"))
                .unwrap_or_else(|| {
                    format!(
                        "addr:{addr_lower}:{port}:{}",
                        username.as_deref().unwrap_or("")
                    )
                });
            resolved.insert(
                gk,
                ExternalPreviewHost {
                    id: format!(
                        "termius-{}-{port}",
                        host_id.unwrap_or_else(|| address.clone())
                    ),
                    label,
                    address,
                    port,
                    username,
                    has_password: pw.is_some(),
                    password: pw,
                    identity_file,
                    proxy_jump: None,
                    os_hint: None,
                    tags: Vec::new(),
                },
            );
        }
    }

    let mut hosts: Vec<ExternalPreviewHost> = resolved.into_values().collect();
    hosts.sort_by_key(|a| a.label.to_ascii_lowercase());

    let mut keys = Vec::with_capacity(keys_by_id.len());
    for (_, k) in keys_by_id {
        let key_id = format!("termius-key-{}", k.id);
        let label = k.label.unwrap_or_else(|| key_id.clone());
        keys.push(ExternalPreviewKey {
            id: key_id,
            path: label.clone(),
            label,
            key_type: "OpenSSH (Termius)".to_string(),
            private_key: Some(k.private_key),
            passphrase: k.passphrase,
        });
    }

    Ok(ExternalImportPreview {
        hosts,
        keys,
        needs_vault_passphrase: false,
    })
}

/// Reads and decrypts Termius's local IndexedDB LevelDB directory using the Termius encryption
/// key stored in the OS keychain (`termius-app` / `Termius`, account `localKey`).
pub fn read_local_termius(
    termius_db_path: Option<&Path>,
) -> Result<ExternalImportPreview, GemaError> {
    let path = termius_db_path
        .map(Path::to_path_buf)
        .unwrap_or_else(default_termius_db_path);
    if !path.is_dir() {
        return Err(GemaError::Storage(format!(
            "Termius LevelDB not found at: {}",
            path.display()
        )));
    }
    let key = lookup_termius_local_key().ok_or_else(|| {
        GemaError::SecretsUnavailable(
            "Unable to retrieve Termius encryption key from system keychain.".to_string(),
        )
    })?;
    read_local_termius_with_key(&path, &key)
}

// ---------------------------------------------------------------------------
// Commit selected external hosts & keys into VaultStore
// ---------------------------------------------------------------------------

fn expand_tilde(path_str: &str) -> PathBuf {
    if let Some(rest) = path_str.strip_prefix("~/") {
        home_dir_path().join(rest)
    } else if path_str == "~" {
        home_dir_path()
    } else {
        PathBuf::from(path_str)
    }
}

fn save_inline_or_file_key(
    store: &VaultStore,
    label: &str,
    pem: &str,
    passphrase: Option<&Zeroizing<String>>,
    report: &mut ExternalCommitReport,
) -> Option<Id> {
    match inspect_private_key(pem, passphrase.map(|z| z.as_str())) {
        InspectOutcome::Ready(info) => {
            if let Ok(existing) = store.list_keys() {
                let target_blob = info.public_key_openssh.split_whitespace().nth(1);
                if let Some(found) = existing.into_iter().find(|ek| {
                    target_blob.is_some() && ek.public_key.split_whitespace().nth(1) == target_blob
                }) {
                    return Some(found.id);
                }
            }
            let input = SshKeyInput {
                id: None,
                label: label.to_string(),
                key_type: info.key_type,
                public_key: info.public_key_openssh,
                private_key: Zeroizing::new(pem.to_string()),
                encrypted: info.encrypted,
                passphrase: match passphrase {
                    Some(pw) if !pw.is_empty() => SecretUpdate::Set(pw.clone()),
                    _ => SecretUpdate::Clear,
                },
            };
            match store.save_key(input) {
                Ok(saved) => {
                    report.keys_imported += 1;
                    Some(saved.id)
                }
                Err(err) => {
                    report.warnings.push(format!("Key '{label}': {err}"));
                    None
                }
            }
        }
        InspectOutcome::NeedsPassphrase => {
            report.warnings.push(format!(
                "Key '{label}': encrypted private key requires passphrase"
            ));
            None
        }
        InspectOutcome::Invalid(reason) => {
            report
                .warnings
                .push(format!("Key '{label}': invalid key ({reason})"));
            None
        }
    }
}

/// Imports selected preview hosts and SSH keys into [`VaultStore`], preserving passwords in the
/// OS keychain, importing inline or file-backed SSH keys, deduplicating existing entries in the
/// same vault, and resolving `ProxyJump` references when possible.
pub fn import_external_selection(
    store: &VaultStore,
    hosts: &[ExternalPreviewHost],
    keys: &[ExternalPreviewKey],
    group_id: Option<&str>,
    vault_id: Option<&str>,
) -> Result<ExternalCommitReport, GemaError> {
    let mut report = ExternalCommitReport::default();
    let mut key_cache: HashMap<String, Id> = HashMap::new();

    for k in keys {
        if let Some(pem) = &k.private_key {
            if let Some(kid) = save_inline_or_file_key(
                store,
                &k.label,
                pem.as_str(),
                k.passphrase.as_ref(),
                &mut report,
            ) {
                key_cache.insert(k.id.clone(), kid.clone());
                key_cache.insert(k.path.clone(), kid.clone());
                key_cache.insert(k.label.clone(), kid);
            }
        } else if !k.path.trim().is_empty() {
            let expanded = expand_tilde(k.path.trim());
            if expanded.is_file() {
                match read_bounded_utf8(&expanded, MAX_KEY_FILE_BYTES) {
                    Ok(pem) => {
                        if let Some(kid) = save_inline_or_file_key(
                            store,
                            &k.label,
                            &pem,
                            k.passphrase.as_ref(),
                            &mut report,
                        ) {
                            key_cache.insert(k.id.clone(), kid.clone());
                            key_cache.insert(k.path.clone(), kid.clone());
                            key_cache.insert(k.label.clone(), kid);
                        }
                    }
                    Err(err) => report
                        .warnings
                        .push(format!("Key '{}': {err}", expanded.display())),
                }
            }
        }
    }

    let existing_targets: HashSet<(String, u16, Option<String>)> = store
        .list_hosts()?
        .into_iter()
        .filter(|h| h.vault_id.as_deref() == vault_id)
        .map(|h| (h.address, h.port.unwrap_or(22), h.username))
        .collect();

    let mut saved_ids_and_jumps: Vec<(Id, HostInput, String)> = Vec::new();
    for item in hosts {
        let norm_addr = normalize_host_address(&item.address)
            .unwrap_or_else(|| item.address.trim().to_string());
        if existing_targets.contains(&(norm_addr, item.port, item.username.clone())) {
            report.duplicates_skipped += 1;
            continue;
        }

        let mut key_id = item
            .identity_file
            .as_ref()
            .and_then(|id_f| key_cache.get(id_f).cloned());
        if key_id.is_none() {
            if let Some(id_file) = &item.identity_file {
                let expanded = expand_tilde(id_file.trim());
                if expanded.is_file() {
                    if let Ok(pem) = read_bounded_utf8(&expanded, MAX_KEY_FILE_BYTES) {
                        let lbl = expanded
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(&item.label);
                        if let Some(kid) =
                            save_inline_or_file_key(store, lbl, &pem, None, &mut report)
                        {
                            key_cache.insert(id_file.clone(), kid.clone());
                            key_id = Some(kid);
                        }
                    }
                }
            }
        }

        let make_input = |pw_upd: SecretUpdate, jump_id: Option<Id>| HostInput {
            id: None,
            label: item.label.clone(),
            address: item.address.clone(),
            port: Some(item.port),
            group_id: group_id.map(str::to_string),
            tags: item.tags.clone(),
            os_hint: item.os_hint.clone(),
            username: item.username.clone(),
            password: pw_upd,
            identity_id: None,
            key_id: key_id.clone(),
            jump_host_id: jump_id,
            theme: None,
            agent_forwarding: false,
            startup_snippet_id: None,
            backspace: BackspaceMode::Default,
            mosh_enabled: false,
            telnet_enabled: false,
            telnet_port: None,
            telnet_username: None,
            telnet_password: SecretUpdate::Keep,
            proxy_type: None,
            proxy_host: None,
            proxy_port: None,
            proxy_username: None,
            proxy_password: SecretUpdate::Keep,
            favorite: false,
            vault_id: vault_id.map(str::to_string),
        };

        let saved = match &item.password {
            Some(pw) if !pw.is_empty() => {
                match store.save_host(make_input(SecretUpdate::Set(pw.clone()), None)) {
                    Ok(h) => h,
                    Err(GemaError::SecretsUnavailable(_)) => {
                        report.warnings.push(format!(
                            "Host '{}': OS keychain unavailable, saved metadata without password",
                            item.label
                        ));
                        store.save_host(make_input(SecretUpdate::Keep, None))?
                    }
                    Err(err) => return Err(err),
                }
            }
            _ => store.save_host(make_input(SecretUpdate::Keep, None))?,
        };
        report.hosts_imported += 1;

        if let Some(jump) = item
            .proxy_jump
            .as_ref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
        {
            let mut input_keep = make_input(SecretUpdate::Keep, None);
            input_keep.id = Some(saved.id.clone());
            saved_ids_and_jumps.push((saved.id, input_keep, jump.to_string()));
        }
    }

    if !saved_ids_and_jumps.is_empty() {
        let all_hosts = store.list_hosts()?;
        for (host_id, mut input_keep, jump_ref) in saved_ids_and_jumps {
            let first_hop = jump_ref
                .split(',')
                .next()
                .map(str::trim)
                .unwrap_or_default();
            if let Some(jump_host) = all_hosts.iter().find(|h| {
                h.vault_id.as_deref() == vault_id
                    && (h.label == first_hop || h.address == first_hop)
            }) {
                if jump_host.id != host_id {
                    input_keep.jump_host_id = Some(jump_host.id.clone());
                    let _ = store.save_host(input_keep);
                }
            }
        }
    }

    Ok(report)
}
