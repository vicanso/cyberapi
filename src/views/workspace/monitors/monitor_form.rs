//! G7: create / edit monitor subview with target folder/environment pickers,
//! UTC cron editor + live preview, retry options, encrypted Monitor Credentials,
//! and notification channel subscriptions.

use crate::states::MonitorsState;
use crate::views::pick::pick;
use cyberapi_core::model::{Environment, Variable};
use cyberapi_core::monitor::{CronSchedule, Monitor, MonitorInput, NotificationChannel};
use cyberapi_core::run_plan::RunPlan;
use cyberapi_core::{EnvironmentId, ItemId, Timestamp, VariableId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _,
    Subscription, Window, div, relative, rems,
};
use rust_i18n::t;
use std::collections::{BTreeMap, BTreeSet};

const CRON_PRESETS: [(&str, &str); 4] = [
    ("5m", "*/5 * * * *"),
    ("15m", "*/15 * * * *"),
    ("1h", "0 * * * *"),
    ("1d", "0 0 * * *"),
];

#[derive(Clone, PartialEq, Eq)]
enum MonitorTarget {
    EntireProject,
    Folder(ItemId),
    Plan(String),
}

pub(super) struct MonitorForm {
    editing_id: Option<String>,
    name: Entity<InputState>,
    cron: Entity<InputState>,
    delay_ms: Entity<InputState>,
    retries: Entity<InputState>,
    folder: Option<ItemId>,
    plan_id: Option<String>,
    environment: Option<EnvironmentId>,
    bail: bool,
    enabled: bool,
    channel_ids: BTreeSet<String>,
    configured_secrets: BTreeSet<VariableId>,
    secret_inputs: BTreeMap<VariableId, Entity<InputState>>,
    clear_secrets: BTreeSet<VariableId>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl MonitorForm {
    pub(super) fn new(
        existing: Option<&Monitor>,
        monitors: Entity<MonitorsState>,
        window: &mut Window,
        cx: &mut Context<super::MonitorsView>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("monitors.name_placeholder").to_string())
                .default_value(existing.map(|m| m.name.clone()).unwrap_or_default())
        });
        let cron = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("*/5 * * * *")
                .default_value(existing.map(|m| m.cron.clone()).unwrap_or_else(|| "*/5 * * * *".into()))
        });
        let delay_ms = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0")
                .default_value(existing.map(|m| m.delay_ms.to_string()).unwrap_or_else(|| "0".into()))
        });
        let retries = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0")
                .default_value(existing.map(|m| m.retries.to_string()).unwrap_or_else(|| "0".into()))
        });
        let plan_id = existing.and_then(|m| m.plan_id.clone());
        let folder = if plan_id.is_some() {
            None
        } else {
            existing.and_then(|m| m.folder.clone())
        };
        let environment = existing.and_then(|m| m.environment.clone());
        let configured_secrets: BTreeSet<VariableId> = existing
            .map(|m| m.configured_secrets.iter().cloned().collect())
            .unwrap_or_default();

        let sub = cx.subscribe(&cron, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let vars =
            monitors
                .read(cx)
                .secret_variables_for(folder.as_ref(), plan_id.as_deref(), environment.as_ref(), cx);
        let mut form = Self {
            editing_id: existing.map(|m| m.id.clone()),
            name,
            cron,
            delay_ms,
            retries,
            folder,
            plan_id,
            environment,
            bail: existing.is_some_and(|m| m.bail),
            enabled: existing.is_none_or(|m| m.enabled),
            channel_ids: existing
                .map(|m| m.channel_ids.iter().cloned().collect())
                .unwrap_or_default(),
            configured_secrets,
            secret_inputs: BTreeMap::new(),
            clear_secrets: BTreeSet::new(),
            error: None,
            _subscriptions: vec![sub],
        };
        form.sync_secret_inputs(vars, window, cx);
        form
    }

    fn sync_secret_inputs(&mut self, vars: Vec<Variable>, window: &mut Window, cx: &mut Context<super::MonitorsView>) {
        for var in vars {
            self.secret_inputs.entry(var.id.clone()).or_insert_with(|| {
                let placeholder = if self.configured_secrets.contains(&var.id) {
                    t!("monitors.secret_keep_placeholder").to_string()
                } else {
                    t!("monitors.secret_enter_placeholder").to_string()
                };
                cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(placeholder))
            });
        }
    }

    fn build_input(&self, min_interval_secs: u64, cx: &App) -> Result<MonitorInput, String> {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err(t!("errors.name_required").to_string());
        }
        let cron = self.cron.read(cx).value().trim().to_string();
        let sched = CronSchedule::parse(&cron).map_err(|_| t!("errors.refused_invalid_cron").to_string())?;
        if sched.violates_min_interval(min_interval_secs, Timestamp::from_utc(jiff::Timestamp::now())) {
            return Err(t!("errors.refused_monitor_interval_too_short", seconds = min_interval_secs).to_string());
        }
        let delay_ms = parse_bounded(&self.delay_ms, cyberapi_core::run::MAX_DELAY_MS, cx)?;
        let retries = parse_bounded(&self.retries, cyberapi_core::run::MAX_RETRIES, cx)?;
        let mut set_credentials = BTreeMap::new();
        for (id, input) in &self.secret_inputs {
            if self.clear_secrets.contains(id) {
                continue;
            }
            let val = input.read(cx).value().to_string();
            if !val.is_empty() {
                set_credentials.insert(id.clone(), val);
            }
        }
        Ok(MonitorInput {
            name,
            folder: if self.plan_id.is_some() {
                None
            } else {
                self.folder.clone()
            },
            plan_id: self.plan_id.clone(),
            environment: self.environment.clone(),
            cron,
            delay_ms,
            retries,
            bail: self.bail,
            channel_ids: self.channel_ids.iter().cloned().collect(),
            enabled: self.enabled,
            set_credentials,
            clear_credentials: self.clear_secrets.iter().cloned().collect(),
        })
    }
}

