//! The selected API's response (M7): status, time and size, the body, the
//! headers and cookies, where the time went, and the history.

pub(crate) use history::HistoryRow;

mod body;
mod headers;
mod history;
mod info;
mod media;
mod search_filter;
mod summary;
mod tabs;
#[cfg(test)]
mod tests;

use super::event_stream::EventStream;
use super::{KEY_CONTEXT, Send as SendAction};
use crate::json_view_local::JsonView;
use crate::states::{ApiState, AppStore, WorkspaceState};
use crate::views::json_tree::JsonTree;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::response::HttpResponse;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Image, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, Styled as _, Subscription, Task, Window, div,
};
use rust_i18n::t;
use search_filter::Found;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponseTab {
    Body,
    Headers,
    Cookies,
    Info,
    /// The whole exchange as `curl -v` prints it (#51).
    Wire,
    /// A5: `console.*` logs captured during pre/post scripts.
    Console,
}

const TABS: [ResponseTab; 6] = [
    ResponseTab::Body,
    ResponseTab::Headers,
    ResponseTab::Cookies,
    ResponseTab::Info,
    ResponseTab::Wire,
    ResponseTab::Console,
];
/// A gRPC call's: no cookies, metadata for headers (#73).
const GRPC_TABS: [ResponseTab; 5] = [
    ResponseTab::Body,
    ResponseTab::Headers,
    ResponseTab::Info,
    ResponseTab::Wire,
    ResponseTab::Console,
];

fn tabs_of(response: &HttpResponse) -> &'static [ResponseTab] {
    if response.request.method == HttpMethod::Grpc {
        &GRPC_TABS
    } else {
        &TABS
    }
}

pub struct ResponsePanel {
    api: Entity<ApiState>,
    /// Keeps each API's response filter.
    workspace: Entity<WorkspaceState>,
    focus: FocusHandle,
    /// #63: the JSONPath a JSON body is narrowed by, in Pretty and Tree.
    filter: Entity<InputState>,
    /// The filter's field shows: opened, or a filter kept for this API.
    filtering: bool,
    /// #63: the field that finds text in `body` or `wire`. Driven here rather
    /// than through the kit's search overlay, whose `anchor_offset` check
    /// re-selects the query after the first character typed.
    search: Entity<InputState>,
    /// Whether the find bar is open.
    searching: bool,
    /// Whether the find bar matches without regard to case.
    search_case_insensitive: bool,
    /// F14: narrows headers, cookies, and sent headers by name or value.
    header_filter: Entity<InputState>,
    /// #58: the sent request's secrets show unmasked.
    reveal: bool,
    found: Option<Found>,
    _finding: Option<Task<()>>,
    /// The path whose matches the editor holds; `None` for the whole body.
    shown_filter: Option<String>,
    /// The body as text, read only, for selecting and searching.
    body: Entity<EditorState>,
    /// #51: the whole exchange as text, read only.
    wire: Entity<EditorState>,
    /// The response the wire editor holds, its body byte length, whether its secrets showed, and
    /// how many bytes of the exchange it holds.
    wire_of: Option<(String, usize, bool, usize)>,
    /// The wire editor holds only the exchange's start.
    wire_clipped: bool,
    /// Which response the body editor holds, and its body byte length (to detect unparked bodies).
    shown: Option<String>,
    shown_len: usize,
    /// The editor holds that response's JSON indented (the pretty view), not
    /// as it came.
    shown_pretty: bool,
    /// The JSON body is drawn as a tree, leaving the hidden text editor empty.
    shown_tree: bool,
    /// The editor holds only the start of the body: this much of it
    /// (the settings' display limit of text, `HEX_LIMIT` of bytes).
    clipped: Option<usize>,
    /// How many bytes of a text body, and of the wire view, the editors
    /// hold. From the settings (`SendPrefs::display_limit`).
    display_limit: usize,
    /// The editor holds bytes as hex, whose lines never wrap.
    hex: bool,
    /// The shown body as an image to draw, made once for each response.
    image: Option<Arc<Image>>,
    /// The image is drawn at this scale of its own size; `None` fits it to
    /// the panel, never larger than it is.
    zoom: Option<f32>,
    /// The image's bytes (an SVG's text) are shown in place of it.
    image_raw: bool,
    /// Where the scaled image is scrolled to.
    image_scroll: ScrollHandle,
    /// The longest line of what the editor holds, when too long to wrap
    /// (`WRAP_LINE_LIMIT`): that editor scrolls sideways, said in a note.
    long_line: Option<usize>,
    tab: ResponseTab,
    /// The body as a tree, when this response's JSON is shown that way.
    json_tree: Entity<JsonTree>,
    /// The response the tree was last given, its body length, and the filter it was given
    /// through.
    tree_of: Option<(String, usize, Option<String>)>,
    /// The view picked on the panel per response ID; responses without an
    /// entry open in the saved default (`JsonView::Pretty` by default, R4).
    body_views: std::collections::HashMap<String, JsonView>,
    /// Whether the body wraps long lines (F14.7).
    wrap: bool,
    /// An event stream's events: the shown response's, or the live one's.
    events: Entity<EventStream>,
    /// The event stream shown as it came rather than as events, bound to
    /// one response.
    stream_raw: Option<String>,
    /// A5: script console log panel.
    console: Entity<super::console_panel::ConsolePanel>,
    column_slot: super::column_slot::ColumnSlot,
    _subscriptions: Vec<Subscription>,
}

