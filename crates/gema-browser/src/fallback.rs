//! Lightweight HTTP/HTML Reader fallback when Chromium is unavailable.

use std::time::Duration;

use gema_core::GemaError;

use crate::url_policy::normalize_browser_url;

const MAX_BODY_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackPage {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub title: String,
    pub body_text: String,
    pub links: Vec<(String, String)>,
}

/// Fetches a page via HTTP(S) and renders HTML or JSON cleanly for the built-in reader & AI context.
pub async fn fetch_fallback_page(
    raw_url: &str,
    ignore_tls_errors: bool,
) -> Result<FallbackPage, GemaError> {
    let url = normalize_browser_url(raw_url)?;
    if url == "about:blank" {
        return Ok(FallbackPage {
            url,
            status: 200,
            content_type: "text/plain".into(),
            title: "Blank Page".into(),
            body_text: String::new(),
            links: Vec::new(),
        });
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .danger_accept_invalid_certs(ignore_tls_errors)
        .build()
        .map_err(|e| GemaError::Protocol(format!("HTTP client init failed: {e}")))?;

    let resp = client
        .get(&url)
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 GemaTerminal-Reader/1.0",
        )
        .send()
        .await
        .map_err(|e| GemaError::Protocol(format!("Failed to load {url}: {e}")))?;

    let final_url = resp.url().to_string();
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/plain")
        .to_string();

    let raw_bytes = resp
        .bytes()
        .await
        .map_err(|e| GemaError::Protocol(format!("Failed reading body: {e}")))?;
    let capped = if raw_bytes.len() > MAX_BODY_BYTES {
        &raw_bytes[..MAX_BODY_BYTES]
    } else {
        &raw_bytes[..]
    };
    let text = String::from_utf8_lossy(capped).into_owned();
    Ok(parse_fallback_body(
        &final_url,
        status,
        &content_type,
        &text,
    ))
}

pub fn parse_fallback_body(url: &str, status: u16, content_type: &str, raw: &str) -> FallbackPage {
    let ct_lower = content_type.to_ascii_lowercase();
    if ct_lower.contains("json") {
        let pretty = serde_json::from_str::<serde_json::Value>(raw)
            .and_then(|v| serde_json::to_string_pretty(&v))
            .unwrap_or_else(|_| raw.to_string());
        return FallbackPage {
            url: url.to_string(),
            status,
            content_type: content_type.to_string(),
            title: url.to_string(),
            body_text: pretty,
            links: Vec::new(),
        };
    }

    if ct_lower.contains("html") || raw.trim_start().starts_with('<') {
        let title = extract_html_title(raw).unwrap_or_else(|| url.to_string());
        let links = extract_html_links(raw, url);
        let body_text = strip_html_to_text(raw);
        return FallbackPage {
            url: url.to_string(),
            status,
            content_type: content_type.to_string(),
            title,
            body_text,
            links,
        };
    }

    FallbackPage {
        url: url.to_string(),
        status,
        content_type: content_type.to_string(),
        title: url.to_string(),
        body_text: raw.trim().to_string(),
        links: Vec::new(),
    }
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let after_gt = html[start..].find('>')? + start + 1;
    let end = lower[after_gt..].find("</title>")? + after_gt;
    let title = decode_basic_entities(html[after_gt..end].trim());
    (!title.is_empty()).then_some(title)
}

