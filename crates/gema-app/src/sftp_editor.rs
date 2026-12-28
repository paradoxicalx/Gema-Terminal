//! A file that is open in an editor window: its text, changes and commands.

use gema_core::credentials::ResolvedConnection;
use gema_core::domain::ProxyType;
use iced::advanced::text::editor::{Cursor, Position};
use iced::widget::text_editor::{Action, Edit, LineEnding};
use iced::{window, Point, Size};
use std::sync::Arc;

use crate::code_editor::EditorContent;
use crate::editor_commands::{self, difference, EditKind, History, LineEdit};
use crate::input::EditorCommand;
use crate::session_bridge::SftpPaneSide;
use crate::views::code_highlight::{comment_syntax, CodeLanguage};

/// The server behind an SFTP connection. Two connections with the same route
/// lead to the same server, so a file may be saved through a later one.
#[derive(Debug, Clone)]
pub struct SftpServer {
    pub label: String,
    /// Every host on the way, the server itself last.
    route: Vec<SftpHop>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SftpHop {
    host_id: String,
    address: String,
    port: u16,
    username: Option<String>,
    proxy: Option<(ProxyType, Option<String>, Option<u16>)>,
}

impl SftpServer {
    pub fn new<'a>(label: String, route: impl IntoIterator<Item = &'a ResolvedConnection>) -> Self {
        let route = route
            .into_iter()
            .map(|hop| SftpHop {
                host_id: hop.host_id.clone(),
                address: hop.host.clone(),
                port: hop.port,
                username: hop.username.clone(),
                proxy: hop
                    .proxy_type
                    .map(|kind| (kind, hop.proxy_host.clone(), hop.proxy_port)),
            })
            .collect();
        Self { label, route }
    }

    pub fn is_same_server(&self, other: &Self) -> bool {
        self.route == other.route
    }

    /// Why a file of this server is not saved while its pane shows `other`.
    fn refusal(&self, other: &Self) -> String {
        let (own, other_label) = (&self.label, &other.label);
        let same_host =
            self.route.last().map(|hop| &hop.host_id) == other.route.last().map(|hop| &hop.host_id);
        if same_host {
            format!("Not saved: the connection settings of '{own}' changed after this file was opened. Copy your text and open the file again.")
        } else {
            format!("Not saved: this file is from '{own}', but the pane is now connected to '{other_label}'. Connect it to '{own}' again to save.")
        }
    }
}

/// Where the search found its text: the line and the bytes in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FindMatch {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

pub struct SftpEditorDoc {
    pub window_id: window::Id,
    pub side: SftpPaneSide,
    pub path: String,
    pub filename: String,
    pub content: EditorContent,
    pub original_text: String,
    pub is_local: bool,
    /// Where a remote file came from, the only server it is saved to.
    pub server: Option<SftpServer>,
    pub wrap_lines: bool,
    pub font_size: f32,
    pub window_width: f32,
    pub window_height: f32,
    pub line_count: usize,
    pub byte_count: usize,
    pub longest_line_cols: usize,
    pub find_matches: Vec<FindMatch>,
    pub show_find: bool,
    pub find_query: String,
    pub find_match_index: usize,
    pub dirty: bool,
    pub status_note: Option<String>,
    pub error: Option<String>,
    /// Where the right-click menu was opened in the window.
    pub menu: Option<Point>,
    /// The window asks what to do with unsaved changes.
    pub confirms_close: bool,
    pub closes_when_saved: bool,
    /// Texts on their way to the server, with the connection that takes them.
    pub saving: Vec<(u64, String)>,
    history: History,
}

/// How many characters wide `text` is shown.
pub fn text_columns(text: &str) -> usize {
    text.chars().fold(0, |columns, ch| {
        columns + if ch == '\t' { 4 - (columns % 4) } else { 1 }
    })
}

pub const EDITOR_WINDOW_SIZE: Size = Size::new(920.0, 680.0);

impl SftpEditorDoc {
    pub fn new(
        window_id: window::Id,
        side: SftpPaneSide,
        path: String,
        filename: String,
        text: String,
        is_local: bool,
    ) -> Self {
        let content = EditorContent::with_text(&text);
        let mut doc = Self {
            window_id,
            side,
            path,
            filename,
            history: History::new(&content.text()),
            content,
            original_text: text,
            is_local,
            server: None,
            wrap_lines: true,
            font_size: 13.5,
            window_width: EDITOR_WINDOW_SIZE.width,
            window_height: EDITOR_WINDOW_SIZE.height,
            line_count: 1,
            byte_count: 0,
            longest_line_cols: 0,
            find_matches: Vec::new(),
            show_find: false,
            find_query: String::new(),
            find_match_index: 0,
            dirty: false,
            status_note: None,
            error: None,
            menu: None,
            confirms_close: false,
            closes_when_saved: false,
            saving: Vec::new(),
        };
        doc.recompute_metrics();
        doc
    }

