//! Line commands and undo history of the file editor, on plain text.

use iced::advanced::text::editor::{Cursor, Edit, Position};

use crate::views::code_highlight::CommentSyntax;

/// Lines that replace `removed` lines from line `first` on, and the cursor after it.
#[derive(Debug, Clone, PartialEq)]
pub struct LineEdit {
    pub first: usize,
    pub removed: usize,
    pub lines: Vec<String>,
    pub cursor: Cursor,
}

/// The first and last line that a command works on. A selection that ends at the
/// start of a line does not include that line.
fn line_span(cursor: Cursor, line_count: usize) -> (usize, usize) {
    let head = cursor.position;
    let anchor = cursor.selection.unwrap_or(head);
    let (start, end) = if (anchor.line, anchor.column) <= (head.line, head.column) {
        (anchor, head)
    } else {
        (head, anchor)
    };
    let mut last = end.line;
    if last > start.line && end.column == 0 {
        last -= 1;
    }
    let max = line_count.saturating_sub(1);
    (start.line.min(max), last.min(max))
}

fn map_cursor(cursor: Cursor, map: impl Fn(Position) -> Position) -> Cursor {
    Cursor {
        position: map(cursor.position),
        selection: cursor.selection.map(map),
    }
}

/// Changes lines in place. `change` returns the new line and maps its columns.
fn edit_lines(
    lines: &[String],
    cursor: Cursor,
    change: impl Fn(&str) -> (String, usize, isize),
) -> Option<LineEdit> {
    let (first, last) = line_span(cursor, lines.len());
    let old = lines.get(first..=last)?;
    // The new line, where it changed and by how many bytes.
    let changed: Vec<_> = old.iter().map(|line| change(line)).collect();
    if changed.iter().zip(old).all(|(new, old)| new.0 == *old) {
        return None;
    }
    let cursor = map_cursor(cursor, |position| {
        let Some((line, from, by)) = position
            .line
            .checked_sub(first)
            .and_then(|index| changed.get(index))
        else {
            return position;
        };
        let column = if position.column < *from {
            position.column
        } else {
            position.column.saturating_add_signed(*by).max(*from)
        };
        Position {
            line: position.line,
            column: column.min(line.len()),
        }
    });
    Some(LineEdit {
        first,
        removed: old.len(),
        lines: changed.into_iter().map(|(line, ..)| line).collect(),
        cursor,
    })
}

