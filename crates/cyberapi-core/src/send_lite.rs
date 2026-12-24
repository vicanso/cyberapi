//! Lightweight encoding and JSON/form helpers shared between `send` and the
//! lean script-worker build (`--no-default-features`).

use crate::model_basic::KvParam;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// A form or multipart body's fields; an unreadable list is none.
pub fn form_fields(body: &str) -> Vec<KvParam> {
    if body.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(body).unwrap_or_default()
}

/// What `encodeURIComponent` leaves alone.
const URI_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

pub fn encode_uri_component(text: &str) -> String {
    utf8_percent_encode(text, URI_COMPONENT).to_string()
}

/// [`encode_uri_component`] of bytes that need not be UTF-8 (BUG-27).
pub fn encode_uri_bytes(bytes: &[u8]) -> String {
    percent_encoding::percent_encode(bytes, URI_COMPONENT).to_string()
}

/// Whether non-comment line `at` ends with a `,` that only trails because
/// every non-blank line between it and the closing `}` or `]` after it is a
/// `//` comment.
pub(crate) fn has_commented_trailing_comma(lines: &[&str], at: usize) -> bool {
    if !lines[at].trim_end().ends_with(',') {
        return false;
    }
    let mut saw_comment = false;
    for &next in &lines[at + 1..] {
        let trimmed = next.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("//") {
            saw_comment = true;
            continue;
        }
        return saw_comment && (trimmed.starts_with('}') || trimmed.starts_with(']'));
    }
    false
}

/// The text a JSON-looking body is sent as: lines starting with `//` are
/// comments and go (4.3), along with a trailing comma left before `}` or `]`
/// when the final entry after it is commented out.
pub fn strip_json_comments(body: &str) -> String {
    let lines: Vec<&str> = body.split('\n').collect();
    let kept: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect();
    let first = kept.iter().find_map(|line| line.trim().bytes().next());
    let last = kept.iter().rev().find_map(|line| line.trim().bytes().next_back());
    let looks_json = matches!((first, last), (Some(b'{'), Some(b'}')) | (Some(b'['), Some(b']')));
    if !looks_json {
        return body.to_string();
    }
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .map(|(i, &line)| {
            if has_commented_trailing_comma(&lines, i) {
                let trimmed = line.trim_end_matches([' ', '\t', '\r']);
                let prefix = trimmed.strip_suffix(',').unwrap_or(trimmed);
                format!("{prefix}{}", &line[trimmed.len()..])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Bytes as base64 text in JSON: requests and responses cross the bridge.
pub mod base64_bytes {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(serde::de::Error::custom)
    }
}
