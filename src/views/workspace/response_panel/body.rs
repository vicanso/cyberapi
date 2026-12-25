//! Response body synchronization, JSON tree/text/error rendering, and body notes.

use super::media::image_format;
use super::summary::body_size;
use super::{copy, note, save_button, shows_events, viewed_outside};
use crate::json_view_local::JsonView;
use crate::states::AppStore;
use cyberapi_core::media::{self, HEX_LIMIT, ImageType};
use cyberapi_core::model::ContentType;
use cyberapi_core::response::{
    BodyKind, HttpResponse, RESPONSE_LIMIT, StreamEnd, TREE_LIMIT, clip_text, format_size, unwrappable_line,
};
use cyberapi_http::SendError;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Image, IntoElement, ParentElement as _, ScrollHandle, Styled as _,
    Window, div,
};
use rust_i18n::t;
use std::sync::Arc;

impl super::ResponsePanel {
    /// The view this response was switched to; otherwise the default.
    pub(super) fn response_view(&self, cx: &App) -> JsonView {
        if let Some(id) = &self.shown
            && let Some(&view) = self.body_views.get(id)
        {
            return view;
        }
        AppStore::global(cx).state().read(cx).json_view()
    }

    pub(super) fn response_shows_tree(&self, cx: &App) -> bool {
        self.response_view(cx) == JsonView::Tree
    }

    pub(in super::super) fn shown_json(&self, cx: &App) -> bool {
        self.api.read(cx).shown_response().is_some_and(|response| {
            response.error.is_none()
                && response.body_omitted.is_none()
                && response.body_file.is_none()
                && !response.body.is_empty()
                && response.body_kind() == BodyKind::Json
        })
    }

    /// Gives the tree the shown response's whole body, not the part the
    /// text views show (#57) — or what the filter found in it (#63).
    pub(super) fn sync_response_tree(&mut self, cx: &mut Context<Self>) {
        // A filter still running: the tree stays as it is till it is done.
        let running = matches!(self.found_now(cx).map(|found| &found.outcome), Some(None));
        if !(self.shown_json(cx) && self.response_shows_tree(cx)) {
            if self.tree_of.take().is_some() {
                self.json_tree.update(cx, |tree, cx| tree.clear(cx));
            }
            return;
        }
        if running {
            return;
        }
        let wanted = self
            .shown
            .clone()
            .map(|id| (id, self.shown_len, self.wanted_filter(cx)));
        if self.tree_of == wanted {
            return;
        }
        self.tree_of = wanted;
        if let Some(matches) = self.matches(cx)
            && let Some(filter) = self.wanted_filter(cx)
        {
            let key = format!(
                "{}:{}:{filter}",
                self.shown.as_deref().unwrap_or_default(),
                self.shown_len
            );
            self.json_tree
                .update(cx, |tree, cx| tree.set_response_value(key, matches, 0, cx));
            return;
        }
        let (response, cached_doc) = {
            let api = self.api.read(cx);
            let Some(response) = api.shown_response().cloned() else {
                return;
            };
            let cached = api.cached_response_json(&response.id);
            (response, cached)
        };
        if response.body.len() > TREE_LIMIT {
            let size = format_size(response.body.len() as u64);
            let reason = t!("response.json_tree_too_large", size = size).to_string().into();
            self.json_tree.update(cx, |tree, cx| tree.set_unavailable(reason, cx));
            return;
        }
        let size = response.body.len();
        let key = format!("{}:{size}", response.id);
        self.json_tree.update(cx, |tree, cx| match cached_doc {
            Some(doc) => tree.set_response_value(key, doc, size, cx),
            None => tree.set_response_bytes(key, response, cx),
        });
    }

