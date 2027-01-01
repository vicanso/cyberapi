//! The project's tree (M3): search, open and close, select, create, rename,
//! move by dragging, delete. The rows and every rule behind them are the
//! state's and core's; this draws the rows and turns pointer and keyboard
//! input into intent.

use super::move_dialog::open_move_dialog;
use super::settings_dialogs::open_folder_settings;
use super::transfer_dialog::open_transfer_dialog;
use super::{
    NewApi, NewFolder, PasteCurl, confirm_delete, export, method_color, method_label, new_item, open_import_dialog,
    paste_curl,
};
use crate::states::{AppStore, Load, WorkspaceState};
use crate::this_build;
use cyberapi_core::ItemId;
use cyberapi_core::code::CodeTarget;
use cyberapi_core::export::ExportFormat;
use cyberapi_core::model::{ApiStatus, HttpMethod};
use cyberapi_core::search::{ApiFilter, SearchQuery};
use cyberapi_core::tree::{DropPosition, ItemKind, Placement, Row};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::ScrollBounce;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Bounds, Context, DragMoveEvent, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Pixels, Point, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, WeakEntity,
    Window, div, px, rems, uniform_list,
};
use rust_i18n::t;
use std::collections::HashSet;
use std::rc::Rc;

/// How far each level of the tree is indented.
const INDENT: f32 = 14.;

/// Tree row height scaled from `theme.font_size` (`28px` at `14px`, `36px` at
/// `18px`), shared by row rendering, `end_at`, and drag-drop hit testing.
fn row_height_for_font(font_size: Pixels) -> f32 {
    (f32::from(font_size) * 2.0).round().max(24.)
}

fn row_height(cx: &App) -> f32 {
    row_height_for_font(cx.theme().font_size)
}

gpui_kit::actions!(tree, [Previous, Next, Close, Open, Toggle, Rename, Remove, Duplicate]);

pub(crate) const KEY_CONTEXT: &str = "Tree";

/// The tree from the keyboard, as a file list is walked: up and down move
/// (an API reached is opened), left closes a folder or goes to the one
/// above, right opens one or goes into it, Enter opens or closes, F2
/// renames, Delete deletes (once asked) and Cmd/Ctrl-D duplicates an API
/// (#64). A field in the tree keeps these keys for itself.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", Previous, Some(KEY_CONTEXT)),
        KeyBinding::new("down", Next, Some(KEY_CONTEXT)),
        KeyBinding::new("left", Close, Some(KEY_CONTEXT)),
        KeyBinding::new("right", Open, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", Toggle, Some(KEY_CONTEXT)),
        KeyBinding::new("f2", Rename, Some(KEY_CONTEXT)),
        crate::views::secondary_binding(cx, "secondary-d", Duplicate, Some(KEY_CONTEXT)),
    ]);
    cx.bind_keys(remove_keys(cx));
}

/// Delete, and Cmd-Backspace as a Mac's Finder has it. The key shown is
/// the one bound last: the one this platform deletes with.
#[cfg(target_os = "macos")]
fn remove_keys(cx: &App) -> [KeyBinding; 2] {
    [
        KeyBinding::new("delete", Remove, Some(KEY_CONTEXT)),
        crate::views::secondary_binding(cx, "secondary-backspace", Remove, Some(KEY_CONTEXT)),
    ]
}
#[cfg(not(target_os = "macos"))]
fn remove_keys(cx: &App) -> [KeyBinding; 2] {
    [
        crate::views::secondary_binding(cx, "secondary-backspace", Remove, Some(KEY_CONTEXT)),
        KeyBinding::new("delete", Remove, Some(KEY_CONTEXT)),
    ]
}

/// An item whose name is being edited in place (F3.5).
struct Renaming {
    id: ItemId,
    input: Entity<InputState>,
    _events: Subscription,
}

/// The item being dragged (F3.7); it also draws what follows the pointer.
#[derive(Clone)]
struct DraggedItem {
    id: ItemId,
    name: SharedString,
    kind: ItemKind,
    method: HttpMethod,
    grab_offset: Point<Pixels>,
}

impl Render for DraggedItem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let lead: AnyElement = match self.kind {
            ItemKind::Folder => Icon::new(IconName::FolderClosed)
                .small()
                .text_color(theme.muted_foreground)
                .into_any_element(),
            ItemKind::Api => div()
                .text_size(rems(0.72))
                .font_bold()
                .text_color(method_color(self.method, cx))
                .child(method_label(self.method))
                .into_any_element(),
        };
        let pill = h_flex()
            .px_2p5()
            .py_1()
            .gap_1p5()
            .items_center()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(crate::views::design::overlay_border(cx))
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .shadow_lg()
            .child(lead)
            .child(
                div()
                    .max_w(px(220.))
                    .overflow_hidden()
                    .font_medium()
                    .child(crate::views::ellipsis_text(self.name.clone())),
            );
        // Offset upper-right from the pointer so full-width row grabs never cover
        // the blue drop dot, horizontal insertion bar, or target row label.
        div().child(
            pill.relative()
                .left(self.grab_offset.x + px(14.))
                .top(self.grab_offset.y - px(34.)),
        )
    }
}

/// Where the dragged item would land, as drawn.
#[derive(Clone, Debug, PartialEq)]
enum DropTarget {
    Row {
        id: ItemId,
        position: DropPosition,
    },
    /// Below every row: the end of the top level.
    End,
}

pub struct TreePanel {
    state: Entity<WorkspaceState>,
    search: Entity<InputState>,
    renaming: Option<Renaming>,
    /// PERF-1: the rows are a uniform list — only those in view are drawn.
    scroll: UniformListScrollHandle,
    /// A selection to scroll into view once its row is there: the API a
    /// project opens again on (F3.8) — known only once its prefs are read,
    /// maybe after the rows — or one opened from a pin. A row already in
    /// view stays where it is.
    reveal: Option<ItemId>,
    /// The rows as last drawn; the pointer is read against them.
    drawn: Rc<[Row]>,
    dragging: Option<ItemId>,
    drop_target: Option<DropTarget>,
    /// The tree's own focus, for its keys.
    focus: FocusHandle,
    /// The row the keys act on: an API or a folder. The selected API's row
    /// when there is none (or it has gone).
    cursor: Option<ItemId>,
    /// The selection the cursor was last put beside: one made elsewhere (a
    /// pin) takes the cursor with it.
    seen_selection: Option<ItemId>,
    _subscriptions: Vec<Subscription>,
}

