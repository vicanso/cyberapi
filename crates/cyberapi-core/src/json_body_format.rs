//! Lossy-friendly JSON / JSONL request body formatter (F4.7+).
//!
//! Formats strict JSON and JSONL / multi-value JSON streams, normalizes
//! relaxed JSON (unquoted keys, single quotes, backticks, comments, trailing
//! commas, missing commas, Python/JS literals, relaxed numbers, Windows-style
//! backslashes) into valid 4-space JSON, and falls back to best-effort
//! lexical indentation when the input still has incomplete structure.
//! `{{…}}` template expressions stay untouched throughout.

use crate::format::{JSON_INDENT, json};

/// Outcome of formatting a request body as JSON or JSONL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormattedBody {
    /// Parsed as one or more valid JSON documents after comment/template
    /// handling or relaxed-JSON normalization.
    Valid(String),
    /// Could not be parsed completely (for example, unclosed delimiter or
    /// missing value), so lexical 4-space indentation was applied instead.
    BestEffort { text: String, problem: String },
}

/// Formats `body` as 4-space JSON or JSONL, auto-normalizing relaxed syntax
/// and falling back to best-effort lexical indentation for incomplete JSON.
///
/// Returns `Err` when `body` is blank or contains no JSON structure (plain text).
pub fn format_body(body: &str) -> Result<FormattedBody, String> {
    if body.trim().is_empty() {
        return Err("EOF while parsing a value at line 1 column 0".to_string());
    }
    if let Ok(pretty) = format_strict_stream(body) {
        return Ok(FormattedBody::Valid(pretty));
    }

    let mut sentinel = Sentinel::for_body(body);
    let lexed = lex_relaxed(body, &mut sentinel);
    let has_delimiters = lexed.tokens.iter().any(|t| {
        matches!(
            t,
            LexToken::LBrace | LexToken::RBrace | LexToken::LBracket | LexToken::RBracket
        )
    });
    if !lexed.unclosed_quote {
        let normalized = emit_normalized(&lexed.tokens, &sentinel);
        match format_valid_stream(&normalized, &sentinel) {
            Ok(pretty) => return Ok(FormattedBody::Valid(pretty)),
            Err(problem) => {
                if !has_delimiters {
                    return Err(problem);
                }
                let indented = sentinel.restore(&lexical_indent(&normalized));
                return Ok(FormattedBody::BestEffort {
                    text: indented,
                    problem,
                });
            }
        }
    }

    if !has_delimiters {
        return Err(strict_error(body));
    }
    let problem = strict_error(body);
    let mut fallback_sentinel = Sentinel::for_body(body);
    let masked = mask_templates(body, false, &mut fallback_sentinel);
    let indented = fallback_sentinel.restore(&lexical_indent(&masked));
    Ok(FormattedBody::BestEffort {
        text: indented,
        problem,
    })
}

fn strict_error(body: &str) -> String {
    serde_json::from_str::<serde::de::IgnoredAny>(body)
        .err()
        .map(|err| err.to_string())
        .unwrap_or_else(|| "invalid JSON".to_string())
}

struct Sentinel<'a> {
    start: String,
    end: String,
    templates: Vec<(&'a str, bool)>,
}

impl<'a> Sentinel<'a> {
    fn for_body(body: &str) -> Self {
        for attempt in 0usize.. {
            let start = if attempt == 0 {
                "\u{E000}".to_string()
            } else {
                format!("\u{E000}t{attempt}_")
            };
            let end = if attempt == 0 {
                "\u{E001}".to_string()
            } else {
                format!("_{attempt}\u{E001}")
            };
            if !body.contains(&start) && !body.contains(&end) {
                return Self {
                    start,
                    end,
                    templates: Vec::new(),
                };
            }
        }
        unreachable!()
    }

    fn push(&mut self, raw: &'a str, in_string: bool) -> usize {
        let id = self.templates.len();
        self.templates.push((raw, in_string));
        id
    }

    fn tag(&self, id: usize) -> String {
        format!("{}{id}{}", self.start, self.end)
    }