fn parse_bounded(input: &Entity<InputState>, max: u32, cx: &App) -> Result<u32, String> {
    let raw = input.read(cx).value().trim().to_string();
    if raw.is_empty() {
        return Ok(0);
    }
    raw.parse::<u32>()
        .ok()
        .filter(|val| *val <= max)
        .ok_or_else(|| t!("run.bad_number", most = max).to_string())
}

pub(super) fn render_monitor_form(
    form: &MonitorForm,
    monitors: &Entity<MonitorsState>,
    credentials_enabled: bool,
    min_interval_secs: u64,
    channels: &[NotificationChannel],
    cx: &mut Context<super::MonitorsView>,
) -> AnyElement {
    let (folders, plans, envs, used_secrets, busy) = {
        let state = monitors.read(cx);
        (
            state.folders(cx),
            state.run_plans(cx),
            state.named_environments(cx),
            state.secret_variables_for(
                form.folder.as_ref(),
                form.plan_id.as_deref(),
                form.environment.as_ref(),
                cx,
            ),
            state.busy(),
        )
    };
    let theme = cx.theme();
    let (muted, border, danger, warning) = (theme.muted_foreground, theme.border, theme.danger, theme.warning);

    v_flex()
        .gap_3()
        .child(render_form_header(form.editing_id.is_some(), cx))
        .child(render_target_fields(form, &folders, &plans, &envs, cx))
        .child(render_cron_section(form, min_interval_secs, muted, danger, cx))
        .child(render_run_options(form, muted, cx))
        .child(render_credentials_section(
            form,
            &used_secrets,
            credentials_enabled,
            border,
            muted,
            warning,
            cx,
        ))
        .child(render_channels_picker(form, channels, border, muted, cx))
        .when_some(form.error.clone(), |col, msg| {
            col.child(div().text_xs().text_color(danger).child(msg))
        })
        .child(render_form_footer(busy, min_interval_secs, cx))
        .into_any_element()
}

fn render_form_header(editing: bool, cx: &mut Context<super::MonitorsView>) -> AnyElement {
    let title = if editing {
        t!("monitors.edit_monitor").to_string()
    } else {
        t!("monitors.new_monitor").to_string()
    };
    h_flex()
        .items_center()
        .justify_between()
        .child(div().text_sm().font_semibold().child(title))
        .child(
            Button::new("monitor-form-back")
                .outline()
                .small()
                .label(t!("common.cancel").to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.monitor_form = None;
                    cx.notify();
                })),
        )
        .into_any_element()
}

