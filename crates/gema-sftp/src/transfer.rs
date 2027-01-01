//! Chunked SFTP transfer runner with throttled progress updates, cancellation,
//! and strict local path-policy enforcement.

use std::collections::HashSet;
use std::fmt::Display;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileType;
use tokio::fs::{self, File};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::local_fs::{download_target, EntryKind};
use crate::policy::{assert_local_read_allowed, assert_local_write_allowed, PathPolicyContext};

const CHUNK_SIZE: usize = 64 * 1024;
const PROGRESS_EMIT_INTERVAL_MS: u128 = 100;
/// A server can invent as many folders as it likes, so stop somewhere.
const MAX_FOLDER_ENTRIES: usize = 200_000;
/// More names do not fit in the question what to do with existing files.
const MAX_EXISTING_NAMES: usize = 8;

/// Direction of a queued or active SFTP file transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
    /// From one server to another, through this computer but not onto its disk.
    Between,
}

/// Lifecycle state of an SFTP transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferState {
    Queued,
    Transferring,
    /// Nothing was copied, because files with the same name exist and nobody has
    /// said yet what to do with them.
    NeedsAnswer,
    Completed,
    Failed,
    Cancelled,
}

/// What to do with files that the target already has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnExisting {
    /// Stop before anything is copied, see [`TransferState::NeedsAnswer`].
    #[default]
    Ask,
    Replace,
    Keep,
}

/// Where a transfer starts or ends.
#[derive(Clone)]
pub enum TransferSide {
    Local(PathBuf, PathPolicyContext),
    Remote(String, Arc<SftpSession>),
}

/// A file or folder to copy.
pub struct TransferJob {
    pub id: String,
    pub from: TransferSide,
    pub to: TransferSide,
    pub existing: OnExisting,
}

/// Live progress snapshot emitted by [`run_transfer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferProgress {
    pub id: String,
    pub filename: String,
    pub direction: TransferDirection,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub state: TransferState,
    /// Links and special files in a folder that were not copied.
    pub skipped: usize,
    /// Files that the target already had, if that was not to be ignored.
    pub existing: usize,
    /// The first of these files.
    pub existing_names: Vec<String>,
    pub error: Option<String>,
}

impl TransferProgress {
    pub fn queued(
        id: String,
        filename: String,
        direction: TransferDirection,
        total_bytes: u64,
    ) -> Self {
        Self {
            id,
            filename,
            direction,
            bytes_transferred: 0,
            total_bytes,
            speed_bytes_per_sec: 0,
            state: TransferState::Queued,
            skipped: 0,
            existing: 0,
            existing_names: Vec::new(),
            error: None,
        }
    }
}

/// Copies a file, or a folder with everything in it, with chunked streaming,
/// cancellation, safety-policy validation, and removal of a file that was only
/// partly downloaded.
///
/// Links inside a folder are left out, because they can lead anywhere and even in
/// circles. A folder with an entry that the policy blocks is refused as a whole.
pub async fn run_transfer(
    job: TransferJob,
    cancel: Arc<AtomicBool>,
    on_progress: impl Fn(TransferProgress) + Send + Sync,
) -> TransferProgress {
    let (direction, fallback) = match (&job.from, &job.to) {
        (TransferSide::Local(..), _) => (TransferDirection::Upload, "upload"),
        (_, TransferSide::Local(..)) => (TransferDirection::Download, "download"),
        _ => (TransferDirection::Between, "copy"),
    };
    let filename = job.from.root().name().unwrap_or_else(|| fallback.into());
    let mut progress = TransferProgress::queued(job.id, filename, direction, 0);
    progress.state = TransferState::Transferring;
    let mut run = Run {
        from: &job.from,
        to: &job.to,
        existing: job.existing,
        cancel: &cancel,
        started: Instant::now(),
        last_emit: Instant::now(),
        on_progress: &on_progress,
        progress,
    };

    let result = run.transfer().await;
    let mut progress = run.progress;
    match result {
        Ok(()) => {
            progress.state = TransferState::Completed;
            if progress.total_bytes == 0 {
                progress.total_bytes = progress.bytes_transferred;
            }
            progress.speed_bytes_per_sec = compute_speed(progress.bytes_transferred, run.started);
        }
        Err(TransferAbort::NeedsAnswer) => progress.state = TransferState::NeedsAnswer,
        Err(TransferAbort::Cancelled) => progress.state = TransferState::Cancelled,
        Err(TransferAbort::Error(msg)) => {
            progress.state = TransferState::Failed;
            progress.error = Some(msg);
        }
    }

    on_progress(progress.clone());
    progress
}

