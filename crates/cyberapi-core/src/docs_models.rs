//! Shared rendering of project Data Models (`ProjectSettings::schemas`) for HTML and
//! Markdown documentation exports.

use crate::format;
use crate::html_docs::{escape, render_schema_table};
use crate::markdown_docs::{code_fence, render_schema_md};
use crate::schema_docs::fields_of_schema_with_schemas;
use crate::schemas::SharedSchema;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Deterministic HTML element id (`model-<slug>`) for a shared schema component.
pub(crate) fn model_anchor(name: &str) -> String {
    let mut slug = String::with_capacity(name.len() + 6);
    slug.push_str("model-");
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            slug.push(ch.to_ascii_lowercase());
        } else {
            slug.push('-');
        }
    }
    slug
}

/// TOC entries `(depth, (label, anchor), false)` for `markdown_docs`.
pub(crate) fn models_toc_entries(
    schemas: &BTreeMap<String, SharedSchema>,
    unique_slug: &mut impl FnMut(&str) -> String,
) -> Vec<(usize, (String, String), bool)> {
    if schemas.is_empty() {
        return Vec::new();
    }
    let mut entries = Vec::with_capacity(schemas.len() + 1);
    let root_anchor = unique_slug("Data Models");
    entries.push((0, ("Data Models".to_string(), root_anchor), false));
    for name in schemas.keys() {
        let anchor = unique_slug(name);
        entries.push((1, (name.clone(), anchor), false));
    }
    entries
}

/// Renders `#data-models` navigation group and main section in standalone HTML docs.
pub(crate) fn render_models_html(schemas: &BTreeMap<String, SharedSchema>, nav: &mut String, main: &mut String) {
    if schemas.is_empty() {
        return;
    }
    let _ = writeln!(
        nav,
        "<details class=\"nav-group nav-models\" open><summary class=\"nav-folder\"><a class=\"nav-folder-name\" href=\"#data-models\">Data Models</a><span class=\"nav-count\">{}</span></summary><div class=\"nav-items\">",
        schemas.len()
    );
    let _ = writeln!(
        main,
        "<section class=\"models-section\" id=\"data-models\"><div class=\"folder-heading\"><div class=\"folder-heading-row\"><h3>Data Models</h3></div></div>"
    );

    for (name, item) in schemas {
        let anchor = model_anchor(name);
        let _ = writeln!(
            nav,
            "<a class=\"nav-item\" href=\"#{anchor}\"><span class=\"nav-name\">{}</span></a>",
            escape(name)
        );
        let _ = writeln!(main, "<article class=\"model-card\" id=\"{anchor}\">");
        let _ = writeln!(main, "<div class=\"api-head\"><strong>{}</strong></div>", escape(name));
        let desc = item.description.trim();
        if !desc.is_empty() {
            let _ = writeln!(main, "<p class=\"folder-desc\">{}</p>", escape(desc));
        }
        if let Ok(fields) = fields_of_schema_with_schemas(&item.schema, schemas)
            && !fields.is_empty()
        {
            render_schema_table("Fields", &fields, main);
        }
        let pretty = pretty_schema_text(&item.schema);
        if !pretty.is_empty() {
            let _ = writeln!(main, "<div class=\"section-title\">JSON Schema</div>");
            let _ = writeln!(main, "<pre><code>{}</code></pre>", escape(&pretty));
        }
        let _ = writeln!(main, "</article>");
    }

    let _ = writeln!(nav, "</div></details>");
    let _ = writeln!(main, "</section>");
}

/// Renders the `Data Models` section in Markdown at `heading_level`.
pub(crate) fn render_models_markdown(schemas: &BTreeMap<String, SharedSchema>, heading_level: usize) -> String {
    if schemas.is_empty() {
        return String::new();
    }
    let top = "#".repeat(heading_level.max(1));
    let sub = "#".repeat(heading_level.max(1) + 1);
    let mut out = String::new();
    let _ = writeln!(out, "{top} Data Models\n");
    for (name, item) in schemas {
        let _ = writeln!(out, "{sub} {name}\n");
        let desc = item.description.trim();
        if !desc.is_empty() {
            let _ = writeln!(out, "{desc}\n");
        }
        if let Ok(fields) = fields_of_schema_with_schemas(&item.schema, schemas)
            && !fields.is_empty()
        {
            render_schema_md("", &fields, &mut out);
            out.push('\n');
        }
        let pretty = pretty_schema_text(&item.schema);
        if !pretty.is_empty() {
            code_fence("json", &pretty, &mut out);
        }
    }
    out
}

fn pretty_schema_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    serde_json::from_str::<Value>(trimmed)
        .map(|val| format::json(&val))
        .unwrap_or_else(|_| trimmed.to_string())
}
