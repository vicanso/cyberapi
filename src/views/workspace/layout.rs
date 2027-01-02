//! Workspace column layout, collapsible tree sidebar, and horizontal / vertical
//! split rendering (`F14.5`).

use super::{KEY_CONTEXT, NewApi, NewFolder, PasteCurl, WorkspaceView};
use crate::states::AppStore;
use crate::views::design;
use crate::views::workspace::column_slot::ColumnSlot;
use cyberapi_core::ItemId;
use cyberapi_core::prefs::ColumnWidths;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Window, div, px, rems,
};
use rust_i18n::t;

/// Height aligned with `TabsBar` and the tree header (`36 px`).
const HEADER_HEIGHT: f32 = 36.;

/// Clamps the editor share to `[0.2, 0.8]`.
pub(super) fn clamp_ratio(ratio: f32) -> f32 {
    ratio.clamp(0.2, 0.8)
}

/// Computes the initial editor width for horizontal Request / Response splitting.
pub(super) fn initial_editor_width(viewport_width: f32, columns: ColumnWidths) -> f32 {
    let tree = if columns.tree_collapsed { 0. } else { columns.tree };
    let rest = (viewport_width - tree).max(320.);
    rest * clamp_ratio(columns.editor_ratio)
}

/// Computes the initial editor height for vertical Request / Response splitting.
pub(super) fn initial_editor_height(viewport_height: f32, show_tabs: bool, columns: ColumnWidths) -> f32 {
    let chrome = if show_tabs { 70. } else { 34. };
    let rest = (viewport_height - chrome).max(280.);
    rest * clamp_ratio(columns.editor_ratio)
}

/// Toggles whether the left tree sidebar is collapsed.
pub(super) fn toggle_sidebar(window: &mut Window, cx: &mut App) {
    let Some(store) = cx.try_global::<AppStore>() else {
        return;
    };
    let app = store.state().clone();
    let kept = app.read(cx).prefs().columns;
    set_tree_collapsed(!kept.tree_collapsed, window, cx);
}

/// Sets `tree_collapsed` on the persisted workspace column preferences.
pub(super) fn set_tree_collapsed(collapsed: bool, window: &mut Window, cx: &mut App) {
    let Some(store) = cx.try_global::<AppStore>() else {
        return;
    };
    let app = store.state().clone();
    let kept = app.read(cx).prefs().columns;
    if kept.tree_collapsed == collapsed {
        return;
    }
    app.update(cx, |app, cx| {
        app.set_columns(
            ColumnWidths {
                tree_collapsed: collapsed,
                ..kept
            },
            cx,
        );
    });
    window.refresh();
}

/// Toggles Request / Response split between horizontal and vertical (top / bottom).
pub(super) fn toggle_split_direction(window: &mut Window, cx: &mut App) {
    let Some(store) = cx.try_global::<AppStore>() else {
        return;
    };
    let app = store.state().clone();
    let kept = app.read(cx).prefs().columns;
    app.update(cx, |app, cx| {
        app.set_columns(
            ColumnWidths {
                vertical_split: !kept.vertical_split,
                ..kept
            },
            cx,
        );
    });
    window.refresh();
}

fn header_toggle_button(
    id: &'static str,
    icon: Icons,
    tip: String,
    border_left: bool,
    hairline: Hsla,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let slot = h_flex().flex_none().h_full().px_1p5().items_center().border_b_1();
    let slot = if border_left {
        slot.border_l_1()
    } else {
        slot.border_r_1()
    };
    slot.border_color(hairline)
        .child(
            Button::new(id)
                .ghost()
                .small()
                .min_w(gpui_kit::px(28.))
                .min_h(gpui_kit::px(28.))
                .icon(icon)
                .tooltip(tip.clone())
                .accessibility_label(tip)
                .on_click(on_click),
        )
        .into_any_element()
}

pub(super) fn expand_sidebar_button() -> Button {
    Button::new("workspace-expand-sidebar")
        .outline()
        .small()
        .icon(Icons::PanelLeftOpen)
        .label(t!("workspace.show_sidebar").to_string())
        .on_click(|_, window, cx| set_tree_collapsed(false, window, cx))
}

