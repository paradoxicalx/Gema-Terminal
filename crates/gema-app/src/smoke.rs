//! CI smoke test: walks the real app through its screens and saves pictures.
//!
//! Built only with the `smoke-test` feature. It sends the messages that the
//! buttons send, so it does not test real clicks or typing.

use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::window::{self, Screenshot};
use iced::{Element, Subscription, Task, Theme};

use crate::state::{ActiveTab, GemaApp, Message, SettingsSection, VaultSection};

/// The shell has to work this text out, so the typed command does not contain it.
const TERMINAL_MARKER: &str = if cfg!(windows) {
    "GEMA_Windows_NT"
} else {
    "GEMA_42"
};

/// Narrow and wide letters, box lines and symbols, then the marker.
const TERMINAL_COMMAND: &str = if cfg!(windows) {
    "ver & echo iiiiiiii& echo MMMMMMMM& echo ┌──┐│ok│└──┘ ✓ → █& echo GEMA_%OS%\r"
} else {
    "uname -sm; echo iiiiiiii; echo MMMMMMMM; echo '┌──┐│ok│└──┘ ✓ → █'; echo GEMA_$((40+2))\r"
};

const SYSTEM_FONTS: &str = "Consolas, Menlo, Inconsolata, \"Ubuntu Mono\", monospace";

const POLL: Duration = Duration::from_millis(250);
const TERMINAL_POLLS: u32 = 120;
/// Time for the workflow to take a picture of the whole desktop.
const HOLD: Duration = Duration::from_secs(15);

struct Step {
    name: String,
    messages: Vec<Message>,
    /// Text that the terminal must show before the picture is taken.
    wait_for: Option<&'static str>,
}

impl Step {
    fn new(name: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            name: name
                .into()
                .to_lowercase()
                .replace(" & ", " ")
                .replace(' ', "-"),
            messages,
            wait_for: None,
        }
    }
}

fn steps() -> Vec<Step> {
    let vault = |section| {
        vec![
            Message::ActivateTab(ActiveTab::Vaults),
            Message::SelectSection(section),
        ]
    };
    let mut steps: Vec<Step> = VaultSection::ALL
        .into_iter()
        .map(|section| Step::new(format!("vault {}", section.label()), vault(section)))
        .collect();
    steps.push(Step::new(
        "sftp",
        vec![Message::ActivateTab(ActiveTab::Sftp)],
    ));
    steps.extend(SettingsSection::ALL.into_iter().map(|section| {
        Step::new(
            format!("settings {}", section.label()),
            vec![
                Message::ActivateTab(ActiveTab::Settings),
                Message::SelectSettingsSection(section),
            ],
        )
    }));
    steps.push(Step::new("terminal open", vec![Message::OpenNewLocalTab]));
    steps.push(Step {
        wait_for: Some(TERMINAL_MARKER),
        ..Step::new(
            "terminal output",
            vec![Message::InsertCommandInActivePane(TERMINAL_COMMAND.into())],
        )
    });
    steps.push(Step::new(
        "other theme terminal",
        vec![Message::ToggleTheme],
    ));
    steps.push(Step::new("other theme hosts", vault(VaultSection::Hosts)));
    // Fonts of the system instead of the bundled one, narrower than it where possible.
    steps.push(Step::new(
        "system font settings",
        vec![
            Message::SetTerminalFontPreset(SYSTEM_FONTS.into()),
            Message::ActivateTab(ActiveTab::Settings),
            Message::SelectSettingsSection(SettingsSection::Terminal),
        ],
    ));
    steps.push(Step::new(
        "system font terminal",
        vec![Message::OpenNewLocalTab],
    ));
    steps.push(Step {
        wait_for: Some(TERMINAL_MARKER),
        ..Step::new(
            "system font output",
            vec![Message::InsertCommandInActivePane(TERMINAL_COMMAND.into())],
        )
    });
    steps
}

