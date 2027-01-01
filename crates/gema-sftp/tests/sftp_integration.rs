use std::collections::HashMap;
use std::fs::{self, File as StdFile, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::{BackspaceMode, KnownHostEntry};
use gema_core::{HostKeyDecision, TermSize};
use gema_sftp::{
    run_transfer, EntryKind, OnExisting, PathPolicyContext, RemoteSftpClient, TransferDirection,
    TransferJob, TransferProgress, TransferSide, TransferState,
};
use gema_ssh::test_server::{SftpSubsystemHook, TestSshServer, TestSshServerConfig};
use gema_ssh::{
    BoxFuture, HostKeyPrompt, KbdPrompt, SavedSecretKind, SecretPromptAnswer, SshHopConfig,
    SshInteractiveConfig, SshPrompter,
};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode, Version,
};
use zeroize::Zeroizing;

struct StaticAcceptPrompter;

impl SshPrompter for StaticAcceptPrompter {
    fn verify_host_key(&self, _req: HostKeyPrompt) -> BoxFuture<'_, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Accept })
    }

    fn prompt_username(&self, _host: &str) -> BoxFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn prompt_password(
        &self,
        _host: &str,
        _username: &str,
        _retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        Box::pin(async { None })
    }

    fn prompt_passphrase(
        &self,
        _key_label: &str,
        _retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        Box::pin(async { None })
    }

    fn prompt_keyboard_interactive(
        &self,
        _server: &str,
        _name: &str,
        _instructions: &str,
        _prompts: Vec<KbdPrompt>,
    ) -> BoxFuture<'_, Option<Vec<Zeroizing<String>>>> {
        Box::pin(async { None })
    }

    fn on_host_key_accepted(&self, _entry: KnownHostEntry) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn on_secret_saved(
        &self,
        _kind: SavedSecretKind,
        _value: Zeroizing<String>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn interactive_config(
    host: &str,
    port: u16,
    username: &str,
    password: &str,
) -> SshInteractiveConfig {
    SshInteractiveConfig {
        connection: ResolvedConnection {
            host: host.to_string(),
            port,
            username: Some(username.to_string()),
            identity_id: None,
            key_id: None,
            theme: None,
            host_id: "host-test".to_string(),
            jump_host_id: None,
            agent_forwarding: false,
            startup_snippet_id: None,
            backspace: BackspaceMode::Default,
            mosh_enabled: false,
            telnet_enabled: false,
            telnet_port: None,
            telnet_username: None,
            proxy_type: None,
            proxy_host: None,
            proxy_port: None,
            proxy_username: None,
        },
        secrets: ResolvedSecrets {
            password: Some(Zeroizing::new(password.to_string())),
            ..Default::default()
        },
        known_hosts: Vec::new(),
        keepalive_seconds: 0,
        timeout_seconds: 10,
        term_size: TermSize::default(),
        channel_capacity: 64,
        progress_tx: None,
        agent: None,
    }
}

struct TestFsSftpHandler {
    root: PathBuf,
    next_id: u64,
    open_dirs: HashMap<Vec<u8>, Option<Vec<File>>>,
    open_files: HashMap<Vec<u8>, StdFile>,
}

impl TestFsSftpHandler {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            next_id: 1,
            open_dirs: HashMap::new(),
            open_files: HashMap::new(),
        }
    }

    fn resolve(&self, raw: &str) -> PathBuf {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "." || trimmed == "/" {
            return self.root.clone();
        }
        let rel = trimmed.trim_start_matches('/');
        if rel.is_empty() {
            self.root.clone()
        } else {
            let p = Path::new(rel);
            if p.is_absolute() || trimmed.starts_with(&self.root.to_string_lossy().to_string()) {
                let root_str = self.root.to_string_lossy();
                let tail = trimmed
                    .strip_prefix(root_str.as_ref())
                    .unwrap_or(rel)
                    .trim_start_matches('/');
                if tail.is_empty() {
                    self.root.clone()
                } else {
                    self.root.join(tail)
                }
            } else {
                self.root.join(rel)
            }
        }
    }

    fn to_virtual(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(rel) => {
                let s = rel.to_string_lossy().replace('\\', "/");
                if s.is_empty() {
                    "/".to_string()
                } else {
                    format!("/{s}")
                }
            }
            Err(_) => "/".to_string(),
        }
    }

    fn attrs_from_meta(meta: &fs::Metadata) -> FileAttributes {
        let mut attrs = FileAttributes::empty();
        attrs.size = Some(meta.len());
        attrs.set_dir(meta.is_dir());
        attrs.set_regular(meta.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let type_bits = if meta.is_dir() { 0o040000 } else { 0o100000 };
            attrs.permissions = Some(type_bits | (meta.permissions().mode() & 0o7777));
        }
        attrs
    }

    fn alloc_handle(&mut self, prefix: &str) -> SftpHandle {
        let id = self.next_id;
        self.next_id += 1;
        SftpHandle::from(format!("{prefix}-{id}"))
    }

    fn ok_status(id: u32) -> Status {
        Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".to_string(),
            language_tag: "en-US".to_string(),
        }
    }
}

