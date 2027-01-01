//! Input parameter, JSON Schema input, and JSON Schema output row rendering
//! helpers for [`super::docs_editor::DocsEditor`].

use cyberapi_core::model::{ContentType, HttpRequest, KvParam};
use cyberapi_core::schema_docs::{self, SchemaField};
use cyberapi_core::send::{self, form_fields};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, relative, rems,
};
use rust_i18n::t;

/// A page-picked file shows its name. The stored marker stays on the request.
pub(super) fn shown_file(kv: &KvParam) -> KvParam {
    match send::page_file(&kv.value) {
        Some((_, name)) => KvParam {
            value: name.to_string(),
            ..kv.clone()
        },
        None => kv.clone(),
    }
}

fn find_source_param<'a>(list: &'a [KvParam], key: &str, ignore_case: bool) -> Option<&'a KvParam> {
    list.iter().find(|kv| {
        if ignore_case {
            kv.key.trim().eq_ignore_ascii_case(key.trim())
        } else {
            kv.key.trim() == key.trim()
        }
    })
}

fn with_source_facts<'a>(own: &KvParam, source: Option<&'a KvParam>) -> (KvParam, Option<&'a str>) {
    let mut kv = own.clone();
    if let Some(src) = source {
        if kv.schema_type.is_empty() {
            kv.schema_type = src.schema_type.clone();
        }
        if kv.required.is_none() {
            kv.required = src.required;
        }
        if kv.format.is_empty() {
            kv.format = src.format.clone();
        }
        if kv.schema_enum.is_empty() {
            kv.schema_enum = src.schema_enum.clone();
        }
    }
    let fallback = source
        .map(|src| src.description.as_str())
        .filter(|desc| !desc.trim().is_empty());
    (kv, fallback)
}

fn collect_kv_list(
    rows: &mut Vec<AnyElement>,
    flat_idx: &mut usize,
    place: &'static str,
    own: &[KvParam],
    matched: Option<&[KvParam]>,
    ignore_case: bool,
    cx: &App,
) {
    for kv in own.iter().filter(|kv| !kv.key.trim().is_empty()) {
        let source = matched.and_then(|list| find_source_param(list, &kv.key, ignore_case));
        let (kv, fallback) = with_source_facts(kv, source);
        rows.push(render_flat_param(*flat_idx, place, &kv, fallback, false, cx));
        *flat_idx += 1;
    }
    if let Some(src_list) = matched {
        for kv in src_list
            .iter()
            .filter(|kv| !kv.key.trim().is_empty() && (!kv.description.trim().is_empty() || kv.schema_recorded()))
        {
            let present = own.iter().any(|item| {
                if ignore_case {
                    item.key.trim().eq_ignore_ascii_case(kv.key.trim())
                } else {
                    item.key.trim() == kv.key.trim()
                }
            });
            if !present {
                rows.push(render_flat_param(*flat_idx, place, kv, None, true, cx));
                *flat_idx += 1;
            }
        }
    }
}

fn collect_form_rows(
    rows: &mut Vec<AnyElement>,
    flat_idx: &mut usize,
    request: &HttpRequest,
    matched_form: &[KvParam],
    cx: &App,
) {
    if !request.content_type.is_key_value() {
        return;
    }
    let multipart = request.content_type == ContentType::Multipart;
    let form_place = |kv: &KvParam| {
        if multipart && send::is_file_value(&kv.value) {
            "file"
        } else {
            "form"
        }
    };
    let own_form = form_fields(&request.body);
    for kv in own_form.iter().filter(|kv| !kv.key.trim().is_empty()) {
        let place = form_place(kv);
        let fallback = find_source_param(matched_form, &kv.key, false)
            .map(|src| src.description.as_str())
            .filter(|desc| !desc.trim().is_empty());
        let shown = shown_file(kv);
        rows.push(render_flat_param(*flat_idx, place, &shown, fallback, false, cx));
        *flat_idx += 1;
    }
    for kv in matched_form
        .iter()
        .filter(|kv| !kv.key.trim().is_empty() && !kv.description.trim().is_empty())
    {
        if !own_form.iter().any(|own| own.key.trim() == kv.key.trim()) {
            let place = form_place(kv);
            let shown = shown_file(kv);
            rows.push(render_flat_param(*flat_idx, place, &shown, None, true, cx));
            *flat_idx += 1;
        }
    }
}