    /// Whether this is the file at `path` of `server`, or of this computer.
    pub fn shows(&self, side: SftpPaneSide, path: &str, server: Option<&SftpServer>) -> bool {
        let same_place = match (&self.server, server) {
            (Some(own), Some(other)) => own.is_same_server(other),
            (None, None) => self.is_local,
            _ => false,
        };
        same_place && self.side == side && self.path == path
    }

    /// Refuses to save through a connection to any server but the file's own.
    pub fn check_server(&self, connected: Option<&SftpServer>) -> Result<(), String> {
        match (&self.server, connected) {
            (Some(own), Some(other)) if own.is_same_server(other) => Ok(()),
            (Some(own), Some(other)) => Err(own.refusal(other)),
            (Some(own), None) => Err(format!(
                "Not saved: '{0}' is disconnected. Connect the pane to '{0}' again to save.",
                own.label
            )),
            (None, _) => Err("Not saved: the server of this file is unknown.".to_string()),
        }
    }

    pub fn recompute_metrics(&mut self) {
        let mut count = 0usize;
        let mut bytes = 0usize;
        let mut max_cols = 0usize;
        for line in self.content.lines() {
            count += 1;
            bytes += line.text.len();
            bytes += match line.ending {
                LineEnding::CrLf | LineEnding::LfCr => 2,
                LineEnding::Lf | LineEnding::Cr => 1,
                LineEnding::None => 0,
            };
            max_cols = max_cols.max(text_columns(&line.text));
        }
        self.line_count = count.max(1);
        self.byte_count = bytes;
        self.longest_line_cols = max_cols;
        self.refresh_find_matches();
    }

    pub fn refresh_find_matches(&mut self) {
        if !self.show_find || self.find_query.is_empty() {
            self.find_matches.clear();
            return;
        }
        let needle = self.find_query.to_ascii_lowercase();
        self.find_matches.clear();
        for (line, content) in self.content.lines().enumerate() {
            let text = content.text.to_ascii_lowercase();
            let found = text.match_indices(&needle).map(|(start, _)| FindMatch {
                line,
                start,
                end: start + needle.len(),
            });
            self.find_matches.extend(found);
        }
    }

    /// Searches for `query` and selects the first match from the cursor on.
    pub fn find(&mut self, query: String) {
        self.find_query = query;
        self.find_match_index = 0;
        self.refresh_find_matches();
        let (start, _) = self.selected_range();
        self.select_match(self.first_match_from(start));
    }

    /// Selects the match after or before the cursor, and starts over at the end.
    pub fn find_next(&mut self, forward: bool) {
        let (start, end) = self.selected_range();
        let index = if forward {
            self.first_match_from(end)
        } else {
            self.find_matches
                .iter()
                .rposition(|found| (found.line, found.end) <= start)
                .unwrap_or(self.find_matches.len().saturating_sub(1))
        };
        self.select_match(index);
    }

    fn first_match_from(&self, place: (usize, usize)) -> usize {
        self.find_matches
            .iter()
            .position(|found| (found.line, found.start) >= place)
            .unwrap_or(0)
    }

    fn select_match(&mut self, index: usize) {
        let Some(&FindMatch { line, start, end }) = self.find_matches.get(index) else {
            return;
        };
        self.find_match_index = index;
        self.history.end_step();
        self.content.select_and_show(
            Position {
                line,
                column: start,
            },
            Position { line, column: end },
        );
    }

    /// Line and column where the selection starts and ends.
    fn selected_range(&self) -> ((usize, usize), (usize, usize)) {
        let cursor = self.content.cursor();
        let place = |position: Position| (position.line, position.column);
        let position = place(cursor.position);
        let anchor = cursor.selection.map_or(position, place);
        (position.min(anchor), position.max(anchor))
    }

    /// Runs an action of the text area.
    pub fn perform(&mut self, action: Action) {
        self.menu = None;
        match &action {
            Action::Edit(edit) => {
                let kind = EditKind::of(edit);
                self.edit(kind, |content| content.perform(action));
            }
            Action::Scroll { .. } => self.content.perform(action),
            _ => {
                self.history.end_step();
                self.content.perform(action);
            }
        }
    }

    fn edit(&mut self, kind: EditKind, change: impl FnOnce(&mut EditorContent)) {
        let before = self.content.cursor();
        change(&mut self.content);
        self.history
            .record(&self.content.text(), before, self.content.cursor(), kind);
        self.after_change();
    }

    fn after_change(&mut self) {
        self.recompute_metrics();
        self.dirty = self.history.text() != self.original_text;
        self.status_note = None;
        self.error = None;
    }

    pub fn paste(&mut self, text: String) {
        self.perform(Action::Edit(Edit::Paste(Arc::new(text))));
    }

