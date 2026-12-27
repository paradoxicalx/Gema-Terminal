//! Local PTY and non-SSH protocol session adapters.

pub mod serial;
pub mod telnet;

pub use serial::{
    list_serial_ports, SerialConfig, SerialDataBits, SerialFlowControl, SerialParity,
    SerialPortInfo, SerialSession, SerialStopBits,
};
pub use telnet::{TelnetConfig, TelnetProtocol, TelnetSession};

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use gema_core::{GemaError, SessionEvent, TermSize};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::mpsc;

const DEFAULT_CHANNEL_CAPACITY: usize = 256;
const READ_CHUNK_SIZE: usize = 16 * 1024;

/// Configuration for spawning a local pseudo-terminal session.
#[derive(Debug, Clone)]
pub struct LocalPtyConfig {
    /// Executable program to run. Defaults to `$SHELL` (or `/bin/sh` on Unix).
    pub program: Option<String>,
    /// Arguments passed to `program`.
    pub args: Vec<String>,
    /// Optional working directory for the child process.
    pub cwd: Option<PathBuf>,
    /// Extra environment variables to inject into the child environment.
    pub env: BTreeMap<String, String>,
    /// Initial terminal dimensions.
    pub size: TermSize,
    /// Bounded output channel capacity for backpressure control.
    pub channel_capacity: usize,
}

impl Default for LocalPtyConfig {
    fn default() -> Self {
        Self {
            program: None,
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            size: TermSize::default(),
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        }
    }
}

/// Active local PTY session backed by `portable-pty` and a bounded Tokio event channel.
pub struct LocalPtySession {
    /// Empty once the console of an ended Windows program is closed.
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    events_rx: Option<mpsc::Receiver<SessionEvent>>,
    reader_thread: Option<JoinHandle<()>>,
}

impl LocalPtySession {
    /// Spawns a local PTY child process and starts a bounded background reader thread.
    pub fn spawn(config: LocalPtyConfig) -> Result<Self, GemaError> {
        let capacity = config.channel_capacity.max(1);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: config.size.rows,
                cols: config.size.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| GemaError::Pty(format!("failed to open PTY: {err}")))?;

        let default_shell = config.program.is_none();
        let program = config.program.unwrap_or_else(default_shell_program);
        let mut cmd = CommandBuilder::new(program);
        // Terminals on macOS start login shells. People set up their PATH there,
        // and an app started from Finder has only that of the system.
        if default_shell && cfg!(target_os = "macos") {
            cmd.arg("-l");
        }
        cmd.args(&config.args);
        if let Some(cwd) = &config.cwd {
            cmd.cwd(cwd);
        }
        for (key, value) in &config.env {
            cmd.env(key, value);
        }
        if !config.env.contains_key("TERM") {
            cmd.env("TERM", "xterm-256color");
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| GemaError::Pty(format!("failed to spawn PTY child: {err}")))?;

        // Drop the slave handle in the parent immediately so master gets clean EOF on child exit.
        drop(pair.slave);