impl WorkspaceView {
    /// Synchronizes cached resizable states and `ColumnSlot` bindings whenever
    /// `tree_collapsed` or `vertical_split` changes.
    pub(super) fn sync_layout_state(&mut self, columns: ColumnWidths, window: &mut Window, cx: &mut Context<Self>) {
        let collapsed_changed = columns.tree_collapsed != self.last_tree_collapsed;
        let split_changed = columns.vertical_split != self.last_vertical_split;
        if !collapsed_changed && !split_changed {
            return;
        }
        if collapsed_changed {
            self.last_tree_collapsed = columns.tree_collapsed;
            self.columns = cx.new(|_| ResizableState::default());
            self.editor_columns = cx.new(|_| ResizableState::default());
            if columns.tree_collapsed {
                let focus_in_selected = self.selected.as_ref().is_some_and(|selected| {
                    selected.editor_focus.contains_focused(window, cx)
                        || selected.response_focus.contains_focused(window, cx)
                });
                if !focus_in_selected {
                    self.focus.focus(window, cx);
                }
            }
        }
        if split_changed {
            self.last_vertical_split = columns.vertical_split;
            self.editor_columns = cx.new(|_| ResizableState::default());
            self.v_editor_columns = cx.new(|_| ResizableState::default());
        }
        self.sync_selected_column_slots(columns, cx);
    }

    /// Points `RequestEditor` and `ResponsePanel` at the active width source
    /// (`editor_columns` when horizontal; `columns[1]` or full width when vertical).
    pub(super) fn sync_selected_column_slots(&mut self, columns: ColumnWidths, cx: &mut Context<Self>) {
        let Some(selected) = &self.selected else {
            return;
        };
        let (editor_slot, response_slot) = if columns.vertical_split {
            if columns.tree_collapsed {
                (ColumnSlot::default(), ColumnSlot::default())
            } else {
                (
                    ColumnSlot::workspace(self.columns.clone(), 1),
                    ColumnSlot::workspace(self.columns.clone(), 1),
                )
            }
        } else {
            (
                ColumnSlot::workspace(self.editor_columns.clone(), 0),
                ColumnSlot::workspace(self.editor_columns.clone(), 1),
            )
        };
        selected
            .editor
            .update(cx, |editor, cx| editor.set_column_slot(editor_slot, cx));
        selected
            .response
            .update(cx, |response, cx| response.set_column_slot(response_slot, cx));
    }

    /// F14.5: the tree's width, in pixels. Its edge does not change how the
    /// horizontal request and response columns share what is left.
    pub(super) fn columns_resized(
        &mut self,
        columns: &Entity<ResizableState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sizes = columns.read(cx).sizes().clone();
        let [tree, rest] = sizes[..] else {
            return;
        };
        let tree = f32::from(tree);
        let rest = f32::from(rest);
        let app = AppStore::global(cx).state().clone();
        let kept = app.read(cx).prefs().columns;
        if kept.tree_collapsed || (tree - kept.tree).abs() <= 0.5 {
            return;
        }
        app.update(cx, |app, cx| app.set_columns(ColumnWidths { tree, ..kept }, cx));
        if rest > 0. && !kept.vertical_split {
            let editor = rest * clamp_ratio(kept.editor_ratio);
            self.editor_columns.update(cx, |columns, cx| {
                columns.resize_panel(0, px(editor), window, cx);
            });
        }
    }

    /// The request's share of what the tree leaves (F14.5), shared across
    /// horizontal and vertical split modes.
    pub(super) fn editor_resized(&mut self, columns: &Entity<ResizableState>, _: &mut Window, cx: &mut Context<Self>) {
        let sizes = columns.read(cx).sizes().clone();
        let [editor, response] = sizes[..] else {
            return;
        };
        let rest = f32::from(editor) + f32::from(response);
        if rest <= 0. {
            return;
        }
        let editor_ratio = clamp_ratio(f32::from(editor) / rest);
        let app = AppStore::global(cx).state().clone();
        let kept = app.read(cx).prefs().columns;
        if (editor_ratio - kept.editor_ratio).abs() < 0.000_1 {
            return;
        }
        app.update(cx, |app, cx| {
            app.set_columns(ColumnWidths { editor_ratio, ..kept }, cx);
        });
    }

    /// F4.14: the editor pane at `share` of the split container, kept as a
    /// drag would keep it.
    pub(super) fn set_editor_share(&mut self, share: f32, window: &mut Window, cx: &mut Context<Self>) {
        let vertical = AppStore::global(cx).state().read(cx).prefs().columns.vertical_split;
        let columns = if vertical {
            self.v_editor_columns.clone()
        } else {
            self.editor_columns.clone()
        };
        let sizes = columns.read(cx).sizes().clone();
        let [editor, response] = sizes[..] else {
            return;
        };
        let span = (f32::from(editor) + f32::from(response)) * share;
        columns.update(cx, |columns, cx| columns.resize_panel(0, px(span), window, cx));
        self.editor_resized(&columns, window, cx);
    }

