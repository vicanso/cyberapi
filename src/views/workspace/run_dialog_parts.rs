//! Shared layout/formatting helpers for the runner dialog and plan editor.

use super::response_panel::HistoryRow;
use crate::views::design;
use cyberapi_core::run::DataError;
use cyberapi_service::StepResult;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{AnyElement, App, Entity, IntoElement as _, ParentElement as _, Styled as _, Window, div, px, rems};
use rust_i18n::t;

pub(super) fn render_options_row(
    delay_ms: &Entity<InputState>,
    retries: &Entity<InputState>,
    bail: bool,
    bail_id: &'static str,
    on_toggle_bail: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .flex_wrap()
        .gap_2()
        .items_center()
        .text_sm()
        .child(t!("run.delay_ms").to_string())
        .child(div().w(rems(5.5)).child(design::form_input(Input::new(delay_ms))))
        .child(div().text_xs().text_color(muted).child("ms"))
        .child(div().w(px(12.)))
        .child(t!("run.retries").to_string())
        .child(div().w(rems(4.4)).child(design::form_input(Input::new(retries))))
        .child(div().w(px(12.)))
        .child(
            Checkbox::new(bail_id)
                .checked(bail)
                .label(t!("run.bail").to_string())
                .on_click(move |_, window, cx| on_toggle_bail(window, cx)),
        )
        .into_any_element()
}

pub(super) fn parse_bounded_u32(input: &Entity<InputState>, most: u32, cx: &App) -> Result<u32, String> {
    let text = input.read(cx).value().trim().to_string();
    if text.is_empty() {
        return Ok(0);
    }
    text.parse::<u32>()
        .ok()
        .filter(|value| *value <= most)
        .ok_or_else(|| t!("run.bad_number", most = most).to_string())
}

pub(super) fn render_row_body(
    result: &StepResult,
    name: &str,
    notes: &mut Vec<(String, gpui_kit::Hsla)>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, danger) = (theme.muted_foreground, theme.danger);
    match &result.response {
        Ok(response) => {
            if let Some(error) = &response.error {
                notes.push((error.clone(), danger));
            }
            let today = jiff::ZonedDateTime::now().date();
            HistoryRow::of(response, today, cx)
                .render(Some(name), Some(640.), cx)
                .into_any_element()
        }
        Err(why) => {
            let (label, color) = if result.is_skipped() {
                (t!("run.skipped_step").to_string(), muted)
            } else {
                (t!("run.not_sent").to_string(), danger)
            };
            v_flex()
                .child(
                    h_flex()
                        .gap_3()
                        .child(div().font_semibold().text_color(color).child(label))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .child(crate::views::ellipsis_text(name.to_string())),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .text_color(color)
                        .child(crate::views::ellipsis_text(why.clone())),
                )
                .into_any_element()
        }
    }
}

pub(super) fn data_error(error: &DataError) -> String {
    match error {
        DataError::Json { message } => t!("run.data_json", why = message).to_string(),
        DataError::NotRows => t!("run.data_not_rows").to_string(),
        DataError::Quote { line } => t!("run.data_quote", line = line).to_string(),
        DataError::Width { line, found, named } => {
            t!("run.data_width", line = line, found = found, named = named).to_string()
        }
    }
}
