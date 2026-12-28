//! Built-in, zero-dependency syntax highlighter and language metadata for the
//! pop-out SFTP code editor.

use iced::advanced::text::highlighter::{self, Highlighter};
use iced::{Color, Font};
use std::ops::Range;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeLanguage {
    Rust,
    TypeScript,
    JavaScript,
    Python,
    Go,
    CStyle,
    Json,
    Toml,
    Yaml,
    IniConfig,
    Shell,
    RouterOs,
    Markup,
    Css,
    Sql,
    Markdown,
    PlainText,
}

/// How a language marks lines as comments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentSyntax {
    Line(&'static str),
    Block(&'static str, &'static str),
}

/// The comment syntax of a file, or `None` when it has no comments or is unknown.
pub fn comment_syntax(filename: &str) -> Option<CommentSyntax> {
    let name = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(filename)
        .to_ascii_lowercase();
    let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    match extension {
        "jsonc" | "scss" | "less" => return Some(CommentSyntax::Line("//")),
        "ini" => return Some(CommentSyntax::Line(";")),
        "lua" | "hs" => return Some(CommentSyntax::Line("--")),
        // Files that the highlighter does not know.
        "rb" | "pl" | "r" | "ps1" | "tf" | "list" | "rules" => {
            return Some(CommentSyntax::Line("#"))
        }
        _ => {}
    }
    match CodeLanguage::from_filename(filename) {
        CodeLanguage::Rust
        | CodeLanguage::TypeScript
        | CodeLanguage::JavaScript
        | CodeLanguage::Go
        | CodeLanguage::CStyle => Some(CommentSyntax::Line("//")),
        CodeLanguage::Python
        | CodeLanguage::Toml
        | CodeLanguage::Yaml
        | CodeLanguage::IniConfig
        | CodeLanguage::Shell
        | CodeLanguage::RouterOs => Some(CommentSyntax::Line("#")),
        CodeLanguage::Sql => Some(CommentSyntax::Line("--")),
        CodeLanguage::Css => Some(CommentSyntax::Block("/*", "*/")),
        CodeLanguage::Markup | CodeLanguage::Markdown => Some(CommentSyntax::Block("<!--", "-->")),
        CodeLanguage::PlainText
            if matches!(name.as_str(), "gemfile" | "rakefile" | "vagrantfile") =>
        {
            Some(CommentSyntax::Line("#"))
        }
        CodeLanguage::Json | CodeLanguage::PlainText => None,
    }
}