impl TreePanel {
    pub fn new(state: Entity<WorkspaceState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("workspace.search").to_string())
                .clean_on_escape()
        });
        let mut subscriptions = vec![
            cx.observe(&state, |this, state, cx| {
                let selected = state.read(cx).selected().cloned();
                if selected != this.seen_selection {
                    this.seen_selection = selected.clone();
                    this.reveal = selected;
                    this.cursor = None;
                }
                cx.notify();
            }),
            cx.subscribe_in(&search, window, |this, search, event, window, cx| match event {
                InputEvent::Change => {
                    let keyword = search.read(cx).value().to_string();
                    this.state.update(cx, |state, cx| state.set_keyword(keyword, cx));
                }
                // What was searched for, opened: the first API found.
                InputEvent::PressEnter { .. } => {
                    let rows = this.state.read(cx).rows();
                    if let Some(index) = rows.iter().position(|row| row.kind == ItemKind::Api) {
                        this.focus.focus(window, cx);
                        this.put_cursor(&rows, index, cx);
                    }
                }
                _ => {}
            }),
        ];
        if let Some(store) = cx.try_global::<AppStore>() {
            let app = store.state().clone();
            subscriptions.push(cx.observe(&app, |_, _, cx| cx.notify()));
        }
        Self {
            state,
            search,
            renaming: None,
            scroll: UniformListScrollHandle::new(),
            reveal: None,
            drawn: Rc::from([]),
            dragging: None,
            drop_target: None,
            focus: cx.focus_handle(),
            cursor: None,
            seen_selection: None,
            _subscriptions: subscriptions,
        }
    }

    /// Ctrl+N / Ctrl+Shift+N create inside the row that has the keys (#45).
    /// The workspace still handles the same keys from the editor, at the root.
    fn new_here(&mut self, kind: ItemKind, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.cursor_folder(cx);
        new_item(&self.state.downgrade(), parent, kind, window, cx);
    }

    /// F10.5, where the cursor is.
    fn paste_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.cursor_folder(cx);
        paste_curl(&self.state.downgrade(), parent, window, cx);
    }

    /// The folder a new item at the cursor goes in.
    fn cursor_folder(&self, cx: &App) -> Option<ItemId> {
        let rows = self.state.read(cx).rows();
        self.cursor_at(&rows, cx)
            .and_then(|index| rows.get(index))
            .and_then(Row::insertion_parent)
    }

    /// Where the cursor is among `rows`.
    fn cursor_at(&self, rows: &[Row], cx: &App) -> Option<usize> {
        let selected = self.state.read(cx).selected();
        let find = |id: Option<&ItemId>| id.and_then(|id| rows.iter().position(|row| &row.id == id));
        find(self.cursor.as_ref()).or_else(|| find(selected))
    }

    /// Moves the cursor to `rows[index]`, in view; an API there is opened.
    fn put_cursor(&mut self, rows: &[Row], index: usize, cx: &mut Context<Self>) {
        let Some(row) = rows.get(index) else { return };
        if row.kind == ItemKind::Api {
            self.state.update(cx, |state, cx| state.select(&row.id, cx));
        }
        self.cursor = Some(row.id.clone());
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let rows = self.state.read(cx).rows();
        let last = rows.len().saturating_sub(1);
        let index = match self.cursor_at(&rows, cx) {
            Some(index) if forward => (index + 1).min(last),
            Some(index) => index.saturating_sub(1),
            None if forward => 0,
            None => last,
        };
        self.put_cursor(&rows, index, cx);
    }

    /// Left: an open folder closes; anything else goes to its folder.
    /// Right: a closed folder opens; an open one is gone into. A search
    /// opens every folder, so it only moves.
    fn close_or_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let rows = self.state.read(cx).rows();
        let Some(index) = self.cursor_at(&rows, cx) else { return };
        let row = &rows[index];
        let searching = !self.state.read(cx).keyword().trim().is_empty();
        let folder = row.kind == ItemKind::Folder;
        if folder && row.open != open && !searching {
            let id = row.id.clone();
            self.cursor = Some(id.clone());
            self.state.update(cx, |state, cx| state.toggle_folder(&id, cx));
        } else if open {
            if folder && rows.get(index + 1).is_some_and(|next| next.depth > row.depth) {
                self.put_cursor(&rows, index + 1, cx);
            }
        } else if let Some(parent) = rows
            .iter()
            .position(|candidate| Some(&candidate.id) == row.parent.as_ref())
        {
            self.put_cursor(&rows, parent, cx);
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let rows = self.state.read(cx).rows();
        if let Some(row) = self.cursor_at(&rows, cx).map(|index| &rows[index])
            && row.kind == ItemKind::Folder
        {
            let id = row.id.clone();
            self.state.update(cx, |state, cx| state.toggle_folder(&id, cx));
        }
    }

    /// The keys to the search, its text selected to type over (#64).
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// The row the keys act on, when the tree has them and may be changed.
    fn editable_cursor(&self, window: &Window, cx: &App) -> Option<(ItemId, String, ItemKind)> {
        if !self.focus.is_focused(window) || !self.state.read(cx).editable() {
            return None;
        }
        let rows = self.state.read(cx).rows();
        let row = &rows[self.cursor_at(&rows, cx)?];
        let name = self.state.read(cx).tree().get(&row.id)?.name().to_string();
        Some((row.id.clone(), name, row.kind))
    }

    fn remove_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, name, kind)) = self.editable_cursor(window, cx) {
            if !self.state.read(cx).can_delete_item(&id) {
                window.push_notification(
                    gpui_kit::component::notification::Notification::warning(
                        t!("project_auth.delete_restricted_notice").to_string(),
                    ),
                    cx,
                );
                return;
            }
            confirm_delete(&self.state.downgrade(), id, &name, kind, window, cx);
        }
    }

    /// An API's copy, beside it; a folder has none.
    fn duplicate_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, name, ItemKind::Api)) = self.editable_cursor(window, cx) {
            let name = t!("workspace.copy_name", name = name).to_string();
            self.state.update(cx, |state, cx| state.duplicate(&id, name, cx));
        }
    }

    fn rename_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || !self.state.read(cx).editable() {
            return;
        }
        let rows = self.state.read(cx).rows();
        let Some(index) = self.cursor_at(&rows, cx) else { return };
        let id = rows[index].id.clone();
        let name = self.state.read(cx).tree().get(&id).map(|node| node.name().to_string());
        if let Some(name) = name {
            self.start_rename(id, name, window, cx);
        }
    }

    /// The target under the pointer, if dropping there moves `moving`. Rows
    /// are all [`row_height`] tall, so the row is the pointer's offset into
    /// the scrolled list. A folder's middle half means into it; the edges,
    /// and an API's halves, mean beside.
    fn drop_target_at(
        &self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        moving: &ItemId,
        cx: &App,
    ) -> Option<DropTarget> {
        if !bounds.contains(&position) {
            return None;
        }
        let scrolled = self.scroll.0.borrow().base_handle.offset().y;
        let y = f32::from(position.y - bounds.origin.y - scrolled) / row_height(cx);
        let target = match self.drawn.get(y.max(0.).floor() as usize) {
            None => DropTarget::End,
            Some(row) => {
                let within = y.fract();
                let position = match row.kind {
                    ItemKind::Folder if within < 0.25 => DropPosition::Above,
                    ItemKind::Folder if within > 0.75 => DropPosition::Below,
                    ItemKind::Folder => DropPosition::Over,
                    ItemKind::Api if within < 0.5 => DropPosition::Above,
                    ItemKind::Api => DropPosition::Below,
                };
                DropTarget::Row {
                    id: row.id.clone(),
                    position,
                }
            }
        };
        self.placement(moving, &target, cx).map(|_| target)
    }

    fn placement(&self, moving: &ItemId, target: &DropTarget, cx: &App) -> Option<Placement> {
        let tree = self.state.read(cx).tree();
        match target {
            DropTarget::Row { id, position } => {
                let open = self.drawn.iter().any(|row| &row.id == id && row.open);
                tree.drop_placement(moving, id, *position, open)
            }
            DropTarget::End => tree.contains(moving).then(Placement::default),
        }
    }

    fn on_drag_move(&mut self, event: &DragMoveEvent<DraggedItem>, cx: &mut Context<Self>) {
        let moving = event.drag(cx).id.clone();
        self.dragging = Some(moving.clone());
        let target = self.drop_target_at(event.event.position, event.bounds, &moving, cx);
        if self.drop_target != target {
            self.drop_target = target;
            cx.notify();
        }
    }

    /// F3.7: the drop moves the item where the indicator showed.
    fn on_drop(&mut self, dragged: &DraggedItem, cx: &mut Context<Self>) {
        self.dragging = None;
        let Some(target) = self.drop_target.take() else {
            cx.notify();
            return;
        };
        if let Some(placement) = self.placement(&dragged.id, &target, cx) {
            let id = dragged.id.clone();
            self.state.update(cx, |state, cx| state.move_item(id, placement, cx));
        }
        cx.notify();
    }

    /// F3.5: the name becomes an input; Enter or leaving it saves, Escape
    /// does not.
    fn start_rename(&mut self, id: ItemId, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        input.focus_handle(cx).focus(window, cx);
        // Typing replaces the old name; an arrow key keeps it.
        input.update(cx, |input, cx| input.select_all(window, cx));
        let events = cx.subscribe(&input, |this, _, event, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_rename(cx),
            _ => {}
        });
        self.renaming = Some(Renaming {
            id,
            input,
            _events: events,
        });
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        let name = renaming.input.read(cx).value().trim().to_string();
        let unchanged = self
            .state
            .read(cx)
            .tree()
            .get(&renaming.id)
            .is_some_and(|node| node.name() == name);
        // An empty name is not saved (F3.5): the old one stays.
        if !name.is_empty() && !unchanged {
            self.state.update(cx, |state, cx| state.rename(renaming.id, name, cx));
        }
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            cx.notify();
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = crate::views::design::vibrant_muted(cx);
        let state = self.state.downgrade();
        let editable = self.state.read(cx).editable();
        let has_open_folder = self
            .state
            .read(cx)
            .rows()
            .iter()
            .any(|row| row.kind == ItemKind::Folder && row.open);
        let hairline = crate::views::design::subtle_hairline(cx);
        let show_tabs = cx
            .try_global::<AppStore>()
            .is_none_or(|store| store.state().read(cx).prefs().text.show_tabs);
        let height = if show_tabs { px(36.) } else { px(44.) };
        let for_more = state.clone();
        h_flex()
            .h(height)
            .px_2()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(hairline)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // Down from the search goes on into what it found.
                    .capture_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                        let keystroke = &event.keystroke;
                        if keystroke.key == "down" && !keystroke.modifiers.modified() {
                            cx.stop_propagation();
                            this.focus.focus(window, cx);
                            let rows = this.state.read(cx).rows();
                            let index = this.cursor_at(&rows, cx).unwrap_or(0);
                            this.put_cursor(&rows, index, cx);
                        }
                    }))
                    .child(
                        Input::new(&self.search)
                            .small()
                            .min_h(crate::views::design::COMPACT_ACTION_MIN)
                            .w_full()
                            .cleanable(true)
                            .prefix(Icon::new(IconName::Search).text_color(muted)),
                    ),
            )
            .when_some(super::tree_filter::render_filter_button(&self.state, cx), |bar, btn| {
                bar.child(btn)
            })
            .child(
                Button::new("tree-new")
                    .ghost()
                    .small()
                    .min_w(crate::views::design::COMPACT_ACTION_MIN)
                    .min_h(crate::views::design::COMPACT_ACTION_MIN)
                    .icon(IconName::Plus)
                    .tooltip(t!("workspace.new").to_string())
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                        new_menu(menu, &state, editable, cx)
                    }),
            )
            .child(
                Button::new("tree-more")
                    .ghost()
                    .small()
                    .min_w(crate::views::design::COMPACT_ACTION_MIN)
                    .min_h(crate::views::design::COMPACT_ACTION_MIN)
                    .icon(IconName::Ellipsis)
                    .tooltip(t!("workspace.more").to_string())
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                        project_more_menu(menu, &for_more, editable, window, cx)
                    }),
            )
            .child(
                Button::new("tree-collapse")
                    .ghost()
                    .small()
                    .min_w(crate::views::design::COMPACT_ACTION_MIN)
                    .min_h(crate::views::design::COMPACT_ACTION_MIN)
                    .disabled(!has_open_folder)
                    // Drawing in, as collapsing does; up-and-down reads as
                    // a picker.
                    .icon(Icons::ChevronsDownUp)
                    .tooltip(t!("workspace.collapse_all").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.collapse_all(cx));
                    })),
            )
    }

    /// One row; `local` the reader's own items (server-sync §3.4), marked
    /// as theirs.
    fn render_row(&self, row: &Row, cursor: bool, local: &HashSet<ItemId>, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let Some(node) = state.tree().get(&row.id) else {
            return div().into_any_element();
        };
        let editable = state.editable();
        let muted = crate::views::design::vibrant_muted(cx);
        let theme = cx.theme();
        let selected = state.selected() == Some(&row.id);
        let pinned = state.is_pinned(&row.id);
        let own = local.contains(&row.id);
        let viewers: Vec<cyberapi_core::presence::ApiViewer> = if !own && row.kind == ItemKind::Api {
            state.viewers_for(&row.id).into_iter().cloned().collect()
        } else {
            Vec::new()
        };
        let presence_refs: Vec<&cyberapi_core::presence::ApiViewer> = viewers.iter().collect();
        let presence_pills =
            super::presence_pills::render_presence_pills("tree-presence", &row.id, &presence_refs, 2, cx);
        // What a folder holds, folded or not.
        let count = (row.kind == ItemKind::Folder)
            .then(|| state.tree().api_count(&row.id))
            .filter(|count| *count > 0);
        let status = if row.kind == ItemKind::Api {
            node.status()
        } else {
            ApiStatus::None
        };
        let status_indicator = super::status_tags_bar::render_tree_status_indicator(status, cx);
        let deprecated = status == ApiStatus::Deprecated;
        let highlight_keyword = SearchQuery::parse(state.keyword(), &ApiFilter::default())
            .text()
            .to_string();
        let (id, name, kind) = (row.id.clone(), node.name().to_string(), row.kind);
        let key = SharedString::from(format!("tree-row-{id}"));

        let icon: AnyElement = match kind {
            ItemKind::Folder => h_flex()
                .gap_1()
                .items_center()
                .child(
                    Icon::new(if row.open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .xsmall()
                    .text_color(muted),
                )
                .child(
                    Icon::new(if row.open {
                        IconName::FolderOpen
                    } else {
                        IconName::FolderClosed
                    })
                    .small()
                    .text_color(if row.open { theme.foreground } else { muted }),
                )
                .into_any_element(),
            // The method as coloured text, short enough for one width: a
            // filled badge on every row outweighs the names beside it. In
            // rems, so it grows with the names; wide enough that PATCH keeps
            // its distance from them.
            ItemKind::Api => div()
                .w(rems(2.75))
                .flex_none()
                .text_size(rems(0.75))
                .font_bold()
                .text_color(method_color(node.method(), cx))
                .child(method_label(node.method()))
                .into_any_element(),
        };
        let label: AnyElement = match &self.renaming {
            Some(renaming) if renaming.id == id => div()
                .flex_1()
                // Escape belongs to the rename, before the input sees it.
                .capture_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.cancel_rename(cx);
                    }
                }))
                .child(Input::new(&renaming.input).small())
                .into_any_element(),
            _ => div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .when(selected, |this| this.font_medium())
                .when(deprecated, |this| this.line_through().text_color(muted))
                .child(crate::views::ellipsis_marked(&name, &highlight_keyword, cx))
                .into_any_element(),
        };

        let view = cx.entity().downgrade();
        let menu_state = self.state.downgrade();
        let (menu_id, menu_name) = (id.clone(), name.clone());
        let renaming = self.renaming.as_ref().is_some_and(|renaming| renaming.id == id);
        let is_dragging = self.dragging.as_ref() == Some(&id);
        let dragged = DraggedItem {
            id: id.clone(),
            name: name.clone().into(),
            kind,
            method: node.method(),
            grab_offset: Point::default(),
        };
        let drop = match &self.drop_target {
            Some(DropTarget::Row { id: target, position }) if *target == id => Some(*position),
            _ => None,
        };
        // A line between rows, indented to the level the item would join.
        let guide = theme.foreground.opacity(0.1);
        let pin_group = SharedString::from(format!("tree-pin-{id}"));
        let line_depth = match drop {
            Some(DropPosition::Below) if kind == ItemKind::Folder && row.open => row.depth + 1,
            _ => row.depth,
        };
        h_flex()
            .id(key)
            .group(pin_group.clone())
            .relative()
            // A uniform list lays each row out alone: the width is said.
            .w_full()
            .h(px(row_height(cx)))
            .pl(px(8. + INDENT * row.depth as f32))
            .pr_2()
            .gap_1p5()
            .items_center()
            .rounded(theme.radius)
            .text_sm()
            .when(is_dragging, |this| this.opacity(0.45))
            .when(selected, |this| {
                let selected_active = crate::views::design::active_selected_bg(cx);
                this.bg(theme.list_active)
                    .active(move |style| style.bg(selected_active))
            })
            .when(!selected, |this| {
                let hover = theme.list_hover;
                let wash = crate::views::design::active_wash(cx);
                this.hover(move |style| style.bg(hover))
                    .active(move |style| style.bg(wash))
            })
            .when(drop == Some(DropPosition::Over), |this| this.bg(theme.drop_target))
            .when_some(
                drop.filter(|position| *position != DropPosition::Over),
                |this, position| {
                    let line = div()
                        .absolute()
                        .left(px(8. + INDENT * line_depth as f32))
                        .right_0()
                        .h(px(2.))
                        .bg(theme.primary)
                        .child(
                            div()
                                .absolute()
                                .left(px(-2.))
                                .top(px(-2.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(theme.primary),
                        );
                    this.child(match position {
                        DropPosition::Above => line.top_0(),
                        _ => line.bottom_0(),
                    })
                },
            )
            .when(!renaming && editable, |this| {
                let drag_view = view.clone();
                let drag_id = id.clone();
                this.on_drag(dragged, move |dragged, offset, _, cx| {
                    let _ = drag_view.update(cx, |this, cx| {
                        this.dragging = Some(drag_id.clone());
                        cx.notify();
                    });
                    let mut preview = dragged.clone();
                    preview.grab_offset = offset;
                    cx.new(|_| preview)
                })
            })
            // A line down each level the row is inside, under its folder's
            // chevron: where a folder's contents end shows at a glance.
            .children((0..row.depth).map(|level| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(8. + INDENT * level as f32 + 5.5))
                    .w(px(1.))
                    .bg(guide)
            }))
            // Where the keys are, while they reach the tree.
            .when(cursor, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.ring),
                )
            })
            .child(icon)
            .child(label)
            .when_some(status_indicator, |this, indicator| this.child(indicator))
            .when_some(presence_pills, |this, pills| this.child(pills))
            // Not synced: the reader's alone.
            .when(own, |this| {
                this.child(Icon::new(Icons::CloudOff).xsmall().flex_none().text_color(muted))
            })
            .when_some(count, |this, count| {
                this.child(
                    div()
                        .flex_none()
                        .ml_1()
                        .px_1()
                        .text_xs()
                        .text_color(muted)
                        .font_features(crate::views::design::tabular_nums())
                        .child(count.to_string()),
                )
            })
            .when(kind == ItemKind::Api, |this| {
                let pin_id = id.clone();
                let tip = if pinned {
                    t!("workspace.unpin")
                } else {
                    t!("workspace.pin")
                }
                .to_string();
                let color = if pinned { theme.foreground } else { muted };
                // Hidden until the row is hovered, so a long list is not a
                // column of pins; pinned ones stay, dark. The click is the
                // pin's, not the row's.
                this.child(
                    div()
                        .flex_none()
                        .when(!pinned, |pin| {
                            pin.invisible().group_hover(pin_group.clone(), |style| style.visible())
                        })
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            Button::new(SharedString::from(format!("tree-pin-{pin_id}")))
                                .ghost()
                                .xsmall()
                                .compact()
                                .min_w(px(22.))
                                .min_h(px(22.))
                                .tooltip(tip.clone())
                                .accessibility_label(tip)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.state.update(cx, |state, cx| {
                                        let pinned = state.is_pinned(&pin_id);
                                        state.set_pinned(&pin_id, !pinned, cx);
                                    });
                                }))
                                .child(Icon::new(Icons::Pin).xsmall().text_color(color)),
                        ),
                )
            })
            .on_click(cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                // A click hands the keys to the tree, at this row.
                this.focus.focus(window, cx);
                this.cursor = Some(id.clone());
                this.click(&id, kind, event.click_count(), editable, &name, window, cx);
            }))
            .context_menu(move |menu, window, cx| {
                item_menu(
                    menu,
                    &view,
                    &menu_state,
                    &menu_id,
                    &menu_name,
                    kind,
                    editable,
                    window,
                    cx,
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn click(
        &mut self,
        id: &ItemId,
        kind: ItemKind,
        clicks: usize,
        editable: bool,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            ItemKind::Folder => {
                self.state.update(cx, |state, cx| state.toggle_folder(id, cx));
            }
            ItemKind::Api if clicks >= 2 && editable => {
                self.start_rename(id.clone(), name.to_string(), window, cx);
            }
            ItemKind::Api => self.state.update(cx, |state, cx| state.select(id, cx)),
        }
    }

    fn render_body(&mut self, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let load = state.load().clone();
        let empty = state.tree().is_empty();
        let keyword = state.keyword().trim().to_string();
        let rows = state.rows();
        let muted = crate::views::design::vibrant_muted(cx);
        match load {
            Load::Loading if empty => h_flex()
                .flex_1()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .child(Spinner::new())
                .child(t!("workspace.loading").to_string())
                .into_any_element(),
            Load::Failed(error) if empty => notice(
                IconName::CircleX,
                t!("workspace.load_failed").to_string(),
                crate::i18n::store_error(&error),
                vec![
                    Button::new("tree-retry")
                        .outline()
                        .small()
                        .label(t!("common.retry").to_string())
                        .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.reload(cx)))),
                ],
            ),
            _ if empty => {
                let (state, for_import) = (self.state.downgrade(), self.state.downgrade());
                // A viewer's empty project has nothing to offer.
                let actions = self.state.read(cx).editable().then(|| {
                    vec![
                        Button::new("tree-empty-new")
                            .primary()
                            .small()
                            .icon(IconName::Plus)
                            .label(t!("workspace.new_api").to_string())
                            .on_click(move |_, window, cx| new_item(&state, None, ItemKind::Api, window, cx)),
                        // F10.1: a cURL command, a Postman or OpenAPI file…
                        Button::new("tree-empty-import")
                            .outline()
                            .small()
                            .icon(Icons::Import)
                            .label(t!("import.title").to_string())
                            .on_click(move |_, window, cx| open_import_dialog(for_import.clone(), None, window, cx)),
                    ]
                });
                notice(
                    IconName::Inbox,
                    t!("workspace.empty_title").to_string(),
                    t!("workspace.empty_description").to_string(),
                    actions.unwrap_or_default(),
                )
            }
            _ if rows.is_empty() => {
                let has_filter = !state.filter().is_empty();
                let title = if keyword.is_empty() && has_filter {
                    t!("workspace.filter_no_match").to_string()
                } else {
                    t!("workspace.no_match", keyword = keyword).to_string()
                };
                let actions = if has_filter {
                    let search = self.search.clone();
                    vec![
                        Button::new("tree-empty-clear-filter")
                            .outline()
                            .small()
                            .label(t!("workspace.filter_clear").to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.state.update(cx, |state, cx| state.clear_filter(cx));
                                search.update(cx, |input, cx| input.set_value(String::new(), window, cx));
                            })),
                    ]
                } else {
                    Vec::new()
                };
                notice(IconName::Search, title, String::new(), actions)
            }
            _ => {
                if let Some(index) = self
                    .reveal
                    .as_ref()
                    .and_then(|id| rows.iter().position(|row| &row.id == id))
                {
                    // Done as the list is laid out, drawn before or not.
                    self.reveal = None;
                    self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                }
                let cursor = focused.then(|| self.cursor_at(&rows, cx)).flatten();
                let local = self.state.read(cx).local_members();
                let count = rows.len();
                self.drawn = rows;
                // Only the rows in view are made, each frame (PERF-1).
                let list = uniform_list(
                    "tree-rows",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let drawn = this.drawn.clone();
                        range
                            .filter_map(|index| Some((index, drawn.get(index)?)))
                            .map(|(index, row)| this.render_row(row, cursor == Some(index), &local, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .px_1()
                .pb_2();
                let end = self.drop_target == Some(DropTarget::End);
                let primary = cx.theme().primary;
                // Below the last row, where it was a row of its own.
                let end_at = px(count as f32 * row_height(cx)) + self.scroll.0.borrow().base_handle.offset().y;
                let (state, editable) = (self.state.downgrade(), self.state.read(cx).editable());
                // The list keeps its own `UniformListScrollHandle` (drops and
                // keyboard reveals read its offset), wrapped in `ScrollBounce`
                // with `Scrollbar::vertical` overlaid directly over it.
                div()
                    .id("tree-list")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .child(ScrollBounce::new("tree-rows-bounce", &self.scroll, list))
                    .when(end, |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(end_at)
                                .left(px(12.))
                                .right(px(12.))
                                .h(px(2.))
                                .bg(primary)
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-2.))
                                        .top(px(-2.))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(primary),
                                ),
                        )
                    })
                    .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.scroll)))
                    .on_drag_move(
                        cx.listener(|this, event: &DragMoveEvent<DraggedItem>, _, cx| this.on_drag_move(event, cx)),
                    )
                    .on_drop(cx.listener(|this, dragged: &DraggedItem, _, cx| this.on_drop(dragged, cx)))
                    // Below the rows, what the header's button offers: a row
                    // takes its own right-click first.
                    .context_menu(move |menu, window, cx| project_menu(menu, &state, editable, window, cx))
                    .into_any_element()
            }
        }
    }
}

