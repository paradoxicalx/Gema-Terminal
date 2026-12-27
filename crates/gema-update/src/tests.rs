use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use tokio::io::AsyncReadExt;

const SYSTEM: &str = "linux-x86_64";

fn signer() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
}

fn public(pair: &Ed25519KeyPair) -> [u8; 32] {
    pair.public_key().as_ref().try_into().unwrap()
}

fn sign(pair: &Ed25519KeyPair, data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(pair.sign(data)) + "\n"
}

fn manifest(version: &str, name: &str, content: &[u8]) -> String {
    let sha = hex::encode(Sha256::digest(content));
    let size = content.len();
    format!(
        r#"{{"version":"{version}","notes":"New things","files":{{"{SYSTEM}":{{"name":"{name}","size":{size},"sha256":"{sha}"}}}}}}"#
    )
}

/// Serves fixed files the way GitHub lays out a release.
async fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = vec![0; 4096];
            let n = stream.read(&mut request).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&request[..n]).into_owned();
            let path = head.split(' ').nth(1).unwrap_or("").to_string();
            let (status, body) = match files.iter().find(|(p, _)| *p == path) {
                Some((_, body)) => ("200 OK", body.clone()),
                None => ("404 Not Found", Vec::new()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        }
    });
    base
}

async fn updater(manifest: &str, signature: String, package: &[u8]) -> Updater {
    let base = serve(vec![
        ("/latest/download/update.json", manifest.as_bytes().to_vec()),
        ("/latest/download/update.json.sig", signature.into_bytes()),
        ("/download/v1.2.0/gema.deb", package.to_vec()),
    ])
    .await;
    Updater::new(&base, public(&signer()), false).unwrap()
}

#[tokio::test]
async fn a_newer_signed_release_is_found_and_downloaded() {
    let text = manifest("1.2.0", "gema.deb", b"package");
    let updater = updater(&text, sign(&signer(), text.as_bytes()), b"package").await;
    let release = updater.check_for("1.1.9", SYSTEM).await.unwrap().unwrap();
    assert_eq!(release.version, "1.2.0");
    assert_eq!(release.notes, "New things");

    let dir = tempfile::tempdir().unwrap();
    let progress = AtomicU64::new(0);
    let path = updater
        .download(&release, dir.path(), &progress)
        .await
        .unwrap();
    gema_fs::assert_private(&path);
    assert_eq!(std::fs::read(path).unwrap(), b"package");
    assert_eq!(progress.load(Ordering::Relaxed), 7);

    // Never the same version again, and never an older one.
    for current in ["1.2.0", "1.10.0", "2.0.0"] {
        assert_eq!(updater.check_for(current, SYSTEM).await, Ok(None));
    }
}

#[tokio::test]
async fn a_replaced_download_is_refused_and_deleted() {
    let text = manifest("1.2.0", "gema.deb", b"package");
    for fake in [&b"pakcage"[..], b"pack", b"package and more"] {
        let updater = updater(&text, sign(&signer(), text.as_bytes()), fake).await;
        let release = updater.check_for("1.0.0", SYSTEM).await.unwrap().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let result = updater
            .download(&release, dir.path(), &AtomicU64::new(0))
            .await;
        assert_eq!(result, Err(UpdateError::BadFile));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn unsigned_or_foreign_releases_are_refused() {
    let text = manifest("1.2.0", "gema.deb", b"package");
    let stranger = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
    let edited = sign(&signer(), text.replace("1.2.0", "1.1.0").as_bytes());
    for signature in [
        sign(&stranger, text.as_bytes()),
        edited,
        "not base64!".to_string(),
        String::new(),
    ] {
        let updater = updater(&text, signature, b"package").await;
        let result = updater.check_for("1.0.0", SYSTEM).await;
        assert_eq!(result, Err(UpdateError::BadSignature));
    }
}

#[tokio::test]
async fn a_missing_release_or_installer_is_explained() {
    let empty = serve(Vec::new()).await;
    let nothing = Updater::new(&empty, [0; 32], false).unwrap();
    let result = nothing.check_for("1.0.0", SYSTEM).await;
    assert_eq!(result, Err(UpdateError::NotPublished));

    let text = manifest("1.2.0", "gema.deb", b"package");
    let updater = updater(&text, sign(&signer(), text.as_bytes()), b"package").await;
    let release = updater.check_for("1.0.0", "macos-aarch64").await;
    let release = release.unwrap().unwrap();
    assert_eq!(release.installer, None);
    let dir = tempfile::tempdir().unwrap();
    let result = updater
        .download(&release, dir.path(), &AtomicU64::new(0))
        .await;
    assert_eq!(result, Err(UpdateError::NoInstaller("1.2.0".to_string())));
}

#[tokio::test]
async fn one_release_serves_each_system_its_own_installer() {
    let file = |name: &str, digit: &str| {
        let sha = digit.repeat(64);
        format!(r#"{{"name":"{name}","size":7,"sha256":"{sha}"}}"#)
    };
    let text = format!(
        r#"{{"version":"1.2.0","files":{{"{SYSTEM}":{},"windows-x86_64":{}}}}}"#,
        file("gema.deb", "a"),
        file("gema-terminal_1.2.0_x64-setup.exe", "b"),
    );
    let updater = updater(&text, sign(&signer(), text.as_bytes()), b"").await;
    for (system, name) in [
        (SYSTEM, "gema.deb"),
        ("windows-x86_64", "gema-terminal_1.2.0_x64-setup.exe"),
    ] {
        let release = updater.check_for("1.1.0", system).await.unwrap().unwrap();
        assert_eq!(release.installer.unwrap().name, name);
    }
}

#[test]
fn signed_but_malformed_manifests_are_refused() {
    let pair = signer();
    let check = |text: &str| {
        verify_manifest(
            text.as_bytes(),
            sign(&pair, text.as_bytes()).as_bytes(),
            &public(&pair),
            SYSTEM,
        )
    };
    assert!(check(&manifest("1.2.0", "gema_1.2.0_amd64.deb", b"x")).is_ok());
    for bad in [
        manifest("1.2", "gema.deb", b"x"),
        manifest("1.2.0-rc1", "gema.deb", b"x"),
        manifest("1.2.+3", "gema.deb", b"x"),
        manifest("1.2.0", "../gema.deb", b"x"),
        manifest("1.2.0", "-gema.deb", b"x"),
        manifest("1.2.0", "", b"x"),
        manifest("1.2.0", "gema.deb", b""),
        manifest("1.2.0", "gema.deb", b"x").replace("sha256\":\"", "sha256\":\"Z"),
        "{}".to_string(),
    ] {
        assert!(
            matches!(check(&bad), Err(UpdateError::BadManifest(_))),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn plain_http_is_never_used_for_real_updates() {
    let base = serve(vec![("/latest/download/update.json", b"{}".to_vec())]).await;
    let updater = Updater::new(&base, [0; 32], true).unwrap();
    let result = updater.check_for("1.0.0", SYSTEM).await;
    assert!(matches!(result, Err(UpdateError::Network(_))));
    assert!(RELEASES_URL.starts_with("https://"));
}

#[test]
fn the_key_file_is_optional_but_never_half_accepted() {
    assert_eq!(parse_key("# only a comment\n"), None);
    assert_eq!(parse_key("AAAA"), None);
    let key = base64::engine::general_purpose::STANDARD.encode([5; 32]);
    assert_eq!(parse_key(&format!("# c\n\n{key}\n")), Some([5; 32]));
}

#[test]
fn this_build_can_verify_updates() {
    assert!(embedded_key().is_some());
}
