//! A5 / ADR 0003: persisted session runtime variables section rendered inside
//! [`super::variables_dialog::VariablesEditor`].

use crate::states::{RuntimeVarRow, WorkspaceState};
use cyberapi_core::mcp::secret_name;
use cyberapi_core::secrets;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, Context, Entity, IntoElement as _, ParentElement as _, Styled as _, div, rems};
use rust_i18n::t;

/// Returns whether a runtime variable row should be masked unless explicitly
/// revealed by the reader.
fn is_sensitive(row: &RuntimeVarRow, secret_values: &secrets::SecretValues) -> bool {
    secret_name(&row.name)
        || secret_values
            .0
            .values()
            .any(|secret| !secret.is_empty() && secret == &row.value)
}

/// Renders the header row (title, optional secret reveal toggle, and clear button).
fn render_runtime_header<V: gpui_kit::Render>(
    workspace: &Entity<WorkspaceState>,
    any_sensitive: bool,
    reveal: bool,
    on_toggle_reveal: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let ws_for_clear = workspace.clone();
    h_flex()
        .justify_between()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(t!("variables.runtime_title").to_string()),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .when(any_sensitive, |actions| {
                    let (icon, tip) = if reveal {
                        (IconName::EyeOff, t!("variables.runtime_hide").to_string())
                    } else {
                        (IconName::Eye, t!("variables.runtime_reveal").to_string())
                    };
                    actions.child(
                        crate::views::design::compact_icon_button(Button::new("runtime-reveal-toggle").ghost())
                            .icon(icon)
                            .tooltip(tip)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                on_toggle_reveal(this, cx);
                            })),
                    )
                })
                .child(
                    crate::views::design::compact_button(Button::new("clear-runtime-vars").ghost())
                        .label(t!("variables.clear_runtime").to_string())
                        .on_click(move |_, _, cx| {
                            ws_for_clear.update(cx, |ws, cx| ws.clear_runtime_vars(cx));
                        }),
                ),
        )
        .into_any_element()
}

/// Renders the persisted session runtime variables section for `Custom` and
/// `Environment` variable categories.
pub(super) fn render_runtime_vars_section<V: gpui_kit::Render>(
    workspace: &Entity<WorkspaceState>,
    reveal: bool,
    on_toggle_reveal: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let theme = cx.theme();
    let (border, foreground, muted, mono) = (
        theme.border,
        theme.foreground,
        theme.muted_foreground,
        theme.mono_font_family.clone(),
    );
    let (rows, secret_values, sources) = {
        let ws = workspace.read(cx);
        let list = ws.runtime_rows();
        if list.is_empty() {
            return None;
        }
        let secret_values = ws.secrets();
        let sources: Vec<String> = list
            .iter()
            .map(|row| match &row.api {
                Some(api_id) => t!("variables.session_extracted_from", api = ws.api_display_name(api_id)).to_string(),
                None => t!("variables.runtime_from_script").to_string(),
            })
            .collect();
        (list, secret_values, sources)
    };
    let any_sensitive = rows.iter().any(|row| is_sensitive(row, &secret_values));
    let header = render_runtime_header(workspace, any_sensitive, reveal, on_toggle_reveal, cx);

    let items = rows.into_iter().zip(sources).enumerate().map(|(index, (row, from))| {
        let masked = is_sensitive(&row, &secret_values) && !reveal;
        let shown_value = if masked { secrets::MASK.to_string() } else { row.value };
        let ws_for_delete = workspace.clone();
        let delete_name = row.name.clone();
        h_flex()
            .gap_2()
            .text_xs()
            .items_center()
            .child(
                div()
                    .w(rems(11.5))
                    .flex_none()
                    .overflow_hidden()
                    .font_family(mono.clone())
                    .child(crate::views::ellipsis_text(row.name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(mono.clone())
                    .text_color(if masked { muted } else { foreground })
                    .child(crate::views::ellipsis_text(shown_value)),
            )
            .child(div().flex_none().text_color(muted).child(from))
            .child(
                crate::views::design::compact_icon_button(Button::new(("runtime-var-delete", index)).ghost())
                    .icon(IconName::Close)
                    .tooltip(t!("common.delete").to_string())
                    .on_click(move |_, _, cx| {
                        ws_for_delete.update(cx, |ws, cx| ws.delete_runtime_var(&delete_name, cx));
                    }),
            )
    });

    Some(
        v_flex()
            .gap_1p5()
            .pt_1()
            .border_t_1()
            .border_color(border)
            .child(header)
            .children(items)
            .into_any_element(),
    )
}
