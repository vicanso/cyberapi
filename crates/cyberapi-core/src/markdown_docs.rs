//! R3 / F17: renders a project, a folder subtree, or a single API as clean
//! GitHub-Flavored Markdown documentation with inherited headers/auth applied
//! and secret values masked. Pure data in and Markdown out (L0).

use crate::ItemId;
use crate::assertions::Subject;
use crate::code::{CodeTarget, code};
use crate::doc_templates;
use crate::format;
use crate::html_docs::{
    DocParam, auth_label, collect_doc_params, display_uri, displayed_name, joined_description, leading_prefixes_in,
    sample_prepared,
};
use crate::inherit::inherited;
use crate::mcp::{MASK, masked, masked_body};
use crate::model::{
    ApiSetting, ApiStatus, Collection, ContentType, Environment, Example, HttpMethod, Variable, VariableCategory,
    split_env_prefix,
};
use crate::schema_docs::{SchemaField, fields_of_schema_with_schemas};
use crate::tree::{Tree, TreeData};
use std::collections::HashMap;
use std::fmt::Write as _;

/// Renders the full project as standalone GitHub-Flavored Markdown documentation.
pub fn render(
    collection: &Collection,
    data: &TreeData,
    environments: &[Environment],
    variables: &[Variable],
) -> String {
    render_scope(collection, data, None, environments, variables)
}

/// Renders one folder subtree as standalone GitHub-Flavored Markdown documentation,
/// preserving inherited ancestor headers and authentication.
pub fn render_folder(
    collection: &Collection,
    data: &TreeData,
    folder: &ItemId,
    environments: &[Environment],
    variables: &[Variable],
) -> String {
    render_scope(collection, data, Some(folder), environments, variables)
}

/// Renders a single API as standalone Markdown.
pub fn render_api(data: &TreeData, api: &ApiSetting, variables: &[Variable]) -> String {
    render_api_with_envs(data, api, &[], variables)
}

struct MdCtx<'a> {
    data: &'a TreeData,
    variables: &'a [Variable],
    prefixes: &'a [String],
    anchors: &'a HashMap<ItemId, String>,
}

/// Renders a single API as standalone LLM-friendly Markdown, including a
/// compact Base URL table when its leading environment variable is defined.
pub fn render_api_with_envs(
    data: &TreeData,
    api: &ApiSetting,
    environments: &[Environment],
    variables: &[Variable],
) -> String {
    let prefixes: Vec<String> = split_env_prefix(&api.request.uri)
        .0
        .map(|name| vec![name.to_string()])
        .unwrap_or_default();
    let anchors = HashMap::new();
    let ctx = MdCtx {
        data,
        variables,
        prefixes: &prefixes,
        anchors: &anchors,
    };
    let mut out = String::new();
    render_api_section(&ctx, api, Some(environments), 2, &mut out);
    out.trim_end().to_string() + "\n"
}

/// Renders the project's or folder's Base URL table in Markdown (`## Base URL`),
/// or an empty string when no leading environment variable applies.
pub(crate) fn render_env_section_md(
    data: &TreeData,
    environments: &[Environment],
    variables: &[Variable],
    prefixes: &[String],
) -> String {
    let mut out = String::new();
    render_env_section_at(data, environments, variables, prefixes, 2, &mut out);
    out
}

/// Renders one API card section for HTML-embedded Markdown copying (`### Title`).
pub(crate) fn render_api_card_md(
    data: &TreeData,
    api: &ApiSetting,
    variables: &[Variable],
    prefixes: &[String],
) -> String {
    let anchors = HashMap::new();
    let ctx = MdCtx {
        data,
        variables,
        prefixes,
        anchors: &anchors,
    };
    let mut out = String::new();
    render_api_section(&ctx, api, None, 3, &mut out);
    out.trim_end().to_string() + "\n"
}

