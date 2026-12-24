//! Server-only per-API comments and `@username` mentions (#11).
//!
//! Comments live solely on `cyberapi-bridge` for shared server projects: they do
//! not alter `ProjectConfig`, `Collection.revision`, exports, backups, or
//! local-only items.

use crate::{AccountId, CollectionId, ItemId, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Upper bound on a single comment body, in Unicode scalar values.
pub const MAX_COMMENT_CHARS: usize = 2_000;

/// Maximum account-name length mirrored from `directory::MAX_ACCOUNT_NAME_CHARS`
/// so `comments` builds without the `full` feature too.
const MAX_MENTION_CHARS: usize = 64;

/// A single comment posted on a synced server API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiComment {
    pub id: String,
    pub collection: CollectionId,
    pub api: ItemId,
    pub author: AccountId,
    pub author_name: String,
    #[serde(default)]
    pub author_display_name: String,
    pub body: String,
    /// Validated account `name`s resolved on the server from `@mentions`.
    #[serde(default)]
    pub mentions: Vec<String>,
    pub created_at: Timestamp,
}

impl ApiComment {
    /// Human-readable label matching [`crate::directory::AccountInfo::label`].
    pub fn author_label(&self) -> &str {
        if self.author_display_name.trim().is_empty() {
            &self.author_name
        } else {
            &self.author_display_name
        }
    }
}

/// Input submitted when posting a new comment on an API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewComment {
    pub collection: CollectionId,
    pub api: ItemId,
    pub body: String,
}

/// A project member who can be `@mention`ed in a comment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionAccount {
    pub id: AccountId,
    pub name: String,
    #[serde(default)]
    pub display_name: String,
}

impl MentionAccount {
    pub fn label(&self) -> &str {
        if self.display_name.trim().is_empty() {
            &self.name
        } else {
            &self.display_name
        }
    }
}

/// An unread (or recently read) `@mention` addressed to the signed-in reader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentMention {
    pub id: String,
    pub comment_id: String,
    pub collection: CollectionId,
    #[serde(default)]
    pub collection_name: String,
    pub api: ItemId,
    #[serde(default)]
    pub api_name: String,
    pub author: AccountId,
    pub author_name: String,
    #[serde(default)]
    pub author_display_name: String,
    pub body: String,
    pub created_at: Timestamp,
    #[serde(default)]
    pub read_at: Option<Timestamp>,
}

impl CommentMention {
    pub fn author_label(&self) -> &str {
        if self.author_display_name.trim().is_empty() {
            &self.author_name
        } else {
            &self.author_display_name
        }
    }
}

/// Validation result for a proposed comment body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentBodyError {
    Empty,
    TooLong,
}

/// Trims surrounding blank lines/spaces and ensures the comment body is
/// non-empty and within [`MAX_COMMENT_CHARS`].
pub fn validate_comment_body(body: &str) -> Result<String, CommentBodyError> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(CommentBodyError::Empty);
    }
    if trimmed.chars().count() > MAX_COMMENT_CHARS {
        return Err(CommentBodyError::TooLong);
    }
    Ok(trimmed.to_string())
}

fn blocks_mention_prefix(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '+' | '/' | '\\' | '%' | '=' | ':')
}

fn ends_mention_token(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '@' | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '"'
                | '\''
                | '`'
                | '/'
                | '\\'
                | '|'
                | '，'
                | '。'
                | '；'
                | '：'
                | '！'
                | '？'
                | '（'
                | '）'
                | '【'
                | '】'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '、'
                | '《'
                | '》'
        )
}

/// Extracts `@username` tokens from `body`, preserving first-seen order and
/// ignoring email addresses (`user@example.com`) and URL authorities
/// (`https://user@host`).
pub fn parse_mentions(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut prev: Option<char> = None;
    for (idx, ch) in body.char_indices() {
        if ch == '@' && prev.is_none_or(|before| !blocks_mention_prefix(before)) {
            let start = idx + ch.len_utf8();
            let mut end = start;
            for (next_idx, next_ch) in body[start..].char_indices() {
                if ends_mention_token(next_ch) {
                    break;
                }
                end = start + next_idx + next_ch.len_utf8();
            }
            let raw = body[start..end].trim_end_matches('.');
            if !raw.is_empty() && raw.chars().count() <= MAX_MENTION_CHARS && seen.insert(raw.to_string()) {
                out.push(raw.to_string());
            }
        }
        prev = Some(ch);
    }
    out
}

/// Finds an active `@prefix` mention token ending at `cursor_byte` for editor
/// autocomplete, returning `(at_byte_index, prefix_without_at)`.
pub fn mention_query_at(text: &str, cursor_byte: usize) -> Option<(usize, &str)> {
    let cursor = cursor_byte.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let before_cursor = &text[..cursor];
    let (at_idx, _) = before_cursor.char_indices().rfind(|&(_, ch)| ch == '@')?;
    let prev = text[..at_idx].chars().next_back();
    if prev.is_some_and(blocks_mention_prefix) {
        return None;
    }
    let query = &before_cursor[at_idx + 1..];
    if query.chars().any(ends_mention_token) || query.chars().count() > MAX_MENTION_CHARS {
        return None;
    }
    Some((at_idx, query))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mentions_and_skips_emails_and_urls() {
        assert_eq!(
            parse_mentions("Hi @alice, please ask @bob.smith and @张三! Duplicate @alice."),
            vec!["alice", "bob.smith", "张三"]
        );
        assert_eq!(parse_mentions("请@alice 看下（@bob）"), vec!["alice", "bob"]);
        assert_eq!(parse_mentions("请@张三 确认！"), vec!["张三"]);
        assert!(parse_mentions("email alice@example.com or a.b+tag@x.dev").is_empty());
        assert!(parse_mentions("url https://user@host.local:8080/path").is_empty());
        assert!(parse_mentions("alone @ or trailing @").is_empty());
    }

    #[test]
    fn mention_autocomplete_finds_active_query() {
        let text = "Check with @ali";
        assert_eq!(mention_query_at(text, text.len()), Some((11, "ali")));
        let bare = "@";
        assert_eq!(mention_query_at(bare, 1), Some((0, "")));
        let done = "Check @alice ";
        assert_eq!(mention_query_at(done, done.len()), None);
        let email = "mail alice@ex";
        assert_eq!(mention_query_at(email, email.len()), None);
    }

    #[test]
    fn validates_comment_body_bounds() {
        assert_eq!(validate_comment_body("  \n\t "), Err(CommentBodyError::Empty));
        assert_eq!(validate_comment_body("  hello  "), Ok("hello".to_string()));
        let too_long = "a".repeat(MAX_COMMENT_CHARS + 1);
        assert_eq!(validate_comment_body(&too_long), Err(CommentBodyError::TooLong));
        let max = "字".repeat(MAX_COMMENT_CHARS);
        assert_eq!(validate_comment_body(&max).as_deref(), Ok(max.as_str()));
    }
}