enum TransferAbort {
    Cancelled,
    NeedsAnswer,
    Error(String),
}

fn failed(what: &str, name: impl Display, err: impl Display) -> TransferAbort {
    TransferAbort::Error(format!("{what} '{name}': {err}"))
}

/// A path on this computer or on a server.
#[derive(Debug, Clone)]
enum Place {
    Local(PathBuf),
    Remote(String),
}

impl Place {
    fn name(&self) -> Option<String> {
        match self {
            Self::Local(path) => path.file_name().map(|n| n.to_string_lossy().to_string()),
            Self::Remote(path) => {
                let name = path.trim_end_matches('/').rsplit('/').next();
                name.filter(|n| !n.is_empty()).map(str::to_string)
            }
        }
    }

    /// The entry `name` of this folder. The name can come from a server, so one
    /// that leads out of the folder is refused.
    fn child(&self, name: &str) -> Result<Self, TransferAbort> {
        let cannot_copy = |e| failed("Cannot transfer", name, e);
        Ok(match self {
            Self::Local(dir) => Self::Local(download_target(dir, name).map_err(cannot_copy)?),
            Self::Remote(dir) => {
                if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
                    return Err(failed("Cannot transfer", name, "invalid file name"));
                }
                Self::Remote(format!("{}/{name}", dir.trim_end_matches('/')))
            }
        })
    }
}

impl Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(path) => path.display().fmt(f),
            Self::Remote(path) => path.fmt(f),
        }
    }
}

struct Entry {
    name: String,
    /// Where it is, as its folder lists it.
    place: Place,
    kind: EntryKind,
    size: u64,
}

impl TransferSide {
    fn root(&self) -> Place {
        match self {
            Self::Local(path, _) => Place::Local(path.clone()),
            Self::Remote(path, _) => Place::Remote(path.clone()),
        }
    }

    /// Whether `place` is a folder, and its size.
    async fn look_at(&self, place: &Place) -> (bool, u64) {
        match (self, place) {
            (Self::Remote(_, sftp), Place::Remote(path)) => {
                let meta = sftp.metadata(path.as_str()).await.ok();
                meta.map_or((false, 0), |m| (m.is_dir(), m.size.unwrap_or(0)))
            }
            (_, Place::Local(path)) => {
                let meta = fs::metadata(path).await.ok();
                meta.map_or((false, 0), |m| (m.is_dir(), m.len()))
            }
            (Self::Local(..), Place::Remote(_)) => (false, 0),
        }
    }

    async fn list(&self, dir: &Place) -> Result<Vec<Entry>, TransferAbort> {
        let mut found = Vec::new();
        match (self, dir) {
            (Self::Remote(_, sftp), Place::Remote(path)) => {
                let entries = sftp.read_dir(path.as_str()).await;
                for entry in entries.map_err(|e| failed("Failed to list", path, e))? {
                    let name = entry.file_name().to_string();
                    let meta = entry.metadata();
                    found.push(Entry {
                        place: dir.child(&name)?,
                        name,
                        kind: match meta.file_type() {
                            FileType::Dir => EntryKind::Dir,
                            FileType::File => EntryKind::File,
                            FileType::Symlink => EntryKind::Symlink,
                            FileType::Other => EntryKind::Other,
                        },
                        size: meta.size.unwrap_or(0),
                    });
                }
            }
            (_, Place::Local(path)) => {
                let cannot_list = |e| failed("Failed to list", path.display(), e);
                let mut entries = fs::read_dir(path).await.map_err(cannot_list)?;
                while let Some(entry) = entries.next_entry().await.map_err(cannot_list)? {
                    // Does not follow links.
                    let meta = entry.metadata().await.map_err(cannot_list)?;
                    found.push(Entry {
                        name: entry.file_name().to_string_lossy().to_string(),
                        place: Place::Local(entry.path()),
                        kind: if meta.is_dir() {
                            EntryKind::Dir
                        } else if meta.is_file() {
                            EntryKind::File
                        } else if meta.is_symlink() {
                            EntryKind::Symlink
                        } else {
                            EntryKind::Other
                        },
                        size: meta.len(),
                    });
                }
            }
            (Self::Local(..), Place::Remote(_)) => {}
        }
        Ok(found)
    }