fn render_scope(
    collection: &Collection,
    data: &TreeData,
    folder: Option<&ItemId>,
    environments: &[Environment],
    variables: &[Variable],
) -> String {
    let tree = Tree::build(data);
    let top = match folder {
        Some(id) => tree.get(id).map(|node| node.children().to_vec()).unwrap_or_default(),
        None => tree.top_level_ids(),
    };
    let prefixes = leading_prefixes_in(data, &tree, &top);
    let title = folder
        .and_then(|id| tree.get(id))
        .map(|node| node.name())
        .unwrap_or(&collection.name);
    let desc = match folder {
        Some(id) => data
            .folders
            .iter()
            .find(|f| &f.id == id)
            .map(|f| f.settings.description.as_str())
            .unwrap_or(""),
        None => collection.description.as_str(),
    };

    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", title.trim());
    if !desc.trim().is_empty() {
        let _ = writeln!(out, "{}\n", desc.trim());
    }

    render_env_section_at(data, environments, variables, &prefixes, 2, &mut out);

    let mut slugs = HashMap::new();
    let mut api_anchors = HashMap::new();
    let mut toc = Vec::new();
    let mut toc_acc = TocAcc {
        slugs: &mut slugs,
        api_anchors: &mut api_anchors,
        entries: &mut toc,
    };
    collect_toc(data, &tree, &top, &prefixes, &[], 0, &mut toc_acc);
    let model_toc = crate::docs_models::models_toc_entries(&data.settings.schemas, &mut |heading| {
        unique_slug(heading, toc_acc.slugs)
    });
    let show_toc = toc.iter().filter(|(_, _, is_api)| *is_api).count() >= 2 || !model_toc.is_empty();
    toc.extend(model_toc);
    if show_toc {
        let _ = writeln!(out, "## Contents\n");
        for (indent, (label, anchor), _) in toc {
            let pad = "  ".repeat(indent);
            let _ = writeln!(out, "{pad}- [{label}](#{anchor})");
        }
        out.push('\n');
    }

    let ctx = MdCtx {
        data,
        variables,
        prefixes: &prefixes,
        anchors: &api_anchors,
    };
    walk_items(&ctx, &tree, &top, &[], &mut out);
    out.push_str(&crate::docs_models::render_models_markdown(&data.settings.schemas, 2));
    out.trim_end().to_string() + "\n"
}

struct TocAcc<'a> {
    slugs: &'a mut HashMap<String, usize>,
    api_anchors: &'a mut HashMap<ItemId, String>,
    entries: &'a mut Vec<(usize, (String, String), bool)>,
}

fn collect_toc(
    data: &TreeData,
    tree: &Tree,
    ids: &[ItemId],
    prefixes: &[String],
    folder_path: &[String],
    depth: usize,
    acc: &mut TocAcc<'_>,
) {
    for id in ids {
        if let Some(folder) = data.folders.iter().find(|f| &f.id == id) {
            let mut next_path = folder_path.to_vec();
            next_path.push(folder.name.clone());
            let heading = next_path.join(" / ");
            let anchor = unique_slug(&heading, acc.slugs);
            acc.entries.push((depth, (folder.name.clone(), anchor), false));
            let children = tree.get(id).map(|node| node.children().to_vec()).unwrap_or_default();
            collect_toc(data, tree, &children, prefixes, &next_path, depth + 1, acc);
        } else if let Some(api) = data.apis.iter().find(|a| &a.id == id) {
            let (title, _) = displayed_name(&api.name);
            let label = if title.is_empty() {
                display_uri(&api.request.uri, prefixes)
            } else {
                title
            };
            let anchor = unique_slug(&label, acc.slugs);
            acc.api_anchors.insert(api.id.clone(), anchor.clone());
            let entry_label = if api.request.status == ApiStatus::Deprecated {
                format!("~~{} {}~~ (Deprecated)", api.request.method.as_str(), label)
            } else {
                format!("{} {label}", api.request.method.as_str())
            };
            acc.entries.push((depth, (entry_label, anchor), true));
        }
    }
}

fn unique_slug(heading: &str, seen: &mut HashMap<String, usize>) -> String {
    let base = md_anchor(heading);
    let count = seen.entry(base.clone()).or_insert(0);
    let slug = if *count == 0 {
        base
    } else {
        format!("{base}-{}", *count)
    };
    *count += 1;
    slug
}

fn md_anchor(heading: &str) -> String {
    let mut out = String::new();
    for ch in heading.trim().chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            for low in ch.to_lowercase() {
                out.push(low);
            }
        } else if ch == ' ' {
            out.push('-');
        }
    }
    if out.is_empty() { "section".into() } else { out }
}