/// Whether nearly every pixel has the same colour, as in a window that opened
/// but was never drawn.
fn is_blank(rgba: &[u8]) -> bool {
    let (pixels, _) = rgba.as_chunks::<4>();
    let different = pixels
        .iter()
        .filter(|pixel| Some(*pixel) != pixels.first())
        .count();
    // The corner pixel may itself be the odd one out, so check both ways.
    let few = |count: usize| count * 200 < pixels.len().max(1);
    few(different) || few(pixels.len() - different)
}

/// The folder for the pictures. Without a data folder of its own the test would
/// open the real vault, so both must be set.
fn picture_dir(data_dir: Option<PathBuf>, smoke_dir: Option<PathBuf>) -> Result<PathBuf, String> {
    let is_set = |dir: &PathBuf| !dir.to_string_lossy().trim().is_empty();
    data_dir
        .filter(is_set)
        .ok_or("set GEMA_DATA_DIR to an empty temporary folder")?;
    smoke_dir
        .filter(is_set)
        .ok_or_else(|| "set GEMA_SMOKE_DIR to the folder for the pictures".to_string())
}

fn save_png(path: &Path, picture: &Screenshot) -> Result<(), png::EncodingError> {
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(file, picture.size.width, picture.size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&picture.rgba)
}

fn fail(reason: &str) -> ! {
    eprintln!("SMOKE FAILED: {reason}");
    std::process::exit(1)
}

pub struct Smoke {
    app: GemaApp,
    pictures: PathBuf,
    remaining: std::vec::IntoIter<Step>,
}

#[derive(Debug, Clone)]
pub enum SmokeMessage {
    App(Box<Message>),
    NextStep,
    WaitForText {
        picture: String,
        text: &'static str,
        polls_left: u32,
    },
    TakePicture(String),
    Picture(String, Screenshot),
    Exit,
}

fn from_app(message: Message) -> SmokeMessage {
    SmokeMessage::App(Box::new(message))
}

fn after(delay: Duration, message: SmokeMessage) -> Task<SmokeMessage> {
    Task::perform(tokio::time::sleep(delay), move |()| message.clone())
}

impl Smoke {
    pub fn new() -> (Self, Task<SmokeMessage>) {
        env_logger::init();
        let dir = |name| std::env::var_os(name).map(PathBuf::from);
        let pictures = picture_dir(dir("GEMA_DATA_DIR"), dir("GEMA_SMOKE_DIR"))
            .unwrap_or_else(|reason| fail(&reason));

        let (app, start) = GemaApp::new();
        let smoke = Self {
            app,
            pictures,
            remaining: steps().into_iter(),
        };
        let first = after(Duration::from_secs(4), SmokeMessage::NextStep);
        (smoke, Task::batch([start.map(from_app), first]))
    }

    pub fn update(&mut self, message: SmokeMessage) -> Task<SmokeMessage> {
        match message {
            SmokeMessage::App(message) => self.app.update(*message).map(from_app),
            SmokeMessage::NextStep => self.next_step(),
            SmokeMessage::WaitForText {
                picture,
                text,
                polls_left,
            } => {
                if self.terminal_text().contains(text) {
                    return after(POLL, SmokeMessage::TakePicture(picture));
                }
                if polls_left == 0 {
                    fail(&format!(
                        "the terminal never showed {text:?}, only:\n{}",
                        self.terminal_text()
                    ));
                }
                let again = SmokeMessage::WaitForText {
                    picture,
                    text,
                    polls_left: polls_left - 1,
                };
                after(POLL, again)
            }
            SmokeMessage::TakePicture(name) => {
                let Some(id) = self.app.main_window_id else {
                    fail("the main window is gone");
                };
                window::screenshot(id)
                    .map(move |picture| SmokeMessage::Picture(name.clone(), picture))
            }
            SmokeMessage::Picture(name, picture) => {
                let path = self.pictures.join(format!("{name}.png"));
                if let Err(err) = save_png(&path, &picture) {
                    fail(&format!("could not save {name}: {err}"));
                }
                if is_blank(&picture.rgba) {
                    fail(&format!("{name} is blank"));
                }
                let (size, scale) = (picture.size, picture.scale_factor);
                eprintln!("SMOKE {name} {}x{} scale {scale}", size.width, size.height);
                Task::done(SmokeMessage::NextStep)
            }
            SmokeMessage::Exit => iced::exit(),
        }
    }

