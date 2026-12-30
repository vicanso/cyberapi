//! Image preview, zoom controls, hex/bytes viewer, and image view switcher.

use super::body::fill;
use super::note;
use super::summary::body_size;
use cyberapi_core::media::ImageType;
use cyberapi_core::response::{HttpResponse, format_size};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ImageFormat, ImageSource, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img, px, rems,
};
use rust_i18n::t;

/// The scales an image steps through, of its own size (F7.4).
const ZOOMS: [f32; 10] = [0.1, 0.25, 0.5, 0.75, 1., 1.5, 2., 3., 4., 8.];

impl super::ResponsePanel {
    /// A body that is not text: what it is and what can be done with it,
    /// then its bytes as hex.
    pub(super) fn render_bytes(&self, about: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .when(self.searching, |this| this.child(self.render_search(&self.body, cx)))
            .child(about)
            .when_some(self.clipped, |this, shown| {
                let text = t!("response.clipped", size = format_size(shown as u64)).to_string();
                this.child(note(text, Vec::new(), cx))
            })
            .child(fill(self.render_editor()))
            .into_any_element()
    }

    /// F7.4: the picture, fitted to the panel or at a scale of its own
    /// size, under its format and size; or its bytes in its place.
    pub(super) fn render_image(&self, response: &HttpResponse, cx: &mut Context<Self>) -> AnyElement {
        let Some(image) = self.image.clone() else {
            return div().into_any_element();
        };
        if self.image_raw {
            return v_flex()
                .size_full()
                .when(self.searching, |this| this.child(self.render_search(&self.body, cx)))
                .when_some(self.clipped, |this, shown| {
                    let text = t!("response.clipped", size = format_size(shown as u64)).to_string();
                    this.child(note(text, Vec::new(), cx))
                })
                .child(fill(self.render_editor()))
                .into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let kind = response.image_type().unwrap_or(ImageType::Other);
        let size = response.image_size();
        let about = match size {
            Some((width, height)) => format!("{} · {width} × {height} · {}", kind.label(), body_size(response)),
            None => format!("{} · {}", kind.label(), body_size(response)),
        };
        let picture = img(ImageSource::Image(image)).with_fallback(move || {
            div()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child(t!("response.image_broken").to_string())
                .into_any_element()
        });
        let view = match (self.zoom, size) {
            (Some(scale), Some((width, height))) => {
                let (width, height) = (px(width as f32 * scale), px(height as f32 * scale));
                // As big as the picture and its margin, so both ways scroll.
                // The kit's `overflow_scrollbar` did not take the wheel here.
                let margin = px(12.);
                div()
                    .size_full()
                    .relative()
                    .child(
                        div()
                            .id("response-image")
                            .size_full()
                            .overflow_scroll()
                            .track_scroll(&self.image_scroll)
                            .child(
                                div()
                                    .flex_none()
                                    .w(width + margin * 2.)
                                    .h(height + margin * 2.)
                                    .p(margin)
                                    .child(picture.size_full()),
                            ),
                    )
                    .child(
                        div().absolute().inset_0().child(
                            Scrollbar::new(&self.image_scroll)
                                .axis(ScrollbarAxis::Both)
                                .viewport_from_layout(),
                        ),
                    )
                    .into_any_element()
            }
            _ => div()
                .size_full()
                .p_3()
                .flex()
                .items_start()
                .justify_center()
                .child(picture.max_w_full().max_h_full())
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .min_h(px(34.))
                    .h(rems(2.4))
                    .px_3()
                    .gap_2()
                    .items_center()
                    .flex_none()
                    .border_b_1()
                    .border_color(crate::views::design::subtle_hairline(cx))
                    .text_xs()
                    .text_color(muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(crate::views::ellipsis_text(about)),
                    )
                    // Its own size is what a scale is of: without it, fitted only.
                    .children(size.map(|_| self.render_zoom(cx))),
            )
            .child(div().flex_1().min_h_0().child(view))
            .into_any_element()
    }

    /// Smaller, larger, and between fitted and its own size.
    fn render_zoom(&self, cx: &mut Context<Self>) -> AnyElement {
        let scale = self.zoom.unwrap_or(1.);
        let (smallest, largest) = (ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
        let (label, tooltip) = match self.zoom {
            None => (
                t!("response.zoom_fit").to_string(),
                t!("response.zoom_actual").to_string(),
            ),
            Some(scale) => (
                format!("{}%", (scale * 100.).round()),
                t!("response.zoom_to_fit").to_string(),
            ),
        };
        h_flex()
            .gap_0p5()
            .items_center()
            .child(
                Button::new("response-zoom-out")
                    .ghost()
                    .small()
                    .icon(IconName::Minus)
                    .tooltip(t!("response.zoom_out").to_string())
                    .disabled(self.zoom.is_some() && scale <= smallest)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = Some(zoom_step(this.zoom.unwrap_or(1.), false));
                        cx.notify();
                    })),
            )
            .child(
                Button::new("response-zoom")
                    .ghost()
                    .small()
                    .label(label)
                    .tooltip(tooltip)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = match this.zoom {
                            Some(_) => None,
                            None => Some(1.),
                        };
                        cx.notify();
                    })),
            )
            .child(
                Button::new("response-zoom-in")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .tooltip(t!("response.zoom_in").to_string())
                    .disabled(scale >= largest)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom = Some(zoom_step(this.zoom.unwrap_or(1.), true));
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

/// F7.4 for the formats an image element can draw.
pub(super) fn image_format(kind: ImageType) -> Option<ImageFormat> {
    match kind {
        ImageType::Png => Some(ImageFormat::Png),
        ImageType::Jpeg => Some(ImageFormat::Jpeg),
        ImageType::Gif => Some(ImageFormat::Gif),
        ImageType::Webp => Some(ImageFormat::Webp),
        ImageType::Svg => Some(ImageFormat::Svg),
        ImageType::Bmp => Some(ImageFormat::Bmp),
        ImageType::Tiff => Some(ImageFormat::Tiff),
        ImageType::Ico => Some(ImageFormat::Ico),
        ImageType::Pnm => Some(ImageFormat::Pnm),
        ImageType::Avif | ImageType::Heic | ImageType::Other => None,
    }
}

/// The next scale of [`ZOOMS`] past `scale`, larger or smaller.
fn zoom_step(scale: f32, larger: bool) -> f32 {
    let next = if larger {
        ZOOMS.iter().find(|step| **step > scale + f32::EPSILON)
    } else {
        ZOOMS.iter().rev().find(|step| **step < scale - f32::EPSILON)
    };
    next.copied().unwrap_or(scale)
}

/// The image, or its bytes (an SVG's text) in its place.
pub(super) fn image_view_switch(
    raw: bool,
    on_click: impl Fn(&Vec<usize>, &mut Window, &mut App) + 'static,
) -> ButtonGroup {
    ButtonGroup::new("response-image-view")
        .compact()
        .small()
        .outline()
        .child(
            Button::new(("response-image-view", 0usize))
                .label(t!("response.image_view").to_string())
                .selected(!raw),
        )
        .child(
            Button::new(("response-image-view", 1usize))
                .label(t!("editor.json_view_raw").to_string())
                .selected(raw),
        )
        .on_click(on_click)
}
