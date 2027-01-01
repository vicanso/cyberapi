//! G7: project monitors & notification channels dialog.

mod channels_tab;
mod monitor_form;

use channels_tab::{ChannelForm, render_channels_tab};
use monitor_form::{MonitorForm, render_monitor_form};

use crate::i18n;
use crate::states::{MonitorsEvent, MonitorsState, MonitorsTab, WorkspaceState};
use crate::views::inline_confirm::inline_confirm;
use crate::views::workspace::run_records_dialog::open_run_records_dialog;
use cyberapi_core::Timestamp;
use cyberapi_core::monitor::{Monitor, MonitorHealth, NotificationChannel};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use rust_i18n::t;

/// Opens the project's scheduled monitors and notification channels dialog.
pub fn open_monitors_dialog(workspace: Entity<WorkspaceState>, window: &mut Window, cx: &mut App) {
    open_monitors_dialog_at(workspace, MonitorsTab::Monitors, window, cx);
}

/// Opens the project's scheduled monitors dialog focused on `tab`.
pub fn open_monitors_dialog_at(workspace: Entity<WorkspaceState>, tab: MonitorsTab, window: &mut Window, cx: &mut App) {
    let monitors = cx.new(|cx| MonitorsState::new(workspace.clone(), cx));
    monitors.update(cx, |s, cx| s.set_tab(tab, cx));
    let view = cx.new(|cx| MonitorsView::new(workspace, monitors, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("monitors.title").to_string())
            .w(px(820.))
            .on_ok(|_, _, _| false)
            .child(crate::views::dialog_body(view.clone()))
            .footer(
                DialogFooter::new().child(
                    Button::new("monitors-close")
                        .label(t!("common.close").to_string())
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

pub(super) struct MonitorsView {
    workspace: Entity<WorkspaceState>,
    monitors: Entity<MonitorsState>,
    monitor_form: Option<MonitorForm>,
    channel_form: Option<ChannelForm>,
    deleting_monitor: Option<String>,
    deleting_channel: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl MonitorsView {
    fn new(
        workspace: Entity<WorkspaceState>,
        monitors: Entity<MonitorsState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&monitors, |_, _, cx| cx.notify()),
            cx.subscribe_in(&monitors, window, |this, _, event, window, cx| match event {
                MonitorsEvent::Saved => {
                    this.monitor_form = None;
                    this.channel_form = None;
                    window.push_notification(Notification::success(t!("monitors.saved").to_string()), cx);
                    cx.notify();
                }
                MonitorsEvent::Triggered(record) => {
                    let msg = if record.failed == 0 {
                        t!("monitors.run_passed", passed = record.passed, total = record.total).to_string()
                    } else {
                        t!("monitors.run_failed", failed = record.failed, total = record.total).to_string()
                    };
                    window.push_notification(
                        if record.failed == 0 {
                            Notification::success(msg)
                        } else {
                            Notification::warning(msg)
                        },
                        cx,
                    );
                    cx.notify();
                }
                MonitorsEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
            }),
        ];
        Self {
            workspace,
            monitors,
            monitor_form: None,
            channel_form: None,
            deleting_monitor: None,
            deleting_channel: None,
            _subscriptions: subscriptions,
        }
    }

    fn render_monitors_list(
        &self,
        monitors: &[Monitor],
        channels: &[NotificationChannel],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.monitors.read(cx);
        let editable = state.editable(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let folders = state.folders(cx);
        let plans = state.run_plans(cx);
        let envs = state.named_environments(cx);

        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("monitors.list_hint").to_string()),
                    )
                    .when(editable, |row| {
                        row.child(
                            Button::new("monitor-new")
                                .primary()
                                .small()
                                .icon(IconName::Plus)
                                .label(t!("monitors.new_monitor").to_string())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.deleting_monitor = None;
                                    let entity = this.monitors.clone();
                                    this.monitor_form = Some(MonitorForm::new(None, entity, window, cx));
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when(monitors.is_empty(), |col| {
                col.child(
                    div()
                        .py_6()
                        .text_sm()
                        .text_color(muted)
                        .child(t!("monitors.none").to_string()),
                )
            })
            .children(
                monitors
                    .iter()
                    .map(|mon| self.render_monitor_row(mon, &folders, &plans, &envs, channels, cx)),
            )
            .into_any_element()
    }

    fn render_monitor_row(
        &self,
        mon: &Monitor,
        folders: &[(cyberapi_core::ItemId, String)],
        plans: &[cyberapi_core::run_plan::RunPlan],
        envs: &[cyberapi_core::model::Environment],
        channels: &[NotificationChannel],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.monitors.read(cx);
        let editable = state.editable(cx);
        let running_now = state.triggering() == Some(mon.id.as_str());
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let target_name = if let Some(pid) = &mon.plan_id {
            plans
                .iter()
                .find(|p| &p.id == pid)
                .map(|p| t!("monitors.plan_target", name = p.name).to_string())
                .unwrap_or_else(|| t!("monitors.missing_plan").to_string())
        } else {
            mon.folder
                .as_ref()
                .and_then(|fid| folders.iter().find(|(id, _)| id == fid).map(|(_, n)| n.clone()))
                .unwrap_or_else(|| t!("monitors.entire_project").to_string())
        };
        let env_name = mon
            .environment
            .as_ref()
            .and_then(|eid| envs.iter().find(|e| &e.id == eid).map(|e| e.name.clone()))
            .unwrap_or_else(|| t!("environments.none").to_string());
        let channel_count = mon
            .channel_ids
            .iter()
            .filter(|cid| channels.iter().any(|c| &c.id == *cid))
            .count();
        let theme = cx.theme();
        let (pill, pill_color) = match mon.last_status {
            Some(MonitorHealth::Passing) => (t!("monitors.status_passing").to_string(), theme.success),
            Some(MonitorHealth::Failing) => (t!("monitors.status_failing").to_string(), theme.danger),
            None => (t!("monitors.status_never").to_string(), muted),
        };
        let is_deleting = self.deleting_monitor.as_deref() == Some(mon.id.as_str());
        let sub = format!(
            "{} · {} · {} · {} {} · {} {}",
            target_name,
            env_name,
            mon.cron,
            mon.configured_secrets.len(),
            t!("monitors.secrets_short"),
            channel_count,
            t!("monitors.channels_short"),
        );
        let mon_toggle = mon.clone();
        let mon_edit = mon.clone();
        let id_trig = mon.id.clone();
        let id_runs = mon.id.clone();
        let last_run = mon.last_run_id.clone();
        let id_del_req = mon.id.clone();
        let id_del_ok = mon.id.clone();
        let runs_btn_id = SharedString::from(format!("monitor-runs-{}", mon.id));
        let trig_btn_id = SharedString::from(format!("monitor-trigger-{}", mon.id));
        let switch_id = SharedString::from(format!("monitor-row-enable-{}", mon.id));
        let edit_btn_id = SharedString::from(format!("monitor-edit-{}", mon.id));
        let del_btn_id = SharedString::from(format!("monitor-delete-{}", mon.id));

        v_flex()
            .gap_1p5()
            .p_2p5()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(pill_color.opacity(0.14))
                            .text_xs()
                            .font_semibold()
                            .text_color(pill_color)
                            .child(pill),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .font_medium()
                            .child(crate::views::ellipsis_text(mon.name.clone())),
                    )
                    .child(
                        Button::new(runs_btn_id)
                            .outline()
                            .small()
                            .icon(Icons::ListTree)
                            .label(t!("monitors.view_runs").to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let ws = this.workspace.clone();
                                open_run_records_dialog(ws, last_run.clone(), Some(id_runs.clone()), window, cx);
                            })),
                    )
                    .when(editable, |row| {
                        row.child(
                            Button::new(trig_btn_id)
                                .outline()
                                .small()
                                .disabled(running_now)
                                .icon(Icons::Play)
                                .label(if running_now {
                                    t!("monitors.running").to_string()
                                } else {
                                    t!("monitors.run_now").to_string()
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.monitors.update(cx, |s, cx| s.trigger_monitor(id_trig.clone(), cx));
                                })),
                        )
                        .child(Switch::new(switch_id).checked(mon.enabled).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.monitors
                                    .update(cx, |s, cx| s.toggle_monitor_enabled(&mon_toggle, cx));
                            },
                        )))
                        .child(
                            Button::new(edit_btn_id)
                                .outline()
                                .small()
                                .icon(Icons::Pencil)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.deleting_monitor = None;
                                    let entity = this.monitors.clone();
                                    this.monitor_form = Some(MonitorForm::new(Some(&mon_edit), entity, window, cx));
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new(del_btn_id)
                                .outline()
                                .small()
                                .icon(Icons::Trash)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.deleting_monitor = Some(id_del_req.clone());
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::views::ellipsis_text(sub)),
            )
            .when_some(next_or_last_line(mon), |col, line| {
                col.child(div().text_xs().text_color(muted).child(line))
            })
            .when(is_deleting, |card| {
                card.child(inline_confirm(
                    t!("monitors.delete_monitor_title").to_string(),
                    t!("monitors.delete_monitor_desc", name = mon.name).to_string(),
                    None,
                    t!("common.delete").to_string(),
                    {
                        let view = cx.entity();
                        move |_, cx| {
                            view.update(cx, |this, cx| {
                                this.deleting_monitor = None;
                                cx.notify();
                            });
                        }
                    },
                    {
                        let view = cx.entity();
                        move |_, cx| {
                            let id = id_del_ok.clone();
                            view.update(cx, |this, cx| {
                                this.deleting_monitor = None;
                                this.monitors.update(cx, |s, cx| s.delete_monitor(id, cx));
                            });
                        }
                    },
                    cx,
                ))
            })
            .into_any_element()
    }
}