impl ResponsePanel {
    pub fn new(
        workspace: Entity<WorkspaceState>,
        api: Entity<ApiState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = AppStore::global(cx).state().clone();
        let kept = workspace.read(cx).response_filter(api.read(cx).api()).to_string();
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("response.filter_placeholder").to_string())
                .clean_on_escape()
                .default_value(kept.clone())
        });
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("response.search_placeholder").to_string()));
        let header_filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("response.filter_headers").to_string())
                .clean_on_escape()
        });
        let wrap = app.read(cx).prefs().text.wrap;
        let display_limit = app.read(cx).prefs().sending.display_limit();
        let body = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .tab_size(crate::views::json_tab())
                .soft_wrap(wrap)
                .searchable(false)
        });
        let wire = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("text")
                .line_number(false)
                .soft_wrap(wrap)
                .searchable(false)
        });
        let subscriptions = Self::build_subscriptions(&api, &filter, &search, &header_filter, &app, window, cx);
        let json_tree = {
            let api = api.clone();
            cx.new(|cx| JsonTree::new(cx).for_response(api))
        };
        let events = {
            let api = api.clone();
            cx.new(|cx| EventStream::new(api, cx))
        };
        let console = {
            let api = api.clone();
            cx.new(|cx| super::console_panel::ConsolePanel::new(api, cx))
        };
        let mut panel = Self {
            api,
            workspace,
            focus: cx.focus_handle(),
            filter,
            filtering: !kept.is_empty(),
            search,
            searching: false,
            search_case_insensitive: true,
            header_filter,
            reveal: false,
            found: None,
            _finding: None,
            shown_filter: None,
            body,
            wire,
            wire_of: None,
            wire_clipped: false,
            shown: None,
            shown_len: 0,
            shown_pretty: false,
            shown_tree: false,
            clipped: None,
            display_limit,
            hex: false,
            image: None,
            zoom: None,
            image_raw: false,
            image_scroll: ScrollHandle::new(),
            long_line: None,
            tab: ResponseTab::Body,
            json_tree,
            tree_of: None,
            body_views: std::collections::HashMap::new(),
            wrap,
            events,
            stream_raw: None,
            console,
            column_slot: super::column_slot::ColumnSlot::default(),
            _subscriptions: subscriptions,
        };
        panel.sync(window, cx);
        panel
    }

    fn build_subscriptions(
        api: &Entity<ApiState>,
        filter: &Entity<InputState>,
        search: &Entity<InputState>,
        header_filter: &Entity<InputState>,
        app: &Entity<crate::states::AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        vec![
            cx.observe_in(api, window, |this, _, window, cx| this.sync(window, cx)),
            cx.subscribe_in(filter, window, |this, filter, event, window, cx| {
                if let InputEvent::Change = event {
                    let text = filter.read(cx).value().to_string();
                    let api = this.api.read(cx).api().clone();
                    this.workspace
                        .update(cx, |workspace, cx| workspace.set_response_filter(&api, &text, cx));
                    this.sync(window, cx);
                }
            }),
            cx.subscribe_in(search, window, |this, _, event, _, cx| match event {
                InputEvent::Change => {
                    this.apply_search(true, cx);
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    this.step_search(!shift, cx);
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(header_filter, window, |_, _, event, _, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.observe_in(app, window, |this, app, window, cx| {
                let wrap = app.read(cx).prefs().text.wrap;
                if wrap != this.wrap {
                    this.wrap = wrap;
                    let wraps = wrap && this.long_line.is_none() && !this.hex;
                    this.body.update(cx, |body, cx| body.set_soft_wrap(wraps, window, cx));
                    // Set again, wrapped as it now says.
                    this.wire_of = None;
                }
                // A new default view may want the body in the other form.
                this.sync(window, cx);
                this.sync_response_tree(cx);
                cx.notify();
            }),
        ]
    }

    pub(super) fn set_column_slot(&mut self, slot: super::column_slot::ColumnSlot, cx: &mut Context<Self>) {
        if let Some(columns) = slot.entity() {
            self._subscriptions.push(cx.observe(columns, |_, _, cx| cx.notify()));
        }
        self.column_slot = slot;
    }

    /// The body editor's text. Tests read it to see which response the panel shows.
    #[cfg(test)]
    pub(super) fn shown_body(&self, cx: &App) -> String {
        self.body.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub(super) fn focus_body(&self, window: &mut Window, cx: &mut App) {
        self.body.update(cx, |body, cx| body.focus(window, cx));
    }

    #[cfg(test)]
    pub(super) fn search_query(&self, cx: &App) -> String {
        self.search.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub(super) fn search_matches(&self, cx: &App) -> usize {
        self.body.read(cx).search_session().matcher.len()
    }

    fn pre_error_explain_action(
        &self,
        failure: &cyberapi_service::PreScriptFailure,
        cx: &App,
    ) -> Option<super::console_panel::OpenConsoleAction> {
        let cid = &self.workspace.read(cx).collection().id;
        AppStore::global(cx).ai_route_for(Some(cid), cx)?;
        let (ws, api, failure) = (self.workspace.clone(), self.api.clone(), failure.clone());
        Some((
            "pre-error-ai-explain",
            Box::new(move |window, cx| {
                super::ai_actions::open_explain_error(ws.clone(), api.clone(), None, Some(failure.clone()), window, cx);
            }),
        ))
    }

    /// The tab shown: Body when the one picked is not one this response has.
    fn tab_for(&self, response: &HttpResponse) -> ResponseTab {
        if tabs_of(response).contains(&self.tab) {
            self.tab
        } else {
            ResponseTab::Body
        }
    }

    /// #58: shows or masks the sent headers that read like secrets, in
    /// Details and on the wire alike.
    fn reveal_button(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        let (icon, label) = if self.reveal {
            (IconName::EyeOff, t!("response.hide_secrets"))
        } else {
            (IconName::Eye, t!("response.show_secrets"))
        };
        crate::views::design::compact_button(Button::new(id).ghost())
            .icon(icon)
            .label(label.to_string())
            .on_click(cx.listener(|this, _, _, cx| {
                this.reveal = !this.reveal;
                cx.notify();
            }))
    }

    fn render_empty_state(&self, window: &Window, cx: &App) -> AnyElement {
        // The shortcut as this platform writes it: ⌘↵, Ctrl+Enter.
        let shortcut = Kbd::binding_for_action(&SendAction, Some(KEY_CONTEXT), window);
        let is_ws = self.api.read(cx).request().method == HttpMethod::WebSocket;
        let (icon, description, action_label) = if is_ws {
            (
                gpui_kit::assets::IconName::Plug,
                t!("response.ws_empty_description"),
                t!("editor.ws_connect"),
            )
        } else {
            (
                gpui_kit::assets::IconName::Send,
                t!("response.empty_description"),
                t!("editor.send"),
            )
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .flex_1()
            .justify_center()
            .items_center()
            .child(
                Empty::new()
                    .header(
                        EmptyHeader::new()
                            .media(
                                EmptyMedia::new()
                                    .with_variant(EmptyMediaVariant::Icon)
                                    .child(Icon::new(icon)),
                            )
                            .title(EmptyTitle::new().child(t!("response.empty_title").to_string()))
                            .description(EmptyDescription::new().child(description.to_string())),
                    )
                    .when_some(shortcut, |empty, shortcut| {
                        empty.content(
                            EmptyContent::new().child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(shortcut)
                                    .child(action_label.to_string()),
                            ),
                        )
                    }),
            )
            .into_any_element()
    }
}

fn copy(text: String, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    window.push_notification(Notification::success(t!("common.copied").to_string()), cx);
}

/// F7.4: a body the app cannot draw, which something outside it can.
fn viewed_outside(text: String, cx: &mut Context<ResponsePanel>) -> AnyElement {
    let view = Button::new("response-view")
        .outline()
        .small()
        .label(t!("response.view_outside").to_string())
        .on_click(cx.listener(|this, _, _, cx| {
            this.api.update(cx, |api, cx| api.view_body(cx));
        }));
    note(text, vec![view, save_button(cx)], cx)
}

/// Saves the body whole (F7.5).
fn save_button(cx: &mut Context<ResponsePanel>) -> Button {
    Button::new("response-save")
        .outline()
        .small()
        .label(t!("response.save_body").to_string())
        .on_click(cx.listener(|this, _, _, cx| {
            this.api.update(cx, |api, cx| api.save_body(cx));
        }))
}

/// Whether a response's body shows as events: a stream's, whole.
fn shows_events(response: &HttpResponse) -> bool {
    response.error.is_none()
        && response.body_omitted.is_none()
        && response.body_file.is_none()
        && response.notice.is_none()
        && response.is_stream()
}

fn note(text: String, buttons: Vec<Button>, cx: &mut Context<ResponsePanel>) -> AnyElement {
    h_flex()
        .p_3()
        .gap_3()
        .items_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(div().flex_1().min_w_0().child(text))
        .children(buttons)
        .into_any_element()
}

impl Render for ResponsePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let response = self.api.read(cx).shown_response().cloned();
        let sending = self.api.read(cx).sending_since().is_some();
        if let Some(response) = &response
            && self.tab_for(response) == ResponseTab::Wire
        {
            self.sync_wire(response, window, cx);
        }
        let summary = self.render_summary(response.as_deref(), window, cx);
        let live = self.api.read(cx).live().is_some();
        let pre_script_failure = self.api.read(cx).pre_script_failure().cloned();
        let content: AnyElement = match &response {
            // An event stream as it comes.
            _ if live => self.events.clone().into_any_element(),
            Some(response) => {
                let content = match self.tab_for(response) {
                    ResponseTab::Body => self.render_cut_body(response, cx),
                    ResponseTab::Headers => self.render_headers(
                        "response-headers",
                        response
                            .display_headers()
                            .into_iter()
                            .map(|(name, values)| (name, values.join("\n")))
                            .collect(),
                        t!("response.no_headers").to_string(),
                        cx,
                    ),
                    ResponseTab::Cookies => self.render_headers(
                        "response-cookies",
                        response.cookies(),
                        t!("response.no_cookies").to_string(),
                        cx,
                    ),
                    ResponseTab::Info => self.render_info(response, cx),
                    ResponseTab::Wire => self.render_wire(response, cx),
                    ResponseTab::Console => self.console.clone().into_any_element(),
                };
                let pre_banner = (!sending).then_some(()).and(pre_script_failure).map(|failure| {
                    let entity = cx.entity().downgrade();
                    let open_console = Box::new(move |_: &mut Window, cx: &mut App| {
                        let _ = entity.update(cx, |this, cx| {
                            this.tab = ResponseTab::Console;
                            this.apply_search(false, cx);
                            cx.notify();
                        });
                    });
                    let explain = self.pre_error_explain_action(&failure, cx);
                    div().px_3().pt_2().child(super::console_panel::render_pre_script_error(
                        &failure,
                        Some(("pre-error-open-console", open_console)),
                        explain,
                        cx,
                    ))
                });
                v_flex()
                    .flex_1()
                    .min_h_0()
                    // The last answer, while the next is on its way, is no
                    // longer this request's (#43): faded until it comes.
                    .when(sending, |this| this.opacity(0.45))
                    .children(pre_banner)
                    .child(self.render_tabs(response, cx))
                    .child(div().flex_1().min_h_0().child(content))
                    .into_any_element()
            }
            None if !sending && pre_script_failure.is_some() => {
                let failure = pre_script_failure.expect("checked above");
                let explain = self.pre_error_explain_action(&failure, cx);
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(div().p_3().child(super::console_panel::render_pre_script_error(
                        &failure, None, explain, cx,
                    )))
                    .child(self.console.clone())
                    .into_any_element()
            }
            // The first answer on its way, where it will show; the time it
            // has taken is in the line above.
            None if sending => v_flex()
                .flex_1()
                .justify_center()
                .items_center()
                .child(Spinner::new().large().color(cx.theme().muted_foreground))
                .into_any_element(),
            None => self.render_empty_state(window, cx),
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .border_l_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Search, window, cx| {
                this.open_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &super::FindApi, window, cx| {
                this.open_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, window, cx| {
                if this.searching {
                    this.close_search(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .child(summary)
            .child(content)
    }
}
