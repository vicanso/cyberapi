//! Pure-Rust GraphQL Schema Definition Language (SDL) parser (`Schema::from_sdl`)
//! with zero external dependencies so desktop, web/wasm, and `--no-default-features`
//! profiles stay lean and fast.

use crate::graphql_schema::{FieldDef, InputDef, Schema, TypeDef, TypeRef};

#[cfg(test)]
#[path = "graphql_sdl_tests.rs"]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Name(String),
    Str(String),
    Number,
    Punct(char),
    Spread,
}

impl Schema {
    /// Parses a GraphQL Schema Definition Language (SDL) document into a [`Schema`].
    pub fn from_sdl(text: &str) -> Result<Self, String> {
        parse_sdl(text)
    }
}

/// Returns `true` when `text` looks like a valid GraphQL SDL document with at
/// least one named type or schema root, avoiding false positives on `.http`,
/// cURL, JSON, YAML, or executable GraphQL queries.
pub fn is_sdl(text: &str) -> bool {
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(text).trim();
    if trimmed.is_empty() || trimmed.starts_with(['{', '[', '<']) {
        return false;
    }
    parse_sdl(trimmed).is_ok_and(|schema| !schema.types.is_empty())
}

pub fn parse_sdl(text: &str) -> Result<Schema, String> {
    let tokens = lex(text)?;
    if tokens.is_empty() {
        return Err("empty GraphQL SDL document".into());
    }
    let mut parser = Parser {
        tokens: &tokens,
        at: 0,
        schema: Schema::default(),
    };
    parser.parse_document()?;
    parser.finalize()
}

fn lex(raw: &str) -> Result<Vec<Token>, String> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &text[at..];
        match bytes[at] {
            b' ' | b'\t' | b'\r' | b'\n' | b',' => at += 1,
            b'#' => at += rest.find('\n').unwrap_or(rest.len()),
            b'"' if rest.starts_with("\"\"\"") => {
                let (value, len) = lex_block_string(rest)?;
                tokens.push(Token::Str(value));
                at += len;
            }
            b'"' => {
                let (value, len) = lex_string(rest)?;
                tokens.push(Token::Str(value));
                at += len;
            }
            b'.' if rest.starts_with("...") => {
                tokens.push(Token::Spread);
                at += 3;
            }
            b'{' | b'}' | b'(' | b')' | b'[' | b']' | b':' | b'=' | b'!' | b'|' | b'&' | b'@' => {
                tokens.push(Token::Punct(bytes[at] as char));
                at += 1;
            }
            b'-' | b'0'..=b'9' => {
                at += 1;
                while at < bytes.len() && matches!(bytes[at], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    at += 1;
                }
                tokens.push(Token::Number);
            }
            b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                let start = at;
                while at < bytes.len() && matches!(bytes[at], b'_' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z') {
                    at += 1;
                }
                tokens.push(Token::Name(text[start..at].to_string()));
            }
            _ => {
                let ch = rest.chars().next().unwrap_or('?');
                return Err(format!("unexpected character '{ch}' in GraphQL SDL"));
            }
        }
    }
    Ok(tokens)
}

fn lex_string(rest: &str) -> Result<(String, usize), String> {
    let mut out = String::new();
    let mut chars = rest.char_indices().skip(1);
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, idx + 1)),
            '\n' | '\r' => return Err("unterminated string in GraphQL SDL".into()),
            '\\' => match chars.next() {
                Some((_, '"')) => out.push('"'),
                Some((_, '\\')) => out.push('\\'),
                Some((_, '/')) => out.push('/'),
                Some((_, 'n')) => out.push('\n'),
                Some((_, 'r')) => out.push('\r'),
                Some((_, 't')) => out.push('\t'),
                Some((_, c)) => out.push(c),
                None => return Err("unterminated escape in GraphQL SDL".into()),
            },
            c => out.push(c),
        }
    }
    Err("unterminated string in GraphQL SDL".into())
}

