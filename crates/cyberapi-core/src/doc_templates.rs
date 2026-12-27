//! Human- and LLM-readable rewriting of `{{g(api_id, path)}}` / `{{get(api_id, path)}}`
//! response references for Markdown and HTML documentation (L0, pure data in / out).
//!
//! Replaces opaque 26-char API ULIDs with short `<field>` placeholders in parameter values,
//! URIs, request bodies, and sample code snippets while preserving structured source
//! references (target API name, method, path, response field, and optional intra-doc link)
//! for Description columns and body reference notes.

use crate::ItemId;
use crate::html_docs::{display_uri, displayed_name, escape};
use crate::model::split_env_prefix;
use crate::template::{self, Expr};
use crate::tree::TreeData;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

/// A resolved `{{g(api_id, path)}}` / `{{get(api_id, path)}}` reference found
/// in a documented value, URI, header, or request body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResponseRef {
    /// Short placeholder inserted into the documented value, e.g. `<token>`
    /// or `<b64(token)>`.
    pub(crate) placeholder: String,
    /// Referenced API's ID.
    pub(crate) api_id: ItemId,
    /// Referenced API's display title (first non-empty line of its name, or empty).
    pub(crate) api_name: String,
    /// Referenced API's method label, e.g. `POST`.
    pub(crate) api_method: String,
    /// Referenced API's compact path/address, e.g. `/auth/login`.
    pub(crate) api_path: String,
    /// Response field path from the template call, e.g. `integrateAccounts.0.clientID`.
    pub(crate) field_path: String,
    /// Outer chained template functions applied to the response value, if any.
    pub(crate) outer_chain: Vec<String>,
}

/// Result of rewriting resolved `g`/`get` calls in a piece of text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RewrittenText {
    pub(crate) value: String,
    pub(crate) refs: Vec<ResponseRef>,
}

/// Rewrites resolved `{{g(api_id, path)}}` / `{{get(api_id, path)}}` template calls
/// into short `<placeholder>` tokens and collects deduplicated source references.
///
/// Expressions referencing an unknown API ID (not present in `data.apis`) are left
/// untouched.
pub(crate) fn rewrite_text(data: &TreeData, prefixes: &[String], text: &str) -> RewrittenText {
    if !text.contains("{{") {
        return RewrittenText {
            value: text.to_string(),
            refs: Vec::new(),
        };
    }

    let mut out = String::with_capacity(text.len());
    let mut refs = Vec::new();
    let mut cursor = 0usize;

    for expr in template::parse(text) {
        let Some(pos) = text[cursor..].find(&expr.text).map(|offset| cursor + offset) else {
            continue;
        };
        let end = pos + expr.text.len();
        let Some(resolved) = resolve_response_ref(data, prefixes, &expr) else {
            continue;
        };
        out.push_str(&text[cursor..pos]);
        out.push_str(&resolved.placeholder);
        if !refs.contains(&resolved) {
            refs.push(resolved);
        }
        cursor = end;
    }

    if refs.is_empty() {
        return RewrittenText {
            value: text.to_string(),
            refs,
        };
    }

    out.push_str(&text[cursor..]);
    RewrittenText { value: out, refs }
}

/// URI-encodes a sample query/form value while keeping resolved `<placeholder>`
/// tokens human-readable (e.g. `token=<token>`, `q=hello%20<token>`).
pub(crate) fn encode_query_value(data: &TreeData, prefixes: &[String], text: &str) -> String {
    if !text.contains("{{") {
        return crate::send::encode_uri_component(text);
    }

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut any_replaced = false;

    for expr in template::parse(text) {
        let Some(pos) = text[cursor..].find(&expr.text).map(|offset| cursor + offset) else {
            continue;
        };
        let end = pos + expr.text.len();
        let Some(resolved) = resolve_response_ref(data, prefixes, &expr) else {
            continue;
        };
        out.push_str(&crate::send::encode_uri_component(&text[cursor..pos]));
        out.push_str(&resolved.placeholder);
        cursor = end;
        any_replaced = true;
    }

    if !any_replaced {
        return crate::send::encode_uri_component(text);
    }

    out.push_str(&crate::send::encode_uri_component(&text[cursor..]));
    out
}

