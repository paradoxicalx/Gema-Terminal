//! Runs one snippet on several saved hosts and keeps the result of each.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use gema_core::ansi::strip_ansi_sequences;
use gema_core::domain::Host;
use gema_core::{GemaError, TermSize};
use gema_ssh::{connect_transport, CommandOutcome, SshInteractiveConfig};
use gema_storage::VaultStore;
use iced::{clipboard, Task};
use tokio::sync::Semaphore;
use tokio::task::{AbortHandle, JoinSet};

use crate::session_bridge::{build_prompters, BridgeEvent, HopLaunchSpec, SessionBridge};
use crate::state::{GemaApp, Message, SnippetRunModalState, ToastTone};

/// How many servers work at the same time.
const AT_ONCE: usize = 5;
const TIME_LIMIT: Duration = Duration::from_secs(30 * 60);
const MAX_OUTPUT: usize = 256 * 1024;
/// Longer output is cut on the screen, but not in a copy.
const SHOWN_OUTPUT: usize = 12_000;
/// Questions of a run do not belong to a tab.
const NO_TAB: u64 = u64::MAX;

#[derive(Debug, Clone)]
pub enum BatchMessage {
    Open(String),
    Show,
    Variable(usize, String),
    Search(String),
    Choose(String, bool),
    ChooseShown(bool),
    Run,
    RunFailedAgain,
    Stop,
    Expand(String),
    Copy,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostRun {
    Waiting,
    Running,
    Ended(CommandOutcome),
    Failed(String),
    Stopped,
}

impl HostRun {
    pub fn is_over(&self) -> bool {
        !matches!(self, Self::Waiting | Self::Running)
    }

    pub fn succeeded(&self) -> bool {
        matches!(self, Self::Ended(done) if done.exit_status == Some(0))
    }

    pub fn status(&self) -> String {
        match self {
            Self::Waiting => "Waiting".to_string(),
            Self::Running => "Running…".to_string(),
            Self::Ended(done) => match done.exit_status {
                Some(0) => "Done".to_string(),
                Some(code) => format!("Exit code {code}"),
                None => "Ended without an exit code".to_string(),
            },
            Self::Failed(_) => "Failed".to_string(),
            Self::Stopped => "Stopped".to_string(),
        }
    }
}

pub struct HostResult {
    pub host_id: String,
    pub label: String,
    pub run: HostRun,
    /// What the command wrote, or why it did not run, ready to be shown.
    pub text: String,
    pub expanded: bool,
}

/// The dialog and the run that it started. The run goes on while the dialog is closed.
pub struct SnippetBatch {
    id: u64,
    pub form: SnippetRunModalState,
    pub search: String,
    pub chosen: BTreeSet<String>,
    pub results: Vec<HostResult>,
    pub shown: bool,
    command: String,
    task: Option<AbortHandle>,
}

impl SnippetBatch {
    pub fn is_running(&self) -> bool {
        self.results.iter().any(|result| !result.run.is_over())
    }

    pub fn succeeded(&self) -> usize {
        self.results.iter().filter(|r| r.run.succeeded()).count()
    }

    pub fn summary(&self) -> String {
        let over = self.results.iter().filter(|r| r.run.is_over()).count();
        let all = self.results.len();
        if over < all {
            format!("{over} of {all} hosts finished")
        } else {
            format!("Succeeded on {} of {all} hosts", self.succeeded())
        }
    }

