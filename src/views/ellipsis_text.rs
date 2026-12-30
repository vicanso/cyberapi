//! Single-line text with accurate shaping-based `…` truncation and optional
//! search highlighting.
//!
//! GPUI 0.3's built-in `.truncate()` sums per-glyph advances from `font_id`
//! without fallback font resolution, which underestimates CJK glyphs and clips
//! overflowing labels without inserting `…`. Measuring with `TextSystem::shape_line`
//! and truncating via `gpui_kit::base::plot::label::truncate_text_to_width` keeps
//! ellipsis placement exact across Latin, CJK, and mixed strings.

use cyberapi_core::search::match_range;
use gpui_kit::base::plot::label::truncate_text_to_width;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, LayoutId, Pixels,
    ShapedLine, SharedString, Style, TextAlign, TextRun, TextStyle, Window, px, size,
};
use std::ops::Range;
use std::panic::Location;

/// Normalizes multi-line strings to a single line before `shape_line`, which
/// asserts against embedded newlines.
fn single_line(raw: &str) -> SharedString {
    if !raw.contains(['\n', '\r']) {
        return SharedString::from(raw.to_string());
    }
    let normalized = raw.replace("\r\n", " ").replace(['\n', '\r'], " ");
    SharedString::from(normalized)
}

/// Single-line text element that truncates overflowing content with `…` based
/// on actual shaped text width.
pub(crate) struct EllipsisText {
    text: SharedString,
    highlight: Option<(Range<usize>, Hsla)>,
}

/// Renders single-line text that shrinks to fit and truncates with `…` when
/// wider than its resolved container width.
pub(crate) fn ellipsis_text(text: impl Into<SharedString>) -> EllipsisText {
    let raw: SharedString = text.into();
    EllipsisText {
        text: single_line(raw.as_ref()),
        highlight: None,
    }
}

/// Like [`ellipsis_text`], highlighting the first `match_range` hit for
/// `keyword` (F15.1) when it falls inside the visible prefix.
pub(crate) fn ellipsis_marked(text: &str, keyword: &str, cx: &App) -> EllipsisText {
    let clean = single_line(text);
    let trimmed = keyword.trim();
    let highlight = match_range(clean.as_ref(), trimmed).map(|range| {
        let byte = |at: usize| clean.char_indices().nth(at).map_or(clean.len(), |(byte, _)| byte);
        (byte(range.start)..byte(range.end), cx.theme().yellow.opacity(0.35))
    });
    EllipsisText { text: clean, highlight }
}

pub(crate) struct EllipsisLayout {
    font_size: Pixels,
    line_height: Pixels,
    raw_width: Pixels,
}

fn fit_text(
    text: &SharedString,
    raw_width: Pixels,
    font_size: Pixels,
    bounds_width: Pixels,
    window: &mut Window,
) -> (SharedString, bool) {
    // Allow 0.5px slack for Retina pixel-snapping on shrink-to-fit containers.
    if raw_width <= bounds_width + px(0.5) {
        return (text.clone(), false);
    }
    let shown = truncate_text_to_width(text, font_size, bounds_width.as_f32(), window);
    let truncated = shown != *text;
    (shown, truncated)
}

fn build_runs(
    style: &TextStyle,
    shown: &str,
    truncated: bool,
    highlight: Option<(&Range<usize>, Hsla)>,
) -> Vec<TextRun> {
    if shown.is_empty() {
        return Vec::new();
    }
    let Some((hl, bg)) = highlight else {
        return vec![style.to_run(shown.len())];
    };
    let prefix_len = if truncated {
        shown.strip_suffix('…').map_or(shown.len(), str::len)
    } else {
        shown.len()
    };
    let start = hl.start.min(prefix_len);
    let end = hl.end.min(prefix_len);
    if start >= end {
        return vec![style.to_run(shown.len())];
    }
    let base = style.to_run(0);
    let mut runs = Vec::with_capacity(3);
    if start > 0 {
        runs.push(TextRun {
            len: start,
            ..base.clone()
        });
    }
    runs.push(TextRun {
        len: end - start,
        background_color: Some(bg),
        ..base.clone()
    });
    if end < shown.len() {
        runs.push(TextRun {
            len: shown.len() - end,
            ..base
        });
    }
    runs
}

