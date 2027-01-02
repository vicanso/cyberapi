//! Body tab rendering (text, JSON tree, form/multipart, binary, GraphQL, gRPC, WebSocket).

use super::super::{KEY_CONTEXT, Send as SendAction, ToggleComment};
use super::super::{move_dialog, schema_browser};
use super::{RequestEditor, content_type_label};
use crate::states::AppStore;
use crate::this_build;
use crate::views::json_tree::json_view_switch;
use crate::views::template_hints::{self, HintSource};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest};
use cyberapi_core::send::{self};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Window, div, px, rems,
};
use rust_i18n::t;

/// Wraps `state` in a full-bleed pane that handles `Ctrl + /` (`Cmd + /` on
/// macOS) by toggling line comments (`#` for GraphQL, `//` for JSON/body).
pub(super) fn commentable_editor(state: &Entity<EditorState>) -> gpui_kit::Div {
    let editor = state.clone();
    div()
        .absolute()
        .inset_0()
        .on_action(move |_: &ToggleComment, window, cx| {
            editor.update(cx, |editor, cx| {
                let marker = if editor.language_name().as_ref() == "graphql" {
                    "#"
                } else {
                    "//"
                };
                let text = editor.value().to_string();
                let selected = editor.selected_range();
                let (range, replacement, next_selection) = send::toggle_line_comment(&text, selected, marker);
                editor.set_selected_range(range, cx);
                editor.replace(replacement, window, cx);
                editor.set_selected_range(next_selection, cx);
            });
        })
        .child(Editor::new(state).w_full().h_full().bordered(false))
}

/// The body editor for a content type: JSON and XML (in HTML's grammar)
/// are highlighted (tree-sitter on desktop, syntect on the web). Long
/// lines wrap as the settings say (F14.7).
pub(super) fn body_state(
    request: &HttpRequest,
    hints: &HintSource,
    window: &mut Window,
    cx: &mut Context<RequestEditor>,
) -> Entity<EditorState> {
    let language = match request.content_type {
        ContentType::Json => "json",
        ContentType::Xml => "html",
        _ => "text",
    };
    let text = if request.content_type.is_key_value() || request.content_type == ContentType::Binary {
        String::new()
    } else {
        request.body.clone()
    };
    let wrap = AppStore::global(cx).state().read(cx).prefs().text.wrap;
    cx.new(|cx| {
        let mut body = EditorState::new(window, cx)
            .language(language)
            .line_number(true)
            .soft_wrap(wrap)
            .tab_size(crate::views::json_tab())
            .default_value(text);
        template_hints::complete_in(&mut body, hints);
        body
    })
}

impl RequestEditor {
    /// E1: a WebSocket's message: the text the next send sends, its
    /// templates rendered then, and the button that sends it once open.
    fn render_message(&self, cx: &mut Context<Self>) -> AnyElement {
        let content_type = self.api.read(cx).request().content_type;
        let open = self.api.read(cx).socket_open();
        let muted = cx.theme().muted_foreground;
        let toolbar = h_flex()
            .min_h(px(34.))
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_3()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(
                crate::views::design::compact_button(Button::new("ws-send-message").primary())
                    .icon(gpui_kit::assets::IconName::Send)
                    .label(t!("editor.ws_send_message").to_string())
                    .disabled(!open)
                    .tooltip_with_action(t!("editor.ws_send_message").to_string(), &SendAction, Some(KEY_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
            .when(content_type == ContentType::Json, |this| {
                this.child(
                    crate::views::design::compact_button(Button::new("body-format").ghost())
                        .icon(gpui_kit::assets::IconName::WandSparkles)
                        .label(t!("editor.format").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.format_json(window, cx))),
                )
            })
            .when(!open, |this| {
                this.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .text_color(muted)
                        .child(crate::views::ellipsis_text(t!("editor.ws_message_hint").to_string())),
                )
            });
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(commentable_editor(&self.body)),
            )
            .into_any_element()
    }