    fn report(&self) -> String {
        let mut text = String::new();
        for result in &self.results {
            text.push_str(&format!("== {}: {}\n", result.label, result.run.status()));
            text.push_str(&result.text);
            if !result.text.is_empty() && !result.text.ends_with('\n') {
                text.push('\n');
            }
        }
        text
    }
}

impl Drop for SnippetBatch {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

/// The last part of a text, from the beginning of a line.
pub fn shown_output(text: &str) -> (&str, bool) {
    let Some(mut from) = text
        .len()
        .checked_sub(SHOWN_OUTPUT)
        .filter(|from| *from > 0)
    else {
        return (text, false);
    };
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let rest = &text[from..];
    (rest.split_once('\n').map_or(rest, |(_, lines)| lines), true)
}

impl GemaApp {
    /// The hosts that the dialog offers.
    pub fn batch_hosts(&self) -> Vec<&Host> {
        let Some(batch) = &self.snippet_batch else {
            return Vec::new();
        };
        let wanted = batch.search.trim().to_lowercase();
        let matches = |text: &str| text.to_lowercase().contains(&wanted);
        let mut hosts: Vec<&Host> = self
            .hosts
            .iter()
            .filter(|host| host.vault_id == self.active_vault_id)
            .filter(|host| {
                matches(&host.label)
                    || matches(&host.address)
                    || host.tags.iter().any(|tag| matches(tag))
            })
            .collect();
        hosts.sort_by_key(|host| host.label.to_lowercase());
        hosts
    }

    pub fn batch_is_shown(&self) -> bool {
        self.snippet_batch.as_ref().is_some_and(|batch| batch.shown)
    }

    pub(crate) fn handle_snippet_batch(&mut self, message: BatchMessage) -> Task<Message> {
        if let BatchMessage::Open(snippet_id) = &message {
            self.open_snippet_batch(snippet_id);
            return Task::none();
        }
        let offered: Vec<String> = self.batch_hosts().iter().map(|h| h.id.clone()).collect();
        let Some(batch) = &mut self.snippet_batch else {
            return Task::none();
        };
        match message {
            BatchMessage::Open(_) => {}
            BatchMessage::Show => batch.shown = true,
            BatchMessage::Variable(index, value) => {
                if let Some(slot) = batch.form.vars.get_mut(index) {
                    slot.value = value;
                }
            }
            BatchMessage::Search(search) => batch.search = search,
            BatchMessage::Choose(host_id, true) => {
                batch.chosen.insert(host_id);
            }
            BatchMessage::Choose(host_id, false) => {
                batch.chosen.remove(&host_id);
            }
            BatchMessage::ChooseShown(true) => batch.chosen.extend(offered),
            BatchMessage::ChooseShown(false) => {
                batch.chosen.retain(|host_id| !offered.contains(host_id));
            }
            BatchMessage::Run => {
                if batch.results.is_empty() && !batch.chosen.is_empty() {
                    batch.command = batch.form.rendered_command();
                    let chosen = batch.chosen.clone();
                    self.run_batch_on(|host_id| chosen.contains(host_id));
                }
            }
            BatchMessage::RunFailedAgain => {
                if !batch.is_running() {
                    let failed: BTreeSet<String> = batch
                        .results
                        .iter()
                        .filter(|result| !result.run.succeeded())
                        .map(|result| result.host_id.clone())
                        .collect();
                    self.run_batch_on(|host_id| failed.contains(host_id));
                }
            }
            BatchMessage::Stop => {
                if let Some(task) = batch.task.take() {
                    task.abort();
                }
                for result in batch.results.iter_mut().filter(|r| !r.run.is_over()) {
                    result.run = HostRun::Stopped;
                }
                self.drop_batch_questions();
            }
            BatchMessage::Expand(host_id) => {
                for result in batch.results.iter_mut().filter(|r| r.host_id == host_id) {
                    result.expanded = !result.expanded;
                }
            }
            BatchMessage::Copy => {
                let report = batch.report();
                self.set_toast(ToastTone::Success, "Copied the results");
                return clipboard::write(report);
            }
            BatchMessage::Close => {
                if batch.results.is_empty() {
                    self.snippet_batch = None;
                } else {
                    batch.shown = false;
                }
            }
        }
        Task::none()
    }

    fn open_snippet_batch(&mut self, snippet_id: &str) {
        if let Some(batch) = self.snippet_batch.as_mut().filter(|b| b.is_running()) {
            batch.shown = true;
            self.set_toast(ToastTone::Info, "This run has to end or be stopped first");
            return;
        }
        let Some(snippet) = self.snippets.iter().find(|s| s.id == snippet_id) else {
            return;
        };
        self.last_batch_id += 1;
        self.snippet_batch = Some(SnippetBatch {
            id: self.last_batch_id,
            form: SnippetRunModalState::new(snippet, NO_TAB, NO_TAB),
            search: String::new(),
            chosen: BTreeSet::new(),
            results: Vec::new(),
            shown: true,
            command: String::new(),
            task: None,
        });
    }

