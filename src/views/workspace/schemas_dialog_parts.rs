//! Rendering helpers and `Reference shared schema…` dropdown for [`super::schemas_dialog`].

use super::schemas_dialog::{SchemasDialogView, open_schemas_dialog};
use crate::states::WorkspaceState;
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use cyberapi_core::format;
use cyberapi_core::schemas::{SchemaUsageKind, validate_schema_source};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px, rems,
};
use rust_i18n::t;

/// Renders a `"Reference shared schema…"` dropdown button that inserts a 4-space
/// `{"$ref": "#/components/schemas/<Name>"}` stub into `editor`.
pub(super) fn reference_shared_schema_button(
    id: &'static str,
    editor: Entity<EditorState>,
    workspace: WeakEntity<WorkspaceState>,
) -> AnyElement {
    design::compact_button(Button::new(id).ghost())
        .label(t!("schemas.reference_button").to_string())
        .dropdown_caret(true)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
            let names: Vec<String> = workspace
                .upgrade()
                .map(|ws| ws.read(cx).shared_schemas().keys().cloned().collect())
                .unwrap_or_default();
            let menu = if names.is_empty() {
                menu.item(PopupMenuItem::new(t!("schemas.none_defined").to_string()).disabled(true))
            } else {
                names.into_iter().fold(menu, |menu, name| {
                    let editor = editor.clone();
                    let ref_json = format::json(&serde_json::json!({
                        "$ref": format!("#/components/schemas/{name}")
                    }));
                    menu.item(PopupMenuItem::new(name).on_click(move |_, window, cx| {
                        let text = ref_json.clone();
                        editor.update(cx, |state, cx| state.set_value(text, window, cx));
                    }))
                })
            };
            let ws_for_manage = workspace.clone();
            menu.separator().item(
                PopupMenuItem::new(t!("schemas.manage").to_string())
                    .icon(Icons::FileCode)
                    .on_click(move |_, window, cx| {
                        if let Some(ws) = ws_for_manage.upgrade() {
                            open_schemas_dialog(ws, window, cx);
                        }
                    }),
            )
        })
        .into_any_element()
}

pub(super) fn render_sidebar(view: &SchemasDialogView, cx: &mut Context<SchemasDialogView>) -> AnyElement {
    let theme = cx.theme();
    let (border, muted) = (design::subtle_hairline(cx), theme.muted_foreground);
    let query = view.search.read(cx).value().trim().to_ascii_lowercase();
    let all: Vec<(String, String)> = view
        .workspace
        .read(cx)
        .shared_schemas()
        .iter()
        .filter(|(name, item)| {
            query.is_empty()
                || name.to_ascii_lowercase().contains(&query)
                || item.description.to_ascii_lowercase().contains(&query)
        })
        .map(|(k, v)| (k.clone(), v.description.clone()))
        .collect();
    let has_any = !view.workspace.read(cx).shared_schemas().is_empty();

    let sidebar_w = rems(14.0).to_pixels(theme.font_size);
    v_flex()
        .id("schemas-sidebar")
        .w(sidebar_w)
        .flex_none()
        .h_full()
        .border_r_1()
        .border_color(border)
        .pr_3()
        .gap_2()
        .test_support()
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(design::compact_input(Input::new(&view.search)).cleanable(true)),
                )
                .when(view.editable, |row| {
                    row.child(
                        design::compact_button(Button::new("schemas-new-btn").outline())
                            .label(t!("schemas.new").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.start_new(window, cx))),
                    )
                }),
        )
        .child(
            div()
                .id("schemas-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(if all.is_empty() {
                    div()
                        .px_2()
                        .py_4()
                        .text_xs()
                        .text_color(muted)
                        .child(if has_any {
                            t!("schemas.no_match").to_string()
                        } else {
                            t!("schemas.empty").to_string()
                        })
                        .into_any_element()
                } else {
                    v_flex()
                        .gap_0p5()
                        .children(all.into_iter().enumerate().map(|(idx, (name, desc))| {
                            let active = !view.creating_new && view.selected.as_deref() == Some(name.as_str());
                            render_sidebar_item(idx, name, desc, active, cx)
                        }))
                        .into_any_element()
                }),
        )
        .into_any_element()
}