fn render_env_section_at(
    data: &TreeData,
    environments: &[Environment],
    variables: &[Variable],
    prefixes: &[String],
    heading_level: usize,
    out: &mut String,
) {
    if prefixes.is_empty() {
        return;
    }
    let one = prefixes.len() == 1;
    if one
        && !variables
            .iter()
            .any(|var| var.category == VariableCategory::Environment && var.enabled && var.name == prefixes[0])
    {
        return;
    }
    let hashes = "#".repeat(heading_level);
    let _ = writeln!(out, "{hashes} Base URL\n");
    for name in prefixes {
        let mut rows: Vec<&Variable> = variables
            .iter()
            .filter(|var| var.category == VariableCategory::Environment && var.enabled && var.name == *name)
            .collect();
        rows.sort_by_key(|var| match &var.environment {
            None => (0, 0usize),
            Some(id) => (
                1,
                environments.iter().position(|env| &env.id == id).unwrap_or(usize::MAX),
            ),
        });
        if rows.is_empty() {
            continue;
        }
        if !one {
            let _ = writeln!(out, "In paths: `{{{{{name}}}}}`\n");
        }
        let _ = writeln!(out, "| Environment | Value |\n| --- | --- |");
        for var in rows {
            let env_name = var
                .environment
                .as_ref()
                .and_then(|id| environments.iter().find(|env| &env.id == id))
                .map(|env| env.name.as_str())
                .unwrap_or("Shared");
            let val = if data.settings.secret_variables.contains(&var.id) {
                MASK.to_string()
            } else {
                masked(&var.name, &var.value)
            };
            let _ = writeln!(out, "| {} | `{}` |", md_cell(env_name), md_cell(&val));
        }
        out.push('\n');
    }
}

fn walk_items(ctx: &MdCtx<'_>, tree: &Tree, ids: &[ItemId], folder_path: &[String], out: &mut String) {
    for id in ids {
        if let Some(folder) = ctx.data.folders.iter().find(|f| &f.id == id) {
            let mut next_path = folder_path.to_vec();
            next_path.push(folder.name.clone());
            let _ = writeln!(out, "## {}\n", next_path.join(" / "));
            if !folder.settings.description.trim().is_empty() {
                let _ = writeln!(out, "{}\n", folder.settings.description.trim());
            }
            let children = tree.get(id).map(|node| node.children().to_vec()).unwrap_or_default();
            walk_items(ctx, tree, &children, &next_path, out);
        } else if let Some(api) = ctx.data.apis.iter().find(|a| &a.id == id) {
            render_api_section(ctx, api, None, 3, out);
        }
    }
}

fn render_api_section(
    ctx: &MdCtx<'_>,
    api: &ApiSetting,
    environments: Option<&[Environment]>,
    heading_level: usize,
    out: &mut String,
) {
    let data = ctx.data;
    let variables = ctx.variables;
    let prefixes = ctx.prefixes;
    let req = &api.request;
    let method = req.method.as_str();
    let (title, extra) = displayed_name(&api.name);
    let shown_title = if title.is_empty() {
        display_uri(&req.uri, prefixes)
    } else {
        title
    };
    let hashes = "#".repeat(heading_level);
    let sub = "#".repeat(heading_level + 1);
    let _ = writeln!(out, "{hashes} {shown_title}\n");

    let uri_rewritten = doc_templates::rewrite_text(data, prefixes, &display_uri(&req.uri, prefixes));
    let uri = uri_rewritten.value;
    let inh = inherited(data, &api.id);
    let mut meta = vec![format!("`{method}` `{uri}`")];
    if let Some(auth) = auth_label(inh.auth(&req.auth)) {
        meta.push(format!("**Auth**: {auth}"));
    }
    if let Some(status) = status_label(req.status) {
        meta.push(format!("**Status**: {status}"));
    }
    if !req.tags.is_empty() {
        let tags = req
            .tags
            .iter()
            .map(|tag| format!("`#{tag}`"))
            .collect::<Vec<_>>()
            .join(", ");
        meta.push(format!("**Tags**: {tags}"));
    }
    let _ = writeln!(out, "{}\n", meta.join(" · "));
    if req.status == ApiStatus::Deprecated {
        let _ = writeln!(out, "> **Deprecated**: This endpoint is deprecated.\n");
    }
    doc_templates::render_ref_notes_md(&uri_rewritten.refs, ctx.anchors, out);

    let description = joined_description(&extra, &req.description);
    if !description.trim().is_empty() {
        let _ = writeln!(out, "{}\n", description.trim());
    }

    if let Some(envs) = environments {
        render_env_section_at(data, envs, variables, prefixes, heading_level + 1, out);
    }

    let params = collect_doc_params(data, api, prefixes);
    render_params_md(&params, ctx.anchors, &sub, out);

    if let Some(schema_text) = req.request_schema.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && let Ok(fields) = fields_of_schema_with_schemas(schema_text, &data.settings.schemas)
        && !fields.is_empty()
    {
        render_schema_md(&format!("{sub} Request Body Schema"), &fields, out);
    }

    render_request_body_md(ctx, req, &sub, out);

    if let Some(assertion) = req
        .assertions
        .iter()
        .find(|a| a.is_active() && a.subject == Subject::Schema)
        && let Ok(fields) = fields_of_schema_with_schemas(&assertion.expected, &data.settings.schemas)
        && !fields.is_empty()
    {
        render_schema_md(&format!("{sub} Response Body Schema"), &fields, out);
    }

    for example in &req.examples {
        render_example_md(example, &sub, out);
    }

    if req.method != HttpMethod::WebSocket {
        let (prepared, masked_req) = sample_prepared(data, api, variables, prefixes);
        let snippet = code(CodeTarget::Curl, &prepared, &masked_req, true);
        if !snippet.trim().is_empty() {
            let _ = writeln!(out, "{sub} cURL\n");
            code_fence("bash", snippet.trim(), out);
        }
    }
}

