//! Connects again after a connection was lost.

use std::time::{Duration, Instant};

use crate::state::{GemaApp, PaneSession, PaneStatus, SessionTarget};

/// A connection that lasted this long was fine: the next loss starts with short waits again.
const STEADY: Duration = Duration::from_secs(60);

/// About half an hour of attempts, long enough for a lunch break without Wi-Fi.
const MAX_ATTEMPTS: u32 = 60;

/// Ends what a program in the terminal switched on and could not switch off any more:
/// the second screen, mouse reports, bracketed paste, a hidden cursor and colours.
const RESET_MODES: &[u8] =
    b"\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b[?25h\x1b[m";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    pub attempt: u32,
    /// When to try, or `None` while an attempt runs and after it worked.
    pub at: Option<Instant>,
}

fn wait_before(attempt: u32) -> Option<Duration> {
    let seconds = match attempt {
        0..=1 => 1,
        2 => 2,
        3 => 5,
        4 => 10,
        5 => 20,
        6..=MAX_ATTEMPTS => 30,
        _ => return None,
    };
    Some(Duration::from_secs(seconds))
}

impl PaneSession {
    pub fn waits_to_retry(&self) -> bool {
        self.retry.is_some_and(|retry| retry.at.is_some())
    }

    pub(crate) fn print_notice(&mut self, text: &str) {
        self.engine.feed(RESET_MODES);
        self.engine.feed(format!("\r\n[{text}]\r\n").as_bytes());
        self.snapshot = self.engine.snapshot();
        self.cache.clear();
    }

    /// Shows that a new attempt runs. What the terminal printed before stays readable.
    pub(crate) fn show_connecting(&mut self, progress: gema_ssh::ConnectionProgress) {
        self.cmd_tx = None;
        self.connection_logs.push(progress.message.clone());
        if self.ever_ready {
            self.reconnecting = true;
            self.status = PaneStatus::Exited(None);
        } else {
            self.status = PaneStatus::Connecting(progress);
        }
    }

    /// Plans the next attempt after a failure. Returns `false` when there is none.
    fn plan_retry(&mut self, message: &str, may_recover: bool, now: Instant) -> bool {
        let was_running = matches!(self.status, PaneStatus::Connected) && !self.reconnecting;
        let was_retrying = self.reconnecting && self.retry.is_some();
        let has_network = !matches!(self.target, SessionTarget::Local | SessionTarget::Serial(_));
        if !has_network || !(was_running || was_retrying && may_recover) {
            return false;
        }
        let steady = self
            .connected_at
            .is_some_and(|since| now.saturating_duration_since(since) >= STEADY);
        let before = self.retry.filter(|_| !(was_running && steady));
        let attempt = before.map_or(0, |retry| retry.attempt) + 1;
        let Some(wait) = wait_before(attempt) else {
            return false;
        };
        self.retry = Some(Retry {
            attempt,
            at: Some(now + wait),
        });
        self.cmd_tx = None;
        self.reconnecting = false;
        self.status = PaneStatus::Exited(None);
        self.connection_logs.push(format!("Error: {message}"));
        if was_running {
            self.print_notice("Connection lost");
        }
        true
    }
}

impl GemaApp {
    /// Returns `true` when the session will be tried again by itself.
    pub(crate) fn retry_later(
        &mut self,
        tab_id: u64,
        pane_id: u64,
        message: &str,
        may_recover: bool,
        now: Instant,
    ) -> bool {
        let mut planned = false;
        if self.settings.auto_reconnect {
            self.update_pane_session(tab_id, pane_id, |pane| {
                planned = pane.plan_retry(message, may_recover, now);
            });
        }
        planned
    }

    pub(crate) fn any_pane_waits_to_retry(&self) -> bool {
        self.sessions
            .iter()
            .any(|tab| tab.panes.iter().any(|(_, pane)| pane.waits_to_retry()))
    }

    pub(crate) fn retry_due_panes(&mut self, now: Instant) {
        let mut due = Vec::new();
        for tab in &mut self.sessions {
            for (_, pane) in tab.panes.iter_mut() {
                if let Some(retry) = &mut pane.retry {
                    if retry.at.is_some_and(|at| at <= now) {
                        retry.at = None;
                        due.push((tab.id, pane.id));
                    }
                }
            }
        }
        for (tab_id, pane_id) in due {
            self.reconnect_pane(tab_id, pane_id);
        }
    }

    pub(crate) fn stop_retrying(&mut self, tab_id: u64, pane_id: u64) {
        self.update_pane_session(tab_id, pane_id, |pane| pane.retry = None);
    }
}