/// Collects documented input rows (`path`, `query`, `header`, form/file, and
/// request JSON Schema fields) together with any schema parse diagnostic.
pub(super) fn collect_input_rows(
    request: &HttpRequest,
    matched: Option<&HttpRequest>,
    active_schema: Option<&str>,
    shared_schemas: &std::collections::BTreeMap<String, cyberapi_core::schemas::SharedSchema>,
    cx: &App,
) -> (Vec<AnyElement>, Option<String>) {
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut flat_idx = 0usize;

    for name in cyberapi_core::model::path_param_names(&request.uri) {
        let kv = request
            .variables
            .iter()
            .find(|kv| kv.key.trim() == name)
            .cloned()
            .unwrap_or_else(|| KvParam {
                key: name,
                enabled: true,
                ..Default::default()
            });
        let source = matched.and_then(|m| find_source_param(&m.variables, &kv.key, false));
        let (kv, fallback) = with_source_facts(&kv, source);
        rows.push(render_flat_param(flat_idx, "path", &kv, fallback, false, cx));
        flat_idx += 1;
    }

    collect_kv_list(
        &mut rows,
        &mut flat_idx,
        "query",
        &request.query,
        matched.map(|m| m.query.as_slice()),
        false,
        cx,
    );
    collect_kv_list(
        &mut rows,
        &mut flat_idx,
        "header",
        &request.headers,
        matched.map(|m| m.headers.as_slice()),
        true,
        cx,
    );

    let matched_form = matched
        .filter(|m| m.content_type.is_key_value())
        .map(|m| form_fields(&m.body))
        .unwrap_or_default();
    collect_form_rows(&mut rows, &mut flat_idx, request, &matched_form, cx);

    let mut schema_problem = None;
    if let Some(schema) = active_schema {
        match schema_docs::fields_of_schema_with_schemas(schema, shared_schemas) {
            Ok(fields) => {
                for (index, field) in fields.iter().enumerate() {
                    rows.push(render_schema_field("docs-in-schema", index, field, cx));
                }
            }
            Err(why) => {
                schema_problem = Some(t!("docs.bad_schema", why = why).to_string());
            }
        }
    }

    (rows, schema_problem)
}