fn status_label(status: ApiStatus) -> Option<&'static str> {
    match status {
        ApiStatus::None => None,
        ApiStatus::Developing => Some("Developing"),
        ApiStatus::Released => Some("Released"),
        ApiStatus::Deprecated => Some("⚠️ Deprecated"),
    }
}

fn render_params_md(rows: &[DocParam], anchors: &HashMap<ItemId, String>, sub: &str, out: &mut String) {
    if rows.is_empty() {
        return;
    }
    let show_type = rows.iter().any(|r| !r.schema_type.trim().is_empty());
    let show_required = rows.iter().any(|r| r.required.is_some());
    let show_format = rows.iter().any(|r| !r.format.trim().is_empty());
    let show_enum = rows.iter().any(|r| !r.enums.trim().is_empty());
    let show_value = rows.iter().any(|r| !r.value.trim().is_empty());
    let show_desc = rows
        .iter()
        .any(|r| !r.description.trim().is_empty() || !r.refs.is_empty());

    let mut cols = vec!["Name", "In"];
    if show_type {
        cols.push("Type");
    }
    if show_required {
        cols.push("Required");
    }
    if show_format {
        cols.push("Format");
    }
    if show_enum {
        cols.push("Enum");
    }
    if show_value {
        cols.push("Value");
    }
    if show_desc {
        cols.push("Description");
    }

    let _ = writeln!(out, "{sub} Parameters\n");
    write_table_row(&cols, out);
    let seps = vec!["---"; cols.len()];
    write_table_row(&seps, out);

    for row in rows {
        let mut cells: Vec<String> = vec![format!("`{}`", md_cell(&row.name)), row.place.to_string()];
        if show_type {
            cells.push(md_cell(&row.schema_type));
        }
        if show_required {
            cells.push(match row.required {
                Some(true) => "required".into(),
                Some(false) => "optional".into(),
                None => String::new(),
            });
        }
        if show_format {
            cells.push(md_cell(&row.format));
        }
        if show_enum {
            cells.push(md_cell(&row.enums));
        }
        if show_value {
            let val = md_cell(&row.value);
            cells.push(if val.is_empty() {
                String::new()
            } else {
                format!("`{val}`")
            });
        }
        if show_desc {
            let desc = doc_templates::format_param_description_md(&row.description, &row.refs, anchors);
            cells.push(md_cell(&desc));
        }
        let refs: Vec<&str> = cells.iter().map(String::as_str).collect();
        write_table_row(&refs, out);
    }
    out.push('\n');
}

pub(crate) fn render_schema_md(heading: &str, fields: &[SchemaField], out: &mut String) {
    if !heading.trim().is_empty() {
        let _ = writeln!(out, "{heading}\n");
    }
    write_table_row(&["Field", "Type", "Required", "Description"], out);
    write_table_row(&["---", "---", "---", "---"], out);
    for field in fields {
        let name = if field.depth == 0 {
            format!("`{}`", md_cell(&field.name))
        } else {
            let indent = "\u{00a0}\u{00a0}".repeat(field.depth.min(8));
            format!("{indent}↳ `{}`", md_cell(&field.name))
        };
        let req = if field.required { "required" } else { "optional" };
        let desc = md_cell(&field.description);
        let kind = md_cell(&field.kind);
        write_table_row(&[&name, &kind, req, &desc], out);
    }
    out.push('\n');
}