/// Whether the same attempt may work later: the network may come back, a wrong password
/// does not become right.
pub(crate) fn may_recover(error: &gema_core::GemaError) -> bool {
    use gema_core::GemaError as E;
    matches!(error, E::Ssh(_) | E::Io(_) | E::Protocol(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_bridge::BridgeEvent;
    use crate::state::tests::test_app;
    use crate::state::Message;
    use gema_core::domain::HostInput;
    use tokio::sync::mpsc;

    fn pane(app: &GemaApp) -> &PaneSession {
        app.sessions[0].panes.iter().next().expect("pane").1
    }

    fn connected(app: &mut GemaApp) {
        let (cmd_tx, _) = mpsc::unbounded_channel();
        let _ = app.update(Message::Bridge(BridgeEvent::Connected {
            tab_id: app.sessions[0].id,
            pane_id: pane(app).id,
            cmd_tx,
        }));
    }

    fn failed(app: &mut GemaApp, message: &str, may_recover: bool) {
        let _ = app.update(Message::Bridge(BridgeEvent::Failed {
            tab_id: app.sessions[0].id,
            pane_id: pane(app).id,
            message: message.to_string(),
            may_recover,
        }));
    }

    /// One tab with a host that is connected.
    fn app_with_session() -> GemaApp {
        let mut app = test_app();
        let host = app
            .store
            .save_host(HostInput {
                label: "web".to_string(),
                address: "127.0.0.1".to_string(),
                port: Some(1),
                username: Some("root".to_string()),
                ..HostInput::default()
            })
            .expect("host");
        app.hosts = app.store.list_hosts().expect("hosts");
        let _ = app.update(Message::OpenHostTerminal(host.id));
        connected(&mut app);
        app
    }

    #[tokio::test]
    async fn a_lost_connection_is_tried_again_with_longer_waits() {
        let mut app = app_with_session();
        failed(&mut app, "gone", false);
        assert_eq!(pane(&app).retry.map(|r| r.attempt), Some(1));
        assert!(pane(&app).waits_to_retry());
        assert!(pane(&app).engine.visible_text().contains("Connection lost"));

        app.retry_due_panes(Instant::now());
        assert!(pane(&app).waits_to_retry(), "not before its time");
        let later = Instant::now() + Duration::from_secs(5);
        app.retry_due_panes(later);
        assert!(pane(&app).reconnecting);

        failed(&mut app, "no route", true);
        assert_eq!(pane(&app).retry.map(|r| r.attempt), Some(2));

        // A connection that breaks again at once must not be tried every second.
        app.retry_due_panes(later);
        connected(&mut app);
        assert!(!pane(&app).waits_to_retry());
        failed(&mut app, "gone", false);
        assert_eq!(pane(&app).retry.map(|r| r.attempt), Some(3));
    }

    #[tokio::test]
    async fn only_a_lost_connection_is_tried_again() {
        let mut app = app_with_session();
        failed(&mut app, "gone", false);
        app.retry_due_panes(Instant::now() + Duration::from_secs(5));
        failed(&mut app, "wrong password", false);
        assert!(matches!(pane(&app).status, PaneStatus::Failed(_)));
        assert!(!pane(&app).waits_to_retry());

        let mut app = app_with_session();
        let _ = app.update(Message::Bridge(BridgeEvent::Exited {
            tab_id: app.sessions[0].id,
            pane_id: pane(&app).id,
            code: None,
        }));
        assert!(!pane(&app).waits_to_retry());

        let mut app = app_with_session();
        let _ = app.update(Message::SetAutoReconnect(false));
        failed(&mut app, "gone", false);
        assert!(matches!(pane(&app).status, PaneStatus::Failed(_)));
    }

    #[tokio::test]
    async fn the_user_can_stop_the_attempts() {
        let mut app = app_with_session();
        failed(&mut app, "gone", false);
        let ids = (app.sessions[0].id, pane(&app).id);
        let _ = app.update(Message::StopRetrying(ids.0, ids.1));
        assert!(!app.any_pane_waits_to_retry());
        let _ = app.update(Message::ReconnectPane(ids.0, ids.1));
        assert!(pane(&app).reconnecting);
    }

    #[test]
    fn attempts_end_after_about_half_an_hour() {
        let total: Duration = (1..=MAX_ATTEMPTS).filter_map(wait_before).sum();
        assert!((25 * 60..35 * 60).contains(&total.as_secs()), "{total:?}");
        assert_eq!(wait_before(MAX_ATTEMPTS + 1), None);
    }
}
