//! Platform-aware keyboard input translation and clipboard shortcut guardrails.

use gema_core::domain::BackspaceMode;
use iced::keyboard::{self, key::Named, Key, Modifiers};

/// Translated terminal input action from a single keyboard press event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    Bytes(Vec<u8>),
    Copy,
    Paste,
    Find,
    Ignore,
}

/// Platform-aware terminal split shortcut actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalShortcut {
    SplitRight,
    SplitDown,
}

/// Shortcuts for the tabs and panels of a window. The window takes these before
/// anything in it, so neither a shell nor a text field sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowShortcut {
    NewLocalTerminal,
    CloseTab,
    ToggleAi,
    NextTab,
    PreviousTab,
    /// Counted from 1, in the order of the tab bar.
    GoToTab(usize),
    Lock,
}

impl WindowShortcut {
    /// Whether holding the keys down may repeat the action.
    pub fn repeats(self) -> bool {
        matches!(self, Self::NextTab | Self::PreviousTab)
    }
}

/// What the file editor can do, from its menu or by keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorCommand {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    ToggleComment,
    Indent,
    Outdent,
    MoveLineUp,
    MoveLineDown,
    DuplicateLine,
    DeleteLine,
    Format,
    ToggleWrap,
    Save,
    Revert,
}

/// The keys to show for an editor command on this system.
pub fn editor_shortcut(command: EditorCommand, is_macos: bool) -> Option<&'static str> {
    let (macos, others) = match command {
        EditorCommand::Undo => ("⌘Z", "Ctrl+Z"),
        EditorCommand::Redo => ("⌘⇧Z", "Ctrl+Y"),
        EditorCommand::Cut => ("⌘X", "Ctrl+X"),
        EditorCommand::Copy => ("⌘C", "Ctrl+C"),
        EditorCommand::Paste => ("⌘V", "Ctrl+V"),
        EditorCommand::SelectAll => ("⌘A", "Ctrl+A"),
        EditorCommand::Find => ("⌘F", "Ctrl+F"),
        EditorCommand::ToggleComment => ("⌘/", "Ctrl+/"),
        EditorCommand::Indent => ("Tab", "Tab"),
        EditorCommand::Outdent => ("⇧Tab", "Shift+Tab"),
        EditorCommand::MoveLineUp => ("⌥↑", "Alt+↑"),
        EditorCommand::MoveLineDown => ("⌥↓", "Alt+↓"),
        EditorCommand::DuplicateLine => ("⌥⇧↓", "Shift+Alt+↓"),
        EditorCommand::DeleteLine => ("⌘⇧K", "Ctrl+Shift+K"),
        EditorCommand::Format => ("⌥⇧F", "Shift+Alt+F"),
        EditorCommand::ToggleWrap => ("⌥Z", "Alt+Z"),
        EditorCommand::Save => ("⌘S", "Ctrl+S"),
        // Throws all changes away, which no key should do by accident.
        EditorCommand::Revert => return None,
    };
    Some(if is_macos { macos } else { others })
}

/// Returns the editor command of a key press. `modified_key` is the key with its
/// modifiers applied: some keyboards type `/` with Shift.
pub fn match_editor_shortcut(
    key: &Key,
    modified_key: &Key,
    physical_key: keyboard::key::Physical,
    modifiers: Modifiers,
    is_macos: bool,
) -> Option<EditorCommand> {
    let primary = if is_macos {
        Modifiers::LOGO
    } else {
        Modifiers::CTRL
    };
    let slash = Key::Character("/".into());
    if (modifiers == primary && *key == slash)
        || (modifiers == primary | Modifiers::SHIFT && *modified_key == slash)
    {
        return Some(EditorCommand::ToggleComment);
    }
    if let Key::Named(named) = key {
        return match named {
            Named::Tab if modifiers.is_empty() => Some(EditorCommand::Indent),
            Named::Tab if modifiers == Modifiers::SHIFT => Some(EditorCommand::Outdent),
            Named::ArrowUp if modifiers == Modifiers::ALT => Some(EditorCommand::MoveLineUp),
            Named::ArrowDown if modifiers == Modifiers::ALT => Some(EditorCommand::MoveLineDown),
            Named::ArrowDown if modifiers == Modifiers::ALT | Modifiers::SHIFT => {
                Some(EditorCommand::DuplicateLine)
            }
            _ => None,
        };
    }
    let letter = key.to_latin(physical_key)?.to_ascii_lowercase();
    if modifiers == primary {
        match letter {
            'z' => Some(EditorCommand::Undo),
            'y' if !is_macos => Some(EditorCommand::Redo),
            'x' => Some(EditorCommand::Cut),
            'c' => Some(EditorCommand::Copy),
            'v' => Some(EditorCommand::Paste),
            'a' => Some(EditorCommand::SelectAll),
            'f' => Some(EditorCommand::Find),
            's' => Some(EditorCommand::Save),
            _ => None,
        }
    } else if modifiers == primary | Modifiers::SHIFT {
        match letter {
            'z' => Some(EditorCommand::Redo),
            'k' => Some(EditorCommand::DeleteLine),
            _ => None,
        }
    } else if modifiers == Modifiers::ALT | Modifiers::SHIFT {
        (letter == 'f').then_some(EditorCommand::Format)
    } else if modifiers == Modifiers::ALT {
        (letter == 'z').then_some(EditorCommand::ToggleWrap)
    } else {
        None
    }
}