fn render_request_body_md(ctx: &MdCtx<'_>, req: &crate::model::HttpRequest, sub: &str, out: &mut String) {
    if req.method == HttpMethod::Grpc {
        let grpc = crate::grpc::GrpcBody::read(&req.body);
        let call = format!("{}/{}", grpc.service.trim(), grpc.method.trim());
        let has_call = !grpc.service.trim().is_empty() || !grpc.method.trim().is_empty();
        let has_msg = !grpc.message.trim().is_empty();
        if has_call || has_msg {
            let _ = writeln!(out, "{sub} gRPC Call\n");
            if has_call {
                let _ = writeln!(out, "`{call}`\n");
            }
            if has_msg {
                let msg = doc_templates::rewrite_text(ctx.data, ctx.prefixes, &masked_body(&grpc.message));
                code_fence("json", msg.value.trim(), out);
                doc_templates::render_ref_notes_md(&msg.refs, ctx.anchors, out);
            }
        }
    } else if req.content_type == ContentType::GraphQl && !req.body.trim().is_empty() {
        let gql = crate::graphql::GraphQlBody::read(&req.body);
        if !gql.query.trim().is_empty() {
            let query = doc_templates::rewrite_text(ctx.data, ctx.prefixes, gql.query.trim());
            let _ = writeln!(out, "{sub} GraphQL Query\n");
            code_fence("graphql", query.value.trim(), out);
            doc_templates::render_ref_notes_md(&query.refs, ctx.anchors, out);
        }
        if !gql.variables.trim().is_empty() {
            let vars = doc_templates::rewrite_text(ctx.data, ctx.prefixes, &masked_body(&gql.variables));
            let _ = writeln!(out, "{sub} GraphQL Variables\n");
            code_fence("json", vars.value.trim(), out);
            doc_templates::render_ref_notes_md(&vars.refs, ctx.anchors, out);
        }
    } else if req.method.has_body()
        && !matches!(req.content_type, ContentType::Form | ContentType::Multipart)
        && !req.body.trim().is_empty()
    {
        let masked_raw = masked_body(&req.body);
        let rewritten = doc_templates::rewrite_text(ctx.data, ctx.prefixes, &masked_raw);
        let (lang, body) = match serde_json::from_str::<serde_json::Value>(&rewritten.value) {
            Ok(val) => ("json", format::json(&val)),
            Err(_) => (text_lang(req.content_type), rewritten.value),
        };
        let _ = writeln!(out, "{sub} Request Body\n");
        code_fence(lang, body.trim(), out);
        doc_templates::render_ref_notes_md(&rewritten.refs, ctx.anchors, out);
    }
}

fn render_example_md(example: &Example, sub: &str, out: &mut String) {
    let _ = writeln!(
        out,
        "{sub} Example: {} (HTTP {})\n",
        example.name.trim(),
        example.status
    );
    let masked_raw = masked_body(&example.body);
    let (lang, body) = match serde_json::from_str::<serde_json::Value>(&masked_raw) {
        Ok(val) => ("json", format::json(&val)),
        Err(_) => {
            let trimmed = masked_raw.trim_start();
            let lang = if trimmed.starts_with("<!") || trimmed.starts_with("<html") {
                "html"
            } else if trimmed.starts_with('<') {
                "xml"
            } else {
                "text"
            };
            (lang, masked_raw)
        }
    };
    code_fence(lang, body.trim(), out);
}

fn text_lang(ct: ContentType) -> &'static str {
    match ct {
        ContentType::Json => "json",
        ContentType::Xml => "xml",
        _ => "text",
    }
}

pub(crate) fn code_fence(lang: &str, body: &str, out: &mut String) {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for ch in body.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat((max_run + 1).max(3));
    let _ = writeln!(out, "{fence}{lang}\n{body}\n{fence}\n");
}

fn write_table_row(cells: &[&str], out: &mut String) {
    out.push('|');
    for cell in cells {
        let _ = write!(out, " {cell} |");
    }
    out.push('\n');
}

