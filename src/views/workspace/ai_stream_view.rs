//! Renders the aggregated AI LLM streaming response view inside [`super::event_stream::EventStream`]:
//! model/TTFT/tok-s/usage toolbar, collapsible thinking section, selectable Markdown
//! assistant output, and formatted tool calls.

use cyberapi_core::ai_stream::{AiStreamSummary, AiToolCall};
use cyberapi_core::format;
use cyberapi_core::response::{format_duration, format_size};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, rems,
};
use rust_i18n::t;
use std::time::Duration;

const AI_DISPLAY_LIMIT: usize = 256 * 1024;

/// Formats concise metric chips for the AI toolbar.
pub(super) fn format_metrics(summary: &AiStreamSummary, head_wait_ms: Option<u64>) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(model) = summary.model.as_deref().filter(|m| !m.is_empty()) {
        parts.push(model.to_string());
    }
    if let Some(ttft) = summary.ttft_ms(head_wait_ms) {
        let time = format_duration(Duration::from_millis(ttft));
        parts.push(t!("response.ai_ttft", time = time).to_string());
    }
    if let Some((rate, is_tokens)) = summary.rate() {
        let formatted = format!("{rate:.1}");
        let chip = if is_tokens {
            t!("response.ai_tok_per_sec", rate = formatted)
        } else {
            t!("response.ai_chunks_per_sec", rate = formatted)
        };
        parts.push(chip.to_string());
    }
    match (summary.usage.input_tokens, summary.usage.output_tokens) {
        (Some(input), Some(output)) => {
            parts.push(t!("response.ai_tokens", input = input, output = output).to_string());
        }
        (None, Some(output)) => {
            parts.push(t!("response.ai_tokens_out", output = output).to_string());
        }
        _ => {}
    }
    if let Some(reason) = summary.finish_reason.as_deref().filter(|r| !r.is_empty()) {
        parts.push(reason.to_string());
    }
    parts
}

/// Renders the slim `[ AI | Events ]` mode bar with metrics and primary copy action.
pub(super) fn render_toolbar(
    prefer_events: bool,
    metrics: Vec<String>,
    full_text: String,
    on_mode: impl Fn(&Vec<usize>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let mode_switch = [t!("response.ai_view"), t!("response.events")]
        .into_iter()
        .enumerate()
        .fold(
            crate::views::design::compact_button_group(ButtonGroup::new("event-stream-mode")),
            |group, (index, label)| {
                group.child(
                    crate::views::design::compact_button(Button::new(("event-stream-mode", index)))
                        .label(label.to_string())
                        .selected((index == 1) == prefer_events),
                )
            },
        )
        .on_click(on_mode);

    let copy_empty = full_text.is_empty();
    let metrics_text = metrics.join(" · ");

    h_flex()
        .min_h(px(34.))
        .h(rems(2.4))
        .px_3()
        .gap_2()
        .items_center()
        .border_b_1()
        .border_color(crate::views::design::subtle_hairline(cx))
        .child(div().flex_none().child(mode_switch))
        .child(
            h_flex()
                .flex_1()
                .flex_basis(px(0.))
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .when(!metrics_text.is_empty(), |this| {
                    this.child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(muted)
                            .font_features(crate::views::design::tabular_nums())
                            .child(crate::views::ellipsis_text(metrics_text)),
                    )
                }),
        )
        .child(
            crate::views::design::compact_icon_button(Button::new("ai-stream-copy").ghost())
                .icon(IconName::Copy)
                .tooltip(t!("response.ai_copy").to_string())
                .disabled(copy_empty)
                .on_click(move |_, window, cx| copy_with_toast(full_text.clone(), window, cx)),
        )
        .into_any_element()
}

/// Renders the scrollable AI response view (thinking, Markdown answer, tool calls).
pub(super) fn render_body(
    summary: &AiStreamSummary,
    live: bool,
    reasoning_open: bool,
    on_toggle_reasoning: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let waiting = live && summary.content.is_empty() && summary.reasoning.is_empty() && summary.tool_calls.is_empty();

    let mut body = v_flex()
        .id("ai-stream-body")
        .size_full()
        .overflow_y_scrollbar()
        .px_3()
        .py_3()
        .gap_3();

    if waiting {
        body = body.child(
            div()
                .text_sm()
                .text_color(muted)
                .child(t!("response.ai_waiting").to_string()),
        );
    }
    if !summary.reasoning.is_empty() {
        body = body.child(render_reasoning(
            &summary.reasoning,
            reasoning_open,
            on_toggle_reasoning,
            cx,
        ));
    }
    if !summary.content.is_empty() {
        let (shown, clipped) = clip_preview(&summary.content);
        body = body.child(
            v_flex()
                .w_full()
                .gap_1()
                .when(clipped, |this| this.child(render_clipped_note(shown.len(), muted)))
                .child(render_markdown_blocks("ai-content-md", shown)),
        );
    }
    if !summary.tool_calls.is_empty() {
        body = body.child(render_tool_calls(&summary.tool_calls, cx));
    }
    body.into_any_element()
}

