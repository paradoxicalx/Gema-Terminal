//! Strict fail-closed URL normalization and scheme policy for the built-in browser.

use std::net::IpAddr;

use gema_core::GemaError;
use reqwest::Url;

const BLOCKED_SCHEMES: &[&str] = &[
    "file:",
    "javascript:",
    "data:",
    "chrome:",
    "chrome-extension:",
    "devtools:",
    "vbscript:",
    "view-source:",
];

/// Returns `true` when `raw` begins with a blocked internal/dangerous URI scheme.
pub fn is_blocked_browser_scheme(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    BLOCKED_SCHEMES.iter().any(|s| lower.starts_with(s))
}

/// Validates and normalizes a user- or AI-supplied browser URL.
/// Allows `http://`, `https://`, and `about:blank`; defaults bare private/local/port hosts
/// to `http://` and bare public hosts to `https://`.
pub fn normalize_browser_url(raw: &str) -> Result<String, GemaError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GemaError::Validation("Enter a URL to open".to_string()));
    }
    if is_blocked_browser_scheme(trimmed) {
        return Err(GemaError::Validation(
            "Blocked URL scheme; only http:// and https:// are allowed".to_string(),
        ));
    }
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".to_string());
    }

    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        let host_part = trimmed.split('/').next().unwrap_or(trimmed);
        if looks_local_or_explicit_port(host_part) {
            format!("http://{trimmed}")
        } else {
            format!("https://{trimmed}")
        }
    };

    let parsed = Url::parse(&with_scheme)
        .map_err(|_| GemaError::Validation("Invalid browser URL".to_string()))?;

    match parsed.scheme() {
        "http" | "https" => {
            if parsed.host_str().is_none_or(str::is_empty) {
                return Err(GemaError::Validation("URL is missing a host".to_string()));
            }
            Ok(parsed.to_string())
        }
        other => Err(GemaError::Validation(format!(
            "Unsupported URL scheme '{other}'; only http:// and https:// are allowed"
        ))),
    }
}

fn looks_local_or_explicit_port(host_port: &str) -> bool {
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or(host_port)
    } else if host_port.contains(':') {
        return true;
    } else {
        host_port
    };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower == "::1"
        || lower.ends_with(".local")
        || lower.ends_with(".lan")
        || lower.ends_with(".internal")
        || lower.ends_with(".localhost")
    {
        return true;
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            IpAddr::V6(v6) => v6.is_loopback(),
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_local_ports_domains_and_blocks_dangerous_schemes() {
        assert_eq!(
            normalize_browser_url("127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080/"
        );
        assert_eq!(
            normalize_browser_url("localhost:3000/login").unwrap(),
            "http://localhost:3000/login"
        );
        assert_eq!(
            normalize_browser_url("192.168.1.10").unwrap(),
            "http://192.168.1.10/"
        );
        assert_eq!(
            normalize_browser_url("coolify.example.com").unwrap(),
            "https://coolify.example.com/"
        );
        assert_eq!(normalize_browser_url("about:blank").unwrap(), "about:blank");

        for blocked in [
            "",
            "file:///etc/passwd",
            "FILE:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "chrome://settings",
            "devtools://devtools/bundled/inspector.html",
            "ftp://example.com/file",
        ] {
            assert!(
                normalize_browser_url(blocked).is_err(),
                "expected rejection for `{blocked}`"
            );
        }
    }
}
