//! Quick Connect command parser and address validator ported from `Lintas-Terminal`.

/// Supported Quick Connect target protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickConnectProtocol {
    Ssh,
    Telnet,
    Mosh,
}

/// Parsed Quick Connect target specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickConnectSpec {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub identity_file: Option<String>,
    pub protocol: Option<QuickConnectProtocol>,
}

fn parse_port(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = text.parse().ok()?;
    (port >= 1).then_some(port)
}

fn is_valid_hostname(host: &str) -> bool {
    let bytes = host.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let is_end_char = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let is_mid_char = |b: u8| is_end_char(b) || b == b'.' || b == b'-';

    if bytes.len() == 1 {
        return is_end_char(bytes[0]);
    }
    is_end_char(bytes[0])
        && is_end_char(bytes[bytes.len() - 1])
        && bytes[1..bytes.len() - 1].iter().copied().all(is_mid_char)
}

fn is_valid_ipv6(host: &str) -> bool {
    let (addr, zone) = match host.split_once('%') {
        Some((addr, zone)) => {
            if zone.is_empty()
                || !zone
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
            {
                return false;
            }
            (addr, Some(zone))
        }
        None => (host, None),
    };
    let _ = zone;
    let colon_count = addr.bytes().filter(|b| *b == b':').count();
    colon_count >= 2
        && addr
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
}

fn valid_host(host: &str) -> bool {
    if host.contains(':') {
        is_valid_ipv6(host)
    } else {
        is_valid_hostname(host)
    }
}

/// Trims a host address, removes optional IPv6 brackets, and validates hostname/IP syntax.
pub fn normalize_host_address(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let host = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if !host.is_empty() && valid_host(host) {
        Some(host.to_string())
    } else {
        None
    }
}

/// Parses quick-connect strings (`ssh -p 2222 user@host`, `user@host`, `telnet host 2323`, `mosh user@host`).
pub fn parse_quick_connect(input: &str) -> Option<QuickConnectSpec> {
    let mut tokens: Vec<&str> = input.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }

    let mut explicit_protocol = match tokens[0] {
        "ssh" => {
            tokens.remove(0);
            None
        }
        "telnet" => {
            tokens.remove(0);
            Some(QuickConnectProtocol::Telnet)
        }
        "mosh" => {
            tokens.remove(0);
            Some(QuickConnectProtocol::Mosh)
        }
        _ => None,
    };

    if tokens.is_empty() {
        return None;
    }

    let mut port: Option<u16> = None;
    let mut username: Option<String> = None;
    let mut identity_file: Option<String> = None;
    let mut destination: Option<&str> = None;

    if explicit_protocol == Some(QuickConnectProtocol::Telnet)
        && tokens.len() == 2
        && !tokens[0].starts_with('-')
        && !tokens[1].starts_with('-')
    {
        port = Some(parse_port(tokens[1])?);
        destination = Some(tokens[0]);
    } else {
        let mut idx = 0;
        while idx < tokens.len() {
            let tok = tokens[idx];
            if tok == "-p" || tok == "-l" || tok == "-i" {
                idx += 1;
                let val = *tokens.get(idx)?;
                match tok {
                    "-p" => port = Some(parse_port(val)?),
                    "-l" => username = Some(val.to_string()),
                    "-i" => identity_file = Some(val.to_string()),
                    _ => unreachable!(),
                }
            } else if tok.starts_with('-') || destination.is_some() {
                return None;
            } else {
                destination = Some(tok);
            }
            idx += 1;
        }
    }

    let mut rest = destination?;
    if let Some(stripped) = strip_prefix_case_insensitive(rest, "telnet://") {
        rest = stripped;
        explicit_protocol = Some(QuickConnectProtocol::Telnet);
    } else if let Some(stripped) = strip_prefix_case_insensitive(rest, "mosh://") {
        rest = stripped;
        explicit_protocol = Some(QuickConnectProtocol::Mosh);
    } else if let Some(stripped) = strip_prefix_case_insensitive(rest, "ssh://") {
        rest = stripped;
    }

    if let Some(at_idx) = rest.rfind('@') {
        let user_part = &rest[..at_idx];
        if !user_part.is_empty() {
            username = Some(user_part.to_string());
        }
        rest = &rest[at_idx + 1..];
    }

    let host: &str;
    if let Some(after_open) = rest.strip_prefix('[') {
        let close_idx = after_open.find(']')?;
        host = &after_open[..close_idx];
        let tail = &after_open[close_idx + 1..];
        if !tail.is_empty() {
            let port_str = tail.strip_prefix(':')?;
            let parsed = parse_port(port_str)?;
            port = port.or(Some(parsed));
        }
    } else if rest.matches(':').count() == 1 {
        let (h, p) = rest.split_once(':')?;
        let parsed = parse_port(p)?;
        host = h;
        port = port.or(Some(parsed));
    } else {
        host = rest;
    }

    if host.is_empty() || !valid_host(host) {
        return None;
    }

    let default_port = if explicit_protocol == Some(QuickConnectProtocol::Telnet) {
        23
    } else {
        22
    };

    Some(QuickConnectSpec {
        host: host.to_string(),
        port: port.unwrap_or(default_port),
        username,
        identity_file,
        protocol: explicit_protocol,
    })
}

