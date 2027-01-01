//! Top method/URL/send bar, load-test trigger, and request tab strip rendering.

use super::super::load_dialog;
use super::super::{KEY_CONTEXT, Send as SendAction, method_color};
use super::{EDITOR_SHARES, RequestEditor, RequestEditorEvent, overridden, prefix_choices, uri_placeholder};
use crate::states::AppStore;
use crate::this_build;
use crate::views::open_variables_dialog;
use crate::views::template_hints::{self};
use cyberapi_core::model::{ContentType, HttpMethod, VariableCategory, split_env_prefix};
use cyberapi_core::prefs::RequestTab;
use cyberapi_core::send::form_fields;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px, rems,
};
use rust_i18n::t;

impl RequestEditor {
    /// Leading `{{ENV}}` choices offered in the URL bar's environment picker
    /// (excludes API path parameters so `:param` rows never leak into it).
    pub(super) fn url_prefix_choices(
        &self,
        effective_env: Option<&cyberapi_core::EnvironmentId>,
        cx: &App,
    ) -> Vec<(String, String)> {
        let workspace = self.workspace.read(cx);
        let base_vars = workspace.environments_for(effective_env);
        let mut environments: Vec<(String, String)> = base_vars
            .iter()
            .map(|variable| (variable.name.clone(), variable.value.clone()))
            .collect();
        // D5: folders' variables and session runtime values stand in for the
        // environment's of the same names.
        let api_id = self.api.read(cx).api().clone();
        let runtime_values = workspace.runtime_values();
        for (name, value) in workspace
            .inherited(&api_id)
            .values_over(&base_vars, &[], &runtime_values)
        {
            environments.retain(|(given, _)| *given != name);
            environments.push((name, value));
        }
        environments
    }

