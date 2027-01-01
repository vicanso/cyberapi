//! Response timing waterfall, connection metadata, sent request inspection,
//! and raw HTTP wire exchange view.

use super::headers::{field_rows, sent_rows};
use super::{copy, note};
use cyberapi_core::response::{
    HeaderSource, HttpResponse, SentHeader, SentRequest, format_duration, format_size, unwrappable_line,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, Input};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Window, div,
    px, relative, rems,
};
use rust_i18n::t;
use std::time::Duration;

impl super::ResponsePanel {
    /// F7.7: what the request was, then where its time went, each phase a
    /// bar on the request's timeline.
    pub(super) fn render_info(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        let stats = &response.stats;
        let mut rows = Vec::new();
        // Where it went, as sent: variables resolved, the query in it.
        if !response.url.is_empty() {
            let method = response.request.method.as_str();
            rows.push((t!("response.url").to_string(), format!("{method} {}", response.url)));
        }
        rows.push((t!("response.api_id").to_string(), response.api.to_string()));
        // A request that never connected has no peer.
        if !stats.remote_addr.is_empty() {
            rows.push((t!("response.remote").to_string(), stats.remote_addr.clone()));
        }
        // #60: the peer above is the proxy's.
        if !stats.proxy.is_empty() {
            rows.push((t!("response.proxy").to_string(), stats.proxy.clone()));
        }
        if !stats.version.is_empty() {
            rows.push((t!("response.version").to_string(), stats.version.clone()));
        }
        if stats.is_https {
            rows.push((t!("response.cipher").to_string(), stats.cipher.clone()));
        }
        let theme = cx.theme();
        let phases = [
            (t!("response.dns"), stats.dns, theme.cyan),
            (t!("response.tcp"), stats.tcp, theme.blue),
            (t!("response.tls"), stats.tls, theme.magenta),
            (t!("response.send"), stats.send, theme.yellow),
            (t!("response.server"), stats.server_processing, theme.green),
            (t!("response.transfer"), stats.content_transfer, theme.red),
        ];
        // The phases may come to a little more than the total measured
        // around them; the line is long enough for both.
        let span = phases
            .iter()
            .map(|(_, duration, _)| *duration)
            .sum::<Duration>()
            .max(stats.total)
            .as_secs_f32();
        let (muted, track) = (theme.muted_foreground, theme.muted);
        let whole = div().absolute().inset_0().rounded_sm().bg(muted.opacity(0.5));
        let mut start = 0.;
        let timeline = v_flex()
            .gap_1()
            .px_2()
            .text_sm()
            .children(phases.into_iter().map(|(label, duration, color)| {
                let length = duration.as_secs_f32();
                let bar = (length > 0. && span > 0.).then(|| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(start / span))
                        .w(relative(length / span))
                        .min_w(px(2.))
                        .rounded_sm()
                        .bg(color)
                });
                start += length;
                timing_row(label.to_string(), duration, muted, bar, track)
            }))
            .child(
                timing_row(t!("response.total").to_string(), stats.total, muted, Some(whole), track)
                    .font_semibold()
                    .border_t_1()
                    .border_color(crate::views::design::subtle_hairline(cx))
                    .pt_1(),
            );
        // Nothing was timed (it failed before it went out): no line of dashes.
        let timed = span > 0.;
        let sent = response.sent.as_ref().map(|sent| self.render_sent(sent, cx));
        v_flex()
            .id("response-info")
            .size_full()
            .overflow_y_scrollbar()
            .p_2()
            .gap_3()
            .child(field_rows("response-info-fields", rows, cx))
            .when(timed, |this| this.child(timeline))
            .children(sent)
            .into_any_element()
    }

    /// #51: the wire editor holds `response`'s exchange, its secrets as
    /// the switch says; set once for each.
    pub(super) fn sync_wire(&mut self, response: &HttpResponse, window: &mut Window, cx: &mut Context<Self>) {
        let key = (
            response.id.clone(),
            response.body.len(),
            self.reveal,
            self.display_limit,
        );
        if self.wire_of.as_ref() == Some(&key) {
            return;
        }
        self.wire_of = Some(key);
        // As the body: its start, and no wrapping a line too long to.
        let (text, clipped) = response.exchange_within(self.reveal, self.display_limit);
        self.wire_clipped = clipped;
        let wraps = self.wrap && unwrappable_line(&text).is_none();
        self.wire.update(cx, |editor, cx| {
            editor.set_soft_wrap(wraps, window, cx);
            editor.set_value(text, window, cx);
        });
        self.apply_search(false, cx);
    }

    /// #51: the request as it went out and the answer as it came, as
    /// `curl -v` prints them.
    pub(super) fn render_wire(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        // Kept before the sent request was (#58): the answer alone.
        let unsent = response
            .sent
            .is_none()
            .then(|| note(t!("response.wire_unsent").to_string(), Vec::new(), cx));
        let clipped = self.wire_clipped.then(|| {
            let size = format_size(self.display_limit as u64);
            note(t!("response.wire_clipped", size = size).to_string(), Vec::new(), cx)
        });
        v_flex()
            .size_full()
            .when(self.searching, |this| this.child(self.render_search(&self.wire, cx)))
            .children(unsent)
            .children(clipped)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.wire).w_full().h_full().readonly(true).bordered(false)),
            )
            .into_any_element()
    }

    /// #58: the request as it went out — every header, said where it came
    /// from, and the body — what reads like a secret masked till shown.
    fn render_sent(&self, sent: &SentRequest, cx: &mut Context<Self>) -> AnyElement {
        let reveal = self.reveal;
        let secret = SentHeader::secret;
        let secrets = sent.headers.iter().any(secret);
        let query = self.header_filter.read(cx).value().trim().to_ascii_lowercase();
        let rows: Vec<(String, String, String)> = sent
            .headers
            .iter()
            .map(|header| {
                let value = if !reveal && secret(header) {
                    "••••••".to_string()
                } else {
                    header.value.clone()
                };
                (header.name.clone(), value, header_source(header.from))
            })
            .filter(|(name, value, from)| {
                query.is_empty()
                    || name.to_ascii_lowercase().contains(&query)
                    || value.to_ascii_lowercase().contains(&query)
                    || from.to_ascii_lowercase().contains(&query)
            })
            .collect();
        let all_headers_copied = rows
            .iter()
            .map(|(name, value, _)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        let has_headers = !sent.headers.is_empty();
        let muted = cx.theme().muted_foreground;

        v_flex()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .px_2()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(t!("response.sent_title").to_string()),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_1p5()
                            .items_center()
                            .when(has_headers, |this| {
                                this.child(
                                    div().w(rems(12.5)).min_w(rems(7.)).flex_initial().child(
                                        Input::new(&self.header_filter)
                                            .small()
                                            .prefix(Icon::new(IconName::Search).xsmall().text_color(muted))
                                            .cleanable(true),
                                    ),
                                )
                                .child(
                                    Button::new("response-sent-copy-all")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Copy)
                                        .label(t!("response.copy_all").to_string())
                                        .disabled(rows.is_empty())
                                        .on_click(move |_, window, cx| copy(all_headers_copied.clone(), window, cx)),
                                )
                            })
                            .when(secrets, |this| {
                                this.child(self.reveal_button("response-sent-reveal", cx))
                            }),
                    ),
            )
            .when_some(sent.host_override.as_ref(), |this, ip| {
                this.child(field_rows(
                    "response-sent-host-override",
                    vec![(t!("response.host_override").to_string(), ip.clone())],
                    cx,
                ))
            })
            .child(if has_headers && rows.is_empty() {
                div()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(muted)
                    .child(t!("response.filter_headers_empty").to_string())
                    .into_any_element()
            } else {
                sent_rows(rows, cx).into_any_element()
            })
            .children(render_sent_body(sent, cx))
            .into_any_element()
    }
}

