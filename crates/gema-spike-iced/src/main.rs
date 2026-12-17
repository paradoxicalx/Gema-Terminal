//! Phase 0 Iced desktop spike aligned 1:1 with Lintas Terminal's layout and visual tokens.

mod icons;
mod input;
mod terminal_view;
mod theme;

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gema_core::{SessionEvent, TermSize};
use gema_protocols::{LocalPtyConfig, LocalPtySession};
use gema_term::{TerminalEngine, TerminalSnapshot};
use iced::futures::sink::SinkExt;
use iced::futures::Stream;
use iced::stream;
use iced::widget::canvas::Cache;
use iced::widget::pane_grid::{self, Axis, PaneGrid};
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, space, text, text_input, Column, Row,
};
use iced::window;
use iced::{
    clipboard, font, Alignment, Background, Border, Color, Element, Font, Length, Size,
    Subscription, Task, Theme,
};
use tokio::sync::{mpsc, Mutex};

use crate::terminal_view::{TerminalCanvas, TerminalMessage};
use crate::theme::{Palette, ThemeMode, TERMINAL_BG};

const TITLEBAR_HEIGHT: f32 = 42.0;
const SIDEBAR_WIDTH: f32 = 212.0;
const HOST_DRAWER_WIDTH: f32 = 380.0;
const TERMINAL_DRAWER_WIDTH: f32 = 320.0;
const SCROLLBACK_LINES: usize = 10_000;

const FONT_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

const FONT_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};