    /// Starts the hosts that are `wanted`. The results of the others stay.
    fn run_batch_on(&mut self, wanted: impl Fn(&str) -> bool) {
        let size = TermSize { cols: 80, rows: 24 };
        let started: Vec<(String, String)> = self
            .hosts
            .iter()
            .filter(|host| wanted(&host.id))
            .map(|host| (host.id.clone(), host.label.clone()))
            .collect();
        let mut launches = Vec::new();
        let mut refused = Vec::new();
        for (host_id, _) in &started {
            match self.build_saved_host_ssh_plan(host_id, size) {
                Ok((jumps, config, key_id)) => launches.push(HostLaunch {
                    host_id: host_id.clone(),
                    jumps,
                    config,
                    key_id,
                }),
                Err(err) => refused.push((host_id.clone(), err.to_string())),
            }
        }
        // A new number: late answers of the run before no longer count.
        self.last_batch_id += 1;
        let Some(batch) = &mut self.snippet_batch else {
            return;
        };
        batch.id = self.last_batch_id;
        for result in batch.results.iter_mut().filter(|r| wanted(&r.host_id)) {
            result.run = HostRun::Failed(String::new());
            result.text = "This host was removed from the vault".to_string();
        }
        for (host_id, label) in started {
            let fresh = HostResult {
                host_id,
                label,
                run: HostRun::Waiting,
                text: String::new(),
                expanded: false,
            };
            match batch
                .results
                .iter_mut()
                .find(|r| r.host_id == fresh.host_id)
            {
                Some(result) => *result = fresh,
                None => batch.results.push(fresh),
            }
        }
        batch.results.sort_by_key(|r| r.label.to_lowercase());
        let command = batch.command.clone();
        let store = Arc::clone(&self.store);
        batch.task = Some(self.bridge.run_on_hosts(store, batch.id, launches, command));
        let id = batch.id;
        for (host_id, reason) in refused {
            self.on_batch_progress(id, &host_id, HostRun::Failed(reason));
        }
    }

    pub(crate) fn on_batch_progress(&mut self, batch_id: u64, host_id: &str, run: HostRun) {
        let Some(batch) = self.snippet_batch.as_mut().filter(|b| b.id == batch_id) else {
            return;
        };
        let Some(result) = batch.results.iter_mut().find(|r| r.host_id == host_id) else {
            return;
        };
        if result.run.is_over() {
            return;
        }
        result.text = match &run {
            HostRun::Ended(done) => {
                let mut text = strip_ansi_sequences(&done.output);
                if done.truncated {
                    text.push_str("\n… the rest was too long to keep\n");
                }
                text
            }
            HostRun::Failed(reason) => reason.clone(),
            _ => String::new(),
        };
        result.expanded = run.is_over() && !run.succeeded();
        result.run = run;
        if !batch.is_running() && !batch.shown {
            let all_done = batch.succeeded() == batch.results.len();
            let tone = if all_done {
                ToastTone::Success
            } else {
                ToastTone::Warning
            };
            let text = format!("'{}': {}", batch.form.label, batch.summary());
            self.set_toast(tone, text);
        }
    }

