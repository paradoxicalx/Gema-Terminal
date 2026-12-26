//! Saved VNC/RDP connections, which stand apart from SSH hosts.

use std::sync::Arc;

use gema_core::domain::{RemoteDesktopInput, RemoteProtocol, SecretUpdate};
use gema_core::GemaError;
use gema_storage::{
    export_lintas_json, import_lintas_json, InMemorySecretStore, SecretStore,
    UnavailableSecretStore, VaultStore,
};
use zeroize::Zeroizing;

fn vault() -> VaultStore {
    VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).unwrap()
}

fn rdp(password: SecretUpdate) -> RemoteDesktopInput {
    RemoteDesktopInput {
        id: None,
        label: "Office PC".into(),
        protocol: RemoteProtocol::Rdp,
        address: " 10.0.0.8 ".into(),
        port: Some(3390),
        username: Some("admin".into()),
        domain: Some("CORP".into()),
        nla: false,
        via_host_id: Some("ssh-host".into()),
        password,
    }
}

fn secret(value: &str) -> SecretUpdate {
    SecretUpdate::Set(Zeroizing::new(value.to_string()))
}

#[test]
fn connections_are_saved_apart_from_hosts_with_the_password_in_the_keychain() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault.db");
    let store = VaultStore::open(&path, Arc::new(InMemorySecretStore::new())).unwrap();
    let saved = store
        .save_remote_desktop(rdp(secret("hunter2-rdp")))
        .unwrap();
    assert_eq!(saved.address, "10.0.0.8");
    assert_eq!(saved.effective_port(), 3390);
    assert!(saved.has_password && !saved.nla);
    assert!(store.list_hosts().unwrap().is_empty());
    assert_eq!(
        store.list_remote_desktops().unwrap(),
        std::slice::from_ref(&saved)
    );

    // An edit keeps the password; clearing removes it.
    let mut edit = RemoteDesktopInput::keep_from(saved.clone());
    edit.label = String::new();
    let edited = store.save_remote_desktop(edit.clone()).unwrap();
    assert_eq!(
        edited.label, "10.0.0.8",
        "an empty name falls back to the address"
    );
    assert_eq!(
        store
            .get_remote_desktop_password(&saved.id)
            .unwrap()
            .unwrap()
            .as_str(),
        "hunter2-rdp"
    );
    edit.password = SecretUpdate::Clear;
    assert!(!store.save_remote_desktop(edit).unwrap().has_password);
    assert!(store
        .get_remote_desktop_password(&saved.id)
        .unwrap()
        .is_none());

    drop(store);
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(11).any(|w| w == b"hunter2-rdp"));
    }
}

#[test]
fn incomplete_connections_are_refused() {
    let store = vault();
    let refused = |change: fn(&mut RemoteDesktopInput)| {
        let mut input = rdp(SecretUpdate::Keep);
        change(&mut input);
        matches!(
            store.save_remote_desktop(input),
            Err(GemaError::Validation(_))
        )
    };
    assert!(refused(|i| i.address = "  ".into()));
    assert!(refused(|i| i.port = Some(0)));
    assert!(refused(|i| i.username = None));

    // VNC has no user names: none is required and none is stored.
    let mut vnc = rdp(SecretUpdate::Keep);
    vnc.protocol = RemoteProtocol::Vnc;
    vnc.port = None;
    let saved = store.save_remote_desktop(vnc).unwrap();
    assert_eq!(
        (saved.username.as_deref(), saved.domain.as_deref()),
        (None, None)
    );
    assert_eq!(saved.effective_port(), 5900);
}

#[test]
fn a_password_is_never_saved_without_a_keychain() {
    let store = VaultStore::open_in_memory(Arc::new(UnavailableSecretStore)).unwrap();
    assert!(matches!(
        store.save_remote_desktop(rdp(secret("pw"))),
        Err(GemaError::SecretsUnavailable(_))
    ));
    assert!(store.list_remote_desktops().unwrap().is_empty());
}

#[test]
fn deleting_removes_the_password_and_the_pinned_certificate() {
    let secrets = Arc::new(InMemorySecretStore::new());
    let store = VaultStore::open_in_memory(secrets.clone()).unwrap();
    let id = store.save_remote_desktop(rdp(secret("pw"))).unwrap().id;
    assert_eq!(store.rdp_certificate(&id).unwrap(), None);
    store.pin_rdp_certificate(&id, "aa").unwrap();
    store.pin_rdp_certificate(&id, "bb").unwrap();
    assert_eq!(store.rdp_certificate(&id).unwrap().as_deref(), Some("bb"));

    store.delete_remote_desktop(&id).unwrap();
    assert!(store.get_remote_desktop(&id).unwrap().is_none());
    assert_eq!(store.rdp_certificate(&id).unwrap(), None);
    assert!(secrets
        .get_secret(&format!("remote:{id}:password"))
        .unwrap()
        .is_none());
}

/// The migration names moved connections after their host and leaves the
/// password where it was; it must still be found, replaced and cleaned up.
#[test]
fn a_password_saved_by_the_host_drawer_still_works() {
    let secrets = Arc::new(InMemorySecretStore::new());
    let store = VaultStore::open_in_memory(secrets.clone()).unwrap();
    let mut input = rdp(secret("placeholder"));
    input.id = Some("rdp-h-1".into());
    store.save_remote_desktop(input).unwrap();
    secrets.delete_secret("remote:rdp-h-1:password").unwrap();
    secrets.set_secret("host:h-1:rdp_password", "old").unwrap();

    let password = store
        .get_remote_desktop_password("rdp-h-1")
        .unwrap()
        .unwrap();
    assert_eq!(password.as_str(), "old");

    let current = store.get_remote_desktop("rdp-h-1").unwrap().unwrap();
    let mut edit = RemoteDesktopInput::keep_from(current);
    edit.password = secret("new");
    store.save_remote_desktop(edit).unwrap();
    let password = store
        .get_remote_desktop_password("rdp-h-1")
        .unwrap()
        .unwrap();
    assert_eq!(password.as_str(), "new");
    assert!(secrets
        .get_secret("host:h-1:rdp_password")
        .unwrap()
        .is_none());
}

#[test]
fn export_round_trips_connections_and_keeps_passwords_encrypted() {
    let source = vault();
    let saved = source
        .save_remote_desktop(rdp(secret("pw-export")))
        .unwrap();

    let plain = export_lintas_json(&source, None).unwrap();
    assert!(plain.contains("remoteDesktops") && !plain.contains("pw-export"));
    let target = vault();
    import_lintas_json(&target, &plain, None).unwrap();
    let copy = target.get_remote_desktop(&saved.id).unwrap().unwrap();
    assert!(!copy.has_password);
    assert_eq!(
        copy.via_host_id, saved.via_host_id,
        "never turned into a direct connection"
    );

    let sealed = export_lintas_json(&source, Some("export-pass")).unwrap();
    assert!(!sealed.contains("pw-export"));
    let target = vault();
    import_lintas_json(&target, &sealed, Some("export-pass")).unwrap();
    assert_eq!(
        target
            .get_remote_desktop_password(&saved.id)
            .unwrap()
            .unwrap()
            .as_str(),
        "pw-export"
    );
}