/// Formats a [`QuickConnectSpec`] into a compact `user@host:port` string.
pub fn format_target(spec: &QuickConnectSpec) -> String {
    let host = if spec.host.contains(':') {
        format!("[{}]", spec.host)
    } else {
        spec.host.clone()
    };
    let with_port = if spec.port == 22 {
        host
    } else {
        format!("{host}:{}", spec.port)
    };
    match &spec.username {
        Some(user) => format!("{user}@{with_port}"),
        None => with_port,
    }
}

fn strip_prefix_case_insensitive<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() < prefix.len() {
        return None;
    }
    let (head, tail) = text.split_at(prefix.len());
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_valid_hosts_and_ipv6_brackets() {
        assert_eq!(
            normalize_host_address("  prod.example.com "),
            Some("prod.example.com".to_string())
        );
        assert_eq!(
            normalize_host_address("[fe80::1%eth0]"),
            Some("fe80::1%eth0".to_string())
        );
        assert_eq!(normalize_host_address(""), None);
        assert_eq!(normalize_host_address("bad host"), None);
    }

    #[test]
    fn parses_ssh_flags_user_port_and_uri_forms() {
        assert_eq!(
            parse_quick_connect("ssh -p 2222 -l alice -i ~/.ssh/id_ed25519 10.0.0.5"),
            Some(QuickConnectSpec {
                host: "10.0.0.5".to_string(),
                port: 2222,
                username: Some("alice".to_string()),
                identity_file: Some("~/.ssh/id_ed25519".to_string()),
                protocol: None,
            })
        );
        assert_eq!(
            parse_quick_connect("ssh://deploy@[::1]:2200"),
            Some(QuickConnectSpec {
                host: "::1".to_string(),
                port: 2200,
                username: Some("deploy".to_string()),
                identity_file: None,
                protocol: None,
            })
        );
    }

    #[test]
    fn parses_telnet_and_mosh_targets() {
        assert_eq!(
            parse_quick_connect("telnet switch.local 2323"),
            Some(QuickConnectSpec {
                host: "switch.local".to_string(),
                port: 2323,
                username: None,
                identity_file: None,
                protocol: Some(QuickConnectProtocol::Telnet),
            })
        );
        assert_eq!(
            parse_quick_connect("telnet://router.lan"),
            Some(QuickConnectSpec {
                host: "router.lan".to_string(),
                port: 23,
                username: None,
                identity_file: None,
                protocol: Some(QuickConnectProtocol::Telnet),
            })
        );
        assert_eq!(
            parse_quick_connect("mosh bob@dev.box"),
            Some(QuickConnectSpec {
                host: "dev.box".to_string(),
                port: 22,
                username: Some("bob".to_string()),
                identity_file: None,
                protocol: Some(QuickConnectProtocol::Mosh),
            })
        );
    }

    #[test]
    fn rejects_invalid_ports_flags_and_empty_targets() {
        assert_eq!(parse_quick_connect(""), None);
        assert_eq!(parse_quick_connect("ssh"), None);
        assert_eq!(parse_quick_connect("ssh -X host"), None);
        assert_eq!(parse_quick_connect("user@host:0"), None);
        assert_eq!(parse_quick_connect("user@host:70000"), None);
        assert_eq!(parse_quick_connect("host1 host2"), None);
    }

    #[test]
    fn formats_target_with_ipv6_brackets_and_non_default_port() {
        let spec = QuickConnectSpec {
            host: "::1".to_string(),
            port: 2222,
            username: Some("root".to_string()),
            identity_file: None,
            protocol: None,
        };
        assert_eq!(format_target(&spec), "root@[::1]:2222");
    }
}