    fn restore(&self, text: &str) -> String {
        if self.templates.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            if rest.starts_with('"')
                && rest[1..].starts_with(&self.start)
                && let Some((idx, consumed)) = self.parse_tag(&rest[1..])
                && rest[1 + consumed..].starts_with('"')
                && !self.templates[idx].1
            {
                out.push_str(self.templates[idx].0);
                at += 1 + consumed + 1;
                continue;
            }
            if rest.starts_with(&self.start)
                && let Some((idx, consumed)) = self.parse_tag(rest)
            {
                out.push_str(self.templates[idx].0);
                at += consumed;
                continue;
            }
            let Some(ch) = rest.chars().next() else {
                break;
            };
            out.push(ch);
            at += ch.len_utf8();
        }
        out
    }

    fn parse_tag(&self, slice: &str) -> Option<(usize, usize)> {
        let after_start = slice.strip_prefix(&self.start)?;
        let end_at = after_start.find(&self.end)?;
        let idx: usize = after_start[..end_at].parse().ok()?;
        (idx < self.templates.len()).then_some((idx, self.start.len() + end_at + self.end.len()))
    }
}

fn format_strict_stream(body: &str) -> Result<String, String> {
    let text = crate::send::strip_json_comments(body);
    let mut sentinel = Sentinel::for_body(&text);
    let held = mask_templates(&text, true, &mut sentinel);
    format_valid_stream(&held, &sentinel)
}

fn mask_templates<'a>(text: &'a str, strict_json: bool, sentinel: &mut Sentinel<'a>) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut quote, mut escaped) = (None, false);
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with("{{")
            && let Some(end) = text[at..].find("}}").map(|found| at + found + 2)
        {
            let id = sentinel.push(&text[at..end], quote.is_some());
            let tag = sentinel.tag(id);
            if strict_json && quote.is_none() {
                out.push('"');
                out.push_str(&tag);
                out.push('"');
            } else {
                out.push_str(&tag);
            }
            at = end;
            escaped = false;
            continue;
        }
        let Some(ch) = text[at..].chars().next() else {
            break;
        };
        match quote {
            Some(_) if escaped => escaped = false,
            Some(_) if ch == '\\' => escaped = true,
            Some(q) if ch == q => quote = None,
            None if ch == '"' || (!strict_json && matches!(ch, '\'' | '`')) => quote = Some(ch),
            _ => {}
        }
        out.push(ch);
        at += ch.len_utf8();
    }
    out
}

fn format_valid_stream(text: &str, sentinel: &Sentinel<'_>) -> Result<String, String> {
    let mut out = Vec::new();
    let mut stream = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>();
    for item in &mut stream {
        let value = item.map_err(|err| err.to_string())?;
        out.push(json(&value));
    }
    if out.is_empty() {
        return Err("EOF while parsing a value at line 1 column 0".to_string());
    }
    Ok(sentinel.restore(&out.join("\n")))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LexToken {
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Quoted(String),
    Template(usize),
    Atom(String),
}

struct LexResult {
    tokens: Vec<LexToken>,
    unclosed_quote: bool,
}

fn lex_relaxed<'a>(text: &'a str, sentinel: &mut Sentinel<'a>) -> LexResult {
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if let Some(ch) = rest.chars().next()
            && ch.is_whitespace()
        {
            at += ch.len_utf8();
            continue;
        }
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if let Some(after) = rest.strip_prefix("/*") {
            if let Some(end) = after.find("*/") {
                at += 2 + end + 2;
                continue;
            }
            return LexResult {
                tokens,
                unclosed_quote: true,
            };
        }
        if rest.starts_with("{{")
            && let Some(end) = rest.find("}}").map(|found| found + 2)
        {
            let id = sentinel.push(&text[at..at + end], false);
            tokens.push(LexToken::Template(id));
            at += end;
            continue;
        }
        let Some(ch) = rest.chars().next() else {
            break;
        };
        let simple = match ch {
            '{' => Some(LexToken::LBrace),
            '}' => Some(LexToken::RBrace),
            '[' => Some(LexToken::LBracket),
            ']' => Some(LexToken::RBracket),
            ':' => Some(LexToken::Colon),
            ',' => Some(LexToken::Comma),
            _ => None,
        };
        if let Some(tok) = simple {
            tokens.push(tok);
            at += ch.len_utf8();
            continue;
        }
        if matches!(ch, '"' | '\'' | '`') {
            let (quoted, next_at, unclosed) = scan_quoted(text, at, ch, sentinel);
            tokens.push(LexToken::Quoted(quoted));
            at = next_at;
            if unclosed {
                return LexResult {
                    tokens,
                    unclosed_quote: true,
                };
            }
            continue;
        }
        let (atom, next_at) = scan_atom(text, at, sentinel);
        tokens.push(LexToken::Atom(atom));
        at = next_at;
    }
    LexResult {
        tokens,
        unclosed_quote: false,
    }
}

