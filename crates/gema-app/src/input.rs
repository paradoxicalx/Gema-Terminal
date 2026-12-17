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

/// Translates an Iced key press into PTY bytes or a clipboard action, honoring per-host
/// backspace remapping (`Default` / `Ascii127` -> `0x7F`, `CtrlH` -> `0x08`).
pub fn translate_key_event_with_backspace(
    key: &Key,
    modifiers: Modifiers,
    text: Option<&str>,
    is_macos: bool,
    backspace: BackspaceMode,
) -> KeyAction {
    if is_command_palette_shortcut(key, modifiers, is_macos)
        || is_broadcast_shortcut(key, modifiers, is_macos)
    {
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

    if let Key::Named(named) = key {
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

    let _ = keyboard::Location::Standard;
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
}