/// What can be added to the project, and its export (F11.1): the menu of
/// the header's button, and of the tree where no row is. A viewer's only
/// item is the export.
/// B1 / B2: export as this app's own format, a Postman collection or an
/// OpenAPI document.
fn export_menu(
    menu: PopupMenu,
    label: String,
    state: &WeakEntity<WorkspaceState>,
    folder: Option<ItemId>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = state.clone();
    menu.submenu_with_icon(
        Some(Icon::new(Icons::Download)),
        label,
        window,
        cx,
        move |menu, _, _| {
            ExportFormat::for_folder(folder.is_some())
                .iter()
                .fold(menu, |menu, format| {
                    let (state, folder, format) = (state.clone(), folder.clone(), *format);
                    let label = match format {
                        ExportFormat::CyberApi => t!("export.as_cyberapi"),
                        ExportFormat::Directory => t!("export.as_directory"),
                        ExportFormat::Postman => t!("export.as_postman"),
                        ExportFormat::OpenApi => t!("export.as_openapi"),
                        ExportFormat::Har => t!("export.as_har"),
                        ExportFormat::Http => t!("export.as_http"),
                        ExportFormat::Html => t!("export.as_html"),
                        ExportFormat::Markdown => t!("export.as_markdown"),
                    };
                    menu.item(
                        PopupMenuItem::new(label.to_string())
                            .on_click(move |_, window, cx| export(&state, folder.clone(), format, window, cx)),
                    )
                })
        },
    )
}