fn scan_quoted<'a>(text: &'a str, start: usize, quote: char, sentinel: &mut Sentinel<'a>) -> (String, usize, bool) {
    let mut out = String::with_capacity(32);
    out.push('"');
    let mut at = start + quote.len_utf8();
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with("{{")
            && let Some(end) = rest.find("}}").map(|found| found + 2)
        {
            let id = sentinel.push(&text[at..at + end], true);
            out.push_str(&sentinel.tag(id));
            at += end;
            continue;
        }
        let Some(ch) = rest.chars().next() else {
            break;
        };
        if ch == quote {
            out.push('"');
            return (out, at + ch.len_utf8(), false);
        }
        if ch == '\\' {
            let step = push_escaped_char(&rest[1..], &mut out);
            if step == 0 {
                out.push_str("\\\\\"");
                return (out, text.len(), true);
            }
            at += 1 + step;
            continue;
        }
        push_json_string_char(ch, &mut out);
        at += ch.len_utf8();
    }
    out.push('"');
    (out, text.len(), true)
}

fn push_escaped_char(after_slash: &str, out: &mut String) -> usize {
    let Some(next) = after_slash.chars().next() else {
        return 0;
    };
    let len = next.len_utf8();
    match next {
        '\n' => len,
        '\r' => {
            if after_slash.starts_with("\r\n") {
                2
            } else {
                1
            }
        }
        '\'' | '`' => {
            out.push(next);
            len
        }
        '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' => {
            out.push('\\');
            out.push(next);
            len
        }
        'u' => {
            if after_slash.len() >= 5 && after_slash[1..5].bytes().all(|b| b.is_ascii_hexdigit()) {
                out.push_str("\\u");
                out.push_str(&after_slash[1..5]);
                5
            } else {
                out.push_str("\\\\u");
                1
            }
        }
        'x' => {
            if after_slash.len() >= 3 && after_slash[1..3].bytes().all(|b| b.is_ascii_hexdigit()) {
                out.push_str("\\u00");
                out.push_str(&after_slash[1..3]);
                3
            } else {
                out.push_str("\\\\x");
                1
            }
        }
        _ => {
            out.push_str("\\\\");
            push_json_string_char(next, out);
            len
        }
    }
}

fn push_json_string_char(ch: char, out: &mut String) {
    match ch {
        '"' => out.push_str("\\\""),
        '\\' => out.push_str("\\\\"),
        '\x08' => out.push_str("\\b"),
        '\x0c' => out.push_str("\\f"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
        c => out.push(c),
    }
}

fn scan_atom<'a>(text: &'a str, start: usize, sentinel: &mut Sentinel<'a>) -> (String, usize) {
    let mut atom = String::new();
    let mut at = start;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with("//") || rest.starts_with("/*") {
            break;
        }
        if rest.starts_with("{{")
            && let Some(end) = rest.find("}}").map(|found| found + 2)
        {
            let id = sentinel.push(&text[at..at + end], true);
            atom.push_str(&sentinel.tag(id));
            at += end;
            continue;
        }
        let Some(ch) = rest.chars().next() else {
            break;
        };
        if ch.is_whitespace() || matches!(ch, '{' | '}' | '[' | ']' | ':' | ',' | '"' | '\'' | '`') {
            break;
        }
        atom.push(ch);
        at += ch.len_utf8();
    }
    (atom, at)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Object,
    Array,
}