fn target_picker_state(
    form: &MonitorForm,
    folders: &[(ItemId, String)],
    plans: &[RunPlan],
) -> (MonitorTarget, String, Vec<(MonitorTarget, String)>) {
    let selected = if let Some(pid) = &form.plan_id {
        MonitorTarget::Plan(pid.clone())
    } else if let Some(fid) = &form.folder {
        MonitorTarget::Folder(fid.clone())
    } else {
        MonitorTarget::EntireProject
    };
    let label = if let Some(pid) = &form.plan_id {
        plans
            .iter()
            .find(|p| &p.id == pid)
            .map(|p| t!("monitors.plan_target", name = p.name).to_string())
            .unwrap_or_else(|| t!("monitors.missing_plan").to_string())
    } else if let Some(fid) = &form.folder {
        folders
            .iter()
            .find(|(id, _)| id == fid)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| t!("monitors.entire_project").to_string())
    } else {
        t!("monitors.entire_project").to_string()
    };
    let mut opts = vec![(MonitorTarget::EntireProject, t!("monitors.entire_project").to_string())];
    opts.extend(plans.iter().map(|p| {
        (
            MonitorTarget::Plan(p.id.clone()),
            t!("monitors.plan_target", name = p.name).to_string(),
        )
    }));
    opts.extend(
        folders
            .iter()
            .map(|(id, n)| (MonitorTarget::Folder(id.clone()), n.clone())),
    );
    (selected, label, opts)
}

fn update_form_target(
    this: &mut super::MonitorsView,
    chosen: MonitorTarget,
    window: &mut Window,
    cx: &mut Context<super::MonitorsView>,
) {
    let monitors = this.monitors.clone();
    let Some(form) = &mut this.monitor_form else {
        return;
    };
    match chosen {
        MonitorTarget::EntireProject => {
            form.folder = None;
            form.plan_id = None;
        }
        MonitorTarget::Folder(fid) => {
            form.folder = Some(fid);
            form.plan_id = None;
        }
        MonitorTarget::Plan(pid) => {
            form.folder = None;
            form.plan_id = Some(pid);
        }
    }
    let (folder, plan_id, env) = (form.folder.clone(), form.plan_id.clone(), form.environment.clone());
    let vars = monitors
        .read(cx)
        .secret_variables_for(folder.as_ref(), plan_id.as_deref(), env.as_ref(), cx);
    form.sync_secret_inputs(vars, window, cx);
    cx.notify();
}

fn update_form_environment(
    this: &mut super::MonitorsView,
    chosen: Option<EnvironmentId>,
    window: &mut Window,
    cx: &mut Context<super::MonitorsView>,
) {
    let monitors = this.monitors.clone();
    let Some(form) = &mut this.monitor_form else {
        return;
    };
    form.environment = chosen;
    let (folder, plan_id, env) = (form.folder.clone(), form.plan_id.clone(), form.environment.clone());
    let vars = monitors
        .read(cx)
        .secret_variables_for(folder.as_ref(), plan_id.as_deref(), env.as_ref(), cx);
    form.sync_secret_inputs(vars, window, cx);
    cx.notify();
}