    fn render_body_type_button(&self, current: ContentType, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let type_menu = move |menu: gpui_kit::component::menu::PopupMenu,
                              _: &mut Window,
                              _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            ContentType::ALL.iter().fold(menu, |menu, content_type| {
                let (this, content_type) = (this.clone(), *content_type);
                menu.item(
                    PopupMenuItem::new(content_type_label(content_type))
                        .checked(content_type == current)
                        .on_click(move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.set_content_type(content_type, window, cx));
                        }),
                )
            })
        };
        crate::views::design::compact_button(Button::new("body-type").ghost())
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(content_type_label(current))
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .xsmall()
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .dropdown_menu_with_anchor(Anchor::TopLeft, type_menu)
            .into_any_element()
    }

    fn render_json_toolbar_items(&self, toolbar: gpui_kit::Div, cx: &mut Context<Self>) -> gpui_kit::Div {
        let tree = self.body_shows_tree(cx);
        let has_schema = self.active_request_schema(cx).is_some();
        let can_ai_body = self.api.read(cx).editable()
            && AppStore::global(cx)
                .ai_route_for(Some(&self.workspace.read(cx).collection().id), cx)
                .is_some();
        toolbar
            .child(
                crate::views::design::compact_button(Button::new("body-format").ghost())
                    .icon(gpui_kit::assets::IconName::WandSparkles)
                    .label(t!("editor.format").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.format_json(window, cx))),
            )
            .when(has_schema, |this| {
                this.child(
                    crate::views::design::compact_button(Button::new("body-sample").ghost())
                        .icon(gpui_kit::assets::IconName::Braces)
                        .label(t!("editor.generate_sample").to_string())
                        .tooltip(t!("editor.generate_sample_about").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.generate_sample_body(window, cx))),
                )
            })
            .when(can_ai_body, |this| {
                this.child(
                    crate::views::design::compact_button(Button::new("body-ai-sample").ghost())
                        .icon(gpui_kit::assets::IconName::WandSparkles)
                        .label(t!("ai.generate_body").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.open_ai_sample_body(window, cx))),
                )
            })
            .child(json_view_switch(
                "request-json-view",
                tree,
                cx.listener(|this, picks: &Vec<usize>, _, cx| {
                    this.body_as_tree = Some(picks.first().copied() == Some(1));
                    this.sync_body_tree_if_shown(cx);
                    cx.notify();
                }),
            ))
    }

    fn render_graphql_toolbar_items(&self, toolbar: gpui_kit::Div, cx: &mut Context<Self>) -> gpui_kit::Div {
        // The schema the query's fields are offered from: asked for
        // here, and asked again after the endpoint changed.
        let (asking, schema) = {
            let api = self.api.read(cx);
            (api.asking_schema(), api.schema(cx))
        };
        let label = match &schema {
            Some(schema) => crate::i18n::counted("editor.graphql_schema_types", schema.type_count()),
            None => t!("editor.graphql_schema").to_string(),
        };
        toolbar
            .child(
                crate::views::design::compact_button(Button::new("body-format-graphql").ghost())
                    .icon(gpui_kit::assets::IconName::WandSparkles)
                    .label(t!("editor.format").to_string())
                    .tooltip(t!("editor.format_graphql_about").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.format_graphql(window, cx))),
            )
            .child(
                crate::views::design::compact_button(Button::new("body-graphql-schema").ghost())
                    .icon(gpui_kit::assets::IconName::ListTree)
                    .label(label)
                    .loading(asking)
                    .tooltip(match schema {
                        Some(_) => t!("editor.graphql_schema_browse").to_string(),
                        None => t!("editor.graphql_schema_about").to_string(),
                    })
                    // #70: a schema here is browsed, and fetched again from
                    // there; none yet is asked for.
                    .on_click(cx.listener(|this, _, window, cx| match this.api.read(cx).schema(cx) {
                        Some(schema) => {
                            let actions = this.schema_actions(cx);
                            let query = this.graphql.query.clone();
                            schema_browser::open_schema_browser(schema, query, actions, window, cx);
                        }
                        None => this.fetch_schema(window, cx),
                    })),
            )
            .when(this_build::reads_files(), |this| {
                this.child(
                    crate::views::design::compact_button(Button::new("body-graphql-load-sdl").ghost())
                        .icon(gpui_kit::assets::IconName::FileCode)
                        .label(t!("editor.graphql_load_sdl").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.load_graphql_sdl(window, cx))),
                )
            })
    }

    fn render_body_toolbar(&self, current: ContentType, cx: &mut Context<Self>) -> gpui_kit::Div {
        let problem = self
            .json_problem
            .as_ref()
            .map(|why| t!("editor.json_problem", why = why).to_string())
            .or_else(|| {
                self.schema_problem
                    .as_ref()
                    .map(|why| t!("editor.schema_problem", why = why).to_string())
            });
        let toolbar = h_flex()
            .min_h(px(34.))
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_3()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(self.render_body_type_button(current, cx))
            .when(current == ContentType::Json, |this| {
                self.render_json_toolbar_items(this, cx)
            })
            // Before it is sent: where the JSON or its schema (A10) goes wrong.
            .when_some(problem, |this, message| {
                let warning = cx.theme().warning;
                this.child(
                    h_flex()
                        .flex_1()
                        .min_w(rems(6.5))
                        .justify_end()
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .text_color(warning)
                        .child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warning))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .child(crate::views::ellipsis_text(message)),
                        ),
                )
            });
        toolbar.when(current == ContentType::GraphQl, |this| {
            self.render_graphql_toolbar_items(this, cx)
        })
    }

    pub(super) fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let (method, current) = {
            let request = self.api.read(cx).request();
            (request.method, request.content_type)
        };
        if method == HttpMethod::Grpc {
            return self.render_grpc(cx);
        }
        if method == HttpMethod::WebSocket {
            return self.render_message(cx);
        }
        let toolbar = self.render_body_toolbar(current, cx);
        let content: AnyElement = if current == ContentType::GraphQl {
            self.render_graphql(cx)
        } else if current == ContentType::Binary {
            self.render_binary(cx)
        } else if current.is_key_value() {
            div()
                .id("request-form")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .px_2()
                .pb_2()
                .child(self.form.clone())
                .into_any_element()
        } else if current == ContentType::Json && self.body_shows_tree(cx) {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(div().absolute().inset_0().child(self.json_tree.clone()))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(commentable_editor(&self.body))
                .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(content)
            .into_any_element()
    }

    /// R1: file picker card + guessed/overridden `Content-Type` input for a
    /// `ContentType::Binary` request body.
    fn render_binary(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, secondary, radius, foreground) = (
            theme.border,
            theme.muted_foreground,
            theme.secondary,
            theme.radius,
            theme.foreground,
        );
        let body = self.api.read(cx).request().body.clone();
        let trimmed = body.trim();
        let file_info: AnyElement = if trimmed.is_empty() {
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("editor.binary_no_file").to_string())
                .into_any_element()
        } else if trimmed == "file://" {
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("editor.binary_unpicked").to_string())
                .into_any_element()
        } else if let Some((_, name)) = send::page_file(trimmed) {
            h_flex()
                .gap_2()
                .items_center()
                .min_w_0()
                .child(
                    Icon::new(gpui_kit::assets::IconName::Paperclip)
                        .small()
                        .text_color(muted),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .text_color(foreground)
                        .child(crate::views::ellipsis_text(
                            t!("editor.page_file", name = name).to_string(),
                        )),
                )
                .into_any_element()
        } else {
            let name = send::binary_file_name(trimmed).unwrap_or(trimmed).to_string();
            let path = send::binary_display_path(trimmed).unwrap_or(trimmed).to_string();
            v_flex()
                .gap_0p5()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .min_w_0()
                        .child(
                            Icon::new(gpui_kit::assets::IconName::Paperclip)
                                .small()
                                .text_color(muted),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_sm()
                                .font_medium()
                                .child(crate::views::ellipsis_text(name)),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .text_color(muted)
                        .child(crate::views::ellipsis_text(path)),
                )
                .when(this_build::picks_page_files(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("editor.binary_desktop_path").to_string()),
                    )
                })
                .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_3()
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(secondary.opacity(0.3))
                    .child(file_info)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                crate::views::design::compact_button(Button::new("binary-pick").outline())
                                    .icon(Icon::new(gpui_kit::assets::IconName::Paperclip))
                                    .label(t!("editor.choose_file").to_string())
                                    .on_click(cx.listener(|this, _, window, cx| this.pick_binary_file(window, cx))),
                            )
                            .when(!trimmed.is_empty(), |this| {
                                this.child(
                                    crate::views::design::compact_button(Button::new("binary-clear").ghost())
                                        .label(t!("editor.binary_clear").to_string())
                                        .on_click(
                                            cx.listener(|this, _, window, cx| this.clear_binary_file(window, cx)),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_xs().text_color(muted).child("Content-Type"))
                            .child(
                                div()
                                    .w(rems(18.5))
                                    .child(crate::views::design::compact_input(Input::new(
                                        &self.binary_content_type,
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("editor.binary_content_type_hint").to_string()),
                    ),
            )
            .into_any_element()
    }

    /// F1: a scratch request, and — for someone who may edit the project —
    /// the way to put it in the tree.
    pub(super) fn scratch_note(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let editable = self.workspace.read(cx).editable();
        let id = self.api.read(cx).api().clone();
        let name = self
            .workspace
            .read(cx)
            .scratch(&id)
            .map(|scratch| scratch.name.clone())
            .unwrap_or_default();
        let weak = self.workspace.downgrade();
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .min_h(px(28.))
            .py_0p5()
            .px_3()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .child(crate::views::ellipsis_text(t!("workspace.scratch_hint").to_string())),
            )
            .when(editable, |row| {
                row.child(
                    crate::views::design::compact_button(Button::new("save-scratch").ghost())
                        .flex_none()
                        .label(t!("workspace.save_scratch").to_string())
                        .on_click(move |_, window, cx| {
                            move_dialog::open_save_scratch_dialog(weak.clone(), id.clone(), name.clone(), window, cx);
                        }),
                )
            })
    }
}