fn main() -> iced::Result {
    iced::application(GemaApp::new, GemaApp::update, GemaApp::view)
        .title(GemaApp::title)
        .subscription(GemaApp::subscription)
        .theme(GemaApp::theme)
        .window(window::Settings {
            size: Size::new(1280.0, 820.0),
            decorations: false,
            ..window::Settings::default()
        })
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaultSection {
    Hosts,
    Keychain,
    PortForwarding,
    Snippets,
    Notes,
    KnownHosts,
    Logs,
    Hermes,
}

impl VaultSection {
    const ALL: [Self; 8] = [
        Self::Hosts,
        Self::Keychain,
        Self::PortForwarding,
        Self::Snippets,
        Self::Notes,
        Self::KnownHosts,
        Self::Logs,
        Self::Hermes,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Hosts => "Hosts",
            Self::Keychain => "Keychain",
            Self::PortForwarding => "Port Forwarding",
            Self::Snippets => "Snippets",
            Self::Notes => "Notes",
            Self::KnownHosts => "Known Hosts",
            Self::Logs => "Logs",
            Self::Hermes => "Hermes Agent",
        }
    }

    fn icon_bytes(self) -> &'static [u8] {
        match self {
            Self::Hosts => icons::SERVER,
            Self::Keychain => icons::KEY,
            Self::PortForwarding => icons::ARROWS_LR,
            Self::Snippets => icons::BRACES,
            Self::Notes => icons::NOTEBOOK,
            Self::KnownHosts => icons::FINGERPRINT,
            Self::Logs => icons::HISTORY,
            Self::Hermes => icons::BOT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Vaults,
    Sftp,
    Session(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostsViewMode {
    Grid,
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostsSortMode {
    Az,
    Recent,
}

#[derive(Debug, Clone)]
struct SampleGroup {
    name: String,
    host_count: usize,
}

#[derive(Debug, Clone)]
struct SampleHost {
    id: u64,
    label: String,
    address: String,
    port: String,
    username: String,
    tags: String,
    badge_color: Color,
}

#[derive(Debug, Clone)]
struct HostEditorDraft {
    editing_id: Option<u64>,
    label: String,
    address: String,
    port: String,
    username: String,
    tags: String,
}

#[derive(Debug, Clone)]
enum Message {
    DragWindow,
    MinimizeWindow,
    MaximizeWindow,
    CloseWindow,
    ActivateTab(ActiveTab),
    OpenNewLocalTab,
    OpenHostTerminal(u64),
    CloseSessionTab(u64),
    SelectSection(VaultSection),
    ToggleTheme,
    ToggleTerminalDrawer,
    SearchChanged(String),
    QuickConnectSubmit,
    ToggleHostsView,
    ToggleHostsSort,
    OpenNewHostDrawer,
    OpenEditHostDrawer(u64),
    CloseHostDrawer,
    DraftLabelChanged(String),
    DraftAddressChanged(String),
    DraftPortChanged(String),
    DraftUsernameChanged(String),
    DraftTagsChanged(String),
    SaveHostDraft,
    SplitActiveSession(Axis),
    CloseActivePane,
    AdjustFontSize(f32),
    PaneClicked(u64, pane_grid::Pane),
    PaneDragged(u64, pane_grid::DragEvent),
    PaneResized(u64, pane_grid::ResizeEvent),
    Terminal(u64, TerminalMessage),
    PtyEvent(u64, u64, SessionEvent),
    ClipboardRead(u64, pane_grid::Pane, Option<String>),
}

#[derive(Clone)]
struct PtyStreamKey {
    tab_id: u64,
    pane_id: u64,
    receiver: Arc<Mutex<Option<mpsc::Receiver<SessionEvent>>>>,
}

impl Hash for PtyStreamKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tab_id.hash(state);
        self.pane_id.hash(state);
    }
}

struct PaneSession {
    id: u64,
    title: String,
    engine: TerminalEngine,
    snapshot: TerminalSnapshot,
    pty: Option<Arc<LocalPtySession>>,
    receiver: Arc<Mutex<Option<mpsc::Receiver<SessionEvent>>>>,
    cache: Cache,
    last_size: TermSize,
    exited: bool,
}

impl PaneSession {
    fn spawn(id: u64, title: impl Into<String>, banner: Option<&str>) -> Self {
        let initial_size = TermSize::default();
        let mut engine = TerminalEngine::new(initial_size, SCROLLBACK_LINES);
        if let Some(msg) = banner {
            engine.feed(format!("{msg}\r\n").as_bytes());
        }

        let (pty, receiver) = match LocalPtySession::spawn(LocalPtyConfig {
            size: initial_size,
            ..LocalPtyConfig::default()
        }) {
            Ok(mut session) => {
                let rx = session.take_receiver();
                (Some(Arc::new(session)), Arc::new(Mutex::new(rx)))
            }
            Err(err) => {
                engine.feed(format!("Failed to spawn local shell: {err}\r\n").as_bytes());
                (None, Arc::new(Mutex::new(None)))
            }
        };

        let snapshot = engine.snapshot();
        Self {
            id,
            title: title.into(),
            engine,
            snapshot,
            pty,
            receiver,
            cache: Cache::default(),
            last_size: initial_size,
            exited: false,
        }
    }

    fn refresh_snapshot(&mut self) {
        self.snapshot = self.engine.snapshot();
        self.cache.clear();
    }
}

struct SessionTab {
    id: u64,
    title: String,
    panes: pane_grid::State<PaneSession>,
    focused_pane: pane_grid::Pane,
}

struct GemaApp {
    theme_mode: ThemeMode,
    active_tab: ActiveTab,
    active_section: VaultSection,
    session_tabs: Vec<SessionTab>,
    next_tab_id: u64,
    next_pane_id: u64,
    next_host_id: u64,
    terminal_drawer_open: bool,
    terminal_font_size: f32,
    search_query: String,
    hosts_view: HostsViewMode,
    hosts_sort: HostsSortMode,
    groups: Vec<SampleGroup>,
    hosts: Vec<SampleHost>,
    host_editor: Option<HostEditorDraft>,
}

impl GemaApp {
    fn new() -> (Self, Task<Message>) {
        let dark = Palette::dark();
        let groups = vec![
            SampleGroup {
                name: "Production".to_string(),
                host_count: 4,
            },
            SampleGroup {
                name: "Staging".to_string(),
                host_count: 7,
            },
            SampleGroup {
                name: "Core Infra".to_string(),
                host_count: 12,
            },
            SampleGroup {
                name: "Edge Nodes".to_string(),
                host_count: 1,
            },
        ];

        let hosts = vec![
            SampleHost {
                id: 1,
                label: "10.0.140.1".to_string(),
                address: "10.0.140.1".to_string(),
                port: "22".to_string(),
                username: "root".to_string(),
                tags: "".to_string(),
                badge_color: dark.badge_navy,
            },
            SampleHost {
                id: 2,
                label: "prod-api-01".to_string(),
                address: "10.0.1.12".to_string(),
                port: "22".to_string(),
                username: "deploy".to_string(),
                tags: "prod".to_string(),
                badge_color: dark.badge_navy,
            },
            SampleHost {
                id: 3,
                label: "staging-web".to_string(),
                address: "192.168.10.24".to_string(),
                port: "2222".to_string(),
                username: "ubuntu".to_string(),
                tags: "staging".to_string(),
                badge_color: dark.badge_navy,
            },
        ];

        (
            Self {
                theme_mode: ThemeMode::Dark,
                active_tab: ActiveTab::Vaults,
                active_section: VaultSection::Hosts,
                session_tabs: Vec::new(),
                next_tab_id: 1,
                next_pane_id: 1,
                next_host_id: 4,
                terminal_drawer_open: false,
                terminal_font_size: 14.0,
                search_query: String::new(),
                hosts_view: HostsViewMode::Grid,
                hosts_sort: HostsSortMode::Az,
                groups,
                hosts,
                host_editor: None,
            },
            Task::none(),
        )
    }

    fn palette(&self) -> Palette {
        Palette::for_mode(self.theme_mode)
    }

    fn title(&self) -> String {
        match self.active_tab {
            ActiveTab::Vaults => format!("Gema Terminal — {}", self.active_section.label()),
            ActiveTab::Sftp => "Gema Terminal — SFTP".to_string(),
            ActiveTab::Session(tab_id) => self
                .session_tabs
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| format!("{} — Gema Terminal", t.title))
                .unwrap_or_else(|| "Gema Terminal".to_string()),
        }
    }

    fn theme(&self) -> Theme {
        match self.theme_mode {
            ThemeMode::Dark => Theme::Dark,
            ThemeMode::Light => Theme::Light,
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let streams = self.session_tabs.iter().flat_map(|tab| {
            let tab_id = tab.id;
            tab.panes.iter().map(move |(_, session)| {
                let key = PtyStreamKey {
                    tab_id,
                    pane_id: session.id,
                    receiver: Arc::clone(&session.receiver),
                };
                Subscription::run_with(key, pty_event_stream)
            })
        });
        Subscription::batch(streams)
    }

    fn spawn_session_tab(&mut self, title: String, banner: Option<&str>) {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let pane_session = PaneSession::spawn(pane_id, title.clone(), banner);
        let (panes, focused_pane) = pane_grid::State::new(pane_session);
        self.session_tabs.push(SessionTab {
            id: tab_id,
            title,
            panes,
            focused_pane,
        });
        self.active_tab = ActiveTab::Session(tab_id);
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::DragWindow => window::latest().and_then(window::drag),
            Message::MinimizeWindow => window::latest().and_then(|id| window::minimize(id, true)),
            Message::MaximizeWindow => window::latest().and_then(window::toggle_maximize),
            Message::CloseWindow => window::latest().and_then(window::close),
            Message::ActivateTab(tab) => {
                self.active_tab = tab;
                Task::none()
            }
            Message::OpenNewLocalTab => {
                self.spawn_session_tab("Local terminal".to_string(), None);
                Task::none()
            }
            Message::OpenHostTerminal(host_id) => {
                if let Some(host) = self.hosts.iter().find(|h| h.id == host_id).cloned() {
                    let banner = format!(
                        "[Phase 0 local PTY spike for {} ({}@{}:{})]",
                        host.label, host.username, host.address, host.port
                    );
                    self.spawn_session_tab(host.label, Some(&banner));
                }
                Task::none()
            }
            Message::CloseSessionTab(tab_id) => {
                if let Some(pos) = self.session_tabs.iter().position(|t| t.id == tab_id) {
                    self.session_tabs.remove(pos);
                    if self.active_tab == ActiveTab::Session(tab_id) {
                        self.active_tab = self
                            .session_tabs
                            .get(pos.saturating_sub(1))
                            .map(|t| ActiveTab::Session(t.id))
                            .unwrap_or(ActiveTab::Vaults);
                    }
                }
                Task::none()
            }
            Message::SelectSection(section) => {
                self.active_section = section;
                Task::none()
            }
            Message::ToggleTheme => {
                self.theme_mode = match self.theme_mode {
                    ThemeMode::Dark => ThemeMode::Light,
                    ThemeMode::Light => ThemeMode::Dark,
                };
                Task::none()
            }
            Message::ToggleTerminalDrawer => {
                if matches!(self.active_tab, ActiveTab::Session(_)) {
                    self.terminal_drawer_open = !self.terminal_drawer_open;
                }
                Task::none()
            }
            Message::SearchChanged(value) => {
                self.search_query = value;
                Task::none()
            }
            Message::QuickConnectSubmit => {
                let trimmed = self.search_query.trim().to_string();
                if !trimmed.is_empty() {
                    let banner = format!("[Phase 0 Quick Connect local PTY: {trimmed}]");
                    self.spawn_session_tab(trimmed, Some(&banner));
                    self.search_query.clear();
                }
                Task::none()
            }
            Message::ToggleHostsView => {
                self.hosts_view = match self.hosts_view {
                    HostsViewMode::Grid => HostsViewMode::List,
                    HostsViewMode::List => HostsViewMode::Grid,
                };
                Task::none()
            }
            Message::ToggleHostsSort => {
                self.hosts_sort = match self.hosts_sort {
                    HostsSortMode::Az => HostsSortMode::Recent,
                    HostsSortMode::Recent => HostsSortMode::Az,
                };
                Task::none()
            }
            Message::OpenNewHostDrawer => {
                self.host_editor = Some(HostEditorDraft {
                    editing_id: None,
                    label: String::new(),
                    address: String::new(),
                    port: "22".to_string(),
                    username: "root".to_string(),
                    tags: String::new(),
                });
                Task::none()
            }
            Message::OpenEditHostDrawer(host_id) => {
                if let Some(host) = self.hosts.iter().find(|h| h.id == host_id) {
                    self.host_editor = Some(HostEditorDraft {
                        editing_id: Some(host.id),
                        label: host.label.clone(),
                        address: host.address.clone(),
                        port: host.port.clone(),
                        username: host.username.clone(),
                        tags: host.tags.clone(),
                    });
                }
                Task::none()
            }
            Message::CloseHostDrawer => {
                self.host_editor = None;
                Task::none()
            }
            Message::DraftLabelChanged(v) => {
                if let Some(d) = self.host_editor.as_mut() {
                    d.label = v;
                }
                Task::none()
            }
            Message::DraftAddressChanged(v) => {
                if let Some(d) = self.host_editor.as_mut() {
                    d.address = v;
                }
                Task::none()
            }
            Message::DraftPortChanged(v) => {
                if let Some(d) = self.host_editor.as_mut() {
                    d.port = v;
                }
                Task::none()
            }
            Message::DraftUsernameChanged(v) => {
                if let Some(d) = self.host_editor.as_mut() {
                    d.username = v;
                }
                Task::none()
            }
            Message::DraftTagsChanged(v) => {
                if let Some(d) = self.host_editor.as_mut() {
                    d.tags = v;
                }
                Task::none()
            }
            Message::SaveHostDraft => {
                if let Some(draft) = self.host_editor.take() {
                    let address = draft.address.trim().to_string();
                    let label = if draft.label.trim().is_empty() {
                        address.clone()
                    } else {
                        draft.label.trim().to_string()
                    };
                    if !label.is_empty() || !address.is_empty() {
                        if let Some(edit_id) = draft.editing_id {
                            if let Some(host) = self.hosts.iter_mut().find(|h| h.id == edit_id) {
                                host.label = label;
                                host.address = address;
                                host.port = draft.port;
                                host.username = draft.username;
                                host.tags = draft.tags;
                            }
                        } else {
                            let id = self.next_host_id;
                            self.next_host_id += 1;
                            self.hosts.push(SampleHost {
                                id,
                                label,
                                address,
                                port: draft.port,
                                username: draft.username,
                                tags: draft.tags,
                                badge_color: self.palette().badge_navy,
                            });
                        }
                    }
                }
                Task::none()
            }
            Message::SplitActiveSession(axis) => {
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    let pane_id = self.next_pane_id;
                    self.next_pane_id += 1;
                    if let Some(tab) = self.session_tabs.iter_mut().find(|t| t.id == tab_id) {
                        let new_pane = PaneSession::spawn(pane_id, "Local terminal", None);
                        if let Some((pane, _)) = tab.panes.split(axis, tab.focused_pane, new_pane) {
                            tab.focused_pane = pane;
                        }
                    }
                }
                Task::none()
            }
            Message::CloseActivePane => {
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    if let Some(tab) = self.session_tabs.iter_mut().find(|t| t.id == tab_id) {
                        if tab.panes.len() > 1 {
                            if let Some((_, sibling)) = tab.panes.close(tab.focused_pane) {
                                tab.focused_pane = sibling;
                            }
                        }
                    }
                }
                Task::none()
            }
            Message::AdjustFontSize(delta) => {
                self.terminal_font_size = (self.terminal_font_size + delta).clamp(10.0, 24.0);
                for tab in &mut self.session_tabs {
                    for (_, pane) in tab.panes.iter_mut() {
                        pane.cache.clear();
                    }
                }
                Task::none()
            }
            Message::PaneClicked(tab_id, pane) => {
                if let Some(tab) = self.session_tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.focused_pane = pane;
                }
                Task::none()
            }
            Message::PaneDragged(tab_id, pane_grid::DragEvent::Dropped { pane, target }) => {
                if let Some(tab) = self.session_tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.panes.drop(pane, target);
                }
                Task::none()
            }
            Message::PaneDragged(_, _) => Task::none(),
            Message::PaneResized(tab_id, pane_grid::ResizeEvent { split, ratio }) => {
                if let Some(tab) = self.session_tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.panes.resize(split, ratio);
                }
                Task::none()
            }
            Message::Terminal(tab_id, msg) => self.handle_terminal_message(tab_id, msg),
            Message::PtyEvent(tab_id, pane_id, event) => {
                if let Some(tab) = self.session_tabs.iter_mut().find(|t| t.id == tab_id) {
                    if let Some((_, session)) = tab.panes.iter_mut().find(|(_, s)| s.id == pane_id)
                    {
                        match event {
                            SessionEvent::Output(bytes) => {
                                session.engine.feed(&bytes);
                                session.refresh_snapshot();
                            }
                            SessionEvent::TitleChanged(title) => {
                                session.title = title;
                            }
                            SessionEvent::Exited(code) => {
                                session.exited = true;
                                session
                                    .engine
                                    .feed(format!("\r\n[process exited: {code:?}]\r\n").as_bytes());
                                session.refresh_snapshot();
                            }
                            SessionEvent::Error(err) => {
                                session.exited = true;
                                session
                                    .engine
                                    .feed(format!("\r\n[pty error: {err}]\r\n").as_bytes());
                                session.refresh_snapshot();
                            }
                        }
                    }
                }
                Task::none()
            }
            Message::ClipboardRead(tab_id, pane, maybe_text) => {
                if let Some(text) = maybe_text.filter(|s| !s.is_empty()) {
                    if let Some(tab) = self.session_tabs.iter().find(|t| t.id == tab_id) {
                        if let Some(session) = tab.panes.get(pane) {
                            if let Some(pty) = &session.pty {
                                let _ = pty.write(text.as_bytes());
                            }
                        }
                    }
                }
                Task::none()
            }
        }
    }

    fn handle_terminal_message(&mut self, tab_id: u64, msg: TerminalMessage) -> Task<Message> {
        let Some(tab) = self.session_tabs.iter_mut().find(|t| t.id == tab_id) else {
            return Task::none();
        };

        match msg {
            TerminalMessage::Focus(pane) => {
                tab.focused_pane = pane;
                Task::none()
            }
            TerminalMessage::Input(pane, bytes) => {
                tab.focused_pane = pane;
                if let Some(session) = tab.panes.get_mut(pane) {
                    if session.engine.selected_text().is_some() {
                        session.engine.clear_selection();
                        session.refresh_snapshot();
                    }
                    if let Some(pty) = &session.pty {
                        let _ = pty.write(&bytes);
                    }
                }
                Task::none()
            }
            TerminalMessage::Copy(pane) => {
                if let Some(session) = tab.panes.get(pane) {
                    if let Some(selected) = session.engine.selected_text() {
                        if !selected.is_empty() {
                            return clipboard::write(selected);
                        }
                    }
                }
                Task::none()
            }
            TerminalMessage::Paste(pane) => {
                tab.focused_pane = pane;
                clipboard::read().map(move |content| Message::ClipboardRead(tab_id, pane, content))
            }
            TerminalMessage::StartSelection(pane, col, row) => {
                tab.focused_pane = pane;
                if let Some(session) = tab.panes.get_mut(pane) {
                    session.engine.start_selection(col, row);
                    session.refresh_snapshot();
                }
                Task::none()
            }
            TerminalMessage::UpdateSelection(pane, col, row) => {
                if let Some(session) = tab.panes.get_mut(pane) {
                    session.engine.update_selection(col, row);
                    session.refresh_snapshot();
                }
                Task::none()
            }
            TerminalMessage::Scroll(pane, delta) => {
                if let Some(session) = tab.panes.get_mut(pane) {
                    session.engine.scroll_display(delta);
                    session.refresh_snapshot();
                }
                Task::none()
            }
            TerminalMessage::Resize(pane, new_size) => {
                if let Some(session) = tab.panes.get_mut(pane) {
                    if session.last_size != new_size {
                        session.last_size = new_size;
                        session.engine.resize(new_size);
                        if let Some(pty) = &session.pty {
                            let _ = pty.resize(new_size);
                        }
                        session.refresh_snapshot();
                    }
                }
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let titlebar = self.view_titlebar(palette);

        let body: Element<'_, Message> = match self.active_tab {
            ActiveTab::Vaults => self.view_vaults(palette),
            ActiveTab::Sftp => self.view_coming_soon(
                palette,
                icons::FOLDER,
                "SFTP",
                "Dual-pane SFTP browser will be implemented in Phase 2.",
            ),
            ActiveTab::Session(tab_id) => self.view_session_tab(palette, tab_id),
        };

        container(
            column![titlebar, body]
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            text_color: Some(palette.fg),
            ..container::Style::default()
        })
        .into()
    }

    fn view_titlebar(&self, palette: Palette) -> Element<'_, Message> {
        let is_session = matches!(self.active_tab, ActiveTab::Session(_));
        let mut bar = Row::new().spacing(6).align_y(Alignment::Center);

        bar = bar.push(titlebar_icon_btn(
            icons::MENU,
            17.0,
            palette.titlebar_fg,
            false,
            None,
            Message::ToggleTheme,
            palette,
        ));

        bar = bar.push(nav_chip(
            icons::SERVER,
            "Vaults",
            self.active_tab == ActiveTab::Vaults,
            Message::ActivateTab(ActiveTab::Vaults),
            palette,
        ));

        bar = bar.push(nav_chip(
            icons::FOLDER,
            "SFTP",
            self.active_tab == ActiveTab::Sftp,
            Message::ActivateTab(ActiveTab::Sftp),
            palette,
        ));

        bar = bar.push(
            container(space::Space::new())
                .width(Length::Fixed(1.0))
                .height(Length::Fixed(18.0))
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14))),
                    ..container::Style::default()
                }),
        );

        for session_tab in &self.session_tabs {
            let active = self.active_tab == ActiveTab::Session(session_tab.id);
            let is_split = session_tab.panes.len() > 1;
            let any_exited = session_tab.panes.iter().all(|(_, p)| p.exited);
            let dot_color = if any_exited {
                palette.fg_muted
            } else {
                palette.ok
            };

            let chip_content = centered_y(
                row![
                    button(
                        container(icons::icon(icons::CLOSE, 12.0, palette.titlebar_fg))
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .center_x(Length::Fill)
                            .center_y(Length::Fill),
                    )
                    .width(Length::Fixed(20.0))
                    .height(Length::Fixed(20.0))
                    .padding(0)
                    .on_press(Message::CloseSessionTab(session_tab.id))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                Color::from_rgba(1.0, 1.0, 1.0, 0.12)
                            } else {
                                Color::TRANSPARENT
                            },
                        )),
                        border: Border {
                            radius: 4.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }),
                    text(&session_tab.title)
                        .size(13)
                        .font(FONT_MEDIUM)
                        .color(palette.titlebar_fg)
                        .wrapping(text::Wrapping::None),
                    space::horizontal(),
                    container(space::Space::new())
                        .width(Length::Fixed(7.0))
                        .height(Length::Fixed(7.0))
                        .style(move |_| container::Style {
                            background: Some(Background::Color(dot_color)),
                            border: Border {
                                radius: 99.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                    icons::icon(
                        if is_split {
                            icons::COLUMNS
                        } else {
                            icons::TERMINAL
                        },
                        13.0,
                        palette.titlebar_fg,
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );

            let chip = button(chip_content)
                .width(Length::Fixed(180.0))
                .height(Length::Fixed(30.0))
                .padding([0, 8])
                .on_press(Message::ActivateTab(ActiveTab::Session(session_tab.id)))
                .style(move |_, status| {
                    let bg = if active || matches!(status, button::Status::Hovered) {
                        palette.titlebar_tab_active
                    } else {
                        palette.titlebar_tab
                    };
                    button::Style {
                        background: Some(Background::Color(bg)),
                        text_color: palette.titlebar_fg,
                        border: Border {
                            radius: 7.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }
                });

            bar = bar.push(chip);
        }

        bar = bar.push(titlebar_icon_btn(
            icons::PLUS,
            17.0,
            palette.titlebar_fg,
            false,
            None,
            Message::OpenNewLocalTab,
            palette,
        ));

        let drag_spacer = mouse_area(
            container(space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::DragWindow)
        .on_double_click(Message::MaximizeWindow);
        bar = bar.push(drag_spacer);

        bar = bar.push(titlebar_icon_btn(
            icons::SPARKLES,
            15.0,
            palette.titlebar_fg,
            false,
            None,
            Message::ToggleTheme,
            palette,
        ));

        let drawer_btn_color = if is_session {
            palette.titlebar_fg
        } else {
            palette.fg_muted
        };
        bar = bar.push(titlebar_icon_btn(
            icons::PANEL_RIGHT,
            15.0,
            drawer_btn_color,
            is_session && self.terminal_drawer_open,
            None,
            Message::ToggleTerminalDrawer,
            palette,
        ));

        // Window controls (-, □, ×) matching TitleBar.tsx
        let win_controls = row![
            titlebar_icon_btn(
                icons::MINUS,
                15.0,
                palette.titlebar_fg,
                false,
                None,
                Message::MinimizeWindow,
                palette,
            ),
            titlebar_icon_btn(
                icons::SQUARE,
                13.0,
                palette.titlebar_fg,
                false,
                None,
                Message::MaximizeWindow,
                palette,
            ),
            titlebar_icon_btn(
                icons::CLOSE,
                15.0,
                palette.titlebar_fg,
                false,
                Some(Color::from_rgb8(0xe5, 0x48, 0x4d)),
                Message::CloseWindow,
                palette,
            ),
        ]
        .spacing(2)
        .align_y(Alignment::Center);
        bar = bar.push(win_controls);

        container(bar)
            .width(Length::Fill)
            .height(Length::Fixed(TITLEBAR_HEIGHT))
            .padding([0, 8])
            .align_y(Alignment::Center)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.titlebar_bg)),
                text_color: Some(palette.titlebar_fg),
                ..container::Style::default()
            })
            .into()
    }

    fn view_vaults(&self, palette: Palette) -> Element<'_, Message> {
        let sidebar = self.view_sidebar(palette);
        let main_content = match self.active_section {
            VaultSection::Hosts => self.view_hosts_screen(palette),
            other => self.view_coming_soon(
                palette,
                other.icon_bytes(),
                other.label(),
                "This section will be connected to Vault storage in Phase 1+.",
            ),
        };

        let mut layout = row![sidebar, v_divider(palette.border), main_content]
            .width(Length::Fill)
            .height(Length::Fill);

        if let Some(draft) = &self.host_editor {
            layout = layout
                .push(v_divider(palette.drawer_border))
                .push(self.view_host_editor_drawer(palette, draft));
        }

        layout.into()
    }

    fn view_sidebar(&self, palette: Palette) -> Element<'_, Message> {
        let mut items = Column::new().spacing(4).padding([12, 10]);

        for section in VaultSection::ALL {
            let active = self.active_section == section;
            let item = button(centered_y(
                row![
                    icons::icon(section.icon_bytes(), 17.0, palette.fg),
                    text(section.label())
                        .size(13.5)
                        .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                        .color(palette.fg)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            ))
            .width(Length::Fill)
            .height(Length::Fixed(38.0))
            .padding([0, 12])
            .on_press(Message::SelectSection(section))
            .style(move |_, status| {
                let bg = if active {
                    palette.selected
                } else if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    Color::TRANSPARENT
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: palette.fg,
                    border: Border {
                        radius: 9.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }
            });
            items = items.push(item);
        }

        container(items)
            .width(Length::Fixed(SIDEBAR_WIDTH))
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_sidebar)),
                ..container::Style::default()
            })
            .into()
    }

    fn view_hosts_screen(&self, palette: Palette) -> Element<'_, Message> {
        let can_connect = !self.search_query.trim().is_empty();
        let quick_connect =
            container(
                row![
                    text_input("Find a host or ssh user@hostname…", &self.search_query)
                        .on_input(Message::SearchChanged)
                        .on_submit(Message::QuickConnectSubmit)
                        .padding([0, 4])
                        .size(13.5)
                        .style(move |_, _| text_input::Style {
                            background: Background::Color(Color::TRANSPARENT),
                            border: Border::default(),
                            icon: palette.fg_muted,
                            placeholder: palette.fg_muted,
                            value: palette.fg,
                            selection: palette.selection_bg,
                        }),
                    button(
                        container(text("Connect").size(13).font(FONT_MEDIUM).color(
                            if can_connect {
                                Color::WHITE
                            } else {
                                palette.fg_muted
                            }
                        ))
                        .height(Length::Fill)
                        .center_x(Length::Shrink)
                        .center_y(Length::Fill),
                    )
                    .height(Length::Fixed(32.0))
                    .padding([0, 14])
                    .on_press_maybe(can_connect.then_some(Message::QuickConnectSubmit))
                    .style(move |_, _| button::Style {
                        background: Some(Background::Color(if can_connect {
                            palette.accent
                        } else {
                            palette.border
                        })),
                        text_color: if can_connect {
                            Color::WHITE
                        } else {
                            palette.fg_muted
                        },
                        border: Border {
                            radius: 6.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fixed(40.0))
            .padding(iced::Padding {
                top: 4.0,
                right: 6.0,
                bottom: 4.0,
                left: 12.0,
            })
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_input)),
                border: Border {
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            });

        let vault_chip = container(centered_y(
            row![
                icons::icon(icons::SERVER, 14.0, palette.accent),
                text("Personal vault")
                    .size(13)
                    .font(FONT_MEDIUM)
                    .color(palette.fg),
                icons::icon(icons::CHEVRON_DOWN, 14.0, palette.fg_muted),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
        ))
        .height(Length::Fixed(32.0))
        .padding([0, 10])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_input)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 7.0.into(),
            },
            ..container::Style::default()
        });

        let split_new_host = container(
            row![
                button(centered_y(
                    row![
                        icons::icon(icons::PLUS, 15.0, palette.fg),
                        text("New host")
                            .size(13)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                ))
                .height(Length::Fixed(32.0))
                .padding([0, 12])
                .on_press(Message::OpenNewHostDrawer)
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            palette.hover
                        } else {
                            Color::TRANSPARENT
                        },
                    )),
                    text_color: palette.fg,
                    ..button::Style::default()
                }),
                container(space::Space::new())
                    .width(Length::Fixed(1.0))
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.border)),
                        ..container::Style::default()
                    }),
                button(
                    container(icons::icon(icons::CHEVRON_DOWN, 14.0, palette.fg))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .width(Length::Fixed(28.0))
                .height(Length::Fixed(32.0))
                .padding(0)
                .on_press(Message::OpenNewHostDrawer)
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            palette.hover
                        } else {
                            Color::TRANSPARENT
                        },
                    )),
                    ..button::Style::default()
                }),
            ]
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(32.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_input)),
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

        let toolbar = row![
            vault_chip,
            split_new_host,
            ghost_toolbar_btn(
                icons::TERMINAL_PROMPT,
                "Terminal",
                Some(Message::OpenNewLocalTab),
                palette
            ),
            ghost_toolbar_btn(
                icons::USB,
                "Serial",
                Some(Message::OpenNewHostDrawer),
                palette
            ),
            space::horizontal(),
            toolbar_icon_btn(
                if self.hosts_view == HostsViewMode::Grid {
                    icons::GRID
                } else {
                    icons::LIST
                },
                false,
                Some(Message::ToggleHostsView),
                palette,
            ),
            toolbar_icon_btn(icons::TAG, false, None, palette),
            toolbar_icon_btn(
                icons::SORT_AZ,
                false,
                Some(Message::ToggleHostsSort),
                palette,
            ),
        ]
        .spacing(8)
        .padding([10, 0])
        .align_y(Alignment::Center);

        let header = container(column![quick_connect, toolbar].width(Length::Fill))
            .width(Length::Fill)
            .padding(iced::Padding {
                top: 10.0,
                right: 14.0,
                bottom: 0.0,
                left: 14.0,
            })
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_elev)),
                ..container::Style::default()
            });

        let query = self.search_query.trim().to_lowercase();
        let filtered_groups: Vec<&SampleGroup> = self
            .groups
            .iter()
            .filter(|g| query.is_empty() || g.name.to_lowercase().contains(&query))
            .collect();

        let mut filtered_hosts: Vec<&SampleHost> = self
            .hosts
            .iter()
            .filter(|h| {
                query.is_empty()
                    || h.label.to_lowercase().contains(&query)
                    || h.address.to_lowercase().contains(&query)
                    || h.username.to_lowercase().contains(&query)
                    || h.tags.to_lowercase().contains(&query)
            })
            .collect();

        match self.hosts_sort {
            HostsSortMode::Az => {
                filtered_hosts.sort_by_key(|a| a.label.to_lowercase());
            }
            HostsSortMode::Recent => {
                filtered_hosts.sort_by_key(|a| std::cmp::Reverse(a.id));
            }
        }

        let mut sections = Column::new().spacing(14).padding([18, 20]);

        if !filtered_groups.is_empty() {
            sections = sections.push(
                text("Groups")
                    .size(14.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
            );
            let group_cards: Vec<Element<'_, Message>> = filtered_groups
                .into_iter()
                .map(|g| {
                    let sub = format!(
                        "{} {}",
                        g.host_count,
                        if g.host_count == 1 { "Host" } else { "Hosts" }
                    );
                    entity_card(
                        palette,
                        self.hosts_view,
                        palette.badge_navy,
                        icons::GRID,
                        &g.name,
                        sub,
                        None,
                        None,
                    )
                })
                .collect();
            sections = sections.push(cards_layout(self.hosts_view, group_cards));
        }

        sections = sections.push(
            container(
                text("Hosts")
                    .size(14.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
            )
            .padding(iced::Padding {
                top: 6.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );

        if filtered_hosts.is_empty() {
            sections = sections.push(
                text("No hosts match your filter. Click \"New host\" or press Enter to Quick Connect.")
                    .size(13)
                    .color(palette.fg_muted),
            );
        } else {
            let host_cards: Vec<Element<'_, Message>> = filtered_hosts
                .into_iter()
                .map(|h| {
                    let sub = if h.tags.trim().is_empty() {
                        "ssh".to_string()
                    } else {
                        format!("ssh, {}", h.tags.trim())
                    };
                    entity_card(
                        palette,
                        self.hosts_view,
                        h.badge_color,
                        icons::SERVER,
                        &h.label,
                        sub,
                        Some(Message::OpenHostTerminal(h.id)),
                        Some(Message::OpenEditHostDrawer(h.id)),
                    )
                })
                .collect();
            sections = sections.push(cards_layout(self.hosts_view, host_cards));
        }

        let scroll_body = scrollable(sections)
            .width(Length::Fill)
            .height(Length::Fill);

        column![header, h_divider(palette.border), scroll_body]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_host_editor_drawer<'a>(
        &'a self,
        palette: Palette,
        draft: &'a HostEditorDraft,
    ) -> Element<'a, Message> {
        let title = if draft.editing_id.is_some() {
            "Edit host"
        } else {
            "New host"
        };

        let header = container(
            row![
                text(title).size(15).font(FONT_SEMIBOLD).color(palette.fg),
                space::horizontal(),
                toolbar_icon_btn(icons::CLOSE, false, Some(Message::CloseHostDrawer), palette),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([12, 16])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.drawer_header)),
            ..container::Style::default()
        });

        let general_card = drawer_card(
            palette,
            column![
                text("GENERAL")
                    .size(11)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
                drawer_field(palette, "Label", &draft.label, Message::DraftLabelChanged),
                drawer_field(
                    palette,
                    "Address",
                    &draft.address,
                    Message::DraftAddressChanged
                ),
            ]
            .spacing(10),
        );

        let ssh_card = drawer_card(
            palette,
            column![
                text("SSH CONNECTION")
                    .size(11)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
                drawer_field(palette, "Port", &draft.port, Message::DraftPortChanged),
                drawer_field(
                    palette,
                    "Username",
                    &draft.username,
                    Message::DraftUsernameChanged
                ),
                drawer_field(palette, "Tags", &draft.tags, Message::DraftTagsChanged),
            ]
            .spacing(10),
        );

        let body = scrollable(column![general_card, ssh_card].spacing(12).padding(14))
            .width(Length::Fill)
            .height(Length::Fill);

        let save_btn = button(
            container(
                text("Save")
                    .size(14)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(48.0))
        .on_press(Message::SaveHostDraft)
        .style(move |_, status| {
            let bg = match status {
                button::Status::Hovered | button::Status::Pressed => {
                    Color::from_rgb8(0x33, 0x79, 0xff)
                }
                _ => palette.primary_btn,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: Color::WHITE,
                border: Border {
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        });

        let footer = container(save_btn).width(Length::Fill).padding(14);

        container(
            column![
                header,
                h_divider(palette.drawer_border),
                body,
                h_divider(palette.drawer_border),
                footer
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fixed(HOST_DRAWER_WIDTH))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.drawer_bg)),
            ..container::Style::default()
        })
        .into()
    }

    fn view_session_tab(&self, palette: Palette, tab_id: u64) -> Element<'_, Message> {
        let Some(tab) = self.session_tabs.iter().find(|t| t.id == tab_id) else {
            return container(space::Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        };

        let is_single = tab.panes.len() <= 1;
        let terminal_area: Element<'_, Message> = if is_single {
            if let Some((&pane, session)) = tab.panes.iter().next() {
                let canvas_widget = iced::widget::canvas(TerminalCanvas {
                    pane,
                    is_focused: true,
                    font_size: self.terminal_font_size,
                    snapshot: &session.snapshot,
                    cache: &session.cache,
                })
                .width(Length::Fill)
                .height(Length::Fill);

                container(Element::from(canvas_widget).map(move |m| Message::Terminal(tab_id, m)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(Background::Color(TERMINAL_BG)),
                        ..container::Style::default()
                    })
                    .into()
            } else {
                space::Space::new().into()
            }
        } else {
            let grid = PaneGrid::new(&tab.panes, |pane, session, _is_maximized| {
                let is_focused = pane == tab.focused_pane;
                let canvas_widget = iced::widget::canvas(TerminalCanvas {
                    pane,
                    is_focused,
                    font_size: self.terminal_font_size,
                    snapshot: &session.snapshot,
                    cache: &session.cache,
                })
                .width(Length::Fill)
                .height(Length::Fill);

                let mapped: Element<'_, Message> =
                    Element::from(canvas_widget).map(move |m| Message::Terminal(tab_id, m));

                pane_grid::Content::new(mapped).style(move |_| container::Style {
                    background: Some(Background::Color(TERMINAL_BG)),
                    border: Border {
                        color: if is_focused {
                            palette.accent
                        } else {
                            palette.border
                        },
                        width: if is_focused { 1.5 } else { 1.0 },
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                })
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .spacing(2)
            .on_click(move |p| Message::PaneClicked(tab_id, p))
            .on_drag(move |e| Message::PaneDragged(tab_id, e))
            .on_resize(8, move |e| Message::PaneResized(tab_id, e))
            .style(move |_| pane_grid::Style {
                hovered_region: pane_grid::Highlight {
                    background: Background::Color(palette.selection_bg),
                    border: Border {
                        color: palette.accent,
                        width: 1.5,
                        radius: 4.0.into(),
                    },
                },
                picked_split: pane_grid::Line {
                    color: palette.accent,
                    width: 2.0,
                },
                hovered_split: pane_grid::Line {
                    color: palette.accent,
                    width: 2.0,
                },
            });

            container(grid)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(TERMINAL_BG)),
                    ..container::Style::default()
                })
                .into()
        };

        let mut layout = row![terminal_area].width(Length::Fill).height(Length::Fill);

        if self.terminal_drawer_open {
            layout = layout
                .push(v_divider(palette.drawer_border))
                .push(self.view_terminal_drawer(palette, tab));
        }

        layout.into()
    }

    fn view_terminal_drawer<'a>(
        &'a self,
        palette: Palette,
        tab: &'a SessionTab,
    ) -> Element<'a, Message> {
        let active_grid = tab
            .panes
            .get(tab.focused_pane)
            .map(|p| format!("{}x{}", p.snapshot.size.cols, p.snapshot.size.rows))
            .unwrap_or_else(|| "80x24".to_string());

        let header = container(
            row![
                text("Terminal")
                    .size(15)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
                space::horizontal(),
                toolbar_icon_btn(
                    icons::CLOSE,
                    false,
                    Some(Message::ToggleTerminalDrawer),
                    palette
                ),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([12, 16])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.drawer_header)),
            ..container::Style::default()
        });

        let split_card = drawer_card(
            palette,
            column![
                text("SPLIT VIEW")
                    .size(11)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
                row![
                    ghost_toolbar_btn(
                        icons::COLUMNS,
                        "Split Right",
                        Some(Message::SplitActiveSession(Axis::Vertical)),
                        palette,
                    ),
                    ghost_toolbar_btn(
                        icons::ROWS,
                        "Split Down",
                        Some(Message::SplitActiveSession(Axis::Horizontal)),
                        palette,
                    ),
                ]
                .spacing(8),
                ghost_toolbar_btn(
                    icons::CLOSE,
                    "Close Active Pane",
                    (tab.panes.len() > 1).then_some(Message::CloseActivePane),
                    palette,
                ),
            ]
            .spacing(8),
        );

        let appearance_card = drawer_card(
            palette,
            column![
                text("FONT & GRID")
                    .size(11)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
                row![
                    text(format!("Font size: {:.0}px", self.terminal_font_size))
                        .size(13)
                        .color(palette.fg),
                    space::horizontal(),
                    button(centered_y(text("-").size(13).color(palette.fg)))
                        .height(Length::Fixed(28.0))
                        .padding([0, 10])
                        .on_press(Message::AdjustFontSize(-1.0))
                        .style(move |_, _| secondary_btn_style(palette)),
                    button(centered_y(text("+").size(13).color(palette.fg)))
                        .height(Length::Fixed(28.0))
                        .padding([0, 10])
                        .on_press(Message::AdjustFontSize(1.0))
                        .style(move |_, _| secondary_btn_style(palette)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text(format!("Active grid: {active_grid}"))
                    .size(12)
                    .color(palette.fg_muted),
            ]
            .spacing(8),
        );

        let shortcuts_card = drawer_card(
            palette,
            column![
                text("SHORTCUTS")
                    .size(11)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
                text("Copy: Ctrl+Shift+C (Cmd+C macOS)")
                    .size(12)
                    .color(palette.fg),
                text("Paste: Ctrl+Shift+V (Cmd+V macOS)")
                    .size(12)
                    .color(palette.fg),
            ]
            .spacing(6),
        );

        let body = scrollable(
            column![split_card, appearance_card, shortcuts_card]
                .spacing(12)
                .padding(14),
        )
        .width(Length::Fill)
        .height(Length::Fill);

        container(
            column![header, h_divider(palette.drawer_border), body]
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fixed(TERMINAL_DRAWER_WIDTH))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.drawer_bg)),
            ..container::Style::default()
        })
        .into()
    }

    fn view_coming_soon<'a>(
        &self,
        palette: Palette,
        icon_bytes: &'static [u8],
        title: &'a str,
        subtitle: &'a str,
    ) -> Element<'a, Message> {
        let badge = container(icons::icon(icon_bytes, 24.0, palette.fg))
            .width(Length::Fixed(56.0))
            .height(Length::Fixed(56.0))
            .center_x(Length::Fixed(56.0))
            .center_y(Length::Fixed(56.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.selected)),
                border: Border {
                    radius: 16.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            });

        container(
            column![
                badge,
                text(title).size(16).font(FONT_SEMIBOLD).color(palette.fg),
                text(subtitle).size(13).color(palette.fg_muted),
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    }
}