fn emit_normalized(tokens: &[LexToken], sentinel: &Sentinel<'_>) -> String {
    let mut out = String::new();
    let mut stack: Vec<Container> = Vec::new();
    let mut after_value = false;
    for (idx, tok) in tokens.iter().enumerate() {
        let next = tokens.get(idx + 1);
        match tok {
            LexToken::Comma => {
                let prev = idx.checked_sub(1).and_then(|i| tokens.get(i));
                if (!after_value && !matches!(prev, Some(LexToken::Colon)))
                    || matches!(next, None | Some(LexToken::RBrace | LexToken::RBracket))
                {
                    continue;
                }
                out.push(',');
                after_value = false;
            }
            LexToken::Colon => {
                out.push(':');
                after_value = false;
            }
            LexToken::LBrace | LexToken::LBracket => {
                push_implicit_separator(&mut out, &stack, &mut after_value);
                let is_obj = matches!(tok, LexToken::LBrace);
                out.push(if is_obj { '{' } else { '[' });
                stack.push(if is_obj { Container::Object } else { Container::Array });
            }
            LexToken::RBrace | LexToken::RBracket => {
                let is_obj = matches!(tok, LexToken::RBrace);
                if matches!(stack.last(), Some(c) if (*c == Container::Object) == is_obj) {
                    stack.pop();
                }
                out.push(if is_obj { '}' } else { ']' });
                after_value = true;
            }
            LexToken::Quoted(s) => {
                push_implicit_separator(&mut out, &stack, &mut after_value);
                out.push_str(s);
                after_value = true;
            }
            LexToken::Template(id) => {
                push_implicit_separator(&mut out, &stack, &mut after_value);
                out.push('"');
                out.push_str(&sentinel.tag(*id));
                out.push('"');
                after_value = true;
            }
            LexToken::Atom(raw) => {
                push_implicit_separator(&mut out, &stack, &mut after_value);
                let is_key = stack.last() == Some(&Container::Object) && matches!(next, Some(LexToken::Colon));
                out.push_str(&normalize_atom(raw, is_key, !stack.is_empty()));
                after_value = true;
            }
        }
    }
    out
}

fn push_implicit_separator(out: &mut String, stack: &[Container], after_value: &mut bool) {
    if !*after_value {
        return;
    }
    if stack.is_empty() {
        out.push('\n');
    } else {
        out.push(',');
    }
    *after_value = false;
}

fn normalize_atom(raw: &str, is_key: bool, in_container: bool) -> String {
    if is_key {
        return json_quoted(raw);
    }
    match raw {
        "true" | "True" => "true".to_string(),
        "false" | "False" => "false".to_string(),
        "null" | "None" | "undefined" => "null".to_string(),
        _ => {
            if let Some(num) = normalize_number(raw) {
                num
            } else if in_container {
                json_quoted(raw)
            } else {
                raw.to_string()
            }
        }
    }
}

fn json_quoted(raw: &str) -> String {
    serde_json::to_string(raw).unwrap_or_else(|_| format!("\"{raw}\""))
}

fn normalize_number(raw: &str) -> Option<String> {
    if !raw.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    let clean = strip_digit_underscores(raw)?;
    let (neg, unsigned) = match clean.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, clean.strip_prefix('+').unwrap_or(&clean)),
    };
    let sign = if neg { "-" } else { "" };
    let candidate = if unsigned.starts_with('.') {
        format!("{sign}0{unsigned}")
    } else if unsigned.ends_with('.') && unsigned[..unsigned.len() - 1].bytes().all(|b| b.is_ascii_digit()) {
        format!("{sign}{unsigned}0")
    } else {
        format!("{sign}{unsigned}")
    };
    serde_json::from_str::<serde_json::Number>(&candidate)
        .is_ok()
        .then_some(candidate)
}

