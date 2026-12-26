//! Fail-closed OS keychain abstraction and test doubles.

use std::collections::HashMap;
use std::sync::Mutex;

use gema_core::GemaError;
use zeroize::Zeroizing;

#[cfg(windows)]
use crate::split_secret;

const KEYRING_SERVICE: &str = "gema-terminal";

/// Abstraction over OS-provided secure secret storage.
pub trait SecretStore: Send + Sync {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), GemaError>;
    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, GemaError>;
    fn delete_secret(&self, key: &str) -> Result<(), GemaError>;
}

/// OS keychain store backed by `keyring` (Secret Service on Linux, Keychain on macOS,
/// Credential Manager on Windows). Fails closed with [`GemaError::SecretsUnavailable`].
#[derive(Debug, Default)]
pub struct OsKeyringStore;

impl OsKeyringStore {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(not(windows))]
impl SecretStore for OsKeyringStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), GemaError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key).map_err(map_keyring_error)?;
        entry.set_password(value).map_err(map_keyring_error)
    }

    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key).map_err(map_keyring_error)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(map_keyring_error(err)),
        }
    }

    fn delete_secret(&self, key: &str) -> Result<(), GemaError> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, key).map_err(map_keyring_error)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(map_keyring_error(err)),
        }
    }
}

#[cfg(windows)]
impl SecretStore for OsKeyringStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), GemaError> {
        split_secret::set_split(&CredentialManager::open()?, key, value)
    }

    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
        split_secret::get_split(&CredentialManager::open()?, key)
    }

    fn delete_secret(&self, key: &str) -> Result<(), GemaError> {
        split_secret::delete_split(&CredentialManager::open()?, key)
    }
}

/// Windows Credential Manager. Entries stay on this computer: by default they
/// would follow a domain account to other computers.
#[cfg(windows)]
struct CredentialManager(std::sync::Arc<keyring_core::CredentialStore>);

#[cfg(windows)]
impl CredentialManager {
    fn open() -> Result<Self, GemaError> {
        let store = windows_native_keyring_store::Store::new().map_err(map_keyring_error)?;
        Ok(Self(store))
    }

    fn entry(&self, name: &str) -> Result<keyring_core::Entry, GemaError> {
        let local = HashMap::from([("persistence", "Local")]);
        keyring_core::Entry::new_in_store_with_modifiers(&self.0, KEYRING_SERVICE, name, &local)
            .map_err(map_keyring_error)
    }
}

#[cfg(windows)]
impl split_secret::RawEntries for CredentialManager {
    fn set(&self, name: &str, value: &str) -> Result<(), GemaError> {
        self.entry(name)?
            .set_password(value)
            .map_err(map_keyring_error)
    }

    fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
        match self.entry(name)?.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(map_keyring_error(err)),
        }
    }

    fn delete(&self, name: &str) -> Result<(), GemaError> {
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(map_keyring_error(err)),
        }
    }
}

fn map_keyring_error(err: keyring::Error) -> GemaError {
    GemaError::SecretsUnavailable(err.to_string())
}

/// In-memory [`SecretStore`] for deterministic automated tests.
#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    entries: Mutex<HashMap<String, Zeroizing<String>>>,
}

impl InMemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for InMemorySecretStore {
    fn set_secret(&self, key: &str, value: &str) -> Result<(), GemaError> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| GemaError::Storage("in-memory secret store lock poisoned".to_string()))?;
        guard.insert(key.to_string(), Zeroizing::new(value.to_string()));
        Ok(())
    }

    fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
        let guard = self
            .entries
            .lock()
            .map_err(|_| GemaError::Storage("in-memory secret store lock poisoned".to_string()))?;
        Ok(guard.get(key).cloned())
    }

    fn delete_secret(&self, key: &str) -> Result<(), GemaError> {
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| GemaError::Storage("in-memory secret store lock poisoned".to_string()))?;
        guard.remove(key);
        Ok(())
    }
}

/// Fail-closed stub [`SecretStore`] simulating an unavailable OS keychain.
#[derive(Debug, Default)]
pub struct UnavailableSecretStore;

impl SecretStore for UnavailableSecretStore {
    fn set_secret(&self, _key: &str, _value: &str) -> Result<(), GemaError> {
        Err(GemaError::SecretsUnavailable(
            "OS keychain service is locked or unavailable".to_string(),
        ))
    }

    fn get_secret(&self, _key: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
        Err(GemaError::SecretsUnavailable(
            "OS keychain service is locked or unavailable".to_string(),
        ))
    }

    fn delete_secret(&self, _key: &str) -> Result<(), GemaError> {
        Err(GemaError::SecretsUnavailable(
            "OS keychain service is locked or unavailable".to_string(),
        ))
    }
}

pub(crate) fn host_password_key(host_id: &str) -> String {
    format!("host:{host_id}:password")
}

pub(crate) fn host_telnet_password_key(host_id: &str) -> String {
    format!("host:{host_id}:telnet_password")
}

pub(crate) fn remote_desktop_password_key(id: &str) -> String {
    format!("remote:{id}:password")
}

/// Where the password was stored while VNC/RDP was still a setting of a host.
/// Connections moved out by the migration are named `vnc-<host>`/`rdp-<host>`.
pub(crate) fn legacy_remote_desktop_password_key(id: &str) -> Option<String> {
    let (protocol, host_id) = id.split_once('-')?;
    matches!(protocol, "vnc" | "rdp").then(|| format!("host:{host_id}:{protocol}_password"))
}

pub(crate) fn host_proxy_password_key(host_id: &str) -> String {
    format!("host:{host_id}:proxy_password")
}

pub(crate) fn identity_password_key(identity_id: &str) -> String {
    format!("identity:{identity_id}:password")
}

pub(crate) fn key_private_key(key_id: &str) -> String {
    format!("ssh_key:{key_id}:private")
}

pub(crate) fn key_passphrase_key(key_id: &str) -> String {
    format!("ssh_key:{key_id}:passphrase")
}
