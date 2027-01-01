//! Import and export support for `.lintas.json`, OpenSSH `~/.ssh/config`,
//! and OpenSSH `known_hosts`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::Utc;
use gema_core::domain::{
    BackspaceMode, Group, GroupInput, Host, HostInput, Id, Identity, IdentityInput, KeyType,
    KnownHost, KnownHostEntry, Note, NoteInput, PortForward, PortForwardInput, PortForwardType,
    ProxyType, RemoteDesktop, RemoteDesktopInput, RemoteProtocol, SecretUpdate, Settings, Snippet,
    SnippetInput, SshKey, SshKeyInput,
};
use gema_core::quick_connect::normalize_host_address;
use gema_core::GemaError;
use gema_crypto::export_crypto::{
    derive_key, fingerprint_sha256_from_base64, new_kdf, open_value, seal_value, KdfParams,
};
use gema_crypto::{inspect_private_key, InspectOutcome};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::vault::VaultStore;

const EXPORT_CHECK: &str = "lintas-export-check";
const NOT_LINTAS_FILE_MSG: &str = "Not a valid Gema vault backup file";
const NEEDS_PASSWORD_MSG: &str = "This file is protected with a password";
const MAX_SSH_INCLUDE_DEPTH: usize = 5;

/// Single item skipped during an import along with a human-readable reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedItem {
    pub item: String,
    pub reason: String,
}

/// Summary report returned after importing `.lintas.json`, SSH config, or `known_hosts`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub imported: usize,
    pub updated: usize,
    pub duplicates: Vec<String>,
    pub skipped: Vec<SkippedItem>,
}

/// Parsed concrete host block extracted from an OpenSSH config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshConfigHost {
    pub alias: String,
    pub host_name: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<PathBuf>,
    pub proxy_jump: Option<String>,
}

/// Output of parsing an OpenSSH `~/.ssh/config` document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshConfigParseResult {
    pub hosts: Vec<SshConfigHost>,
    pub skipped: Vec<SkippedItem>,
}