    /// Indents the selected lines, or adds an indent at the cursor.
    pub fn press_tab(&mut self) {
        let cursor = self.content.cursor();
        let several_lines = cursor
            .selection
            .is_some_and(|anchor| anchor.line != cursor.position.line);
        if several_lines {
            self.run(EditorCommand::Indent);
        } else {
            self.paste(self.indent_unit().to_string());
        }
    }

    fn indent_unit(&self) -> &'static str {
        CodeLanguage::from_filename(&self.filename).indent_unit(&self.filename)
    }

    /// Whether `command` can do something now.
    pub fn can_run(&self, command: EditorCommand) -> bool {
        match command {
            EditorCommand::Undo => self.history.can_undo(),
            EditorCommand::Redo => self.history.can_redo(),
            EditorCommand::Cut | EditorCommand::Copy => self.content.selected_text().is_some(),
            EditorCommand::ToggleComment => comment_syntax(&self.filename).is_some(),
            EditorCommand::Save | EditorCommand::Revert => self.dirty,
            _ => true,
        }
    }

    /// Runs a command that only changes the text or the selection.
    pub fn run(&mut self, command: EditorCommand) {
        self.menu = None;
        let unit = self.indent_unit();
        match command {
            EditorCommand::Undo => {
                if let Some((text, cursor)) = self.history.undo() {
                    self.show_text(&text, cursor);
                    self.after_change();
                }
            }
            EditorCommand::Redo => {
                if let Some((text, cursor)) = self.history.redo() {
                    self.show_text(&text, cursor);
                    self.after_change();
                }
            }
            EditorCommand::SelectAll => self.perform(Action::SelectAll),
            EditorCommand::ToggleComment => self.toggle_comment(),
            EditorCommand::Indent => {
                self.edit_lines(|lines, cursor| editor_commands::indent(lines, cursor, unit))
            }
            EditorCommand::Outdent => {
                self.edit_lines(|lines, cursor| editor_commands::outdent(lines, cursor, unit))
            }
            EditorCommand::MoveLineUp => {
                self.edit_lines(|lines, cursor| editor_commands::move_lines(lines, cursor, true))
            }
            EditorCommand::MoveLineDown => {
                self.edit_lines(|lines, cursor| editor_commands::move_lines(lines, cursor, false))
            }
            EditorCommand::DuplicateLine => self.edit_lines(editor_commands::duplicate_lines),
            EditorCommand::DeleteLine => self.edit_lines(editor_commands::delete_lines),
            EditorCommand::ToggleWrap => self.wrap_lines = !self.wrap_lines,
            EditorCommand::Cut
            | EditorCommand::Copy
            | EditorCommand::Paste
            | EditorCommand::Find
            | EditorCommand::Format
            | EditorCommand::Save
            | EditorCommand::Revert => {}
        }
    }

    fn toggle_comment(&mut self) {
        let Some(syntax) = comment_syntax(&self.filename) else {
            let language = CodeLanguage::from_filename(&self.filename).display_name();
            self.status_note = Some(format!("{language} has no comments"));
            return;
        };
        let revision = self.history.text().len();
        self.edit_lines(|lines, cursor| editor_commands::toggle_comment(lines, cursor, syntax));
        if self.history.text().len() == revision {
            self.status_note = Some("These lines already contain a comment".to_string());
        }
    }

    fn edit_lines(&mut self, command: impl FnOnce(&[String], Cursor) -> Option<LineEdit>) {
        let lines: Vec<String> = self
            .content
            .lines()
            .map(|line| line.text.into_owned())
            .collect();
        if let Some(edit) = command(&lines, self.content.cursor()) {
            self.edit(EditKind::Other, |content| content.apply(&edit));
        }
    }

    /// Replaces the whole text as one step that can be undone.
    pub fn replace_text(&mut self, text: &str) {
        let before = self.content.cursor();
        let after = Cursor {
            position: Position {
                line: before.position.line,
                column: 0,
            },
            selection: None,
        };
        self.show_text(text, after);
        self.history.record(
            &self.content.text(),
            before,
            self.content.cursor(),
            EditKind::Other,
        );
        self.after_change();
    }

    /// Changes only what differs, so that the view stays where it is.
    fn show_text(&mut self, text: &str, cursor: Cursor) {
        let current = self.content.text();
        if let Some((at, removed, inserted)) = difference(&current, text) {
            self.content.replace(at, at + removed.len(), &inserted);
            if self.content.text() != text {
                self.content = EditorContent::with_text(text);
            }
        }
        let last = self.content.line_count().saturating_sub(1);
        let clamp = |position: Position| Position {
            line: position.line.min(last),
            ..position
        };
        self.content.move_to(Cursor {
            position: clamp(cursor.position),
            selection: cursor.selection.map(clamp),
        });
    }

    /// `text` is now what the file contains.
    pub fn mark_saved(&mut self, text: String, note: &str) {
        self.original_text = text;
        self.dirty = self.history.text() != self.original_text;
        self.history.end_step();
        self.error = None;
        self.status_note = Some(note.to_string());
    }
}