    /// Renders the 36px workspace header bar containing the sidebar toggle,
    /// open API tab strip, and split-direction toggle.
    pub(super) fn render_workspace_header(
        &self,
        columns: ColumnWidths,
        has_selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hairline = design::subtle_hairline(cx);
        let tab_bar_bg = design::tab_bar_bg(cx);
        let (sidebar_icon, sidebar_tip) = if columns.tree_collapsed {
            (Icons::PanelLeftOpen, t!("workspace.show_sidebar").to_string())
        } else {
            (Icons::PanelLeftClose, t!("workspace.hide_sidebar").to_string())
        };
        let (split_icon, split_tip) = if columns.vertical_split {
            (Icons::Columns2, t!("workspace.horizontal_split").to_string())
        } else {
            (Icons::Rows2, t!("workspace.vertical_split").to_string())
        };

        h_flex()
            .flex_none()
            .w_full()
            .h(px(HEADER_HEIGHT))
            .items_center()
            .bg(tab_bar_bg)
            .child(header_toggle_button(
                "workspace-toggle-sidebar",
                sidebar_icon,
                sidebar_tip,
                false,
                hairline,
                |_, window, cx| toggle_sidebar(window, cx),
            ))
            .child(div().flex_1().min_w_0().h_full().child(self.tabs.clone()))
            .when(has_selected, |bar| {
                bar.child(header_toggle_button(
                    "workspace-toggle-split",
                    split_icon,
                    split_tip,
                    true,
                    hairline,
                    |_, window, cx| toggle_split_direction(window, cx),
                ))
            })
            .into_any_element()
    }

    /// Renders the Request / Response split in either horizontal or vertical orientation.
    pub(super) fn render_editor_split(
        &self,
        columns: ColumnWidths,
        show_tabs: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(selected) = &self.selected else {
            return div().into_any_element();
        };
        let editor_pane = div()
            .size_full()
            .track_focus(&selected.editor_focus)
            .child(selected.editor.clone());
        let response_pane = div()
            .size_full()
            .track_focus(&selected.response_focus)
            .child(selected.response.clone());
        let on_resize =
            cx.listener(|this, columns: &Entity<ResizableState>, window, cx| this.editor_resized(columns, window, cx));
        let (group, first_size, min_a, min_b) = if columns.vertical_split {
            let height = initial_editor_height(f32::from(window.viewport_size().height), show_tabs, columns);
            (
                v_resizable("workspace-editor-v").with_state(&self.v_editor_columns),
                height,
                px(160.),
                px(160.),
            )
        } else {
            let width = initial_editor_width(f32::from(window.viewport_size().width), columns);
            (
                h_resizable("workspace-editor").with_state(&self.editor_columns),
                width,
                px(220.),
                px(200.),
            )
        };
        group
            .child(
                resizable_panel()
                    .size(px(first_size))
                    .size_range(min_a..px(4000.))
                    .child(editor_pane),
            )
            .child(resizable_panel().size_range(min_b..px(4000.)).child(response_pane))
            .on_resize(on_resize)
            .into_any_element()
    }

    /// Renders the workspace columns, omitting the tree sidebar when collapsed.
    pub(super) fn render_workspace_columns(
        &self,
        columns: ColumnWidths,
        show_tabs: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let right_pane = if self.selected.is_some() {
            v_flex()
                .size_full()
                .bg(cx.theme().background)
                .when(show_tabs, |column| {
                    column.child(self.render_workspace_header(columns, true, cx))
                })
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .child(self.render_editor_split(columns, show_tabs, window, cx)),
                )
                .into_any_element()
        } else if self.apart_opened(cx).is_some() {
            v_flex()
                .size_full()
                .bg(cx.theme().background)
                .when(show_tabs, |column| {
                    column.child(self.render_workspace_header(columns, false, cx))
                })
                .child(self.render_apart(columns.tree_collapsed && !show_tabs, cx))
                .into_any_element()
        } else {
            v_flex()
                .size_full()
                .bg(cx.theme().background)
                .when(show_tabs, |column| {
                    column.child(self.render_workspace_header(columns, false, cx))
                })
                .child(self.render_nothing_selected(columns.tree_collapsed, window, cx))
                .into_any_element()
        };