fn render_target_fields(
    form: &MonitorForm,
    folders: &[(ItemId, String)],
    plans: &[RunPlan],
    envs: &[Environment],
    cx: &mut Context<super::MonitorsView>,
) -> AnyElement {
    let (selected_target, target_label, target_opts) = target_picker_state(form, folders, plans);
    let env_label = form
        .environment
        .as_ref()
        .and_then(|id| envs.iter().find(|e| &e.id == id).map(|e| e.name.clone()))
        .unwrap_or_else(|| t!("environments.none").to_string());
    let mut env_opts = vec![(None, t!("environments.none").to_string())];
    env_opts.extend(envs.iter().map(|env| (Some(env.id.clone()), env.name.clone())));

    let v_target = cx.entity();
    let v_env = v_target.clone();
    v_flex()
        .gap_2()
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .child(t!("monitors.name_label").to_string()),
                )
                .child(Input::new(&form.name).small()),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .items_center()
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(div().text_xs().child(t!("monitors.target_label").to_string()))
                        .child(pick(
                            "monitor-folder-pick",
                            target_label,
                            target_opts,
                            Some(selected_target),
                            false,
                            move |chosen, window, cx| {
                                v_target.update(cx, |this, cx| update_form_target(this, chosen, window, cx));
                            },
                        )),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(div().text_xs().child(t!("monitors.env_label").to_string()))
                        .child(pick(
                            "monitor-env-pick",
                            env_label,
                            env_opts,
                            Some(form.environment.clone()),
                            false,
                            move |chosen, window, cx| {
                                v_env.update(cx, |this, cx| update_form_environment(this, chosen, window, cx));
                            },
                        )),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(div().text_xs().child(t!("monitors.enabled").to_string()))
                        .child(
                            Switch::new("monitor-enabled")
                                .checked(form.enabled)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(form) = &mut this.monitor_form {
                                        form.enabled = *checked;
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        )
        .into_any_element()
}

fn render_cron_section(
    form: &MonitorForm,
    min_interval_secs: u64,
    muted: gpui_kit::Hsla,
    danger: gpui_kit::Hsla,
    cx: &mut Context<super::MonitorsView>,
) -> AnyElement {
    let raw = form.cron.read(cx).value().to_string();
    let now = Timestamp::from_utc(jiff::Timestamp::now());
    let (hint, is_err) = match CronSchedule::parse(&raw) {
        Err(_) => (t!("errors.refused_invalid_cron").to_string(), true),
        Ok(sched) if sched.violates_min_interval(min_interval_secs, now) => (
            t!("errors.refused_monitor_interval_too_short", seconds = min_interval_secs).to_string(),
            true,
        ),
        Ok(sched) => match sched.next_after(now) {
            Some(next) => (t!("monitors.next_utc", time = next.to_rfc3339()).to_string(), false),
            None => (t!("monitors.no_next_run").to_string(), false),
        },
    };
    let presets = CRON_PRESETS.into_iter().map(|(label, expr)| {
        let input = form.cron.clone();
        Button::new(SharedString::from(format!("cron-preset-{label}")))
            .outline()
            .small()
            .label(label)
            .on_click(move |_, window, cx| {
                input.update(cx, |s, cx| s.set_value(expr, window, cx));
            })
    });

    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .child(t!("monitors.cron_label").to_string()),
                )
                .child(div().flex_1())
                .children(presets),
        )
        .child(Input::new(&form.cron).small())
        .child(
            div()
                .text_xs()
                .text_color(if is_err { danger } else { muted })
                .child(hint),
        )
        .into_any_element()
}

fn render_run_options(form: &MonitorForm, muted: gpui_kit::Hsla, cx: &mut Context<super::MonitorsView>) -> AnyElement {
    h_flex()
        .flex_wrap()
        .gap_3()
        .items_center()
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .child(div().text_xs().text_color(muted).child(t!("run.delay_ms").to_string()))
                .child(div().w(rems(5.5)).child(Input::new(&form.delay_ms).small()))
                .child(div().text_xs().text_color(muted).child("ms")),
        )
        .child(
            h_flex()
                .gap_1p5()
                .items_center()
                .child(div().text_xs().text_color(muted).child(t!("run.retries").to_string()))
                .child(div().w(rems(4.6)).child(Input::new(&form.retries).small())),
        )
        .child(
            Checkbox::new("monitor-bail")
                .checked(form.bail)
                .label(t!("run.bail").to_string())
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    if let Some(form) = &mut this.monitor_form {
                        form.bail = *checked;
                        cx.notify();
                    }
                })),
        )
        .into_any_element()
}

