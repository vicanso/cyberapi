//! G4: a server project's versions — what it was before each time it was
//! replaced whole (a sync, an upload, a version put back) — newest first,
//! each with when, by whom, and how much it held. An editor puts one back
//! once the project has nothing unsynced; what it replaces is kept as a
//! version too, so putting one back can be undone.
//!
//! G8: anyone compares a version with the project as the server has it now,
//! or with the version after it — what that sync changed: the folders and
//! APIs added, removed, renamed, moved or edited, the variables and
//! environments likewise; an edited API's request line by line.

use super::project_diff::ProjectDiffView;
use crate::i18n;
use crate::states::{MonitorsTab, WorkspaceState};
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use crate::views::{close_side_drawer, open_side_drawer};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Task, Window, div, px, rems,
};
use rust_i18n::t;

/// Opens the list, reading it again.
pub fn open_versions_dialog(workspace: Entity<WorkspaceState>, window: &mut Window, cx: &mut App) {
    open_versions_dialog_at(workspace, None, window, cx);
}

/// Opens the list and, when `initial_version` is given, compares that snapshot automatically once loaded.
pub fn open_versions_dialog_at(
    workspace: Entity<WorkspaceState>,
    initial_version: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    workspace.update(cx, |workspace, cx| workspace.load_versions(cx));
    let view = cx.new(|cx| VersionsView::new(workspace, initial_version, cx));
    open_side_drawer(window, cx, move |drawer, window, cx| {
        let preferred = if view.read(cx).is_comparing() {
            rems(56.)
        } else {
            rems(40.)
        };
        let avail = (window.bounds().size.width - px(48.)).max(px(360.));
        let width = preferred.to_pixels(cx.theme().font_size).min(avail);
        drawer
            .title(t!("versions.title").to_string())
            .width(width)
            .scrollable(false)
            .child(view.clone())
            .footer(
                Button::new("versions-close")
                    .label(t!("common.close").to_string())
                    .on_click(|_, window, cx| close_side_drawer(window, cx)),
            )
    });
}

struct VersionsView {
    workspace: Entity<WorkspaceState>,
    /// The version being asked about before it is put back.
    confirming: Option<String>,
    /// G8: the version compared, in place of the list.
    comparing: Option<Comparing>,
    /// R16a: deep-link version id to open directly into comparison once versions load.
    pending_compare: Option<String>,
    _observe: Subscription,
}

/// G8: a version being compared.
struct Comparing {
    /// Its id: a restore puts a version before it in the list (BUG-21).
    id: String,
    /// Compared with the version after it, rather than the project now.
    with_next: bool,
    diff: Option<Result<Entity<ProjectDiffView>, String>>,
    _reading: Task<()>,
}

impl VersionsView {
    fn new(workspace: Entity<WorkspaceState>, pending_compare: Option<String>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&workspace, |this, ws, cx| {
            if let Some(versions_res) = ws.read(cx).versions()
                && let Some(id) = this.pending_compare.take()
                && let Ok(list) = versions_res
                && list.iter().any(|v| v.id == id)
            {
                this.compare(id, true, cx);
                return;
            }
            cx.notify();
        });
        Self {
            workspace,
            confirming: None,
            comparing: None,
            pending_compare,
            _observe: observe,
        }
    }

    fn is_comparing(&self) -> bool {
        self.comparing.is_some()
    }

    /// G8: version `id` compared with the project now, or with the
    /// version after it.
    fn compare(&mut self, id: String, with_next: bool, cx: &mut Context<Self>) {
        let workspace = self.workspace.read(cx);
        let Some(Ok(versions)) = workspace.versions() else {
            return;
        };
        let Some(at) = versions.iter().position(|version| version.id == id) else {
            return;
        };
        // The newest's next version is the project now.
        let with_next = with_next && at > 0;
        let after = with_next.then(|| versions[at - 1].id.clone());
        let Some(reading) = workspace.compared_versions(id.clone(), after, cx) else {
            return;
        };
        let reading = cx.spawn(async move |this, cx| {
            let result = reading.await.map_err(|error| i18n::store_error(&error));
            let _ = this.update(cx, |this, cx| {
                let outcome = result.map(|(old, new)| {
                    cx.new(|cx| ProjectDiffView::new(old, new, t!("versions.unchanged").to_string(), px(420.), cx))
                });
                if let Some(comparing) = &mut this.comparing {
                    comparing.diff = Some(outcome);
                }
                cx.notify();
            });
        });
        self.confirming = None;
        self.comparing = Some(Comparing {
            id,
            with_next,
            diff: None,
            _reading: reading,
        });
        cx.notify();
    }
}