impl Element for EllipsisText {
    type RequestLayoutState = EllipsisLayout;
    type PrepaintState = Option<ShapedLine>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let text_style = window.text_style();
        let rem = window.rem_size();
        let font_size = text_style.font_size.to_pixels(rem);
        let line_height = window.pixel_snap(text_style.line_height.to_pixels(font_size.into(), rem));
        let raw_width = if self.text.is_empty() {
            px(0.)
        } else {
            let run = text_style.to_run(self.text.len());
            window
                .text_system()
                .shape_line(self.text.clone(), font_size, &[run], None)
                .width
        };
        let natural = raw_width.ceil();
        let layout_id = window.request_measured_layout(Style::default(), move |known, avail, _, _| {
            let width = known.width.unwrap_or_else(|| match avail.width {
                AvailableSpace::Definite(limit) => natural.min(limit.max(px(0.))),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => natural,
            });
            size(width, line_height)
        });
        let _ = cx;
        (
            layout_id,
            EllipsisLayout {
                font_size,
                line_height,
                raw_width,
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        if self.text.is_empty() || bounds.size.width <= px(0.) {
            return None;
        }
        let (shown, truncated) = fit_text(
            &self.text,
            layout.raw_width,
            layout.font_size,
            bounds.size.width,
            window,
        );
        let text_style = window.text_style();
        let hl = self.highlight.as_ref().map(|(range, bg)| (range, *bg));
        let runs = build_runs(&text_style, shown.as_ref(), truncated, hl);
        Some(window.text_system().shape_line(shown, layout.font_size, &runs, None))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(line) = prepaint.as_ref() else {
            return;
        };
        let _ = line.paint_background(bounds.origin, layout.line_height, TextAlign::Left, None, window, cx);
        let _ = line.paint(bounds.origin, layout.line_height, TextAlign::Left, None, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, InteractiveElement as _, ParentElement as _, Render, Styled as _,
        TestAppContext, TestSupportExt as _, div, hsla,
    };

    #[test]
    fn single_line_collapses_newlines_and_preserves_clean_text() {
        assert_eq!(single_line("Users / Get").as_ref(), "Users / Get");
        assert_eq!(
            single_line("Line 1\nLine 2\r\nLine 3\rEnd").as_ref(),
            "Line 1 Line 2 Line 3 End"
        );
    }

    #[test]
    fn build_runs_handles_highlights_before_and_across_truncation() {
        let style = TextStyle::default();
        let bg = hsla(0.15, 0.9, 0.5, 0.35);

        let full = "用户管理接口";
        let start = "用户".len();
        let end = "用户管理".len();
        let full_hl = start..end;
        let runs = build_runs(&style, full, false, Some((&full_hl, bg)));
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].len, start);
        assert_eq!(runs[0].background_color, None);
        assert_eq!(runs[1].len, end - start);
        assert_eq!(runs[1].background_color, Some(bg));
        assert_eq!(runs[2].len, full.len() - end);
        assert_eq!(runs[2].background_color, None);

        // Truncated inside highlighted range: stop highlight before trailing ellipsis.
        let clipped = "用户管…";
        let clipped_runs = build_runs(&style, clipped, true, Some((&full_hl, bg)));
        assert_eq!(clipped_runs.iter().map(|r| r.len).sum::<usize>(), clipped.len());
        assert_eq!(clipped_runs.len(), 3);
        assert_eq!(clipped_runs[1].len, "管".len());
        assert_eq!(clipped_runs[1].background_color, Some(bg));
        assert_eq!(clipped_runs[2].len, "…".len());
        assert_eq!(clipped_runs[2].background_color, None);

        // Only ellipsis fits: no highlight run and lengths sum to ellipsis length.
        let only_ellipsis = "…";
        let min_runs = build_runs(&style, only_ellipsis, true, Some((&full_hl, bg)));
        assert_eq!(min_runs.len(), 1);
        assert_eq!(min_runs[0].len, only_ellipsis.len());
        assert_eq!(min_runs[0].background_color, None);
    }

    struct Showcase;

    impl Render for Showcase {
        fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div().id("short-wrap").flex().child(
                        div()
                            .id("short-pill")
                            .test_support()
                            .max_w(px(200.))
                            .overflow_hidden()
                            .child(ellipsis_text("Hi")),
                    ),
                )
                .child(
                    div()
                        .id("long-box")
                        .test_support()
                        .w(px(90.))
                        .overflow_hidden()
                        .child(ellipsis_marked(
                            "用户权限校验与长中文描述混合文本截断验证",
                            "长中文",
                            cx,
                        )),
                )
        }
    }

    #[gpui_kit::test]
    async fn ellipsis_text_sizes_shrink_wrapped_pills_and_truncates_cjk(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let window: AnyWindowHandle = cx
            .open_window(size(px(320.), px(200.)), |window, cx| {
                let view = cx.new(|_| Showcase);
                Root::new(view, window, cx)
            })
            .into();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let short = window.find("short-pill").bounds().size.width;
            let long = window.find("long-box").bounds().size.width;
            assert!(
                short > px(0.) && short < px(60.),
                "short shrink-to-fit width was {short:?}"
            );
            assert_eq!(long, px(90.));

            let text = SharedString::from("用户权限校验与长中文描述混合文本截断验证");
            let font_size = px(14.);
            let run = TextStyle::default().to_run(text.len());
            let raw_width = window
                .text_system()
                .shape_line(text.clone(), font_size, &[run], None)
                .width;
            let (shown, truncated) = fit_text(&text, raw_width, font_size, px(90.), window);
            assert!(truncated);
            assert!(shown.ends_with('…'), "expected ellipsis, got {shown:?}");
        })
        .expect("window open");
    }
}
