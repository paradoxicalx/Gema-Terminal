//! Tells the user when a long command ended in a terminal that is not in view.
//!
//! Shells do not report the end of a command. It is seen by the prompt: the text before
//! the cursor when the user starts to type. The same kind of prompt with nothing behind
//! it means that the command is done.

use std::time::{Duration, Instant};

use gema_term::TerminalSnapshot;
use iced::{window, Task};

use crate::state::{ActiveTab, GemaApp, Message, SessionTab, ToastTone};

/// Shorter commands are not worth an interruption.
const LONG: Duration = Duration::from_secs(10);

const PROMPT_ENDS: [char; 9] = ['$', '#', '%', '>', '❯', '➜', 'λ', '»', '›'];

#[derive(Debug, Default)]
pub struct CommandWatch {
    /// The text before the cursor when the user began to type a line.
    line_start: Option<String>,
    typed: String,
    running: Option<Running>,
}

#[derive(Debug)]
struct Running {
    prompt: String,
    program: String,
    since: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub program: String,
    pub after: Duration,
}

impl CommandWatch {
    /// Call before the input is sent.
    pub fn typed(&mut self, screen: &TerminalSnapshot, input: &[u8], now: Instant) {
        if screen.is_alt_screen {
            self.line_start = None;
            return;
        }
        let line = line_before_cursor(screen);
        let start = self.line_start.get_or_insert_with(|| {
            self.typed.clear();
            line.clone()
        });
        let enter = input.iter().position(|byte| matches!(byte, b'\r' | b'\n'));
        let text = String::from_utf8_lossy(&input[..enter.unwrap_or(input.len())]);
        if !text.contains('\x1b') {
            self.typed
                .extend(text.chars().filter(|ch| !ch.is_control()).take(200));
        }
        if enter.is_none() {
            return;
        }

        let prompt = std::mem::take(start);
        self.line_start = None;
        // An answer to a question, such as a password, and not a new command.
        if !looks_like_prompt(&prompt) {
            return;
        }
        let shown = line.strip_prefix(prompt.as_str()).unwrap_or_default();
        let shown = shown.trim();
        let typed = self.typed.trim();
        if shown.is_empty() && typed.is_empty() {
            self.running = None;
            return;
        }
        // Input that the screen does not show may be secret, so it is never named.
        let is_shown = typed.len() <= shown.len() || !typed.starts_with(shown);
        self.running = Some(Running {
            prompt,
            program: program_of(shown)
                .filter(|_| is_shown)
                .unwrap_or_else(|| "A command".to_string()),
            since: now,
        });
    }