/// Shortcuts named in the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutHint {
    NewLocalTerminal,
    CloseTab,
    ToggleAi,
    CommandPalette,
    NextTab,
    PreviousTab,
    GoToTab,
    FindInTerminal,
    CopyPaste,
    Settings,
    Broadcast,
    SplitRight,
    SplitDown,
    Lock,
}

/// The keys to show for `hint` on this system.
pub fn shortcut_hint(hint: ShortcutHint, is_macos: bool) -> &'static str {
    let (macos, others) = match hint {
        ShortcutHint::NewLocalTerminal => ("⌘T", "Ctrl+Shift+T"),
        ShortcutHint::CloseTab => ("⌘W", "Ctrl+Shift+W"),
        ShortcutHint::ToggleAi => ("⌘⌥A", "Ctrl+Alt+A"),
        ShortcutHint::CommandPalette => ("⌘K / ⌘⇧P", "Ctrl+K / Ctrl+Shift+P"),
        ShortcutHint::NextTab => ("Ctrl+Tab", "Ctrl+Tab"),
        ShortcutHint::PreviousTab => ("Ctrl+Shift+Tab", "Ctrl+Shift+Tab"),
        ShortcutHint::GoToTab => ("⌘1 … ⌘9", "Alt+1 … Alt+9"),
        ShortcutHint::FindInTerminal => ("⌘F", "Ctrl+Shift+F"),
        ShortcutHint::CopyPaste => ("⌘C / ⌘V", "Ctrl+Shift+C / Ctrl+Shift+V"),
        ShortcutHint::Settings => ("⌘,", "Ctrl+,"),
        ShortcutHint::Broadcast => ("⌘⇧B", "Ctrl+Shift+B"),
        ShortcutHint::SplitRight => ("⌘D", "Ctrl+Shift+D"),
        ShortcutHint::SplitDown => ("⌘⇧D", "Ctrl+Shift+E"),
        ShortcutHint::Lock => ("⌘⇧L", "Ctrl+Shift+L"),
    };
    if is_macos {
        macos
    } else {
        others
    }
}

/// The shortcuts that the Shortcuts page of Settings lists, in its order.
pub const LISTED_SHORTCUTS: [(&str, ShortcutHint); 14] = [
    ("New local terminal", ShortcutHint::NewLocalTerminal),
    ("Close pane or tab", ShortcutHint::CloseTab),
    ("Split right", ShortcutHint::SplitRight),
    ("Split down", ShortcutHint::SplitDown),
    ("Broadcast input", ShortcutHint::Broadcast),
    ("Toggle AI Assistant", ShortcutHint::ToggleAi),
    ("Command palette", ShortcutHint::CommandPalette),
    ("Next tab", ShortcutHint::NextTab),
    ("Previous tab", ShortcutHint::PreviousTab),
    ("Go to tab 1–9", ShortcutHint::GoToTab),
    ("Find in terminal", ShortcutHint::FindInTerminal),
    ("Copy / paste in terminal", ShortcutHint::CopyPaste),
    ("Settings", ShortcutHint::Settings),
    ("Lock Gema", ShortcutHint::Lock),
];

/// Returns the window shortcut matched by a key press.
///
/// Digits are read from the position of the key: the digit row of a French
/// keyboard types digits only with Shift, and `Alt` with the number pad enters
/// character codes on Windows.
pub fn match_window_shortcut(
    key: &Key,
    physical_key: keyboard::key::Physical,
    modifiers: Modifiers,
    is_macos: bool,
) -> Option<WindowShortcut> {
    use keyboard::key::{Code, Physical};

    if matches!(key, Key::Named(Named::Tab)) {
        return if modifiers == Modifiers::CTRL {
            Some(WindowShortcut::NextTab)
        } else if modifiers == Modifiers::CTRL | Modifiers::SHIFT {
            Some(WindowShortcut::PreviousTab)
        } else {
            None
        };
    }
    let (letters, digits, ai) = if is_macos {
        (
            Modifiers::LOGO,
            Modifiers::LOGO,
            Modifiers::LOGO | Modifiers::ALT,
        )
    } else {
        (
            Modifiers::CTRL | Modifiers::SHIFT,
            Modifiers::ALT,
            Modifiers::CTRL | Modifiers::ALT,
        )
    };
    if modifiers == digits {
        let number = match physical_key {
            Physical::Code(Code::Digit1) => Some(1),
            Physical::Code(Code::Digit2) => Some(2),
            Physical::Code(Code::Digit3) => Some(3),
            Physical::Code(Code::Digit4) => Some(4),
            Physical::Code(Code::Digit5) => Some(5),
            Physical::Code(Code::Digit6) => Some(6),
            Physical::Code(Code::Digit7) => Some(7),
            Physical::Code(Code::Digit8) => Some(8),
            Physical::Code(Code::Digit9) => Some(9),
            _ => None,
        };
        if number.is_some() {
            return number.map(WindowShortcut::GoToTab);
        }
    }
    match key.to_latin(physical_key)?.to_ascii_lowercase() {
        't' if modifiers == letters => Some(WindowShortcut::NewLocalTerminal),
        'w' if modifiers == letters => Some(WindowShortcut::CloseTab),
        'a' if modifiers == ai => Some(WindowShortcut::ToggleAi),
        'l' if modifiers == letters | Modifiers::SHIFT => Some(WindowShortcut::Lock),
        _ => None,
    }
}

