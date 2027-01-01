//! Web addresses in the output of a terminal.
//!
//! Only an address that can be read on the screen is a link. Hidden link targets (OSC 8)
//! are ignored on purpose: a server could show one address and open another.

use std::process::{Command, Stdio};

use gema_term::{RenderedCell, TerminalSnapshot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    /// Row, first column and the column after the last one, for each line that it covers.
    pub spans: Vec<(usize, usize, usize)>,
}

/// The address at a cell, also when it is wrapped over several lines. Cells that are not
/// `readable` end it: text in the colour of the background would change where it leads.
pub fn link_at(
    snapshot: &TerminalSnapshot,
    (col, row): (usize, usize),
    readable: impl Fn(&RenderedCell) -> bool,
) -> Option<Link> {
    let wraps = |row: usize| snapshot.wrapped.get(row).copied().unwrap_or(false);
    let first = (0..row).rev().take_while(|above| wraps(*above)).count();
    let first = row - first;
    let last = (row..snapshot.rows.len()).find(|below| !wraps(*below));

    let mut text = Vec::new();
    for line in first..=last.unwrap_or(snapshot.rows.len().saturating_sub(1)) {
        for (column, cell) in snapshot.rows.get(line)?.iter().enumerate() {
            if !cell.wide_char_spacer {
                let ch = if readable(cell) { cell.ch } else { ' ' };
                text.push((ch, line, column));
            }
        }
    }
    let chars: Vec<char> = text.iter().map(|(ch, ..)| *ch).collect();
    let at = text
        .iter()
        .position(|cell| (cell.1, cell.2) == (row, col))?;
    let (start, end) = find_links(&chars)
        .into_iter()
        .find(|(start, end)| (*start..*end).contains(&at))?;
    if last.is_none() && end == chars.len() {
        return None; // The rest is below the screen.
    }

    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (_, line, column) in &text[start..end] {
        match spans.last_mut().filter(|span| span.0 == *line) {
            Some(span) => span.2 = column + 1,
            None => spans.push((*line, *column, column + 1)),
        }
    }
    Some(Link {
        url: chars[start..end].iter().collect(),
        spans,
    })
}

fn find_links(text: &[char]) -> Vec<(usize, usize)> {
    let mut links = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let after_word = start > 0 && text[start - 1].is_alphanumeric();
        let scheme = ["https://", "http://"]
            .into_iter()
            .find(|scheme| starts_with(&text[start..], scheme));
        let Some(scheme) = scheme.filter(|_| !after_word) else {
            start += 1;
            continue;
        };
        let host = start + scheme.len();
        let length = text[host..].iter().take_while(|ch| is_url(**ch)).count();
        let end = trim_end(text, host, host + length);
        let has_host = text[host..end]
            .first()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || *ch == '[');
        // "https://bank.example@other.example" leads to the second name.
        let has_user = text[host..end]
            .iter()
            .take_while(|ch| !matches!(ch, '/' | '?' | '#'))
            .any(|ch| *ch == '@');
        if has_host && !has_user {
            links.push((start, end));
        }
        start = host + length;
    }
    links
}