    fn next_step(&mut self) -> Task<SmokeMessage> {
        let Some(step) = self.remaining.next() else {
            if cfg!(any(windows, target_os = "macos")) {
                // For the picture of the desktop. An open dialog stops the app on
                // macOS, so another thread has to end it.
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_secs(4));
                    eprintln!("SMOKE DONE");
                    std::thread::sleep(HOLD);
                    std::process::exit(0);
                });
                return self.app.update(Message::ImportBrowseFile).map(from_app);
            }
            eprintln!("SMOKE DONE");
            return after(HOLD, SmokeMessage::Exit);
        };
        let opens_terminal = step
            .messages
            .iter()
            .any(|message| matches!(message, Message::OpenNewLocalTab));
        let next = match step.wait_for {
            Some(text) => SmokeMessage::WaitForText {
                picture: step.name,
                text,
                polls_left: TERMINAL_POLLS,
            },
            None => SmokeMessage::TakePicture(step.name),
        };
        // A shell needs longer to start than a screen needs to load.
        let delay = Duration::from_millis(if opens_terminal { 4_000 } else { 700 });
        let mut tasks: Vec<_> = step
            .messages
            .into_iter()
            .map(|message| self.app.update(message).map(from_app))
            .collect();
        tasks.push(after(delay, next));
        Task::batch(tasks)
    }

    fn terminal_text(&self) -> String {
        self.app
            .sessions
            .last()
            .and_then(|tab| tab.panes.get(tab.focused_pane))
            .map(|pane| pane.engine.visible_text())
            .unwrap_or_default()
    }

    pub fn view_window(&self, id: window::Id) -> Element<'_, SmokeMessage> {
        self.app.view_window(id).map(from_app)
    }

    pub fn title_for_window(&self, id: window::Id) -> String {
        self.app.title_for_window(id)
    }

    pub fn theme_for_window(&self, id: window::Id) -> Theme {
        self.app.theme_for_window(id)
    }

    pub fn subscription(&self) -> Subscription<SmokeMessage> {
        self.app.subscription().map(from_app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_window_that_was_never_drawn_is_blank() {
        let mut pixels = [19, 22, 34, 255].repeat(10_000);
        assert!(is_blank(&pixels));
        assert!(is_blank(&[]));
        // A stray pixel, such as a cursor, is still not a screen.
        pixels[..4].copy_from_slice(&[255; 4]);
        assert!(is_blank(&pixels));
        pixels[..4 * 1_000].fill(200);
        assert!(!is_blank(&pixels));
    }

    #[test]
    fn refuses_to_open_the_real_vault() {
        let dir = |name: &str| Some(PathBuf::from(name));
        assert!(picture_dir(None, dir("shots")).is_err());
        assert!(picture_dir(dir(""), dir("shots")).is_err());
        assert!(picture_dir(dir(" "), dir("shots")).is_err());
        assert!(picture_dir(dir("data"), None).is_err());
        assert_eq!(
            picture_dir(dir("data"), dir("shots")),
            Ok(PathBuf::from("shots"))
        );
    }

    #[test]
    fn every_picture_has_its_own_portable_name() {
        let steps = steps();
        let names: HashSet<_> = steps.iter().map(|step| step.name.as_str()).collect();
        assert_eq!(names.len(), steps.len());
        for name in names {
            let portable = |c: char| c.is_ascii_lowercase() || c == '-';
            assert!(name.chars().all(portable), "{name}");
        }
    }

    #[test]
    fn the_typed_command_does_not_contain_the_marker() {
        assert!(!TERMINAL_COMMAND.contains(TERMINAL_MARKER));
    }
}