fn render_reasoning(
    reasoning: &str,
    open: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (border, muted, hover, radius, bg) = (
        theme.border,
        theme.muted_foreground,
        theme.accent,
        theme.radius,
        theme.muted.opacity(0.45),
    );
    let wash = crate::views::design::active_wash(cx);
    let full = reasoning.to_string();
    let (shown, clipped) = clip_preview(reasoning);
    let chevron = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };

    v_flex()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
        .child(
            h_flex()
                .px_1p5()
                .py_1()
                .gap_2()
                .items_center()
                .child(
                    h_flex()
                        .id("ai-reasoning-toggle")
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .overflow_hidden()
                        .gap_1p5()
                        .px_1p5()
                        .py_0p5()
                        .rounded(radius)
                        .items_center()
                        .hover(move |s| s.bg(hover))
                        .active(move |s| s.bg(wash))
                        .on_click(on_toggle)
                        .child(Icon::new(chevron).xsmall().text_color(muted))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .font_semibold()
                                .text_color(muted)
                                .child(t!("response.ai_reasoning").to_string()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_xs()
                                .text_color(muted)
                                .font_features(crate::views::design::tabular_nums())
                                .child(crate::views::ellipsis_text(format_size(reasoning.len() as u64))),
                        ),
                )
                .child(
                    Button::new("ai-reasoning-copy")
                        .ghost()
                        .small()
                        .icon(IconName::Copy)
                        .tooltip(t!("response.ai_copy_reasoning").to_string())
                        .on_click(move |_, window, cx| copy_with_toast(full.clone(), window, cx)),
                ),
        )
        .when(open, |this| {
            this.child(
                v_flex()
                    .px_2p5()
                    .pb_2()
                    .gap_1()
                    .when(clipped, |this| this.child(render_clipped_note(shown.len(), muted)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(render_markdown_blocks("ai-reasoning-md", shown)),
                    ),
            )
        })
        .into_any_element()
}

fn render_tool_calls(calls: &[AiToolCall], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (border, muted, mono) = (theme.border, theme.muted_foreground, theme.mono_font_family.clone());
    let cards: Vec<AnyElement> = calls
        .iter()
        .enumerate()
        .map(|(idx, tc)| {
            let pretty = serde_json::from_str::<serde_json::Value>(&tc.arguments)
                .map(|val| format::json(&val))
                .unwrap_or_else(|_| tc.arguments.clone());
            let (shown, clipped) = clip_preview(&pretty);
            let copied = tc.arguments.clone();
            let fenced = format!("````json\n{shown}\n````");

            v_flex()
                .rounded_md()
                .border_1()
                .border_color(border)
                .p_2p5()
                .gap_1p5()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            h_flex()
                                .flex_1()
                                .flex_basis(px(0.))
                                .min_w_0()
                                .overflow_hidden()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_initial()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_xs()
                                        .font_family(mono.clone())
                                        .font_semibold()
                                        .child(crate::views::ellipsis_text(tc.name.clone())),
                                )
                                .when(!tc.id.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .flex_initial()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_xs()
                                            .font_family(mono.clone())
                                            .text_color(muted)
                                            .child(crate::views::ellipsis_text(tc.id.clone())),
                                    )
                                }),
                        )
                        .child(
                            Button::new(("ai-tool-copy", idx))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(SharedString::from(t!("common.copy").to_string()))
                                .disabled(copied.is_empty())
                                .on_click(move |_, window, cx| copy_with_toast(copied.clone(), window, cx)),
                        ),
                )
                .when(clipped, |this| this.child(render_clipped_note(shown.len(), muted)))
                .child(
                    div()
                        .text_xs()
                        .child(TextView::markdown(("ai-tool-args", idx), fenced).selectable(true)),
                )
                .into_any_element()
        })
        .collect();

    v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(t!("response.ai_tool_calls").to_string()),
        )
        .children(cards)
        .into_any_element()
}

