//! An event stream's events (`cyberapi_core::sse`), or a gRPC call's
//! streamed replies, a row each: when it came, its type, its id when the
//! stream gives ids (#72), the start of its data. The row picked shows its
//! data whole below the list, indented when it is JSON, under its id and
//! the reconnection time it asked for, if any. While the stream comes
//! the rows are the API state's live ones, and the list follows the newest
//! — unless the reader has scrolled back from it.

use super::ai_stream_view;
use crate::states::ApiState;
use cyberapi_core::ai_stream::AiStreamAggregator;
use cyberapi_core::format;
use cyberapi_core::response::HttpResponse;
use cyberapi_core::sse::Event;
use gpui_kit::base::ScrollBounce;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rems,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window, div, px,
    relative, rems, uniform_list,
};
use rust_i18n::t;
use std::sync::Arc;

/// Row height scaled from `theme.font_size` (`26px` at `14px`, `33px` at `18px`),
/// matching `tree_panel.rs`'s dynamic scaling pattern.
fn row_height_for_font(font_size: Pixels) -> f32 {
    (f32::from(font_size) * 1.86).round().max(24.)
}

fn row_height(cx: &App) -> Pixels {
    px(row_height_for_font(cx.theme().font_size))
}

const TIME_W: Rems = rems(4.6);
const TYPE_W: Rems = rems(6.85);
const ID_W: Rems = rems(5.2);
/// The most of an event's data a row shows: a long line is shaped whole,
/// though only its start fits.
const ROW_DATA: usize = 240;

pub struct EventStream {
    api: Entity<ApiState>,
    /// A kept response's events, read once; `None` while the live stream's
    /// are shown.
    kept: Option<(String, Arc<Vec<Event>>)>,
    scroll: UniformListScrollHandle,
    /// How many of the events were looked at for an id, and whether one
    /// had: the live stream's only grow, so only the new ones are looked
    /// at in each frame (PERF-6).
    ids: (usize, bool),
    /// The event picked, and its data in an editor.
    picked: Option<Picked>,
    ai: AiStreamAggregator,
    is_sse: bool,
    head_wait_ms: Option<u64>,
    prefer_events: bool,
    reasoning_open: bool,
    _subscriptions: Vec<Subscription>,
}

struct Picked {
    index: usize,
    data: Entity<EditorState>,
    /// Its id and reconnection time, where it gave them.
    fields: Option<String>,
}

impl EventStream {
    pub fn new(api: Entity<ApiState>, cx: &mut Context<Self>) -> Self {
        // The live stream's rows grow as the API state takes them in.
        let watching = cx.observe(&api, |_, _, cx| cx.notify());
        Self {
            api,
            kept: None,
            scroll: UniformListScrollHandle::new(),
            ids: (0, false),
            picked: None,
            ai: AiStreamAggregator::new(),
            is_sse: false,
            head_wait_ms: None,
            prefer_events: false,
            reasoning_open: true,
            _subscriptions: vec![watching],
        }
    }

    /// Shows `response`'s events; the same response keeps its pick and
    /// scroll.
    pub fn show(&mut self, response: &HttpResponse, cx: &mut Context<Self>) {
        if self.kept.as_ref().is_some_and(|(id, _)| *id == response.id) {
            return;
        }
        let events = response.stream_events();
        let is_sse = cyberapi_core::sse::is_event_stream(&response.headers);
        let head_wait_ms = (!response.stats.server_processing.is_zero())
            .then_some(response.stats.server_processing.as_millis() as u64);
        self.reset(cx);
        self.is_sse = is_sse;
        self.head_wait_ms = head_wait_ms;
        if is_sse {
            self.ai.extend(&events);
        }
        self.kept = Some((response.id.clone(), Arc::new(events)));
    }