/// Returns the terminal split shortcut matched by `key` + `modifiers`:
/// - Linux/Windows: `Ctrl+Shift+D` (split right), `Ctrl+Shift+E` (split down).
/// - macOS: `Cmd+D` (split right), `Cmd+Shift+D` (split down).
pub fn match_terminal_shortcut(
    key: &Key,
    modifiers: Modifiers,
    is_macos: bool,
) -> Option<TerminalShortcut> {
    let Key::Character(ch) = key.as_ref() else {
        return None;
    };
    if is_macos {
        if modifiers.logo() && !modifiers.control() && !modifiers.alt() {
            if modifiers.shift() && ch.eq_ignore_ascii_case("d") {
                return Some(TerminalShortcut::SplitDown);
            }
            if !modifiers.shift() && ch.eq_ignore_ascii_case("d") {
                return Some(TerminalShortcut::SplitRight);
            }
        }
    } else if modifiers.control() && modifiers.shift() && !modifiers.alt() && !modifiers.logo() {
        if ch.eq_ignore_ascii_case("d") {
            return Some(TerminalShortcut::SplitRight);
        }
        if ch.eq_ignore_ascii_case("e") {
            return Some(TerminalShortcut::SplitDown);
        }
    }
    None
}

/// Translates an Iced key press into PTY bytes or a clipboard action.
///
/// Clipboard shortcuts (`Ctrl+Shift+C`/`V` on Linux/Windows, `Cmd+C`/`V` on macOS)
/// are matched before control-character or printable-text fallbacks so they never
/// leak `^C` or duplicate pasted text into the terminal.
#[cfg(test)]
pub fn translate_key_event(
    key: &Key,
    modifiers: Modifiers,
    text: Option<&str>,
    is_macos: bool,
) -> KeyAction {
    translate_key_event_with_backspace(key, modifiers, text, is_macos, BackspaceMode::Default)
}

/// Returns `true` when `key` + `modifiers` triggers the Command Palette
/// (`Ctrl+K` / `Ctrl+Shift+P` on Linux/Windows, `Cmd+K` / `Cmd+Shift+P` on macOS).
pub fn is_command_palette_shortcut(key: &Key, modifiers: Modifiers, is_macos: bool) -> bool {
    let Key::Character(ch) = key.as_ref() else {
        return false;
    };
    if is_macos {
        if modifiers.logo() && !modifiers.control() && !modifiers.alt() {
            if !modifiers.shift() && ch.eq_ignore_ascii_case("k") {
                return true;
            }
            if modifiers.shift() && ch.eq_ignore_ascii_case("p") {
                return true;
            }
        }
    } else if modifiers.control() && !modifiers.alt() && !modifiers.logo() {
        if !modifiers.shift() && ch.eq_ignore_ascii_case("k") {
            return true;
        }
        if modifiers.shift() && ch.eq_ignore_ascii_case("p") {
            return true;
        }
    }
    false
}

/// Returns `true` when `key` + `modifiers` toggles Broadcast Input
/// (`Ctrl+Shift+B` on Linux/Windows, `Cmd+Shift+B` on macOS).
pub fn is_broadcast_shortcut(key: &Key, modifiers: Modifiers, is_macos: bool) -> bool {
    let Key::Character(ch) = key.as_ref() else {
        return false;
    };
    if is_macos {
        modifiers.logo()
            && modifiers.shift()
            && !modifiers.control()
            && !modifiers.alt()
            && ch.eq_ignore_ascii_case("b")
    } else {
        modifiers.control()
            && modifiers.shift()
            && !modifiers.alt()
            && !modifiers.logo()
            && ch.eq_ignore_ascii_case("b")
    }
}

/// Returns `true` when `key` + `modifiers` opens Settings
/// (`Ctrl+,` on Linux/Windows, `Cmd+,` on macOS).
pub fn is_settings_shortcut(key: &Key, modifiers: Modifiers, is_macos: bool) -> bool {
    let primary = if is_macos {
        Modifiers::LOGO
    } else {
        Modifiers::CTRL
    };
    modifiers == primary && matches!(key.as_ref(), Key::Character(","))
}

/// Shortcuts that work in the whole window and never reach a terminal.
pub fn is_app_shortcut(key: &Key, modifiers: Modifiers, is_macos: bool) -> bool {
    is_command_palette_shortcut(key, modifiers, is_macos)
        || is_settings_shortcut(key, modifiers, is_macos)
        || is_broadcast_shortcut(key, modifiers, is_macos)
        || match_terminal_shortcut(key, modifiers, is_macos).is_some()
}