fn leading_whitespace(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Comments the selected lines, or takes the comments off when all of them have one.
pub fn toggle_comment(lines: &[String], cursor: Cursor, syntax: CommentSyntax) -> Option<LineEdit> {
    let (open, close) = match syntax {
        CommentSyntax::Line(sign) => (sign, None),
        CommentSyntax::Block(open, close) => (open, Some(close)),
    };
    let (first, last) = line_span(cursor, lines.len());
    let selected = lines.get(first..=last)?;
    let all_blank = selected.iter().all(|line| line.trim().is_empty());
    let skipped = |line: &str| !all_blank && line.trim().is_empty();
    let is_comment = |line: &str| {
        let line = line.trim();
        line.starts_with(open)
            && close
                .is_none_or(|close| line.len() >= open.len() + close.len() && line.ends_with(close))
    };

    if !all_blank && selected.iter().all(|l| skipped(l) || is_comment(l)) {
        return edit_lines(lines, cursor, |line| {
            if skipped(line) {
                return (line.to_string(), 0, 0);
            }
            let indent = leading_whitespace(line);
            let mut body = &line[indent + open.len()..];
            body = body.strip_prefix(' ').unwrap_or(body);
            let removed = line.len() - indent - body.len();
            if let Some(close) = close {
                body = body.trim_end();
                body = body.strip_suffix(close).unwrap_or(body);
                body = body.strip_suffix(' ').unwrap_or(body);
            }
            let line = format!("{}{body}", &line[..indent]);
            (line, indent, -(removed as isize))
        });
    }

    if let Some(close) = close {
        // A comment inside a comment would end it too early.
        if selected
            .iter()
            .any(|line| line.contains(open) || line.contains(close))
        {
            return None;
        }
    }
    let shared_indent = selected
        .iter()
        .filter(|line| !skipped(line))
        .map(|line| leading_whitespace(line))
        .min()
        .unwrap_or(0);
    edit_lines(lines, cursor, |line| {
        let indent = if close.is_some() {
            leading_whitespace(line)
        } else {
            shared_indent
        };
        // Lines may mix tabs and spaces, or other whitespace of several bytes.
        if skipped(line) || !line.is_char_boundary(indent) {
            return (line.to_string(), 0, 0);
        }
        let (before, body) = line.split_at(indent);
        let line = match close {
            Some(close) => format!("{before}{open} {body} {close}"),
            None => format!("{before}{open} {body}"),
        };
        (line, indent, open.len() as isize + 1)
    })
}

pub fn indent(lines: &[String], cursor: Cursor, unit: &str) -> Option<LineEdit> {
    edit_lines(lines, cursor, |line| {
        if line.is_empty() {
            (String::new(), 0, 0)
        } else {
            (format!("{unit}{line}"), 0, unit.len() as isize)
        }
    })
}

pub fn outdent(lines: &[String], cursor: Cursor, unit: &str) -> Option<LineEdit> {
    let width = if unit == "\t" { 4 } else { unit.len() };
    edit_lines(lines, cursor, |line| {
        let removed = if line.starts_with('\t') {
            1
        } else {
            line.bytes().take(width).take_while(|b| *b == b' ').count()
        };
        (line[removed..].to_string(), 0, -(removed as isize))
    })
}

/// Swaps the selected lines with the line above or below them.
pub fn move_lines(lines: &[String], cursor: Cursor, up: bool) -> Option<LineEdit> {
    let (first, last) = line_span(cursor, lines.len());
    let (from, to) = if up {
        (first.checked_sub(1)?, last)
    } else {
        (first, last + 1)
    };
    let mut moved = lines.get(from..=to)?.to_vec();
    if up {
        moved.rotate_left(1);
    } else {
        moved.rotate_right(1);
    }
    let end = lines.len() - 1;
    let cursor = map_cursor(cursor, |position| {
        let line = if up {
            position.line.saturating_sub(1)
        } else {
            position.line + 1
        };
        if line > end {
            // The selection ended at the start of the last line.
            return Position {
                line: end,
                column: moved.last().map_or(0, String::len),
            };
        }
        Position { line, ..position }
    });
    Some(LineEdit {
        first: from,
        removed: moved.len(),
        lines: moved,
        cursor,
    })
}

pub fn duplicate_lines(lines: &[String], cursor: Cursor) -> Option<LineEdit> {
    let (first, last) = line_span(cursor, lines.len());
    let selected = lines.get(first..=last)?;
    Some(LineEdit {
        first,
        removed: selected.len(),
        lines: [selected, selected].concat(),
        cursor: map_cursor(cursor, |position| Position {
            line: position.line + selected.len(),
            ..position
        }),
    })
}

pub fn delete_lines(lines: &[String], cursor: Cursor) -> Option<LineEdit> {
    let (first, last) = line_span(cursor, lines.len());
    let start_of = |line| Cursor {
        position: Position { line, column: 0 },
        selection: None,
    };
    // One neighbour stays in the edit, so that a line break goes away with the lines.
    if let Some(next) = lines.get(last + 1) {
        return Some(LineEdit {
            first,
            removed: last - first + 2,
            lines: vec![next.clone()],
            cursor: start_of(first),
        });
    }
    if first > 0 {
        return Some(LineEdit {
            first: first - 1,
            removed: last - first + 2,
            lines: vec![lines[first - 1].clone()],
            cursor: start_of(first - 1),
        });
    }
    if lines.iter().all(String::is_empty) && lines.len() <= 1 {
        return None;
    }
    Some(LineEdit {
        first: 0,
        removed: lines.len(),
        lines: vec![String::new()],
        cursor: start_of(0),
    })
}

/// How an edit joins the one before it into a single undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Deleting,
    Other,
}

impl EditKind {
    pub fn of(edit: &Edit) -> Self {
        match edit {
            Edit::Insert(_) => Self::Typing,
            Edit::Backspace | Edit::Delete => Self::Deleting,
            _ => Self::Other,
        }
    }
}