    /// Call after output was shown.
    pub fn finished(&mut self, screen: &TerminalSnapshot, now: Instant) -> Option<Finished> {
        let running = self.running.as_ref()?;
        let after = now.saturating_duration_since(running.since);
        if after < LONG || screen.is_alt_screen {
            return None;
        }
        if !same_prompt(&running.prompt, &line_before_cursor(screen)) {
            return None;
        }
        let program = self.running.take()?.program;
        Some(Finished { program, after })
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

fn line_before_cursor(screen: &TerminalSnapshot) -> String {
    let wraps = |row: usize| screen.wrapped.get(row).copied().unwrap_or(false);
    let row = screen.cursor.row;
    let first = row - (0..row).rev().take_while(|above| wraps(*above)).count();
    let mut line = String::new();
    for (index, cells) in screen.rows.iter().enumerate().take(row + 1).skip(first) {
        let end = if index == row {
            screen.cursor.col
        } else {
            cells.len()
        };
        line.extend(
            cells
                .iter()
                .take(end)
                .filter(|cell| !cell.wide_char_spacer)
                .map(|cell| cell.ch),
        );
    }
    line
}

fn looks_like_prompt(line: &str) -> bool {
    line.trim_end().ends_with(PROMPT_ENDS)
}

/// A prompt may show another folder than before, but it starts and ends alike.
fn same_prompt(before: &str, now: &str) -> bool {
    let (before, now) = (before.trim_end(), now.trim_end());
    let start = |line: &str| line.chars().take(3).collect::<String>();
    looks_like_prompt(before)
        && before.chars().last() == now.chars().last()
        && start(before) == start(now)
}

/// Only the name: the rest of a command can hold passwords, and the message may be
/// readable on a locked screen. Lines that begin with anything but a plain word, such as
/// `TOKEN='a b' make`, have no name, because only the shell knows where it starts.
fn program_of(command: &str) -> Option<String> {
    let word = command
        .split_whitespace()
        .find(|word| !matches!(*word, "sudo" | "time" | "nohup"))?;
    let plain = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '+' | '/');
    let name = word.rsplit('/').next()?;
    let is_plain = word.chars().all(plain) && !name.is_empty() && !name.starts_with('-');
    (is_plain && name.len() <= 30).then(|| name.to_string())
}

fn in_words(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

impl GemaApp {
    /// Whether the user can see this tab now.
    fn is_in_view(&self, tab: &SessionTab) -> bool {
        match tab.owner_window {
            Some(window) => {
                self.focused_window == Some(window)
                    && self
                        .detached_windows
                        .iter()
                        .any(|w| w.window_id == window && w.active_session_id == tab.id)
            }
            None => {
                self.focused_window.is_some()
                    && self.focused_window == self.main_window_id
                    && self.active_tab == ActiveTab::Session(tab.id)
            }
        }
    }

    pub(crate) fn watch_commands(
        &mut self,
        tab_id: u64,
        pane_id: u64,
        now: Instant,
    ) -> Task<Message> {
        let mut finished = None;
        self.update_pane_session(tab_id, pane_id, |pane| {
            finished = pane.command_watch.finished(&pane.snapshot, now);
        });
        let tab = self
            .sessions
            .iter()
            .find(|tab| tab.panes.iter().any(|(_, pane)| pane.id == pane_id));
        let (Some(finished), Some(tab)) = (finished, tab) else {
            return Task::none();
        };
        if !self.settings.notify_commands || self.is_in_view(tab) {
            return Task::none();
        }
        let message = format!(
            "{} finished in {} after {}",
            finished.program,
            tab.title,
            in_words(finished.after)
        );
        let window = tab.owner_window.or(self.main_window_id);
        self.set_toast(ToastTone::Info, message.clone());
        if self.focused_window.is_some() {
            return Task::none();
        }
        // Gema is in the background.
        std::thread::spawn(move || show_on_desktop(&message));
        window.map_or_else(Task::none, |id| {
            window::request_user_attention(id, Some(window::UserAttention::Informational))
        })
    }
}

/// Best effort: a desktop without notifications still has the message in the window.
#[cfg(all(target_os = "linux", not(test)))]
fn show_on_desktop(message: &str) {
    use std::collections::HashMap;
    use zbus::zvariant::Value;

    // Some desktops read the text as HTML.
    let message = message.replace('&', "&amp;").replace('<', "&lt;");
    let shown = zbus::blocking::Connection::session().and_then(|bus| {
        bus.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "Gema Terminal",
                0_u32,
                "gema-terminal",
                "Gema Terminal",
                message.as_str(),
                Vec::<&str>::new(),
                HashMap::<&str, Value<'_>>::new(),
                -1_i32,
            ),
        )
    });
    if let Err(err) = shown {
        tracing::debug!(error = %err, "no desktop notification");
    }
}

#[cfg(all(target_os = "macos", not(test)))]
fn show_on_desktop(message: &str) {
    // The text is an argument, never a part of the script.
    let _ = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"Gema Terminal\"",
            "-e",
            "end run",
            "--",
            message,
        ])
        .output();
}