/// Translates an Iced key press into PTY bytes or a clipboard action, honoring per-host
/// backspace remapping (`Default` / `Ascii127` -> `0x7F`, `CtrlH` -> `0x08`).
#[cfg(test)]
pub fn translate_key_event_with_backspace(
    key: &Key,
    modifiers: Modifiers,
    text: Option<&str>,
    is_macos: bool,
    backspace: BackspaceMode,
) -> KeyAction {
    translate_key_event_full(
        key,
        key,
        keyboard::Location::Standard,
        modifiers,
        text,
        is_macos,
        backspace,
    )
}

/// Translates an Iced key press including `modified_key` and `location` so NumLock-enabled
/// numpad keys emit digits/operators instead of raw navigation keysyms.
pub fn translate_key_event_full(
    key: &Key,
    modified_key: &Key,
    location: keyboard::Location,
    modifiers: Modifiers,
    text: Option<&str>,
    is_macos: bool,
    backspace: BackspaceMode,
) -> KeyAction {
    if is_app_shortcut(key, modifiers, is_macos) {
        return KeyAction::Ignore;
    }
    if is_macos {
        if modifiers.logo() && !modifiers.control() && !modifiers.alt() {
            if let Key::Character(ch) = key.as_ref() {
                if ch.eq_ignore_ascii_case("c") {
                    return KeyAction::Copy;
                }
                if ch.eq_ignore_ascii_case("v") {
                    return KeyAction::Paste;
                }
                if ch.eq_ignore_ascii_case("f") {
                    return KeyAction::Find;
                }
            }
        }
    } else if modifiers.control() && modifiers.shift() && !modifiers.alt() && !modifiers.logo() {
        if let Key::Character(ch) = key.as_ref() {
            if ch.eq_ignore_ascii_case("c") {
                return KeyAction::Copy;
            }
            if ch.eq_ignore_ascii_case("v") {
                return KeyAction::Paste;
            }
            if ch.eq_ignore_ascii_case("f") {
                return KeyAction::Find;
            }
        }
    }

    if modifiers.control() && !modifiers.alt() && !modifiers.logo() {
        if let Key::Character(ch) = key.as_ref() {
            if let Some(ctrl_byte) = ctrl_char_byte(ch) {
                return KeyAction::Bytes(vec![ctrl_byte]);
            }
        }
    }

    // Handle NumLock-enabled numpad keys (and any modified character key) before checking
    // unmodified `Key::Named`, since Linux XKB reports `NumLock` (`Mod2`) as a modifier and
    // leaves `key_without_modifiers()` as `ArrowUp`/`Home`/etc.
    if !modifiers.control() && !modifiers.logo() {
        let non_control_text = text.filter(|s| !s.is_empty() && !s.chars().all(char::is_control));
        let numpad_char_text = if location == keyboard::Location::Numpad {
            non_control_text
        } else {
            None
        };
        if let Key::Character(ch) = modified_key.as_ref() {
            let emit = non_control_text.unwrap_or(ch);
            if !emit.is_empty() {
                if modifiers.alt() {
                    let mut bytes = Vec::with_capacity(1 + emit.len());
                    bytes.push(0x1b);
                    bytes.extend_from_slice(emit.as_bytes());
                    return KeyAction::Bytes(bytes);
                }
                return KeyAction::Bytes(emit.as_bytes().to_vec());
            }
        } else if let Some(raw_text) = numpad_char_text {
            if modifiers.alt() {
                let mut bytes = Vec::with_capacity(1 + raw_text.len());
                bytes.push(0x1b);
                bytes.extend_from_slice(raw_text.as_bytes());
                return KeyAction::Bytes(bytes);
            }
            return KeyAction::Bytes(raw_text.as_bytes().to_vec());
        }
    }

    let effective_named_key = if matches!(modified_key, Key::Unidentified) {
        key
    } else {
        modified_key
    };
    if let Key::Named(named) = effective_named_key {
        if *named == Named::Backspace {
            return match backspace {
                BackspaceMode::CtrlH => KeyAction::Bytes(b"\x08".to_vec()),
                BackspaceMode::Default | BackspaceMode::Ascii127 => {
                    KeyAction::Bytes(b"\x7f".to_vec())
                }
            };
        }
        if let Some(seq) = named_key_sequence(*named) {
            return KeyAction::Bytes(seq.to_vec());
        }
        return KeyAction::Ignore;
    }

    if modifiers.control() || modifiers.logo() {
        return KeyAction::Ignore;
    }

    if let Some(raw_text) = text.filter(|s| !s.is_empty()) {
        if modifiers.alt() {
            let mut bytes = Vec::with_capacity(1 + raw_text.len());
            bytes.push(0x1b);
            bytes.extend_from_slice(raw_text.as_bytes());
            return KeyAction::Bytes(bytes);
        }
        return KeyAction::Bytes(raw_text.as_bytes().to_vec());
    }

    if let Key::Character(ch) = key.as_ref() {
        return KeyAction::Bytes(ch.as_bytes().to_vec());
    }

    KeyAction::Ignore
}

fn ctrl_char_byte(ch: &str) -> Option<u8> {
    let mut bytes = ch.bytes();
    let byte = bytes.next()?;
    if bytes.next().is_some() {
        return None;
    }
    match byte {
        b'a'..=b'z' => Some(byte - b'a' + 1),
        b'A'..=b'Z' => Some(byte - b'A' + 1),
        b'[' => Some(0x1b),
        b'\\' => Some(0x1c),
        b']' => Some(0x1d),
        b'^' => Some(0x1e),
        b'_' => Some(0x1f),
        b'@' => Some(0x00),
        _ => None,
    }
}