/// Merges a parameter's manual description with any resolved response references
/// in GitHub-Flavored Markdown.
pub(crate) fn format_param_description_md(
    existing: &str,
    refs: &[ResponseRef],
    anchors: &HashMap<ItemId, String>,
) -> String {
    let manual = existing.trim();
    if refs.is_empty() {
        return manual.to_string();
    }
    let refs_text = if refs.len() == 1 {
        format_ref_md(&refs[0], anchors)
    } else {
        refs.iter()
            .map(|r| format!("{}: {}", md_inline_code(&r.placeholder), format_ref_md(r, anchors)))
            .collect::<Vec<_>>()
            .join("; ")
    };
    if manual.is_empty() {
        refs_text
    } else {
        format!("{manual} — {refs_text}")
    }
}

/// Emits a compact Markdown bullet list documenting placeholders that appeared
/// in a URI, request body, GraphQL payload, or gRPC message.
pub(crate) fn render_ref_notes_md(refs: &[ResponseRef], anchors: &HashMap<ItemId, String>, out: &mut String) {
    if refs.is_empty() {
        return;
    }
    for r in refs {
        let _ = writeln!(
            out,
            "- {}: {}",
            md_inline_code(&r.placeholder),
            format_ref_md(r, anchors)
        );
    }
    out.push('\n');
}

/// Formats one resolved reference in Markdown, linking to `#slug` when the
/// target API is present in the same document.
pub(crate) fn format_ref_md(r: &ResponseRef, anchors: &HashMap<ItemId, String>) -> String {
    let endpoint = format_endpoint(&r.api_method, &r.api_path);
    let target = if !r.api_name.is_empty() {
        let endpoint_code = md_inline_code(&endpoint);
        match anchors.get(&r.api_id) {
            Some(slug) => format!("[**{}**](#{slug}) ({endpoint_code})", escape_md_link_label(&r.api_name)),
            None => format!("**{}** ({endpoint_code})", r.api_name),
        }
    } else {
        let endpoint_code = md_inline_code(&endpoint);
        match anchors.get(&r.api_id) {
            Some(slug) => format!("[{endpoint_code}](#{slug})"),
            None => endpoint_code,
        }
    };
    let field = md_inline_code(&r.field_path);
    if r.outer_chain.is_empty() {
        format!("From {target} response {field}")
    } else {
        format!(
            "From {target} response {field} (via {})",
            md_inline_code(&r.outer_chain.join("."))
        )
    }
}

