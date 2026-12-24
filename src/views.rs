//! The pages and dialogs (L4). Views draw what the states hold and forward
//! what the reader asks for; they never call a store.

mod about_dialog;
mod access_dialog;
mod accounts_dialog;
mod ai_section;
mod cookies_dialog;
mod dashboard;
pub(crate) mod design;
mod env_color;
mod fixed_rem;
mod global_history_dialog;
mod graphql_hints;
mod group_dialog;
mod inline_confirm;
mod invites;
mod json_tree;
mod kv_editor;
mod marked;
mod mcp_dialog;
mod mentions_popover;
mod name_dialog;
mod password_dialog;
mod pick;
mod runtime_vars_section;
mod self_check_dialog;
mod server_section;
mod settings;
mod shortcuts_dialog;
mod side_drawer;
mod source_status;
mod startup;
mod teams_dialog;
mod template_hints;
mod update_dialog;
mod variables_dialog;
mod workspace;

pub use about_dialog::open_about_dialog;
pub use access_dialog::open_access_dialog;

/// What copying a request as code says: a gRPC call's is grpcurl's
/// whatever was asked for (#69).
pub fn copied_code(target: cyberapi_core::code::CodeTarget, code: &str) -> String {
    use cyberapi_core::code::CodeTarget;
    if code.starts_with("grpcurl ") {
        rust_i18n::t!("response.grpcurl_copied").to_string()
    } else if target == CodeTarget::Curl {
        rust_i18n::t!("response.curl_copied").to_string()
    } else {
        rust_i18n::t!("response.code_copied", what = target.label()).to_string()
    }
}
pub use accounts_dialog::open_accounts_dialog;
pub use cookies_dialog::open_cookies_dialog;
pub use dashboard::DashboardView;
pub use dashboard::{bind_keys as bind_dashboard_keys, bind_mac_page_keys as bind_dashboard_mac_page_keys};
pub use global_history_dialog::open_global_history_dialog;
pub use mcp_dialog::open_mcp_dialog;
pub use mentions_popover::mentions_chip;
pub use password_dialog::open_password_dialog;
pub use self_check_dialog::open_self_check_dialog;
#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
pub use settings::is_settings_window;
pub use settings::open_settings;
pub use shortcuts_dialog::open_shortcuts_dialog;
pub use side_drawer::{close_side_drawer, has_active_side_drawer, open_side_drawer, register_shell_plugin};
pub use startup::StartupError;
pub use teams_dialog::open_teams_dialog;
pub use update_dialog::{follow_update, update_chip};
pub use variables_dialog::open_variables_dialog;
#[cfg(not(any(target_os = "macos", target_family = "wasm")))]
pub use workspace::is_apart_window;
pub use workspace::open_merge_conflict_dialog;
pub use workspace::{
    OpenPalette, ROOT_CONTEXT, WorkspaceView, bind_keys as bind_workspace_keys, bind_mac_page_keys, bind_palette_keys,
    bind_palette_mac_page_keys, open_palette, open_project_auth,
};
#[cfg(not(target_family = "wasm"))]
pub use workspace::{close_apart, open_apart};

use cyberapi_core::format::JSON_INDENT;
use gpui_kit::component::input::TabSize;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, ColorName, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    Action, AnyElement, App, ElementId, InteractiveElement as _, IntoElement, KeyBinding, KeyBindingContextPredicate,
    MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
};

/// Wraps an interactive title-bar control so its hitbox occludes `TitleBar`'s
/// `WindowControlArea::Drag` on Windows/Linux and mouse-down events never bubble
/// to `TitleBar` to initiate a window drag.
pub(crate) fn stop_titlebar_drag(id: impl Into<ElementId>, element: impl IntoElement) -> AnyElement {
    div()
        .id(id)
        .flex_none()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(element)
        .into_any_element()
}

/// A `secondary-` binding: Command on macOS, Control elsewhere.
///
/// gpui-pre 0.3.10's `KeyBinding::new` parses with `Keystroke::parse`, which
/// rejects that alias. `KeyBinding::load` resolves it from the host. Explicit
/// `cmd-` / `ctrl-` bindings stay on `KeyBinding::new`.
pub(crate) fn secondary_binding(cx: &App, keystrokes: &str, action: impl Action, context: Option<&str>) -> KeyBinding {
    let context = context.map(|context| {
        KeyBindingContextPredicate::parse(context)
            .unwrap_or_else(|err| panic!("key context {context:?}: {err}"))
            .into()
    });
    KeyBinding::load(keystrokes, Box::new(action), context, false, None, cx)
        .unwrap_or_else(|err| panic!("key binding {keystrokes:?}: {err}"))
}

/// The Tab of an editor that holds JSON: as many spaces as the JSON written
/// everywhere is indented by.
fn json_tab() -> TabSize {
    TabSize {
        tab_size: JSON_INDENT,
        hard_tabs: false,
    }
}

/// Work around gpui-base 0.8.1's `set_search_query` setting `anchor_offset` on
/// every query change, which makes `gpui-component`'s built-in search overlay
/// re-select the query field after the first character typed
/// (`longbridge/gpui-kit#3747`, #63). Remove once `gpui-kit` fixes `#3747`.
pub(crate) fn fix_editor_search(cx: &mut gpui_kit::Context<gpui_kit::component::input::EditorState>) {
    cx.observe_self(|editor, cx| {
        if editor.search_session().anchor_offset.is_some() {
            let query = editor.search_session().query.clone();
            let case_insensitive = editor.search_session().case_insensitive;
            editor.set_search_query(query, case_insensitive, cx);
        }
    })
    .detach();
}

/// The word that a project has changes the server has not had
/// (`docs/server-sync.md` §3.2), on a card and in the title bar. Amber text
/// on a wash of it: the solid warning tag is white on yellow in the light
/// theme and dark on yellow in the dark one, hard to read in both.
fn unsynced_tag() -> Tag {
    Tag::color(ColorName::Amber).small().rounded_full()
}

/// A dialog's body, with room above and below it: the dialog clips its
/// body at the body's edges, and a field there lost the bottom of the ring
/// it draws when focused (gpui-component 0.8).
fn dialog_body(body: impl gpui_kit::IntoElement) -> gpui_kit::Div {
    v_flex().py_1().child(body)
}

/// Where a server project's sync button is, while its server cannot be
/// reached: that it cannot, why in the tooltip.
fn unreachable_note(id: SharedString, reason: &str, cx: &App) -> AnyElement {
    let hint = rust_i18n::t!("sync.unreachable_hint", reason = reason).to_string();
    let muted = cx.theme().muted_foreground;
    h_flex()
        .id(id)
        .flex_none()
        .gap_1()
        .items_center()
        .text_xs()
        .text_color(muted)
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
        .child(
            Icon::new(gpui_kit::assets::IconName::CloudOff)
                .xsmall()
                .text_color(muted),
        )
        .child(rust_i18n::t!("sync.unreachable").to_string())
        .into_any_element()
}