fn centered_y<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .into()
}

fn v_divider<'a>(color: Color) -> Element<'a, Message> {
    container(space::Space::new())
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        })
        .into()
}

fn h_divider<'a>(color: Color) -> Element<'a, Message> {
    container(space::Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        })
        .into()
}

fn nav_chip<'a>(
    icon_bytes: &'static [u8],
    label: &'a str,
    active: bool,
    msg: Message,
    palette: Palette,
) -> Element<'a, Message> {
    button(centered_y(
        row![
            icons::icon(icon_bytes, 14.0, palette.titlebar_fg),
            text(label)
                .size(13)
                .font(FONT_MEDIUM)
                .color(palette.titlebar_fg),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    ))
    .height(Length::Fixed(30.0))
    .padding([0, 10])
    .on_press(msg)
    .style(move |_, status| {
        let bg = if active || matches!(status, button::Status::Hovered) {
            palette.titlebar_tab_active
        } else {
            palette.titlebar_tab
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: palette.titlebar_fg,
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    })
    .into()
}

fn titlebar_icon_btn<'a>(
    icon_bytes: &'static [u8],
    size: f32,
    color: Color,
    active: bool,
    hover_bg: Option<Color>,
    msg: Message,
    palette: Palette,
) -> Element<'a, Message> {
    button(
        container(icons::icon(icon_bytes, size, color))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(32.0))
    .height(Length::Fixed(32.0))
    .padding(0)
    .on_press(msg)
    .style(move |_, status| {
        let bg = if matches!(status, button::Status::Hovered) {
            hover_bg.unwrap_or(palette.titlebar_tab_active)
        } else if active {
            palette.titlebar_tab_active
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    })
    .into()
}

