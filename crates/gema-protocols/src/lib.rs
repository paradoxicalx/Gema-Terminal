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
use std::sync::Mutex;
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
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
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

        let program = config.program.unwrap_or_else(default_shell_program);
        let mut cmd = CommandBuilder::new(program);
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

        let (tx, rx) = mpsc::channel(capacity);
        let reader_thread = std::thread::Builder::new()
            .name("gema-pty-reader".to_string())
            .spawn(move || {
                let mut buf = vec![0u8; READ_CHUNK_SIZE];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tx
                                .blocking_send(SessionEvent::Output(buf[..n].to_vec()))
                                .is_err()
                            {
                                break;
                            }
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

                let exit_code = match child.wait() {
                    Ok(status) => i32::try_from(status.exit_code()).ok(),
                    Err(err) => {
                        tracing::debug!(error = %err, "failed waiting for PTY child exit");
                        None
                    }
                };
                let _ = tx.blocking_send(SessionEvent::Exited(exit_code));
            })
            .map_err(|err| GemaError::Pty(format!("failed to spawn PTY reader thread: {err}")))?;

        Ok(Self {
            master: Mutex::new(pair.master),
            writer: Mutex::new(Some(writer)),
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

fn default_shell_program() -> String {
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

    #[tokio::test]
    async fn executes_command_and_emits_output_and_exit_code() {
        let mut session = LocalPtySession::spawn(LocalPtyConfig {
            program: Some("/bin/sh".to_string()),
            args: vec!["-c".to_string(), "printf 'hello-gema\\n'".to_string()],
            ..LocalPtyConfig::default()
        })
        .expect("spawning /bin/sh should succeed");

        let mut output = Vec::new();
        let mut exit_code = None;

        while let Some(event) = timeout(Duration::from_secs(5), session.recv_event())
            .await
            .expect("PTY event should arrive before timeout")
        {
            match event {
                SessionEvent::Output(bytes) => output.extend_from_slice(&bytes),
                SessionEvent::Exited(code) => {
                    exit_code = code;
                    break;
                }
                SessionEvent::Error(err) => panic!("unexpected PTY error: {err}"),
                SessionEvent::TitleChanged(_) => {}
            }
        }

        let text = String::from_utf8_lossy(&output);
        assert!(text.contains("hello-gema"), "unexpected output: {text:?}");
        assert_eq!(exit_code, Some(0));
    }

    #[tokio::test]
    async fn interactive_shell_roundtrip_and_resize() {
        let mut session = LocalPtySession::spawn(LocalPtyConfig {
            program: Some("/bin/sh".to_string()),
            ..LocalPtyConfig::default()
        })
        .expect("spawning interactive /bin/sh should succeed");

        session
            .resize(TermSize::new(100, 32).expect("valid term size"))
            .expect("resize should succeed");
        session
            .write(b"echo ping-42\nexit\n")
            .expect("writing to PTY should succeed");

        let mut output = Vec::new();
        let mut exit_code = None;

        while let Some(event) = timeout(Duration::from_secs(5), session.recv_event())
            .await
            .expect("interactive PTY should finish before timeout")
        {
            match event {
                SessionEvent::Output(bytes) => output.extend_from_slice(&bytes),
                SessionEvent::Exited(code) => {
                    exit_code = code;
                    break;
                }
                SessionEvent::Error(err) => panic!("unexpected PTY error: {err}"),
                SessionEvent::TitleChanged(_) => {}
            }
        }

        let text = String::from_utf8_lossy(&output);
        assert!(text.contains("ping-42"), "missing echo output: {text:?}");
        assert_eq!(exit_code, Some(0));
    }

    #[tokio::test]
    async fn flood_backpressure_feeds_terminal_engine_cleanly() {
        let mut session = LocalPtySession::spawn(LocalPtyConfig {
            program: Some("/bin/sh".to_string()),
            args: vec!["-c".to_string(), "seq 1 15000".to_string()],
            channel_capacity: 16,
            ..LocalPtyConfig::default()
        })
        .expect("spawning flood test should succeed");

        let mut engine = TerminalEngine::new(TermSize::new(80, 24).expect("valid size"), 1000);
        let mut exit_code = None;

        while let Some(event) = timeout(Duration::from_secs(10), session.recv_event())
            .await
            .expect("flood PTY should finish before timeout")
        {
            match event {
                SessionEvent::Output(bytes) => engine.feed(&bytes),
                SessionEvent::Exited(code) => {
                    exit_code = code;
                    break;
                }
                SessionEvent::Error(err) => panic!("unexpected PTY error: {err}"),
                SessionEvent::TitleChanged(_) => {}
            }
        }

        let visible = engine.visible_text();
        assert!(
            visible.contains("15000"),
            "expected final flood line 15000 in visible terminal:\n{visible}"
        );
        assert_eq!(exit_code, Some(0));
    }
}