/// Merges a parameter's manual description with any resolved response references
/// as escaped HTML.
pub(crate) fn format_param_description_html(
    existing: &str,
    refs: &[ResponseRef],
    linked_apis: &HashSet<ItemId>,
) -> String {
    let manual = existing.trim();
    if refs.is_empty() {
        return escape(manual);
    }
    let refs_html = if refs.len() == 1 {
        format_ref_html(&refs[0], linked_apis)
    } else {
        refs.iter()
            .map(|r| {
                format!(
                    "<code>{}</code>: {}",
                    escape(&r.placeholder),
                    format_ref_html(r, linked_apis)
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    if manual.is_empty() {
        refs_html
    } else {
        format!("{} — {refs_html}", escape(manual))
    }
}

/// Emits a compact HTML `<ul class="ref-notes">` documenting placeholders that
/// appeared in a URI, request body, GraphQL payload, or gRPC message.
pub(crate) fn render_ref_notes_html(refs: &[ResponseRef], linked_apis: &HashSet<ItemId>, out: &mut String) {
    if refs.is_empty() {
        return;
    }
    out.push_str("<ul class=\"ref-notes\">");
    for r in refs {
        let _ = write!(
            out,
            "<li><code>{}</code>: {}</li>",
            escape(&r.placeholder),
            format_ref_html(r, linked_apis)
        );
    }
    out.push_str("</ul>\n");
}

/// Formats one resolved reference as escaped HTML, linking to `#api-<id>` when
/// the target API is rendered on the same page.
pub(crate) fn format_ref_html(r: &ResponseRef, linked_apis: &HashSet<ItemId>) -> String {
    let endpoint = format_endpoint(&r.api_method, &r.api_path);
    let endpoint_html = format!("<code>{}</code>", escape(&endpoint));
    let linked = linked_apis.contains(&r.api_id);
    let target = if !r.api_name.is_empty() {
        if linked {
            format!(
                "<a class=\"ref-link\" href=\"#api-{}\">{}</a> ({endpoint_html})",
                escape(r.api_id.as_str()),
                escape(&r.api_name)
            )
        } else {
            format!("<strong>{}</strong> ({endpoint_html})", escape(&r.api_name))
        }
    } else if linked {
        format!(
            "<a class=\"ref-link\" href=\"#api-{}\">{endpoint_html}</a>",
            escape(r.api_id.as_str())
        )
    } else {
        endpoint_html
    };
    let field_html = format!("<code>{}</code>", escape(&r.field_path));
    if r.outer_chain.is_empty() {
        format!("From {target} response {field_html}")
    } else {
        format!(
            "From {target} response {field_html} (via <code>{}</code>)",
            escape(&r.outer_chain.join("."))
        )
    }
}

fn resolve_response_ref(data: &TreeData, prefixes: &[String], expr: &Expr) -> Option<ResponseRef> {
    let inner_fn = expr.chain.last().map(|s| s.trim())?;
    if !matches!(inner_fn, "g" | "get") || expr.params.len() != 2 {
        return None;
    }
    let api_id = expr.params[0].trim();
    let field_path = expr.params[1].trim();
    if api_id.is_empty() || field_path.is_empty() {
        return None;
    }
    let target = data.apis.iter().find(|api| api.id.as_str() == api_id)?;
    let outer_chain: Vec<String> = expr.chain[..expr.chain.len() - 1]
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let (api_name, _) = displayed_name(&target.name);
    let api_path = short_api_path(&target.request.uri, prefixes);
    Some(ResponseRef {
        placeholder: build_placeholder(field_path, &outer_chain),
        api_id: target.id.clone(),
        api_name,
        api_method: target.request.method.as_str().to_string(),
        api_path,
        field_path: field_path.to_string(),
        outer_chain,
    })
}

fn short_api_path(uri: &str, prefixes: &[String]) -> String {
    let (env_prefix, rest) = split_env_prefix(uri);
    if env_prefix.is_some() && !rest.trim().is_empty() {
        rest.trim().to_string()
    } else {
        display_uri(uri, prefixes).trim().to_string()
    }
}

fn format_endpoint(method: &str, path: &str) -> String {
    if path.is_empty() {
        method.to_string()
    } else {
        format!("{method} {path}")
    }
}

fn build_placeholder(field_path: &str, outer_chain: &[String]) -> String {
    let trimmed = field_path.trim().trim_start_matches('$').trim_start_matches('.');
    let segments: Vec<&str> = trimmed.split('.').filter(|s| !s.is_empty()).collect();
    let raw_base = match segments.as_slice() {
        [.., prev, last] if last.chars().all(|c| c.is_ascii_digit()) => format!("{prev}[{last}]"),
        [.., last] => (*last).to_string(),
        [] => String::new(),
    };
    let base = sanitize_placeholder_token(&raw_base);
    let base = if base.is_empty() { "value" } else { base.as_str() };

    if outer_chain.is_empty() {
        format!("<{base}>")
    } else {
        let chain = sanitize_placeholder_token(&outer_chain.join("."));
        if chain.is_empty() {
            format!("<{base}>")
        } else {
            format!("<{chain}({base})>")
        }
    }
}

fn sanitize_placeholder_token(raw: &str) -> String {
    raw.chars()
        .filter(|ch| {
            !ch.is_control()
                && !ch.is_whitespace()
                && !matches!(ch, '"' | '\\' | '`' | '<' | '>' | '&' | '=' | '?' | '#' | '\'' | '|')
        })
        .collect()
}

fn md_inline_code(text: &str) -> String {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let ticks = "`".repeat(max_run + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{ticks} {text} {ticks}")
    } else {
        format!("{ticks}{text}{ticks}")
    }
}

fn escape_md_link_label(text: &str) -> String {
    text.replace('[', "\\[").replace(']', "\\]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApiSetting, HttpMethod, HttpRequest};

    fn sample_data() -> TreeData {
        TreeData {
            apis: vec![
                ApiSetting {
                    id: "01GB9ATMT8KGVZ5CZTZN2GQ9VW".into(),
                    name: "用户登录\nExtra detail".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/auth/login".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01UNNAMED00000000000000001".into(),
                    name: String::new(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "https://api.example.com/session".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01XSS000000000000000000001".into(),
                    name: "<script>alert(1)</script> [Auth]".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "/evil/login".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn rewrites_single_nested_indexed_and_chained_g_and_get_calls() {
        let data = sample_data();
        let prefixes = vec!["HOST".into()];

        let simple = rewrite_text(&data, &prefixes, "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}");
        assert_eq!(simple.value, "<token>");
        assert_eq!(simple.refs.len(), 1);
        assert_eq!(simple.refs[0].api_name, "用户登录");
        assert_eq!(simple.refs[0].api_method, "POST");
        assert_eq!(simple.refs[0].api_path, "/auth/login");
        assert_eq!(simple.refs[0].field_path, "token");

        let nested = rewrite_text(
            &data,
            &prefixes,
            "{{get(\"01GB9ATMT8KGVZ5CZTZN2GQ9VW\", \"integrateAccounts.0.clientID\")}}",
        );
        assert_eq!(nested.value, "<clientID>");
        assert_eq!(nested.refs[0].field_path, "integrateAccounts.0.clientID");

        let indexed = rewrite_text(&data, &prefixes, "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, $.tokens.0)}}");
        assert_eq!(indexed.value, "<tokens[0]>");

        let chained = rewrite_text(&data, &prefixes, "Basic {{b64.g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}");
        assert_eq!(chained.value, "Basic <b64(token)>");
        assert_eq!(chained.refs[0].outer_chain, vec!["b64"]);
    }

    #[test]
    fn deduplicates_identical_refs_and_leaves_unknown_ids_intact() {
        let data = sample_data();
        let prefixes = vec!["HOST".into()];

        let dup = rewrite_text(
            &data,
            &prefixes,
            "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}:{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}",
        );
        assert_eq!(dup.value, "<token>:<token>");
        assert_eq!(dup.refs.len(), 1);

        let unknown = rewrite_text(&data, &prefixes, "{{g(01MISSING00000000000000001, token)}}");
        assert_eq!(unknown.value, "{{g(01MISSING00000000000000001, token)}}");
        assert!(unknown.refs.is_empty());
    }

    #[test]
    fn encodes_query_values_without_escaping_resolved_placeholders() {
        let data = sample_data();
        let prefixes = vec!["HOST".into()];

        assert_eq!(
            encode_query_value(&data, &prefixes, "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}"),
            "<token>"
        );
        assert_eq!(
            encode_query_value(
                &data,
                &prefixes,
                "Bearer {{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, integrateAccounts.0.clientID)}}"
            ),
            "Bearer%20<clientID>"
        );
        assert_eq!(encode_query_value(&data, &prefixes, "815095620"), "815095620");
    }

    #[test]
    fn formats_markdown_and_html_descriptions_with_links_and_escaping() {
        let data = sample_data();
        let prefixes = vec!["HOST".into()];

        let login = rewrite_text(&data, &prefixes, "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}");
        let empty_anchors = HashMap::new();
        assert_eq!(
            format_param_description_md("", &login.refs, &empty_anchors),
            "From **用户登录** (`POST /auth/login`) response `token`"
        );
        assert_eq!(
            format_param_description_md("Session token", &login.refs, &empty_anchors),
            "Session token — From **用户登录** (`POST /auth/login`) response `token`"
        );

        let mut anchors = HashMap::new();
        anchors.insert(ItemId::new("01GB9ATMT8KGVZ5CZTZN2GQ9VW"), "用户登录".into());
        assert_eq!(
            format_param_description_md("", &login.refs, &anchors),
            "From [**用户登录**](#用户登录) (`POST /auth/login`) response `token`"
        );

        let unnamed = rewrite_text(&data, &prefixes, "{{g(01UNNAMED00000000000000001, sid)}}");
        assert_eq!(
            format_param_description_md("", &unnamed.refs, &empty_anchors),
            "From `GET https://api.example.com/session` response `sid`"
        );

        let xss = rewrite_text(&data, &prefixes, "{{b64.g(01XSS000000000000000000001, token)}}");
        let mut linked = HashSet::new();
        linked.insert(ItemId::new("01XSS000000000000000000001"));
        let html = format_param_description_html("<b>note</b>", &xss.refs, &linked);
        assert!(!html.contains("<script>"));
        assert!(!html.contains("<b>note</b>"));
        assert!(html.contains("&lt;b&gt;note&lt;/b&gt;"));
        assert!(html.contains("href=\"#api-01XSS000000000000000000001\""));
        assert!(html.contains("(via <code>b64</code>)"));
    }
}
