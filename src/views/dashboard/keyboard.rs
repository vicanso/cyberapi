//! Keyboard grid navigation for the dashboard project cards (`Left`, `Right`,
//! `Up`, `Down`, and `Enter`).

use super::DashboardView;
use crate::states::AppStore;
use cyberapi_core::CollectionId;
use cyberapi_core::collection::{SortOrder, grouped};
use cyberapi_core::model::Collection;
use gpui_kit::base::{ElementExt as _, TestSupportExt as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Div, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Pixels, SharedString,
    Stateful, Styled as _, WeakEntity, Window, div, px,
};
use std::collections::BTreeMap;

gpui_kit::actions!(dashboard, [CardLeft, CardRight, CardUp, CardDown, OpenCard]);

/// Binds arrow-key grid navigation and `Enter` on the dashboard context.
pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", CardLeft, Some(super::KEY_CONTEXT)),
        KeyBinding::new("right", CardRight, Some(super::KEY_CONTEXT)),
        KeyBinding::new("up", CardUp, Some(super::KEY_CONTEXT)),
        KeyBinding::new("down", CardDown, Some(super::KEY_CONTEXT)),
        KeyBinding::new("enter", OpenCard, Some(super::KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Number of card columns laid out at `viewport_width`.
pub(super) fn columns_for_width(viewport_width: Pixels) -> usize {
    if viewport_width < px(1200.) {
        2
    } else if viewport_width < px(1600.) {
        3
    } else {
        4
    }
}

/// Collects visible (non-folded, non-empty) project sections in display order.
pub(super) fn visible_sections(
    collections: &[Collection],
    project_groups: &BTreeMap<CollectionId, String>,
    folded_groups: &[String],
    keyword: &str,
    sort: SortOrder,
) -> Vec<Vec<CollectionId>> {
    let searching = !keyword.trim().is_empty();
    grouped(collections, project_groups, keyword, sort)
        .into_iter()
        .filter_map(|group| {
            let key = group.name.as_deref().unwrap_or_default();
            let folded = !searching && folded_groups.iter().any(|g| g == key);
            (!folded && !group.collections.is_empty())
                .then(|| group.collections.into_iter().map(|c| c.id.clone()).collect())
        })
        .collect()
}

/// Computes the next highlighted card ID across `sections` laid out in `columns`.
pub(super) fn move_selection(
    current: Option<&CollectionId>,
    sections: &[Vec<CollectionId>],
    columns: usize,
    direction: Direction,
) -> Option<CollectionId> {
    let non_empty: Vec<&[CollectionId]> = sections.iter().filter(|s| !s.is_empty()).map(Vec::as_slice).collect();
    if non_empty.is_empty() {
        return None;
    }
    let cols = columns.max(1);
    let pos = current.and_then(|id| {
        non_empty
            .iter()
            .enumerate()
            .find_map(|(sec_idx, sec)| sec.iter().position(|c| c == id).map(|item_idx| (sec_idx, item_idx)))
    });
    let Some((sec_idx, item_idx)) = pos else {
        return match direction {
            Direction::Right | Direction::Down => non_empty.first().and_then(|s| s.first()).cloned(),
            Direction::Left | Direction::Up => non_empty.last().and_then(|s| s.last()).cloned(),
        };
    };
    let sec = non_empty[sec_idx];
    let (next_sec, next_item) = match direction {
        Direction::Right => {
            if item_idx + 1 < sec.len() {
                (sec_idx, item_idx + 1)
            } else if sec_idx + 1 < non_empty.len() {
                (sec_idx + 1, 0)
            } else {
                (sec_idx, item_idx)
            }
        }
        Direction::Left => {
            if item_idx > 0 {
                (sec_idx, item_idx - 1)
            } else if sec_idx > 0 {
                (sec_idx - 1, non_empty[sec_idx - 1].len() - 1)
            } else {
                (sec_idx, item_idx)
            }
        }
        Direction::Down => {
            let row = item_idx / cols;
            let col = item_idx % cols;
            let last_row = (sec.len() - 1) / cols;
            if row < last_row {
                (sec_idx, (item_idx + cols).min(sec.len() - 1))
            } else if sec_idx + 1 < non_empty.len() {
                (sec_idx + 1, col.min(non_empty[sec_idx + 1].len() - 1))
            } else {
                (sec_idx, item_idx)
            }
        }
        Direction::Up => {
            let row = item_idx / cols;
            let col = item_idx % cols;
            if row > 0 {
                (sec_idx, item_idx - cols)
            } else if sec_idx > 0 {
                let prev = non_empty[sec_idx - 1];
                let prev_last_row_start = ((prev.len() - 1) / cols) * cols;
                (sec_idx - 1, (prev_last_row_start + col).min(prev.len() - 1))
            } else {
                (sec_idx, item_idx)
            }
        }
    };
    Some(non_empty[next_sec][next_item].clone())
}

impl DashboardView {
    pub(super) fn visible_sections_for_navigation(&self, cx: &App) -> Vec<Vec<CollectionId>> {
        let keyword = self.search.read(cx).value().to_string();
        let app = AppStore::global(cx).state().read(cx);
        let prefs = app.prefs();
        visible_sections(
            self.state.read(cx).collections(),
            &prefs.project_groups,
            &prefs.folded_groups,
            &keyword,
            prefs.collection_sort,
        )
    }

    pub(super) fn move_card_selection(&mut self, direction: Direction, window: &Window, cx: &mut Context<Self>) {
        let sections = self.visible_sections_for_navigation(cx);
        let columns = columns_for_width(window.viewport_size().width);
        let next = move_selection(self.highlighted.as_ref(), &sections, columns, direction);
        if next != self.highlighted {
            self.highlighted = next;
            self.reveal_highlighted.set(true);
            cx.notify();
        }
    }

    pub(super) fn open_highlighted_card(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.highlighted.clone() else {
            return;
        };
        let visible = self
            .visible_sections_for_navigation(cx)
            .into_iter()
            .flatten()
            .any(|visible_id| visible_id == id);
        if !visible {
            self.highlighted = None;
            cx.notify();
            return;
        }
        let collection = self.state.read(cx).collections().iter().find(|c| c.id == id).cloned();
        if let Some(collection) = collection {
            let app = AppStore::global(cx).state().clone();
            app.update(cx, |app, cx| app.open_collection(collection, cx));
        }
    }

    pub(super) fn wrap_search_input(&self, input: impl IntoElement, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .capture_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                if keystroke.modifiers.modified() {
                    return;
                }
                if keystroke.key == "down" {
                    cx.stop_propagation();
                    this.focus.focus(window, cx);
                    this.move_card_selection(Direction::Down, window, cx);
                } else if keystroke.key == "escape" && this.search.read(cx).value().is_empty() {
                    cx.stop_propagation();
                    this.focus.focus(window, cx);
                }
            }))
            .child(input)
    }

    pub(super) fn apply_card_highlight(
        &self,
        card: Stateful<Div>,
        key: &str,
        highlighted: bool,
        view: &WeakEntity<Self>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (ring, hover_bg, radius) = (theme.ring, theme.list_hover, theme.radius_lg);
        let hover_shadow = crate::views::design::card_hover_shadow(cx);
        card.when(highlighted, |card| {
            let grid_scroll = self.grid_scroll.clone();
            let reveal = self.reveal_highlighted.clone();
            let reveal_view = view.clone();
            card.border_color(ring)
                .bg(hover_bg)
                .shadow(hover_shadow)
                .on_prepaint(move |bounds, window, cx| {
                    if !reveal.replace(false) {
                        return;
                    }
                    let container = grid_scroll.bounds();
                    if container.size.height <= px(0.) {
                        return;
                    }
                    let mut offset = grid_scroll.offset();
                    let pad = px(16.);
                    if bounds.bottom() > container.bottom() - pad {
                        offset.y -= bounds.bottom() - (container.bottom() - pad);
                    } else if bounds.top() < container.top() + pad {
                        offset.y = (offset.y + (container.top() + pad - bounds.top())).min(px(0.));
                    } else {
                        return;
                    }
                    grid_scroll.set_offset(offset);
                    let reveal_view = reveal_view.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = reveal_view.update(cx, |_, cx| cx.notify());
                    });
                })
                .child(
                    div()
                        .id(SharedString::from(format!("collection-highlight-{key}")))
                        .test_support()
                        .absolute()
                        .inset_0()
                        .rounded(radius)
                        .border_2()
                        .border_color(ring),
                )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> CollectionId {
        CollectionId::from(name)
    }

    #[test]
    fn grid_navigation_moves_across_rows_partial_tail_and_grouped_sections() {
        let sections = vec![vec![id("a"), id("b"), id("c"), id("d")], vec![id("e"), id("f")]];

        // Starting from None: Down/Right -> first; Up/Left -> last.
        assert_eq!(move_selection(None, &sections, 3, Direction::Down), Some(id("a")));
        assert_eq!(move_selection(None, &sections, 3, Direction::Right), Some(id("a")));
        assert_eq!(move_selection(None, &sections, 3, Direction::Up), Some(id("f")));
        assert_eq!(move_selection(None, &sections, 3, Direction::Left), Some(id("f")));

        // Left / Right wraps smoothly across rows and section boundaries, clamping at ends.
        assert_eq!(
            move_selection(Some(&id("c")), &sections, 3, Direction::Right),
            Some(id("d"))
        );
        assert_eq!(
            move_selection(Some(&id("d")), &sections, 3, Direction::Right),
            Some(id("e"))
        );
        assert_eq!(
            move_selection(Some(&id("f")), &sections, 3, Direction::Right),
            Some(id("f"))
        );
        assert_eq!(
            move_selection(Some(&id("e")), &sections, 3, Direction::Left),
            Some(id("d"))
        );
        assert_eq!(
            move_selection(Some(&id("a")), &sections, 3, Direction::Left),
            Some(id("a"))
        );

        // Down from row 0 col 2 clamps to partial last row ("d") before jumping to section 2.
        assert_eq!(
            move_selection(Some(&id("c")), &sections, 3, Direction::Down),
            Some(id("d"))
        );
        assert_eq!(
            move_selection(Some(&id("d")), &sections, 3, Direction::Down),
            Some(id("e"))
        );
        assert_eq!(
            move_selection(Some(&id("e")), &sections, 3, Direction::Down),
            Some(id("e"))
        );

        // Up from section 2 col 1 clamps to partial last row of section 1 ("d").
        assert_eq!(
            move_selection(Some(&id("f")), &sections, 3, Direction::Up),
            Some(id("d"))
        );
        assert_eq!(
            move_selection(Some(&id("d")), &sections, 3, Direction::Up),
            Some(id("a"))
        );
        assert_eq!(
            move_selection(Some(&id("a")), &sections, 3, Direction::Up),
            Some(id("a"))
        );

        // Empty sections return None safely.
        assert_eq!(move_selection(Some(&id("a")), &[], 3, Direction::Down), None);
    }
}