fn named_key_sequence(named: Named) -> Option<&'static [u8]> {
    match named {
        Named::Enter => Some(b"\r"),
        Named::Backspace => Some(b"\x7f"),
        Named::Tab => Some(b"\t"),
        Named::Escape => Some(b"\x1b"),
        Named::Space => Some(b" "),
        Named::ArrowUp => Some(b"\x1b[A"),
        Named::ArrowDown => Some(b"\x1b[B"),
        Named::ArrowRight => Some(b"\x1b[C"),
        Named::ArrowLeft => Some(b"\x1b[D"),
        Named::Home => Some(b"\x1b[H"),
        Named::End => Some(b"\x1b[F"),
        Named::Insert => Some(b"\x1b[2~"),
        Named::Delete => Some(b"\x1b[3~"),
        Named::PageUp => Some(b"\x1b[5~"),
        Named::PageDown => Some(b"\x1b[6~"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_hints_match_the_platform() {
        for (hint, macos, others) in [
            (ShortcutHint::Broadcast, "⌘⇧B", "Ctrl+Shift+B"),
            (ShortcutHint::SplitRight, "⌘D", "Ctrl+Shift+D"),
            (ShortcutHint::SplitDown, "⌘⇧D", "Ctrl+Shift+E"),
        ] {
            assert_eq!(shortcut_hint(hint, true), macos);
            assert_eq!(shortcut_hint(hint, false), others);
        }
    }

    #[test]
    fn linux_clipboard_shortcuts_do_not_emit_control_or_text_bytes() {
        let copy = translate_key_event(
            &Key::Character("C".into()),
            Modifiers::CTRL | Modifiers::SHIFT,
            Some("C"),
            false,
        );
        assert_eq!(copy, KeyAction::Copy);

        let paste = translate_key_event(
            &Key::Character("v".into()),
            Modifiers::CTRL | Modifiers::SHIFT,
            Some("v"),
            false,
        );
        assert_eq!(paste, KeyAction::Paste);
    }

    #[test]
    fn settings_shortcut_is_the_one_that_the_shortcuts_page_lists() {
        let comma = Key::Character(",".into());
        for (is_macos, modifier, other, hint) in [
            (true, Modifiers::LOGO, Modifiers::CTRL, "⌘,"),
            (false, Modifiers::CTRL, Modifiers::LOGO, "Ctrl+,"),
        ] {
            assert_eq!(shortcut_hint(ShortcutHint::Settings, is_macos), hint);
            assert!(is_settings_shortcut(&comma, modifier, is_macos));
            // The window only passes on keys that this function knows.
            assert!(is_app_shortcut(&comma, modifier, is_macos));
            assert_eq!(
                translate_key_event(&comma, modifier, Some(","), is_macos),
                KeyAction::Ignore
            );
            for wrong in [
                Modifiers::NONE,
                other,
                modifier | Modifiers::SHIFT,
                modifier | Modifiers::ALT,
                modifier | other,
            ] {
                assert!(!is_settings_shortcut(&comma, wrong, is_macos), "{wrong:?}");
            }
            let dot = Key::Character(".".into());
            assert!(!is_settings_shortcut(&dot, modifier, is_macos));
        }
        assert_eq!(
            translate_key_event(&comma, Modifiers::NONE, Some(","), false),
            KeyAction::Bytes(b",".to_vec())
        );
    }

    #[test]
    fn macos_clipboard_shortcuts_match_cmd_c_and_cmd_v() {
        let copy = translate_key_event(
            &Key::Character("c".into()),
            Modifiers::LOGO,
            Some("c"),
            true,
        );
        assert_eq!(copy, KeyAction::Copy);

        let paste = translate_key_event(
            &Key::Character("v".into()),
            Modifiers::LOGO,
            Some("v"),
            true,
        );
        assert_eq!(paste, KeyAction::Paste);
    }

    #[test]
    fn ctrl_c_without_shift_emits_sigint_byte() {
        let sigint = translate_key_event(
            &Key::Character("c".into()),
            Modifiers::CTRL,
            Some("\x03"),
            false,
        );
        assert_eq!(sigint, KeyAction::Bytes(vec![0x03]));
    }

    #[test]
    fn named_keys_and_unicode_text_translate_accurately() {
        assert_eq!(
            translate_key_event(&Key::Named(Named::Enter), Modifiers::NONE, None, false),
            KeyAction::Bytes(b"\r".to_vec())
        );
        assert_eq!(
            translate_key_event(&Key::Named(Named::ArrowUp), Modifiers::NONE, None, false),
            KeyAction::Bytes(b"\x1b[A".to_vec())
        );
        assert_eq!(
            translate_key_event(&Key::Named(Named::Backspace), Modifiers::NONE, None, false),
            KeyAction::Bytes(b"\x7f".to_vec())
        );
        assert_eq!(
            translate_key_event(
                &Key::Character("é".into()),
                Modifiers::NONE,
                Some("é"),
                false,
            ),
            KeyAction::Bytes("é".as_bytes().to_vec())
        );
    }

    #[test]
    fn find_shortcuts_match_without_emitting_bytes() {
        assert_eq!(
            translate_key_event(
                &Key::Character("f".into()),
                Modifiers::CTRL | Modifiers::SHIFT,
                Some("f"),
                false,
            ),
            KeyAction::Find
        );
        assert_eq!(
            translate_key_event(
                &Key::Character("f".into()),
                Modifiers::LOGO,
                Some("f"),
                true
            ),
            KeyAction::Find
        );
    }

    #[test]
    fn backspace_mode_remaps_del_and_ctrl_h() {
        assert_eq!(
            translate_key_event_with_backspace(
                &Key::Named(Named::Backspace),
                Modifiers::NONE,
                None,
                false,
                BackspaceMode::Default,
            ),
            KeyAction::Bytes(vec![0x7f])
        );
        assert_eq!(
            translate_key_event_with_backspace(
                &Key::Named(Named::Backspace),
                Modifiers::NONE,
                None,
                false,
                BackspaceMode::Ascii127,
            ),
            KeyAction::Bytes(vec![0x7f])
        );
        assert_eq!(
            translate_key_event_with_backspace(
                &Key::Named(Named::Backspace),
                Modifiers::NONE,
                None,
                false,
                BackspaceMode::CtrlH,
            ),
            KeyAction::Bytes(vec![0x08])
        );
    }

    #[test]
    fn palette_and_broadcast_shortcuts_match_and_suppress_pty_bytes() {
        assert!(is_command_palette_shortcut(
            &Key::Character("k".into()),
            Modifiers::CTRL,
            false
        ));
        assert!(is_command_palette_shortcut(
            &Key::Character("p".into()),
            Modifiers::CTRL | Modifiers::SHIFT,
            false
        ));
        assert!(is_command_palette_shortcut(
            &Key::Character("k".into()),
            Modifiers::LOGO,
            true
        ));
        assert!(is_command_palette_shortcut(
            &Key::Character("p".into()),
            Modifiers::LOGO | Modifiers::SHIFT,
            true
        ));
        assert!(is_broadcast_shortcut(
            &Key::Character("b".into()),
            Modifiers::CTRL | Modifiers::SHIFT,
            false
        ));
        assert!(is_broadcast_shortcut(
            &Key::Character("b".into()),
            Modifiers::LOGO | Modifiers::SHIFT,
            true
        ));

        assert_eq!(
            translate_key_event(
                &Key::Character("k".into()),
                Modifiers::CTRL,
                Some("\x0b"),
                false
            ),
            KeyAction::Ignore
        );
        assert_eq!(
            translate_key_event(
                &Key::Character("p".into()),
                Modifiers::CTRL | Modifiers::SHIFT,
                None,
                false
            ),
            KeyAction::Ignore
        );
        assert_eq!(
            translate_key_event(
                &Key::Character("b".into()),
                Modifiers::CTRL | Modifiers::SHIFT,
                Some("\x02"),
                false
            ),
            KeyAction::Ignore
        );
    }

    #[test]
    fn numpad_with_numlock_on_emits_digits_instead_of_arrows() {
        let cases = [
            (Named::Insert, "0"),
            (Named::End, "1"),
            (Named::ArrowDown, "2"),
            (Named::PageDown, "3"),
            (Named::ArrowLeft, "4"),
            (Named::Home, "7"),
            (Named::ArrowUp, "8"),
            (Named::PageUp, "9"),
            (Named::ArrowRight, "6"),
            (Named::Delete, "."),
        ];
        for (raw_named, digit) in cases {
            assert_eq!(
                translate_key_event_full(
                    &Key::Named(raw_named),
                    &Key::Character(digit.into()),
                    keyboard::Location::Numpad,
                    Modifiers::NONE,
                    Some(digit),
                    false,
                    BackspaceMode::Default,
                ),
                KeyAction::Bytes(digit.as_bytes().to_vec()),
                "expected numpad {raw_named:?} with NumLock ON to emit {digit:?}"
            );
        }
        assert_eq!(
            translate_key_event_full(
                &Key::Named(Named::Clear),
                &Key::Character("5".into()),
                keyboard::Location::Numpad,
                Modifiers::NONE,
                Some("5"),
                false,
                BackspaceMode::Default,
            ),
            KeyAction::Bytes(b"5".to_vec())
        );
    }

    #[test]
    fn numpad_with_numlock_off_emits_navigation_sequences() {
        assert_eq!(
            translate_key_event_full(
                &Key::Named(Named::ArrowUp),
                &Key::Named(Named::ArrowUp),
                keyboard::Location::Numpad,
                Modifiers::NONE,
                None,
                false,
                BackspaceMode::Default,
            ),
            KeyAction::Bytes(b"\x1b[A".to_vec())
        );
    }

    #[test]
    fn split_shortcuts_match_and_suppress_pty_bytes() {
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        let cmd = Modifiers::LOGO;
        let cmd_shift = Modifiers::LOGO | Modifiers::SHIFT;

        assert_eq!(
            match_terminal_shortcut(&Key::Character("d".into()), ctrl_shift, false),
            Some(TerminalShortcut::SplitRight)
        );
        assert_eq!(
            match_terminal_shortcut(&Key::Character("e".into()), ctrl_shift, false),
            Some(TerminalShortcut::SplitDown)
        );
        assert_eq!(
            match_terminal_shortcut(&Key::Character("d".into()), cmd, true),
            Some(TerminalShortcut::SplitRight)
        );
        assert_eq!(
            match_terminal_shortcut(&Key::Character("d".into()), cmd_shift, true),
            Some(TerminalShortcut::SplitDown)
        );
        assert_eq!(
            match_terminal_shortcut(&Key::Character("d".into()), Modifiers::CTRL, false),
            None
        );

        for (ch, mods, mac) in [
            ("d", ctrl_shift, false),
            ("e", ctrl_shift, false),
            ("d", cmd, true),
            ("d", cmd_shift, true),
        ] {
            assert_eq!(
                translate_key_event_full(
                    &Key::Character(ch.into()),
                    &Key::Character(ch.into()),
                    keyboard::Location::Standard,
                    mods,
                    None,
                    mac,
                    BackspaceMode::Default,
                ),
                KeyAction::Ignore,
                "shortcut {ch} (mac={mac}) must not leak bytes to PTY"
            );
        }

        // Plain Ctrl+D must still send EOF (0x04).
        assert_eq!(
            translate_key_event_full(
                &Key::Character("d".into()),
                &Key::Character("d".into()),
                keyboard::Location::Standard,
                Modifiers::CTRL,
                None,
                false,
                BackspaceMode::Default,
            ),
            KeyAction::Bytes(vec![0x04])
        );
    }

    use iced::keyboard::key::{Code, Physical};

    const DIGIT_ROW: [Code; 9] = [
        Code::Digit1,
        Code::Digit2,
        Code::Digit3,
        Code::Digit4,
        Code::Digit5,
        Code::Digit6,
        Code::Digit7,
        Code::Digit8,
        Code::Digit9,
    ];

    /// The key press that a text such as `Ctrl+Shift+T` or `⌘⇧D` describes.
    fn parse_keys(shown: &str) -> (Key, Physical, Modifiers) {
        let mut modifiers = Modifiers::NONE;
        let mut rest = shown;
        loop {
            let known = [
                ("Ctrl+", Modifiers::CTRL),
                ("Shift+", Modifiers::SHIFT),
                ("Alt+", Modifiers::ALT),
                ("⌘", Modifiers::LOGO),
                ("⇧", Modifiers::SHIFT),
                ("⌥", Modifiers::ALT),
            ];
            match known
                .iter()
                .find_map(|(name, m)| rest.strip_prefix(name).map(|r| (r, *m)))
            {
                Some((after, modifier)) => {
                    modifiers |= modifier;
                    rest = after;
                }
                None => break,
            }
        }
        for (name, key, code) in [
            ("Tab", Named::Tab, Code::Tab),
            ("↑", Named::ArrowUp, Code::ArrowUp),
            ("↓", Named::ArrowDown, Code::ArrowDown),
        ] {
            if rest == name {
                return (Key::Named(key), Physical::Code(code), modifiers);
            }
        }
        assert_eq!(rest.chars().count(), 1, "unknown key in {shown:?}");
        let physical = match rest.parse::<usize>() {
            Ok(digit) => Physical::Code(DIGIT_ROW[digit - 1]),
            Err(_) => Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
        };
        (
            Key::Character(rest.to_lowercase().into()),
            physical,
            modifiers,
        )
    }

    #[test]
    fn every_editor_shortcut_does_what_the_menu_says() {
        use EditorCommand::*;
        for is_macos in [true, false] {
            for command in [
                Undo,
                Redo,
                Cut,
                Copy,
                Paste,
                SelectAll,
                Find,
                ToggleComment,
                Indent,
                Outdent,
                MoveLineUp,
                MoveLineDown,
                DuplicateLine,
                DeleteLine,
                Format,
                ToggleWrap,
                Save,
            ] {
                let shown = editor_shortcut(command, is_macos).expect("it has a shortcut");
                let (key, physical, modifiers) = parse_keys(shown);
                assert_eq!(
                    match_editor_shortcut(&key, &key, physical, modifiers, is_macos),
                    Some(command),
                    "{shown}"
                );
            }
        }
        // On a German keyboard `/` is Shift+7.
        let press = |key: &str, modified: &str, modifiers| {
            match_editor_shortcut(
                &Key::Character(key.into()),
                &Key::Character(modified.into()),
                Physical::Code(Code::Digit7),
                modifiers,
                false,
            )
        };
        let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
        assert_eq!(press("7", "/", ctrl_shift), Some(ToggleComment));
        assert_eq!(press("/", "?", ctrl_shift), None);
        // AltGr is Ctrl+Alt on Windows and types characters.
        assert_eq!(press("z", "z", Modifiers::CTRL | Modifiers::ALT), None);
        assert_eq!(press("z", "z", Modifiers::NONE), None);
    }

    #[test]
    fn every_listed_shortcut_does_what_the_page_says() {
        for is_macos in [true, false] {
            for (action, hint) in LISTED_SHORTCUTS {
                let shown = shortcut_hint(hint, is_macos);
                let presses: Vec<_> = shown.split(['/', '…']).map(str::trim).collect();
                for (i, press) in presses.iter().enumerate() {
                    let (key, physical, modifiers) = parse_keys(press);
                    let window = match_window_shortcut(&key, physical, modifiers, is_macos);
                    let split = match_terminal_shortcut(&key, modifiers, is_macos);
                    let in_terminal = translate_key_event(&key, modifiers, None, is_macos);
                    let says = format!("{action}: {press} (macOS: {is_macos})");
                    let expected_window = match hint {
                        ShortcutHint::NewLocalTerminal => Some(WindowShortcut::NewLocalTerminal),
                        ShortcutHint::CloseTab => Some(WindowShortcut::CloseTab),
                        ShortcutHint::ToggleAi => Some(WindowShortcut::ToggleAi),
                        ShortcutHint::NextTab => Some(WindowShortcut::NextTab),
                        ShortcutHint::PreviousTab => Some(WindowShortcut::PreviousTab),
                        ShortcutHint::Lock => Some(WindowShortcut::Lock),
                        ShortcutHint::GoToTab => Some(WindowShortcut::GoToTab([1, 9][i])),
                        _ => None,
                    };
                    assert_eq!(window, expected_window, "{says}");
                    if expected_window.is_some() {
                        continue;
                    }
                    let works = match hint {
                        ShortcutHint::SplitRight => split == Some(TerminalShortcut::SplitRight),
                        ShortcutHint::SplitDown => split == Some(TerminalShortcut::SplitDown),
                        ShortcutHint::Broadcast => is_broadcast_shortcut(&key, modifiers, is_macos),
                        ShortcutHint::CommandPalette => {
                            is_command_palette_shortcut(&key, modifiers, is_macos)
                        }
                        ShortcutHint::Settings => is_settings_shortcut(&key, modifiers, is_macos),
                        ShortcutHint::FindInTerminal => in_terminal == KeyAction::Find,
                        ShortcutHint::CopyPaste => {
                            in_terminal == [KeyAction::Copy, KeyAction::Paste][i]
                        }
                        _ => false,
                    };
                    assert!(works, "{says}");
                    let handled_by_terminal =
                        matches!(hint, ShortcutHint::FindInTerminal | ShortcutHint::CopyPaste);
                    assert_eq!(
                        is_app_shortcut(&key, modifiers, is_macos),
                        !handled_by_terminal,
                        "{says}"
                    );
                }
            }
        }
    }

    #[test]
    fn tab_numbers_follow_the_digit_row_of_every_keyboard() {
        for (is_macos, modifier) in [(true, Modifiers::LOGO), (false, Modifiers::ALT)] {
            // US, French and Bulgarian-style rows: the position counts, not the character.
            for typed in ["1", "&", "№"] {
                for (i, code) in DIGIT_ROW.into_iter().enumerate() {
                    assert_eq!(
                        match_window_shortcut(
                            &Key::Character(typed.into()),
                            Physical::Code(code),
                            modifier,
                            is_macos
                        ),
                        Some(WindowShortcut::GoToTab(i + 1))
                    );
                }
            }
        }
    }

    #[test]
    fn typing_is_never_taken_for_a_window_shortcut() {
        let one = Key::Character("1".into());
        let row = Physical::Code(Code::Digit1);
        let a = Key::Character("a".into());
        let key_a = Physical::Code(Code::KeyA);
        let tab = Key::Named(Named::Tab);
        let key_tab = Physical::Code(Code::Tab);
        for (key, physical, modifiers, is_macos) in [
            // Alt codes of Windows, and Meta+digit from the number pad.
            (&one, Physical::Code(Code::Numpad1), Modifiers::ALT, false),
            // AltGr arrives without modifiers, or as Ctrl+Alt from some remote sessions.
            (&one, row, Modifiers::NONE, false),
            (&one, row, Modifiers::CTRL | Modifiers::ALT, false),
            // Meta+digit on keyboards that need Shift for digits.
            (&one, row, Modifiers::ALT | Modifiers::SHIFT, false),
            // Option types symbols on macOS.
            (&one, row, Modifiers::ALT, true),
            (&one, row, Modifiers::CTRL, true),
            (&a, key_a, Modifiers::ALT, false),
            (&a, key_a, Modifiers::CTRL, false),
            (&a, key_a, Modifiers::LOGO, true),
            (&a, key_a, Modifiers::ALT, true),
            (&tab, key_tab, Modifiers::NONE, false),
            (&tab, key_tab, Modifiers::SHIFT, false),
            (&tab, key_tab, Modifiers::ALT, false),
            (&tab, key_tab, Modifiers::LOGO, true),
        ] {
            assert_eq!(
                match_window_shortcut(key, physical, modifiers, is_macos),
                None,
                "{key:?} {modifiers:?} (macOS: {is_macos})"
            );
        }
        // Deleting a word and closing the input stay with the shell.
        for ch in ["w", "t"] {
            let key = Key::Character(ch.into());
            let physical = Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
            assert_eq!(
                match_window_shortcut(&key, physical, Modifiers::CTRL, false),
                None
            );
        }
    }
}