/// Creation and import actions for the `+` (`tree-new`) button in the tree header.
fn new_menu(menu: PopupMenu, state: &WeakEntity<WorkspaceState>, editable: bool, cx: &App) -> PopupMenu {
    let (for_api, for_folder) = (state.clone(), state.clone());
    let (for_paste, for_import, for_mirror) = (state.clone(), state.clone(), state.clone());
    let has_mirror_import = state
        .upgrade()
        .is_some_and(|ws| ws.read(cx).can_import_from_git_mirror());
    let menu = if editable {
        menu.item(
            PopupMenuItem::new(t!("workspace.new_api").to_string())
                .icon(Icons::FilePlus)
                // Its shortcut beside it, where it reaches the app;
                // the click is the handler's.
                .when(this_build::takes_new_keys(), |item| item.action(Box::new(NewApi)))
                .on_click(move |_, window, cx| new_item(&for_api, None, ItemKind::Api, window, cx)),
        )
        .item(
            PopupMenuItem::new(t!("workspace.new_folder").to_string())
                .icon(Icons::FolderPlus)
                .when(this_build::takes_new_keys(), |item| item.action(Box::new(NewFolder)))
                .on_click(move |_, window, cx| new_item(&for_folder, None, ItemKind::Folder, window, cx)),
        )
        .item(
            PopupMenuItem::new(t!("schemas.new_menu").to_string())
                .icon(Icons::FileCode)
                .on_click({
                    let state = state.clone();
                    move |_, window, cx| {
                        if let Some(ws) = state.upgrade() {
                            super::schemas_dialog::open_schemas_dialog_new(ws, window, cx);
                        }
                    }
                }),
        )
        .separator()
        // F10.5: the clipboard is read on this click.
        .item(
            PopupMenuItem::new(t!("import.paste_curl").to_string())
                .icon(Icons::ClipboardPaste)
                .action(Box::new(PasteCurl))
                .on_click(move |_, window, cx| paste_curl(&for_paste, None, window, cx)),
        )
        // F10.1.
        .item(
            PopupMenuItem::new(t!("import.title").to_string())
                .icon(Icons::Import)
                .on_click(move |_, window, cx| open_import_dialog(for_import.clone(), None, window, cx)),
        )
        // G9b.
        .when(has_mirror_import, |menu| {
            menu.item(
                PopupMenuItem::new(t!("import.from_mirror").to_string())
                    .icon(Icons::Import)
                    .on_click(move |_, window, cx| {
                        super::mirror_import_dialog::open_mirror_import_dialog(for_mirror.clone(), window, cx)
                    }),
            )
        })
        .separator()
    } else {
        menu
    };
    // F1: a scratch request is the reader's, so a viewer may make one too.
    let for_scratch = state.clone();
    menu.item(
        PopupMenuItem::new(t!("workspace.new_scratch").to_string())
            .icon(Icons::FilePlus)
            .on_click(move |_, _, cx| {
                let _ = for_scratch.update(cx, |state, cx| {
                    state.new_scratch(t!("workspace.scratch_name").to_string(), cx);
                });
            }),
    )
}