fn strip_digit_underscores(raw: &str) -> Option<String> {
    if !raw.contains('_') {
        return Some(raw.to_string());
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'_' {
            let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            let next_digit = i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
            if !(prev_digit && next_digit) {
                return None;
            }
            continue;
        }
        out.push(b as char);
    }
    Some(out)
}

struct IndentState {
    out: Vec<u8>,
    depth: usize,
    scalar: bool,
    between: bool,
}

impl IndentState {
    fn newline(&mut self) {
        self.out.push(b'\n');
        self.out.extend(std::iter::repeat_n(b' ', self.depth * JSON_INDENT));
    }

    fn flush_between(&mut self) {
        if std::mem::take(&mut self.between) {
            self.out.push(b'\n');
        }
    }
}

fn lexical_indent(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut st = IndentState {
        out: Vec::with_capacity(text.len().saturating_mul(2) + 32),
        depth: 0,
        scalar: false,
        between: false,
    };
    let (mut at, mut quote, mut escaped) = (0usize, None::<u8>, false);
    while at < bytes.len() {
        let b = bytes[at];
        at += 1;
        if let Some(q) = quote {
            st.out.push(b);
            escaped = if escaped { false } else { b == b'\\' };
            if !escaped && b == q {
                quote = None;
                st.between = st.depth == 0;
            }
            continue;
        }
        step_lexical(bytes, &mut at, b, &mut quote, &mut st);
    }
    String::from_utf8(st.out)
        .unwrap_or_default()
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .to_string()
}

fn step_lexical(bytes: &[u8], at: &mut usize, b: u8, quote: &mut Option<u8>, st: &mut IndentState) {
    match b {
        b' ' | b'\t' | b'\n' | b'\r' => {
            st.between |= st.scalar && st.depth == 0;
            st.scalar = false;
        }
        b'"' | b'\'' | b'`' => {
            st.flush_between();
            st.scalar = false;
            *quote = Some(b);
            st.out.push(b);
        }
        b'{' | b'[' => {
            st.flush_between();
            st.scalar = false;
            let close = if b == b'{' { b'}' } else { b']' };
            if let Some(skip) = bytes[*at..].iter().position(|n| !n.is_ascii_whitespace())
                && bytes[*at + skip] == close
            {
                st.out.extend_from_slice(&[b, close]);
                *at += skip + 1;
                st.between = st.depth == 0;
                return;
            }
            st.out.push(b);
            st.depth += 1;
            st.newline();
        }
        b'}' | b']' => {
            st.scalar = false;
            st.depth = st.depth.saturating_sub(1);
            trim_trailing_indent(&mut st.out);
            st.newline();
            st.out.push(b);
            st.between = st.depth == 0;
        }
        b',' => {
            st.scalar = false;
            if !st.out.ends_with(b": ") {
                trim_trailing_spaces(&mut st.out);
            }
            st.out.push(b',');
            st.newline();
        }
        b':' => {
            st.scalar = false;
            trim_trailing_spaces(&mut st.out);
            st.out.extend_from_slice(b": ");
        }
        _ => {
            if !st.scalar {
                st.flush_between();
            }
            st.scalar = true;
            st.out.push(b);
        }
    }
}

fn trim_trailing_spaces(out: &mut Vec<u8>) {
    while matches!(out.last(), Some(b' ' | b'\t')) {
        out.pop();
    }
}