/// Windows shows the blinking button in the task bar.
#[cfg(any(test, not(any(target_os = "linux", target_os = "macos"))))]
fn show_on_desktop(_message: &str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use gema_core::TermSize;
    use gema_term::TerminalEngine;

    struct Shell {
        engine: TerminalEngine,
        watch: CommandWatch,
        now: Instant,
    }

    impl Shell {
        fn new(prompt: &str) -> Self {
            let mut engine = TerminalEngine::new(TermSize::new(60, 10).expect("size"), 100);
            engine.feed(prompt.as_bytes());
            Self {
                engine,
                watch: CommandWatch::default(),
                now: Instant::now(),
            }
        }

        /// Types letter by letter, as the shell shows it.
        fn enter(&mut self, line: &str) {
            for ch in line.chars() {
                let input = ch.to_string();
                self.watch
                    .typed(&self.engine.snapshot(), input.as_bytes(), self.now);
                self.engine.feed(input.as_bytes());
            }
            self.watch.typed(&self.engine.snapshot(), b"\r", self.now);
            self.engine.feed(b"\r\n");
        }

        fn output(&mut self, after: u64, text: &str) -> Option<String> {
            self.now += Duration::from_secs(after);
            self.engine.feed(text.as_bytes());
            self.watch
                .finished(&self.engine.snapshot(), self.now)
                .map(|finished| finished.program)
        }
    }

    #[test]
    fn a_long_command_is_reported_once() {
        let mut shell = Shell::new("me@web:~$ ");
        shell.enter("sudo make -j8 TOKEN=secret");
        assert_eq!(shell.output(20, "building\r\n"), None);
        assert_eq!(shell.output(20, "50 %\r\n"), None);
        assert_eq!(shell.output(20, "me@web:~/src$ ").as_deref(), Some("make"));
        assert_eq!(shell.output(20, ""), None);
    }

    #[test]
    fn short_commands_and_full_screen_programs_are_quiet() {
        let mut shell = Shell::new("$ ");
        shell.enter("ls");
        assert_eq!(shell.output(2, "a b\r\n$ "), None);
        shell.enter("vim x");
        assert_eq!(shell.output(60, "\x1b[?1049h$ "), None);
    }

    #[test]
    fn an_answer_to_the_program_does_not_end_the_watch() {
        let mut shell = Shell::new("me@web:~$ ");
        shell.enter("sudo apt upgrade");
        assert_eq!(shell.output(1, "[sudo] password for me: "), None);
        shell.enter("hunter2");
        assert_eq!(
            shell.output(30, "done\r\nme@web:~$ ").as_deref(),
            Some("apt")
        );
    }

    #[test]
    fn a_command_on_another_server_is_watched_too() {
        let mut shell = Shell::new("me@home:~$ ");
        shell.enter("ssh db");
        assert_eq!(shell.output(1, "root@db:~# "), None);
        shell.enter("pg_dump all");
        assert_eq!(shell.output(90, "root@db:~# ").as_deref(), Some("pg_dump"));
    }

    #[test]
    fn a_command_from_the_history_and_a_late_echo_are_named() {
        let mut shell = Shell::new("$ ");
        shell
            .watch
            .typed(&shell.engine.snapshot(), b"\x1b[A", shell.now);
        shell.engine.feed(b"./deploy.sh prod");
        shell.enter("");
        assert_eq!(shell.output(20, "$ ").as_deref(), Some("deploy.sh"));

        for input in [&b"ma"[..], b"ke", b"\r"] {
            shell
                .watch
                .typed(&shell.engine.snapshot(), input, shell.now);
        }
        shell.engine.feed(b"make\r\n");
        assert_eq!(shell.output(20, "$ ").as_deref(), Some("A command"));
    }

    #[test]
    fn secrets_are_never_named() {
        // A question that looks like a prompt does not show what is typed.
        let mut shell = Shell::new("PIN> ");
        shell
            .watch
            .typed(&shell.engine.snapshot(), b"hunter2\r", shell.now);
        assert_eq!(shell.output(20, "\r\nPIN> ").as_deref(), Some("A command"));

        let mut shell = Shell::new("Password: ");
        shell
            .watch
            .typed(&shell.engine.snapshot(), b"hunter2\r", shell.now);
        assert_eq!(shell.output(20, "\r\nPassword: "), None);

        for line in [
            "TOKEN='my secret' make",
            "TOKEN=secret make",
            "sudo -u secret make",
            "\"my secret\"",
            "$(secret)",
        ] {
            assert_eq!(program_of(line), None, "{line}");
        }
        assert_eq!(
            program_of("sudo /usr/bin/make -j8 X=1").as_deref(),
            Some("make")
        );
    }

    #[test]
    fn times_are_short() {
        let text = |seconds| in_words(Duration::from_secs(seconds));
        assert_eq!(text(12), "12 s");
        assert_eq!(text(125), "2 min 5 s");
        assert_eq!(text(7_500), "2 h 5 min");
    }

    #[test]
    fn only_a_terminal_out_of_view_sends_a_message() {
        let mut app = crate::state::tests::test_app();
        let window = window::Id::unique();
        app.main_window_id = Some(window);
        app.sessions
            .push(crate::open_tabs::tests::idle_tab(7, "build"));
        let pane_id = 7;
        let run = |app: &mut GemaApp, focused, active| {
            app.toasts.clear();
            app.focused_window = focused;
            app.active_tab = active;
            let now = Instant::now();
            app.update_pane_session(7, pane_id, |pane| {
                let watch = &mut pane.command_watch;
                pane.engine.feed(b"\r\n$ ");
                watch.typed(&pane.engine.snapshot(), b"make", now);
                pane.engine.feed(b"make");
                watch.typed(&pane.engine.snapshot(), b"\r", now);
                pane.engine.feed(b"\r\n$ ");
                pane.snapshot = pane.engine.snapshot();
            });
            let _ = app.watch_commands(7, pane_id, now + Duration::from_secs(60));
            app.toasts.last().map(|toast| toast.text.clone())
        };
        let message = Some("make finished in build after 1 min 0 s".to_string());
        assert_eq!(run(&mut app, Some(window), ActiveTab::Session(7)), None);
        assert_eq!(run(&mut app, Some(window), ActiveTab::Vaults), message);
        assert_eq!(run(&mut app, None, ActiveTab::Session(7)), message);
        app.settings.notify_commands = false;
        assert_eq!(run(&mut app, None, ActiveTab::Vaults), None);
    }
}