/// Project-wide operations for the `⋯` (`tree-more`) button in the tree header.
fn project_more_menu(
    menu: PopupMenu,
    state: &WeakEntity<WorkspaceState>,
    editable: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (for_source, for_mirror, for_replace, for_export) =
        (state.clone(), state.clone(), state.clone(), state.clone());
    let has_mirror_import = state
        .upgrade()
        .is_some_and(|ws| ws.read(cx).can_import_from_git_mirror());
    let has_source_updates = state
        .upgrade()
        .is_some_and(|ws| ws.read(cx).source_updates(None).is_some());
    let source_label = if has_source_updates {
        t!("source.open_updates").to_string()
    } else {
        t!("source.open").to_string()
    };
    let menu = if editable {
        // B7 / B10.
        menu.item(
            PopupMenuItem::new(source_label)
                .icon(Icons::RefreshCw)
                .on_click(move |_, window, cx| {
                    if let Some(state) = for_source.upgrade() {
                        super::source_dialog::open_source_dialog(state, window, cx);
                    }
                }),
        )
        // G9b.
        .when(has_mirror_import, |menu| {
            menu.item(
                PopupMenuItem::new(t!("import.from_mirror").to_string())
                    .icon(Icons::Import)
                    .on_click(move |_, window, cx| {
                        super::mirror_import_dialog::open_mirror_import_dialog(for_mirror.clone(), window, cx)
                    }),
            )
        })
        // F15: project-wide find and replace.
        .item(
            PopupMenuItem::new(t!("find_replace.open").to_string())
                .icon(Icons::Search)
                .on_click(move |_, window, cx| {
                    if let Some(state) = for_replace.upgrade() {
                        super::find_replace_dialog::open_find_replace_dialog(state, None, window, cx);
                    }
                }),
        )
        .separator()
    } else {
        menu
    };
    // UI-4: project-wide variables, global headers and authentication right in
    // the project's own menu, where a reader looks before the app's settings.
    let menu = [
        (
            cyberapi_core::model::VariableCategory::Environment,
            t!("variables.env_title"),
            Icons::Globe,
        ),
        (
            cyberapi_core::model::VariableCategory::Custom,
            t!("variables.custom_title"),
            Icons::Braces,
        ),
        (
            cyberapi_core::model::VariableCategory::GlobalRequestHeader,
            t!("variables.headers_title"),
            Icons::Heading,
        ),
    ]
    .into_iter()
    .fold(menu, |menu, (category, label, icon)| {
        let workspace = state.clone();
        menu.item(
            PopupMenuItem::new(label.to_string())
                .icon(icon)
                .on_click(move |_, window, cx| {
                    if let Some(workspace) = workspace.upgrade() {
                        crate::views::open_variables_dialog(&workspace, category, window, cx);
                    }
                }),
        )
    });
    let for_auth = state.clone();
    let for_schemas = state.clone();
    let menu = menu
        .item(
            PopupMenuItem::new(t!("project_auth.menu").to_string())
                .icon(Icons::KeyRound)
                .on_click(move |_, window, cx| {
                    if let Some(workspace) = for_auth.upgrade() {
                        crate::views::open_project_auth(&workspace, window, cx);
                    }
                }),
        )
        .item(
            PopupMenuItem::new(t!("schemas.menu").to_string())
                .icon(Icons::FileCode)
                .on_click(move |_, window, cx| {
                    if let Some(workspace) = for_schemas.upgrade() {
                        super::schemas_dialog::open_schemas_dialog(workspace, window, cx);
                    }
                }),
        )
        .separator();
    // G4: a server project's versions; a viewer reads them.
    let keeps_versions = state.upgrade().is_some_and(|state| state.read(cx).keeps_versions(cx));
    let for_versions = state.clone();
    let menu = menu.when(keeps_versions, |menu| {
        menu.item(
            PopupMenuItem::new(t!("versions.open").to_string())
                .icon(Icons::ArchiveRestore)
                .on_click(move |_, window, cx| {
                    if let Some(state) = for_versions.upgrade() {
                        super::versions_dialog::open_versions_dialog(state, window, cx);
                    }
                }),
        )
    });
    // Step 8: server change reviews + submit for review when local unsynced changes exist.
    let (supports_reviews, open_reviews, can_submit_review) = state
        .upgrade()
        .map(|s| {
            let ws = s.read(cx);
            (
                ws.supports_reviews(cx),
                ws.open_review_count(),
                ws.editable() && ws.unsynced(),
            )
        })
        .unwrap_or((false, 0, false));
    let for_reviews = state.clone();
    let for_submit_review = state.clone();
    let menu = menu.when(supports_reviews, |menu| {
        let label = if open_reviews > 0 {
            t!("reviews.menu_count", count = open_reviews).to_string()
        } else {
            t!("reviews.menu").to_string()
        };
        menu.item(
            PopupMenuItem::new(label)
                .icon(Icons::GitPullRequest)
                .on_click(move |_, window, cx| {
                    if let Some(state) = for_reviews.upgrade() {
                        super::reviews_dialog::open_reviews_dialog(state, false, window, cx);
                    }
                }),
        )
        .when(can_submit_review, |menu| {
            menu.item(
                PopupMenuItem::new(t!("reviews.submit_menu").to_string())
                    .icon(Icons::GitPullRequestCreate)
                    .on_click(move |_, window, cx| {
                        if let Some(state) = for_submit_review.upgrade() {
                            super::reviews_dialog::open_reviews_dialog(state, true, window, cx);
                        }
                    }),
            )
        })
    });
    let keeps_monitors = state.upgrade().is_some_and(|state| state.read(cx).keeps_monitors(cx));
    let for_monitors = state.clone();
    let menu = menu.when(keeps_monitors, |menu| {
        menu.item(
            PopupMenuItem::new(t!("monitors.open").to_string())
                .icon(Icons::Monitor)
                .on_click(move |_, window, cx| {
                    if let Some(state) = for_monitors.upgrade() {
                        super::monitors::open_monitors_dialog(state, window, cx);
                    }
                }),
        )
    });
    // G2 / G2b: the project's mock server (local on desktop, or shared on
    // the bridge for a server project); anyone sends, so anyone mocks.
    let for_mock = state.clone();
    let mocking = state.upgrade().and_then(|state| state.read(cx).mock_address(cx));
    let has_server_mock = state
        .upgrade()
        .is_some_and(|state| state.read(cx).server_mock_url(cx).is_some());
    let menu = menu.when(crate::this_build::serves_mocks() || has_server_mock, |menu| {
        let label = match &mocking {
            Some(address) => t!("mock.open_running", address = address).to_string(),
            None => t!("mock.open").to_string(),
        };
        menu.item(
            PopupMenuItem::new(label)
                .icon(Icons::Server)
                .on_click(move |_, window, cx| {
                    if let Some(state) = for_mock.upgrade() {
                        super::mock_dialog::open_mock_dialog(state, window, cx);
                    }
                }),
        )
    });
    // A3, A12, D4: anyone sends, so anyone runs, sees run records, and has a history.
    let (for_recent, for_run, for_records) = (state.clone(), state.clone(), state.clone());
    let menu = menu.item(
        PopupMenuItem::new(t!("run.project").to_string())
            .icon(Icons::Play)
            .on_click(move |_, window, cx| {
                if let Some(state) = for_run.upgrade() {
                    super::run_dialog::open_run_dialog(state, None, window, cx);
                }
            }),
    );
    let menu = menu.item(
        PopupMenuItem::new(t!("run_records.open").to_string())
            .icon(Icons::ListTree)
            .on_click(move |_, window, cx| {
                if let Some(state) = for_records.upgrade() {
                    super::run_records_dialog::open_run_records_dialog(state, None, None, window, cx);
                }
            }),
    );
    let menu = menu.item(
        PopupMenuItem::new(t!("recent.open").to_string())
            .icon(Icons::Clock)
            .on_click(move |_, window, cx| {
                if let Some(state) = for_recent.upgrade() {
                    super::recent_dialog::open_recent_dialog(state, window, cx);
                }
            }),
    );
    let menu = menu.item(
        PopupMenuItem::new(t!("global_history.open").to_string())
            .icon(Icons::Clock)
            .on_click(|_, window, cx| {
                crate::views::open_global_history_dialog(window, cx);
            }),
    );
    // G3: read-only HTML documentation hosted on the bridge for a server project.
    // Whether that page is public is chosen in the home page's Edit project dialog.
    let docs_url = state.upgrade().and_then(|state| state.read(cx).server_docs_url(cx));
    let menu = menu.when_some(docs_url, |menu, url| {
        menu.item(
            PopupMenuItem::new(t!("docs.online_open").to_string())
                .icon(Icons::BookOpen)
                .on_click(move |_, window, cx| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url.clone()));
                    window.push_notification(Notification::info(t!("docs.online_copied").to_string()), cx);
                    cx.open_url(&url);
                }),
        )
    });
    // F11.1: a viewer may export too.
    let for_md = state.clone();
    let menu = menu.item(
        PopupMenuItem::new(t!("docs.copy_project_markdown").to_string())
            .icon(Icons::BookOpen)
            .on_click(move |_, _, cx| {
                let _ = for_md.update(cx, |state, cx| state.copy_project_markdown(cx));
            }),
    );
    export_menu(menu, t!("export.project").to_string(), &for_export, None, window, cx)
}