impl CodeLanguage {
    pub fn from_filename(filename: &str) -> Self {
        let basename = Path::new(filename)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(filename)
            .to_ascii_lowercase();

        if matches!(
            basename.as_str(),
            "dockerfile"
                | "containerfile"
                | "makefile"
                | ".bashrc"
                | ".zshrc"
                | ".profile"
                | ".bash_profile"
        ) {
            return Self::Shell;
        }
        if matches!(
            basename.as_str(),
            "hosts" | "sshd_config" | "ssh_config" | "fstab" | "crontab" | ".env" | ".gitignore"
        ) || basename.starts_with(".env.")
        {
            return Self::IniConfig;
        }
        if basename == "cargo.lock" {
            return Self::Toml;
        }

        let ext = Path::new(filename)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "rs" => Self::Rust,
            "ts" | "tsx" | "mts" | "cts" => Self::TypeScript,
            "js" | "jsx" | "mjs" | "cjs" => Self::JavaScript,
            "py" | "pyi" => Self::Python,
            "go" => Self::Go,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "java" | "cs" | "php" | "swift" | "kt" => {
                Self::CStyle
            }
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "conf" | "ini" | "cfg" | "env" | "service" | "timer" | "socket" | "properties"
            | "cnf" => Self::IniConfig,
            "sh" | "bash" | "zsh" | "fish" | "ksh" => Self::Shell,
            "rsc" => Self::RouterOs,
            "html" | "htm" | "xml" | "svg" | "xhtml" => Self::Markup,
            "css" | "scss" | "less" => Self::Css,
            "sql" => Self::Sql,
            "md" | "markdown" => Self::Markdown,
            _ => Self::PlainText,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::TypeScript => "TypeScript",
            Self::JavaScript => "JavaScript",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::CStyle => "C / C++ / Code",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Yaml => "YAML",
            Self::IniConfig => "Config",
            Self::Shell => "Shell",
            Self::RouterOs => "RouterOS",
            Self::Markup => "HTML / XML",
            Self::Css => "CSS",
            Self::Sql => "SQL",
            Self::Markdown => "Markdown",
            Self::PlainText => "Plain Text",
        }
    }

    pub fn indent_unit(self, filename: &str) -> &'static str {
        let basename = Path::new(filename)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(filename)
            .to_ascii_lowercase();
        if basename == "makefile" {
            return "\t";
        }
        match self {
            Self::Rust | Self::Python | Self::Go | Self::CStyle => "    ",
            _ => "  ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeHighlightSettings {
    pub language: CodeLanguage,
    pub dark: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Keyword,
    String,
    Comment,
    Number,
    Key,
    Type,
    Function,
    Variable,
    Tag,
    Heading,
    Constant,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighlightSpan {
    pub color: Color,
}

pub fn token_color(kind: TokenKind, dark: bool) -> Color {
    if dark {
        match kind {
            TokenKind::Keyword => Color::from_rgb8(0xC6, 0x78, 0xDD),
            TokenKind::String => Color::from_rgb8(0x98, 0xC3, 0x79),
            TokenKind::Comment => Color::from_rgb8(0x63, 0x6D, 0x83),
            TokenKind::Number | TokenKind::Constant => Color::from_rgb8(0xD1, 0x9A, 0x66),
            TokenKind::Key | TokenKind::Tag => Color::from_rgb8(0xE0, 0x6C, 0x75),
            TokenKind::Type => Color::from_rgb8(0xE5, 0xC0, 0x7B),
            TokenKind::Function | TokenKind::Heading => Color::from_rgb8(0x61, 0xAF, 0xEF),
            TokenKind::Variable => Color::from_rgb8(0x56, 0xB6, 0xC2),
        }
    } else {
        match kind {
            TokenKind::Keyword => Color::from_rgb8(0x9A, 0x1C, 0xE0),
            TokenKind::String => Color::from_rgb8(0x0A, 0x7E, 0x3C),
            TokenKind::Comment => Color::from_rgb8(0x6E, 0x77, 0x81),
            TokenKind::Number => Color::from_rgb8(0xB3, 0x59, 0x00),
            TokenKind::Key => Color::from_rgb8(0xCF, 0x22, 0x2E),
            TokenKind::Type | TokenKind::Constant => Color::from_rgb8(0x95, 0x38, 0x00),
            TokenKind::Function | TokenKind::Heading => Color::from_rgb8(0x05, 0x50, 0xAE),
            TokenKind::Variable => Color::from_rgb8(0x0A, 0x6B, 0x78),
            TokenKind::Tag => Color::from_rgb8(0x11, 0x63, 0x29),
        }
    }
}

pub fn format_code_highlight(
    span: &HighlightSpan,
    _theme: &iced::Theme,
) -> highlighter::Format<Font> {
    highlighter::Format {
        color: Some(span.color),
        font: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum BlockState {
    #[default]
    Normal,
    BlockComment,
    HtmlComment,
    TripleDoubleQuote,
    TripleSingleQuote,
}

pub struct CodeHighlighter {
    settings: CodeHighlightSettings,
    current_line: usize,
    line_states: Vec<BlockState>,
}

impl Highlighter for CodeHighlighter {
    type Settings = CodeHighlightSettings;
    type Highlight = HighlightSpan;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, HighlightSpan)>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            settings: *settings,
            current_line: 0,
            line_states: Vec::new(),
        }
    }

    fn update(&mut self, new_settings: &Self::Settings) {
        if *new_settings != self.settings {
            self.settings = *new_settings;
            self.current_line = 0;
            self.line_states.clear();
        }
    }

    fn change_line(&mut self, line: usize) {
        self.current_line = self.current_line.min(line);
        self.line_states.truncate(self.current_line);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let entry_state = self
            .current_line
            .checked_sub(1)
            .and_then(|prev| self.line_states.get(prev).copied())
            .unwrap_or(BlockState::Normal);

        let (tokens, exit_state) = tokenize_line(line, self.settings.language, entry_state);
        if self.current_line < self.line_states.len() {
            self.line_states[self.current_line] = exit_state;
        } else {
            self.line_states.push(exit_state);
        }
        self.current_line += 1;

        let dark = self.settings.dark;
        let spans: Vec<(Range<usize>, HighlightSpan)> = tokens
            .into_iter()
            .filter(|(r, _)| {
                r.start < r.end
                    && r.end <= line.len()
                    && line.is_char_boundary(r.start)
                    && line.is_char_boundary(r.end)
            })
            .map(|(range, kind)| {
                (
                    range,
                    HighlightSpan {
                        color: token_color(kind, dark),
                    },
                )
            })
            .collect();
        spans.into_iter()
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
}

fn push_span(out: &mut Vec<(Range<usize>, TokenKind)>, range: Range<usize>, kind: TokenKind) {
    if range.start < range.end {
        if let Some((last_range, _)) = out.last() {
            if range.start < last_range.end {
                return;
            }
        }
        out.push((range, kind));
    }
}

fn next_char(s: &str, idx: usize) -> Option<(usize, char)> {
    s.get(idx..)
        .and_then(|tail| tail.chars().next().map(|c| (idx + c.len_utf8(), c)))
}

fn scan_quoted(s: &str, start: usize, quote: char) -> usize {
    let mut i = start + quote.len_utf8();
    let mut esc = false;
    while let Some((next, ch)) = next_char(s, i) {
        i = next;
        if esc {
            esc = false;
            continue;
        }
        if ch == '\\' && quote != '\'' {
            esc = true;
            continue;
        }
        if ch == '\\' && quote == '\'' {
            esc = true;
            continue;
        }
        if ch == quote {
            break;
        }
    }
    i
}

fn scan_triple_quote(s: &str, mut i: usize, delim: &str) -> (usize, bool) {
    while i < s.len() {
        if s[i..].starts_with('\\') {
            if let Some((next, _)) = next_char(s, i) {
                i = next;
                if let Some((next2, _)) = next_char(s, i) {
                    i = next2;
                }
                continue;
            }
        }
        if s[i..].starts_with(delim) {
            return (i + delim.len(), true);
        }
        if let Some((next, _)) = next_char(s, i) {
            i = next;
        } else {
            break;
        }
    }
    (s.len(), false)
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_ident_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

fn supports_slash_comments(lang: CodeLanguage) -> bool {
    matches!(
        lang,
        CodeLanguage::Rust
            | CodeLanguage::TypeScript
            | CodeLanguage::JavaScript
            | CodeLanguage::Go
            | CodeLanguage::CStyle
            | CodeLanguage::Css
            | CodeLanguage::Json
    )
}

fn supports_hash_comments(lang: CodeLanguage) -> bool {
    matches!(
        lang,
        CodeLanguage::Python
            | CodeLanguage::Shell
            | CodeLanguage::Toml
            | CodeLanguage::Yaml
            | CodeLanguage::IniConfig
            | CodeLanguage::RouterOs
    )
}

fn tokenize_line(
    line: &str,
    lang: CodeLanguage,
    entry: BlockState,
) -> (Vec<(Range<usize>, TokenKind)>, BlockState) {
    let mut out = Vec::new();
    let len = line.len();
    if len == 0 {
        return (out, entry);
    }

    let mut i = 0usize;
    match entry {
        BlockState::BlockComment => {
            if let Some(end_rel) = line.find("*/") {
                let end = end_rel + 2;
                push_span(&mut out, 0..end, TokenKind::Comment);
                i = end;
            } else {
                push_span(&mut out, 0..len, TokenKind::Comment);
                return (out, BlockState::BlockComment);
            }
        }
        BlockState::HtmlComment => {
            if let Some(end_rel) = line.find("-->") {
                let end = end_rel + 3;
                push_span(&mut out, 0..end, TokenKind::Comment);
                i = end;
            } else {
                push_span(&mut out, 0..len, TokenKind::Comment);
                return (out, BlockState::HtmlComment);
            }
        }
        BlockState::TripleDoubleQuote => {
            let (end, closed) = scan_triple_quote(line, 0, "\"\"\"");
            push_span(&mut out, 0..end, TokenKind::String);
            if !closed {
                return (out, BlockState::TripleDoubleQuote);
            }
            i = end;
        }
        BlockState::TripleSingleQuote => {
            let (end, closed) = scan_triple_quote(line, 0, "'''");
            push_span(&mut out, 0..end, TokenKind::String);
            if !closed {
                return (out, BlockState::TripleSingleQuote);
            }
            i = end;
        }
        BlockState::Normal => {}
    }

    if lang == CodeLanguage::PlainText {
        return (out, BlockState::Normal);
    }

    if lang == CodeLanguage::Markdown {
        tokenize_markdown(line, &mut out);
        return (out, BlockState::Normal);
    }

    let trimmed_start = line.len() - line.trim_start().len();
    if matches!(lang, CodeLanguage::Toml | CodeLanguage::IniConfig)
        && i <= trimmed_start
        && line[trimmed_start..].starts_with('[')
    {
        if let Some(close_rel) = line[trimmed_start..].find(']') {
            let end = trimmed_start + close_rel + 1;
            let end = if line[end..].starts_with(']') {
                end + 1
            } else {
                end
            };
            push_span(&mut out, trimmed_start..end, TokenKind::Heading);
            i = end;
        }
    }

    while i < len {
        let rest = &line[i..];

        // Comments
        if supports_slash_comments(lang) && rest.starts_with("//") {
            push_span(&mut out, i..len, TokenKind::Comment);
            return (out, BlockState::Normal);
        }
        if supports_slash_comments(lang) && rest.starts_with("/*") {
            if let Some(end_rel) = rest[2..].find("*/") {
                let end = i + 2 + end_rel + 2;
                push_span(&mut out, i..end, TokenKind::Comment);
                i = end;
                continue;
            } else {
                push_span(&mut out, i..len, TokenKind::Comment);
                return (out, BlockState::BlockComment);
            }
        }
        if lang == CodeLanguage::Markup && rest.starts_with("<!--") {
            if let Some(end_rel) = rest[4..].find("-->") {
                let end = i + 4 + end_rel + 3;
                push_span(&mut out, i..end, TokenKind::Comment);
                i = end;
                continue;
            } else {
                push_span(&mut out, i..len, TokenKind::Comment);
                return (out, BlockState::HtmlComment);
            }
        }
        if lang == CodeLanguage::Sql && rest.starts_with("--") {
            push_span(&mut out, i..len, TokenKind::Comment);
            return (out, BlockState::Normal);
        }
        if supports_hash_comments(lang) && rest.starts_with('#') {
            push_span(&mut out, i..len, TokenKind::Comment);
            return (out, BlockState::Normal);
        }
        if lang == CodeLanguage::IniConfig && rest.starts_with(';') && line[..i].trim().is_empty() {
            push_span(&mut out, i..len, TokenKind::Comment);
            return (out, BlockState::Normal);
        }

        // Triple quoted Python strings
        if lang == CodeLanguage::Python && rest.starts_with("\"\"\"") {
            let (end, closed) = scan_triple_quote(line, i + 3, "\"\"\"");
            push_span(&mut out, i..end, TokenKind::String);
            if !closed {
                return (out, BlockState::TripleDoubleQuote);
            }
            i = end;
            continue;
        }
        if lang == CodeLanguage::Python && rest.starts_with("'''") {
            let (end, closed) = scan_triple_quote(line, i + 3, "'''");
            push_span(&mut out, i..end, TokenKind::String);
            if !closed {
                return (out, BlockState::TripleSingleQuote);
            }
            i = end;
            continue;
        }

        // Quoted strings
        if rest.starts_with('"') {
            let end = scan_quoted(line, i, '"');
            let kind = if lang == CodeLanguage::Json && line[end..].trim_start().starts_with(':') {
                TokenKind::Key
            } else {
                TokenKind::String
            };
            push_span(&mut out, i..end, kind);
            i = end;
            continue;
        }
        if rest.starts_with('\'') && lang != CodeLanguage::Rust {
            let end = scan_quoted(line, i, '\'');
            push_span(&mut out, i..end, TokenKind::String);
            i = end;
            continue;
        }
        if rest.starts_with('`')
            && matches!(
                lang,
                CodeLanguage::JavaScript
                    | CodeLanguage::TypeScript
                    | CodeLanguage::Go
                    | CodeLanguage::Shell
                    | CodeLanguage::Sql
            )
        {
            let end = scan_quoted(line, i, '`');
            push_span(&mut out, i..end, TokenKind::String);
            i = end;
            continue;
        }

        // CSS hex colors (#abc / #aabbcc)
        if lang == CodeLanguage::Css && rest.starts_with('#') {
            let mut end = i + 1;
            while let Some((next, ch)) = next_char(line, end) {
                if ch.is_ascii_hexdigit() {
                    end = next;
                } else {
                    break;
                }
            }
            if end > i + 1 {
                push_span(&mut out, i..end, TokenKind::Constant);
                i = end;
                continue;
            }
        }

        // Markup <tag and </tag
        if lang == CodeLanguage::Markup && rest.starts_with('<') {
            let mut end = i + 1;
            if line[end..].starts_with('/')
                || line[end..].starts_with('!')
                || line[end..].starts_with('?')
            {
                end += 1;
            }
            let name_start = end;
            while let Some((next, ch)) = next_char(line, end) {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == ':' {
                    end = next;
                } else {
                    break;
                }
            }
            if end > name_start {
                push_span(&mut out, i..end, TokenKind::Tag);
                i = end;
                continue;
            }
        }

        // Shell / PHP / CStyle variables: $VAR or ${VAR}
        if rest.starts_with('$')
            && matches!(
                lang,
                CodeLanguage::Shell
                    | CodeLanguage::RouterOs
                    | CodeLanguage::CStyle
                    | CodeLanguage::JavaScript
                    | CodeLanguage::TypeScript
            )
        {
            let mut end = i + 1;
            if line[end..].starts_with('{') {
                if let Some(close_rel) = line[end..].find('}') {
                    end += close_rel + 1;
                    push_span(&mut out, i..end, TokenKind::Variable);
                    i = end;
                    continue;
                }
            } else {
                while let Some((next, ch)) = next_char(line, end) {
                    if ch.is_ascii_alphanumeric() || ch == '_' {
                        end = next;
                    } else {
                        break;
                    }
                }
                if end > i + 1 {
                    push_span(&mut out, i..end, TokenKind::Variable);
                    i = end;
                    continue;
                }
            }
        }

        // RouterOS /path command prefix (at start of line or after whitespace)
        if lang == CodeLanguage::RouterOs
            && rest.starts_with('/')
            && (i == 0
                || line[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace))
        {
            let mut end = i + 1;
            while let Some((next, ch)) = next_char(line, end) {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '/' {
                    end = next;
                } else {
                    break;
                }
            }
            if end > i + 1 {
                push_span(&mut out, i..end, TokenKind::Keyword);
                i = end;
                continue;
            }
        }

        let Some((next, ch)) = next_char(line, i) else {
            break;
        };

        // Numbers & IP addresses / CSS units (only at token boundary)
        let prev_is_ident = i > 0
            && line[..i]
                .chars()
                .next_back()
                .is_some_and(|p| p.is_ascii_alphanumeric() || p == '_');
        if ch.is_ascii_digit() && !prev_is_ident {
            let mut end = next;
            while let Some((n2, c2)) = next_char(line, end) {
                if c2.is_ascii_alphanumeric() || c2 == '.' || c2 == '_' || c2 == '%' {
                    end = n2;
                } else {
                    break;
                }
            }
            push_span(&mut out, i..end, TokenKind::Number);
            i = end;
            continue;
        }

        // Identifiers, keywords, keys, functions, types
        if is_ident_start(ch) && !prev_is_ident {
            let mut end = next;
            while let Some((n2, c2)) = next_char(line, end) {
                if is_ident_continue(c2) && (c2 != '-' || !is_operator_hyphen(lang)) {
                    end = n2;
                } else {
                    break;
                }
            }
            let word = &line[i..end];
            if let Some(kind) = classify_identifier(word, lang, &line[..i], &line[end..]) {
                push_span(&mut out, i..end, kind);
            }
            i = end;
            continue;
        }

        i = next;
    }

    (out, BlockState::Normal)
}

fn is_operator_hyphen(lang: CodeLanguage) -> bool {
    matches!(
        lang,
        CodeLanguage::Rust
            | CodeLanguage::Python
            | CodeLanguage::Go
            | CodeLanguage::CStyle
            | CodeLanguage::JavaScript
            | CodeLanguage::TypeScript
            | CodeLanguage::Sql
    )
}

fn classify_identifier(
    word: &str,
    lang: CodeLanguage,
    before: &str,
    after: &str,
) -> Option<TokenKind> {
    if is_constant(word, lang) {
        return Some(TokenKind::Constant);
    }
    if is_keyword(word, lang) {
        return Some(TokenKind::Keyword);
    }

    let after_trim = after.trim_start();
    match lang {
        CodeLanguage::Toml | CodeLanguage::IniConfig | CodeLanguage::RouterOs => {
            if after_trim.starts_with('=') {
                return Some(TokenKind::Key);
            }
            if lang == CodeLanguage::IniConfig && before.trim().is_empty() && !after_trim.is_empty()
            {
                // Directives like nginx `server_name example.com;` or `listen 80;`
                return Some(TokenKind::Keyword);
            }
        }
        CodeLanguage::Yaml => {
            if after_trim.starts_with(':') {
                return Some(TokenKind::Key);
            }
        }
        CodeLanguage::Css => {
            if after_trim.starts_with(':') {
                return Some(TokenKind::Key);
            }
        }
        CodeLanguage::Markup if after_trim.starts_with('=') => {
            return Some(TokenKind::Key);
        }
        _ => {}
    }

    if after_trim.starts_with('(') || (lang == CodeLanguage::Rust && after.starts_with('!')) {
        return Some(TokenKind::Function);
    }

    if matches!(
        lang,
        CodeLanguage::Rust
            | CodeLanguage::TypeScript
            | CodeLanguage::JavaScript
            | CodeLanguage::Python
            | CodeLanguage::Go
            | CodeLanguage::CStyle
    ) && word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
    {
        return Some(TokenKind::Type);
    }

    None
}

fn is_constant(word: &str, lang: CodeLanguage) -> bool {
    if lang == CodeLanguage::Sql {
        return matches!(
            word.to_ascii_uppercase().as_str(),
            "TRUE" | "FALSE" | "NULL"
        );
    }
    matches!(
        word,
        "true"
            | "false"
            | "null"
            | "nil"
            | "None"
            | "Some"
            | "Ok"
            | "Err"
            | "True"
            | "False"
            | "undefined"
            | "yes"
            | "no"
            | "on"
            | "off"
    )
}

fn is_keyword(word: &str, lang: CodeLanguage) -> bool {
    match lang {
        CodeLanguage::Rust => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "pub"
                | "struct"
                | "enum"
                | "impl"
                | "trait"
                | "type"
                | "use"
                | "mod"
                | "crate"
                | "super"
                | "self"
                | "Self"
                | "match"
                | "if"
                | "else"
                | "for"
                | "while"
                | "loop"
                | "break"
                | "continue"
                | "return"
                | "async"
                | "await"
                | "move"
                | "ref"
                | "where"
                | "const"
                | "static"
                | "unsafe"
                | "as"
                | "in"
                | "dyn"
        ),
        CodeLanguage::TypeScript | CodeLanguage::JavaScript => matches!(
            word,
            "function"
                | "const"
                | "let"
                | "var"
                | "return"
                | "if"
                | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "break"
                | "continue"
                | "import"
                | "export"
                | "from"
                | "async"
                | "await"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "new"
                | "class"
                | "extends"
                | "implements"
                | "interface"
                | "type"
                | "enum"
                | "typeof"
                | "in"
                | "of"
                | "this"
        ),
        CodeLanguage::Python => matches!(
            word,
            "def"
                | "class"
                | "return"
                | "if"
                | "elif"
                | "else"
                | "for"
                | "while"
                | "break"
                | "continue"
                | "import"
                | "from"
                | "as"
                | "with"
                | "try"
                | "except"
                | "finally"
                | "raise"
                | "async"
                | "await"
                | "pass"
                | "yield"
                | "lambda"
                | "and"
                | "or"
                | "not"
                | "in"
                | "is"
                | "global"
                | "nonlocal"
        ),
        CodeLanguage::Go => matches!(
            word,
            "package"
                | "import"
                | "func"
                | "var"
                | "const"
                | "type"
                | "struct"
                | "interface"
                | "map"
                | "chan"
                | "go"
                | "defer"
                | "select"
                | "if"
                | "else"
                | "for"
                | "range"
                | "switch"
                | "case"
                | "default"
                | "break"
                | "continue"
                | "return"
        ),
        CodeLanguage::CStyle => matches!(
            word,
            "if" | "else"
                | "for"
                | "while"
                | "do"
                | "switch"
                | "case"
                | "default"
                | "break"
                | "continue"
                | "return"
                | "struct"
                | "enum"
                | "class"
                | "public"
                | "private"
                | "protected"
                | "static"
                | "const"
                | "void"
                | "int"
                | "long"
                | "char"
                | "bool"
                | "float"
                | "double"
                | "namespace"
                | "using"
                | "include"
                | "fn"
                | "function"
                | "echo"
                | "new"
                | "typedef"
        ),
        CodeLanguage::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "until"
                | "case"
                | "esac"
                | "function"
                | "return"
                | "exit"
                | "export"
                | "local"
                | "readonly"
                | "unset"
                | "source"
                | "echo"
                | "printf"
                | "FROM"
                | "RUN"
                | "CMD"
                | "COPY"
                | "ADD"
                | "WORKDIR"
                | "ENV"
                | "EXPOSE"
                | "ENTRYPOINT"
                | "USER"
                | "ARG"
        ),
        CodeLanguage::Sql => matches!(
            word.to_ascii_uppercase().as_str(),
            "SELECT"
                | "FROM"
                | "WHERE"
                | "AND"
                | "OR"
                | "NOT"
                | "IN"
                | "IS"
                | "LIKE"
                | "EXISTS"
                | "ORDER"
                | "BY"
                | "GROUP"
                | "HAVING"
                | "LIMIT"
                | "OFFSET"
                | "INSERT"
                | "INTO"
                | "VALUES"
                | "UPDATE"
                | "SET"
                | "DELETE"
                | "CREATE"
                | "TABLE"
                | "ALTER"
                | "DROP"
                | "INDEX"
                | "JOIN"
                | "LEFT"
                | "RIGHT"
                | "INNER"
                | "OUTER"
                | "ON"
                | "AS"
                | "DISTINCT"
                | "UNION"
                | "ALL"
                | "CASE"
                | "WHEN"
                | "THEN"
                | "ELSE"
                | "END"
                | "PRIMARY"
                | "KEY"
        ),
        CodeLanguage::RouterOs => {
            matches!(
                word,
                "add" | "set" | "remove" | "find" | "print" | "enable" | "disable"
            )
        }
        _ => false,
    }
}