fn render_credentials_section(
    form: &MonitorForm,
    used: &[Variable],
    credentials_enabled: bool,
    border: gpui_kit::Hsla,
    muted: gpui_kit::Hsla,
    warning: gpui_kit::Hsla,
    cx: &mut Context<super::MonitorsView>,
) -> AnyElement {
    v_flex()
        .gap_1p5()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(border)
        .child(
            div()
                .text_xs()
                .font_semibold()
                .child(t!("monitors.credentials_title").to_string()),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("monitors.credentials_hint").to_string()),
        )
        .when(!credentials_enabled, |box_el| {
            box_el.child(
                div()
                    .text_xs()
                    .text_color(warning)
                    .child(t!("monitors.key_unconfigured_banner").to_string()),
            )
        })
        .when(used.is_empty(), |box_el| {
            box_el.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("monitors.no_secrets_used").to_string()),
            )
        })
        .children(used.iter().filter_map(|var| {
            let input = form.secret_inputs.get(&var.id)?.clone();
            let configured = form.configured_secrets.contains(&var.id);
            let cleared = form.clear_secrets.contains(&var.id);
            let id_clear = var.id.clone();
            Some(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(rems(10.5))
                            .max_w(relative(0.35))
                            .min_w_0()
                            .flex_none()
                            .overflow_hidden()
                            .text_xs()
                            .font_medium()
                            .child(crate::views::ellipsis_text(var.name.clone())),
                    )
                    .child(
                        div().flex_1().child(
                            Input::new(&input)
                                .small()
                                .disabled(!credentials_enabled || cleared)
                                .mask_toggle(),
                        ),
                    )
                    .when(configured, |row| {
                        let clear_id = SharedString::from(format!("clear-secret-{}", var.id));
                        row.child(
                            Checkbox::new(clear_id)
                                .checked(cleared)
                                .disabled(!credentials_enabled)
                                .label(t!("monitors.clear_secret").to_string())
                                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                    if let Some(form) = &mut this.monitor_form {
                                        if *checked {
                                            form.clear_secrets.insert(id_clear.clone());
                                        } else {
                                            form.clear_secrets.remove(&id_clear);
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .into_any_element(),
            )
        }))
        .into_any_element()
}

fn render_channels_picker(
    form: &MonitorForm,
    channels: &[NotificationChannel],
    border: gpui_kit::Hsla,
    muted: gpui_kit::Hsla,
    cx: &mut Context<super::MonitorsView>,
) -> AnyElement {
    let monitor_channels: Vec<&NotificationChannel> = channels.iter().filter(|c| c.on_monitor).collect();
    v_flex()
        .gap_1p5()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(border)
        .child(
            div()
                .text_xs()
                .font_semibold()
                .child(t!("monitors.notify_channels").to_string()),
        )
        .when(monitor_channels.is_empty(), |box_el| {
            box_el.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("monitors.no_monitor_channels").to_string()),
            )
        })
        .when(!monitor_channels.is_empty(), |box_el| {
            box_el.child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .children(monitor_channels.into_iter().map(|ch| {
                        let cid = ch.id.clone();
                        let selected = form.channel_ids.contains(&ch.id);
                        Checkbox::new(SharedString::from(format!("mon-ch-{}", ch.id)))
                            .checked(selected)
                            .label(ch.name.clone())
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                if let Some(form) = &mut this.monitor_form {
                                    if *checked {
                                        form.channel_ids.insert(cid.clone());
                                    } else {
                                        form.channel_ids.remove(&cid);
                                    }
                                    cx.notify();
                                }
                            }))
                    })),
            )
        })
        .into_any_element()
}

fn render_form_footer(busy: bool, min_interval_secs: u64, cx: &mut Context<super::MonitorsView>) -> AnyElement {
    h_flex()
        .justify_end()
        .gap_2()
        .child(
            Button::new("monitor-form-save")
                .primary()
                .small()
                .disabled(busy)
                .label(t!("common.save").to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let result = this
                        .monitor_form
                        .as_ref()
                        .map(|form| (form.editing_id.clone(), form.build_input(min_interval_secs, cx)));
                    match result {
                        Some((editing_id, Ok(input))) => {
                            this.monitors.update(cx, |s, cx| s.save_monitor(editing_id, input, cx));
                        }
                        Some((_, Err(msg))) => {
                            if let Some(form) = &mut this.monitor_form {
                                form.error = Some(msg);
                            }
                            cx.notify();
                        }
                        None => {}
                    }
                })),
        )
        .into_any_element()
}