fn trim_trailing_indent(out: &mut Vec<u8>) {
    let mut len = out.len();
    while len > 0 && matches!(out[len - 1], b' ' | b'\t') {
        len -= 1;
    }
    if len > 0 && out[len - 1] == b'\n' {
        out.truncate(len - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn formats_standard_json_and_strict_jsonl_with_templates() {
        let jsonl = "{\"a\":1,\"t\":{{value(x)}}}\n{\"b\":\"hi-{{name}}\"}\n";
        let expected = concat!(
            "{\n",
            "    \"a\": 1,\n",
            "    \"t\": {{value(x)}}\n",
            "}\n",
            "{\n",
            "    \"b\": \"hi-{{name}}\"\n",
            "}"
        );
        assert_eq!(format_body(jsonl), Ok(FormattedBody::Valid(expected.to_string())));
        // Idempotent when called on already-formatted JSONL.
        assert_eq!(format_body(expected), Ok(FormattedBody::Valid(expected.to_string())));
    }

    #[test]
    fn normalizes_relaxed_json_and_relaxed_jsonl() {
        let relaxed = "{\n\
            // line comment\n\
            /* block\n\
               comment */\n\
            name: 'alice \"bob\" \\'c\\'',\n\
            note: `back\\`tick`,\n\
            url: \"https://example.com/a/*b*/\",\n\
            active: True,\n\
            extra: None,\n\
            missing: undefined,\n\
            count: +1_000,\n\
            ratio: .5,\n\
            whole: 5.,\n\
            None: 'literal-key',\n\
            path: \"C:\\users\\demo\",\n\
            tpl: {{value(token)}},\n\
            greet: 'hi {{user}}',\n\
            env: prod\n\
            tags: ['x' 'y',],\n\
        }\n\
        {second: [False, -.5, ok],}\n";
        let expected = concat!(
            "{\n",
            "    \"name\": \"alice \\\"bob\\\" 'c'\",\n",
            "    \"note\": \"back`tick\",\n",
            "    \"url\": \"https://example.com/a/*b*/\",\n",
            "    \"active\": true,\n",
            "    \"extra\": null,\n",
            "    \"missing\": null,\n",
            "    \"count\": 1000,\n",
            "    \"ratio\": 0.5,\n",
            "    \"whole\": 5.0,\n",
            "    \"None\": \"literal-key\",\n",
            "    \"path\": \"C:\\\\users\\\\demo\",\n",
            "    \"tpl\": {{value(token)}},\n",
            "    \"greet\": \"hi {{user}}\",\n",
            "    \"env\": \"prod\",\n",
            "    \"tags\": [\n",
            "        \"x\",\n",
            "        \"y\"\n",
            "    ]\n",
            "}\n",
            "{\n",
            "    \"second\": [\n",
            "        false,\n",
            "        -0.5,\n",
            "        \"ok\"\n",
            "    ]\n",
            "}"
        );
        assert_eq!(format_body(relaxed), Ok(FormattedBody::Valid(expected.to_string())));
    }

    #[test]
    fn falls_back_to_best_effort_indentation_for_incomplete_json() {
        let unclosed_container = "{a: 1, user: {name: 'bob', roles: ['admin'";
        let expected_unclosed = concat!(
            "{\n",
            "    \"a\": 1,\n",
            "    \"user\": {\n",
            "        \"name\": \"bob\",\n",
            "        \"roles\": [\n",
            "            \"admin\""
        );
        match format_body(unclosed_container) {
            Ok(FormattedBody::BestEffort { text, problem }) => {
                assert_eq!(text, expected_unclosed);
                assert!(!problem.is_empty());
            }
            other => panic!("expected BestEffort, got {other:?}"),
        }

        let unclosed_quote = "{\"a\": 1, \"msg\": \"你好 {{who}} 🎉";
        match format_body(unclosed_quote) {
            Ok(FormattedBody::BestEffort { text, problem }) => {
                assert_eq!(text, "{\n    \"a\": 1,\n    \"msg\": \"你好 {{who}} 🎉");
                assert!(!problem.is_empty());
            }
            other => panic!("expected BestEffort, got {other:?}"),
        }

        let missing_value = "{\"a\": , \"b\": {{value(x)}}}";
        match format_body(missing_value) {
            Ok(FormattedBody::BestEffort { text, .. }) => {
                assert_eq!(text, "{\n    \"a\": ,\n    \"b\": {{value(x)}}\n}");
            }
            other => panic!("expected BestEffort, got {other:?}"),
        }
    }

    #[test]
    fn rejects_blank_or_plain_non_json_text() {
        assert!(format_body("   \n\t ").is_err());
        assert!(format_body("hello world").is_err());
        assert!(format_body("Authorization: Bearer token").is_err());
        assert!(format_body("{{value(x)}} extra").is_err());
    }
}