fn project_menu(
    menu: PopupMenu,
    state: &WeakEntity<WorkspaceState>,
    editable: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let menu = new_menu(menu, state, editable, cx).separator();
    project_more_menu(menu, state, editable, window, cx)
}

/// An item's menu (F3.9 / F3.10). A viewer only pins and exports.
#[allow(clippy::too_many_arguments)]
fn item_menu(
    menu: PopupMenu,
    view: &WeakEntity<TreePanel>,
    state: &WeakEntity<WorkspaceState>,
    id: &ItemId,
    name: &str,
    kind: ItemKind,
    editable: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let pinned = state.upgrade().is_some_and(|state| state.read(cx).is_pinned(id));
    let menu = match kind {
        ItemKind::Folder => {
            let (for_api, for_folder, parent) = (state.clone(), state.clone(), id.clone());
            let folder = parent.clone();
            let (for_import, into) = (state.clone(), id.clone());
            let (for_source, source_folder) = (state.clone(), id.clone());
            let (for_replace, replace_folder) = (state.clone(), id.clone());
            let folder_has_updates = state
                .upgrade()
                .is_some_and(|ws| ws.read(cx).source_updates(Some(id)).is_some());
            let folder_source_label = if folder_has_updates {
                t!("source.open_updates").to_string()
            } else {
                t!("source.open").to_string()
            };
            let (for_paste, paste_into) = (state.clone(), id.clone());
            let (for_export, exported) = (state.clone(), id.clone());
            let (for_run, run) = (state.clone(), id.clone());
            // A3: a viewer sends too.
            let menu = menu.item(
                PopupMenuItem::new(t!("run.folder").to_string())
                    .icon(Icons::Play)
                    .on_click(move |_, window, cx| {
                        if let Some(state) = for_run.upgrade() {
                            super::run_dialog::open_run_dialog(state, Some(run.clone()), window, cx);
                        }
                    }),
            );
            let menu = if editable {
                menu.item(
                    PopupMenuItem::new(t!("workspace.new_api").to_string())
                        .icon(Icons::FilePlus)
                        .on_click(move |_, window, cx| {
                            new_item(&for_api, Some(parent.clone()), ItemKind::Api, window, cx)
                        }),
                )
                .item(
                    PopupMenuItem::new(t!("workspace.new_folder").to_string())
                        .icon(Icons::FolderPlus)
                        .on_click(move |_, window, cx| {
                            new_item(&for_folder, Some(folder.clone()), ItemKind::Folder, window, cx)
                        }),
                )
                .item(
                    PopupMenuItem::new(t!("import.paste_curl_into").to_string())
                        .icon(Icons::ClipboardPaste)
                        .on_click(move |_, window, cx| paste_curl(&for_paste, Some(paste_into.clone()), window, cx)),
                )
                .item(
                    PopupMenuItem::new(t!("import.into_folder").to_string())
                        .icon(Icons::Import)
                        .on_click(move |_, window, cx| {
                            open_import_dialog(for_import.clone(), Some(into.clone()), window, cx)
                        }),
                )
                // B9 / B10.
                .item(
                    PopupMenuItem::new(folder_source_label)
                        .icon(Icons::RefreshCw)
                        .on_click(move |_, window, cx| {
                            if let Some(state) = for_source.upgrade() {
                                super::source_dialog::open_folder_source_dialog(
                                    state,
                                    source_folder.clone(),
                                    window,
                                    cx,
                                );
                            }
                        }),
                )
                // F15: folder-scoped find and replace.
                .item(
                    PopupMenuItem::new(t!("find_replace.open_folder").to_string())
                        .icon(Icons::Search)
                        .on_click(move |_, window, cx| {
                            if let Some(state) = for_replace.upgrade() {
                                super::find_replace_dialog::open_find_replace_dialog(
                                    state,
                                    Some(replace_folder.clone()),
                                    window,
                                    cx,
                                );
                            }
                        }),
                )
            } else {
                menu
            };
            let (for_md, md_folder) = (state.clone(), id.clone());
            let menu = menu.item(
                PopupMenuItem::new(t!("docs.copy_folder_markdown").to_string())
                    .icon(Icons::BookOpen)
                    .on_click(move |_, _, cx| {
                        let _ = for_md.update(cx, |state, cx| state.copy_folder_markdown(md_folder.clone(), cx));
                    }),
            );
            export_menu(
                menu,
                t!("export.folder").to_string(),
                &for_export,
                Some(exported),
                window,
                cx,
            )
        }
        ItemKind::Api => {
            let (state, id) = (state.clone(), id.clone());
            let (config_state, config_id) = (state.clone(), id.clone());
            let (curl_state, curl_id) = (state.clone(), id.clone());
            let (md_state, md_id) = (state.clone(), id.clone());
            let (label, pin_icon) = if pinned {
                (t!("workspace.unpin"), Icons::PinOff)
            } else {
                (t!("workspace.pin"), Icons::Pin)
            };
            // F3.9: what a viewer may do too.
            menu.item(
                PopupMenuItem::new(t!("workspace.copy_config").to_string())
                    .icon(Icons::Copy)
                    .on_click(move |_, _, cx| {
                        let _ = config_state.update(cx, |state, cx| state.copy_api_config(config_id.clone(), cx));
                    }),
            )
            .map(|menu| {
                // A gRPC call is a grpcurl command; any other request is
                // offered in every client's code (#69).
                let grpc = curl_state
                    .upgrade()
                    .and_then(|state| state.read(cx).api_method(&curl_id))
                    == Some(HttpMethod::Grpc);
                if grpc {
                    return menu.item(
                        PopupMenuItem::new(t!("response.copy_grpcurl").to_string())
                            .icon(Icons::Terminal)
                            .on_click(move |_, _, cx| {
                                let _ =
                                    curl_state.update(cx, |state, cx| state.copy_code(&curl_id, CodeTarget::Curl, cx));
                            }),
                    );
                }
                menu.submenu_with_icon(
                    Some(Icon::new(Icons::Terminal)),
                    t!("response.copy_as").to_string(),
                    window,
                    cx,
                    move |menu, _, _| {
                        // B6: grouped, a line between.
                        CodeTarget::GROUPS.iter().enumerate().fold(menu, |menu, (at, group)| {
                            let menu = if at == 0 { menu } else { menu.separator() };
                            group.iter().fold(menu, |menu, &target| {
                                let (state, id) = (curl_state.clone(), curl_id.clone());
                                menu.item(PopupMenuItem::new(target.label()).on_click(move |_, _, cx| {
                                    let _ = state.update(cx, |state, cx| state.copy_code(&id, target, cx));
                                }))
                            })
                        })
                    },
                )
            })
            .item(
                PopupMenuItem::new(t!("docs.copy_markdown").to_string())
                    .icon(Icons::BookOpen)
                    .on_click(move |_, _, cx| {
                        let _ = md_state.update(cx, |state, cx| state.copy_api_markdown(md_id.clone(), cx));
                    }),
            )
            .item(
                PopupMenuItem::new(label.to_string())
                    .icon(pin_icon)
                    .on_click(move |_, _, cx| {
                        let _ = state.update(cx, |state, cx| state.set_pinned(&id, !pinned, cx));
                    }),
            )
        }
    };
    // #66: what a folder sets for its APIs; a viewer reads it.
    let menu = match kind {
        ItemKind::Folder => {
            let (settings_state, settings_id) = (state.clone(), id.clone());
            menu.item(
                PopupMenuItem::new(t!("folder_settings.menu").to_string())
                    .icon(Icons::KeyRound)
                    .on_click(move |_, window, cx| {
                        if let Some(workspace) = settings_state.upgrade() {
                            open_folder_settings(&workspace, settings_id.clone(), window, cx);
                        }
                    }),
            )
        }
        // A7: on the desktop, sent over and over; a viewer may send it too.
        ItemKind::Api if this_build::load_tests() => {
            let (load_state, load_id, load_name) = (state.clone(), id.clone(), name.to_string());
            menu.item(
                PopupMenuItem::new(t!("load.menu").to_string())
                    .icon(Icons::Gauge)
                    .on_click(move |_, window, cx| {
                        if let Some(workspace) = load_state.upgrade() {
                            super::load_dialog::open_load_dialog(
                                workspace,
                                load_id.clone(),
                                load_name.clone(),
                                window,
                                cx,
                            );
                        }
                    }),
            )
        }
        ItemKind::Api => menu,
    };
    // F5: into another project; a viewer copies what they read.
    let (copy_state, copy_id, copy_name) = (state.clone(), id.clone(), name.to_string());
    let menu = menu.item(
        PopupMenuItem::new(t!("transfer.copy").to_string())
            .icon(Icons::Send)
            .on_click(move |_, window, cx| {
                open_transfer_dialog(
                    copy_state.clone(),
                    copy_id.clone(),
                    copy_name.clone(),
                    false,
                    window,
                    cx,
                )
            }),
    );
    if !editable {
        return menu;
    }
    let menu = local_item(menu, state, id, cx);
    let can_delete = state.upgrade().is_some_and(|s| s.read(cx).can_delete_item(id));
    let (rename_view, rename_id, rename_name) = (view.clone(), id.clone(), name.to_string());
    let (delete_state, delete_id, delete_name) = (state.clone(), id.clone(), name.to_string());
    let (move_state, move_id, move_name) = (state.clone(), id.clone(), name.to_string());
    let (away_state, away_id, away_name) = (state.clone(), id.clone(), name.to_string());
    let move_away = PopupMenuItem::new(t!("transfer.move").to_string()).icon(Icons::FolderInput);
    let menu = menu
        .separator()
        .item(
            PopupMenuItem::new(t!("workspace.move_to").to_string())
                .icon(Icons::FolderInput)
                .on_click(move |_, window, cx| {
                    open_move_dialog(move_state.clone(), move_id.clone(), move_name.clone(), window, cx)
                }),
        )
        // F5.
        .item(if can_delete {
            move_away.on_click(move |_, window, cx| {
                open_transfer_dialog(away_state.clone(), away_id.clone(), away_name.clone(), true, window, cx)
            })
        } else {
            move_away.disabled(true)
        });
    // An API's copy, to change beside it.
    let menu = match kind {
        ItemKind::Api => {
            let (copy_state, copy_id) = (state.clone(), id.clone());
            let copy_name = t!("workspace.copy_name", name = name).to_string();
            menu.item(
                PopupMenuItem::new(t!("workspace.duplicate").to_string())
                    .icon(Icons::CopyPlus)
                    .action(Box::new(Duplicate))
                    .on_click(move |_, _, cx| {
                        let _ = copy_state.update(cx, |state, cx| state.duplicate(&copy_id, copy_name.clone(), cx));
                    }),
            )
        }
        ItemKind::Folder => menu,
    };
    let delete_item = PopupMenuItem::new(t!("common.delete").to_string())
        .icon(Icons::Trash)
        .action(Box::new(Remove));
    menu.item(
        PopupMenuItem::new(t!("workspace.rename").to_string())
            .icon(Icons::Pencil)
            .action(Box::new(Rename))
            .on_click(move |_, window, cx| {
                let _ = rename_view.update(cx, |this, cx| {
                    this.start_rename(rename_id.clone(), rename_name.clone(), window, cx)
                });
            }),
    )
    .item(if can_delete {
        delete_item.danger().on_click(move |_, window, cx| {
            confirm_delete(&delete_state, delete_id.clone(), &delete_name, kind, window, cx)
        })
    } else {
        delete_item.disabled(true)
    })
}