const MAX_STEPS: usize = 1000;
const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug)]
struct Step {
    /// Byte offset of the change in the text.
    at: usize,
    removed: String,
    inserted: String,
    before: Cursor,
    after: Cursor,
    kind: EditKind,
}

/// What was changed in a text, to undo and redo it.
#[derive(Debug)]
pub struct History {
    text: String,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Whether the next edit may join the last step.
    open: bool,
}

impl History {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.to_string(),
            undo: Vec::new(),
            redo: Vec::new(),
            open: false,
        }
    }

    /// The text after the last edit.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Keeps the next edit apart from the last one.
    pub fn end_step(&mut self) {
        self.open = false;
    }

    /// Remembers how the text became `new`.
    pub fn record(&mut self, new: &str, before: Cursor, after: Cursor, kind: EditKind) {
        let Some((at, removed, inserted)) = difference(&self.text, new) else {
            return;
        };
        self.text.replace_range(at..at + removed.len(), &inserted);
        self.redo.clear();

        let joined = self.open
            && self.undo.last_mut().is_some_and(|last| {
                if last.kind != kind {
                    return false;
                }
                match kind {
                    EditKind::Typing if removed.is_empty() => {
                        // A new word is a step of its own.
                        let new_word = last.inserted.ends_with(char::is_whitespace)
                            && !inserted.starts_with(char::is_whitespace);
                        if new_word || at != last.at + last.inserted.len() {
                            return false;
                        }
                        last.inserted.push_str(&inserted);
                    }
                    EditKind::Deleting if inserted.is_empty() && last.inserted.is_empty() => {
                        if at + removed.len() == last.at {
                            last.removed.insert_str(0, &removed);
                            last.at = at;
                        } else if at == last.at {
                            last.removed.push_str(&removed);
                        } else {
                            return false;
                        }
                    }
                    _ => return false,
                }
                last.after = after;
                true
            });
        if !joined {
            self.undo.push(Step {
                at,
                removed,
                inserted,
                before,
                after,
                kind,
            });
            self.forget_oldest();
        }
        self.open = true;
    }

    fn forget_oldest(&mut self) {
        let mut bytes = 0;
        let kept = self
            .undo
            .iter()
            .rev()
            .take(MAX_STEPS)
            .take_while(|step| {
                bytes += step.removed.len() + step.inserted.len();
                bytes <= MAX_BYTES
            })
            .count();
        self.undo.drain(..self.undo.len() - kept);
    }

    /// Returns the text before the last step and the cursor in it.
    pub fn undo(&mut self) -> Option<(String, Cursor)> {
        let step = self.undo.pop()?;
        self.text
            .replace_range(step.at..step.at + step.inserted.len(), &step.removed);
        let cursor = step.before;
        self.redo.push(step);
        self.open = false;
        Some((self.text.clone(), cursor))
    }

    /// Returns the text with the last undone step and the cursor in it.
    pub fn redo(&mut self) -> Option<(String, Cursor)> {
        let step = self.redo.pop()?;
        self.text
            .replace_range(step.at..step.at + step.removed.len(), &step.inserted);
        let cursor = step.after;
        self.undo.push(step);
        self.open = false;
        Some((self.text.clone(), cursor))
    }
}