fn render_markdown_blocks(id_prefix: &'static str, text: &str) -> AnyElement {
    let blocks = split_markdown_blocks(text);
    v_flex()
        .w_full()
        .gap(rems(0.75))
        .children(blocks.into_iter().enumerate().map(|(idx, block)| {
            div()
                .w_full()
                .child(TextView::markdown((id_prefix, idx), block.to_string()).selectable(true))
        }))
        .into_any_element()
}

/// Splits accumulated Markdown text at `\n\n` (or `\r\n\r\n`) boundaries
/// outside fenced code blocks (```` ``` ```` / `~~~`).
///
/// Completed blocks keep stable slices and element IDs during live streaming so
/// `TextView::markdown` skips re-parsing prior blocks and only re-parses the
/// active trailing segment as new chunks arrive.
pub(super) fn split_markdown_blocks(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut blocks = Vec::new();
    let mut block_start = 0;
    let mut pos = 0;
    let mut fence: Option<(u8, usize)> = None;

    while pos < len {
        let line_start = pos;
        let mut line_end = pos;
        while line_end < len && bytes[line_end] != b'\n' {
            line_end += 1;
        }
        let content_end = if line_end > line_start && bytes[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        let next_pos = if line_end < len && bytes[line_end] == b'\n' {
            line_end + 1
        } else {
            len
        };

        update_fence_state(&text[line_start..content_end], &mut fence);

        if fence.is_none() && line_end < len {
            let blank_end = if next_pos < len && bytes[next_pos] == b'\n' {
                Some(next_pos + 1)
            } else if next_pos + 1 < len && bytes[next_pos] == b'\r' && bytes[next_pos + 1] == b'\n' {
                Some(next_pos + 2)
            } else {
                None
            };
            if let Some(mut sep_end) = blank_end {
                while sep_end < len {
                    if bytes[sep_end] == b'\n' {
                        sep_end += 1;
                    } else if sep_end + 1 < len && bytes[sep_end] == b'\r' && bytes[sep_end + 1] == b'\n' {
                        sep_end += 2;
                    } else {
                        break;
                    }
                }
                let block = &text[block_start..content_end];
                if !block.trim().is_empty() {
                    blocks.push(block);
                }
                block_start = sep_end;
                pos = sep_end;
                continue;
            }
        }
        pos = next_pos;
    }

    if block_start < len {
        let tail = &text[block_start..];
        if !tail.trim().is_empty() {
            blocks.push(tail);
        }
    }
    blocks
}

fn update_fence_state(line: &str, fence: &mut Option<(u8, usize)>) {
    let bytes = line.as_bytes();
    let leading_spaces = bytes.iter().take_while(|&&b| b == b' ').count();
    if leading_spaces > 3 {
        return;
    }
    let rest = &bytes[leading_spaces..];
    match *fence {
        None => {
            let Some(&ch) = rest.first() else {
                return;
            };
            if ch != b'`' && ch != b'~' {
                return;
            }
            let count = rest.iter().take_while(|&&b| b == ch).count();
            if count < 3 {
                return;
            }
            // Backtick fence info strings cannot contain backticks (CommonMark §4.5),
            // so inline spans like ```code``` on a line do not open a fence.
            if ch == b'`' && rest[count..].contains(&b'`') {
                return;
            }
            *fence = Some((ch, count));
        }
        Some((open_ch, open_len)) => {
            let count = rest.iter().take_while(|&&b| b == open_ch).count();
            if count >= open_len && rest[count..].iter().all(|b| *b == b' ' || *b == b'\t') {
                *fence = None;
            }
        }
    }
}

fn clip_preview(text: &str) -> (&str, bool) {
    let clipped = text.len() > AI_DISPLAY_LIMIT;
    (&text[..text.floor_char_boundary(AI_DISPLAY_LIMIT)], clipped)
}

fn render_clipped_note(shown_len: usize, muted: Hsla) -> AnyElement {
    div()
        .text_xs()
        .text_color(muted)
        .child(t!("response.ai_clipped", size = format_size(shown_len as u64)).to_string())
        .into_any_element()
}

fn copy_with_toast(text: String, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    window.push_notification(Notification::success(t!("common.copied").to_string()), cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::{AppStore, WorkspaceState};
    use crate::views::workspace::event_stream::EventStream;
    use cyberapi_core::model::{HttpMethod, HttpRequest};
    use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
    use cyberapi_core::response::{HttpResponse, HttpStats, StreamEnd, StreamInfo};
    use cyberapi_core::template::NoFiles;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, size};
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    fn setup_event_stream(cx: &mut TestAppContext) -> (Entity<EventStream>, AnyWindowHandle) {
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
        .expect("create collection");
        let inserted = pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "chat".into()))
            .expect("create api");
        let api_id = inserted.item.id;
        pollster::block_on(storage.tree().save_request(
            collection.id.clone(),
            api_id.clone(),
            HttpRequest {
                method: HttpMethod::Post,
                uri: "https://example.test/v1/chat/completions".into(),
                ..Default::default()
            },
        ))
        .expect("save request");
        let sender = Sender {
            storage,
            engine: Arc::new(NoEngine),
            files: Arc::new(NoFiles("no files in tests")),
            env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
            op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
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
        let api = workspace.read_with(cx, |ws, _| ws.api().expect("selected api").clone());

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(720.), px(540.)), |window, cx| {
                let stream = cx.new(|cx| EventStream::new(api.clone(), cx));
                view = Some(stream.clone());
                Root::new(stream, window, cx)
            })
            .into();
        cx.run_until_parked();
        (view.expect("event stream"), window)
    }

    #[test]
    fn metrics_formats_model_ttft_rate_tokens_and_finish_reason() {
        let summary = AiStreamSummary {
            detected: true,
            provider: Some("OpenAI"),
            model: Some("deepseek-chat".into()),
            finish_reason: Some("stop".into()),
            content: "hello".into(),
            chunks: 5,
            first_chunk_at_ms: Some(150),
            last_chunk_at_ms: Some(1150),
            usage: cyberapi_core::ai_stream::AiUsage {
                input_tokens: Some(12),
                output_tokens: Some(50),
                ..Default::default()
            },
            ..Default::default()
        };
        let chips = format_metrics(&summary, Some(100));
        assert_eq!(chips[0], "deepseek-chat");
        assert!(chips.iter().any(|c| c.contains("250 ms")));
        assert!(chips.iter().any(|c| c.contains("50.0 tok/s")));
        assert!(chips.iter().any(|c| c.contains("12") && c.contains("50")));
        assert_eq!(chips.last().map(String::as_str), Some("stop"));
    }

    #[gpui_kit::test]
    async fn event_stream_renders_ai_view_toggles_modes_and_ignores_plain_sse(cx: &mut TestAppContext) {
        let (stream, window) = setup_event_stream(cx);

        let body = concat!(
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"content\":\"# Answer\\n\\n- item 1\"}}]}\n\n",
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"search\",\"arguments\":\"{\\\"q\\\":\\\"rust\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-reasoner\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":20}}\n\n",
            "data: [DONE]\n\n"
        )
        .as_bytes()
        .to_vec();
        let len = body.len() as u64;
        let ai_response = HttpResponse {
            id: "resp-ai".into(),
            status: Some(200),
            headers: vec![("content-type".into(), "text/event-stream; charset=utf-8".into())],
            body,
            stats: HttpStats {
                server_processing: Duration::from_millis(120),
                ..Default::default()
            },
            stream: Some(StreamInfo {
                arrivals: vec![(len / 2, 50), (len, 450)],
                ended: StreamEnd::Closed,
            }),
            ..Default::default()
        };

        cx.update_window(window, |_, window, cx| {
            stream.update(cx, |s, cx| s.show(&ai_response, cx));
            window.render_frame(cx);
            assert!(stream.read(cx).ai_detected());
            assert!(!stream.read(cx).prefers_events());
            assert!(stream.read(cx).is_reasoning_open());

            stream.update(cx, |s, cx| s.set_reasoning_open(false, cx));
            window.render_frame(cx);
            assert!(!stream.read(cx).is_reasoning_open());

            stream.update(cx, |s, cx| s.set_prefer_events(true, cx));
            window.render_frame(cx);
            assert!(stream.read(cx).prefers_events());
        })
        .expect("render AI SSE response");

        let plain_response = HttpResponse {
            id: "resp-plain".into(),
            status: Some(200),
            headers: vec![("content-type".into(), "text/event-stream".into())],
            body: b"event: tick\ndata: {\"step\":1}\n\n".to_vec(),
            ..Default::default()
        };
        cx.update_window(window, |_, window, cx| {
            stream.update(cx, |s, cx| s.show(&plain_response, cx));
            window.render_frame(cx);
            assert!(!stream.read(cx).ai_detected());
        })
        .expect("render plain SSE response");
    }

    #[test]
    fn split_markdown_blocks_preserves_content_and_respects_code_fences() {
        assert!(split_markdown_blocks("").is_empty());
        assert!(split_markdown_blocks("\n\n  \n\n").is_empty());

        let doc = "# Heading\n\nParagraph 1\nwith soft break\n\n```rust\nfn main() {\n\n    println!(\"hi\");\n}\n```\n\n~~~text\ninside tilde\n\n```still inside```\n\nend tilde\n~~~\n\nTail";
        let blocks = split_markdown_blocks(doc);
        assert_eq!(
            blocks,
            vec![
                "# Heading",
                "Paragraph 1\nwith soft break",
                "```rust\nfn main() {\n\n    println!(\"hi\");\n}\n```",
                "~~~text\ninside tilde\n\n```still inside```\n\nend tilde\n~~~",
                "Tail",
            ]
        );
        assert_eq!(blocks.join("\n\n"), doc);
    }

    #[test]
    fn split_markdown_blocks_never_breaks_unclosed_fences_or_nested_fences() {
        let unclosed_backtick = "Intro\n\n```python\ndef a():\n\n    return 1\n\ndef b():\n    return 2";
        let blocks = split_markdown_blocks(unclosed_backtick);
        assert_eq!(
            blocks,
            vec!["Intro", "```python\ndef a():\n\n    return 1\n\ndef b():\n    return 2",]
        );
        assert_eq!(blocks.join("\n\n"), unclosed_backtick);

        let unclosed_tilde = "Intro\r\n\r\n~~~\r\nline 1\r\n\r\nline 2";
        let tilde_blocks = split_markdown_blocks(unclosed_tilde);
        assert_eq!(tilde_blocks, vec!["Intro", "~~~\r\nline 1\r\n\r\nline 2"]);

        let nested = "````md\n```rust\nlet x = 1;\n```\n\nstill in outer fence\n````\n\nAfter";
        let nested_blocks = split_markdown_blocks(nested);
        assert_eq!(
            nested_blocks,
            vec![
                "````md\n```rust\nlet x = 1;\n```\n\nstill in outer fence\n````",
                "After",
            ]
        );
        assert_eq!(nested_blocks.join("\n\n"), nested);

        let inline_ticks = "```inline``` at start\n\nSecond block";
        assert_eq!(
            split_markdown_blocks(inline_ticks),
            vec!["```inline``` at start", "Second block"]
        );
    }

    #[test]
    fn split_markdown_blocks_keeps_completed_prefixes_stable_while_streaming() {
        let chunks = [
            "# Title\n\n",
            "First para\n\n",
            "```rust\nfn x() {\n\n",
            "    let a = 1;\n}\n```\n\n",
            "Done",
        ];
        let mut acc = String::new();
        let mut prev_closed: Vec<String> = Vec::new();
        for (step, chunk) in chunks.iter().enumerate() {
            acc.push_str(chunk);
            let blocks = split_markdown_blocks(&acc);
            for (idx, expected) in prev_closed.iter().enumerate() {
                assert_eq!(blocks[idx], expected, "completed block {idx} mutated at step {step}");
            }
            if step == 3 {
                assert_eq!(blocks.len(), 3);
                assert_eq!(blocks[2], "```rust\nfn x() {\n\n    let a = 1;\n}\n```");
            }
            if blocks.len() > 1 {
                prev_closed = blocks[..blocks.len() - 1].iter().map(|s| (*s).to_string()).collect();
            }
        }
        assert_eq!(
            split_markdown_blocks(&acc),
            vec![
                "# Title",
                "First para",
                "```rust\nfn x() {\n\n    let a = 1;\n}\n```",
                "Done",
            ]
        );
    }

    #[gpui_kit::test]
    async fn event_stream_renders_multi_block_markdown_with_fences_and_reasoning(cx: &mut TestAppContext) {
        let (stream, window) = setup_event_stream(cx);

        let body = concat!(
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Step 1\\n\\nStep 2\"}}]}\n\n",
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"content\":\"# Answer\\n\\n```rust\\nfn main() {\\n\\n    println!(\\\"ok\\\");\\n}\\n```\\n\\nTail\"}}]}\n\n",
            "data: [DONE]\n\n"
        )
        .as_bytes()
        .to_vec();
        let response = HttpResponse {
            id: "resp-ai-blocks".into(),
            status: Some(200),
            headers: vec![("content-type".into(), "text/event-stream; charset=utf-8".into())],
            body,
            ..Default::default()
        };

        cx.update_window(window, |_, window, cx| {
            stream.update(cx, |s, cx| s.show(&response, cx));
            window.render_frame(cx);
            assert!(stream.read(cx).ai_detected());
            assert!(stream.read(cx).is_reasoning_open());
        })
        .expect("render multi-block AI SSE response");
    }
}