        let killer = child.clone_killer();
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| GemaError::Pty(format!("failed to clone PTY reader: {err}")))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| GemaError::Pty(format!("failed to take PTY writer: {err}")))?;

        let master = Arc::new(Mutex::new(Some(pair.master)));
        let writer = Arc::new(Mutex::new(Some(writer)));

        let mut wait_for_exit = move || match child.wait() {
            Ok(status) => i32::try_from(status.exit_code()).ok(),
            Err(err) => {
                tracing::debug!(error = %err, "failed waiting for PTY child exit");
                None
            }
        };
        // Windows keeps the output open after the program has ended. Closing the
        // console prints what is left and then ends the output.
        #[cfg(windows)]
        let wait_for_exit = {
            let master = Arc::clone(&master);
            let (code_tx, code_rx) = std::sync::mpsc::channel();
            std::thread::Builder::new()
                .name("gema-pty-wait".to_string())
                .spawn(move || {
                    let _ = code_tx.send(wait_for_exit());
                    let console = master.lock().map(|mut guard| guard.take());
                    drop(console);
                })
                .map_err(|err| GemaError::Pty(format!("failed to spawn PTY wait thread: {err}")))?;
            move || code_rx.recv().ok().flatten()
        };

        #[cfg(windows)]
        let (reply_to, mut cursor_query) = (Arc::clone(&writer), CursorQuery::default());

        #[cfg(unix)]
        let terminal = Arc::clone(&master);

        let (tx, rx) = mpsc::channel(capacity);
        let reader_thread = std::thread::Builder::new()
            .name("gema-pty-reader".to_string())
            .spawn(move || {
                let mut buf = vec![0u8; READ_CHUNK_SIZE];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            #[cfg(windows)]
                            if cursor_query.found_in(&buf[..n]) {
                                if let Ok(mut guard) = reply_to.lock() {
                                    if let Some(writer) = guard.as_mut() {
                                        let _ = writer.write_all(b"\x1b[1;1R");
                                        let _ = writer.flush();
                                    }
                                }
                            }
                            let sent = tx.blocking_send(SessionEvent::Output(buf[..n].to_vec()));
                            // Closing a Windows console waits until its output is
                            // read, so keep reading there.
                            #[cfg(unix)]
                            if sent.is_err() {
                                // On macOS a program cannot end while its output is
                                // unread, unless the terminal is closed.
                                let terminal = terminal.lock().map(|mut guard| guard.take());
                                drop((reader, terminal));
                                break;
                            }
                            #[cfg(windows)]
                            drop(sent);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        #[cfg(unix)]
                        Err(err) if err.raw_os_error() == Some(5) => {
                            // Linux returns EIO on the PTY master once the slave closes.
                            break;
                        }
                        Err(err) => {
                            tracing::debug!(error = %err, "PTY reader terminated with I/O error");
                            let _ = tx.blocking_send(SessionEvent::Error(err.to_string()));
                            break;
                        }
                    }
                }

                let exit_code = wait_for_exit();
                let _ = tx.blocking_send(SessionEvent::Exited(exit_code));
            })
            .map_err(|err| GemaError::Pty(format!("failed to spawn PTY reader thread: {err}")))?;

        Ok(Self {
            master,
            writer,
            killer: Mutex::new(killer),
            events_rx: Some(rx),
            reader_thread: Some(reader_thread),
        })
    }

    /// Writes input bytes to the PTY master.
    pub fn write(&self, data: &[u8]) -> Result<(), GemaError> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| GemaError::Pty("PTY writer lock poisoned".to_string()))?;
        let writer = guard.as_mut().ok_or(GemaError::ChannelClosed)?;
        writer
            .write_all(data)
            .map_err(|err| GemaError::Pty(format!("failed to write to PTY: {err}")))?;
        writer
            .flush()
            .map_err(|err| GemaError::Pty(format!("failed to flush PTY writer: {err}")))
    }

    /// Resizes the PTY window dimensions.
    pub fn resize(&self, size: TermSize) -> Result<(), GemaError> {
        let guard = self
            .master
            .lock()
            .map_err(|_| GemaError::Pty("PTY master lock poisoned".to_string()))?;
        guard
            .as_ref()
            .ok_or(GemaError::ChannelClosed)?
            .resize(PtySize {
                rows: size.rows,
                cols: size.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| GemaError::Pty(format!("failed to resize PTY: {err}")))
    }

    /// Receives the next session event asynchronously.
    pub async fn recv_event(&mut self) -> Option<SessionEvent> {
        match self.events_rx.as_mut() {
            Some(rx) => rx.recv().await,
            None => None,
        }
    }

    /// Takes ownership of the bounded event receiver so UI or session loops can poll it directly.
    pub fn take_receiver(&mut self) -> Option<mpsc::Receiver<SessionEvent>> {
        self.events_rx.take()
    }

    /// Terminates the child process if still running and joins the background reader thread.
    pub fn close(mut self) {
        if let Ok(mut guard) = self.writer.lock() {
            guard.take();
        }
        if let Ok(mut killer) = self.killer.lock() {
            let _ = killer.kill();
        }
        drop(self.events_rx.take());
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LocalPtySession {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.writer.lock() {
            guard.take();
        }
        if let Ok(mut killer) = self.killer.lock() {
            let _ = killer.kill();
        }
        drop(self.events_rx.take());
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

/// Finds the question for the cursor position that a Windows console asks when it
/// starts. It prints nothing until it gets an answer. Later questions come from
/// programs, and the console answers those itself.
#[cfg(any(windows, test))]
#[derive(Default)]
struct CursorQuery {
    done: bool,
    /// The end of the previous chunk, in case the question is cut in two.
    tail: Vec<u8>,
}

#[cfg(any(windows, test))]
impl CursorQuery {
    const QUERY: &'static [u8] = b"\x1b[6n";

    /// `true` once, for the chunk that completes the question.
    fn found_in(&mut self, chunk: &[u8]) -> bool {
        if self.done {
            return false;
        }
        self.tail.extend_from_slice(chunk);
        self.done = self
            .tail
            .windows(Self::QUERY.len())
            .any(|bytes| bytes == Self::QUERY);
        let keep = self.tail.len().saturating_sub(Self::QUERY.len() - 1);
        self.tail.drain(..keep);
        self.done
    }
}

/// Shell that a local session starts when no program is given.
pub fn default_shell_program() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/sh".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gema_term::TerminalEngine;
    use tokio::time::{timeout, Duration};

    /// Runs `script` in the plain system shell, or opens it when there is none.
    fn shell(script: Option<&str>) -> LocalPtyConfig {
        let (program, flags): (_, &[&str]) = if cfg!(windows) {
            ("cmd.exe", &["/D", "/C"])
        } else {
            ("/bin/sh", &["-c"])
        };
        let args = script.map_or_else(Vec::new, |script| {
            flags
                .iter()
                .copied()
                .chain([script])
                .map(String::from)
                .collect()
        });
        LocalPtyConfig {
            program: Some(program.to_string()),
            args,
            ..LocalPtyConfig::default()
        }
    }

    /// Feeds everything the session prints to a terminal until it ends. Windows
    /// redraws output, so only the resulting screen can be compared.
    async fn run_to_exit(mut session: LocalPtySession, size: TermSize) -> (String, Option<i32>) {
        let mut engine = TerminalEngine::new(size, 1000);
        loop {
            let event = timeout(Duration::from_secs(10), session.recv_event())
                .await
                .unwrap_or_else(|_| panic!("no exit; screen:\n{}", engine.visible_text()))
                .expect("the exit should be reported before the channel closes");
            match event {
                SessionEvent::Output(bytes) => engine.feed(&bytes),
                SessionEvent::Exited(code) => return (engine.visible_text(), code),
                SessionEvent::Error(err) => panic!("unexpected PTY error: {err}"),
                SessionEvent::TitleChanged(_) => {}
            }
        }
    }

    #[test]
    fn the_console_question_is_answered_once() {
        let mut query = CursorQuery::default();
        assert!(!query.found_in(b"\x1b[?25l\x1b["));
        assert!(!query.found_in(b"6"));
        assert!(query.found_in(b"n rest"));
        assert!(!query.found_in(b"\x1b[6n"));
    }

    #[tokio::test]
    async fn executes_command_and_emits_output_and_exit_code() {
        let session = LocalPtySession::spawn(shell(Some("echo hello-gema"))).expect("spawn");
        let (screen, code) = run_to_exit(session, TermSize::default()).await;
        assert!(
            screen.contains("hello-gema"),
            "unexpected screen:\n{screen}"
        );
        assert_eq!(code, Some(0));
    }

    #[test]
    fn closing_during_heavy_output_does_not_hang() {
        let script = if cfg!(windows) {
            "for /L %i in (1,0,2) do @echo %i"
        } else {
            "while :; do echo flood; done"
        };
        let mut session = LocalPtySession::spawn(LocalPtyConfig {
            channel_capacity: 1,
            ..shell(Some(script))
        })
        .expect("spawn");
        let events = session.events_rx.as_mut().expect("receiver");
        assert!(events.blocking_recv().is_some());

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            session.close();
            let _ = tx.send(());
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(()));
    }

    #[test]
    fn a_missing_program_is_an_error_and_not_a_hang() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let config = LocalPtyConfig {
                program: Some("gema-no-such-program".to_string()),
                ..LocalPtyConfig::default()
            };
            let _ = tx.send(LocalPtySession::spawn(config).is_err());
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true));
    }

    #[tokio::test]
    async fn interactive_shell_roundtrip_and_resize() {
        let session = LocalPtySession::spawn(shell(None)).expect("spawn");
        let size = TermSize::new(100, 32).expect("valid term size");
        session.resize(size).expect("resize should succeed");
        let input: &[u8] = if cfg!(windows) {
            b"echo ping-42\r\nexit\r\n"
        } else {
            b"echo ping-42\nexit\n"
        };
        session.write(input).expect("write should succeed");

        let (screen, code) = run_to_exit(session, size).await;
        assert!(screen.contains("ping-42"), "missing echo output:\n{screen}");
        assert_eq!(code, Some(0));
    }

    #[tokio::test]
    async fn flood_backpressure_feeds_terminal_engine_cleanly() {
        let script = if cfg!(windows) {
            "for /L %i in (1,1,15000) do @echo %i"
        } else {
            "seq 1 15000"
        };
        let session = LocalPtySession::spawn(LocalPtyConfig {
            channel_capacity: 16,
            ..shell(Some(script))
        })
        .expect("spawn");
        let (screen, code) = run_to_exit(session, TermSize::default()).await;
        assert!(screen.contains("15000"), "missing last line:\n{screen}");
        assert_eq!(code, Some(0));
    }
}