    fn drop_batch_questions(&mut self) {
        self.prompt_queue.retain(|prompt| prompt.tab_id != NO_TAB);
        if self
            .active_prompt
            .as_ref()
            .is_some_and(|modal| modal.prompt.tab_id == NO_TAB)
        {
            self.cancel_active_prompt();
        }
    }
}

pub struct HostLaunch {
    host_id: String,
    jumps: Vec<HopLaunchSpec>,
    config: SshInteractiveConfig,
    key_id: Option<String>,
}

impl SessionBridge {
    /// Each host gets a connection of its own. Aborting the task closes all of them.
    fn run_on_hosts(
        &self,
        store: Arc<VaultStore>,
        batch_id: u64,
        launches: Vec<HostLaunch>,
        command: String,
    ) -> AbortHandle {
        let event_tx = self.event_sender();
        let next_prompt_id = self.prompt_ids();
        let room = Arc::new(Semaphore::new(AT_ONCE));
        let command: Arc<str> = command.into();
        tokio::spawn(async move {
            let mut hosts = JoinSet::new();
            for launch in launches {
                let (store, event_tx) = (Arc::clone(&store), event_tx.clone());
                let (room, command) = (Arc::clone(&room), Arc::clone(&command));
                let next_prompt_id = Arc::clone(&next_prompt_id);
                hosts.spawn(async move {
                    let Ok(_place) = room.acquire().await else {
                        return;
                    };
                    let host_id = launch.host_id.clone();
                    let tell = |run| {
                        let _ = event_tx.send(BridgeEvent::SnippetHost {
                            batch_id,
                            host_id: host_id.clone(),
                            run,
                        });
                    };
                    tell(HostRun::Running);
                    let (jumps, prompter) = build_prompters(
                        &store,
                        &event_tx,
                        &next_prompt_id,
                        NO_TAB,
                        NO_TAB,
                        launch.jumps,
                        Some(launch.host_id),
                        launch.key_id,
                    );
                    let run = async {
                        let transport =
                            connect_transport(&jumps, &launch.config, &prompter).await?;
                        let done = transport
                            .run_command(&command, TIME_LIMIT, MAX_OUTPUT)
                            .await;
                        let _ = transport.close().await;
                        done
                    };
                    let done: Result<CommandOutcome, GemaError> = run.await;
                    tell(match done {
                        Ok(done) => HostRun::Ended(done),
                        Err(err) => HostRun::Failed(err.to_string()),
                    });
                });
            }
            while hosts.join_next().await.is_some() {}
        })
        .abort_handle()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::test_app;
    use gema_core::domain::{HostInput, SecretUpdate, SnippetInput};
    use gema_ssh::test_server::{TestSshServer, TestSshServerConfig};

    fn send(app: &mut GemaApp, message: BatchMessage) {
        let _ = app.update(Message::SnippetBatch(message));
    }

    fn add_host(app: &mut GemaApp, label: &str, port: u16) -> String {
        let host = app
            .store
            .save_host(HostInput {
                label: label.to_string(),
                address: "127.0.0.1".to_string(),
                port: Some(port),
                username: Some("ops".to_string()),
                password: SecretUpdate::Set("pass".to_string().into()),
                ..HostInput::default()
            })
            .expect("host");
        app.refresh_vault();
        host.id
    }

    fn add_snippet(app: &mut GemaApp, text: &str) -> String {
        let snippet = app
            .store
            .save_snippet(SnippetInput {
                id: None,
                label: "Restart".to_string(),
                text: text.to_string(),
                tags: Vec::new(),
                vault_id: None,
            })
            .expect("snippet");
        app.refresh_vault();
        snippet.id
    }

    async fn server(status: u32) -> TestSshServer {
        TestSshServer::start(TestSshServerConfig {
            username: "ops".into(),
            password: Some("pass".into()),
            exec_status: status,
            ..Default::default()
        })
        .await
        .expect("server")
    }

    fn batch(app: &GemaApp) -> &SnippetBatch {
        app.snippet_batch.as_ref().expect("batch")
    }

    /// Answers every question with yes until the run is over.
    async fn finish(app: &mut GemaApp) {
        let mut events = app.bridge.take_events().await;
        while batch(app).is_running() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the run goes on")
                .expect("an event");
            let _ = app.update(Message::Bridge(event));
            if app.active_prompt.is_some() {
                let _ = app.update(Message::SubmitPrompt);
            }
        }
        app.bridge.give_back_events(events).await;
    }