fn md_cell(text: &str) -> String {
    let normalized = text.trim().replace("\r\n", "\n").replace('\r', "\n");
    normalized.replace('|', "\\|").replace('\n', "<br>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assertions::{Assertion, Op, Subject};
    use crate::auth::Auth;
    use crate::model::{Folder, FolderSettings, HttpRequest, KvParam, ProjectSettings};

    #[test]
    fn renders_project_toc_env_params_schemas_examples_curl_and_masks_secrets() {
        let secret_id: crate::VariableId = "01SECRET".into();
        let data = TreeData {
            top_order: vec!["01API1".into(), "01API2".into()],
            folders: vec![],
            apis: vec![
                ApiSetting {
                    id: "01API1".into(),
                    name: "Create Order".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/orders/:order_id".into(),
                        content_type: ContentType::Json,
                        description: "Creates an order.".into(),
                        auth: Auth::Bearer {
                            token: "super-secret-bearer".into(),
                        },
                        variables: vec![KvParam {
                            key: "order_id".into(),
                            value: "ord_123".into(),
                            description: "Order | ID".into(),
                            enabled: true,
                            ..Default::default()
                        }],
                        request_schema: Some(
                            r#"{"type":"object","required":["sku"],"properties":{"sku":{"type":"string","description":"SKU code"}}}"#
                                .into(),
                        ),
                        body: r#"{"sku":"PRO-1"}"#.into(),
                        assertions: vec![Assertion {
                            enabled: true,
                            subject: Subject::Schema,
                            op: Op::Conforms,
                            expected: r#"{"type":"object","properties":{"id":{"type":"string"}}}"#.into(),
                            ..Default::default()
                        }],
                        examples: vec![Example {
                            name: "Created".into(),
                            status: 201,
                            headers: vec![],
                            body: r#"{"id":"ord_123"}"#.into(),
                        }],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01API2".into(),
                    name: "List Orders".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "{{HOST}}/orders".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            settings: ProjectSettings {
                secret_variables: vec![secret_id.clone()],
                ..Default::default()
            },
        };
        let envs = vec![Environment {
            id: "01ENV1".into(),
            name: "Prod".into(),
            ..Default::default()
        }];
        let vars = vec![
            Variable {
                id: "01PUB".into(),
                collection: "01PROJ".into(),
                name: "HOST".into(),
                value: "https://api.example.com".into(),
                enabled: true,
                category: VariableCategory::Environment,
                environment: Some("01ENV1".into()),
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: secret_id,
                collection: "01PROJ".into(),
                name: "HOST".into(),
                value: "https://secret.internal.example".into(),
                enabled: true,
                category: VariableCategory::Environment,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
        ];
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Orders API".into(),
            description: "Order service docs".into(),
            ..Default::default()
        };

        let md = render(&collection, &data, &envs, &vars);
        assert!(md.starts_with("# Orders API\n"));
        assert!(md.contains("## Contents"));
        assert!(md.contains("## Base URL"));
        assert!(md.contains("| Shared | `***` |"));
        assert!(!md.contains("secret.internal.example"));
        assert!(!md.contains("super-secret-bearer"));
        assert!(md.contains("Order \\| ID"));
        assert!(md.contains("#### Request Body Schema"));
        assert!(md.contains("#### Response Body Schema"));
        assert!(md.contains("#### Example: Created (HTTP 201)"));
        assert!(md.contains("    \"id\": \"ord_123\""));
        assert!(md.contains("```bash\ncurl "));
    }

    #[test]
    fn renders_folder_subtree_with_inherited_auth_and_single_api_doc() {
        let data = TreeData {
            top_order: vec!["01FOLD".into(), "01OTHER".into()],
            folders: vec![
                Folder {
                    id: "01FOLD".into(),
                    name: "Billing".into(),
                    children: vec!["01GQL".into()],
                    settings: FolderSettings {
                        auth: Auth::ApiKey {
                            name: "X-Billing-Key".into(),
                            value: "billing-raw-secret".into(),
                            place: crate::auth::KeyPlace::Header,
                        },
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Folder {
                    id: "01OTHER".into(),
                    name: "Other".into(),
                    children: vec!["01HIDDEN".into()],
                    ..Default::default()
                },
            ],
            apis: vec![
                ApiSetting {
                    id: "01GQL".into(),
                    name: "Invoice Query".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{API}}/graphql".into(),
                        content_type: ContentType::GraphQl,
                        description: "Sample with ```triple``` ticks".into(),
                        body: r#"{"query":"query { me { id } }","variables":"{\"token\":\"raw\"}"}"#.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01HIDDEN".into(),
                    name: "Hidden API".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "{{API}}/hidden".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Platform".into(),
            ..Default::default()
        };

        let folder_md = render_folder(&collection, &data, &"01FOLD".into(), &[], &[]);
        assert!(folder_md.starts_with("# Billing\n"));
        assert!(folder_md.contains("X-Billing-Key"));
        assert!(!folder_md.contains("billing-raw-secret"));
        assert!(!folder_md.contains("Hidden API"));

        let single_md = render_api(&data, &data.apis[0], &[]);
        assert!(single_md.starts_with("## Invoice Query\n"));
        assert!(single_md.contains("GraphQL Query"));
        assert!(single_md.contains("**Auth**: API Key (Header: X-Billing-Key)"));

        let grpc_api = ApiSetting {
            id: "01GRPC".into(),
            name: "SayHello".into(),
            request: HttpRequest {
                method: HttpMethod::Grpc,
                uri: "127.0.0.1:50051".into(),
                body: r#"{"service":"greeter.Greeter","method":"SayHello","message":"```json\n{\"name\":\"world\"}\n```"}"#.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let grpc_md = render_api(&data, &grpc_api, &[]);
        assert!(grpc_md.contains("````json"));
        assert!(grpc_md.contains("grpcurl"));
    }

    #[test]
    fn render_api_with_envs_includes_masked_base_urls_only_when_defined() {
        let secret_id: crate::VariableId = "01SEC".into();
        let data = TreeData {
            apis: vec![
                ApiSetting {
                    id: "01API_ENV".into(),
                    name: "Get Order".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "{{API_HOST}}/orders/:id".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01API_ABS".into(),
                    name: "Absolute".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "https://api.example.com/ping".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            settings: ProjectSettings {
                secret_variables: vec![secret_id.clone()],
                ..Default::default()
            },
            ..Default::default()
        };
        let envs = vec![Environment {
            id: "01PROD".into(),
            name: "Prod".into(),
            ..Default::default()
        }];
        let vars = vec![
            Variable {
                id: "01PUB".into(),
                collection: "01PROJ".into(),
                name: "API_HOST".into(),
                value: "https://prod.example.com".into(),
                enabled: true,
                category: VariableCategory::Environment,
                environment: Some("01PROD".into()),
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: secret_id,
                collection: "01PROJ".into(),
                name: "API_HOST".into(),
                value: "https://secret.example.com".into(),
                enabled: true,
                category: VariableCategory::Environment,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
        ];

        let with_env = render_api_with_envs(&data, &data.apis[0], &envs, &vars);
        assert!(with_env.starts_with("## Get Order\n"));
        assert!(with_env.contains("### Base URL\n"));
        assert!(with_env.contains("| Prod | `https://prod.example.com` |"));
        assert!(with_env.contains("| Shared | `***` |"));
        assert!(!with_env.contains("secret.example.com"));

        let without_env = render_api_with_envs(&data, &data.apis[1], &envs, &vars);
        assert!(!without_env.contains("Base URL"));
    }

    #[test]
    fn rewrites_response_ref_templates_in_params_uri_body_and_curl() {
        let login_id = "01GB9ATMT8KGVZ5CZTZN2GQ9VW";
        let data = TreeData {
            top_order: vec![login_id.into(), "01HOLDINGS".into()],
            apis: vec![
                ApiSetting {
                    id: login_id.into(),
                    name: "用户登录".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/auth/login".into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "01HOLDINGS".into(),
                    name: "Query Holdings".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/accounts/{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, accountId)}}/holdings".into(),
                        content_type: ContentType::Json,
                        auth: Auth::Bearer {
                            token: "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, accessToken)}}".into(),
                        },
                        query: vec![
                            KvParam {
                                key: "token".into(),
                                value: "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, token)}}".into(),
                                enabled: true,
                                ..Default::default()
                            },
                            KvParam {
                                key: "clientID".into(),
                                value: "{{g(01GB9ATMT8KGVZ5CZTZN2GQ9VW, integrateAccounts.0.clientID)}}".into(),
                                description: "Account client ID".into(),
                                enabled: true,
                                ..Default::default()
                            },
                            KvParam {
                                key: "fundAccount".into(),
                                value: "815095620".into(),
                                enabled: true,
                                ..Default::default()
                            },
                            KvParam {
                                key: "assetProp".into(),
                                value: "0".into(),
                                enabled: true,
                                ..Default::default()
                            },
                            KvParam {
                                key: "stale".into(),
                                value: "{{g(01MISSING00000000000000001, sid)}}".into(),
                                enabled: true,
                                ..Default::default()
                            },
                        ],
                        body:
                            r#"{"session":"{{get(01GB9ATMT8KGVZ5CZTZN2GQ9VW, session.id)}}","password":"raw-secret"}"#
                                .into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Broker API".into(),
            ..Default::default()
        };

        // Single-API copy: bold source without dangling anchor link.
        let single = render_api_with_envs(&data, &data.apis[1], &[], &[]);
        assert!(!single.contains(login_id));
        assert!(single.contains("`POST` `BASE_URL/accounts/<accountId>/holdings`"));
        assert!(single.contains("- `<accountId>`: From **用户登录** (`POST /auth/login`) response `accountId`"));
        assert!(single.contains("| Name | In | Value | Description |"));
        assert!(
            single
                .contains("| `token` | query | `<token>` | From **用户登录** (`POST /auth/login`) response `token` |")
        );
        assert!(single.contains(
            "| `clientID` | query | `<clientID>` | Account client ID — From **用户登录** (`POST /auth/login`) response `integrateAccounts.0.clientID` |"
        ));
        assert!(single.contains("| `fundAccount` | query | `815095620` |  |"));
        assert!(single.contains("| `stale` | query | `{{g(01MISSING00000000000000001, sid)}}` |  |"));
        assert!(single.contains(
            "| `Authorization` | header | `Bearer <accessToken>` | From **用户登录** (`POST /auth/login`) response `accessToken` |"
        ));
        assert!(single.contains("    \"session\": \"<id>\""));
        assert!(single.contains("    \"password\": \"***\""));
        assert!(!single.contains("raw-secret"));
        assert!(single.contains("- `<id>`: From **用户登录** (`POST /auth/login`) response `session.id`"));
        assert!(single.contains("token=<token>&clientID=<clientID>&fundAccount=815095620&assetProp=0"));
        assert!(single.contains("Authorization: Bearer <accessToken>"));

        // Full project export: links directly to the target API's heading anchor.
        let project = render(&collection, &data, &[], &[]);
        assert!(!project.contains(login_id));
        assert!(project.contains(
            "| `token` | query | `<token>` | From [**用户登录**](#用户登录) (`POST /auth/login`) response `token` |"
        ));
    }

    #[test]
    fn deprecated_toc_strikethrough_status_and_tags_render_in_markdown() {
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Lifecycle Docs".into(),
            ..Default::default()
        };
        let data = TreeData {
            top_order: vec!["a1".into(), "a2".into()],
            apis: vec![
                ApiSetting {
                    id: "a1".into(),
                    collection: "01PROJ".into(),
                    name: "Legacy Login".into(),
                    request: HttpRequest {
                        method: HttpMethod::Post,
                        uri: "/v1/login".into(),
                        status: ApiStatus::Deprecated,
                        tags: vec!["auth".into(), "v1".into()],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: "a2".into(),
                    collection: "01PROJ".into(),
                    name: "Health".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "/health".into(),
                        status: ApiStatus::Released,
                        tags: vec!["ops".into()],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let md = render(&collection, &data, &[], &[]);
        assert!(
            md.contains("- [~~POST Legacy Login~~ (Deprecated)](#legacy-login)"),
            "{md}"
        );
        assert!(md.contains("**Status**: ⚠️ Deprecated"), "{md}");
        assert!(md.contains("> **Deprecated**: This endpoint is deprecated."), "{md}");
        assert!(md.contains("**Tags**: `#auth`, `#v1`"), "{md}");
        assert!(md.contains("**Status**: Released"), "{md}");
    }

    #[test]
    fn shared_schemas_render_inline_fields_and_data_models_in_markdown() {
        let collection = Collection {
            id: "01PROJ".into(),
            name: "Models Docs".into(),
            ..Default::default()
        };
        let mut settings = crate::model::ProjectSettings::default();
        settings.schemas.insert(
            "User".into(),
            crate::schemas::SharedSchema {
                description: "Account model".into(),
                schema: r#"{"type":"object","required":["email"],"properties":{"email":{"type":"string","description":"Login email"}}}"#.into(),
            },
        );
        let data = TreeData {
            top_order: vec!["a1".into()],
            settings,
            apis: vec![ApiSetting {
                id: "a1".into(),
                collection: "01PROJ".into(),
                name: "Create User".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "/users".into(),
                    request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##.into()),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let md = render(&collection, &data, &[], &[]);
        assert!(md.contains("## Data Models"), "{md}");
        assert!(md.contains("### User"), "{md}");
        assert!(md.contains("Account model"), "{md}");
        assert!(md.contains("Login email"), "{md}");
    }
}