        if columns.tree_collapsed {
            return right_pane;
        }
        h_resizable("workspace-columns")
            .with_state(&self.columns)
            .child(
                resizable_panel()
                    .size(px(columns.tree))
                    .size_range(px(180.)..px(640.))
                    .child(self.tree.clone()),
            )
            .child(resizable_panel().child(right_pane))
            .on_resize(cx.listener(|this, columns: &Entity<ResizableState>, window, cx| {
                this.columns_resized(columns, window, cx)
            }))
            .into_any_element()
    }

    /// F7: the opened tab, when it is in a window of its own.
    fn apart_opened(&self, cx: &App) -> Option<ItemId> {
        let state = self.state.read(cx);
        state.opened().filter(|id| state.is_apart(id)).cloned()
    }

    /// F7: where the opened tab went, and the way back.
    pub(super) fn render_apart(&self, show_expand: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = self.apart_opened(cx).unwrap_or_default();
        let (show_id, back_id) = (id.clone(), id);
        let state = self.state.clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("apart.here").to_string()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("apart-show")
                            .outline()
                            .label(t!("apart.show").to_string())
                            .on_click(move |_, window, cx| {
                                crate::this_build::open_apart(state.clone(), show_id.clone(), window, cx)
                            }),
                    )
                    .child(
                        Button::new("apart-back")
                            .primary()
                            .label(t!("apart.back").to_string())
                            .on_click(move |_, _, cx| crate::this_build::close_apart(&back_id, cx)),
                    )
                    .when(show_expand, |row| row.child(expand_sidebar_button())),
            )
            .into_any_element()
    }

    pub(super) fn render_nothing_selected(&self, tree_collapsed: bool, window: &Window, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let shortcuts: Vec<_> = [
            (&NewApi as &dyn gpui_kit::Action, t!("workspace.new_api"), true),
            (&NewFolder, t!("workspace.new_folder"), true),
            (&PasteCurl, t!("import.paste_curl"), false),
        ]
        .into_iter()
        .filter(|(_, _, new)| self.state.read(cx).editable() && (!new || crate::this_build::takes_new_keys()))
        .filter_map(|(action, label, _)| {
            let shortcut = Kbd::binding_for_action(action, Some(KEY_CONTEXT), window)?;
            Some(
                h_flex()
                    .min_w(rems(16.5))
                    .gap_4()
                    .justify_between()
                    .items_center()
                    .text_sm()
                    .text_color(muted)
                    .child(label.to_string())
                    .child(shortcut),
            )
        })
        .collect();
        let state = self.state.read(cx);
        let (title, hint) = if state.tree().is_empty() && state.editable() {
            (t!("workspace.start_title"), t!("workspace.start_hint"))
        } else {
            (t!("workspace.nothing_selected"), t!("workspace.select_hint"))
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(cx.theme().background)
            .justify_center()
            .items_center()
            .child(
                v_flex().max_w(px(420.)).px_8().items_center().child(
                    Empty::new()
                        .header(
                            EmptyHeader::new()
                                .media(
                                    EmptyMedia::new()
                                        .with_variant(EmptyMediaVariant::Icon)
                                        .child(Icon::new(IconName::FileText)),
                                )
                                .title(EmptyTitle::new().child(title.to_string()))
                                .description(EmptyDescription::new().child(hint.to_string())),
                        )
                        .when(tree_collapsed || !shortcuts.is_empty(), |empty| {
                            empty.content(
                                EmptyContent::new().child(
                                    v_flex()
                                        .items_center()
                                        .gap_3()
                                        .when(tree_collapsed, |col| col.child(expand_sidebar_button()))
                                        .when(!shortcuts.is_empty(), |col| {
                                            col.child(v_flex().gap_2().children(shortcuts))
                                        }),
                                ),
                            )
                        }),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_split_sizes_respect_collapsed_tree_and_clamped_ratio() {
        let expanded = ColumnWidths {
            tree: 240.,
            editor_ratio: 0.5,
            tree_collapsed: false,
            vertical_split: false,
        };
        assert_eq!(initial_editor_width(1040., expanded), 400.);
        assert_eq!(
            initial_editor_width(
                720.,
                ColumnWidths {
                    tree_collapsed: true,
                    ..expanded
                }
            ),
            360.
        );
        assert_eq!(
            initial_editor_width(
                1000.,
                ColumnWidths {
                    editor_ratio: 0.95,
                    tree_collapsed: true,
                    ..expanded
                }
            ),
            800.
        );
        assert_eq!(initial_editor_height(670., true, expanded), 300.);
        assert_eq!(initial_editor_height(634., false, expanded), 300.);
    }
}