    /// Puts the shown response's body in the editor when it, or the form
    /// its view wants it in, changes: indented for the pretty view, as it
    /// came for the raw one (#51) and the tree, which reads the same JSON.
    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An event stream's events: the one coming now, or the shown one's.
        let live = self.api.read(cx).live().is_some();
        let shown = self.api.read(cx).shown_response().cloned();
        match &shown {
            _ if live => self.events.update(cx, |events, cx| events.show_live(cx)),
            Some(response) if shows_events(response) => {
                self.events.update(cx, |events, cx| events.show(response, cx));
            }
            _ => {}
        }
        let id = shown.as_ref().map(|response| response.id.clone());
        let body_len = shown.as_ref().map_or(0, |response| response.body.len());
        let changed = id != self.shown || body_len != self.shown_len;
        self.shown = id.clone();
        self.shown_len = body_len;
        self.find(window, cx);
        let shows_tree = self.shown_json(cx) && self.response_shows_tree(cx);
        let pretty = self.shown_json(cx) && self.response_view(cx) == JsonView::Pretty;
        let filtered = self.wanted_filter(cx).filter(|_| pretty);
        // The amount shown can change while this response stays open.
        let limit = AppStore::global(cx).state().read(cx).prefs().sending.display_limit();
        let limit_changed = limit != self.display_limit;
        self.display_limit = limit;
        if !changed
            && pretty == self.shown_pretty
            && shows_tree == self.shown_tree
            && filtered == self.shown_filter
            && !limit_changed
        {
            self.sync_response_tree(cx);
            cx.notify();
            return;
        }
        self.shown_pretty = pretty;
        self.shown_tree = shows_tree;
        if changed {
            // Another response opens fitted, as a picture.
            self.zoom = None;
            self.image_raw = false;
            self.image_scroll = ScrollHandle::new();
            self.image = shown.as_ref().and_then(|response| {
                let format = image_format(response.image_type()?)?;
                (response.error.is_none() && !response.body.is_empty())
                    .then(|| Arc::new(Image::from_bytes(format, response.body.clone())))
            });
        }
        let matches = self.matches(cx).filter(|_| filtered.is_some());
        // #74: the filter the editor shows the matches of — none while it
        // runs on a new response, whose whole body shows meanwhile, so the
        // matches replace it once found.
        self.shown_filter = filtered.filter(|_| matches.is_some());
        let limit = self.display_limit;
        let (language, text, clipped, hex) = if shows_tree {
            ("json", String::new(), None, false)
        } else {
            match (&shown, matches) {
                // #63: what the filter found, indented.
                (Some(_), Some(matches)) => {
                    let (text, clipped) = clip_text(cyberapi_core::format::json(&*matches), limit);
                    ("json", text, clipped.then_some(limit), false)
                }
                (Some(response), None) => editor_text(response, pretty, limit),
                (None, _) => ("text", String::new(), None, false),
            }
        };
        self.clipped = clipped;
        self.hex = hex;
        self.long_line = unwrappable_line(&text);
        let wrap = self.wrap && self.long_line.is_none() && !hex;
        let language =
            effective_response_language(language, self.long_line, crate::this_build::highlights_long_lines());
        self.body = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                // Each line of hex starts with its offset.
                .line_number(!hex)
                .tab_size(crate::views::json_tab())
                .soft_wrap(wrap)
                .searchable(false)
                .default_value(text)
        });
        self.sync_response_tree(cx);
        self.apply_search(false, cx);
        cx.notify();
    }

    /// The body, under a note when the history did not keep the answer,
    /// one when the answer is a redirect (F14.8) and one when it was longer
    /// than the engine reads.
    pub(super) fn render_cut_body(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        let body = self.render_body(response, cx);
        let redirect = response
            .redirects_to()
            .map(|to| self.render_redirect_note(response, to, cx));
        let cut = response.truncated.then(|| {
            let limit = format_size(RESPONSE_LIMIT as u64);
            note(t!("response.truncated", size = limit).to_string(), Vec::new(), cx)
        });
        // Not in the history: said, with why and for how long it stays.
        let unkept = (!response.kept()).then(|| {
            let text = if !response.waits_for_sync() {
                t!("response.unkept")
            } else if self.api.read(cx).local_only(cx) {
                t!("response.waiting_local")
            } else {
                t!("response.waiting")
            };
            note(text.to_string(), Vec::new(), cx)
        });
        let graphql = self.render_graphql_banner(response, cx);
        let grpc = render_grpc_banner(response, cx);
        let unread = response
            .notice
            .as_ref()
            .map(|why| note(t!("response.grpc_unread", reason = why).to_string(), Vec::new(), cx));
        let stream_end = render_stream_end_note(response, cx);
        let notes: Vec<AnyElement> = [unkept, graphql, grpc, unread, stream_end, redirect, cut]
            .into_iter()
            .flatten()
            .collect();
        if notes.is_empty() {
            return body;
        }
        v_flex()
            .size_full()
            .children(notes)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    fn render_redirect_note(&self, response: &HttpResponse, to: String, cx: &mut Context<Self>) -> AnyElement {
        // As this request went: its own setting, or the settings' (#71).
        let settings = AppStore::global(cx).state().read(cx).prefs().sending.follow_redirects;
        let follows = response.request.settings.follow_redirects.unwrap_or(settings);
        let text = if follows {
            t!("response.redirect", url = to)
        } else {
            t!("response.redirect_unfollowed", url = to)
        };
        let copy_to = Button::new("response-copy-location")
            .ghost()
            .xsmall()
            .icon(IconName::Copy)
            .label(t!("response.copy_location").to_string())
            .on_click(move |_, window, cx| copy(to.clone(), window, cx));
        let mut buttons = vec![copy_to];
        if !follows {
            let (workspace, api) = (self.workspace.downgrade(), self.api.clone());
            buttons.push(
                Button::new("response-open-settings")
                    .ghost()
                    .xsmall()
                    .label(t!("response.open_api_settings").to_string())
                    .on_click(move |_, _, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.set_tab(&api, cyberapi_core::prefs::RequestTab::Settings, cx)
                        });
                    }),
            );
        }
        note(text.to_string(), buttons, cx)
    }

    fn render_graphql_banner(&self, response: &HttpResponse, cx: &App) -> Option<AnyElement> {
        // A GraphQL answer says it failed in its `errors`, often with a 200.
        (response.request.content_type == ContentType::GraphQl)
            .then(|| self.api.read(cx).graphql_errors(response))
            .filter(|errors| !errors.messages.is_empty())
            .map(|errors| {
                let shown: Vec<&str> = errors.messages.iter().take(3).map(String::as_str).collect();
                let text = crate::i18n::counted("response.graphql_errors", errors.messages.len());
                let danger = cx.theme().danger;
                v_flex()
                    .px_3()
                    .py_2()
                    .gap_0p5()
                    .text_sm()
                    .text_color(danger)
                    .child(text)
                    .children(shown.into_iter().map(|error| div().text_xs().child(error.to_string())))
                    .into_any_element()
            })
    }

    pub(super) fn render_body(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        // F5.7: why it failed, as the failure it is.
        if let Some(error) = &response.error {
            return self.render_error_body(error, cx);
        }
        if let Some(size) = response.body_omitted {
            return note(
                t!("response.omitted", size = format_size(size)).to_string(),
                Vec::new(),
                cx,
            );
        }
        if response.body_file.is_some() {
            return super::super::spilled_body::render_spilled_body(response, body_size(response), &self.api, cx);
        }
        // 204, a HEAD: nothing to show, said rather than an empty editor.
        if response.body.is_empty() {
            return note(t!("response.no_body").to_string(), Vec::new(), cx);
        }
        if shows_events(response) && self.stream_raw.as_ref() != Some(&response.id) {
            return self.events.clone().into_any_element();
        }
        match response.body_kind() {
            BodyKind::Json | BodyKind::Text => {
                let tree = response.body_kind() == BodyKind::Json && self.response_shows_tree(cx);
                let body: AnyElement = if tree {
                    div().size_full().child(self.json_tree.clone()).into_any_element()
                } else {
                    self.render_editor()
                };
                // Wrapping it would hold the window (#51): said, and for
                // JSON where it reads indented.
                let long_line = self.long_line.filter(|_| self.wrap && !tree).map(|longest| {
                    let size = format_size(longest as u64);
                    if response.body_kind() == BodyKind::Json {
                        t!("response.long_line_json", size = size)
                    } else {
                        t!("response.long_line", size = size)
                    }
                    .to_string()
                });
                // #63: narrowed in Pretty and Tree.
                let filters =
                    self.filtering && response.body_kind() == BodyKind::Json && self.response_view(cx) != JsonView::Raw;
                let searches = self.searching && !tree;
                v_flex()
                    .size_full()
                    .when(filters, |this| this.child(self.render_filter(cx)))
                    .when(searches, |this| this.child(self.render_search(&self.body, cx)))
                    // The tree has the whole body.
                    .when_some(self.clipped.filter(|_| !tree), |this, shown| {
                        let text = t!("response.clipped", size = format_size(shown as u64)).to_string();
                        this.child(note(text, vec![save_button(cx)], cx))
                    })
                    .when_some(long_line, |this, text| this.child(note(text, Vec::new(), cx)))
                    .child(fill(body))
                    .into_any_element()
            }
            // F7.4.
            BodyKind::Image if self.image.is_some() => self.render_image(response, cx),
            BodyKind::Image => self.render_bytes(
                viewed_outside(t!("response.image", size = body_size(response)).to_string(), cx),
                cx,
            ),
            BodyKind::Pdf => self.render_bytes(
                viewed_outside(t!("response.pdf", size = body_size(response)).to_string(), cx),
                cx,
            ),
            BodyKind::Binary => self.render_bytes(
                note(
                    t!("response.binary", size = body_size(response)).to_string(),
                    vec![save_button(cx)],
                    cx,
                ),
                cx,
            ),
        }
    }

    fn render_error_body(&self, error: &str, cx: &mut Context<Self>) -> AnyElement {
        let copied = error.to_string();
        // F14.9: where to take a certificate no root vouches for.
        let certificate = SendError::is_untrusted_certificate(error).then(|| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                // C5: the desktop can trust the server's authority.
                .child(
                    match crate::this_build::reads_files() {
                        true => t!("response.untrusted_certificate_desktop"),
                        false => t!("response.untrusted_certificate"),
                    }
                    .to_string(),
                )
        });
        // The bridge sends to public addresses only. The alert is the
        // English reason; this says the same in the reader's language.
        let public_only = SendError::is_forbidden_target(error).then(|| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t!("response.public_only").to_string())
        });
        let explain = AppStore::global(cx)
            .ai_route_for(Some(&self.workspace.read(cx).collection().id), cx)
            .is_some()
            .then(|| {
                let (ws, api, resp) = (
                    self.workspace.clone(),
                    self.api.clone(),
                    self.api.read(cx).shown_response().cloned(),
                );
                Button::new("response-error-ai-explain")
                    .ghost()
                    .xsmall()
                    .icon(gpui_kit::assets::IconName::WandSparkles)
                    .label(t!("ai.explain_error").to_string())
                    .on_click(move |_, window, cx| {
                        super::super::ai_actions::open_explain_error(
                            ws.clone(),
                            api.clone(),
                            resp.clone(),
                            None,
                            window,
                            cx,
                        );
                    })
            });
        v_flex()
            .p_3()
            .gap_2()
            .child(Alert::error("response-error", error.to_string()).title(t!("response.failed").to_string()))
            .children(certificate)
            .children(public_only)
            // The reason, to search for or pass on: the text cannot be selected.
            .child(
                h_flex().justify_end().gap_2().children(explain).child(
                    Button::new("response-copy-error")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label(t!("common.copy").to_string())
                        .on_click(move |_, window, cx| copy(copied.clone(), window, cx)),
                ),
            )
            .into_any_element()
    }

    /// The editor, read only, filling what is left of the panel.
    pub(super) fn render_editor(&self) -> AnyElement {
        Editor::new(&self.body)
            .w_full()
            .h_full()
            .readonly(true)
            .bordered(false)
            .into_any_element()
    }
}