fn starts_with(text: &[char], prefix: &str) -> bool {
    text.len() >= prefix.len()
        && prefix
            .chars()
            .zip(text)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Letters of other scripts end an address, so that look-alikes cannot hide in it.
fn is_url(ch: char) -> bool {
    ch.is_ascii_graphic()
        && !matches!(
            ch,
            '<' | '>' | '"' | '\'' | '`' | '{' | '}' | '|' | '\\' | '^'
        )
}

/// Leaves out the punctuation of the sentence around the address.
fn trim_end(text: &[char], start: usize, mut end: usize) -> usize {
    while end > start {
        let count = |ch| text[start..end].iter().filter(|c| **c == ch).count();
        let drop = match text[end - 1] {
            '.' | ',' | ';' | ':' | '!' | '?' | '*' => true,
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            _ => false,
        };
        if !drop {
            break;
        }
        end -= 1;
    }
    end
}

/// The server of an address for a menu. A long name keeps its end, which says whose it is.
pub fn shown_host(url: &str) -> String {
    let host = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host: Vec<char> = host
        .chars()
        .take_while(|ch| !matches!(ch, '/' | '?' | '#'))
        .collect();
    match host.len().checked_sub(32) {
        Some(extra) if extra > 0 => format!("…{}", host[extra..].iter().collect::<String>()),
        _ => host.into_iter().collect(),
    }
}

/// Opens an address from [`link_at`] in the browser of the user. Waits for the starter.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    let chars: Vec<char> = url.chars().collect();
    if find_links(&chars) != [(0, chars.len())] {
        return Err("This is not a web address".to_string());
    }
    // No shell reads the address, so nothing in it can become a command.
    let mut command = if cfg!(windows) {
        let mut command = Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else if cfg!(target_os = "macos") {
        Command::new("/usr/bin/open")
    } else {
        Command::new("xdg-open")
    };
    let status = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|err| format!("The browser could not be started: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("The browser could not be started".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gema_core::TermSize;
    use gema_term::TerminalEngine;

    fn screen(cols: u16, rows: u16, output: &str) -> TerminalSnapshot {
        let mut engine = TerminalEngine::new(TermSize::new(cols, rows).expect("size"), 100);
        engine.feed(output.as_bytes());
        engine.snapshot()
    }

    fn first_link(text: &str) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        let (start, end) = *find_links(&chars).first()?;
        Some(chars[start..end].iter().collect())
    }

    #[test]
    fn addresses_are_found_without_the_text_around_them() {
        for (text, url) in [
            ("see https://a.b/c.", "https://a.b/c"),
            ("(http://a.b/x_(y))", "http://a.b/x_(y)"),
            ("'https://a.b/?q=1&r=%20#z'", "https://a.b/?q=1&r=%20#z"),
            ("<HTTPS://a.b:8443/>", "HTTPS://a.b:8443/"),
            ("http://[::1]:80/", "http://[::1]:80/"),
            ("https://a.b/дом", "https://a.b/"),
        ] {
            assert_eq!(first_link(text).as_deref(), Some(url), "{text}");
        }
        for text in [
            "https://",
            "xhttp://a.b",
            "file:///etc/passwd",
            "javascript:x",
            "https://-",
            "https://bank.example@other.example/",
        ] {
            assert_eq!(first_link(text), None, "{text}");
        }
    }

    #[test]
    fn a_wrapped_address_is_one_link() {
        let snapshot = screen(20, 5, "go https://example.com/a/long/path now\r\n");
        let link = link_at(&snapshot, (2, 1), |_| true).expect("second line");
        assert_eq!(link.url, "https://example.com/a/long/path");
        assert_eq!(link.spans, [(0, 3, 20), (1, 0, 14)]);
        assert_eq!(link_at(&snapshot, (5, 0), |_| true), Some(link));
        assert_eq!(link_at(&snapshot, (0, 0), |_| true), None);
        assert_eq!(link_at(&snapshot, (16, 1), |_| true), None);
    }

    #[test]
    fn lines_that_only_touch_are_not_joined() {
        let snapshot = screen(13, 3, "https://a.b/c\r\nnext");
        assert_eq!(
            link_at(&snapshot, (0, 0), |_| true).expect("link").url,
            "https://a.b/c"
        );
        assert_eq!(link_at(&snapshot, (0, 1), |_| true), None);
    }

    #[test]
    fn an_address_that_goes_on_below_the_screen_is_not_opened() {
        let mut engine = TerminalEngine::new(TermSize::new(10, 2).expect("size"), 100);
        engine.feed(b"x\r\nhttps://example.com/abcdef/ghi");
        engine.scroll_display(2);
        let snapshot = engine.snapshot();
        assert!(snapshot.wrapped[1]);
        assert_eq!(link_at(&snapshot, (0, 1), |_| true), None);
    }

    #[test]
    fn unreadable_text_does_not_become_a_part_of_the_address() {
        let snapshot = screen(40, 2, "https://a.example\x1b[30;40m.evil.test\x1b[0m/x");
        let readable = |cell: &RenderedCell| cell.fg != cell.bg;
        let link = link_at(&snapshot, (3, 0), readable).expect("link");
        assert_eq!(link.url, "https://a.example");
    }

    #[test]
    fn the_menu_shows_where_an_address_leads() {
        assert_eq!(shown_host("https://a.b:8443/c?d"), "a.b:8443");
        let long = format!("https://bank.example.{}.evil.test/", "x".repeat(40));
        let shown = shown_host(&long);
        assert!(shown.starts_with('…') && shown.ends_with("xx.evil.test"));
        assert_eq!(shown.chars().count(), 33);
    }

    #[test]
    fn a_hidden_target_is_ignored() {
        let snapshot = screen(40, 2, "\x1b]8;;https://evil.example\x07click\x1b]8;;\x07");
        assert_eq!(link_at(&snapshot, (1, 0), |_| true), None);
    }

    #[test]
    fn only_web_addresses_reach_the_browser() {
        for url in [
            "file:///etc/passwd",
            "--help",
            "https://a.b c",
            "https://a.b\n",
        ] {
            assert!(open_in_browser(url).is_err(), "{url}");
        }
    }
}