    async fn exists(&self, place: &Place) -> Result<bool, TransferAbort> {
        let cannot_check = |e: &dyn Display| failed("Failed to check", place, e);
        match (self, place) {
            (Self::Remote(_, sftp), Place::Remote(path)) => {
                let exists = sftp.try_exists(path.as_str()).await;
                exists.map_err(|e| cannot_check(&e))
            }
            (_, Place::Local(path)) => match fs::symlink_metadata(path).await {
                Ok(_) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(cannot_check(&e)),
            },
            (Self::Local(..), Place::Remote(_)) => Ok(false),
        }
    }

    async fn make_dir(&self, place: &Place) -> Result<(), TransferAbort> {
        match (self, place) {
            (Self::Remote(_, sftp), Place::Remote(path)) => {
                let Err(err) = sftp.create_dir(path.as_str()).await else {
                    return Ok(());
                };
                // Servers do not say why they refused, and a folder that exists is fine.
                match sftp.metadata(path.as_str()).await {
                    Ok(meta) if meta.is_dir() => Ok(()),
                    _ => Err(failed("Failed to create folder", path, err)),
                }
            }
            (_, Place::Local(path)) => fs::create_dir_all(path)
                .await
                .map_err(|e| failed("Failed to create folder", path.display(), e)),
            (Self::Local(..), Place::Remote(_)) => Ok(()),
        }
    }
}

/// The same file or folder on both sides.
struct Pair {
    from: Place,
    to: Place,
}

/// What a transfer has to make and copy. Folders come before what is in them.
#[derive(Default)]
struct Plan {
    dirs: Vec<Pair>,
    /// Each file with its size.
    files: Vec<(Pair, u64)>,
}

struct Run<'a, F> {
    from: &'a TransferSide,
    to: &'a TransferSide,
    existing: OnExisting,
    cancel: &'a AtomicBool,
    started: Instant,
    last_emit: Instant,
    on_progress: &'a F,
    progress: TransferProgress,
}