fn tokenize_markdown(line: &str, out: &mut Vec<(Range<usize>, TokenKind)>) {
    let trimmed_offset = line.len() - line.trim_start().len();
    let trimmed = &line[trimmed_offset..];
    if trimmed.starts_with('#') {
        push_span(out, trimmed_offset..line.len(), TokenKind::Heading);
        return;
    }
    if trimmed.starts_with("> ") {
        push_span(out, trimmed_offset..line.len(), TokenKind::Comment);
        return;
    }
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        push_span(out, trimmed_offset..trimmed_offset + 1, TokenKind::Keyword);
    }

    let mut i = trimmed_offset;
    while i < line.len() {
        if line[i..].starts_with('`') {
            let end = scan_quoted(line, i, '`');
            push_span(out, i..end, TokenKind::String);
            i = end;
            continue;
        }
        if let Some((next, _)) = next_char(line, i) {
            i = next;
        } else {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_tokens(lines: &[&str], lang: CodeLanguage, dark: bool) -> Vec<Vec<(String, Color)>> {
        let mut hl = CodeHighlighter::new(&CodeHighlightSettings {
            language: lang,
            dark,
        });
        lines
            .iter()
            .map(|line| {
                hl.highlight_line(line)
                    .map(|(r, span)| {
                        assert!(r.start < r.end);
                        assert!(r.end <= line.len());
                        assert!(line.is_char_boundary(r.start));
                        assert!(line.is_char_boundary(r.end));
                        (line[r].to_string(), span.color)
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn from_filename_detects_extensions_and_basenames() {
        assert_eq!(CodeLanguage::from_filename("main.rs"), CodeLanguage::Rust);
        assert_eq!(CodeLanguage::from_filename("app.json"), CodeLanguage::Json);
        assert_eq!(
            CodeLanguage::from_filename("Cargo.toml"),
            CodeLanguage::Toml
        );
        assert_eq!(
            CodeLanguage::from_filename("docker-compose.yml"),
            CodeLanguage::Yaml
        );
        assert_eq!(
            CodeLanguage::from_filename("nginx.conf"),
            CodeLanguage::IniConfig
        );
        assert_eq!(
            CodeLanguage::from_filename("Dockerfile"),
            CodeLanguage::Shell
        );
        assert_eq!(CodeLanguage::from_filename("Makefile"), CodeLanguage::Shell);
        assert_eq!(
            CodeLanguage::from_filename(".env.production"),
            CodeLanguage::IniConfig
        );
        assert_eq!(
            CodeLanguage::from_filename("router.rsc"),
            CodeLanguage::RouterOs
        );
        assert_eq!(CodeLanguage::from_filename("query.sql"), CodeLanguage::Sql);
        assert_eq!(
            CodeLanguage::from_filename("index.html"),
            CodeLanguage::Markup
        );
        assert_eq!(CodeLanguage::from_filename("styles.css"), CodeLanguage::Css);
        assert_eq!(
            CodeLanguage::from_filename("README.md"),
            CodeLanguage::Markdown
        );
        assert_eq!(
            CodeLanguage::from_filename("notes.txt"),
            CodeLanguage::PlainText
        );
    }

    #[test]
    fn comment_syntax_follows_the_file_and_json_has_none() {
        use CommentSyntax::{Block, Line};
        for (name, syntax) in [
            ("main.rs", Some(Line("//"))),
            ("index.php", Some(Line("//"))),
            ("settings.jsonc", Some(Line("//"))),
            ("style.scss", Some(Line("//"))),
            ("deploy.sh", Some(Line("#"))),
            ("Dockerfile", Some(Line("#"))),
            ("nginx.conf", Some(Line("#"))),
            (".env", Some(Line("#"))),
            ("app.yml", Some(Line("#"))),
            ("Gemfile", Some(Line("#"))),
            ("sources.list", Some(Line("#"))),
            ("php.ini", Some(Line(";"))),
            ("dump.sql", Some(Line("--"))),
            ("init.lua", Some(Line("--"))),
            ("style.css", Some(Block("/*", "*/"))),
            ("index.html", Some(Block("<!--", "-->"))),
            ("README.md", Some(Block("<!--", "-->"))),
            ("data.json", None),
            ("notes.txt", None),
            ("unknown", None),
        ] {
            assert_eq!(comment_syntax(name), syntax, "{name}");
        }
    }

    #[test]
    fn json_highlights_keys_strings_numbers_and_constants() {
        let lines = [r#"{"name": "gema", "port": 22, "active": true}"#];
        let res = collect_tokens(&lines, CodeLanguage::Json, true);
        let tokens = &res[0];
        assert!(tokens.contains(&("\"name\"".into(), token_color(TokenKind::Key, true))));
        assert!(tokens.contains(&("\"gema\"".into(), token_color(TokenKind::String, true))));
        assert!(tokens.contains(&("22".into(), token_color(TokenKind::Number, true))));
        assert!(tokens.contains(&("true".into(), token_color(TokenKind::Constant, true))));
    }

    #[test]
    fn rust_multiline_block_comment_carries_state_across_lines() {
        let lines = [
            "/* block start",
            "still comment fn let 123",
            "block end */ fn run_ok() { println!(\"hi\"); }",
        ];
        let res = collect_tokens(&lines, CodeLanguage::Rust, true);
        assert_eq!(
            res[0],
            vec![(
                "/* block start".into(),
                token_color(TokenKind::Comment, true)
            )]
        );
        assert_eq!(
            res[1],
            vec![(
                "still comment fn let 123".into(),
                token_color(TokenKind::Comment, true)
            )]
        );
        assert!(res[2].contains(&("block end */".into(), token_color(TokenKind::Comment, true))));
        assert!(res[2].contains(&("fn".into(), token_color(TokenKind::Keyword, true))));
        assert!(res[2].contains(&("run_ok".into(), token_color(TokenKind::Function, true))));
        assert!(res[2].contains(&("\"hi\"".into(), token_color(TokenKind::String, true))));
    }

    #[test]
    fn utf8_multibyte_and_emoji_ranges_never_split_char_boundaries() {
        let lines = [
            "let pesan = \"Halo 🚀 dunia — café\"; // komentar 🔥",
            "SELECT '✓ selesai', 42 FROM users WHERE active = TRUE;",
        ];
        let _ = collect_tokens(&[lines[0]], CodeLanguage::Rust, false);
        let _ = collect_tokens(&[lines[1]], CodeLanguage::Sql, true);
    }

    #[test]
    fn dark_and_light_palettes_have_distinct_colors() {
        assert_ne!(
            token_color(TokenKind::Keyword, true),
            token_color(TokenKind::Keyword, false)
        );
        assert_ne!(
            token_color(TokenKind::String, true),
            token_color(TokenKind::String, false)
        );
    }
}
