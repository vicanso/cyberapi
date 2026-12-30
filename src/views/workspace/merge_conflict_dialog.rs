//! Item-level 3-way merge conflict resolution dialog for server sync
//! (`docs/server-sync.md` §3.3).

#[path = "merge_conflict_diff.rs"]
mod diff_view;

use crate::states::PreparedMerge;
use crate::views::design::{subtle_hairline, tabular_nums};
use crate::views::fixed_rem::fixed_rem;
use cyberapi_core::merge::{ConflictChoice, MergeConflict};
use cyberapi_core::sync::ProjectConfig;
use diff_view::{SHOWN_ROWS, SideBySideRow, build_side_by_side_rows, kind_label, reason_badge, render_diff_body};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    div, px,
};
use rust_i18n::t;
use std::rc::Rc;

/// Opens the per-item 3-way merge conflict resolution dialog for `prepared`.
pub fn open_merge_conflict_dialog(
    prepared: PreparedMerge,
    window: &mut Window,
    cx: &mut App,
    on_apply: impl Fn(ProjectConfig, ProjectConfig, u64, usize, &mut App) + 'static,
) {
    let title: SharedString = t!("sync.conflict_title", name = prepared.collection.name)
        .to_string()
        .into();
    let state = cx.new(|cx| MergeConflictState::new(prepared, cx));
    let view = cx.new(|cx| MergeConflictView::new(state.clone(), cx));
    let on_apply = Rc::new(on_apply);
    let apply_button = cx.new(|cx| MergeConflictApplyButton::new(state.clone(), on_apply, cx));
    let rem = cx.theme().font_size;
    let viewport = window.bounds().size;
    let dialog_width = px(820.).min((viewport.width - px(32.)).max(px(320.)));

    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(dialog_width)
            .child(crate::views::dialog_body(fixed_rem(rem, view.clone())))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                    .child(div().size_full().child(apply_button.clone())),
            )
            // Never let Enter submit partial choices accidentally.
            .on_ok(|_, _, _| false)
    });
}

struct MergeConflictState {
    prepared: PreparedMerge,
    choices: Vec<Option<ConflictChoice>>,
    expanded: Vec<bool>,
    diffs: Vec<Option<Vec<SideBySideRow>>>,
    cuts: Vec<bool>,
    _diff_task: Task<()>,
}

impl MergeConflictState {
    fn new(prepared: PreparedMerge, cx: &mut Context<Self>) -> Self {
        let count = prepared.outcome.conflicts.len();
        let expanded = (0..count).map(|i| i < 3).collect();
        let diffs = vec![None; count];
        let cuts = vec![false; count];
        let conflicts = prepared.outcome.conflicts.clone();
        let mine_folders = prepared.mine_folders.clone();
        let theirs_folders = prepared.theirs.folders.clone();

        let _diff_task = cx.spawn(async move |this, cx| {
            let computed = cx
                .background_spawn(async move {
                    conflicts
                        .iter()
                        .map(|conflict| {
                            let compared = conflict.compare_lines(&mine_folders, &theirs_folders);
                            build_side_by_side_rows(&compared, SHOWN_ROWS)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                for (idx, (rows, cut)) in computed.into_iter().enumerate() {
                    if idx < this.diffs.len() {
                        this.diffs[idx] = Some(rows);
                        this.cuts[idx] = cut;
                    }
                }
                cx.notify();
            });
        });

        Self {
            prepared,
            choices: vec![None; count],
            expanded,
            diffs,
            cuts,
            _diff_task,
        }
    }

    fn pick(&mut self, index: usize, choice: ConflictChoice, cx: &mut Context<Self>) {
        if let Some(slot) = self.choices.get_mut(index) {
            *slot = if *slot == Some(choice) { None } else { Some(choice) };
            cx.notify();
        }
    }

    fn pick_all(&mut self, choice: ConflictChoice, cx: &mut Context<Self>) {
        self.choices.fill(Some(choice));
        cx.notify();
    }

    fn toggle_expand(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(slot) = self.expanded.get_mut(index) {
            *slot = !*slot;
            cx.notify();
        }
    }

    fn resolved_count(&self) -> usize {
        self.choices.iter().filter(|choice| choice.is_some()).count()
    }

    fn all_resolved(&self) -> bool {
        self.resolved_count() == self.choices.len()
    }

    fn resolved_config(&self) -> Option<ProjectConfig> {
        self.prepared.outcome.apply(&self.choices).ok()
    }
}

type ApplyMergeCallback = Rc<dyn Fn(ProjectConfig, ProjectConfig, u64, usize, &mut App)>;

struct MergeConflictApplyButton {
    state: Entity<MergeConflictState>,
    on_apply: ApplyMergeCallback,
    _subscription: Subscription,
}

impl MergeConflictApplyButton {
    fn new(state: Entity<MergeConflictState>, on_apply: ApplyMergeCallback, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            on_apply,
            _subscription,
        }
    }
}

impl Render for MergeConflictApplyButton {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.state.read(cx).all_resolved();
        let state = self.state.clone();
        let on_apply = self.on_apply.clone();
        Button::new("merge-apply")
            .primary()
            .disabled(!ready)
            .label(t!("sync.apply_sync").to_string())
            .on_click(move |_, window, cx| {
                let Some(resolved) = state.read(cx).resolved_config() else {
                    return;
                };
                let (prev_theirs, rev, local_count) = {
                    let s = state.read(cx);
                    (s.prepared.theirs.clone(), s.prepared.theirs_rev, s.prepared.local_count)
                };
                on_apply(resolved, prev_theirs, rev, local_count, cx);
                window.close_dialog(cx);
            })
    }
}