impl<F: Fn(TransferProgress) + Send + Sync> Run<'_, F> {
    async fn transfer(&mut self) -> Result<(), TransferAbort> {
        let root = Pair {
            from: self.allowed(&self.from.root())?,
            to: self.allowed(&self.to.root())?,
        };
        let folder = Pair {
            from: root.from.clone(),
            to: root.to.clone(),
        };
        // It may have waited for its turn, so do not touch the target any more.
        self.check_cancelled()?;

        let (is_dir, size) = self.from.look_at(&root.from).await;
        if !is_dir {
            self.progress.total_bytes = size;
        }
        self.emit();

        let mut plan = if is_dir {
            self.scan(root).await?
        } else {
            Plan {
                files: vec![(root, size)],
                ..Plan::default()
            }
        };
        if self.existing != OnExisting::Replace {
            self.find_existing(&folder.to, &mut plan).await?;
        }
        // Checked again, because the folders may have changed since the scan.
        for dir in &plan.dirs {
            self.check_cancelled()?;
            let to = self.allowed_inside(&folder.to, &dir.to)?;
            self.to.make_dir(&to).await?;
        }
        for (file, _) in &plan.files {
            self.check_cancelled()?;
            let file = Pair {
                from: self.allowed_inside(&folder.from, &file.from)?,
                to: self.allowed_inside(&folder.to, &file.to)?,
            };
            self.copy_file(&file).await?;
        }
        Ok(())
    }

    /// Looks for files that would be replaced. Takes them out of the plan when they
    /// should stay, and otherwise ends the transfer with the question.
    async fn find_existing(&mut self, root: &Place, plan: &mut Plan) -> Result<(), TransferAbort> {
        // Listing the folders of a server is much faster than asking for each file.
        let mut listed = HashSet::new();
        let mut listed_lowercase = HashSet::new();
        let list_first = matches!(self.to, TransferSide::Remote(..)) && !plan.dirs.is_empty();
        for dir in plan.dirs.iter().filter(|_| list_first) {
            self.check_cancelled()?;
            // A folder that is not there yet has nothing to replace.
            if self.to.exists(&dir.to).await? {
                for entry in self.to.list(&dir.to).await? {
                    let path = entry.place.to_string();
                    listed_lowercase.insert(path.to_lowercase());
                    listed.insert(path);
                }
            }
        }
        let root = root.to_string();
        let parent = root.trim_end_matches('/').rfind(['/', '\\']);
        let mut new_files = Vec::new();
        for (file, size) in std::mem::take(&mut plan.files) {
            self.check_cancelled()?;
            let path = file.to.to_string();
            let exists = if listed.contains(&path) {
                true
            } else if list_first && !listed_lowercase.contains(&path.to_lowercase()) {
                false
            } else {
                // Some systems treat "A" and "a" as the same name.
                self.to.exists(&file.to).await?
            };
            if !exists {
                new_files.push((file, size));
                continue;
            }
            let progress = &mut self.progress;
            progress.existing += 1;
            progress.total_bytes = progress.total_bytes.saturating_sub(size);
            if progress.existing_names.len() < MAX_EXISTING_NAMES {
                let name = parent.and_then(|at| path.get(at + 1..)).unwrap_or(&path);
                progress.existing_names.push(name.to_string());
            }
        }
        plan.files = new_files;
        if self.existing == OnExisting::Ask && self.progress.existing > 0 {
            return Err(TransferAbort::NeedsAnswer);
        }
        Ok(())
    }

    /// The path to use on this computer, if the policy allows it.
    fn allowed(&self, place: &Place) -> Result<Place, TransferAbort> {
        let Place::Local(path) = place else {
            return Ok(place.clone());
        };
        match (self.from, self.to) {
            (TransferSide::Local(_, policy), _) => assert_local_read_allowed(path, policy),
            (_, TransferSide::Local(_, policy)) => assert_local_write_allowed(path, policy),
            _ => return Ok(place.clone()),
        }
        .map(Place::Local)
        .map_err(|e| failed("Cannot transfer", path.display(), e))
    }

    /// Also refuses a local link that leads out of the transferred folder.
    fn allowed_inside(&self, folder: &Place, place: &Place) -> Result<Place, TransferAbort> {
        let resolved = self.allowed(place)?;
        if let (Place::Local(path), Place::Local(folder)) = (&resolved, self.allowed(folder)?) {
            let dangling = path.is_symlink();
            if dangling || !path.starts_with(folder) {
                let reason = "a link leads out of the folder";
                return Err(failed("Cannot transfer", place, reason));
            }
        }
        Ok(resolved)
    }

    fn check_cancelled(&self) -> Result<(), TransferAbort> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(TransferAbort::Cancelled);
        }
        Ok(())
    }

    fn emit(&self) {
        (self.on_progress)(self.progress.clone());
    }

    /// Finds everything in a folder and checks all of it before anything is copied.
    async fn scan(&mut self, root: Pair) -> Result<Plan, TransferAbort> {
        let mut plan = Plan::default();
        let mut found = 0;
        let folder = Pair {
            from: root.from.clone(),
            to: root.to.clone(),
        };
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            self.check_cancelled()?;
            let entries = self.from.list(&dir.from).await?;
            found += entries.len();
            if found > MAX_FOLDER_ENTRIES {
                return Err(TransferAbort::Error(format!(
                    "The folder has more than {MAX_FOLDER_ENTRIES} entries"
                )));
            }
            for entry in entries {
                if matches!(entry.kind, EntryKind::Symlink | EntryKind::Other) {
                    self.progress.skipped += 1;
                    continue;
                }
                let pair = Pair {
                    from: entry.place,
                    to: dir.to.child(&entry.name)?,
                };
                self.allowed_inside(&folder.from, &pair.from)?;
                self.allowed_inside(&folder.to, &pair.to)?;
                if entry.kind == EntryKind::Dir {
                    pending.push(pair);
                } else {
                    self.progress.total_bytes =
                        self.progress.total_bytes.saturating_add(entry.size);
                    plan.files.push((pair, entry.size));
                }
            }
            plan.dirs.push(dir);
        }
        Ok(plan)
    }

    async fn copy_file(&mut self, file: &Pair) -> Result<(), TransferAbort> {
        self.refuse_same_file(file).await?;
        let cannot_open = |e: &dyn Display| failed("Failed to open", &file.from, e);
        let mut reader: Box<dyn AsyncRead + Send + Unpin> = match (self.from, &file.from) {
            (TransferSide::Remote(_, sftp), Place::Remote(path)) => {
                let opened = sftp.open(path.as_str()).await;
                Box::new(opened.map_err(|e| cannot_open(&e))?)
            }
            (_, Place::Local(path)) => {
                Box::new(File::open(path).await.map_err(|e| cannot_open(&e))?)
            }
            (TransferSide::Local(..), Place::Remote(_)) => return Ok(()),
        };
        let cannot_create = |e: &dyn Display| failed("Failed to create", &file.to, e);
        let mut writer: Box<dyn AsyncWrite + Send + Unpin> = match (self.to, &file.to) {
            (TransferSide::Remote(_, sftp), Place::Remote(path)) => {
                let created = sftp.create(path.as_str()).await;
                Box::new(created.map_err(|e| cannot_create(&e))?)
            }
            (_, Place::Local(path)) => {
                Box::new(File::create(path).await.map_err(|e| cannot_create(&e))?)
            }
            (TransferSide::Local(..), Place::Remote(_)) => return Ok(()),
        };
        let mut result = self.copy(&mut reader, &mut writer).await;
        // Also waits until everything is written.
        let closed = writer.shutdown().await;
        if result.is_ok() {
            result = closed.map_err(|e| failed("Failed to write", &file.to, e));
        }
        drop(writer);
        if let (Err(_), Place::Local(path)) = (&result, &file.to) {
            let _ = fs::remove_file(path).await;
        }
        result
    }

    /// Both sides can be the same server, and copying a file onto itself would
    /// empty it before it is read.
    async fn refuse_same_file(&self, file: &Pair) -> Result<(), TransferAbort> {
        let (TransferSide::Remote(_, a), TransferSide::Remote(_, b)) = (self.from, self.to) else {
            return Ok(());
        };
        let (from, to) = (file.from.to_string(), file.to.to_string());
        let Ok(new) = b.metadata(to.as_str()).await else {
            return Ok(());
        };
        let old = a.metadata(from.as_str()).await;
        let old = old.map_err(|e| failed("Failed to open", &from, e))?;
        let paths = (a.canonicalize(from).await, b.canonicalize(to).await);
        let same_path = matches!(&paths, (Ok(a), Ok(b)) if a == b);
        if same_path && (old.size, old.mtime) == (new.size, new.mtime) {
            let reason = "it is the same file on both sides";
            return Err(failed("Cannot copy", &file.from, reason));
        }
        Ok(())
    }

    async fn copy<R, W>(&mut self, reader: &mut R, writer: &mut W) -> Result<(), TransferAbort>
    where
        R: AsyncRead + Unpin + ?Sized,
        W: AsyncWrite + Unpin + ?Sized,
    {
        let mut buf = vec![0u8; CHUNK_SIZE];
        loop {
            self.check_cancelled()?;
            let n = reader
                .read(&mut buf)
                .await
                .map_err(|e| TransferAbort::Error(format!("Read error: {e}")))?;
            if n == 0 {
                return Ok(());
            }
            self.check_cancelled()?;
            writer
                .write_all(&buf[..n])
                .await
                .map_err(|e| TransferAbort::Error(format!("Write error: {e}")))?;

            self.progress.bytes_transferred += n as u64;
            if self.last_emit.elapsed().as_millis() >= PROGRESS_EMIT_INTERVAL_MS {
                self.last_emit = Instant::now();
                self.progress.speed_bytes_per_sec =
                    compute_speed(self.progress.bytes_transferred, self.started);
                self.emit();
            }
        }
    }
}

fn compute_speed(bytes: u64, started: Instant) -> u64 {
    let secs = started.elapsed().as_secs_f64().max(0.05);
    (bytes as f64 / secs).round() as u64
}
