//! Reusable snippet template variable extraction and safe interpolation.
//!
//! Matches `Lintas-Terminal/src/renderer/src/util/snippetVariables.ts` (`{{NAME}}` and
//! `{{NAME:defaultValue}}`).

use std::collections::{HashMap, HashSet};

/// Parsed snippet template variable descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnippetVariable {
    pub raw: String,
    pub name: String,
    pub default_value: String,
}

/// Extracts unique snippet variables preserving first-seen order.
pub fn parse_snippet_variables(text: &str) -> Vec<SnippetVariable> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    let mut idx = 0;
    while let Some((start, end, name, default_value)) = next_placeholder(text, idx) {
        if seen.insert(name.clone()) {
            out.push(SnippetVariable {
                raw: text[start..end].to_string(),
                name,
                default_value,
            });
        }
        idx = end;
    }

    out
}

/// Extracts unique variable names preserving first-seen order.
pub fn extract_snippet_variables(text: &str) -> Vec<String> {
    parse_snippet_variables(text)
        .into_iter()
        .map(|v| v.name)
        .collect()
}

/// Replaces `{{NAME}}` / `{{NAME:default}}` placeholders with provided non-empty trimmed
/// values, falling back to `defaultValue` (or `""`).
pub fn replace_snippet_variables(text: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;

    while let Some((start, end, name, default_value)) = next_placeholder(text, idx) {
        out.push_str(&text[idx..start]);
        if let Some(val) = values.get(&name).filter(|v| !v.trim().is_empty()) {
            out.push_str(val);
        } else {
            out.push_str(&default_value);
        }
        idx = end;
    }

    out.push_str(&text[idx..]);
    out
}

fn next_placeholder(text: &str, from: usize) -> Option<(usize, usize, String, String)> {
    let mut search = from;
    while let Some(rel_start) = text[search..].find("{{") {
        let start = search + rel_start;
        let inner_start = start + 2;
        let rel_close = text[inner_start..].find("}}")?;
        let close = inner_start + rel_close;
        let inner = &text[inner_start..close];

        if let Some((name, default_val)) = parse_inner_placeholder(inner) {
            return Some((start, close + 2, name, default_val));
        }

        // Advance past malformed opening braces so valid later placeholders still match.
        search = inner_start;
    }
    None
}

fn parse_inner_placeholder(inner: &str) -> Option<(String, String)> {
    let (raw_name, default_val) = match inner.split_once(':') {
        Some((n, d)) => (n, d),
        None => (inner, ""),
    };
    if raw_name.is_empty()
        || !raw_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some((raw_name.to_string(), default_val.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_variables_with_defaults_and_deduplicates_preserving_order() {
        let tmpl = "journalctl -u {{service:nginx}} -n {{lines:100}} --grep {{service}} {{env}}";
        let vars = parse_snippet_variables(tmpl);
        assert_eq!(vars.len(), 3);
        assert_eq!(
            vars[0],
            SnippetVariable {
                raw: "{{service:nginx}}".to_string(),
                name: "service".to_string(),
                default_value: "nginx".to_string(),
            }
        );
        assert_eq!(vars[1].name, "lines");
        assert_eq!(vars[1].default_value, "100");
        assert_eq!(vars[2].name, "env");
        assert_eq!(vars[2].default_value, "");

        assert_eq!(
            extract_snippet_variables(tmpl),
            vec!["service", "lines", "env"]
        );
    }

    #[test]
    fn replaces_variables_with_defaults_and_preserves_malformed_tokens() {
        let tmpl =
            "docker exec {{bad space}} -it {{container:app}} /bin/sh -c '{{cmd}} {{container}}'";
        let mut values = HashMap::new();
        values.insert("container".to_string(), "  ".to_string()); // whitespace uses default
        values.insert("cmd".to_string(), "ls -la".to_string());

        let rendered = replace_snippet_variables(tmpl, &values);
        assert_eq!(
            rendered,
            "docker exec {{bad space}} -it app /bin/sh -c 'ls -la '"
        );

        values.insert("container".to_string(), "web".to_string());
        assert_eq!(
            replace_snippet_variables(tmpl, &values),
            "docker exec {{bad space}} -it web /bin/sh -c 'ls -la web'"
        );
    }
}