    pub(super) fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let col_rems = self.column_slot.width_rems(window, cx);
        let ultra_narrow = col_rems < 18.0;
        let compact_bar = col_rems < 25.0;
        let compact_send = col_rems < 22.0;
        let env_max_w = if ultra_narrow {
            rems(2.0)
        } else if compact_bar {
            rems(4.5)
        } else {
            rems(8.)
        };
        // What the bar shows of the request, not its body (PERF-10).
        let (uri, method, content_type, client_streams) = {
            let api = self.api.read(cx);
            let request = api.request();
            (
                request.uri.clone(),
                request.method,
                request.content_type,
                request.method == HttpMethod::Grpc && api.grpc_body().client_streams(),
            )
        };
        let sending = self.api.read(cx).sending_since();
        let streaming = self.api.read(cx).live().is_some();
        let (env, _) = split_env_prefix(&uri);
        let env = env.map(str::to_string);
        let effective_env = self
            .api
            .read(cx)
            .effective_environment(self.workspace.read(cx))
            .map(|env| &env.id);
        let environments = self.url_prefix_choices(effective_env, cx);
        let api_id = self.api.read(cx).api().clone();
        // What the prefix stands for: the address the request goes to.
        // A prefix nothing enabled stands for is sent as it is written.
        let env_resolved = env.as_ref().map(|name| {
            self.workspace.read(cx).resolve_var(
                name,
                cyberapi_core::template_hints::VarRefKind::EnvPrefix,
                Some(&api_id),
                None,
                effective_env,
            )
        });
        let env_value = env_resolved.as_ref().and_then(|r| r.value.clone());
        let env_tooltip = match (&env, &env_resolved) {
            (Some(_), Some(resolved)) if resolved.value.is_some() => template_hints::format_env_tooltip(resolved),
            (Some(name), _) => t!("editor.environment_missing", name = name).to_string(),
            (None, _) => t!("editor.base_url").to_string(),
        };
        // UI-9: when the address bar references `{{ENV}}`, `{{var}}`, or `:param`,
        // hovering over the URI input previews the resolved URL and variable layers.
        let uri_tooltip = (!self.uri_hints.read(cx).is_open())
            .then(|| {
                let full_uri = self.current_full_uri(cx);
                let var_preview = self.hints.preview_uri_tooltip(&full_uri, cx);
                (env.is_some() || var_preview.is_some()).then(|| {
                    let request = self.api.read(cx).request();
                    let resolved_uri = if full_uri == request.uri {
                        self.workspace
                            .read(cx)
                            .resolved_uri_for(&api_id, request, effective_env)
                    } else {
                        let mut draft = request.clone();
                        draft.uri = full_uri;
                        self.workspace.read(cx).resolved_uri_for(&api_id, &draft, effective_env)
                    };
                    let mut lines = vec![t!("hints.resolved_uri", uri = resolved_uri).to_string()];
                    if let Some(vars) = var_preview {
                        lines.push(vars);
                    }
                    lines.join("\n")
                })
            })
            .flatten();
        let this = cx.entity().downgrade();
        let paste = this.clone();
        let method_menu = {
            let this = this.clone();
            let current = method;
            move |menu: gpui_kit::component::menu::PopupMenu,
                  _: &mut Window,
                  _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
                HttpMethod::EDITABLE.iter().fold(menu, |menu, method| {
                    let (this, method) = (this.clone(), *method);
                    // Each in the colour the tree gives it.
                    let item = PopupMenuItem::element(move |_, cx| {
                        div()
                            .w(px(64.))
                            .text_xs()
                            .font_bold()
                            .text_color(method_color(method, cx))
                            .child(method.as_str())
                    })
                    .accessibility_label(method.as_str());
                    menu.item(item.checked(method == current).on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.api.update(cx, |api, cx| api.set_method(method, cx));
                            this.uri.update(cx, |input, cx| {
                                input.set_placeholder(uri_placeholder(method), window, cx)
                            });
                        });
                    }))
                })
            }
        };
        let env_menu = {
            let this = this.clone();
            let env_now = env.clone();
            move |menu: gpui_kit::component::menu::PopupMenu,
                  _: &mut Window,
                  _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
                let clear = this.clone();
                let menu = menu.item(PopupMenuItem::new(t!("editor.no_environment").to_string()).on_click(
                    move |_, _, cx| {
                        let _ = clear.update(cx, |this, cx| this.set_environment(None, cx));
                    },
                ));
                let listed = prefix_choices(&environments);
                let menu = if listed.is_empty() {
                    menu.separator()
                        .item(PopupMenuItem::new(t!("editor.no_environments").to_string()).disabled(true))
                } else {
                    menu.separator()
                };
                let manage = this.clone();
                listed
                    .into_iter()
                    .fold(menu, |menu, (name, value)| {
                        let (this, chosen) = (this.clone(), name.clone());
                        let (label, address) = (name.clone(), value.clone());
                        let a11y_label = if value.is_empty() {
                            name.clone()
                        } else {
                            format!("{name} {value}")
                        };
                        // The name, and the address it stands for in grey.
                        let item = PopupMenuItem::element(move |_, cx| {
                            h_flex()
                                .gap_3()
                                .max_w(px(420.))
                                .child(div().flex_none().child(label.clone()))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(address.clone()),
                                )
                        })
                        .accessibility_label(a11y_label);
                        menu.item(item.checked(env_now.as_ref() == Some(name)).on_click(move |_, _, cx| {
                            let chosen = chosen.clone();
                            let _ = this.update(cx, |this, cx| this.set_environment(Some(chosen), cx));
                        }))
                    })
                    .separator()
                    // F4.4: the dialog the variables are kept in.
                    .item(
                        PopupMenuItem::new(t!("editor.manage_environments").to_string()).on_click(
                            move |_, window, cx| {
                                let Some(this) = manage.upgrade() else { return };
                                let workspace = this.read(cx).workspace.clone();
                                open_variables_dialog(&workspace, VariableCategory::Environment, window, cx);
                            },
                        ),
                    )
            }
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let hairline = crate::views::design::subtle_hairline(cx);
        let method_color = method_color(method, cx);
        let env_color = if env_value.is_some() { theme.info } else { theme.warning };
        // F4.1–F4.4: the method, the environment and the URI read as one
        // address, the way a browser's bar does.
        let address = h_flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .overflow_hidden()
            .min_h(px(32.))
            .h(rems(2.28))
            .items_center()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.input)
            .bg(theme.background)
            .child(
                Button::new("request-method")
                    .ghost()
                    .small()
                    .compact()
                    .min_h(px(26.))
                    .when(!compact_bar, |btn| btn.px_2())
                    .flex_none()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            // As wide as OPTIONS for every method: the
                            // address after it stays put from one API
                            // to the next.
                            .child(
                                div()
                                    .when(!compact_bar, |el| el.w(rems(3.5)))
                                    .text_xs()
                                    .font_bold()
                                    .text_color(method_color)
                                    .child(method.as_str()),
                            )
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted)),
                    )
                    .dropdown_menu_with_anchor(Anchor::TopLeft, method_menu),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(hairline))
            .child(
                Button::new("request-env")
                    .ghost()
                    .small()
                    .compact()
                    .min_h(px(24.))
                    .flex_none()
                    .ml_1()
                    .child(match &env {
                        // The whole name; a long one is cut, and the
                        // tooltip and the menu still give it all.
                        // UI-3: a small chevron beside the name shows at a
                        // glance that the environment prefix is a picker.
                        Some(name) => h_flex()
                            .gap_1()
                            .items_center()
                            .px_1p5()
                            .rounded(theme.radius)
                            .bg(env_color.opacity(0.14))
                            .text_color(env_color)
                            .text_xs()
                            .font_medium()
                            .child(
                                div()
                                    .max_w(env_max_w)
                                    .overflow_hidden()
                                    .child(crate::views::ellipsis_text(name.clone())),
                            )
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(env_color)),
                        None => h_flex()
                            .gap_1()
                            .items_center()
                            .text_xs()
                            .text_color(muted)
                            .child(if compact_bar {
                                div()
                                    .max_w(env_max_w)
                                    .overflow_hidden()
                                    .child(crate::views::ellipsis_text(t!("editor.base_url").to_string()))
                                    .into_any_element()
                            } else {
                                div().child(t!("editor.base_url").to_string()).into_any_element()
                            })
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted)),
                    })
                    .tooltip(env_tooltip)
                    .dropdown_menu_with_anchor(Anchor::TopLeft, env_menu),
            )
            .child(
                div()
                    .id("request-uri")
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w(if ultra_narrow {
                        rems(1.0)
                    } else if compact_bar {
                        rems(3.5)
                    } else {
                        rems(0.)
                    })
                    .overflow_hidden()
                    .when_some(uri_tooltip, |el, tip| {
                        el.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                        })
                    })
                    .child(template_hints::InputHints::render_around(
                        &self.uri_hints,
                        Input::new(&self.uri)
                            .small()
                            .appearance(false)
                            .on_paste(move |clipboard, window, cx| {
                                // A pasted cURL command fills the request in rather
                                // than landing in the field. A pasted URL lands,
                                // and its query then goes to the list (#50).
                                let Some(text) = clipboard.text() else { return false };
                                paste
                                    .update(cx, |this, cx| {
                                        if this.fill_from_curl(&text, window, cx) {
                                            return true;
                                        }
                                        if text.contains('?') {
                                            cx.defer_in(window, |this, window, cx| {
                                                if !this.query_in_url {
                                                    this.take_query(window, cx);
                                                }
                                                this.save_uri(cx);
                                            });
                                        }
                                        false
                                    })
                                    .unwrap_or(false)
                            }),
                        cx,
                    )),
            )
            // Send sits in the bar, not in `Input::suffix`. The field is 24px
            // tall once its own padding is in, and suffix is for an icon.
            .child(
                match sending {
                    // E1: a WebSocket connects, and is closed or given up.
                    _ if method == HttpMethod::WebSocket => self.socket_button(sending, compact_send, cx),
                    // E2: a method that streams from the client connects.
                    _ if client_streams => self.grpc_call_button(sending, compact_send, cx),
                    // E3: a GraphQL API written at a WebSocket address subscribes.
                    None if content_type == ContentType::GraphQl
                        && cyberapi_core::graphql_ws::written_as_socket(&uri) =>
                    {
                        self.graphql_subscribe_button(compact_send, cx)
                    }
                    // An event stream coming is stopped, and kept.
                    Some(started) => Button::new("request-send")
                        .danger()
                        .small()
                        .flex_none()
                        .label(format!(
                            "{} {}",
                            if streaming {
                                t!("editor.stop_stream")
                            } else {
                                t!("editor.cancel_send")
                            },
                            super::super::waited(started, streaming)
                        ))
                        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    None => Button::new("request-send")
                        .primary()
                        .small()
                        .flex_none()
                        .icon(gpui_kit::assets::IconName::Send)
                        .when(!compact_send, |btn| btn.label(t!("editor.send").to_string()))
                        .tooltip_with_action(t!("editor.send").to_string(), &SendAction, Some(KEY_CONTEXT))
                        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                }
                .min_h(px(26.))
                .when(!compact_send, |btn| btn.px_2p5())
                .flex_none()
                .mr(px(3.)),
            );
        let can_load = this_build::load_tests()
            && method != HttpMethod::WebSocket
            && !client_streams
            && !(content_type == ContentType::GraphQl && cyberapi_core::graphql_ws::written_as_socket(&uri));
        h_flex()
            .min_h(px(44.))
            .when(compact_bar, |bar| bar.px_2().gap_1())
            .when(!compact_bar, |bar| bar.px_3().gap_1p5())
            .items_center()
            .border_b_1()
            .border_color(hairline)
            .child(address)
            .when_some(
                super::super::status_tags_bar::render_request_status_control(
                    &self.api,
                    self.api.read(cx).editable(),
                    ultra_narrow,
                    cx,
                ),
                |bar, control| bar.child(control),
            )
            .when(can_load, |bar| {
                bar.child(
                    Button::new("request-load-test")
                        .ghost()
                        .small()
                        .when(!compact_bar, |btn| btn.min_w(px(28.)).min_h(px(28.)))
                        .flex_none()
                        .icon(gpui_kit::assets::IconName::Gauge)
                        .tooltip(t!("load.menu").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.open_load_test(window, cx))),
                )
            })
    }

    /// A7 / R6: opens the load test dialog for the active tab after flushing
    /// unsaved editor changes so the test reflects the current request.
    fn open_load_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush(cx);
        let id = self.api.read(cx).api().clone();
        let name = {
            let workspace = self.workspace.read(cx);
            workspace
                .tree()
                .get(&id)
                .map(|node| node.name().to_string())
                .or_else(|| {
                    workspace
                        .tabs()
                        .into_iter()
                        .find(|tab| tab.id == id)
                        .map(|tab| tab.name)
                })
                .unwrap_or_default()
        };
        load_dialog::open_load_dialog(self.workspace.clone(), id, name, window, cx);
    }

    /// Whether the active request shows the server-only Comments tab (#11):
    /// enabled only for synced APIs inside a shared server project when a
    /// comments store is active (excludes local projects, scratches, and
    /// local-only APIs).
    pub(in crate::views::workspace) fn shows_comments_tab(&self, cx: &App) -> bool {
        let Some(store) = cx.try_global::<AppStore>() else {
            return false;
        };
        if store.comments(cx).is_none() || self.api.read(cx).is_scratch() {
            return false;
        }
        let api_id = self.api.read(cx).api();
        let ws = self.workspace.read(cx);
        ws.is_server_copy() && !ws.local_members().contains(api_id)
    }

    /// Returns the tabs shown in the tab bar for the current request and
    /// `query_in_url` setting (R5: hides `RequestTab::Query` when `query_in_url`
    /// is enabled and the URL has no `:param`/`{param}` path parameters).
    pub(in crate::views::workspace) fn visible_tabs(&self, cx: &App) -> Vec<RequestTab> {
        let request = self.api.read(cx).request();
        let has_path = !cyberapi_core::model::path_param_names(&self.current_full_uri(cx)).is_empty();
        let show_comments = self.shows_comments_tab(cx);
        RequestTab::for_request(request)
            .iter()
            .copied()
            .filter(|tab| {
                !(*tab == RequestTab::Query && self.query_in_url && !has_path)
                    && !(*tab == RequestTab::Comments && !show_comments)
            })
            .collect()
    }

    /// Resolves `tab` to a visible fallback when `RequestTab::Query` is hidden
    /// in `query_in_url` mode or `RequestTab::Comments` is hidden for
    /// non-server/local-only/scratch APIs, picking the first tab that
    /// [`Self::visible_tabs`] actually displays.
    pub(in crate::views::workspace) fn effective_tab(&self, tab: RequestTab, cx: &App) -> RequestTab {
        let request = self.api.read(cx).request();
        let has_path = !cyberapi_core::model::path_param_names(&self.current_full_uri(cx)).is_empty();
        let hidden_query = self.query_in_url && !has_path && tab == RequestTab::Query;
        let hidden_comments = tab == RequestTab::Comments && !self.shows_comments_tab(cx);
        if hidden_query || hidden_comments {
            let skip_blank_get_body = request.method == HttpMethod::Get
                && request.content_type != ContentType::GraphQl
                && cyberapi_core::send::body_is_blank(request);
            self.visible_tabs(cx)
                .into_iter()
                .find(|candidate| !(skip_blank_get_body && *candidate == RequestTab::Body))
                .unwrap_or(RequestTab::Headers)
        } else {
            tab
        }
    }

    pub(super) fn render_tabs(&self, tab: RequestTab, cx: &mut Context<Self>) -> impl IntoElement {
        // Read where it is: a clone of the request in each frame copied its
        // body and examples (PERF-10).
        let request = self.api.read(cx).request();
        let tabs = self.visible_tabs(cx);
        let path_count = cyberapi_core::model::path_param_names(&self.current_full_uri(cx)).len();
        // F4.13: how many entries are sent. A `//` line stays in the list and
        // is not counted (#43).
        let count = |list: &[cyberapi_core::model::KvParam]| list.iter().filter(|row| row.enabled).count();
        // A gRPC call's body is its message, its headers the metadata.
        let grpc = request.method == HttpMethod::Grpc;
        let query_in_url = self.query_in_url;
        let api_id = self.api.read(cx).api();
        let comment_count = self.workspace.read(cx).comment_count(api_id) as usize;
        let label = |tab: &RequestTab| {
            let (name, count) = match tab {
                RequestTab::Body if grpc || request.method == HttpMethod::WebSocket => (t!("editor.grpc_message"), 0),
                RequestTab::Headers if grpc => (t!("editor.grpc_metadata"), count(&request.headers)),
                RequestTab::Body => (
                    t!("editor.body"),
                    if request.content_type.is_key_value() {
                        count(&form_fields(&request.body))
                    } else if request.method == HttpMethod::Get
                        && request.content_type != ContentType::GraphQl
                        && !cyberapi_core::send::body_is_blank(request)
                    {
                        1
                    } else {
                        0
                    },
                ),
                RequestTab::Query => (
                    t!("editor.query"),
                    if query_in_url {
                        path_count
                    } else {
                        count(&request.query) + path_count
                    },
                ),
                RequestTab::Headers => (t!("editor.headers"), count(&request.headers)),
                // #66 / #85: one when it signs in itself and has credentials filled in.
                RequestTab::Auth => (t!("editor.auth"), usize::from(request.auth.has_credentials())),
                // A5: count non-empty pre/post scripts on this request.
                RequestTab::Scripts => (
                    t!("editor.scripts"),
                    usize::from(!request.pre_request_script.trim().is_empty())
                        + usize::from(!request.post_response_script.trim().is_empty()),
                ),
                // A1 / #80: how many are on and have their expected value filled in.
                RequestTab::Assertions => (
                    t!("editor.assertions"),
                    request
                        .assertions
                        .iter()
                        .filter(|assertion| assertion.is_active())
                        .count(),
                ),
                // #71: how many it sets of its own.
                RequestTab::Settings => (t!("editor.settings"), overridden(&request.settings)),
                // F3: how many examples it keeps.
                RequestTab::Docs => (t!("editor.docs"), request.examples.len()),
                // #11: per-API comments count.
                RequestTab::Comments => (t!("comments.tab"), comment_count),
            };
            if count > 0 {
                format!("{name} ({count})")
            } else {
                name.to_string()
            }
        };
        let labels: Vec<String> = tabs.iter().map(label).collect();
        let (workspace, api) = (self.workspace.downgrade(), self.api.clone());
        let owned: Vec<RequestTab> = tabs.to_vec();
        // F4.14: the column at 30%, 50% or 70% of what the tree leaves. One
        // button saying the share it is at, the presets in its menu: the
        // tabs beside it keep the room.
        let share = AppStore::global(cx).state().read(cx).prefs().columns.editor_ratio;
        let percent = |share: f32| format!("{:.0}%", share * 100.);
        let editor = cx.entity().downgrade();
        let share_menu = move |menu: gpui_kit::component::menu::PopupMenu,
                               _: &mut Window,
                               _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            EDITOR_SHARES.iter().fold(menu, |menu, preset| {
                let (editor, preset) = (editor.clone(), *preset);
                menu.item(
                    PopupMenuItem::new(percent(preset))
                        .checked((share - preset).abs() < 0.01)
                        .on_click(move |_, _, cx| {
                            let _ = editor.update(cx, |_, cx| cx.emit(RequestEditorEvent::EditorShare(preset)));
                        }),
                )
            })
        };
        let muted = cx.theme().muted_foreground;
        let presets = Button::new("editor-share")
            .ghost()
            .small()
            .compact()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(muted)
                    .child(percent(share))
                    .child(Icon::new(IconName::ChevronDown).xsmall()),
            )
            .tooltip(t!("editor.share_tooltip", share = percent(share)).to_string())
            .dropdown_menu_with_anchor(Anchor::TopRight, share_menu);
        TabBar::new("request-tabs")
            .underline()
            .small()
            .menu(true)
            .px_2()
            .selected_index(tabs.iter().position(|t| *t == tab).unwrap_or(0))
            .children(labels.into_iter().map(|label| Tab::new().label(label)))
            .suffix(
                h_flex()
                    .flex_none()
                    .items_center()
                    .ml_1()
                    .child(
                        div()
                            .w(px(1.))
                            .h(rems(0.85))
                            .mr_1()
                            .bg(crate::views::design::subtle_hairline(cx)),
                    )
                    .child(presets),
            )
            .on_click(move |index, _, cx| {
                if let Some(tab) = owned.get(*index) {
                    let _ = workspace.update(cx, |workspace, cx| workspace.set_tab(&api, *tab, cx));
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::WorkspaceState;
    use cyberapi_core::model::HttpRequest;
    use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
    use cyberapi_core::template::NoFiles;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Render, TestAppContext, size};
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct SplitHost {
        cols: Entity<ResizableState>,
        editor: Entity<RequestEditor>,
    }

    impl Render for SplitHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            h_resizable("test-split")
                .with_state(&self.cols)
                .child(resizable_panel().size(px(240.)).child(self.editor.clone()))
                .child(resizable_panel().child(div()))
        }
    }

    #[gpui_kit::test]
    async fn ultra_narrow_240px_18px_keeps_send_button_inside_address_bar(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = MemoryStore::new();
        let storage = store.storage();
        cx.update(|cx| {
            AppStore::init(
                storage.clone(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
        });
        let collection = pollster::block_on(storage.collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let inserted =
            pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "orders".into())).expect("api");
        let api_id = inserted.item.id;
        pollster::block_on(storage.tree().save_request(
            collection.id.clone(),
            api_id.clone(),
            HttpRequest {
                method: HttpMethod::Get,
                uri: "{{api_host}}/orders".into(),
                ..Default::default()
            },
        ))
        .expect("save");
        let sender = Sender {
            storage,
            engine: Arc::new(NoEngine),
            files: Arc::new(NoFiles("none")),
            env: Arc::new(cyberapi_core::template::NoEnv("none")),
            op: Arc::new(cyberapi_core::template::NoOp("none")),
            user_agent: "CyberAPI/test".into(),
            timeouts: Timeouts::default(),
            sending: SendPrefs::default(),
            inherited: Default::default(),
            environment: None,
            tokens: Default::default(),
            secrets: Default::default(),
            runtime: Vec::new(),
            cookie_scope: Default::default(),
            scripts: Default::default(),
        };
        let workspace = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
        cx.run_until_parked();
        workspace.update(cx, |ws, cx| ws.select(&api_id, cx));
        cx.run_until_parked();
        let api = workspace.read_with(cx, |ws, _| ws.api().expect("api").clone());

        let window: AnyWindowHandle = cx
            .open_window(size(px(480.), px(400.)), |window, cx| {
                window.set_rem_size(px(18.));
                let cols = cx.new(|_| ResizableState::default());
                let editor = cx.new(|cx| {
                    let mut ed = RequestEditor::new(workspace.clone(), api.clone(), window, cx);
                    ed.set_column_slot(
                        crate::views::workspace::column_slot::ColumnSlot::workspace(cols.clone(), 0),
                        cx,
                    );
                    ed
                });
                Root::new(cx.new(|_| SplitHost { cols, editor }), window, cx)
            })
            .into();
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let send = window.find("request-send").bounds();
            assert!(send.size.width > px(0.), "send button hidden: {send:?}");
            assert!(send.right() <= px(240.), "send button clipped right of 240px: {send:?}");
        })
        .expect("window");
    }
}