impl VersionsView {
    /// G8: what changed, in place of the list.
    fn render_comparing(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(comparing) = &self.comparing else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let border = design::subtle_hairline(cx);
        let note = |text: String| div().py_6().text_sm().text_color(muted).child(text).into_any_element();
        // Where it is in the list now: none once the server no longer
        // keeps it.
        let (when, has_next) = match self.workspace.read(cx).versions() {
            Some(Ok(versions)) => versions
                .iter()
                .position(|version| version.id == comparing.id)
                .map(|at| {
                    let when = versions[at]
                        .saved_at
                        .in_zone(&jiff::tz::TimeZone::system())
                        .strftime("%Y-%m-%d %H:%M")
                        .to_string();
                    (when, at > 0)
                })
                .unwrap_or_default(),
            _ => Default::default(),
        };
        let (id, with_next) = (comparing.id.clone(), comparing.with_next);
        let header = h_flex()
            .gap_2()
            .items_center()
            .child(
                design::compact_button(Button::new("versions-back").ghost())
                    .icon(gpui_kit::assets::IconName::ChevronLeft)
                    .label(t!("versions.back").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.comparing = None;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .child(t!("versions.comparing", time = when).to_string()),
            )
            .child(
                [t!("versions.with_now"), t!("versions.with_next")]
                    .into_iter()
                    .enumerate()
                    .filter(|(index, _)| *index == 0 || has_next)
                    .fold(
                        design::compact_button_group(ButtonGroup::new("versions-against")),
                        |group, (index, label)| {
                            group.child(
                                design::compact_button(Button::new(("versions-against", index)))
                                    .label(label.to_string())
                                    .selected((index == 1) == with_next),
                            )
                        },
                    )
                    .on_click(cx.listener(move |this, picks: &Vec<usize>, _, cx| {
                        let next = picks.first() == Some(&1);
                        if next != with_next {
                            this.compare(id.clone(), next, cx);
                        }
                    })),
            );
        let body = match &comparing.diff {
            None => div()
                .border_t_1()
                .border_color(border)
                .pt_1()
                .child(note(t!("versions.loading").to_string()))
                .into_any_element(),
            Some(Err(why)) => div()
                .border_t_1()
                .border_color(border)
                .pt_1()
                .child(note(why.clone()))
                .into_any_element(),
            Some(Ok(diff)) => diff.clone().into_any_element(),
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(header)
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("versions.compare_hint").to_string()),
            )
            .child(
                div()
                    .id("versions-compare-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .into_any_element()
    }
}

impl Render for VersionsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.comparing.is_some() {
            return self.render_comparing(cx);
        }
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().py_6().text_sm().text_color(muted).child(text).into_any_element();
        let workspace = self.workspace.read(cx);
        let can_restore = workspace.editable() && !workspace.unsynced();
        let keeps_channels = workspace.keeps_monitors(cx);
        let ws_channels = self.workspace.clone();
        let hint = if !workspace.editable() {
            t!("versions.hint_viewer")
        } else if workspace.unsynced() {
            t!("versions.hint_unsynced")
        } else {
            t!("versions.hint")
        };
        let body = match workspace.versions() {
            None => note(t!("versions.loading").to_string()),
            Some(Err(error)) => note(i18n::store_error(error)),
            Some(Ok(versions)) => {
                let unpushed = workspace.versions_mirror_unpushed();
                let hidden_unpushed = unpushed
                    .iter()
                    .copied()
                    .find(|rev| !versions.iter().any(|version| version.revision == *rev));
                let border = design::subtle_hairline(cx);
                let banner = hidden_unpushed.map(|revision| {
                    h_flex()
                        .gap_2()
                        .py_1p5()
                        .border_t_1()
                        .border_color(border)
                        .items_center()
                        .child(crate::views::unsynced_tag().child(t!("versions.mirror_unpushed").to_string()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(muted)
                                .child(t!("versions.mirror_unpushed_current", revision = revision).to_string()),
                        )
                        .into_any_element()
                });
                let list_el = if versions.is_empty() {
                    note(t!("versions.none").to_string())
                } else {
                    let rows: Vec<AnyElement> = versions
                        .iter()
                        .enumerate()
                        .map(|(at, version)| {
                            let when = version
                                .saved_at
                                .in_zone(&jiff::tz::TimeZone::system())
                                .strftime("%Y-%m-%d %H:%M")
                                .to_string();
                            let held = t!("versions.held", apis = version.apis, folders = version.folders).to_string();
                            let id = version.id.clone();
                            let confirming = self.confirming.as_deref() == Some(version.id.as_str());
                            let is_unpushed = version.mirror_unpushed || unpushed.contains(&version.revision);
                            let row = h_flex()
                                .id(("version", at))
                                .gap_3()
                                .py_1p5()
                                .items_center()
                                .text_sm()
                                .child(
                                    div()
                                        .w(rems(9.5))
                                        .flex_none()
                                        .font_features(crate::views::design::tabular_nums())
                                        .child(when),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(crate::views::ellipsis_text(version.by.clone())),
                                )
                                .when(is_unpushed, |row| {
                                    row.child(
                                        crate::views::unsynced_tag().child(t!("versions.mirror_unpushed").to_string()),
                                    )
                                })
                                .child(div().text_xs().text_color(muted).child(held))
                                // G8: anyone compares.
                                .child(
                                    design::compact_button(Button::new(("version-compare", at)).ghost())
                                        .label(t!("versions.compare").to_string())
                                        .on_click({
                                            let id = id.clone();
                                            cx.listener(move |this, _, _, cx| this.compare(id.clone(), false, cx))
                                        }),
                                )
                                .when(can_restore, |row| {
                                    let id = id.clone();
                                    row.child(
                                        design::compact_button(Button::new(("version-restore", at)).ghost())
                                            .label(t!("versions.restore").to_string())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirming = Some(id.clone());
                                                cx.notify();
                                            })),
                                    )
                                });
                            let confirm = confirming.then(|| {
                                let (workspace, id) = (self.workspace.clone(), version.id.clone());
                                let view = cx.entity().downgrade();
                                let back = view.clone();
                                inline_confirm(
                                    t!("versions.confirm_title").to_string(),
                                    t!("versions.confirm").to_string(),
                                    None,
                                    t!("versions.restore").to_string(),
                                    move |_, cx| {
                                        let _ = back.update(cx, |this, cx| {
                                            this.confirming = None;
                                            cx.notify();
                                        });
                                    },
                                    move |_, cx| {
                                        workspace.update(cx, |workspace, cx| workspace.restore_version(id.clone(), cx));
                                        let _ = view.update(cx, |this, cx| {
                                            this.confirming = None;
                                            cx.notify();
                                        });
                                    },
                                    cx,
                                )
                            });
                            v_flex()
                                .border_t_1()
                                .border_color(border)
                                .child(row)
                                .children(confirm)
                                .into_any_element()
                        })
                        .collect();
                    v_flex().children(rows).into_any_element()
                };
                v_flex().children(banner).child(list_el).into_any_element()
            }
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted)
                            .child(hint.to_string()),
                    )
                    .when(keeps_channels, |row| {
                        let ws = ws_channels.clone();
                        row.child(
                            design::compact_button(Button::new("versions-open-channels").outline())
                                .icon(Icons::Send)
                                .label(t!("versions.channels_button").to_string())
                                .on_click(move |_, window, cx| {
                                    let ws = ws.clone();
                                    close_side_drawer(window, cx);
                                    window.defer(cx, move |window, cx| {
                                        super::monitors::open_monitors_dialog_at(ws, MonitorsTab::Channels, window, cx);
                                    });
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .id("versions-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .into_any_element()
    }
}