fn next_or_last_line(mon: &Monitor) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(last) = &mon.last_run_at {
        parts.push(t!("monitors.last_run_utc", time = format_utc_hm(*last)).to_string());
    }
    if mon.enabled
        && let Some(next) = &mon.next_run_at
    {
        parts.push(t!("monitors.next_utc", time = format_utc_hm(*next)).to_string());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn format_utc_hm(ts: Timestamp) -> String {
    let dt = ts.in_offset(jiff::tz::Offset::UTC);
    format!(
        "{:02}-{:02} {:02}:{:02} UTC",
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute()
    )
}

impl Render for MonitorsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let state = self.monitors.read(cx);
        let tab = state.tab();
        let editable = state.editable(cx);
        let snapshot = state.snapshot().cloned();

        let tabs = h_flex()
            .gap_2()
            .pb_2()
            .border_b_1()
            .border_color(border)
            .child(
                Button::new("tab-monitors")
                    .small()
                    .when(tab == MonitorsTab::Monitors, |b| b.primary())
                    .when(tab != MonitorsTab::Monitors, |b| b.outline())
                    .label(t!("monitors.tab_monitors").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.channel_form = None;
                        this.monitors.update(cx, |s, cx| s.set_tab(MonitorsTab::Monitors, cx));
                    })),
            )
            .child(
                Button::new("tab-channels")
                    .small()
                    .when(tab == MonitorsTab::Channels, |b| b.primary())
                    .when(tab != MonitorsTab::Channels, |b| b.outline())
                    .label(t!("monitors.tab_channels").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.monitor_form = None;
                        this.monitors.update(cx, |s, cx| s.set_tab(MonitorsTab::Channels, cx));
                    })),
            )
            .when(!editable, |bar| {
                bar.child(div().flex_1()).child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("monitors.viewer_readonly").to_string()),
                )
            });

        let busy = self.monitors.read(cx).busy();
        let content: AnyElement = match snapshot {
            None => div()
                .py_6()
                .text_sm()
                .text_color(muted)
                .child(t!("monitors.loading").to_string())
                .into_any_element(),
            Some(Err(err)) => div()
                .py_6()
                .text_sm()
                .text_color(muted)
                .child(i18n::store_error(&err))
                .into_any_element(),
            Some(Ok(snap)) => match tab {
                MonitorsTab::Monitors => {
                    if let Some(form) = &self.monitor_form {
                        render_monitor_form(
                            form,
                            &self.monitors,
                            snap.credentials_enabled,
                            snap.min_interval_secs,
                            &snap.channels,
                            cx,
                        )
                    } else {
                        self.render_monitors_list(&snap.monitors, &snap.channels, cx)
                    }
                }
                MonitorsTab::Channels => render_channels_tab(
                    &snap.channels,
                    self.channel_form.as_ref(),
                    self.deleting_channel.as_deref(),
                    busy,
                    editable,
                    cx,
                ),
            },
        };

        v_flex()
            .gap_3()
            .h(px(500.))
            .child(tabs)
            .child(
                div()
                    .id("monitors-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pr_1()
                    .child(content),
            )
            .into_any_element()
    }
}
