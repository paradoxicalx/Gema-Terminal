//! Pure ANSI/VT escape sequence stripper for clean terminal transcript viewing and export.

/// Strips ANSI/VT escape sequences (`CSI`, `OSC`, `DCS`/`APC`/`PM`/`SOS`, and 2-byte `ESC`),
/// normalizes `\r\n` to `\n`, and drops stray `\r` / NUL / BEL control characters while preserving
/// `\n`, `\t`, and valid UTF-8 text.
pub fn strip_ansi_sequences(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1b {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI sequence: ESC [ ... final byte 0x40..=0x7E
                    i += 1;
                    while i < bytes.len() {
                        let c = bytes[i];
                        i += 1;
                        if (0x40..=0x7e).contains(&c) {
                            break;
                        }
                    }
                }
                b']' => {
                    // OSC sequence: ESC ] ... (BEL 0x07 or ST ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'P' | b'_' | b'^' | b'X' => {
                    // DCS / APC / PM / SOS string: terminated by ST (ESC \) or BEL.
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                b'(' | b')' | b'*' | b'+' | b'-' | b'.' | b'/' => {
                    // Charset / 3-byte designation sequence (consume 1 extra char).
                    i += 1;
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                _ => {
                    // Single 2-byte ESC sequence.
                    i += 1;
                }
            }
            continue;
        }

        if b == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                out.push(b'\n');
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }

        if b == 0x00 || b == 0x07 {
            i += 1;
            continue;
        }

        out.push(b);
        i += 1;
    }

    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::strip_ansi_sequences;

    #[test]
    fn strips_csi_osc_crlf_and_preserves_utf8_and_tabs() {
        let raw = "\x1b]0;prod-server\x07\x1b[32mok\x1b[0m\t—\r\nline\x1b[2K\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\rnext\x00\n";
        assert_eq!(strip_ansi_sequences(raw), "ok\t—\nlinelinknext\n");
    }

    #[test]
    fn strips_charset_and_two_byte_escape_sequences() {
        let raw = "\x1b(Bhello\x1b= world\x1bPtmux;\x1b\\\r\n";
        assert_eq!(strip_ansi_sequences(raw), "hello world\n");
    }
}
