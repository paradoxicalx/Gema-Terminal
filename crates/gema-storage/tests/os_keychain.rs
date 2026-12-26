//! Uses the real keychain of this computer, so it only runs when asked to:
//! `cargo test -p gema-storage --test os_keychain -- --ignored`

use gema_storage::{OsKeyringStore, SecretStore};

struct Cleanup(String);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = OsKeyringStore::new().delete_secret(&self.0);
    }
}

/// A domain account must not carry the entry to other computers.
#[cfg(windows)]
fn assert_stays_on_this_computer(key: &str) {
    let store: std::sync::Arc<keyring_core::CredentialStore> =
        windows_native_keyring_store::Store::new().expect("store");
    let entry = keyring_core::Entry::new_in_store(&store, "gema-terminal", key).expect("entry");
    let attributes = entry.get_attributes().expect("attributes");
    assert_eq!(attributes["persistence"], "Local");
}

#[test]
#[ignore = "touches the real OS keychain; run in CI"]
fn saves_reads_replaces_and_deletes_real_secrets() {
    let store = OsKeyringStore::new();
    let key = Cleanup(format!("gema-ci-test:{}", uuid::Uuid::new_v4()));
    let read = || {
        let secret = store.get_secret(&key.0).expect("read");
        secret.map(|s| s.to_string())
    };
    // As long as an OpenSSH RSA-4096 key.
    let long = "0123456789".repeat(337)[..3369].to_string();

    assert_eq!(read(), None);
    for value in ["pässword 🔑", &long, "short again"] {
        store.set_secret(&key.0, value).expect("save");
        assert_eq!(read().as_deref(), Some(value));
        #[cfg(windows)]
        assert_stays_on_this_computer(&key.0);
    }
    store.set_secret(&key.0, &long).expect("save");
    store.delete_secret(&key.0).expect("delete");
    assert_eq!(read(), None);
    store.delete_secret(&key.0).expect("deleting twice is fine");
}