/// Server-sync §3.4: an item made here, never synced, may stay the
/// reader's own; one of theirs may sync after all.
fn local_item(menu: PopupMenu, state: &WeakEntity<WorkspaceState>, id: &ItemId, cx: &App) -> PopupMenu {
    let Some(workspace) = state.upgrade() else {
        return menu;
    };
    let workspace = workspace.read(cx);
    let (label, icon, local) = if workspace.can_make_local(id) {
        (t!("sync.make_local"), Icons::CloudOff, true)
    } else if workspace.is_local_root(id) {
        (t!("sync.make_synced"), Icons::Cloud, false)
    } else {
        return menu;
    };
    let (state, id) = (state.clone(), id.clone());
    menu.separator().item(
        PopupMenuItem::new(label.to_string())
            .icon(icon)
            .on_click(move |_, _, cx| {
                let _ = state.update(cx, |state, cx| state.set_local(&id, local, cx));
            }),
    )
}

/// A centred state of the whole tree: empty, failed, nothing found.
fn notice(icon: IconName, title: String, description: String, actions: Vec<Button>) -> AnyElement {
    v_flex()
        .flex_1()
        .justify_center()
        .items_center()
        .p_4()
        .child(
            Empty::new()
                .header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(icon)),
                        )
                        .title(EmptyTitle::new().child(title))
                        .when(!description.is_empty(), |header| {
                            header.description(EmptyDescription::new().child(description))
                        }),
                )
                .when(!actions.is_empty(), |empty| {
                    empty.content(EmptyContent::new().child(h_flex().gap_2().children(actions)))
                }),
        )
        .into_any_element()
}

