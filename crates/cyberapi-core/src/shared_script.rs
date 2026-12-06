//! A13: Pure-Rust static export scanner and precedence rules for project/folder
//! ES module shared scripts (`shared_script`).

use crate::script::{ScriptLayer, ScriptScope};
use std::collections::{HashMap, HashSet};

/// Metadata about one function `export`ed by a shared script module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportedFunction {
    pub name: String,
    pub params: Vec<String>,
    pub takes_parameter: bool,
    pub scope: ScriptScope,
}

impl ExportedFunction {
    /// Human-readable `name(p1, p2)` signature used in editors and hints.
    pub fn signature(&self) -> String {
        format!("{}({})", self.name, self.params.join(", "))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Punct(char),
    Arrow,
    Spread,
    Literal,
    Other,
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '$'
}

fn is_ident_continue(ch: char) -> bool {
    is_ident_start(ch) || ch.is_ascii_digit()
}

fn tokenize(src: &str) -> Vec<Tok> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if matches!(b, b'\'' | b'"' | b'`') {
            i = skip_quoted(bytes, i, b);
            out.push(Tok::Literal);
            continue;
        }
        if b == b'.' && bytes.get(i + 1..i + 3) == Some(b"..") {
            out.push(Tok::Spread);
            i += 3;
            continue;
        }
        if b == b'=' && bytes.get(i + 1) == Some(&b'>') {
            out.push(Tok::Arrow);
            i += 2;
            continue;
        }
        if b.is_ascii_digit() {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_')) {
                i += 1;
            }
            out.push(Tok::Literal);
            continue;
        }
        let ch = src[i..].chars().next().unwrap_or('\0');
        let step = ch.len_utf8();
        if is_ident_start(ch) {
            let start = i;
            i += step;
            while i < src.len() {
                let next = src[i..].chars().next().unwrap_or('\0');
                if !is_ident_continue(next) {
                    break;
                }
                i += next.len_utf8();
            }
            let ident = src[start..i].to_string();
            out.push(if matches!(ident.as_str(), "true" | "false" | "null" | "undefined") {
                Tok::Literal
            } else {
                Tok::Ident(ident)
            });
            continue;
        }
        i += step;
        if matches!(ch, '{' | '}' | '(' | ')' | '[' | ']' | ',' | ';' | '=' | ':' | '.') {
            out.push(Tok::Punct(ch));
        } else {
            out.push(Tok::Other);
        }
    }
    out
}