fn ghost_toolbar_btn<'a>(
    icon_bytes: &'static [u8],
    label: &'a str,
    msg: Option<Message>,
    palette: Palette,
) -> Element<'a, Message> {
    let fg = if msg.is_some() {
        palette.fg
    } else {
        palette.fg_muted
    };
    button(centered_y(
        row![
            icons::icon(icon_bytes, 16.0, fg),
            text(label).size(13).font(FONT_MEDIUM).color(fg),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ))
    .height(Length::Fixed(32.0))
    .padding([0, 10])
    .on_press_maybe(msg)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: fg,
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}

fn toolbar_icon_btn<'a>(
    icon_bytes: &'static [u8],
    active: bool,
    msg: Option<Message>,
    palette: Palette,
) -> Element<'a, Message> {
    let fg = if active { palette.accent } else { palette.fg };
    button(
        container(icons::icon(icon_bytes, 17.0, fg))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(32.0))
    .height(Length::Fixed(32.0))
    .padding(0)
    .on_press_maybe(msg)
    .style(move |_, status| {
        let bg = if active {
            palette.selected
        } else if matches!(status, button::Status::Hovered) {
            palette.hover
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    })
    .into()
}

#[allow(clippy::too_many_arguments)]
fn entity_card<'a>(
    palette: Palette,
    view_mode: HostsViewMode,
    badge_bg: Color,
    icon_bytes: &'static [u8],
    title: &'a str,
    subtitle: String,
    on_open: Option<Message>,
    on_right_edit: Option<Message>,
) -> Element<'a, Message> {
    let badge = container(icons::icon(icon_bytes, 18.0, Color::WHITE))
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(40.0))
        .center_x(Length::Fixed(40.0))
        .center_y(Length::Fixed(40.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(badge_bg)),
            border: Border {
                radius: 10.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

    let row_content = centered_y(
        row![
            badge,
            column![
                text(title)
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::None),
                text(subtitle)
                    .size(12)
                    .color(palette.fg_muted)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    );

    let card_width = match view_mode {
        HostsViewMode::Grid => Length::Fixed(236.0),
        HostsViewMode::List => Length::Fill,
    };
    let card_height = match view_mode {
        HostsViewMode::Grid => Length::Fixed(64.0),
        HostsViewMode::List => Length::Fixed(52.0),
    };

    let card_btn: Element<'a, Message> = button(row_content)
        .width(card_width)
        .height(card_height)
        .padding([10, 14])
        .on_press_maybe(on_open)
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered);
            button::Style {
                background: Some(Background::Color(palette.bg_elev)),
                text_color: palette.fg,
                border: Border {
                    color: if hovered {
                        palette.accent
                    } else {
                        palette.border
                    },
                    width: 1.0,
                    radius: 12.0.into(),
                },
                ..button::Style::default()
            }
        })
        .into();

    if let Some(edit_msg) = on_right_edit {
        mouse_area(card_btn).on_right_press(edit_msg).into()
    } else {
        card_btn
    }
}