fn render_sidebar_item(
    idx: usize,
    name: String,
    desc: String,
    is_active: bool,
    cx: &mut Context<SchemasDialogView>,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, hover, accent) = (theme.muted_foreground, theme.accent, theme.primary);
    let selected_press = design::active_selected_bg(cx);
    let wash = design::active_wash(cx);
    let pick_name = name.clone();
    div()
        .id(("schema-row", idx))
        .px_2()
        .py_1p5()
        .rounded_md()
        .border_l_2()
        .border_color(if is_active {
            accent
        } else {
            gpui_kit::transparent_black()
        })
        .when(is_active, |row| row.bg(hover))
        .hover(move |s| if is_active { s } else { s.bg(hover) })
        .active(move |s| s.bg(if is_active { selected_press } else { wash }))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.select_schema(Some(pick_name.clone()), window, cx);
        }))
        .child(
            v_flex()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .font_medium()
                        .child(crate::views::ellipsis_text(name)),
                )
                .when(!desc.trim().is_empty(), |col| {
                    col.child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(muted)
                            .child(crate::views::ellipsis_text(desc)),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn render_detail(view: &SchemasDialogView, cx: &mut Context<SchemasDialogView>) -> AnyElement {
    let theme = cx.theme();
    let (border, muted, success, danger) = (theme.border, theme.muted_foreground, theme.green, theme.danger);
    if !view.creating_new && view.selected.is_none() {
        return div()
            .flex_1()
            .min_w_0()
            .px_4()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("schemas-empty-detail")
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .text_color(muted)
                    .text_center()
                    .test_support()
                    .child(t!("schemas.empty_detail").to_string()),
            )
            .into_any_element();
    }

    let raw = view.schema_editor.read(cx).value().to_string();
    let shared = view.effective_shared_map(cx);
    let valid_res = validate_schema_source(&raw, &shared);
    let typed_name = view.name_input.read(cx).value().trim().to_string();
    let can_rename = view.editable
        && !view.creating_new
        && view
            .selected
            .as_deref()
            .is_some_and(|sel| !typed_name.is_empty() && typed_name != sel);

    div()
        .id("schemas-detail-scroll")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_y_scrollbar()
        .pr_2()
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .when(!view.editable, |col| {
                    col.child(
                        div()
                            .px_2p5()
                            .py_1()
                            .rounded_md()
                            .bg(muted.opacity(0.1))
                            .text_xs()
                            .text_color(muted)
                            .child(t!("schemas.viewer_hint").to_string()),
                    )
                })
                .when(view.confirm_delete, |col| col.child(render_delete_confirm(view, cx)))
                .child(render_name_desc_rows(view, can_rename, cx))
                .when_some(view.error_msg.clone(), |col, why| {
                    col.child(div().text_xs().text_color(danger).child(why))
                })
                .child(render_schema_toolbar(view, &valid_res, success, danger, cx))
                .child(
                    div()
                        .h(px(195.))
                        .border_1()
                        .border_color(border)
                        .rounded_md()
                        .overflow_hidden()
                        .child(
                            Editor::new(&view.schema_editor)
                                .h_full()
                                .bordered(false)
                                .readonly(!view.editable),
                        ),
                )
                .when(view.preview_open, |col| col.child(render_preview_drawer(view, cx)))
                .when(!view.creating_new && view.selected.is_some(), |col| {
                    col.child(render_usages_section(view, cx))
                }),
        )
        .into_any_element()
}

fn render_delete_confirm(view: &SchemasDialogView, cx: &Context<SchemasDialogView>) -> AnyElement {
    let delete_name = view.selected.clone().unwrap_or_default();
    let usage_count = view.usages_cache.len();
    let entity_no = cx.entity();
    let entity_yes = cx.entity();
    let warn = if usage_count > 0 {
        t!("schemas.delete_confirm_warn", count = usage_count).to_string()
    } else {
        t!("schemas.delete_confirm_ok").to_string()
    };
    inline_confirm(
        t!("schemas.delete_confirm_title", name = delete_name).to_string(),
        warn,
        None,
        t!("common.delete").to_string(),
        move |_, cx| {
            entity_no.update(cx, |v, cx| {
                v.confirm_delete = false;
                cx.notify();
            });
        },
        move |window, cx| {
            entity_yes.update(cx, |v, cx| v.confirm_delete_now(window, cx));
        },
        cx,
    )
    .into_any_element()
}

fn render_name_desc_rows(
    view: &SchemasDialogView,
    can_rename: bool,
    cx: &mut Context<SchemasDialogView>,
) -> AnyElement {
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .id("schemas-name-label")
                        .w(rems(6.5))
                        .flex_none()
                        .text_sm()
                        .test_support()
                        .child(t!("schemas.name").to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(design::form_input(Input::new(&view.name_input)).disabled(!view.editable)),
                )
                .when(view.editable && !view.creating_new && view.selected.is_some(), |row| {
                    row.child(
                        Button::new("schemas-rename-btn")
                            .outline()
                            .disabled(!can_rename)
                            .tooltip(t!("schemas.rename_tooltip").to_string())
                            .label(t!("schemas.rename").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.rename_selected(cx))),
                    )
                }),
        )
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .id("schemas-description-label")
                        .w(rems(6.5))
                        .flex_none()
                        .text_sm()
                        .test_support()
                        .child(t!("schemas.description").to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(design::form_input(Input::new(&view.desc_input)).disabled(!view.editable)),
                ),
        )
        .into_any_element()
}