    #[tokio::test]
    async fn every_host_gets_its_own_result_and_failures_can_be_repeated() {
        let mut app = test_app();
        let (good, bad) = (server(0).await, server(3).await);
        let good_id = add_host(&mut app, "good", good.addr().port());
        let bad_id = add_host(&mut app, "bad", bad.addr().port());
        let off_id = add_host(&mut app, "off", 1);
        add_host(&mut app, "not chosen", 1);
        let snippet = add_snippet(&mut app, "restart {{service}}");

        send(&mut app, BatchMessage::Open(snippet));
        assert!(!app.terminal_receives_keyboard(true, false));
        send(&mut app, BatchMessage::Run);
        assert!(batch(&app).results.is_empty(), "no host was chosen");
        send(&mut app, BatchMessage::Variable(0, "nginx".to_string()));
        for id in [&good_id, &bad_id, &off_id] {
            send(&mut app, BatchMessage::Choose(id.clone(), true));
        }
        send(&mut app, BatchMessage::Run);
        finish(&mut app).await;

        let results = &batch(&app).results;
        let labels: Vec<&str> = results.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["bad", "good", "off"]);
        assert_eq!(results[0].run.status(), "Exit code 3");
        assert_eq!(results[0].text, "exec:restart nginx\n");
        assert!(results[1].run.succeeded());
        assert!(matches!(results[2].run, HostRun::Failed(_)));
        assert!(!results[2].text.is_empty());
        assert_eq!(batch(&app).summary(), "Succeeded on 1 of 3 hosts");

        // Once more, without the host that is done.
        good.shutdown().await;
        send(&mut app, BatchMessage::RunFailedAgain);
        let waiting = |r: &HostResult| r.run == HostRun::Waiting;
        assert_eq!(batch(&app).results.iter().filter(|r| waiting(r)).count(), 2);
        finish(&mut app).await;
        assert_eq!(batch(&app).summary(), "Succeeded on 1 of 3 hosts");
        bad.shutdown().await;
    }

    #[tokio::test]
    async fn stopping_closes_open_questions_and_ignores_late_results() {
        let mut app = test_app();
        let server = server(0).await;
        let id = add_host(&mut app, "web", server.addr().port());
        let snippet = add_snippet(&mut app, "uptime");
        send(&mut app, BatchMessage::Open(snippet.clone()));
        send(&mut app, BatchMessage::ChooseShown(true));
        send(&mut app, BatchMessage::Run);
        let mut events = app.bridge.take_events().await;
        while app.active_prompt.is_none() {
            let event = events.recv().await.expect("an event");
            let _ = app.update(Message::Bridge(event));
        }

        // Another run waits for this one.
        send(&mut app, BatchMessage::Close);
        assert!(!app.batch_is_shown() && batch(&app).is_running());
        send(&mut app, BatchMessage::Open(snippet));
        assert!(app.batch_is_shown() && batch(&app).is_running());

        send(&mut app, BatchMessage::Stop);
        assert!(app.active_prompt.is_none());
        assert_eq!(batch(&app).results[0].run, HostRun::Stopped);
        let number = batch(&app).id;
        app.on_batch_progress(number, &id, HostRun::Ended(CommandOutcome::default()));
        assert_eq!(batch(&app).results[0].run, HostRun::Stopped);
        server.shutdown().await;
    }

    #[test]
    fn search_limits_what_select_all_chooses() {
        let mut app = test_app();
        for label in ["web-1", "web-2", "db"] {
            add_host(&mut app, label, 1);
        }
        let snippet = add_snippet(&mut app, "uptime");
        send(&mut app, BatchMessage::Open(snippet));
        send(&mut app, BatchMessage::Search("WEB".to_string()));
        send(&mut app, BatchMessage::ChooseShown(true));
        send(&mut app, BatchMessage::Search(String::new()));
        assert_eq!(batch(&app).chosen.len(), 2);
        assert_eq!(app.batch_hosts().len(), 3);
        send(&mut app, BatchMessage::Close);
        assert!(app.snippet_batch.is_none());
    }

    #[test]
    fn long_output_is_cut_at_a_line() {
        assert_eq!(shown_output("short"), ("short", false));
        let long = "é line\n".repeat(4_000);
        let (shown, cut) = shown_output(&long);
        assert!(cut && shown.starts_with("é line") && shown.len() <= SHOWN_OUTPUT);
    }
}