/// Output of parsing an OpenSSH `known_hosts` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownHostsParseResult {
    pub entries: Vec<KnownHostEntry>,
    pub skipped: Vec<SkippedItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LintasExportKdf {
    #[serde(flatten)]
    params: KdfParams,
    check: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LintasExportDoc {
    format: &'static str,
    version: u32,
    exported_at: String,
    kdf: Option<LintasExportKdf>,
    data: ExportData,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportData {
    groups: Vec<Group>,
    hosts: Vec<ExportHost>,
    identities: Vec<ExportIdentity>,
    keys: Vec<ExportKey>,
    known_hosts: Vec<KnownHost>,
    snippets: Vec<Snippet>,
    port_forwards: Vec<PortForward>,
    remote_desktops: Vec<ExportRemoteDesktop>,
    notes: Vec<Note>,
    settings: Settings,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportHost {
    #[serde(flatten)]
    host: Host,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    telnet_password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    proxy_password: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportRemoteDesktop {
    #[serde(flatten)]
    desktop: RemoteDesktop,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportIdentity {
    #[serde(flatten)]
    identity: Identity,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportKey {
    #[serde(flatten)]
    key: SshKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    private_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    passphrase: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LintasImportDoc {
    format: String,
    version: u32,
    kdf: Option<LintasExportKdf>,
    data: ImportData,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportData {
    groups: Vec<ImportGroupDto>,
    hosts: Vec<ImportHostDto>,
    identities: Vec<ImportIdentityDto>,
    keys: Vec<ImportKeyDto>,
    known_hosts: Vec<ImportKnownHostDto>,
    #[serde(default)]
    snippets: Vec<ImportSnippetDto>,
    #[serde(default)]
    port_forwards: Vec<ImportPortForwardDto>,
    #[serde(default)]
    remote_desktops: Vec<ImportRemoteDesktopDto>,
    #[serde(default)]
    notes: Vec<ImportNoteDto>,
    #[serde(default)]
    settings: Option<Settings>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportNoteDto {
    id: String,
    title: String,
    content: String,
    tags: Vec<String>,
    vault_id: Option<String>,
    host_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportSnippetDto {
    id: String,
    label: String,
    text: String,
    tags: Vec<String>,
    vault_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportRemoteDesktopDto {
    id: String,
    label: String,
    protocol: RemoteProtocol,
    address: String,
    port: Option<u16>,
    username: Option<String>,
    domain: Option<String>,
    nla: bool,
    via_host_id: Option<String>,
    password: Option<String>,
}

impl Default for ImportRemoteDesktopDto {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            protocol: RemoteProtocol::default(),
            address: String::new(),
            port: None,
            username: None,
            domain: None,
            // Leaving it out must not weaken the login.
            nla: true,
            via_host_id: None,
            password: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportPortForwardDto {
    id: String,
    label: String,
    #[serde(rename = "type")]
    forward_type: PortForwardType,
    host_id: String,
    bind_address: Option<String>,
    bind_port: u16,
    target_host: Option<String>,
    target_port: Option<u16>,
    auto_start: bool,
    vault_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportGroupDto {
    id: String,
    name: String,
    parent_id: Option<String>,
    default_username: Option<String>,
    default_port: Option<u16>,
    default_identity_id: Option<String>,
    theme: Option<String>,
    vault_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportHostDto {
    id: String,
    label: String,
    address: String,
    port: Option<u16>,
    group_id: Option<String>,
    tags: Vec<String>,
    os_hint: Option<String>,
    username: Option<String>,
    identity_id: Option<String>,
    key_id: Option<String>,
    jump_host_id: Option<String>,
    theme: Option<String>,
    agent_forwarding: bool,
    startup_snippet_id: Option<String>,
    backspace: BackspaceMode,
    mosh_enabled: bool,
    telnet_enabled: bool,
    telnet_port: Option<u16>,
    telnet_username: Option<String>,
    proxy_type: Option<ProxyType>,
    proxy_host: Option<String>,
    proxy_port: Option<u16>,
    proxy_username: Option<String>,
    favorite: bool,
    vault_id: Option<String>,
    password: Option<String>,
    telnet_password: Option<String>,
    proxy_password: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportIdentityDto {
    id: String,
    label: String,
    username: String,
    key_id: Option<String>,
    password: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportKeyDto {
    id: String,
    label: String,
    #[serde(rename = "type")]
    key_type: Option<KeyType>,
    public_key: String,
    certificate: Option<String>,
    encrypted: bool,
    private_key: Option<String>,
    passphrase: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ImportKnownHostDto {
    host: String,
    port: u16,
    key_type: String,
    public_key: String,
}

/// Exports the Vault to `.lintas.json` format.
///
/// Secrets (passwords, private keys, passphrases) are encrypted with `scrypt` + `AES-256-GCM`
/// when `password` is `Some` and non-empty; otherwise secrets are completely omitted.
pub fn export_lintas_json(store: &VaultStore, password: Option<&str>) -> Result<String, GemaError> {
    let non_empty_password = password.filter(|p| !p.is_empty());
    let (kdf_doc, derived_key) = if let Some(pw) = non_empty_password {
        let params = new_kdf();
        let key = derive_key(pw, &params)?;
        let check = seal_value(&key, EXPORT_CHECK)?;
        (Some(LintasExportKdf { params, check }), Some(key))
    } else {
        (None, None)
    };

    let seal_opt = |secret: Option<Zeroizing<String>>| -> Result<Option<String>, GemaError> {
        match (&derived_key, secret) {
            (Some(key), Some(val)) => Ok(Some(seal_value(key, val.as_str())?)),
            _ => Ok(None),
        }
    };

    let groups = store.list_groups()?;
    let raw_hosts = store.list_hosts()?;
    let mut hosts = Vec::with_capacity(raw_hosts.len());
    for host in raw_hosts {
        let (password, telnet_password, proxy_password) = if derived_key.is_some() {
            let secrets = store.get_host_secrets(&host.id)?;
            (
                seal_opt(secrets.password)?,
                seal_opt(secrets.telnet_password)?,
                seal_opt(secrets.proxy_password)?,
            )
        } else {
            (None, None, None)
        };
        hosts.push(ExportHost {
            host,
            password,
            telnet_password,
            proxy_password,
        });
    }

    let raw_identities = store.list_identities()?;
    let mut identities = Vec::with_capacity(raw_identities.len());
    for identity in raw_identities {
        let password = if derived_key.is_some() {
            seal_opt(store.get_identity_password(&identity.id)?)?
        } else {
            None
        };
        identities.push(ExportIdentity { identity, password });
    }

    let raw_keys = store.list_keys()?;
    let mut keys = Vec::with_capacity(raw_keys.len());
    for key_meta in raw_keys {
        let (private_key, passphrase) = if derived_key.is_some() {
            let secrets = store.get_key_secrets(&key_meta.id)?;
            (
                seal_opt(Some(secrets.private_key))?,
                seal_opt(secrets.passphrase)?,
            )
        } else {
            (None, None)
        };
        keys.push(ExportKey {
            key: key_meta,
            private_key,
            passphrase,
        });
    }

    let mut remote_desktops = Vec::new();
    for desktop in store.list_remote_desktops()? {
        let password = if derived_key.is_some() {
            seal_opt(store.get_remote_desktop_password(&desktop.id)?)?
        } else {
            None
        };
        remote_desktops.push(ExportRemoteDesktop { desktop, password });
    }

    let doc = LintasExportDoc {
        format: "lintas",
        version: 1,
        exported_at: Utc::now().to_rfc3339(),
        kdf: kdf_doc,
        data: ExportData {
            groups,
            hosts,
            identities,
            keys,
            known_hosts: store.list_known_hosts()?,
            snippets: store.list_snippets()?,
            port_forwards: store.list_port_forwards()?,
            remote_desktops,
            notes: store.list_notes()?,
            settings: store.get_settings()?,
        },
    };

    serde_json::to_string_pretty(&doc)
        .map_err(|err| GemaError::Storage(format!("failed to serialize export JSON: {err}")))
}

/// Imports a `.lintas.json` document into [`VaultStore`].
///
/// A file without secrets leaves the saved ones alone, unless it changes where they
/// would be sent: whoever wrote the file could otherwise collect them.
pub fn import_lintas_json(
    store: &VaultStore,
    text: &str,
    password: Option<&str>,
) -> Result<ImportReport, GemaError> {
    import_document(store, text, password, false)
}

/// Like [`import_lintas_json`] for a backup that Gema wrote itself on this computer.
/// Saved secrets stay, also when an entry gets its old address back.
pub fn restore_own_backup(store: &VaultStore, text: &str) -> Result<ImportReport, GemaError> {
    import_document(store, text, None, true)
}

fn import_document(
    store: &VaultStore,
    text: &str,
    password: Option<&str>,
    is_own: bool,
) -> Result<ImportReport, GemaError> {
    let doc: LintasImportDoc = serde_json::from_str(text)
        .map_err(|_| GemaError::Validation(NOT_LINTAS_FILE_MSG.into()))?;
    if (doc.format != "lintas" && doc.format != "gema") || doc.version != 1 {
        return Err(GemaError::Validation(NOT_LINTAS_FILE_MSG.to_string()));
    }

    let decryption_key = if let Some(ref kdf) = doc.kdf {
        let pw = password
            .filter(|p| !p.is_empty())
            .ok_or_else(|| GemaError::AuthFailed(NEEDS_PASSWORD_MSG.to_string()))?;
        let key = derive_key(pw, &kdf.params)?;
        let check = open_value(&key, &kdf.check)?;
        if check.as_str() != EXPORT_CHECK {
            return Err(GemaError::AuthFailed(
                "The password is incorrect or the file is damaged".to_string(),
            ));
        }
        Some(key)
    } else {
        None
    };

    let open_opt = |sealed: Option<&str>| -> Result<Option<Zeroizing<String>>, GemaError> {
        match (&decryption_key, sealed) {
            (Some(key), Some(val)) => Ok(Some(open_value(key, val)?)),
            _ => Ok(None),
        }
    };

    // A file without secrets says nothing about the ones that are saved here.
    let secret_update = |secret: Option<Zeroizing<String>>, same_target: bool| match secret {
        Some(secret) => SecretUpdate::Set(secret),
        None if decryption_key.is_none() && (same_target || is_own) => SecretUpdate::Keep,
        None => SecretUpdate::Clear,
    };

    let mut report = ImportReport::default();
    let count_entry = |exists: bool, report: &mut ImportReport| {
        if exists {
            report.updated += 1;
        } else {
            report.imported += 1;
        }
    };

    // 1. Keys
    let mut key_ids: HashSet<Id> = store.list_keys()?.into_iter().map(|k| k.id).collect();
    for k in doc.data.keys {
        let Some(private_key) = open_opt(k.private_key.as_deref())? else {
            if key_ids.contains(&k.id) {
                continue; // It is still here, with its private key.
            }
            report.skipped.push(SkippedItem {
                item: format!("key {}", k.label),
                reason: "exported without secrets".to_string(),
            });
            continue;
        };
        let Some(key_type) = k.key_type else {
            report.skipped.push(SkippedItem {
                item: format!("key {}", k.label),
                reason: "unsupported or missing key type".to_string(),
            });
            continue;
        };
        let passphrase = match open_opt(k.passphrase.as_deref())? {
            Some(p) => SecretUpdate::Set(p),
            None => SecretUpdate::Clear,
        };
        let exists = key_ids.contains(&k.id);
        let input = SshKeyInput {
            id: non_empty_id(k.id.clone()),
            label: k.label.clone(),
            key_type,
            public_key: k.public_key,
            private_key,
            encrypted: k.encrypted,
            passphrase,
        };
        match store.save_key(input) {
            Ok(saved) => {
                // One that does not belong to the key would only be refused by servers.
                let certificate = k.certificate.as_deref().filter(|certificate| {
                    gema_crypto::check_certificate(certificate, &saved.public_key).is_ok()
                });
                store.set_key_certificate(&saved.id, certificate.unwrap_or_default())?;
                key_ids.insert(saved.id);
                count_entry(exists, &mut report);
            }
            Err(GemaError::SecretsUnavailable(_)) => {
                report.skipped.push(SkippedItem {
                    item: format!("key {}", k.label),
                    reason: "OS keychain unavailable".to_string(),
                });
            }
            Err(err) => return Err(err),
        }
    }

    let filter_key =
        |id: Option<String>, ids: &HashSet<Id>| -> Option<Id> { id.filter(|v| ids.contains(v)) };

    // 2. Identities
    let mut identity_ids: HashSet<Id> =
        store.list_identities()?.into_iter().map(|i| i.id).collect();
    for ident in doc.data.identities {
        let exists = identity_ids.contains(&ident.id);
        let password_update = secret_update(
            open_opt(ident.password.as_deref())?,
            // It names no server; the hosts that use it do.
            true,
        );
        let valid_key_id = filter_key(ident.key_id, &key_ids);
        let input = IdentityInput {
            id: non_empty_id(ident.id.clone()),
            label: ident.label.clone(),
            username: ident.username.clone(),
            password: password_update,
            key_id: valid_key_id.clone(),
        };
        match store.save_identity(input) {
            Ok(saved) => {
                identity_ids.insert(saved.id);
                count_entry(exists, &mut report);
            }
            Err(GemaError::SecretsUnavailable(_)) => {
                let fallback = IdentityInput {
                    id: non_empty_id(ident.id.clone()),
                    label: ident.label.clone(),
                    username: ident.username,
                    password: SecretUpdate::Clear,
                    key_id: valid_key_id,
                };
                let saved = store.save_identity(fallback)?;
                identity_ids.insert(saved.id);
                report.skipped.push(SkippedItem {
                    item: format!("identity {}", ident.label),
                    reason: "password not stored: OS keychain unavailable".to_string(),
                });
                count_entry(exists, &mut report);
            }
            Err(err) => return Err(err),
        }
    }

    let filter_ident =
        |id: Option<String>, ids: &HashSet<Id>| -> Option<Id> { id.filter(|v| ids.contains(v)) };

    // 3. Groups (two-pass so parent references resolve in arbitrary order)
    let mut group_ids: HashSet<Id> = store.list_groups()?.into_iter().map(|g| g.id).collect();
    let mut pending_group_parents: Vec<(Id, Id)> = Vec::new();
    for g in doc.data.groups {
        let exists = group_ids.contains(&g.id);
        let saved = store.save_group(GroupInput {
            id: non_empty_id(g.id.clone()),
            name: g.name,
            parent_id: None,
            default_username: g.default_username,
            default_port: g.default_port,
            default_identity_id: filter_ident(g.default_identity_id, &identity_ids),
            theme: g.theme,
            vault_id: g.vault_id,
        })?;
        if let Some(parent_id) = g.parent_id {
            pending_group_parents.push((saved.id.clone(), parent_id));
        }
        group_ids.insert(saved.id);
        count_entry(exists, &mut report);
    }

    for (group_id, parent_id) in pending_group_parents {
        if !group_ids.contains(&parent_id) {
            continue;
        }
        if let Some(current) = store.get_group(&group_id)? {
            if let Err(err) = store.save_group(GroupInput {
                id: Some(current.id),
                name: current.name,
                parent_id: Some(parent_id),
                default_username: current.default_username,
                default_port: current.default_port,
                default_identity_id: current.default_identity_id,
                theme: current.theme,
                vault_id: current.vault_id,
            }) {
                report.skipped.push(SkippedItem {
                    item: format!("group parent link {group_id}"),
                    reason: err.to_string(),
                });
            }
        }
    }

    // 4. Hosts (two-pass so jump_host_id references resolve in arbitrary order)
    let existing_hosts = store.list_hosts()?;
    let existing_targets: HashSet<(String, u16, Option<String>)> = existing_hosts
        .iter()
        .map(|h| (h.address.clone(), h.port.unwrap_or(22), h.username.clone()))
        .collect();
    let hosts_before: HashMap<Id, Host> = existing_hosts
        .into_iter()
        .map(|h| (h.id.clone(), h))
        .collect();
    let mut host_ids: HashSet<Id> = hosts_before.keys().cloned().collect();
    let mut pending_host_jumps: Vec<(Id, Id)> = Vec::new();

    for h in doc.data.hosts {
        let exists = host_ids.contains(&h.id);
        let normalized_addr =
            normalize_host_address(&h.address).unwrap_or_else(|| h.address.trim().to_string());
        if !exists
            && existing_targets.contains(&(
                normalized_addr.clone(),
                h.port.unwrap_or(22),
                h.username.clone(),
            ))
        {
            report.duplicates.push(h.label.clone());
        }

        let before = hosts_before.get(&h.id);
        let same_host =
            before.is_none_or(|b| b.address == normalized_addr && b.jump_host_id == h.jump_host_id);
        let same_ssh = same_host
            && before.is_none_or(|b| {
                b.port.unwrap_or(22) == h.port.unwrap_or(22) && b.username == h.username
            });
        let same_telnet = same_host
            && before.is_none_or(|b| {
                b.telnet_port.unwrap_or(23) == h.telnet_port.unwrap_or(23)
                    && b.telnet_username == h.telnet_username
            });
        let same_proxy = before.is_none_or(|b| {
            b.proxy_type == h.proxy_type
                && b.proxy_host == h.proxy_host
                && b.proxy_port == h.proxy_port
                && b.proxy_username == h.proxy_username
        });
        let pw_update = secret_update(open_opt(h.password.as_deref())?, same_ssh);
        let telnet_pw_update = secret_update(open_opt(h.telnet_password.as_deref())?, same_telnet);
        let proxy_pw_update = secret_update(open_opt(h.proxy_password.as_deref())?, same_proxy);
        let loses_secret = before.is_some_and(|b| {
            let clears = |has, update: &SecretUpdate| has && matches!(update, SecretUpdate::Clear);
            clears(b.has_password, &pw_update)
                || clears(b.has_telnet_password, &telnet_pw_update)
                || clears(b.has_proxy_password, &proxy_pw_update)
        });
        if loses_secret && decryption_key.is_none() {
            report.skipped.push(SkippedItem {
                item: format!("saved password of {}", h.label),
                reason: "the file changes where it would be sent".to_string(),
            });
        }

        let group_id = h.group_id.filter(|id| group_ids.contains(id));
        let identity_id = filter_ident(h.identity_id, &identity_ids);
        let key_id = filter_key(h.key_id, &key_ids);

        let build_input = |pw: SecretUpdate, tpw: SecretUpdate, ppw: SecretUpdate| HostInput {
            id: non_empty_id(h.id.clone()),
            label: h.label.clone(),
            address: h.address.clone(),
            port: h.port,
            group_id: group_id.clone(),
            tags: h.tags.clone(),
            os_hint: h.os_hint.clone(),
            username: h.username.clone(),
            password: pw,
            identity_id: identity_id.clone(),
            key_id: key_id.clone(),
            jump_host_id: None,
            theme: h.theme.clone(),
            agent_forwarding: h.agent_forwarding,
            startup_snippet_id: h.startup_snippet_id.clone(),
            backspace: h.backspace,
            mosh_enabled: h.mosh_enabled,
            telnet_enabled: h.telnet_enabled,
            telnet_port: h.telnet_port,
            telnet_username: h.telnet_username.clone(),
            telnet_password: tpw,
            proxy_type: h.proxy_type,
            proxy_host: h.proxy_host.clone(),
            proxy_port: h.proxy_port,
            proxy_username: h.proxy_username.clone(),
            proxy_password: ppw,
            favorite: h.favorite,
            vault_id: h.vault_id.clone(),
        };

        let saved = match store.save_host(build_input(pw_update, telnet_pw_update, proxy_pw_update))
        {
            Ok(saved) => saved,
            Err(GemaError::SecretsUnavailable(_)) => {
                report.skipped.push(SkippedItem {
                    item: format!("host {}", h.label),
                    reason: "password not stored: OS keychain unavailable".to_string(),
                });
                store.save_host(build_input(
                    SecretUpdate::Clear,
                    SecretUpdate::Clear,
                    SecretUpdate::Clear,
                ))?
            }
            Err(err) => return Err(err),
        };

        if let Some(jump_id) = h.jump_host_id {
            pending_host_jumps.push((saved.id.clone(), jump_id));
        }
        host_ids.insert(saved.id);
        count_entry(exists, &mut report);
    }

    for (host_id, jump_id) in pending_host_jumps {
        if !host_ids.contains(&jump_id) {
            continue;
        }
        if let Some(current) = store.get_host(&host_id)? {
            if current.jump_host_id.as_deref() != Some(jump_id.as_str()) {
                if let Err(err) = store.save_host(host_to_keep_input(current, Some(jump_id))) {
                    report.skipped.push(SkippedItem {
                        item: format!("host jump link {host_id}"),
                        reason: err.to_string(),
                    });
                }
            }
        }
    }

    // 5. Known Hosts (always recompute SHA-256 from public key, never overwrite trusted entries)
    for kh in doc.data.known_hosts {
        let Ok(fingerprint) = fingerprint_sha256_from_base64(&kh.public_key) else {
            report.skipped.push(SkippedItem {
                item: format!("{}:{} {}", kh.host, kh.port, kh.key_type),
                reason: "invalid public key".to_string(),
            });
            continue;
        };
        let entry = KnownHostEntry {
            host: kh.host,
            port: kh.port,
            key_type: kh.key_type,
            fingerprint,
            public_key: kh.public_key.trim().to_string(),
        };
        merge_known_host_entry(store, &entry, &mut report)?;
    }

    // 6. Snippets
    let mut snippet_ids: HashSet<Id> = store.list_snippets()?.into_iter().map(|s| s.id).collect();
    for s in doc.data.snippets {
        let exists = snippet_ids.contains(&s.id);
        match store.save_snippet(SnippetInput {
            id: non_empty_id(s.id.clone()),
            label: s.label.clone(),
            text: s.text,
            tags: s.tags,
            vault_id: s.vault_id,
        }) {
            Ok(saved) => {
                snippet_ids.insert(saved.id);
                count_entry(exists, &mut report);
            }
            Err(err) => report.skipped.push(SkippedItem {
                item: format!("snippet {}", s.label),
                reason: err.to_string(),
            }),
        }
    }

    // 7. Port Forwards
    let mut pf_ids: HashSet<Id> = store
        .list_port_forwards()?
        .into_iter()
        .map(|p| p.id)
        .collect();
    for pf in doc.data.port_forwards {
        if !host_ids.contains(&pf.host_id) {
            report.skipped.push(SkippedItem {
                item: format!("port forward {}", pf.label),
                reason: "target host not found".to_string(),
            });
            continue;
        }
        let exists = pf_ids.contains(&pf.id);
        match store.save_port_forward(PortForwardInput {
            id: non_empty_id(pf.id.clone()),
            label: pf.label.clone(),
            forward_type: pf.forward_type,
            host_id: pf.host_id,
            bind_address: pf.bind_address,
            bind_port: pf.bind_port,
            target_host: pf.target_host,
            target_port: pf.target_port,
            auto_start: pf.auto_start,
            vault_id: pf.vault_id,
        }) {
            Ok(saved) => {
                pf_ids.insert(saved.id);
                count_entry(exists, &mut report);
            }
            Err(err) => report.skipped.push(SkippedItem {
                item: format!("port forward {}", pf.label),
                reason: err.to_string(),
            }),
        }
    }

    // Remote desktops. A tunnel host missing from this vault is kept as is: the
    // connection then refuses to start instead of silently going direct.
    let desktops_before: HashMap<Id, RemoteDesktop> = store
        .list_remote_desktops()?
        .into_iter()
        .map(|d| (d.id.clone(), d))
        .collect();
    let mut remote_ids: HashSet<Id> = desktops_before.keys().cloned().collect();
    for d in doc.data.remote_desktops {
        let exists = remote_ids.contains(&d.id);
        let item = format!("remote desktop {}", d.label);
        let before = desktops_before.get(&d.id);
        let same_target = before.is_none_or(|b| {
            b.protocol == d.protocol
                && b.address == d.address.trim()
                && b.port == d.port
                && b.username == d.username
                && b.domain == d.domain
                && b.nla == d.nla
                && b.via_host_id == d.via_host_id
        });
        let password = secret_update(open_opt(d.password.as_deref())?, same_target);
        if before.is_some_and(|b| b.has_password)
            && decryption_key.is_none()
            && matches!(password, SecretUpdate::Clear)
        {
            report.skipped.push(SkippedItem {
                item: format!("saved password of {}", d.label),
                reason: "the file changes where it would be sent".to_string(),
            });
        }
        let input = |password| RemoteDesktopInput {
            id: non_empty_id(d.id.clone()),
            label: d.label.clone(),
            protocol: d.protocol,
            address: d.address.clone(),
            port: d.port,
            username: d.username.clone(),
            domain: d.domain.clone(),
            nla: d.nla,
            via_host_id: d.via_host_id.clone(),
            password,
        };
        let saved = match store.save_remote_desktop(input(password)) {
            Err(GemaError::SecretsUnavailable(_)) => {
                report.skipped.push(SkippedItem {
                    item: item.clone(),
                    reason: "password not stored: OS keychain unavailable".to_string(),
                });
                store.save_remote_desktop(input(SecretUpdate::Clear))
            }
            other => other,
        };
        match saved {
            Ok(saved) => {
                remote_ids.insert(saved.id);
                count_entry(exists, &mut report);
            }
            Err(err) => report.skipped.push(SkippedItem {
                item,
                reason: err.to_string(),
            }),
        }
    }

    // 8. Notes
    let mut note_ids: HashSet<Id> = store.list_notes()?.into_iter().map(|n| n.id).collect();
    for note in doc.data.notes {
        let exists = note_ids.contains(&note.id);
        let linked_host = note.host_id.filter(|id| host_ids.contains(id));
        match store.save_note(NoteInput {
            id: non_empty_id(note.id.clone()),
            title: note.title.clone(),
            content: note.content,
            tags: note.tags,
            vault_id: note.vault_id,
            host_id: linked_host,
        }) {
            Ok(saved) => {
                note_ids.insert(saved.id);
                count_entry(exists, &mut report);
            }
            Err(err) => report.skipped.push(SkippedItem {
                item: format!("note {}", note.title),
                reason: err.to_string(),
            }),
        }
    }

    // 9. Settings
    if let Some(mut settings) = doc.data.settings {
        // A file from elsewhere must not open the lock of this computer.
        let here = store.get_settings()?;
        settings.app_lock = here.app_lock;
        settings.lock_after_minutes = here.lock_after_minutes;
        settings.auto_backup = here.auto_backup;
        store.save_settings(&settings)?;
    }

    Ok(report)
}

/// Parses an OpenSSH `~/.ssh/config` file with `Include` support (up to depth 5).
pub fn parse_ssh_config<F>(text: &str, home_dir: &Path, read_file: F) -> SshConfigParseResult
where
    F: Fn(&Path) -> Option<String>,
{
    let mut skipped = Vec::new();
    let blocks = collect_ssh_blocks(text, home_dir, &read_file, 0, &mut skipped);

    let mut aliases = Vec::new();
    for block in blocks.iter().skip(1) {
        for pattern in &block.patterns {
            if pattern == "*" {
                continue;
            }
            if is_wildcard(pattern) {
                skipped.push(SkippedItem {
                    item: format!("Host {pattern}"),
                    reason: "wildcard pattern".to_string(),
                });
            } else if !aliases.contains(pattern) {
                aliases.push(pattern.clone());
            }
        }
    }

    let lookup_opt = |alias: &str, name: &str| -> Option<String> {
        for block in &blocks {
            if block_matches(block, alias) {
                if let Some(val) = block.options.get(name) {
                    return Some(val.clone());
                }
            }
        }
        None
    };

    let hosts = aliases
        .into_iter()
        .map(|alias| {
            let host_name = lookup_opt(&alias, "hostname")
                .unwrap_or_else(|| alias.clone())
                .replace("%h", &alias);
            let user = lookup_opt(&alias, "user");
            let port = lookup_opt(&alias, "port").and_then(|p| p.parse::<u16>().ok());
            let identity_file =
                lookup_opt(&alias, "identityfile").map(|p| expand_ssh_path(&p, home_dir));
            let proxy_jump = lookup_opt(&alias, "proxyjump").map(|v| v.trim().to_string());

            SshConfigHost {
                alias,
                host_name,
                user,
                port,
                identity_file,
                proxy_jump,
            }
        })
        .collect();

    SshConfigParseResult { hosts, skipped }
}

/// Imports concrete hosts, readable plaintext identity files, and `ProxyJump` links
/// from an OpenSSH config document into [`VaultStore`].
pub fn import_ssh_config_text<F>(
    store: &VaultStore,
    text: &str,
    home_dir: &Path,
    read_file: F,
) -> Result<ImportReport, GemaError>
where
    F: Fn(&Path) -> Option<String>,
{
    let parsed = parse_ssh_config(text, home_dir, &read_file);
    let mut report = ImportReport {
        skipped: parsed.skipped,
        ..ImportReport::default()
    };

    let existing_targets: HashSet<(String, u16, Option<String>)> = store
        .list_hosts()?
        .into_iter()
        .map(|h| (h.address, h.port.unwrap_or(22), h.username))
        .collect();

    let mut cached_keys: HashMap<PathBuf, Id> = HashMap::new();
    let mut alias_to_id: HashMap<String, Id> = HashMap::new();
    let mut pending_jumps: Vec<(Id, String)> = Vec::new();

    for host in parsed.hosts {
        let key_id = if let Some(ref key_path) = host.identity_file {
            if let Some(cached) = cached_keys.get(key_path) {
                Some(cached.clone())
            } else if let Some(pem) = read_file(key_path) {
                match inspect_private_key(&pem, None) {
                    InspectOutcome::Ready(info) => {
                        let label = key_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| host.alias.clone());
                        let input = SshKeyInput {
                            id: None,
                            label,
                            key_type: info.key_type,
                            public_key: info.public_key_openssh,
                            private_key: Zeroizing::new(pem),
                            encrypted: false,
                            passphrase: SecretUpdate::Clear,
                        };
                        match store.save_key(input) {
                            Ok(saved_key) => {
                                cached_keys.insert(key_path.clone(), saved_key.id.clone());
                                report.imported += 1;
                                Some(saved_key.id)
                            }
                            Err(GemaError::SecretsUnavailable(_)) => {
                                report.skipped.push(SkippedItem {
                                    item: format!("key {}", key_path.display()),
                                    reason: "OS keychain unavailable".to_string(),
                                });
                                None
                            }
                            Err(err) => return Err(err),
                        }
                    }
                    InspectOutcome::NeedsPassphrase => {
                        report.skipped.push(SkippedItem {
                            item: format!("key {}", key_path.display()),
                            reason: "encrypted private key requires passphrase".to_string(),
                        });
                        None
                    }
                    InspectOutcome::Invalid(reason) => {
                        report.skipped.push(SkippedItem {
                            item: format!("key {}", key_path.display()),
                            reason,
                        });
                        None
                    }
                }
            } else {
                report.skipped.push(SkippedItem {
                    item: format!("key {}", key_path.display()),
                    reason: "file not found".to_string(),
                });
                None
            }
        } else {
            None
        };

        let normalized_addr = normalize_host_address(&host.host_name)
            .unwrap_or_else(|| host.host_name.trim().to_string());
        if existing_targets.contains(&(normalized_addr, host.port.unwrap_or(22), host.user.clone()))
        {
            report.duplicates.push(host.alias.clone());
        }

        let saved = store.save_host(HostInput {
            id: None,
            label: host.alias.clone(),
            address: host.host_name,
            port: host.port,
            username: host.user,
            key_id,
            ..HostInput::default()
        })?;

        report.imported += 1;
        alias_to_id.insert(host.alias, saved.id.clone());
        if let Some(jump_alias) = host.proxy_jump {
            if !jump_alias.is_empty() && !jump_alias.eq_ignore_ascii_case("none") {
                pending_jumps.push((saved.id, jump_alias));
            }
        }
    }

    for (host_id, jump_alias) in pending_jumps {
        let first_hop = jump_alias
            .split(',')
            .next()
            .map(str::trim)
            .unwrap_or_default();
        if let Some(jump_id) = alias_to_id.get(first_hop) {
            if jump_id != &host_id {
                if let Some(current) = store.get_host(&host_id)? {
                    if let Err(err) =
                        store.save_host(host_to_keep_input(current, Some(jump_id.clone())))
                    {
                        report.skipped.push(SkippedItem {
                            item: format!("ProxyJump {first_hop}"),
                            reason: err.to_string(),
                        });
                    }
                }
            }
        }
    }

    Ok(report)
}

/// Parses an OpenSSH `known_hosts` file into validated entries + skipped diagnostics.
pub fn parse_known_hosts_file(text: &str) -> KnownHostsParseResult {
    let mut entries = Vec::new();
    let mut skipped = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let short: String = line.chars().take(40).collect();
        if line.starts_with('@') {
            skipped.push(SkippedItem {
                item: short,
                reason: "marker line".to_string(),
            });
            continue;
        }

        let mut parts = line.split_whitespace();
        let (Some(hosts), Some(key_type), Some(b64)) = (parts.next(), parts.next(), parts.next())
        else {
            skipped.push(SkippedItem {
                item: short,
                reason: "malformed line".to_string(),
            });
            continue;
        };

        if hosts.starts_with("|1|") {
            skipped.push(SkippedItem {
                item: short,
                reason: "hashed hostname".to_string(),
            });
            continue;
        }

        let Ok(fingerprint) = fingerprint_sha256_from_base64(b64) else {
            skipped.push(SkippedItem {
                item: short,
                reason: "malformed line".to_string(),
            });
            continue;
        };

        for token in hosts.split(',') {
            if token.starts_with('!') || token.contains('*') || token.contains('?') {
                skipped.push(SkippedItem {
                    item: token.to_string(),
                    reason: "wildcard pattern".to_string(),
                });
                continue;
            }
            let (host, port) = parse_known_host_token(token);
            if host.is_empty() {
                continue;
            }
            entries.push(KnownHostEntry {
                host,
                port,
                key_type: key_type.to_string(),
                fingerprint: fingerprint.clone(),
                public_key: b64.to_string(),
            });
        }
    }

    KnownHostsParseResult { entries, skipped }
}

/// Imports OpenSSH `known_hosts` text into [`VaultStore`] without ever overwriting trusted entries.
pub fn import_known_hosts_text(store: &VaultStore, text: &str) -> Result<ImportReport, GemaError> {
    let parsed = parse_known_hosts_file(text);
    let mut report = ImportReport {
        skipped: parsed.skipped,
        ..ImportReport::default()
    };

    for entry in &parsed.entries {
        merge_known_host_entry(store, entry, &mut report)?;
    }

    Ok(report)
}

fn merge_known_host_entry(
    store: &VaultStore,
    entry: &KnownHostEntry,
    report: &mut ImportReport,
) -> Result<(), GemaError> {
    if store.merge_known_host_if_absent(entry)? {
        report.imported += 1;
        return Ok(());
    }

    let existing = store.find_known_hosts(&entry.host, entry.port)?;
    let differs = existing
        .iter()
        .find(|kh| kh.key_type == entry.key_type)
        .is_some_and(|kh| kh.fingerprint != entry.fingerprint);

    if differs {
        report.skipped.push(SkippedItem {
            item: format!("{}:{} {}", entry.host, entry.port, entry.key_type),
            reason: "existing trusted host key preserved".to_string(),
        });
    }
    Ok(())
}

fn non_empty_id(id: String) -> Option<Id> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn host_to_keep_input(host: Host, jump_host_id: Option<Id>) -> HostInput {
    HostInput {
        id: Some(host.id),
        label: host.label,
        address: host.address,
        port: host.port,
        group_id: host.group_id,
        tags: host.tags,
        os_hint: host.os_hint,
        username: host.username,
        password: SecretUpdate::Keep,
        identity_id: host.identity_id,
        key_id: host.key_id,
        jump_host_id,
        theme: host.theme,
        agent_forwarding: host.agent_forwarding,
        startup_snippet_id: host.startup_snippet_id,
        backspace: host.backspace,
        mosh_enabled: host.mosh_enabled,
        telnet_enabled: host.telnet_enabled,
        telnet_port: host.telnet_port,
        telnet_username: host.telnet_username,
        telnet_password: SecretUpdate::Keep,
        proxy_type: host.proxy_type,
        proxy_host: host.proxy_host,
        proxy_port: host.proxy_port,
        proxy_username: host.proxy_username,
        proxy_password: SecretUpdate::Keep,
        favorite: host.favorite,
        vault_id: host.vault_id,
    }
}

struct SshConfigBlock {
    patterns: Vec<String>,
    options: HashMap<String, String>,
}

fn is_wildcard(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?') || pattern.contains('!')
}

fn expand_ssh_path(raw: &str, home_dir: &Path) -> PathBuf {
    let home_str = home_dir.to_string_lossy();
    let mut expanded = raw.replace("%d", home_str.as_ref());
    if expanded == "~" {
        expanded = home_str.to_string();
    } else if let Some(rest) = expanded
        .strip_prefix("~/")
        .or_else(|| expanded.strip_prefix("~\\"))
    {
        return home_dir.join(rest);
    }

    let path = PathBuf::from(&expanded);
    if path.is_absolute() {
        path
    } else {
        home_dir.join(".ssh").join(path)
    }
}

fn collect_ssh_blocks<F>(
    text: &str,
    home_dir: &Path,
    read_file: &F,
    depth: usize,
    skipped: &mut Vec<SkippedItem>,
) -> Vec<SshConfigBlock>
where
    F: Fn(&Path) -> Option<String>,
{
    let mut blocks = vec![SshConfigBlock {
        patterns: vec!["*".to_string()],
        options: HashMap::new(),
    }];
    let mut active_idx: Option<usize> = Some(0);

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some((raw_key, raw_val)) = split_ssh_config_directive(line) else {
            continue;
        };
        let key = raw_key.to_ascii_lowercase();
        let value = strip_quotes(raw_val.trim());

        match key.as_str() {
            "host" => {
                let patterns = value.split_whitespace().map(str::to_owned).collect();
                blocks.push(SshConfigBlock {
                    patterns,
                    options: HashMap::new(),
                });
                active_idx = Some(blocks.len() - 1);
            }
            "match" => {
                skipped.push(SkippedItem {
                    item: format!("Match {value}"),
                    reason: "Match blocks are not supported".to_string(),
                });
                active_idx = None;
            }
            "include" => {
                for pattern in value.split_whitespace() {
                    if pattern.contains('*') || pattern.contains('?') {
                        skipped.push(SkippedItem {
                            item: format!("Include {pattern}"),
                            reason: "wildcard include not supported".to_string(),
                        });
                        continue;
                    }
                    let include_path = expand_ssh_path(pattern, home_dir);
                    let included = if depth < MAX_SSH_INCLUDE_DEPTH {
                        read_file(&include_path)
                    } else {
                        None
                    };
                    let Some(content) = included else {
                        skipped.push(SkippedItem {
                            item: format!("Include {pattern}"),
                            reason: "file not found".to_string(),
                        });
                        continue;
                    };
                    let nested =
                        collect_ssh_blocks(&content, home_dir, read_file, depth + 1, skipped);
                    blocks.extend(nested.into_iter().skip(1));
                }
            }
            _ => {
                if let Some(idx) = active_idx {
                    blocks[idx].options.entry(key).or_insert(value);
                }
            }
        }
    }

    blocks
}

fn split_ssh_config_directive(line: &str) -> Option<(&str, &str)> {
    let split_pos = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let (key, rest) = line.split_at(split_pos);
    let value = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    if key.is_empty() {
        None
    } else {
        Some((key, value))
    }
}

fn strip_quotes(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn block_matches(block: &SshConfigBlock, alias: &str) -> bool {
    let mut matched = false;
    for pattern in &block.patterns {
        if let Some(neg) = pattern.strip_prefix('!') {
            if wildcard_match_ci(neg, alias) {
                return false;
            }
        } else if wildcard_match_ci(pattern, alias) {
            matched = true;
        }
    }
    matched
}

fn wildcard_match_ci(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let txt: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut p_idx, mut t_idx) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t_idx < txt.len() {
        if p_idx < pat.len() && (pat[p_idx] == '?' || pat[p_idx] == txt[t_idx]) {
            p_idx += 1;
            t_idx += 1;
        } else if p_idx < pat.len() && pat[p_idx] == '*' {
            star_idx = Some(p_idx);
            match_idx = t_idx;
            p_idx += 1;
        } else if let Some(star) = star_idx {
            p_idx = star + 1;
            match_idx += 1;
            t_idx = match_idx;
        } else {
            return false;
        }
    }

    while p_idx < pat.len() && pat[p_idx] == '*' {
        p_idx += 1;
    }
    p_idx == pat.len()
}

fn parse_known_host_token(token: &str) -> (String, u16) {
    if let Some(rest) = token.strip_prefix('[') {
        if let Some((host, port_str)) = rest.split_once("]:") {
            if let Ok(port) = port_str.parse::<u16>() {
                return (host.to_ascii_lowercase(), port);
            }
        }
    }
    (token.to_ascii_lowercase(), 22)
}
