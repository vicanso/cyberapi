//! Side-by-side diff modeling and rendering helpers for `merge_conflict_dialog`.

use crate::views::design::{subtle_hairline, tabular_nums};
use cyberapi_core::diff::{Change, Compared, Row};
use cyberapi_core::merge::{ConflictChoice, ConflictKind, ItemConflictReason};
use gpui_kit::component::{ActiveTheme as _, ColorName, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, Hsla, IntoElement as _, ParentElement as _, Styled as _, div, rems};
use rust_i18n::t;

pub(super) const SHOWN_ROWS: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiffCell {
    pub(super) line: Option<usize>,
    pub(super) text: String,
    pub(super) kind: CellKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CellKind {
    Same,
    MineAdded,
    TheirsRemoved,
    Blank,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SideBySideRow {
    Pair { left: DiffCell, right: DiffCell },
    Folded(usize),
}

pub(super) fn render_diff_body(
    choice: Option<ConflictChoice>,
    rows: Option<&[SideBySideRow]>,
    cut: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let hairline = subtle_hairline(cx);
    let mono = theme.mono_font_family.clone();
    let muted = theme.muted_foreground;
    let header = render_diff_columns_header(choice, hairline, muted, cx);

    let Some(rows) = rows else {
        return render_diff_placeholder(header, t!("sync.diff_loading").to_string(), muted);
    };
    if rows.is_empty() {
        return render_diff_placeholder(header, t!("sync.diff_none").to_string(), muted);
    }

    let mut body = v_flex().w_full().font_family(mono).text_xs();
    for row in rows {
        match row {
            SideBySideRow::Folded(count) => {
                body = body.child(
                    div()
                        .w_full()
                        .px_2()
                        .py_0p5()
                        .bg(theme.muted.opacity(0.6))
                        .text_color(muted)
                        .child(t!("sync.diff_folded", count = count).to_string()),
                );
            }
            SideBySideRow::Pair { left, right } => {
                body = body.child(
                    h_flex()
                        .w_full()
                        .items_stretch()
                        .child(render_diff_cell(left, true, hairline, cx))
                        .child(render_diff_cell(right, false, hairline, cx)),
                );
            }
        }
    }
    if cut {
        body = body.child(
            div()
                .w_full()
                .px_2()
                .py_1()
                .text_color(muted)
                .child(t!("sync.diff_cut").to_string()),
        );
    }

    v_flex().w_full().child(header).child(body).into_any_element()
}

fn render_diff_columns_header(choice: Option<ConflictChoice>, hairline: Hsla, muted: Hsla, cx: &App) -> AnyElement {
    let primary = cx.theme().primary;
    let mine_tint = (choice == Some(ConflictChoice::Mine)).then(|| primary.opacity(0.08));
    let theirs_tint = (choice == Some(ConflictChoice::Theirs)).then(|| primary.opacity(0.08));

    h_flex()
        .w_full()
        .border_b_1()
        .border_color(hairline)
        .text_xs()
        .font_semibold()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py_1()
                .border_r_1()
                .border_color(hairline)
                .when_some(mine_tint, |d, bg| d.bg(bg))
                .text_color(muted)
                .child(t!("sync.mine_col").to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py_1()
                .when_some(theirs_tint, |d, bg| d.bg(bg))
                .text_color(muted)
                .child(t!("sync.theirs_col").to_string()),
        )
        .into_any_element()
}

fn render_diff_placeholder(header: impl gpui_kit::IntoElement, text: String, muted: Hsla) -> AnyElement {
    v_flex()
        .w_full()
        .child(header)
        .child(div().px_2p5().py_2().text_xs().text_color(muted).child(text))
        .into_any_element()
}

fn render_diff_cell(cell: &DiffCell, right_border: bool, hairline: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (bg, prefix, num_color) = match cell.kind {
        CellKind::MineAdded => (Some(theme.success.opacity(0.15)), "+", theme.success),
        CellKind::TheirsRemoved => (Some(theme.danger.opacity(0.15)), "-", theme.danger),
        CellKind::Same => (None, " ", theme.muted_foreground),
        CellKind::Blank => (Some(theme.muted.opacity(0.25)), " ", theme.muted_foreground),
    };
    let line_label = cell.line.map(|n| n.to_string()).unwrap_or_default();

    h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .when(right_border, |row| row.border_r_1().border_color(hairline))
        .when_some(bg, |row, color| row.bg(color))
        .child(
            div()
                .w(rems(2.1))
                .flex_none()
                .font_features(tabular_nums())
                .text_color(theme.muted_foreground)
                .child(line_label),
        )
        .child(div().w(rems(0.9)).flex_none().text_color(num_color).child(prefix))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(crate::views::ellipsis_text(cell.text.clone())),
        )
        .into_any_element()
}

pub(super) fn build_side_by_side_rows(compared: &Compared, limit: usize) -> (Vec<SideBySideRow>, bool) {
    let mut out = Vec::new();
    let mut removed: Vec<(Option<usize>, &str)> = Vec::new();
    let mut added: Vec<(Option<usize>, &str)> = Vec::new();
    let mut cut = compared.cut;

    for row in &compared.rows {
        match row {
            Row::Line {
                change: Change::Removed,
                old,
                text,
                ..
            } => removed.push((*old, text)),
            Row::Line {
                change: Change::Added,
                new,
                text,
                ..
            } => added.push((*new, text)),
            Row::Line {
                change: Change::Same,
                old,
                new,
                text,
            } => {
                if flush_hunk(&mut removed, &mut added, &mut out, limit) || out.len() >= limit {
                    cut = true;
                    break;
                }
                out.push(SideBySideRow::Pair {
                    left: DiffCell {
                        line: *new,
                        text: text.clone(),
                        kind: CellKind::Same,
                    },
                    right: DiffCell {
                        line: *old,
                        text: text.clone(),
                        kind: CellKind::Same,
                    },
                });
            }
            Row::Folded(count) => {
                if flush_hunk(&mut removed, &mut added, &mut out, limit) || out.len() >= limit {
                    cut = true;
                    break;
                }
                out.push(SideBySideRow::Folded(*count));
            }
        }
    }
    if flush_hunk(&mut removed, &mut added, &mut out, limit) {
        cut = true;
    }
    (out, cut)
}

fn flush_hunk(
    removed: &mut Vec<(Option<usize>, &str)>,
    added: &mut Vec<(Option<usize>, &str)>,
    out: &mut Vec<SideBySideRow>,
    limit: usize,
) -> bool {
    let pairs = removed.len().max(added.len());
    for i in 0..pairs {
        if out.len() >= limit {
            removed.clear();
            added.clear();
            return true;
        }
        let left = added.get(i).map_or_else(blank_cell, |(line, text)| DiffCell {
            line: *line,
            text: (*text).to_string(),
            kind: CellKind::MineAdded,
        });
        let right = removed.get(i).map_or_else(blank_cell, |(line, text)| DiffCell {
            line: *line,
            text: (*text).to_string(),
            kind: CellKind::TheirsRemoved,
        });
        out.push(SideBySideRow::Pair { left, right });
    }
    removed.clear();
    added.clear();
    false
}

fn blank_cell() -> DiffCell {
    DiffCell {
        line: None,
        text: String::new(),
        kind: CellKind::Blank,
    }
}

pub(super) fn kind_label(kind: &ConflictKind) -> String {
    match kind {
        ConflictKind::ProjectName { .. } => t!("sync.conflict_kind_name").to_string(),
        ConflictKind::ProjectDescription { .. } => t!("sync.conflict_kind_description").to_string(),
        ConflictKind::ProjectSettings(_) => t!("sync.conflict_kind_settings").to_string(),
        ConflictKind::Folder(_) => t!("sync.conflict_kind_folder").to_string(),
        ConflictKind::Api(_) => t!("sync.conflict_kind_api").to_string(),
        ConflictKind::Environment(_) => t!("sync.conflict_kind_env").to_string(),
        ConflictKind::Variable(_) => t!("sync.conflict_kind_var").to_string(),
    }
}

pub(super) fn reason_badge(reason: ItemConflictReason) -> (String, ColorName) {
    match reason {
        ItemConflictReason::Edited => (t!("sync.reason_edited").to_string(), ColorName::Amber),
        ItemConflictReason::Renamed => (t!("sync.reason_renamed").to_string(), ColorName::Blue),
        ItemConflictReason::Moved => (t!("sync.reason_moved").to_string(), ColorName::Amber),
        ItemConflictReason::Cycle => (t!("sync.reason_cycle").to_string(), ColorName::Red),
        ItemConflictReason::DeletedByTheirs => (t!("sync.reason_deleted_theirs").to_string(), ColorName::Red),
        ItemConflictReason::DeletedByMine => (t!("sync.reason_deleted_mine").to_string(), ColorName::Red),
        ItemConflictReason::DuplicateName => (t!("sync.reason_duplicate").to_string(), ColorName::Amber),
    }
}