fn render_grpc_banner(response: &HttpResponse, cx: &App) -> Option<AnyElement> {
    // A gRPC call that failed says why in its status.
    response.grpc_status().filter(|status| !status.is_ok()).map(|status| {
        let danger = cx.theme().danger;
        let title = t!(
            "response.grpc_failed",
            status = format!("{} {}", status.code, status.name())
        )
        .to_string();
        v_flex()
            .px_3()
            .py_2()
            .gap_0p5()
            .text_sm()
            .text_color(danger)
            .child(title)
            .when(!status.message.is_empty(), |this| {
                this.child(div().text_xs().child(status.message.clone()))
            })
            .into_any_element()
    })
}

fn render_stream_end_note(response: &HttpResponse, cx: &mut Context<super::ResponsePanel>) -> Option<AnyElement> {
    // How an event stream ended, when its server did not end it (one cut
    // at the limit is said by `cut`).
    let text = response.stream.as_ref().and_then(|stream| match &stream.ended {
        StreamEnd::Stopped => Some(t!("response.stream_stopped").to_string()),
        StreamEnd::Quiet { seconds } => Some(t!("response.stream_quiet", seconds = seconds).to_string()),
        StreamEnd::Failed { message } => Some(t!("response.stream_failed", reason = message).to_string()),
        StreamEnd::Closed | StreamEnd::Cut => None,
    })?;
    Some(note(text, Vec::new(), cx))
}