struct MergeConflictView {
    state: Entity<MergeConflictState>,
    _subscription: Subscription,
}

impl MergeConflictView {
    fn new(state: Entity<MergeConflictState>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self { state, _subscription }
    }

    fn render_summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let prepared = &self.state.read(cx).prepared;
        let count = prepared.outcome.conflicts.len();
        let auto = prepared.outcome.auto_summary;
        let local_count = prepared.local_count;
        let muted = cx.theme().muted_foreground;

        v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .child(t!("sync.merge_description", count = count).to_string()),
            )
            .when(auto.total() > 0, |col| {
                col.child(
                    Alert::info(
                        "merge-auto-summary",
                        t!(
                            "sync.merge_auto_banner",
                            mine = auto.from_mine.total,
                            theirs = auto.from_theirs.total
                        )
                        .to_string(),
                    )
                    .small(),
                )
            })
            .when(local_count > 0, |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("sync.merge_local_note", count = local_count).to_string()),
                )
            })
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let (resolved, total) = {
            let s = self.state.read(cx);
            (s.resolved_count(), s.choices.len())
        };
        let done = resolved == total;
        let progress_color = if done {
            cx.theme().success
        } else {
            cx.theme().muted_foreground
        };
        let state_mine = self.state.clone();
        let state_theirs = self.state.clone();

        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_semibold()
                    .font_features(tabular_nums())
                    .text_color(progress_color)
                    .child(t!("sync.merge_resolved_progress", resolved = resolved, total = total).to_string()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(
                        Button::new("merge-all-mine")
                            .small()
                            .outline()
                            .label(t!("sync.keep_all_mine").to_string())
                            .on_click(move |_, _, cx| {
                                state_mine.update(cx, |s, cx| s.pick_all(ConflictChoice::Mine, cx));
                            }),
                    )
                    .child(
                        Button::new("merge-all-theirs")
                            .small()
                            .outline()
                            .label(t!("sync.use_all_servers").to_string())
                            .on_click(move |_, _, cx| {
                                state_theirs.update(cx, |s, cx| s.pick_all(ConflictChoice::Theirs, cx));
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_card(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let (conflict, choice, expanded, rows, cut) = {
            let s = self.state.read(cx);
            (
                s.prepared.outcome.conflicts[index].clone(),
                s.choices[index],
                s.expanded[index],
                s.diffs[index].clone(),
                s.cuts[index],
            )
        };
        let theme = cx.theme();
        let border = if choice.is_some() {
            theme.primary.opacity(0.45)
        } else {
            theme.border
        };
        let hairline = subtle_hairline(cx);
        let state = self.state.clone();
        let header = self.render_card_header(index, &conflict, choice, expanded, state, cx);

        v_flex()
            .w_full()
            .rounded(theme.radius)
            .border_1()
            .border_color(border)
            .bg(theme.background)
            .overflow_hidden()
            .child(header)
            .when(expanded, |col| {
                col.child(
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(hairline)
                        .child(render_diff_body(choice, rows.as_deref(), cut, cx)),
                )
            })
            .into_any_element()
    }

    fn render_card_header(
        &self,
        index: usize,
        conflict: &MergeConflict,
        choice: Option<ConflictChoice>,
        expanded: bool,
        state: Entity<MergeConflictState>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let mine_state = state.clone();
        let theirs_state = state.clone();
        let mine_id = ElementId::from(SharedString::from(format!("merge-pick-mine-{index}")));
        let theirs_id = ElementId::from(SharedString::from(format!("merge-pick-theirs-{index}")));

        h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2p5()
            .py_2()
            .bg(theme.secondary.opacity(0.35))
            .child(render_card_title(index, conflict, expanded, state, cx))
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(choice_button(
                        mine_id,
                        t!("sync.keep_mine").to_string(),
                        choice == Some(ConflictChoice::Mine),
                        move |_, _, cx| mine_state.update(cx, |s, cx| s.pick(index, ConflictChoice::Mine, cx)),
                    ))
                    .child(choice_button(
                        theirs_id,
                        t!("sync.use_servers_short").to_string(),
                        choice == Some(ConflictChoice::Theirs),
                        move |_, _, cx| theirs_state.update(cx, |s, cx| s.pick(index, ConflictChoice::Theirs, cx)),
                    )),
            )
            .into_any_element()
    }
}

fn render_card_title(
    index: usize,
    conflict: &MergeConflict,
    expanded: bool,
    state: Entity<MergeConflictState>,
    cx: &App,
) -> AnyElement {
    let icon = if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let mut badges = h_flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .child(Tag::secondary().small().child(kind_label(&conflict.kind)));
    for reason in conflict.reasons() {
        let (label, color) = reason_badge(*reason);
        badges = badges.child(Tag::color(color).small().rounded_full().child(label));
    }
    let name = conflict.display_name().to_string();
    let toggle_id = ElementId::from(SharedString::from(format!("merge-toggle-{index}")));
    let (hover, radius) = (cx.theme().accent, cx.theme().radius);
    let wash = crate::views::design::active_wash(cx);
    div()
        .id(toggle_id)
        .flex_1()
        .min_w_0()
        .px_1p5()
        .py_0p5()
        .rounded(radius)
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(wash))
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.toggle_expand(index, cx)))
        .child(
            h_flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .child(Icon::new(icon).xsmall().text_color(cx.theme().muted_foreground))
                .when(!name.is_empty(), |row| {
                    row.child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .font_semibold()
                            .child(crate::views::ellipsis_text(name)),
                    )
                })
                .child(badges),
        )
        .into_any_element()
}

impl Render for MergeConflictView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.state.read(cx).prepared.outcome.conflicts.len();
        let list_max_h = (window.bounds().size.height - px(280.)).clamp(px(200.), px(440.));
        let mut cards = v_flex().gap_2().w_full();
        for index in 0..count {
            cards = cards.child(self.render_card(index, cx));
        }

        v_flex()
            .w_full()
            .gap_3()
            .child(self.render_summary(cx))
            .child(self.render_toolbar(cx))
            .child(div().w_full().max_h(list_max_h).overflow_y_scrollbar().child(cards))
    }
}

fn choice_button(
    id: ElementId,
    label: String,
    selected: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let button = Button::new(id).small().label(label).on_click(on_click);
    if selected {
        button.primary().icon(IconName::Check)
    } else {
        button.outline()
    }
}

#[cfg(test)]
#[path = "merge_conflict_dialog_tests.rs"]
mod tests;
