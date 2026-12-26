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

/// Platform-aware terminal split/close shortcut actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalShortcut {
    SplitRight,
    SplitDown,
    ClosePane,
}

/// Shortcuts named in the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutHint {
    Settings,
    Broadcast,
    SplitRight,
    SplitDown,
    EditorSave,
    EditorFind,
    EditorFormat,
}

/// The keys to show for `hint` on this system.
pub fn shortcut_hint(hint: ShortcutHint, is_macos: bool) -> &'static str {
    let (macos, others) = match hint {
        ShortcutHint::Settings => ("⌘,", "Ctrl+,"),
        ShortcutHint::Broadcast => ("⌘⇧B", "Ctrl+Shift+B"),
        ShortcutHint::SplitRight => ("⌘D", "Ctrl+Shift+D"),
        ShortcutHint::SplitDown => ("⌘⇧D", "Ctrl+Shift+E"),
        ShortcutHint::EditorSave => ("⌘S", "Ctrl+S"),
        ShortcutHint::EditorFind => ("⌘F", "Ctrl+F"),
        ShortcutHint::EditorFormat => ("⌥⇧F", "Shift+Alt+F"),
    };
    if is_macos {
        macos
    } else {
        others
    }
}

/// Returns the terminal split/close shortcut matched by `key` + `modifiers`:
/// - Linux/Windows: `Ctrl+Shift+D` (split right), `Ctrl+Shift+E` (split down), `Ctrl+Shift+W` (close pane).
/// - macOS: `Cmd+D` (split right), `Cmd+Shift+D` (split down), `Cmd+W` (close pane).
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
            if !modifiers.shift() && ch.eq_ignore_ascii_case("w") {
                return Some(TerminalShortcut::ClosePane);
            }
        }
    } else if modifiers.control() && modifiers.shift() && !modifiers.alt() && !modifiers.logo() {
        if ch.eq_ignore_ascii_case("d") {
            return Some(TerminalShortcut::SplitRight);
        }
        if ch.eq_ignore_ascii_case("e") {
            return Some(TerminalShortcut::SplitDown);
        }
        if ch.eq_ignore_ascii_case("w") {
            return Some(TerminalShortcut::ClosePane);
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
            (ShortcutHint::EditorSave, "⌘S", "Ctrl+S"),
            (ShortcutHint::EditorFind, "⌘F", "Ctrl+F"),
            (ShortcutHint::EditorFormat, "⌥⇧F", "Shift+Alt+F"),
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
    fn split_and_close_shortcuts_match_and_suppress_pty_bytes() {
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
            match_terminal_shortcut(&Key::Character("w".into()), ctrl_shift, false),
            Some(TerminalShortcut::ClosePane)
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
            match_terminal_shortcut(&Key::Character("w".into()), cmd, true),
            Some(TerminalShortcut::ClosePane)
        );
        assert_eq!(
            match_terminal_shortcut(&Key::Character("d".into()), Modifiers::CTRL, false),
            None
        );

        for (ch, mods, mac) in [
            ("d", ctrl_shift, false),
            ("e", ctrl_shift, false),
            ("w", ctrl_shift, false),
            ("d", cmd, true),
            ("d", cmd_shift, true),
            ("w", cmd, true),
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
}