    /// Shows the stream coming now.
    pub fn show_live(&mut self, cx: &mut Context<Self>) {
        if self.kept.take().is_some() {
            self.reset(cx);
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.ids = (0, false);
        self.picked = None;
        self.scroll = UniformListScrollHandle::new();
        self.ai = AiStreamAggregator::new();
        self.is_sse = false;
        self.head_wait_ms = None;
        self.prefer_events = false;
        self.reasoning_open = true;
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn ai_detected(&self) -> bool {
        self.ai.summary().detected
    }

    #[cfg(test)]
    pub(super) fn prefers_events(&self) -> bool {
        self.prefer_events
    }

    #[cfg(test)]
    pub(super) fn is_reasoning_open(&self) -> bool {
        self.reasoning_open
    }

    #[cfg(test)]
    pub(super) fn set_reasoning_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.reasoning_open = open;
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn set_prefer_events(&mut self, prefer: bool, cx: &mut Context<Self>) {
        self.prefer_events = prefer;
        cx.notify();
    }

    fn events<'a>(&'a self, cx: &'a App) -> &'a [Event] {
        match &self.kept {
            Some((_, events)) => events,
            None => self
                .api
                .read(cx)
                .live()
                .map(|live| live.events.as_slice())
                .unwrap_or_default(),
        }
    }

    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.picked.as_ref().is_some_and(|picked| picked.index == index) {
            self.picked = None;
            cx.notify();
            return;
        }
        let Some(event) = self.events(cx).get(index) else {
            return;
        };
        let (language, text) = match serde_json::from_str::<serde_json::Value>(&event.data) {
            Ok(json) => ("json", format::json(&json)),
            Err(_) => ("text", event.data.clone()),
        };
        let fields = [
            event
                .id
                .as_ref()
                .map(|id| t!("response.event_id_is", id = id).to_string()),
            event.retry.map(|ms| t!("response.event_retry_is", ms = ms).to_string()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let fields = (!fields.is_empty()).then(|| fields.join(" · "));
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(false)
                .tab_size(crate::views::json_tab())
                .soft_wrap(true)
                .default_value(text)
        });
        self.picked = Some(Picked {
            index,
            data: editor,
            fields,
        });
        cx.notify();
    }

    fn row(&self, index: usize, event: &Event, ids: bool, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let picked = self.picked.as_ref().is_some_and(|picked| picked.index == index);
        let wash = crate::views::design::active_wash(cx);
        let press_bg = if picked { theme.accent.blend(wash) } else { wash };
        let mut data: String = event.data.chars().take(ROW_DATA).collect();
        data = data.replace(['\n', '\r'], " ");
        h_flex()
            .id(("sse-event", index))
            .w_full()
            .h(row_height(cx))
            .px_3()
            .gap_3()
            .items_center()
            .text_xs()
            .when(picked, |this| this.bg(theme.accent))
            .hover(|this| this.bg(theme.accent))
            .active(move |this| this.bg(press_bg))
            .child(
                div()
                    .w(TIME_W)
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .font_features(crate::views::design::tabular_nums())
                    .child(at(event.at)),
            )
            .child(
                div()
                    .w(TYPE_W)
                    .flex_none()
                    .overflow_hidden()
                    .text_color(theme.info)
                    .child(crate::views::ellipsis_text(event.kind().to_string())),
            )
            .when(ids, |this| {
                this.child(
                    div()
                        .w(ID_W)
                        .flex_none()
                        .overflow_hidden()
                        .text_color(theme.muted_foreground)
                        .font_family(theme.mono_font_family.clone())
                        .child(crate::views::ellipsis_text(event.id.clone().unwrap_or_default())),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(theme.mono_font_family.clone())
                    .child(crate::views::ellipsis_text(data)),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.pick(index, window, cx)))
    }
}

/// When an event came, after the head: `+1.250s`.
fn at(at: Option<u64>) -> String {
    match at {
        Some(ms) => format!("+{:.3}s", ms as f64 / 1000.),
        None => String::new(),
    }
}

impl Render for EventStream {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.kept.is_none();
        if live {
            let api = self.api.read(cx);
            if let Some(live_stream) = api.live() {
                self.is_sse = live_stream.is_sse();
                self.head_wait_ms = api
                    .sending_since()
                    .map(|since| live_stream.head().saturating_duration_since(since).as_millis() as u64);
                if self.is_sse {
                    self.ai.extend(&live_stream.events);
                }
            } else {
                self.is_sse = false;
                self.head_wait_ms = None;
                self.ai.extend(&[]);
            }
        }
        let ai_summary = self.ai.summary().clone();
        let show_ai_toolbar = self.is_sse && ai_summary.detected;
        let toolbar = show_ai_toolbar.then(|| {
            let metrics = ai_stream_view::format_metrics(&ai_summary, self.head_wait_ms);
            let full_text = ai_summary.full_text();
            ai_stream_view::render_toolbar(
                self.prefer_events,
                metrics,
                full_text,
                cx.listener(|this, picks: &Vec<usize>, _, cx| {
                    this.prefer_events = picks.first() == Some(&1);
                    cx.notify();
                }),
                cx,
            )
        });
        if show_ai_toolbar && !self.prefer_events {
            let body = ai_stream_view::render_body(
                &ai_summary,
                live,
                self.reasoning_open,
                cx.listener(|this, _, _, cx| {
                    this.reasoning_open = !this.reasoning_open;
                    cx.notify();
                }),
                cx,
            );
            return v_flex()
                .size_full()
                .children(toolbar)
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element();
        }
        // The id column, for a stream that gives ids.
        let (count, ids) = {
            let events = self.events(cx);
            let (looked, had) = match self.ids {
                (looked, had) if looked <= events.len() => (looked, had),
                _ => (0, false),
            };
            let had = had || events[looked..].iter().any(|event| event.id.is_some());
            (events.len(), had)
        };
        self.ids = (count, ids);
        // Following the newest while the reader is at it.
        if live && self.scroll.is_scrolled_to_end() != Some(false) {
            self.scroll.scroll_to_bottom();
        }
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, crate::views::design::subtle_hairline(cx));
        if count == 0 {
            let text = if live {
                t!("response.events_waiting")
            } else {
                t!("response.events_none")
            };
            return v_flex()
                .size_full()
                .children(toolbar)
                .child(
                    v_flex()
                        .flex_1()
                        .p_3()
                        .text_sm()
                        .text_color(muted)
                        .child(text.to_string()),
                )
                .into_any_element();
        }
        let list = uniform_list(
            "sse-events",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let events = this.events(cx).get(range.clone()).unwrap_or_default();
                events
                    .iter()
                    .zip(range)
                    .map(|(event, index)| this.row(index, event, ids, cx).into_any_element())
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let header = h_flex()
            .h(row_height(cx))
            .px_3()
            .gap_3()
            .items_center()
            .text_xs()
            .text_color(muted)
            .border_b_1()
            .border_color(border)
            .child(div().w(TIME_W).flex_none().child(t!("response.event_time").to_string()))
            .child(div().w(TYPE_W).flex_none().child(t!("response.event_type").to_string()))
            .when(ids, |this| {
                this.child(div().w(ID_W).flex_none().child(t!("response.event_id").to_string()))
            })
            .child(div().flex_1().child(t!("response.event_data").to_string()));
        v_flex()
            .size_full()
            .children(toolbar)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .child(ScrollBounce::new("sse-events-bounce", &self.scroll, list))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(Scrollbar::new(&self.scroll).axis(ScrollbarAxis::Vertical)),
                    ),
            )
            .when_some(self.picked.as_ref(), |this, picked| {
                this.child(
                    v_flex()
                        .h(relative(0.4))
                        .flex_none()
                        .border_t_1()
                        .border_color(border)
                        .when_some(picked.fields.clone(), |this, fields| {
                            this.child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .border_b_1()
                                    .border_color(border)
                                    .child(fields),
                            )
                        })
                        .child(
                            div().flex_1().min_h_0().child(
                                Editor::new(&picked.data)
                                    .w_full()
                                    .h_full()
                                    .readonly(true)
                                    .bordered(false),
                            ),
                        ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::row_height_for_font;
    use gpui_kit::px;

    #[test]
    fn row_height_scales_with_theme_font_size() {
        assert_eq!(row_height_for_font(px(12.)), 24.);
        assert_eq!(row_height_for_font(px(14.)), 26.);
        assert_eq!(row_height_for_font(px(18.)), 33.);
    }
}