impl russh_sftp::server::Handler for TestFsSftpHandler {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        let resolved = self.resolve(&path.to_string());
        let virt = self.to_virtual(&resolved);
        Ok(Name {
            id,
            files: vec![File::dummy(virt)],
        })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let resolved = self.resolve(&path.to_string());
        let meta = fs::metadata(&resolved).map_err(|_| StatusCode::NoSuchFile)?;
        Ok(Attrs {
            id,
            attrs: Self::attrs_from_meta(&meta),
        })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        let resolved = self.resolve(&path.to_string());
        let rd = fs::read_dir(&resolved).map_err(|_| StatusCode::NoSuchFile)?;
        let mut items = Vec::new();
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let attrs = entry
                .metadata()
                .map(|m| Self::attrs_from_meta(&m))
                .unwrap_or_else(|_| FileAttributes::dummy());
            items.push(File::new(name, attrs));
        }
        let handle = self.alloc_handle("dir");
        self.open_dirs
            .insert(handle.as_bytes().to_vec(), Some(items));
        Ok(Handle { id, handle })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let slot = self
            .open_dirs
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        match slot.take() {
            Some(files) => Ok(Name { id, files }),
            None => Err(StatusCode::Eof),
        }
    }

    async fn open(
        &mut self,
        id: u32,
        filename: SftpString,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let resolved = self.resolve(&filename.to_string());
        let mut opts = OpenOptions::new();
        opts.read(pflags.contains(OpenFlags::READ) || !pflags.contains(OpenFlags::WRITE))
            .write(pflags.contains(OpenFlags::WRITE))
            .create(pflags.contains(OpenFlags::CREATE))
            .truncate(pflags.contains(OpenFlags::TRUNCATE));
        let file = opts.open(&resolved).map_err(|_| StatusCode::Failure)?;
        let handle = self.alloc_handle("file");
        self.open_files.insert(handle.as_bytes().to_vec(), file);
        Ok(Handle { id, handle })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let file = self
            .open_files
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        let mut buf = vec![0u8; len as usize];
        let n = file.read(&mut buf).map_err(|_| StatusCode::Failure)?;
        if n == 0 {
            return Err(StatusCode::Eof);
        }
        buf.truncate(n);
        Ok(Data { id, data: buf })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let file = self
            .open_files
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        file.write_all(&data).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok_status(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        let key = handle.as_bytes();
        self.open_dirs.remove(key);
        self.open_files.remove(key);
        Ok(Self::ok_status(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let resolved = self.resolve(&path.to_string());
        fs::create_dir(&resolved).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok_status(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        let resolved = self.resolve(&path.to_string());
        fs::remove_dir(&resolved).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok_status(id))
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
        let resolved = self.resolve(&filename.to_string());
        fs::remove_file(&resolved).map_err(|_| StatusCode::NoSuchFile)?;
        Ok(Self::ok_status(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: SftpString,
        newpath: SftpString,
    ) -> Result<Status, Self::Error> {
        let old = self.resolve(&oldpath.to_string());
        let new = self.resolve(&newpath.to_string());
        fs::rename(old, new).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok_status(id))
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: SftpString,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let resolved = self.resolve(&path.to_string());
        #[cfg(unix)]
        if let Some(mode) = attrs.permissions {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&resolved, fs::Permissions::from_mode(mode & 0o7777))
                .map_err(|_| StatusCode::Failure)?;
        }
        let _ = (resolved, attrs);
        Ok(Self::ok_status(id))
    }
}

fn sftp_hook(root: PathBuf) -> SftpSubsystemHook {
    Arc::new(move |stream| {
        let handler = TestFsSftpHandler::new(root.clone());
        tokio::spawn(async move {
            russh_sftp::server::run(stream, handler).await;
        });
    })
}

#[tokio::test]
async fn sftp_connect_list_mkdir_rename_chmod_read_write_and_delete_over_ssh() {
    let remote_root = tempfile::tempdir().expect("remote tempdir");
    fs::write(remote_root.path().join("hello.txt"), "initial").unwrap();

    let server = TestSshServer::start(TestSshServerConfig {
        username: "sftpuser".into(),
        password: Some("sftppass".into()),
        on_sftp_subsystem: Some(sftp_hook(remote_root.path().to_path_buf())),
        ..Default::default()
    })
    .await
    .expect("start server");

    let prompter: Arc<dyn SshPrompter> = Arc::new(StaticAcceptPrompter);
    let client = RemoteSftpClient::connect_via_jumps(
        &[],
        &interactive_config("127.0.0.1", server.addr().port(), "sftpuser", "sftppass"),
        &prompter,
    )
    .await
    .expect("connect sftp");

    let (cwd, entries) = client.list_dir("~").await.expect("list home");
    assert_eq!(cwd, "/");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "hello.txt");
    assert_eq!(entries[0].kind, EntryKind::File);

    client.mkdir("/sub").await.expect("mkdir /sub");
    client
        .write_text("/sub/config.txt", "key=value\n")
        .await
        .expect("write text");
    let loaded = client
        .read_text("/sub/config.txt", 1024)
        .await
        .expect("read text");
    assert_eq!(loaded, "key=value\n");

    client
        .chmod("/sub/config.txt", 0o600)
        .await
        .expect("chmod 600");
    client
        .rename("/sub/config.txt", "/sub/app.conf")
        .await
        .expect("rename");

    let (_, sub_entries) = client.list_dir("/sub").await.expect("list /sub");
    assert_eq!(sub_entries.len(), 1);
    assert_eq!(sub_entries[0].name, "app.conf");
    #[cfg(unix)]
    assert_eq!(sub_entries[0].mode, Some(0o600));

    // Recursive directory delete cleanly removes non-empty `/sub`.
    client.remove("/sub", true).await.expect("remove /sub");
    let (_, after) = client.list_dir("/").await.expect("list after delete");
    assert_eq!(after.len(), 1);

    client.close().await.expect("close sftp");
    server.shutdown().await;
}

#[tokio::test]
async fn sftp_transfer_upload_download_progress_cancel_and_path_policy() {
    let remote_root = tempfile::tempdir().expect("remote tempdir");
    let local_env = tempfile::tempdir().expect("local env");
    let home = local_env.path().join("home");
    let user_data = local_env.path().join("appdata");
    let ssh_dir = home.join(".ssh");
    let work_dir = home.join("work");
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::create_dir_all(&user_data).unwrap();
    fs::create_dir_all(&work_dir).unwrap();
    fs::write(ssh_dir.join("id_ed25519"), "SECRET-KEY").unwrap();

    let payload = vec![b'A'; 200 * 1024];
    let src_local = work_dir.join("big.bin");
    fs::write(&src_local, &payload).unwrap();

    let server = TestSshServer::start(TestSshServerConfig {
        username: "sftpuser".into(),
        password: Some("sftppass".into()),
        on_sftp_subsystem: Some(sftp_hook(remote_root.path().to_path_buf())),
        ..Default::default()
    })
    .await
    .expect("start server");

    let prompter: Arc<dyn SshPrompter> = Arc::new(StaticAcceptPrompter);
    let client = RemoteSftpClient::connect_via_jumps(
        &[],
        &interactive_config("127.0.0.1", server.addr().port(), "sftpuser", "sftppass"),
        &prompter,
    )
    .await
    .expect("connect sftp");

    let ctx = PathPolicyContext::new(&home, &user_data);

    // 1) Upload allowed file and track progress -> Completed
    let events: Arc<Mutex<Vec<TransferProgress>>> = Arc::new(Mutex::new(Vec::new()));
    let events_cb = Arc::clone(&events);
    let cancel = Arc::new(AtomicBool::new(false));
    let up_res = run_transfer(
        job(
            &client,
            TransferDirection::Upload,
            &src_local,
            "/big.bin",
            &ctx,
            OnExisting::Replace,
        ),
        cancel,
        move |p| {
            events_cb.lock().unwrap().push(p);
        },
    )
    .await;
    assert_eq!(up_res.state, TransferState::Completed);
    assert_eq!(up_res.bytes_transferred, payload.len() as u64);

    // 2) Download back cleanly
    let dst_local = work_dir.join("downloaded.bin");
    let down_res = run_transfer(
        job(
            &client,
            TransferDirection::Download,
            &dst_local,
            "/big.bin",
            &ctx,
            OnExisting::Replace,
        ),
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await;
    assert_eq!(down_res.state, TransferState::Completed);
    assert_eq!(fs::read(&dst_local).unwrap().len(), payload.len());

    // 3) Pre-cancelled download removes any partial file and fails closed as Cancelled
    let cancelled_local = work_dir.join("cancelled.bin");
    let cancel_flag = Arc::new(AtomicBool::new(true));
    let cancel_res = run_transfer(
        job(
            &client,
            TransferDirection::Download,
            &cancelled_local,
            "/big.bin",
            &ctx,
            OnExisting::Replace,
        ),
        cancel_flag,
        |_| {},
    )
    .await;
    assert_eq!(cancel_res.state, TransferState::Cancelled);
    assert!(!cancelled_local.exists());

    // 4) Policy violation: uploading ~/.ssh/id_ed25519 or downloading to ~/.bashrc fails
    let bad_up = run_transfer(
        job(
            &client,
            TransferDirection::Upload,
            &ssh_dir.join("id_ed25519"),
            "/leaked",
            &ctx,
            OnExisting::Replace,
        ),
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await;
    assert_eq!(bad_up.state, TransferState::Failed);
    assert!(!remote_root.path().join("leaked").exists());

    let bad_down = run_transfer(
        job(
            &client,
            TransferDirection::Download,
            &home.join(".bashrc"),
            "/big.bin",
            &ctx,
            OnExisting::Replace,
        ),
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await;
    assert_eq!(bad_down.state, TransferState::Failed);

    client.close().await.expect("close sftp");
    server.shutdown().await;
}

#[tokio::test]
async fn sftp_connects_over_proxy_jump_chain() {
    let remote_root = tempfile::tempdir().expect("remote tempdir");
    fs::write(remote_root.path().join("jump-ok.txt"), "via-bastion").unwrap();

    let bastion = TestSshServer::start(TestSshServerConfig {
        username: "jumpuser".into(),
        password: Some("jumppass".into()),
        ..Default::default()
    })
    .await
    .expect("start bastion");

    let target = TestSshServer::start(TestSshServerConfig {
        username: "target".into(),
        password: Some("tpass".into()),
        on_sftp_subsystem: Some(sftp_hook(remote_root.path().to_path_buf())),
        ..Default::default()
    })
    .await
    .expect("start target");

    let prompter: Arc<dyn SshPrompter> = Arc::new(StaticAcceptPrompter);
    let client = RemoteSftpClient::connect_via_jumps(
        &[SshHopConfig {
            interactive: interactive_config(
                "127.0.0.1",
                bastion.addr().port(),
                "jumpuser",
                "jumppass",
            ),
            prompter: Arc::clone(&prompter),
        }],
        &interactive_config("127.0.0.1", target.addr().port(), "target", "tpass"),
        &prompter,
    )
    .await
    .expect("connect sftp via jump");

    let (_, entries) = client.list_dir("/").await.expect("list over jump");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "jump-ok.txt");

    client.close().await.expect("close jump sftp");
    target.shutdown().await;
    bastion.shutdown().await;
}

/// A server on `remote_root` with a client that is connected to it.
async fn connect_to(remote_root: &Path) -> (TestSshServer, RemoteSftpClient) {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "sftpuser".into(),
        password: Some("sftppass".into()),
        on_sftp_subsystem: Some(sftp_hook(remote_root.to_path_buf())),
        ..Default::default()
    })
    .await
    .expect("start server");
    let prompter: Arc<dyn SshPrompter> = Arc::new(StaticAcceptPrompter);
    let client = RemoteSftpClient::connect_via_jumps(
        &[],
        &interactive_config("127.0.0.1", server.addr().port(), "sftpuser", "sftppass"),
        &prompter,
    )
    .await
    .expect("connect sftp");
    (server, client)
}

fn job(
    client: &RemoteSftpClient,
    direction: TransferDirection,
    local: &Path,
    remote: &str,
    ctx: &PathPolicyContext,
    existing: OnExisting,
) -> TransferJob {
    let local = TransferSide::Local(local.to_path_buf(), ctx.clone());
    let remote = TransferSide::Remote(remote.into(), client.sftp_session());
    let (from, to) = match direction {
        TransferDirection::Upload => (local, remote),
        _ => (remote, local),
    };
    TransferJob {
        id: "tx".into(),
        from,
        to,
        existing,
    }
}

async fn transfer(
    client: &RemoteSftpClient,
    direction: TransferDirection,
    local: &Path,
    remote: &str,
    ctx: &PathPolicyContext,
    cancelled: bool,
) -> TransferProgress {
    let job = job(client, direction, local, remote, ctx, OnExisting::Replace);
    run_transfer(job, Arc::new(AtomicBool::new(cancelled)), |_| {}).await
}

#[tokio::test]
async fn existing_files_are_only_replaced_after_an_answer() {
    let remote_root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let home = local.path().join("home");
    let remote = remote_root.path();
    let ctx = PathPolicyContext::new(&home, local.path().join("data"));
    let (server, client) = connect_to(remote).await;
    let run = async |direction, local: &Path, remote: &str, existing| {
        let job = job(&client, direction, local, remote, &ctx, existing);
        run_transfer(job, Arc::new(AtomicBool::new(false)), |_| {}).await
    };
    let read = |path: PathBuf| fs::read_to_string(path).unwrap();

    for (direction, from, to) in [
        (TransferDirection::Upload, home.as_path(), remote),
        (TransferDirection::Download, remote, home.as_path()),
    ] {
        for root in [home.as_path(), remote] {
            let _ = fs::remove_dir_all(root.join("dir"));
            fs::create_dir_all(root.join("dir/sub")).unwrap();
        }
        fs::write(from.join("a.txt"), "new").unwrap();
        fs::write(to.join("a.txt"), "old").unwrap();
        fs::write(from.join("dir/first.txt"), "new").unwrap();
        fs::write(from.join("dir/sub/b.txt"), "new").unwrap();
        fs::write(to.join("dir/sub/b.txt"), "old").unwrap();

        let (file, folder) = (home.join("a.txt"), home.join("dir"));
        let end = run(direction, &file, "/a.txt", OnExisting::Ask).await;
        assert_eq!(end.state, TransferState::NeedsAnswer, "{:?}", end.error);
        assert_eq!(
            (end.existing, end.existing_names),
            (1, vec!["a.txt".into()])
        );
        assert_eq!(read(to.join("a.txt")), "old");
        let end = run(direction, &file, "/a.txt", OnExisting::Keep).await;
        assert_eq!((end.state, end.existing), (TransferState::Completed, 1));
        assert_eq!(read(to.join("a.txt")), "old");
        let end = run(direction, &file, "/a.txt", OnExisting::Replace).await;
        assert_eq!(end.state, TransferState::Completed);
        assert_eq!(read(to.join("a.txt")), "new");

        // The question comes before the first file of a folder.
        let end = run(direction, &folder, "/dir", OnExisting::Ask).await;
        assert_eq!(end.state, TransferState::NeedsAnswer, "{:?}", end.error);
        let names = end.existing_names.iter().map(|n| n.replace('\\', "/"));
        assert_eq!(names.collect::<Vec<_>>(), ["dir/sub/b.txt"]);
        assert!(!to.join("dir/first.txt").exists());
        let end = run(direction, &folder, "/dir", OnExisting::Keep).await;
        assert_eq!((end.state, end.existing), (TransferState::Completed, 1));
        assert_eq!((end.bytes_transferred, end.total_bytes), (3, 3));
        assert_eq!(read(to.join("dir/first.txt")), "new");
        assert_eq!(read(to.join("dir/sub/b.txt")), "old");

        // Nothing to ask when nothing is there.
        fs::remove_dir_all(to.join("dir")).unwrap();
        let end = run(direction, &folder, "/dir", OnExisting::Ask).await;
        assert_eq!(end.state, TransferState::Completed, "{:?}", end.error);
        assert_eq!(read(to.join("dir/sub/b.txt")), "new");
    }

    client.close().await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn files_are_copied_from_one_server_to_another() {
    let (root_a, root_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::create_dir_all(root_a.path().join("site/css")).unwrap();
    fs::write(root_a.path().join("site/css/main.css"), vec![b'c'; 200_000]).unwrap();
    fs::write(root_a.path().join("a.txt"), "a").unwrap();
    let (server_a, a) = connect_to(root_a.path()).await;
    let (server_b, b) = connect_to(root_b.path()).await;
    let (server_c, a_again) = connect_to(root_a.path()).await;
    let run = async |path: &str, to: &RemoteSftpClient, existing| {
        let job = TransferJob {
            id: "tx".into(),
            from: TransferSide::Remote(path.into(), a.sftp_session()),
            to: TransferSide::Remote(path.into(), to.sftp_session()),
            existing,
        };
        run_transfer(job, Arc::new(AtomicBool::new(false)), |_| {}).await
    };

    let end = run("/site", &b, OnExisting::Ask).await;
    assert_eq!(end.state, TransferState::Completed, "{:?}", end.error);
    assert_eq!(end.direction, TransferDirection::Between);
    assert_eq!(end.bytes_transferred, 200_000);
    let copy = fs::read(root_b.path().join("site/css/main.css")).unwrap();
    assert_eq!(copy.len(), 200_000);
    let end = run("/site", &b, OnExisting::Ask).await;
    assert_eq!(end.state, TransferState::NeedsAnswer);

    // Both sides show the same server: the file must not be emptied.
    let end = run("/a.txt", &a_again, OnExisting::Replace).await;
    assert_eq!(end.state, TransferState::Failed);
    assert!(end.error.unwrap().contains("same file"));
    assert_eq!(fs::read(root_a.path().join("a.txt")).unwrap(), b"a");

    for client in [a, b, a_again] {
        client.close().await.unwrap();
    }
    for server in [server_a, server_b, server_c] {
        server.shutdown().await;
    }
}

#[tokio::test]
async fn folders_are_transferred_with_everything_in_them() {
    let remote_root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let home = local.path().join("home");
    let site = home.join("site");
    fs::create_dir_all(site.join("css/empty")).unwrap();
    fs::write(site.join("index.html"), "hello").unwrap();
    fs::write(site.join("css/main.css"), vec![b'c'; 100_000]).unwrap();
    let ctx = PathPolicyContext::new(&home, local.path().join("data"));
    let (server, client) = connect_to(remote_root.path()).await;

    let up = transfer(
        &client,
        TransferDirection::Upload,
        &site,
        "/site",
        &ctx,
        false,
    )
    .await;
    assert_eq!(up.state, TransferState::Completed, "{:?}", up.error);
    assert_eq!((up.bytes_transferred, up.total_bytes), (100_005, 100_005));
    assert_eq!((up.filename.as_str(), up.skipped), ("site", 0));
    let remote = remote_root.path().join("site");
    assert_eq!(fs::read(remote.join("index.html")).unwrap(), b"hello");
    assert_eq!(
        fs::read(remote.join("css/main.css")).unwrap().len(),
        100_000
    );
    assert!(remote.join("css/empty").is_dir());

    // Into a folder that is there already: its other files stay.
    fs::write(remote.join("new.txt"), "new").unwrap();
    fs::write(site.join("own.txt"), "own").unwrap();
    let down = transfer(
        &client,
        TransferDirection::Download,
        &site,
        "/site",
        &ctx,
        false,
    )
    .await;
    assert_eq!(down.state, TransferState::Completed, "{:?}", down.error);
    assert_eq!(fs::read(site.join("new.txt")).unwrap(), b"new");
    assert_eq!(fs::read(site.join("own.txt")).unwrap(), b"own");

    client.close().await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn a_folder_with_a_blocked_file_is_refused_before_anything_is_sent() {
    let remote_root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let home = local.path().join("home");
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::write(home.join(".ssh/id_ed25519"), "SECRET-KEY").unwrap();
    fs::write(home.join("a.txt"), "a").unwrap();
    let ctx = PathPolicyContext::new(&home, local.path().join("data"));
    let (server, client) = connect_to(remote_root.path()).await;

    let up = transfer(
        &client,
        TransferDirection::Upload,
        &home,
        "/copy",
        &ctx,
        false,
    )
    .await;
    assert_eq!(up.state, TransferState::Failed);
    assert!(up.error.unwrap().contains(".ssh"));
    assert!(!remote_root.path().join("copy").exists());

    client.close().await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn a_cancelled_transfer_leaves_the_old_file_alone() {
    let remote_root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let home = local.path().join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("a.txt"), "local").unwrap();
    fs::write(remote_root.path().join("a.txt"), "remote").unwrap();
    let ctx = PathPolicyContext::new(&home, local.path().join("data"));
    let (server, client) = connect_to(remote_root.path()).await;

    for direction in [TransferDirection::Upload, TransferDirection::Download] {
        let end = transfer(
            &client,
            direction,
            &home.join("a.txt"),
            "/a.txt",
            &ctx,
            true,
        )
        .await;
        assert_eq!(end.state, TransferState::Cancelled);
    }
    assert_eq!(fs::read(home.join("a.txt")).unwrap(), b"local");
    assert_eq!(
        fs::read(remote_root.path().join("a.txt")).unwrap(),
        b"remote"
    );

    client.close().await.unwrap();
    server.shutdown().await;
}

#[cfg(unix)] // Making links on Windows needs extra rights.
#[tokio::test]
async fn links_in_a_folder_are_left_out_and_counted() {
    use std::os::unix::fs::symlink;
    let remote_root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let home = local.path().join("home");
    let dir = home.join("dir");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.txt"), "a").unwrap();
    symlink(&dir, dir.join("loop")).unwrap();
    symlink(dir.join("gone"), dir.join("broken")).unwrap();
    let ctx = PathPolicyContext::new(&home, local.path().join("data"));
    let (server, client) = connect_to(remote_root.path()).await;

    let up = transfer(
        &client,
        TransferDirection::Upload,
        &dir,
        "/dir",
        &ctx,
        false,
    )
    .await;
    assert_eq!(up.state, TransferState::Completed, "{:?}", up.error);
    assert_eq!(up.skipped, 2);
    let names = fs::read_dir(remote_root.path().join("dir")).unwrap();
    assert_eq!(names.count(), 1);

    client.close().await.unwrap();
    server.shutdown().await;
}

#[cfg(unix)] // The server needs a file name that Windows cannot store.
#[tokio::test]
async fn a_server_cannot_place_files_outside_of_the_downloaded_folder() {
    let remote_root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let home = local.path().join("home");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir(remote_root.path().join("dir")).unwrap();
    fs::write(remote_root.path().join(r"dir/..\..\x.exe"), "x").unwrap();
    let ctx = PathPolicyContext::new(&home, local.path().join("data"));
    let (server, client) = connect_to(remote_root.path()).await;

    let down = transfer(
        &client,
        TransferDirection::Download,
        &home.join("dir"),
        "/dir",
        &ctx,
        false,
    )
    .await;
    assert_eq!(down.state, TransferState::Failed);
    assert!(
        !home.join("dir").exists(),
        "refused before anything is made"
    );

    client.close().await.unwrap();
    server.shutdown().await;
}

#[cfg(unix)] // Making links on Windows needs extra rights.
#[tokio::test]
async fn a_download_does_not_follow_links_out_of_the_folder() {
    use std::os::unix::fs::symlink;
    let remote_root = tempfile::tempdir().unwrap();
    fs::create_dir_all(remote_root.path().join("dir/sub")).unwrap();
    fs::write(remote_root.path().join("dir/a.txt"), "new").unwrap();
    fs::write(remote_root.path().join("dir/sub/own.txt"), "new").unwrap();
    let (server, client) = connect_to(remote_root.path()).await;

    for (link, target) in [
        ("sub", "other"),
        ("sub/own.txt", "other/own.txt"),
        ("sub/own.txt", "other/missing.txt"),
    ] {
        let local = tempfile::tempdir().unwrap();
        let home = local.path().join("home");
        let (dir, other) = (home.join("dir"), home.join("other"));
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("own.txt"), "own").unwrap();
        fs::create_dir_all(dir.join(link).parent().unwrap()).unwrap();
        symlink(home.join(target), dir.join(link)).unwrap();
        let ctx = PathPolicyContext::new(&home, local.path().join("data"));

        let down = transfer(
            &client,
            TransferDirection::Download,
            &dir,
            "/dir",
            &ctx,
            false,
        )
        .await;
        assert_eq!(down.state, TransferState::Failed, "{link} -> {target}");
        assert_eq!(fs::read(other.join("own.txt")).unwrap(), b"own");
        assert!(!other.join("missing.txt").exists());
        assert!(!dir.join("a.txt").exists(), "refused before any file");
    }

    client.close().await.unwrap();
    server.shutdown().await;
}