fn skip_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut i = start + 1;
    let mut brace_depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if quote == b'`' {
            if b == b'$' && bytes.get(i + 1) == Some(&b'{') {
                brace_depth += 1;
                i += 2;
                continue;
            }
            if brace_depth > 0 {
                if b == b'{' {
                    brace_depth += 1;
                } else if b == b'}' {
                    brace_depth -= 1;
                }
                i += 1;
                continue;
            }
        }
        if b == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn ident_at(toks: &[Tok], idx: usize) -> Option<&str> {
    match toks.get(idx) {
        Some(Tok::Ident(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn is_punct(toks: &[Tok], idx: usize, ch: char) -> bool {
    matches!(toks.get(idx), Some(Tok::Punct(c)) if *c == ch)
}

fn find_matching_paren(toks: &[Tok], open_idx: usize) -> Option<usize> {
    if !is_punct(toks, open_idx, '(') {
        return None;
    }
    let mut depth = 0usize;
    for (idx, tok) in toks.iter().enumerate().skip(open_idx) {
        match tok {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_param_list(slice: &[Tok]) -> Vec<String> {
    if slice.is_empty() {
        return Vec::new();
    }
    let mut params = Vec::new();
    let mut chunk_start = 0usize;
    let mut depth = 0usize;
    for i in 0..=slice.len() {
        let at_end = i == slice.len();
        let is_split = !at_end && depth == 0 && matches!(slice[i], Tok::Punct(','));
        if !at_end && !is_split {
            match slice[i] {
                Tok::Punct('(' | '{' | '[') => depth += 1,
                Tok::Punct(')' | '}' | ']') => depth = depth.saturating_sub(1),
                _ => {}
            }
            continue;
        }
        if let Some(name) = format_param_chunk(&slice[chunk_start..i]) {
            params.push(name);
        }
        chunk_start = i + 1;
    }
    params
}

fn format_param_chunk(chunk: &[Tok]) -> Option<String> {
    if chunk.is_empty() {
        return None;
    }
    let mut end = chunk.len();
    let mut depth = 0usize;
    for (idx, tok) in chunk.iter().enumerate() {
        match tok {
            Tok::Punct('(' | '{' | '[') => depth += 1,
            Tok::Punct(')' | '}' | ']') => depth = depth.saturating_sub(1),
            Tok::Punct('=') if depth == 0 => {
                end = idx;
                break;
            }
            _ => {}
        }
    }
    let head = &chunk[..end];
    match head {
        [Tok::Spread, Tok::Ident(name), ..] => Some(format!("...{name}")),
        [Tok::Ident(name), ..] => Some(name.clone()),
        [Tok::Punct('{' | '['), ..] => Some("arg".to_string()),
        _ => None,
    }
}

/// Parses function/arrow expression right after `=` (starting at `idx`).
fn parse_rhs_fn_params(toks: &[Tok], idx: usize) -> Option<(Vec<String>, usize)> {
    let cur = if ident_at(toks, idx) == Some("async") {
        idx + 1
    } else {
        idx
    };
    if ident_at(toks, cur) == Some("function") {
        let mut p = cur + 1;
        if ident_at(toks, p).is_some() {
            p += 1;
        }
        let close = find_matching_paren(toks, p)?;
        return Some((parse_param_list(&toks[p + 1..close]), close + 1));
    }
    if is_punct(toks, cur, '(')
        && let Some(close) = find_matching_paren(toks, cur)
        && matches!(toks.get(close + 1), Some(Tok::Arrow))
    {
        return Some((parse_param_list(&toks[cur + 1..close]), close + 2));
    }
    if let Some(param) = ident_at(toks, cur)
        && matches!(toks.get(cur + 1), Some(Tok::Arrow))
    {
        return Some((vec![param.to_string()], cur + 2));
    }
    None
}

fn is_obvious_non_callable(toks: &[Tok], idx: usize) -> bool {
    matches!(toks.get(idx), Some(Tok::Literal | Tok::Punct('{' | '[')))
}

struct ParsedExportDecl {
    name: String,
    params: Option<Vec<String>>,
    local_ref: Option<String>,
}

/// Scans top-level declarations (`brace_depth == 0`) collecting local functions,
/// non-callable literals, and named exports.
pub fn parse_exports(source: &str, scope: &ScriptScope) -> Vec<ExportedFunction> {
    let toks = tokenize(source);
    let mut local_fns: HashMap<String, Vec<String>> = HashMap::new();
    let mut non_callables: HashSet<String> = HashSet::new();
    let mut raw_exports: Vec<ParsedExportDecl> = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;

    while i < toks.len() {
        if depth > 0 {
            match toks[i] {
                Tok::Punct('{') => depth += 1,
                Tok::Punct('}') => depth -= 1,
                _ => {}
            }
            i += 1;
            continue;
        }
        let word = ident_at(&toks, i);
        if word == Some("export") {
            let after_export = i + 1;
            if is_punct(&toks, after_export, '{') {
                i = collect_export_braces(&toks, after_export + 1, &mut raw_exports);
                continue;
            }
            if ident_at(&toks, after_export) == Some("default") {
                i = after_export + 1;
                continue;
            }
            if let Some((name, params, next)) = try_fn_decl(&toks, after_export) {
                if name != "default" {
                    raw_exports.push(ParsedExportDecl {
                        name: name.clone(),
                        params: Some(params.clone()),
                        local_ref: None,
                    });
                    local_fns.insert(name, params);
                }
                i = next;
                continue;
            }
            if let Some((name, fn_params, non_fn, next)) = try_var_decl(&toks, after_export) {
                if let Some(params) = fn_params {
                    if name != "default" {
                        raw_exports.push(ParsedExportDecl {
                            name: name.clone(),
                            params: Some(params.clone()),
                            local_ref: None,
                        });
                    }
                    local_fns.insert(name, params);
                } else if non_fn {
                    non_callables.insert(name);
                }
                i = next;
                continue;
            }
        } else if let Some((name, params, next)) = try_fn_decl(&toks, i) {
            local_fns.insert(name, params);
            i = next;
            continue;
        } else if let Some((name, fn_params, non_fn, next)) = try_var_decl(&toks, i) {
            if let Some(params) = fn_params {
                local_fns.insert(name, params);
            } else if non_fn {
                non_callables.insert(name);
            }
            i = next;
            continue;
        }

        match toks[i] {
            Tok::Punct('{') => depth += 1,
            Tok::Punct('}') => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }

    build_exported_list(raw_exports, &local_fns, &non_callables, scope)
}

fn try_fn_decl(toks: &[Tok], start: usize) -> Option<(String, Vec<String>, usize)> {
    let cur = if ident_at(toks, start) == Some("async") {
        start + 1
    } else {
        start
    };
    if ident_at(toks, cur) != Some("function") {
        return None;
    }
    let name = ident_at(toks, cur + 1)?.to_string();
    let close = find_matching_paren(toks, cur + 2)?;
    Some((name, parse_param_list(&toks[cur + 3..close]), close + 1))
}

fn try_var_decl(toks: &[Tok], start: usize) -> Option<(String, Option<Vec<String>>, bool, usize)> {
    let kind = ident_at(toks, start)?;
    if !matches!(kind, "const" | "let" | "var") {
        return None;
    }
    let name = ident_at(toks, start + 1)?.to_string();
    if !is_punct(toks, start + 2, '=') {
        return None;
    }
    let rhs = start + 3;
    if let Some((params, next)) = parse_rhs_fn_params(toks, rhs) {
        return Some((name, Some(params), false, next));
    }
    Some((name, None, is_obvious_non_callable(toks, rhs), rhs))
}

fn collect_export_braces(toks: &[Tok], mut idx: usize, out: &mut Vec<ParsedExportDecl>) -> usize {
    while idx < toks.len() && !is_punct(toks, idx, '}') {
        let Some(local) = ident_at(toks, idx).map(str::to_string) else {
            idx += 1;
            continue;
        };
        idx += 1;
        let exported_name = if ident_at(toks, idx) == Some("as")
            && let Some(alias) = ident_at(toks, idx + 1)
        {
            idx += 2;
            alias.to_string()
        } else {
            local.clone()
        };
        if exported_name != "default" && local != "default" {
            out.push(ParsedExportDecl {
                name: exported_name,
                params: None,
                local_ref: Some(local),
            });
        }
        if is_punct(toks, idx, ',') {
            idx += 1;
        }
    }
    (idx + 1).min(toks.len())
}

fn build_exported_list(
    raw: Vec<ParsedExportDecl>,
    local_fns: &HashMap<String, Vec<String>>,
    non_callables: &HashSet<String>,
    scope: &ScriptScope,
) -> Vec<ExportedFunction> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in raw {
        let params = match entry.params {
            Some(p) => p,
            None => {
                let local = entry.local_ref.as_deref().unwrap_or("");
                if non_callables.contains(local) {
                    continue;
                }
                local_fns.get(local).cloned().unwrap_or_default()
            }
        };
        if !seen.insert(entry.name.clone()) {
            continue;
        }
        let takes_parameter = !params.is_empty();
        out.push(ExportedFunction {
            name: entry.name,
            params,
            takes_parameter,
            scope: scope.clone(),
        });
    }
    out
}

/// Resolves effective exported functions across ordered layers (`Project -> outer folder -> inner folder`);
/// nearest folder overrides earlier same-named exports.
pub fn effective_exports(layers: &[ScriptLayer]) -> Vec<ExportedFunction> {
    let mut out: Vec<ExportedFunction> = Vec::new();
    for layer in layers {
        if layer.source.trim().is_empty() {
            continue;
        }
        for func in parse_exports(&layer.source, &layer.scope) {
            if let Some(existing) = out.iter_mut().find(|item| item.name == func.name) {
                *existing = func;
            } else {
                out.push(func);
            }
        }
    }
    out
}

/// Deduplicated exported names in `source` that collide with built-in template functions (`{{uuid()}}`, etc.).
pub fn shadowed_builtins(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for func in parse_exports(source, &ScriptScope::Project) {
        if crate::template::is_known_function(&func.name) && !out.contains(&func.name) {
            out.push(func.name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ItemId;
    use pretty_assertions::assert_eq;

    #[test]
    fn parses_declarations_arrows_aliases_and_skips_comments_strings() {
        let src = r#"
            // export function fakeComment(x) {}
            /* export const fakeBlock = (x) => x; */
            const txt = "export function fakeString(a) {}";
            const tpl = `prefix ${1 + 2} export function fakeTpl() {}`;
            const literal = 123;
            const cfg = { k: 1 };
            function internalHelper(a, b = "fallback", ...rest) {
                return a + b + rest.length;
            }
            export function sign(payload, secret) { return payload + secret; }
            export async function makeNonce() { return "n"; }
            export const greet = name => "hi " + name;
            export const sum = (x, y) => x + y;
            export default function ignoredDefault() {}
            export { internalHelper as buildTag, literal, cfg, internalHelper as default };
        "#;
        let exports = parse_exports(src, &ScriptScope::Project);
        let sigs: Vec<(&str, Vec<String>, bool)> = exports
            .iter()
            .map(|e| (e.name.as_str(), e.params.clone(), e.takes_parameter))
            .collect();
        assert_eq!(
            sigs,
            vec![
                ("sign", vec!["payload".into(), "secret".into()], true),
                ("makeNonce", vec![], false),
                ("greet", vec!["name".into()], true),
                ("sum", vec!["x".into(), "y".into()], true),
                ("buildTag", vec!["a".into(), "b".into(), "...rest".into()], true),
            ]
        );
    }

    #[test]
    fn nearest_layer_overrides_same_named_export_and_detects_builtins() {
        let folder = ScriptScope::Folder {
            id: ItemId::from("f1"),
            name: "Auth".into(),
        };
        let layers = vec![
            ScriptLayer {
                scope: ScriptScope::Project,
                source: "export function sign(a) { return a; }\nexport function uuid() { return 'x'; }\nexport function sharedOnly() { return 1; }".into(),
            },
            ScriptLayer {
                scope: folder.clone(),
                source: "export const sign = (a, b) => a + b;\nexport function b64(v) { return v; }\nexport function hmacSha256(k, d) { return k + d; }".into(),
            },
        ];
        let effective = effective_exports(&layers);
        let sign = effective.iter().find(|e| e.name == "sign").expect("sign");
        assert_eq!(sign.scope, folder);
        assert_eq!(sign.params, vec!["a", "b"]);
        assert!(
            effective
                .iter()
                .any(|e| e.name == "sharedOnly" && e.scope == ScriptScope::Project)
        );
        assert_eq!(shadowed_builtins(&layers[0].source), vec!["uuid"]);
        assert_eq!(shadowed_builtins(&layers[1].source), vec!["b64", "hmacSha256"]);
    }
}