impl Render for TreePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A drag let go outside the tree leaves no target behind.
        if !cx.has_active_drag() {
            self.drop_target = None;
            self.dragging = None;
        }
        let focused = self.focus.is_focused(window);
        v_flex()
            .size_full()
            .bg(crate::views::design::sidebar_bg(cx))
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Previous, window, cx| this.step(false, window, cx)))
            .on_action(cx.listener(|this, _: &Next, window, cx| this.step(true, window, cx)))
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close_or_open(false, window, cx)))
            .on_action(cx.listener(|this, _: &Open, window, cx| this.close_or_open(true, window, cx)))
            .on_action(cx.listener(|this, _: &Toggle, window, cx| this.toggle(window, cx)))
            .on_action(cx.listener(|this, _: &Rename, window, cx| this.rename_at_cursor(window, cx)))
            .on_action(cx.listener(|this, _: &Remove, window, cx| this.remove_at_cursor(window, cx)))
            .on_action(cx.listener(|this, _: &Duplicate, window, cx| this.duplicate_at_cursor(window, cx)))
            .on_action(cx.listener(|this, _: &NewApi, window, cx| this.new_here(ItemKind::Api, window, cx)))
            .on_action(cx.listener(|this, _: &PasteCurl, window, cx| this.paste_here(window, cx)))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| this.new_here(ItemKind::Folder, window, cx)))
            .child(self.render_header(cx))
            .when_some(
                super::tree_filter::render_active_filter_strip(&self.state, cx),
                |panel, strip| panel.child(strip),
            )
            .child(self.render_body(focused, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::row_height_for_font;
    use gpui_kit::px;

    #[test]
    fn row_height_scales_with_theme_font_size() {
        assert_eq!(row_height_for_font(px(12.)), 24.);
        assert_eq!(row_height_for_font(px(14.)), 28.);
        assert_eq!(row_height_for_font(px(18.)), 36.);
    }
}
