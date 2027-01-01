//! Remembers the open tabs, so that they are back after Gema was closed or updated.
//!
//! Only what is needed to connect again is kept: no output, no passwords. A tab from
//! last time connects when it is shown for the first time, never at the start.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gema_protocols::SerialConfig;
use iced::widget::pane_grid::{self, Axis, Configuration, Node};
use serde::{Deserialize, Serialize};

use crate::state::{ActiveTab, GemaApp, PaneSession, PaneStatus, SessionTab, SessionTarget};

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct OpenTabs {
    terminals: Vec<OpenTab>,
    remote_desktops: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct OpenTab {
    /// Only a name that the user gave.
    name: Option<String>,
    panes: OpenPane,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum OpenPane {
    One(OpenTarget),
    Split {
        side_by_side: bool,
        ratio: f32,
        first: Box<OpenPane>,
        second: Box<OpenPane>,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum OpenTarget {
    Local,
    Host(String),
    Ssh(Address),
    Mosh(Address),
    Telnet(Address),
    Serial(SerialConfig),
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Address {
    host: String,
    port: u16,
    username: Option<String>,
}

impl OpenPane {
    /// `None` when nothing in it can be opened again.
    fn of(node: &Node, panes: &pane_grid::State<PaneSession>) -> Option<Self> {
        match node {
            Node::Pane(pane) => {
                let pane = panes.get(*pane)?;
                (!pane.runs_command).then(|| Self::One(OpenTarget::of(&pane.target)))
            }
            Node::Split {
                axis, ratio, a, b, ..
            } => match (Self::of(a, panes), Self::of(b, panes)) {
                (Some(first), Some(second)) => Some(Self::Split {
                    side_by_side: *axis == Axis::Vertical,
                    ratio: *ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (one, other) => one.or(other),
            },
        }
    }

    fn into_configuration(
        self,
        make: &mut impl FnMut(OpenTarget) -> Option<PaneSession>,
    ) -> Option<Configuration<PaneSession>> {
        match self {
            Self::One(target) => make(target).map(Configuration::Pane),
            Self::Split {
                side_by_side,
                ratio,
                first,
                second,
            } => match (
                first.into_configuration(make),
                second.into_configuration(make),
            ) {
                (Some(a), Some(b)) => Some(Configuration::Split {
                    axis: if side_by_side {
                        Axis::Vertical
                    } else {
                        Axis::Horizontal
                    },
                    ratio: ratio.clamp(0.05, 0.95),
                    a: Box::new(a),
                    b: Box::new(b),
                }),
                (one, other) => one.or(other),
            },
        }
    }
}

impl OpenTarget {
    fn of(target: &SessionTarget) -> Self {
        let address = |host: &String, port: &u16, username: &Option<String>| Address {
            host: host.clone(),
            port: *port,
            username: username.clone(),
        };
        match target {
            SessionTarget::Local => Self::Local,
            SessionTarget::SavedHost(id) => Self::Host(id.clone()),
            SessionTarget::QuickSsh {
                host,
                port,
                username,
            } => Self::Ssh(address(host, port, username)),
            SessionTarget::QuickMosh {
                host,
                port,
                username,
            } => Self::Mosh(address(host, port, username)),
            SessionTarget::QuickTelnet {
                host,
                port,
                username,
            } => Self::Telnet(address(host, port, username)),
            SessionTarget::Serial(config) => Self::Serial(config.clone()),
        }
    }
}

impl Address {
    fn title(&self) -> String {
        match &self.username {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }
}

impl GemaApp {
    fn open_tabs(&self) -> OpenTabs {
        OpenTabs {
            terminals: self
                .sessions
                .iter()
                .filter_map(|tab| {
                    Some(OpenTab {
                        name: tab.custom_title.clone(),
                        panes: OpenPane::of(tab.panes.layout(), &tab.panes)?,
                    })
                })
                .collect(),
            remote_desktops: self
                .remote_tabs
                .iter()
                .map(|tab| tab.remote_id.clone())
                .collect(),
        }
    }

    /// Changes when a tab or pane is opened, closed, moved or renamed. Cheap enough for
    /// every message.
    fn open_tabs_mark(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for tab in &self.sessions {
            (tab.id, &tab.custom_title).hash(&mut hasher);
            hash_layout(tab.panes.layout(), &mut hasher);
        }
        for tab in &self.remote_tabs {
            (&tab.remote_id, "remote").hash(&mut hasher);
        }
        hasher.finish()
    }

    /// Saves at once, so that the tabs also survive a crash or a power cut.
    pub(crate) fn remember_open_tabs(&mut self) {
        if !self.settings.restore_tabs {
            return;
        }
        let mark = self.open_tabs_mark();
        if mark == self.saved_tabs_mark {
            return;
        }
        self.saved_tabs_mark = mark;
        let saved = serde_json::to_string(&self.open_tabs())
            .map_err(|err| err.to_string())
            .and_then(|json| {
                self.store
                    .set_open_tabs(Some(&json))
                    .map_err(|err| err.to_string())
            });
        if let Err(err) = saved {
            tracing::warn!(error = %err, "could not save the open tabs");
        }
    }

    pub(crate) fn forget_open_tabs(&mut self) {
        self.saved_tabs_mark = 0;
        if let Err(err) = self.store.set_open_tabs(None) {
            tracing::warn!(error = %err, "could not clear the saved tabs");
        }
    }

    /// Puts the tabs from last time into the bar without connecting them.
    pub(crate) fn restore_open_tabs(&mut self) {
        if self.settings.restore_tabs {
            let json = self.store.get_open_tabs().ok().flatten();
            let tabs: OpenTabs = json
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default();
            for tab in tabs.terminals {
                self.restore_terminal(tab);
            }
            for remote_id in tabs.remote_desktops {
                self.restore_remote_desktop(&remote_id);
            }
        }
        self.saved_tabs_mark = self.open_tabs_mark();
    }

    fn restore_terminal(&mut self, tab: OpenTab) {
        let store = Arc::clone(&self.store);
        let next_pane_id = &mut self.next_pane_id;
        let mut make = |target: OpenTarget| {
            let (title, target) = match target {
                OpenTarget::Local => ("Local terminal".to_string(), SessionTarget::Local),
                OpenTarget::Host(id) => {
                    // It may have been deleted on another computer of the team.
                    let host = store.get_host(&id).ok().flatten()?;
                    (host.label, SessionTarget::SavedHost(id))
                }
                OpenTarget::Serial(config) => (
                    format!("Serial: {}", config.path),
                    SessionTarget::Serial(config),
                ),
                OpenTarget::Ssh(address) => (
                    address.title(),
                    SessionTarget::QuickSsh {
                        host: address.host,
                        port: address.port,
                        username: address.username,
                    },
                ),
                OpenTarget::Mosh(address) => (
                    address.title(),
                    SessionTarget::QuickMosh {
                        host: address.host,
                        port: address.port,
                        username: address.username,
                    },
                ),
                OpenTarget::Telnet(address) => (
                    address.title(),
                    SessionTarget::QuickTelnet {
                        host: address.host,
                        port: address.port,
                        username: address.username,
                    },
                ),
            };
            let id = *next_pane_id;
            *next_pane_id += 1;
            Some(PaneSession::new(id, title, target, PaneStatus::Waiting))
        };
        let Some(configuration) = tab.panes.into_configuration(&mut make) else {
            return;
        };
        let panes = pane_grid::State::with_configuration(configuration);
        let Some(focused_pane) = first_pane(panes.layout()) else {
            return;
        };
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = SessionTab {
            id,
            title: String::new(),
            custom_title: tab.name,
            owner_window: None,
            panes,
            focused_pane,
        };
        tab.sync_title();
        self.sessions.push(tab);
    }

    /// Connects the restored panes of every tab that is on the screen now.
    pub(crate) fn connect_waiting_panes(&mut self) {
        let shown = self
            .detached_windows
            .iter()
            .map(|window| window.active_session_id)
            .chain(match self.active_tab {
                ActiveTab::Session(id) => Some(id),
                _ => None,
            });
        let mut waiting = Vec::new();
        for id in shown {
            let tab = self.sessions.iter().find(|tab| tab.id == id);
            for (_, pane) in tab.into_iter().flat_map(|tab| tab.panes.iter()) {
                if matches!(pane.status, PaneStatus::Waiting) {
                    waiting.push((id, pane.id));
                }
            }
        }
        for (tab_id, pane_id) in waiting {
            self.reconnect_pane(tab_id, pane_id);
        }
    }
}

fn first_pane(node: &Node) -> Option<pane_grid::Pane> {
    match node {
        Node::Pane(pane) => Some(*pane),
        Node::Split { a, .. } => first_pane(a),
    }
}

fn hash_layout(node: &Node, hasher: &mut impl Hasher) {
    match node {
        Node::Pane(pane) => pane.hash(hasher),
        Node::Split {
            axis, ratio, a, b, ..
        } => {
            (*axis == Axis::Vertical, ratio.to_bits()).hash(hasher);
            hash_layout(a, hasher);
            hash_layout(b, hasher);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::tests::test_app;
    use crate::state::Message;
    use gema_core::domain::HostInput;

    /// A tab with one connected terminal of the same number.
    pub(crate) fn idle_tab(id: u64, title: &str) -> SessionTab {
        let pane = PaneSession::new(
            id,
            title.to_string(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        let (panes, focused_pane) = pane_grid::State::new(pane);
        SessionTab {
            id,
            title: title.to_string(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        }
    }

    fn pane_statuses(app: &GemaApp, tab: usize) -> Vec<bool> {
        app.sessions[tab]
            .panes
            .iter()
            .map(|(_, pane)| matches!(pane.status, PaneStatus::Waiting))
            .collect()
    }

    fn host(app: &mut GemaApp, label: &str) -> String {
        let host = app
            .store
            .save_host(HostInput {
                label: label.to_string(),
                address: "127.0.0.1".to_string(),
                port: Some(1),
                username: Some("root".to_string()),
                ..HostInput::default()
            })
            .expect("host");
        app.hosts = app.store.list_hosts().expect("hosts");
        host.id
    }

    #[tokio::test]
    async fn tabs_come_back_and_connect_when_they_are_shown() {
        let mut app = test_app();
        let web = host(&mut app, "web");
        let gone = host(&mut app, "gone");
        let _ = app.update(Message::OpenHostTerminal(web.clone()));
        let _ = app.update(Message::SplitActiveSession(Axis::Vertical));
        let _ = app.update(Message::OpenHostTerminal(gone.clone()));
        let _ = app.update(Message::OpenHostTerminal(web.clone()));
        app.sessions[2].custom_title = Some("deploy".to_string());
        let _ = app.update(Message::NoOp);
        let panes = app.sessions[0].panes.len();
        assert_eq!(panes, 2);
        app.store.delete_host(&gone).expect("delete");

        let mut app = GemaApp::new_with_store(Arc::clone(&app.store)).0;
        let titles: Vec<&str> = app.sessions.iter().map(|tab| tab.title.as_str()).collect();
        assert_eq!(titles.len(), 2, "{titles:?}");
        assert!(titles[0].starts_with("web"));
        assert_eq!(titles[1], "deploy");
        assert_eq!(pane_statuses(&app, 0), vec![true; panes]);

        let _ = app.update(Message::NoOp);
        assert!(pane_statuses(&app, 1)[0], "nothing connects by itself");
        let id = app.sessions[1].id;
        let _ = app.update(Message::ActivateTab(ActiveTab::Session(id)));
        assert_eq!(pane_statuses(&app, 1), vec![false]);
        assert_eq!(pane_statuses(&app, 0), vec![true; panes]);
    }

    #[tokio::test]
    async fn closed_tabs_and_switched_off_tabs_stay_away() {
        let mut app = test_app();
        let web = host(&mut app, "web");
        let _ = app.update(Message::OpenHostTerminal(web.clone()));
        let id = app.sessions[0].id;
        let _ = app.update(Message::CloseSessionTab(id));
        assert!(GemaApp::new_with_store(Arc::clone(&app.store))
            .0
            .sessions
            .is_empty());

        let _ = app.update(Message::OpenHostTerminal(web));
        let _ = app.update(Message::SetRestoreTabs(false));
        assert_eq!(app.store.get_open_tabs().expect("read"), None);
        assert!(GemaApp::new_with_store(Arc::clone(&app.store))
            .0
            .sessions
            .is_empty());
    }
}