fn render_sent_body(sent: &SentRequest, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let shown = sent.body.as_ref().map_or(0, String::len) as u64;
    let body_note = match &sent.body {
        Some(_) if sent.body_size > shown => Some(t!(
            "response.sent_body_cut",
            size = format_size(shown),
            total = format_size(sent.body_size)
        )),
        None if sent.body_size > 0 => Some(t!("response.sent_binary", size = format_size(sent.body_size))),
        _ => None,
    };
    let body_text = sent.body.clone().filter(|body| !body.is_empty());
    let body = body_text.clone().map(|body| {
        div()
            .px_2()
            .py_1p5()
            .rounded(theme.radius)
            .bg(theme.muted)
            .text_xs()
            .font_family(theme.mono_font_family.clone())
            .child(body)
    });
    if body.is_none() && body_note.is_none() {
        return None;
    }
    Some(
        v_flex()
            .px_2()
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(t!("response.sent_body").to_string()),
                    )
                    .when_some(body_text, |this, copied_body| {
                        this.child(
                            Button::new("response-sent-body-copy")
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(t!("common.copy").to_string())
                                .on_click(move |_, window, cx| copy(copied_body.clone(), window, cx)),
                        )
                    }),
            )
            .when_some(body_note, |this, note| {
                this.child(div().text_xs().text_color(muted).child(note.to_string()))
            })
            .children(body)
            .into_any_element(),
    )
}

/// Where a sent header came from, as its row says it.
fn header_source(from: HeaderSource) -> String {
    match from {
        HeaderSource::Request => t!("response.from_request"),
        HeaderSource::Global => t!("response.from_global"),
        HeaderSource::Auth => t!("response.from_auth"),
        HeaderSource::Folder => t!("response.from_folder"),
        HeaderSource::Cookie => t!("response.from_cookie"),
        HeaderSource::Body => t!("response.from_body"),
        HeaderSource::Default => t!("response.from_default"),
    }
    .to_string()
}

/// A phase of the timeline: its name, its bar where it fell, how long.
fn timing_row(
    label: String,
    duration: Duration,
    muted: Hsla,
    bar: Option<gpui_kit::Div>,
    track: Hsla,
) -> gpui_kit::Div {
    // A phase that did not happen: TLS over plain HTTP, DNS for an address.
    let shown = if duration.is_zero() {
        "—".to_string()
    } else {
        format_duration(duration)
    };
    h_flex()
        .gap_3()
        .py_0p5()
        .items_center()
        .child(
            div()
                .w(rems(10.5))
                .max_w(relative(0.38))
                .flex_none()
                .overflow_hidden()
                .text_color(muted)
                .child(crate::views::ellipsis_text(label)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(36.))
                .h(px(8.))
                .relative()
                .rounded_sm()
                .bg(track)
                .children(bar),
        )
        .child(
            div()
                .w(rems(4.5))
                .flex_none()
                .text_right()
                .font_features(crate::views::design::tabular_nums())
                .child(shown),
        )
}