fn lex_block_string(rest: &str) -> Result<(String, usize), String> {
    let mut end = 3;
    loop {
        let Some(found) = rest[end..].find("\"\"\"") else {
            return Err("unterminated block string in GraphQL SDL".into());
        };
        let close = end + found;
        if rest[..close].ends_with('\\') {
            end = close + 3;
            continue;
        }
        let raw = rest[3..close].replace("\\\"\"\"", "\"\"\"");
        return Ok((dedent_block_string(&raw), close + 3));
    }
}

fn dedent_block_string(raw: &str) -> String {
    let mut lines: Vec<&str> = raw.lines().collect();
    let common = lines
        .iter()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut cleaned: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            if idx == 0 || line.len() < common {
                line.trim_end().to_string()
            } else {
                line[common..].trim_end().to_string()
            }
        })
        .collect();
    while cleaned.first().is_some_and(|l| l.trim().is_empty()) {
        cleaned.remove(0);
    }
    while cleaned.last().is_some_and(|l| l.trim().is_empty()) {
        cleaned.pop();
    }
    lines.clear();
    cleaned.join("\n")
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    schema: Schema,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.at)?;
        self.at += 1;
        Some(tok)
    }

    fn peek_punct(&self, ch: char) -> bool {
        matches!(self.peek(), Some(Token::Punct(c)) if *c == ch)
    }

    fn eat_punct(&mut self, ch: char) -> bool {
        if self.peek_punct(ch) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, ch: char) -> Result<(), String> {
        if self.eat_punct(ch) {
            Ok(())
        } else {
            Err(format!("expected '{ch}' in GraphQL SDL"))
        }
    }

    fn take_name(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Token::Name(name)) => Ok(name.clone()),
            other => Err(format!("expected identifier in GraphQL SDL, found {other:?}")),
        }
    }

    fn take_description(&mut self) -> String {
        match self.peek() {
            Some(Token::Str(text)) => {
                let text = text.clone();
                self.at += 1;
                text
            }
            _ => String::new(),
        }
    }

    fn skip_directives(&mut self) -> Result<(), String> {
        while self.eat_punct('@') {
            self.take_name()?;
            if self.peek_punct('(') {
                self.skip_balanced('(', ')')?;
            }
        }
        Ok(())
    }

    fn skip_balanced(&mut self, open: char, close: char) -> Result<(), String> {
        self.expect_punct(open)?;
        let mut depth = 1usize;
        while depth > 0 {
            let Some(tok) = self.next() else {
                return Err(format!("unclosed '{open}' in GraphQL SDL"));
            };
            if *tok == Token::Punct(open) {
                depth += 1;
            } else if *tok == Token::Punct(close) {
                depth -= 1;
            }
        }
        Ok(())
    }

    fn skip_default_value(&mut self) -> Result<(), String> {
        if !self.eat_punct('=') {
            return Ok(());
        }
        self.skip_value()
    }

    fn skip_value(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(Token::Punct('[')) => self.skip_balanced('[', ']'),
            Some(Token::Punct('{')) => self.skip_balanced('{', '}'),
            Some(Token::Name(_)) | Some(Token::Str(_)) | Some(Token::Number) => {
                self.at += 1;
                Ok(())
            }
            other => Err(format!("expected default value in GraphQL SDL, found {other:?}")),
        }
    }

    fn parse_type_ref(&mut self) -> Result<TypeRef, String> {
        let mut inner = if self.eat_punct('[') {
            let item = self.parse_type_ref()?;
            self.expect_punct(']')?;
            TypeRef {
                display: format!("[{}]", item.display),
                named: item.named,
            }
        } else {
            let name = self.take_name()?;
            TypeRef {
                display: name.clone(),
                named: name,
            }
        };
        if self.eat_punct('!') {
            inner.display.push('!');
        }
        Ok(inner)
    }

    fn parse_document(&mut self) -> Result<(), String> {
        while self.peek().is_some() {
            let desc = self.take_description();
            let extend = matches!(self.peek(), Some(Token::Name(k)) if k == "extend");
            if extend {
                self.at += 1;
            }
            let keyword = self.take_name()?;
            match keyword.as_str() {
                "schema" => self.parse_schema(extend)?,
                "type" => self.parse_object_or_interface("OBJECT", extend, desc)?,
                "interface" => self.parse_object_or_interface("INTERFACE", extend, desc)?,
                "input" => self.parse_input(extend, desc)?,
                "enum" => self.parse_enum(extend, desc)?,
                "union" => self.parse_union(extend, desc)?,
                "scalar" => self.parse_scalar(extend, desc)?,
                "directive" if !extend => self.parse_directive()?,
                other => return Err(format!("unexpected GraphQL SDL keyword '{other}'")),
            }
        }
        Ok(())
    }

    fn parse_schema(&mut self, extend: bool) -> Result<(), String> {
        self.skip_directives()?;
        if extend && !self.peek_punct('{') {
            return Ok(());
        }
        self.expect_punct('{')?;
        while !self.eat_punct('}') {
            let op = self.take_name()?;
            self.expect_punct(':')?;
            let ty = self.take_name()?;
            match op.as_str() {
                "query" => self.schema.query = Some(ty),
                "mutation" => self.schema.mutation = Some(ty),
                "subscription" => self.schema.subscription = Some(ty),
                other => return Err(format!("unknown schema root operation '{other}'")),
            }
        }
        Ok(())
    }

    fn parse_object_or_interface(&mut self, kind: &str, extend: bool, desc: String) -> Result<(), String> {
        let name = self.take_name()?;
        let implemented = self.parse_implements()?;
        self.skip_directives()?;
        let fields = if self.peek_punct('{') {
            self.parse_fields()?
        } else if extend {
            Vec::new()
        } else {
            return Err(format!("expected '{{' for {kind} '{name}'"));
        };
        let entry = self.schema.types.entry(name.clone()).or_insert_with(|| TypeDef {
            kind: kind.to_string(),
            ..Default::default()
        });
        entry.kind = kind.to_string();
        if entry.description.is_empty() {
            entry.description = desc;
        }
        entry.fields.extend(fields);
        for iface in implemented {
            let iface_def = self.schema.types.entry(iface).or_insert_with(|| TypeDef {
                kind: "INTERFACE".to_string(),
                ..Default::default()
            });
            if !iface_def.possible_types.contains(&name) {
                iface_def.possible_types.push(name.clone());
            }
        }
        Ok(())
    }

    fn parse_implements(&mut self) -> Result<Vec<String>, String> {
        let mut ifaces = Vec::new();
        if !matches!(self.peek(), Some(Token::Name(k)) if k == "implements") {
            return Ok(ifaces);
        }
        self.at += 1;
        let _ = self.eat_punct('&');
        ifaces.push(self.take_name()?);
        loop {
            if self.eat_punct('&') || matches!(self.peek(), Some(Token::Name(_))) {
                ifaces.push(self.take_name()?);
            } else {
                break;
            }
        }
        Ok(ifaces)
    }

    fn parse_fields(&mut self) -> Result<Vec<FieldDef>, String> {
        self.expect_punct('{')?;
        let mut fields = Vec::new();
        while !self.eat_punct('}') {
            let description = self.take_description();
            let name = self.take_name()?;
            let args = if self.peek_punct('(') {
                self.parse_input_defs('(', ')')?
            } else {
                Vec::new()
            };
            self.expect_punct(':')?;
            let type_ref = self.parse_type_ref()?;
            self.skip_directives()?;
            fields.push(FieldDef {
                name,
                description,
                args,
                type_ref,
            });
        }
        Ok(fields)
    }

    fn parse_input_defs(&mut self, open: char, close: char) -> Result<Vec<InputDef>, String> {
        self.expect_punct(open)?;
        let mut defs = Vec::new();
        while !self.eat_punct(close) {
            let description = self.take_description();
            let name = self.take_name()?;
            self.expect_punct(':')?;
            let type_ref = self.parse_type_ref()?;
            self.skip_default_value()?;
            self.skip_directives()?;
            defs.push(InputDef {
                name,
                description,
                type_ref,
            });
        }
        Ok(defs)
    }

    fn parse_input(&mut self, extend: bool, desc: String) -> Result<(), String> {
        let name = self.take_name()?;
        self.skip_directives()?;
        let input_fields = if self.peek_punct('{') {
            self.parse_input_defs('{', '}')?
        } else if extend {
            Vec::new()
        } else {
            return Err(format!("expected '{{' for input '{name}'"));
        };
        let entry = self.schema.types.entry(name).or_insert_with(|| TypeDef {
            kind: "INPUT_OBJECT".to_string(),
            ..Default::default()
        });
        entry.kind = "INPUT_OBJECT".to_string();
        if entry.description.is_empty() {
            entry.description = desc;
        }
        entry.input_fields.extend(input_fields);
        Ok(())
    }

    fn parse_enum(&mut self, extend: bool, desc: String) -> Result<(), String> {
        let name = self.take_name()?;
        self.skip_directives()?;
        let mut values = Vec::new();
        if self.eat_punct('{') {
            while !self.eat_punct('}') {
                let value_desc = self.take_description();
                let value = self.take_name()?;
                self.skip_directives()?;
                values.push((value, value_desc));
            }
        } else if !extend {
            return Err(format!("expected '{{' for enum '{name}'"));
        }
        let entry = self.schema.types.entry(name).or_insert_with(|| TypeDef {
            kind: "ENUM".to_string(),
            ..Default::default()
        });
        entry.kind = "ENUM".to_string();
        if entry.description.is_empty() {
            entry.description = desc;
        }
        entry.enum_values.extend(values);
        Ok(())
    }

    fn parse_union(&mut self, extend: bool, desc: String) -> Result<(), String> {
        let name = self.take_name()?;
        self.skip_directives()?;
        let mut members = Vec::new();
        if self.eat_punct('=') {
            let _ = self.eat_punct('|');
            members.push(self.take_name()?);
            while self.eat_punct('|') {
                members.push(self.take_name()?);
            }
        } else if !extend {
            return Err(format!("expected '=' for union '{name}'"));
        }
        let entry = self.schema.types.entry(name).or_insert_with(|| TypeDef {
            kind: "UNION".to_string(),
            ..Default::default()
        });
        entry.kind = "UNION".to_string();
        if entry.description.is_empty() {
            entry.description = desc;
        }
        for member in members {
            if !entry.possible_types.contains(&member) {
                entry.possible_types.push(member);
            }
        }
        Ok(())
    }

    fn parse_scalar(&mut self, _extend: bool, desc: String) -> Result<(), String> {
        let name = self.take_name()?;
        self.skip_directives()?;
        let entry = self.schema.types.entry(name).or_insert_with(|| TypeDef {
            kind: "SCALAR".to_string(),
            ..Default::default()
        });
        entry.kind = "SCALAR".to_string();
        if entry.description.is_empty() {
            entry.description = desc;
        }
        Ok(())
    }

    fn parse_directive(&mut self) -> Result<(), String> {
        self.expect_punct('@')?;
        self.take_name()?;
        if self.peek_punct('(') {
            self.skip_balanced('(', ')')?;
        }
        if matches!(self.peek(), Some(Token::Name(k)) if k == "repeatable") {
            self.at += 1;
        }
        let on = self.take_name()?;
        if on != "on" {
            return Err("expected 'on' in GraphQL directive definition".into());
        }
        let _ = self.eat_punct('|');
        self.take_name()?;
        while self.eat_punct('|') {
            self.take_name()?;
        }
        Ok(())
    }

    fn finalize(mut self) -> Result<Schema, String> {
        if self.schema.query.is_none() && self.schema.types.contains_key("Query") {
            self.schema.query = Some("Query".into());
        }
        if self.schema.mutation.is_none() && self.schema.types.contains_key("Mutation") {
            self.schema.mutation = Some("Mutation".into());
        }
        if self.schema.subscription.is_none() && self.schema.types.contains_key("Subscription") {
            self.schema.subscription = Some("Subscription".into());
        }
        if self.schema.types.is_empty()
            && self.schema.query.is_none()
            && self.schema.mutation.is_none()
            && self.schema.subscription.is_none()
        {
            return Err("no GraphQL SDL definitions found".into());
        }
        Ok(self.schema)
    }
}