fn extract_html_links(html: &str, base_url: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let base = reqwest::Url::parse(base_url).ok();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0usize;

    while out.len() < 30 {
        let Some(rel_idx) = lower[pos..].find("<a ") else {
            break;
        };
        let a_start = pos + rel_idx;
        let Some(a_end_rel) = lower[a_start..].find("</a>") else {
            break;
        };
        let a_end = a_start + a_end_rel;
        let chunk = &html[a_start..a_end];
        if let Some(href_val) = extract_attr(chunk, "href") {
            let resolved = if let Some(ref b) = base {
                b.join(href_val.trim()).ok().map(|u| u.to_string())
            } else {
                Some(href_val.trim().to_string())
            };
            if let Some(href) = resolved {
                if normalize_browser_url(&href).is_ok() {
                    let label = chunk
                        .find('>')
                        .map(|gt| strip_html_to_text(&chunk[gt + 1..]))
                        .unwrap_or_default();
                    let final_label = if label.is_empty() {
                        href.clone()
                    } else {
                        label
                    };
                    out.push((final_label, href));
                }
            }
        }
        pos = a_end + 4;
    }
    out
}

fn extract_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let idx = lower.find(&needle)?;
    let rest = tag[idx + needle.len()..].trim_start();
    if let Some(inner) = rest.strip_prefix('"') {
        inner.split('"').next()
    } else if let Some(inner) = rest.strip_prefix('\'') {
        inner.split('\'').next()
    } else {
        rest.split_whitespace().next()
    }
}

fn strip_html_to_text(html: &str) -> String {
    let mut cleaned = String::with_capacity(html.len() / 2);
    let bytes = html.as_bytes();
    let mut i = 0usize;
    let mut skip_tag_end: Option<&str> = None;

    while i < bytes.len() {
        if let Some(end_marker) = skip_tag_end {
            let lower_slice = html[i..].to_ascii_lowercase();
            if let Some(rel) = lower_slice.find(end_marker) {
                i += rel + end_marker.len();
                skip_tag_end = None;
                continue;
            } else {
                break;
            }
        }
        if bytes[i] == b'<' {
            let rem_lower = html[i..].to_ascii_lowercase();
            if rem_lower.starts_with("<script") {
                skip_tag_end = Some("</script>");
                continue;
            }
            if rem_lower.starts_with("<style") {
                skip_tag_end = Some("</style>");
                continue;
            }
            if rem_lower.starts_with("<br")
                || rem_lower.starts_with("<p")
                || rem_lower.starts_with("</p")
                || rem_lower.starts_with("<div")
                || rem_lower.starts_with("</div")
                || rem_lower.starts_with("<li")
                || rem_lower.starts_with("<tr")
                || rem_lower.starts_with("<h1")
                || rem_lower.starts_with("<h2")
                || rem_lower.starts_with("<h3")
            {
                cleaned.push('\n');
            }
            if let Some(gt) = html[i..].find('>') {
                i += gt + 1;
            } else {
                break;
            }
        } else {
            let ch = html[i..].chars().next().unwrap_or(' ');
            cleaned.push(ch);
            i += ch.len_utf8();
        }
    }

    let decoded = decode_basic_entities(&cleaned);
    let mut lines = Vec::new();
    for raw in decoded.lines() {
        let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    lines.join("\n")
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_html_and_json_fallback_bodies_cleanly() {
        let html = r#"
            <html>
              <head><title>Coolify &amp; Ops</title><style>.x{color:red}</style></head>
              <body>
                <script>console.log('ignored')</script>
                <h1>Service Status</h1>
                <p>All containers healthy</p>
                <a href="/logs">View Logs</a>
              </body>
            </html>
        "#;
        let page = parse_fallback_body("http://127.0.0.1:8000/", 200, "text/html", html);
        assert_eq!(page.title, "Coolify & Ops");
        assert!(page.body_text.contains("Service Status"));
        assert!(page.body_text.contains("All containers healthy"));
        assert!(!page.body_text.contains("console.log"));
        assert!(!page.body_text.contains(".x{color:red}"));
        assert_eq!(
            page.links,
            vec![("View Logs".into(), "http://127.0.0.1:8000/logs".into())]
        );

        let json_page = parse_fallback_body(
            "http://127.0.0.1:8080/health",
            200,
            "application/json",
            r#"{"status":"ok","up":true}"#,
        );
        assert!(json_page.body_text.contains("\"status\": \"ok\""));
    }
}