/// Where two texts differ: the offset, what `old` has there and what `new` has.
/// Neither characters nor line breaks of two bytes are cut in half.
pub fn difference(old: &str, new: &str) -> Option<(usize, String, String)> {
    if old == new {
        return None;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let is_break = |byte: u8| byte == b'\r' || byte == b'\n';
    let cuts = |text: &str, at: usize| {
        let bytes = text.as_bytes();
        !text.is_char_boundary(at)
            || (at > 0 && at < bytes.len() && is_break(bytes[at - 1]) && is_break(bytes[at]))
    };

    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while cuts(old, start) || cuts(new, start) {
        start -= 1;
    }
    let mut same_end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    while cuts(old, a.len() - same_end) || cuts(new, b.len() - same_end) {
        same_end -= 1;
    }
    Some((
        start,
        old[start..a.len() - same_end].to_string(),
        new[start..b.len() - same_end].to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::text_editor::Action;

    const HASH: CommentSyntax = CommentSyntax::Line("#");
    const HTML: CommentSyntax = CommentSyntax::Block("<!--", "-->");

    fn at(line: usize, column: usize) -> Cursor {
        Cursor {
            position: Position { line, column },
            selection: None,
        }
    }

    fn select(from: (usize, usize), to: (usize, usize)) -> Cursor {
        Cursor {
            position: Position {
                line: to.0,
                column: to.1,
            },
            selection: Some(Position {
                line: from.0,
                column: from.1,
            }),
        }
    }

    /// Applies `edit` to `text`, so that the tests can compare whole texts.
    fn applied(text: &str, edit: Option<LineEdit>) -> (String, Cursor) {
        let edit = edit.expect("the command changes something");
        let mut lines = split(text);
        lines.splice(edit.first..edit.first + edit.removed, edit.lines);
        (lines.join("\n"), edit.cursor)
    }

    fn split(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_string).collect()
    }

    #[test]
    fn a_comment_is_added_to_the_line_and_taken_off_again() {
        let text = "a\n  b = 1\nc";
        let (commented, cursor) = applied(text, toggle_comment(&split(text), at(1, 4), HASH));
        assert_eq!(commented, "a\n  # b = 1\nc");
        assert_eq!(cursor, at(1, 6));
        let (back, cursor) = applied(&commented, toggle_comment(&split(&commented), cursor, HASH));
        assert_eq!((back.as_str(), cursor), (text, at(1, 4)));
        // Comments without a space after the sign are comments too.
        let (bare, _) = applied("#x", toggle_comment(&["#x".into()], at(0, 0), HASH));
        assert_eq!(bare, "x");
    }

    #[test]
    fn commenting_lines_lines_up_and_skips_empty_ones() {
        let text = "if x:\n    y\n\n  z\nend";
        // The selection ends at the start of "end", which is therefore not part of it.
        let cursor = select((1, 2), (4, 0));
        let (out, after) = applied(text, toggle_comment(&split(text), cursor, HASH));
        assert_eq!(out, "if x:\n  #   y\n\n  # z\nend");
        assert_eq!(after, select((1, 4), (4, 0)));
        // One line without a comment is enough to comment all of them again.
        let mixed = "# a\nb";
        let (out, _) = applied(
            mixed,
            toggle_comment(&split(mixed), select((0, 0), (1, 1)), HASH),
        );
        assert_eq!(out, "# # a\n# b");
    }

    #[test]
    fn block_comments_wrap_each_line_and_never_nest() {
        let text = "<p>hi</p>\n  <br>";
        let all = select((0, 0), (1, 6));
        let (out, cursor) = applied(text, toggle_comment(&split(text), all, HTML));
        assert_eq!(out, "<!-- <p>hi</p> -->\n  <!-- <br> -->");
        let (back, _) = applied(&out, toggle_comment(&split(&out), cursor, HTML));
        assert_eq!(back, text);
        // A second `-->` would end the comment too early.
        assert_eq!(
            toggle_comment(&["a <!-- b --> c".into()], at(0, 0), HTML),
            None
        );
    }

    #[test]
    fn lines_are_indented_and_outdented_with_their_selection() {
        let text = "a\n\n  b";
        let (out, cursor) = applied(text, indent(&split(text), select((0, 0), (2, 3)), "  "));
        assert_eq!(out, "  a\n\n    b");
        assert_eq!(cursor, select((0, 2), (2, 5)));
        let (back, cursor) = applied(&out, outdent(&split(&out), cursor, "  "));
        assert_eq!((back.as_str(), cursor), (text, select((0, 0), (2, 3))));
        let (tab, _) = applied("\tx", outdent(&["\tx".into()], at(0, 1), "    "));
        assert_eq!(tab, "x");
        assert_eq!(outdent(&["x".into()], at(0, 0), "  "), None);
    }

    #[test]
    fn lines_move_and_stop_at_the_ends_of_the_file() {
        let text = "a\nb\nc\nd";
        let sel = select((1, 0), (2, 1));
        let (up, cursor) = applied(text, move_lines(&split(text), sel, true));
        assert_eq!(
            (up.as_str(), cursor),
            ("b\nc\na\nd", select((0, 0), (1, 1)))
        );
        let (down, cursor) = applied(text, move_lines(&split(text), sel, false));
        assert_eq!(
            (down.as_str(), cursor),
            ("a\nd\nb\nc", select((2, 0), (3, 1)))
        );
        assert_eq!(move_lines(&split(text), at(0, 0), true), None);
        assert_eq!(move_lines(&split(text), at(3, 0), false), None);
    }

    #[test]
    fn lines_are_duplicated_below_and_deleted() {
        let text = "a\nb\nc";
        let (out, cursor) = applied(text, duplicate_lines(&split(text), at(1, 1)));
        assert_eq!((out.as_str(), cursor), ("a\nb\nb\nc", at(2, 1)));
        let (out, cursor) = applied(text, delete_lines(&split(text), at(1, 1)));
        assert_eq!((out.as_str(), cursor), ("a\nc", at(1, 0)));
        let (out, cursor) = applied(text, delete_lines(&split(text), at(2, 1)));
        assert_eq!((out.as_str(), cursor), ("a\nb", at(1, 0)));
        let (out, cursor) = applied("x", delete_lines(&split("x"), at(0, 1)));
        assert_eq!((out.as_str(), cursor), ("", at(0, 0)));
    }

    #[test]
    fn history_joins_typing_and_undoes_the_rest_step_by_step() {
        let mut history = History::new("x");
        history.record("xa", at(0, 1), at(0, 2), EditKind::Typing);
        history.record("xab", at(0, 2), at(0, 3), EditKind::Typing);
        history.record("xab\nQ", at(0, 3), at(1, 1), EditKind::Other);
        assert_eq!(history.undo(), Some(("xab".into(), at(0, 3))));
        assert_eq!(history.undo(), Some(("x".into(), at(0, 1))));
        assert_eq!(history.undo(), None);
        assert_eq!(history.redo(), Some(("xab".into(), at(0, 3))));
        assert!(history.can_undo() && history.can_redo());
        // A new edit drops what could be redone.
        history.record("xa", at(0, 3), at(0, 2), EditKind::Deleting);
        assert!(!history.can_redo());
        assert_eq!(history.text(), "xa");
    }

    #[test]
    fn typing_after_moving_the_cursor_is_a_step_of_its_own() {
        let mut history = History::new("");
        history.record("a", at(0, 0), at(0, 1), EditKind::Typing);
        history.end_step();
        history.record("ab", at(0, 1), at(0, 2), EditKind::Typing);
        assert_eq!(history.undo(), Some(("a".into(), at(0, 1))));
        // Backspace joins as well, also over characters of several bytes.
        let mut history = History::new("aé🚀");
        history.record("aé", at(0, 7), at(0, 3), EditKind::Deleting);
        history.record("a", at(0, 3), at(0, 1), EditKind::Deleting);
        assert_eq!(history.undo(), Some(("aé🚀".into(), at(0, 7))));
        assert_eq!(history.undo(), None);
    }

    #[test]
    fn history_forgets_the_oldest_steps_when_it_gets_large() {
        let mut history = History::new("");
        for i in 0..MAX_STEPS + 5 {
            history.record(&format!("{i}"), at(0, 0), at(0, 0), EditKind::Other);
        }
        let mut undone = 0;
        while history.undo().is_some() {
            undone += 1;
        }
        assert_eq!(undone, MAX_STEPS);
        assert_eq!(history.text(), "4");
    }

    #[test]
    fn differences_never_cut_characters_or_line_breaks() {
        let diff = |old, new| {
            let (at, removed, inserted) = difference(old, new).expect("they differ");
            (at, removed, inserted)
        };
        // "é" and "è" start with the same byte.
        assert_eq!(diff("aé", "aè"), (1, "é".into(), "è".into()));
        assert_eq!(diff("a\r\nb", "a\nb"), (1, "\r\n".into(), "\n".into()));
        assert_eq!(diff("aa", "aaa"), (2, "".into(), "a".into()));
        assert_eq!(difference("a", "a"), None);
    }

    #[test]
    fn only_typing_and_erasing_join() {
        assert_eq!(EditKind::of(&Edit::Insert('a')), EditKind::Typing);
        assert_eq!(EditKind::of(&Edit::Backspace), EditKind::Deleting);
        assert_eq!(EditKind::of(&Edit::Enter), EditKind::Other);
        assert!(Action::Edit(Edit::Enter).is_edit());
    }
}