fn render_schema_toolbar(
    view: &SchemasDialogView,
    valid_res: &Result<(), String>,
    success: gpui_kit::Hsla,
    danger: gpui_kit::Hsla,
    cx: &mut Context<SchemasDialogView>,
) -> AnyElement {
    h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .font_semibold()
                        .child(t!("schemas.definition").to_string()),
                )
                .child(match valid_res {
                    Ok(()) => div()
                        .flex_none()
                        .text_xs()
                        .text_color(success)
                        .child(t!("schemas.valid").to_string())
                        .into_any_element(),
                    Err(why) => {
                        let tip = why.clone();
                        div()
                            .id("schema-live-invalid")
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(danger)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .child(crate::views::ellipsis_text(
                                t!("schemas.invalid", why = why).to_string(),
                            ))
                            .into_any_element()
                    }
                }),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_none()
                .child(
                    design::compact_button(Button::new("schemas-preview-toggle").ghost())
                        .label(if view.preview_open {
                            t!("schemas.hide_preview").to_string()
                        } else {
                            t!("schemas.preview").to_string()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview_open = !this.preview_open;
                            if this.preview_open {
                                this.refresh_preview(cx);
                            }
                            cx.notify();
                        })),
                )
                .when(view.editable, |row| {
                    row.child(
                        design::compact_button(Button::new("schemas-format-btn").ghost())
                            .label(t!("editor.format").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.format_schema(window, cx))),
                    )
                }),
        )
        .into_any_element()
}

fn render_preview_drawer(view: &SchemasDialogView, cx: &mut Context<SchemasDialogView>) -> AnyElement {
    let theme = cx.theme();
    let (border, danger, bg) = (theme.border, theme.danger, theme.secondary);
    let for_copy = view.preview_text.as_ref().and_then(|r| r.as_ref().ok()).cloned();

    v_flex()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg.opacity(0.45))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(div().text_xs().font_semibold().child(t!("schemas.preview").to_string()))
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            design::compact_button(Button::new("schemas-preview-regen").ghost())
                                .label(t!("schemas.regenerate").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preview_seed = this.preview_seed.wrapping_add(1);
                                    this.refresh_preview(cx);
                                    cx.notify();
                                })),
                        )
                        .when_some(for_copy, |row, text| {
                            row.child(
                                design::compact_button(Button::new("schemas-preview-copy").ghost())
                                    .label(t!("schemas.copy_sample").to_string())
                                    .on_click(move |_, window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                        window.push_notification(
                                            Notification::info(t!("schemas.copied_sample").to_string()),
                                            cx,
                                        );
                                    }),
                            )
                        }),
                ),
        )
        .child(
            div()
                .id("schemas-preview-scroll")
                .max_h(px(120.))
                .overflow_y_scrollbar()
                .child(match &view.preview_text {
                    Some(Ok(json)) => div()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .child(json.clone())
                        .into_any_element(),
                    Some(Err(why)) => div().text_xs().text_color(danger).child(why.clone()).into_any_element(),
                    None => div().into_any_element(),
                }),
        )
        .into_any_element()
}

fn render_usages_section(view: &SchemasDialogView, cx: &mut Context<SchemasDialogView>) -> AnyElement {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.accent);
    let wash = design::active_wash(cx);
    let count = view.usages_cache.len();
    let usages = view.usages_cache.clone();

    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(t!("schemas.usages_title", count = count).to_string()),
        )
        .child(if usages.is_empty() {
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("schemas.usages_none").to_string())
                .into_any_element()
        } else {
            div()
                .id("schemas-usages-scroll")
                .max_h(px(84.))
                .overflow_y_scrollbar()
                .child(
                    v_flex()
                        .gap_0p5()
                        .children(usages.into_iter().enumerate().map(|(idx, usage)| {
                            let kind_text = match &usage.kind {
                                SchemaUsageKind::ApiRequestSchema => t!("schemas.usage_request").to_string(),
                                SchemaUsageKind::ApiAssertion { .. } => t!("schemas.usage_assertion").to_string(),
                                SchemaUsageKind::SharedSchema { .. } => t!("schemas.usage_schema").to_string(),
                            };
                            let target_api = usage.api_id.clone();
                            let target_schema = match &usage.kind {
                                SchemaUsageKind::SharedSchema { schema_name } => Some(schema_name.clone()),
                                _ => None,
                            };
                            h_flex()
                                .id(("schema-usage", idx))
                                .min_w_0()
                                .overflow_hidden()
                                .gap_2()
                                .items_center()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .hover(move |s| s.bg(hover))
                                .active(move |s| s.bg(wash))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(id) = &target_api {
                                        this.workspace.update(cx, |ws, cx| ws.select(id, cx));
                                    } else if let Some(schema_name) = &target_schema {
                                        this.select_schema(Some(schema_name.clone()), window, cx);
                                    }
                                }))
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_xs()
                                        .font_medium()
                                        .child(crate::views::ellipsis_text(usage.label)),
                                )
                                .child(div().flex_none().text_xs().text_color(muted).child(kind_text))
                        })),
                )
                .into_any_element()
        })
        .into_any_element()
}
