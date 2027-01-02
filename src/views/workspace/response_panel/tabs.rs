//! Response tab bar and per-tab toolbar suffix controls (JSON/stream/image view switches,
//! open/save/copy actions, and wire secret reveal toggle).

use super::media::image_view_switch;
use super::{ResponseTab, copy, shows_events, tabs_of};
use crate::json_view_local::JsonView;
use crate::this_build;
use crate::views::json_tree::response_view_switch;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::response::{BodyKind, HttpResponse, SentHeader};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{IconName, Selectable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement as _, Styled as _};
use rust_i18n::t;

impl super::ResponsePanel {
    pub(super) fn render_tabs(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        let grpc = response.request.method == HttpMethod::Grpc;
        let console_count = self.api.read(cx).console_logs().len();
        let tabs = tabs_of(response);
        let shown = self.tab_for(response);
        let copies = shown == ResponseTab::Body
            && response.error.is_none()
            && response.body_omitted.is_none()
            && response.body_file.is_none()
            && !response.body.is_empty()
            && matches!(response.body_kind(), BodyKind::Json | BodyKind::Text);
        // F7.4: a picture, or its bytes; and the file, opened or kept.
        let pictured = shown == ResponseTab::Body
            && response.error.is_none()
            && response.body_omitted.is_none()
            && response.body_file.is_none()
            && self.image.is_some();

        TabBar::new("response-tabs")
            .underline()
            .small()
            .menu(true)
            .px_2()
            .selected_index(tabs.iter().position(|tab| *tab == shown).unwrap_or(0))
            .children(
                tabs.iter()
                    .map(|tab| Tab::new().label(tab_label(tab, grpc, response, console_count))),
            )
            .when(copies, |bar| bar.suffix(self.render_body_tab_suffix(response, cx)))
            .when(pictured, |bar| bar.suffix(self.render_image_tab_suffix(cx)))
            .when(shown == ResponseTab::Wire, |bar| {
                bar.suffix(self.render_wire_tab_suffix(response, cx))
            })
            .on_click(cx.listener(move |this, index: &usize, window, cx| {
                if let Some(tab) = tabs.get(*index) {
                    this.tab = *tab;
                    if this.tab != ResponseTab::Wire && this.wire_of.take().is_some() {
                        this.wire_clipped = false;
                        this.wire
                            .update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
                    }
                    this.apply_search(false, cx);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn render_body_tab_suffix(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        let page = this_build::opens_html() && response.content_type().to_ascii_lowercase().contains("html");
        let stream = shows_events(response);
        // A stream's own switch stands in for the JSON one.
        let json = response.body_kind() == BodyKind::Json && !stream;
        let raw = self.stream_raw.as_ref() == Some(&response.id);

        h_flex()
            .flex_none()
            .pl_1()
            .gap_0p5()
            .items_center()
            // An event stream as events, or as it came.
            .when(stream, |this| {
                this.child(
                    [t!("response.events"), t!("editor.json_view_raw")]
                        .into_iter()
                        .enumerate()
                        .fold(
                            crate::views::design::compact_button_group(ButtonGroup::new("response-stream-view")),
                            |group, (index, label)| {
                                group.child(
                                    crate::views::design::compact_button(Button::new(("response-stream-view", index)))
                                        .label(label.to_string())
                                        .selected((index == 1) == raw),
                                )
                            },
                        )
                        .on_click(cx.listener(|this, picks: &Vec<usize>, _, cx| {
                            this.stream_raw = match picks.first() {
                                Some(1) => this.shown.clone(),
                                _ => None,
                            };
                            this.apply_search(false, cx);
                            cx.notify();
                        })),
                )
            })
            .when(json, |this| {
                this.child(response_view_switch(
                    "response-json-view",
                    self.response_view(cx),
                    cx.listener(|this, picks: &Vec<usize>, window, cx| {
                        let (Some(id), Some(view)) = (
                            this.shown.clone(),
                            picks.first().and_then(|index| JsonView::ALL.get(*index)),
                        ) else {
                            return;
                        };
                        this.body_views.insert(id, *view);
                        this.sync(window, cx);
                        this.sync_response_tree(cx);
                        cx.notify();
                    }),
                ))
            })
            // F7.4 for a page: drawn by the system's browser.
            .when(page, |this| {
                this.child(
                    crate::views::design::compact_icon_button(Button::new("response-open-page").ghost())
                        .icon(IconName::ExternalLink)
                        .tooltip(t!("response.open_page").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.api.update(cx, |api, cx| api.view_body(cx));
                        })),
                )
            })
            .child(
                crate::views::design::compact_icon_button(Button::new("response-copy-body").ghost())
                    .icon(IconName::Copy)
                    .tooltip(t!("response.copy_body").to_string())
                    // The body as text, whole: the editor may
                    // show only its start. Indented when it is
                    // shown so, as it came otherwise.
                    .on_click(cx.listener(|this, _, window, cx| {
                        // What the filter found, when it narrows the body (#63).
                        if let Some(matches) = this.matches(cx).filter(|_| this.wanted_filter(cx).is_some()) {
                            return copy(cyberapi_core::format::json(&*matches), window, cx);
                        }
                        let pretty = this.response_view(cx) == JsonView::Pretty;
                        let text = this.api.read(cx).shown_response().and_then(|response| {
                            if pretty {
                                response.body_text()
                            } else {
                                response.raw_body_text()
                            }
                        });
                        if let Some(text) = text {
                            copy(text, window, cx);
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_image_tab_suffix(&self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_none()
            .pl_1()
            .gap_0p5()
            .items_center()
            .child(image_view_switch(
                self.image_raw,
                cx.listener(|this, picks: &Vec<usize>, _, cx| {
                    this.image_raw = picks.first() == Some(&1);
                    this.apply_search(false, cx);
                    cx.notify();
                }),
            ))
            .child(
                crate::views::design::compact_icon_button(Button::new("response-open-image").ghost())
                    .icon(IconName::ExternalLink)
                    .tooltip(t!("response.open_image").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.api.update(cx, |api, cx| api.view_body(cx));
                    })),
            )
            .child(
                crate::views::design::compact_icon_button(Button::new("response-save-image").ghost())
                    .icon(gpui_kit::assets::IconName::Download)
                    .tooltip(t!("response.save_body").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.api.update(cx, |api, cx| api.save_body(cx));
                    })),
            )
            .into_any_element()
    }

    fn render_wire_tab_suffix(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        // #58's switch: the sent headers that read like secrets.
        let secrets = response
            .sent
            .as_ref()
            .is_some_and(|sent| sent.headers.iter().any(SentHeader::secret));

        h_flex()
            .flex_none()
            .pl_1()
            .gap_0p5()
            .items_center()
            .when(secrets, |this| {
                this.child(self.reveal_button("response-wire-reveal", cx))
            })
            .child(
                crate::views::design::compact_icon_button(Button::new("response-copy-wire").ghost())
                    .icon(IconName::Copy)
                    .tooltip(t!("response.copy_wire").to_string())
                    // Whole, and masked as it is shown.
                    .on_click(cx.listener(|this, _, window, cx| {
                        let reveal = this.reveal;
                        let text = this
                            .api
                            .read(cx)
                            .shown_response()
                            .map(|response| response.exchange(reveal));
                        if let Some(text) = text {
                            copy(text, window, cx);
                        }
                    })),
            )
            .into_any_element()
    }
}

fn tab_label(tab: &ResponseTab, grpc: bool, response: &HttpResponse, console_count: usize) -> String {
    match tab {
        ResponseTab::Body => t!("response.body").to_string(),
        ResponseTab::Headers => {
            let name = if grpc {
                t!("editor.grpc_metadata")
            } else {
                t!("response.headers")
            };
            format!("{} ({})", name, response.display_headers().len())
        }
        ResponseTab::Cookies => format!("{} ({})", t!("response.cookies"), response.cookies().len()),
        ResponseTab::Info => t!("response.info").to_string(),
        ResponseTab::Wire => t!("response.wire").to_string(),
        ResponseTab::Console => {
            let name = t!("response.console");
            if console_count > 0 {
                format!("{name} ({console_count})")
            } else {
                name.to_string()
            }
        }
    }
}