/// Renders one flat parameter row (path, query, header, form, or file) with
/// shrink-wrapped type/required/format metadata and ellipsis description.
pub(super) fn render_flat_param(
    index: usize,
    place: &'static str,
    param: &KvParam,
    fallback_desc: Option<&str>,
    from_source_row: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (border, fg, muted, warning, mono) = (
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.warning,
        theme.mono_font_family.clone(),
    );
    let own = param.description.trim();
    let (desc, from_source) = if !own.is_empty() {
        (own.to_string(), from_source_row)
    } else if let Some(matched) = fallback_desc.map(str::trim).filter(|text| !text.is_empty()) {
        (matched.to_string(), true)
    } else if place == "file" {
        (param.value.clone(), from_source_row)
    } else {
        (String::new(), from_source_row)
    };
    h_flex()
        .id(("docs-param", index))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .gap_2p5()
        .items_center()
        .py_1p5()
        .border_t_1()
        .border_color(border)
        .when(!param.enabled, |this| this.opacity(0.5))
        .child(
            div()
                .w(rems(9.5))
                .max_w(relative(0.28))
                .min_w_0()
                .flex_initial()
                .overflow_hidden()
                .text_xs()
                .font_family(mono.clone())
                .text_color(fg)
                .child(crate::views::ellipsis_text(param.key.trim().to_string())),
        )
        .child(
            div()
                .w(rems(3.5))
                .min_w_0()
                .flex_initial()
                .overflow_hidden()
                .text_xs()
                .font_family(mono.clone())
                .text_color(muted)
                .child(crate::views::ellipsis_text(place)),
        )
        .when(matches!(place, "path" | "query" | "header"), |row| {
            let fact = |slot: u8, text: String, hint: String, color: gpui_kit::Hsla, is_mono: bool| {
                div()
                    .id(("docs-fact", index * 4 + usize::from(slot)))
                    .flex_none()
                    .text_xs()
                    .when(is_mono, |el| el.font_family(mono.clone()))
                    .when(!is_mono, |el| el.font_medium())
                    .text_color(color)
                    .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                    .child(text)
            };
            let mut row = row;
            if !param.schema_type.is_empty() {
                row = row.child(fact(
                    0,
                    param.schema_type.clone(),
                    t!("docs.type").to_string(),
                    muted,
                    true,
                ));
            }
            if let Some(required) = param.required {
                let (text, color) = if required {
                    (t!("docs.required").to_string(), warning)
                } else {
                    (t!("docs.optional").to_string(), muted)
                };
                row = row.child(fact(1, text, t!("docs.required").to_string(), color, false));
            }
            if !param.format.is_empty() {
                let hint = t!("docs.format").to_string();
                row = row.child(
                    div()
                        .id(("docs-fact", index * 4 + 2))
                        .max_w(rems(6.))
                        .min_w_0()
                        .flex_initial()
                        .overflow_hidden()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(muted)
                        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                        .child(crate::views::ellipsis_text(param.format.clone())),
                );
            }
            if !param.schema_enum.is_empty() {
                let hint = t!("docs.enum").to_string();
                row = row.child(
                    div()
                        .id(("docs-fact", index * 4 + 3))
                        .max_w(rems(9.))
                        .min_w_0()
                        .flex_initial()
                        .overflow_hidden()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(muted)
                        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                        .child(crate::views::ellipsis_text(param.enum_text())),
                );
            }
            row
        })
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap_1p5()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .text_color(if desc.is_empty() { muted } else { fg })
                        .child(crate::views::ellipsis_text(desc)),
                )
                .when(from_source, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("({})", t!("docs.from_source"))),
                    )
                }),
        )
        .into_any_element()
}

/// Renders one JSON Schema property row for either input or output docs.
pub(super) fn render_schema_field(id_prefix: &'static str, index: usize, field: &SchemaField, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (border, fg, muted, warning, mono) = (
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.warning,
        theme.mono_font_family.clone(),
    );
    let indent = rems((field.depth.min(8) as f32) * 0.85);
    h_flex()
        .id((id_prefix, index))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .gap_2p5()
        .items_center()
        .py_1p5()
        .border_t_1()
        .border_color(border)
        .child(
            h_flex()
                .w(rems(11.5))
                .max_w(relative(0.36))
                .min_w_0()
                .flex_initial()
                .gap_1p5()
                .items_center()
                .pl(indent)
                .overflow_hidden()
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(fg)
                        .child(crate::views::ellipsis_text(field.name.clone())),
                )
                .when(field.required, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_medium()
                            .text_color(warning)
                            .child(t!("docs.required").to_string()),
                    )
                }),
        )
        .child(
            div()
                .w(rems(7.))
                .max_w(relative(0.24))
                .min_w_0()
                .flex_initial()
                .overflow_hidden()
                .text_xs()
                .font_family(mono)
                .text_color(muted)
                .child(crate::views::ellipsis_text(field.kind.clone())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(if field.description.is_empty() { muted } else { fg })
                .child(field.description.clone()),
        )
        .into_any_element()
}