/// `body` over all the room left below the notes.
pub(super) fn fill(body: AnyElement) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .relative()
        .child(div().absolute().inset_0().child(body))
        .into_any_element()
}

/// The grammar a text body is highlighted with (tree-sitter on desktop,
/// syntect on the web): HTML's takes XML too.
fn language_of(response: &HttpResponse) -> &'static str {
    let content_type = response.content_type().to_ascii_lowercase();
    match response.body_kind() {
        BodyKind::Json => "json",
        _ if content_type.contains("html") || content_type.contains("xml") => "html",
        _ => "text",
    }
}

/// Plain `"text"` when a line exceeds `WRAP_LINE_LIMIT` on a build whose
/// highlighter runs line regexes on the single UI thread.
pub(super) fn effective_response_language(
    language: &'static str,
    long_line: Option<usize>,
    highlights_long_lines: bool,
) -> &'static str {
    if long_line.is_some() && !highlights_long_lines {
        "text"
    } else {
        language
    }
}

/// What the editor holds for `response`, in which grammar, how much of the
/// body that is when not all of it, and whether it is hex: JSON and text as
/// the view wants them (#51), an SVG's text, any other body's bytes.
/// `limit` is how much text to show. Hex keeps its own `HEX_LIMIT`.
pub(super) fn editor_text(
    response: &HttpResponse,
    pretty: bool,
    limit: usize,
) -> (&'static str, String, Option<usize>, bool) {
    if response.body_file.is_some() {
        return ("text", String::new(), None, false);
    }
    // A body that would make the editor crawl shows its start (#17), and
    // only that start is read (PERF-3).
    let (text, clipped) = match response.body_kind() {
        BodyKind::Json | BodyKind::Text => response.shown_body_text(pretty, limit).unwrap_or_default(),
        BodyKind::Image if response.image_type() == Some(ImageType::Svg) => {
            cyberapi_core::format::text_prefix(&response.body, limit)
        }
        BodyKind::Image | BodyKind::Pdf | BodyKind::Binary => {
            let shown = &response.body[..response.body.len().min(HEX_LIMIT)];
            let clipped = (shown.len() < response.body.len()).then_some(HEX_LIMIT);
            return ("text", media::hex_dump(shown), clipped, true);
        }
    };
    (language_of(response), text, clipped.then_some(limit), false)
}