fn cards_layout<'a>(
    view_mode: HostsViewMode,
    cards: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    match view_mode {
        HostsViewMode::Grid => Row::with_children(cards).spacing(12).wrap().into(),
        HostsViewMode::List => Column::with_children(cards).spacing(6).into(),
    }
}

fn drawer_card<'a>(
    palette: Palette,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(14)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn drawer_field<'a>(
    palette: Palette,
    label: &'a str,
    value: &'a str,
    on_input: fn(String) -> Message,
) -> Element<'a, Message> {
    column![
        text(label).size(12).color(palette.fg_muted),
        text_input(label, value)
            .on_input(on_input)
            .padding([7, 10])
            .size(13.5)
            .style(move |_, status| text_input::Style {
                background: Background::Color(palette.bg_input),
                border: Border {
                    color: if matches!(status, text_input::Status::Focused { .. }) {
                        palette.accent
                    } else {
                        palette.border
                    },
                    width: 1.0,
                    radius: 6.0.into(),
                },
                icon: palette.fg_muted,
                placeholder: palette.fg_muted,
                value: palette.fg,
                selection: palette.selection_bg,
            }),
    ]
    .spacing(4)
    .into()
}

fn secondary_btn_style(palette: Palette) -> button::Style {
    button::Style {
        background: Some(Background::Color(palette.bg_input)),
        text_color: palette.fg,
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..button::Style::default()
    }
}

fn pty_event_stream(key: &PtyStreamKey) -> impl Stream<Item = Message> {
    let tab_id = key.tab_id;
    let pane_id = key.pane_id;
    let receiver_slot = Arc::clone(&key.receiver);

    stream::channel(
        64,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let maybe_rx = receiver_slot.lock().await.take();
            if let Some(mut rx) = maybe_rx {
                while let Some(event) = rx.recv().await {
                    if output
                        .send(Message::PtyEvent(tab_id, pane_id, event))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        },
    )
}
