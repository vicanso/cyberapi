//! A7: an API or saved `RunPlan` sent over and over by 1–200 virtual senders
//! with optional ramp-up and sampled declarative assertions (desktop only).
//! Results update live as latency histograms, RPS/P95 trend curves, assertion
//! pass rate, and outcome bars, and can be exported as CSV, JSON, or HTML.
//! Closing the dialog stops it; nothing goes into history or storage.

use super::load_charts::{TimelineMetric, render_latency_histogram, render_timeline_chart};
use super::load_dialog_parts::{
    ExportFormat, render_figures, render_high_concurrency_warning, render_outcomes, sample_label,
};
use crate::states::{LoadState, LoadTargetKind, WorkspaceState};
use crate::views::fixed_rem::fixed_rem;
use crate::views::inline_confirm::inline_confirm;
use crate::views::pick::pick;
use cyberapi_core::ItemId;
use cyberapi_core::load::{AssertionSample, HIGH_SENDERS_WARN, Limit, MAX_COUNT, MAX_SECONDS, MAX_SENDERS, Plan};
use cyberapi_core::response::format_duration;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window, div, px, relative, rems,
};
use rust_i18n::t;

#[derive(Clone, PartialEq, Eq)]
enum LoadTargetOption {
    Api(ItemId),
    Plan(String),
    LocalPlan,
}

/// Opens the load test dialog for a single `api`.
pub fn open_load_dialog(
    workspace: Entity<WorkspaceState>,
    api: ItemId,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    open_load_dialog_inner(workspace, Some(api.clone()), LoadTargetKind::Api(api), name, window, cx);
}

/// Opens the load test dialog pre-selected to a saved or local `RunPlan`.
pub fn open_load_plan_dialog(
    workspace: Entity<WorkspaceState>,
    target: LoadTargetKind,
    fallback_api: Option<ItemId>,
    window: &mut Window,
    cx: &mut App,
) {
    open_load_dialog_inner(workspace, fallback_api, target, String::new(), window, cx);
}

fn open_load_dialog_inner(
    workspace: Entity<WorkspaceState>,
    initial_api: Option<ItemId>,
    target: LoadTargetKind,
    fallback_name: String,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| LoadView::new(workspace, initial_api, target, fallback_name, window, cx));
    let rem = cx.theme().font_size;
    let viewport = window.bounds().size;
    let dialog_width = rems(48.)
        .to_pixels(rem)
        .max(px(760.))
        .min((viewport.width - px(32.)).max(px(440.)));
    window.open_dialog(cx, move |dialog, _, cx| {
        let title = t!("load.title", name = view.read(cx).display_name(cx)).to_string();
        crate::views::design::standard_dialog(dialog, cx)
            .title(title)
            .w(dialog_width)
            .on_ok(|_, _, _| false)
            .child(crate::views::dialog_body(fixed_rem(rem, view.clone())))
            .footer(
                DialogFooter::new().child(
                    Button::new("load-close")
                        .label(t!("common.close").to_string())
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

struct LoadView {
    workspace: Entity<WorkspaceState>,
    load: Entity<LoadState>,
    fallback_name: String,
    senders: Entity<InputState>,
    count: Entity<InputState>,
    seconds: Entity<InputState>,
    ramp_up: Entity<InputState>,
    /// Whether it ends after a while rather than after so many.
    timed: bool,
    assertion_sample: AssertionSample,
    /// Which series the right-hand trend chart displays.
    metric: TimelineMetric,
    /// D1: a field for each label the target requests ask for.
    prompts: Vec<(String, Entity<InputState>)>,
    /// What does not read in the plan.
    error: Option<String>,
    /// D6: asking whether a test in production should start.
    confirming: bool,
    _subs: Vec<Subscription>,
}

impl LoadView {
    fn new(
        workspace: Entity<WorkspaceState>,
        initial_api: Option<ItemId>,
        target: LoadTargetKind,
        fallback_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let load = cx.new(|cx| LoadState::with_target(workspace.clone(), initial_api, target, cx));
        let prompts = Self::build_prompts(&workspace, &load, window, cx);
        let number = |value: &str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()))
        };
        let senders = number("10", window, cx);
        let subs = vec![
            cx.observe(&load, |_, _, cx| cx.notify()),
            cx.subscribe(&senders, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        Self {
            workspace,
            load,
            fallback_name,
            senders,
            count: number("100", window, cx),
            seconds: number("30", window, cx),
            ramp_up: number("0", window, cx),
            timed: false,
            assertion_sample: AssertionSample::None,
            metric: TimelineMetric::Rps,
            prompts,
            error: None,
            confirming: false,
            _subs: subs,
        }
    }

    fn build_prompts(
        workspace: &Entity<WorkspaceState>,
        load: &Entity<LoadState>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<(String, Entity<InputState>)> {
        let typed = crate::states::typed_prompts(&workspace.read(cx).collection().id, cx);
        load.read(cx)
            .prompts(cx)
            .into_iter()
            .map(|prompt| {
                let start = typed.get(&prompt.label).cloned().or(prompt.start).unwrap_or_default();
                let input = cx.new(|cx| InputState::new(window, cx).default_value(start));
                (prompt.label, input)
            })
            .collect()
    }

    fn display_name(&self, cx: &App) -> String {
        let live = self.load.read(cx).target_name(cx);
        if live.trim().is_empty() {
            self.fallback_name.clone()
        } else {
            live
        }
    }

    fn select_target(&mut self, next: LoadTargetKind, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.confirming = false;
        self.load.update(cx, |load, cx| load.set_target(next, cx));
        self.prompts = Self::build_prompts(&self.workspace, &self.load, window, cx);
        cx.notify();
    }

    fn export_report(&self, format: ExportFormat, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.display_name(cx);
        let content = {
            let load = self.load.read(cx);
            match format {
                ExportFormat::Csv => load.export_csv(),
                ExportFormat::Json => load.export_json(&name),
                ExportFormat::Html => load.export_html(&name),
            }
        };
        let Some(text) = content else {
            return;
        };
        let stem = if name.trim().is_empty() {
            "load-report".to_string()
        } else {
            name.trim().to_string()
        };
        let file_name = format.file_name(&stem);
        let saving =
            cx.background_spawn(async move { crate::this_build::save_to_downloads(&file_name, text.as_bytes()) });
        window
            .spawn(cx, async move |cx| {
                let saved = saving.await;
                let _ = cx.update(|window, cx| {
                    let note = match saved {
                        Ok(path) => Notification::success(t!("export.saved", path = path).to_string()),
                        Err(message) => Notification::error(message),
                    };
                    window.push_notification(note, cx);
                });
            })
            .detach();
    }

    fn parsed_senders(&self, cx: &App) -> Option<u32> {
        self.senders.read(cx).value().trim().parse::<u32>().ok()
    }

    /// The plan as written, or why it does not read.
    fn plan(&self, cx: &App) -> Result<Plan, String> {
        let read_positive = |input: &Entity<InputState>, most: u32, cx: &App| {
            input
                .read(cx)
                .value()
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|value| (1..=most).contains(value))
                .ok_or_else(|| t!("load.bad_number", most = most).to_string())
        };
        let senders = read_positive(&self.senders, MAX_SENDERS, cx)?;
        let limit = match self.timed {
            true => Limit::Seconds(read_positive(&self.seconds, MAX_SECONDS, cx)?),
            false => Limit::Count(read_positive(&self.count, MAX_COUNT, cx)?),
        };
        let ramp_raw = self.ramp_up.read(cx).value().trim().to_string();
        let ramp_up_secs = if ramp_raw.is_empty() {
            0
        } else {
            ramp_raw
                .parse::<u32>()
                .ok()
                .filter(|value| *value <= MAX_SECONDS)
                .ok_or_else(|| t!("load.bad_ramp_up", most = MAX_SECONDS).to_string())?
        };
        Ok(Plan {
            senders,
            limit,
            ramp_up_secs,
            assertion_sample: self.assertion_sample,
        })
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if let Err(why) = self.plan(cx) {
            self.error = Some(why);
            cx.notify();
            return;
        }
        if self.load.read(cx).active_plan_empty(cx) {
            self.error = Some(t!("load.plan_empty").to_string());
            cx.notify();
            return;
        }
        if self.load.read(cx).asks_first(cx) {
            self.confirming = true;
            cx.notify();
            return;
        }
        self.start_unasked(cx);
    }

    fn start_unasked(&mut self, cx: &mut Context<Self>) {
        self.confirming = false;
        let plan = match self.plan(cx) {
            Ok(plan) => plan,
            Err(why) => {
                self.error = Some(why);
                cx.notify();
                return;
            }
        };
        self.error = None;
        let prompts = self
            .prompts
            .iter()
            .map(|(label, input)| (label.clone(), input.read(cx).value().to_string()))
            .collect();
        self.load.update(cx, |load, cx| load.start(plan, prompts, cx));
        cx.notify();
    }

    /// How far along it is, 0 to 1.
    fn progress(&self, cx: &App) -> f32 {
        let load = self.load.read(cx);
        let Some(plan) = load.plan() else {
            return 0.;
        };
        let done = match plan.limit {
            Limit::Count(count) => load.summary().sent as f32 / count.max(1) as f32,
            Limit::Seconds(seconds) => {
                load.elapsed().map(|elapsed| elapsed.as_secs_f32()).unwrap_or_default() / seconds.max(1) as f32
            }
        };
        if load.running() { done.min(1.) } else { 1. }
    }

    fn status(&self, cx: &App) -> String {
        let load = self.load.read(cx);
        let summary = load.summary();
        let elapsed = load.elapsed().map(format_duration).unwrap_or_default();
        match (load.running(), load.plan()) {
            (_, None) => t!("load.ready").to_string(),
            (true, _) => t!(
                "load.running",
                sent = summary.sent,
                failed = summary.failed,
                time = elapsed
            )
            .to_string(),
            (false, _) => t!(
                "load.done",
                sent = summary.sent,
                failed = summary.failed,
                time = elapsed
            )
            .to_string(),
        }
    }

    fn target_bar(&self, running: bool, cx: &mut Context<Self>) -> AnyElement {
        let load = self.load.read(cx);
        let plans = load.available_plans(cx);
        let target = load.target().clone();
        let initial_api = load.initial_api().cloned();
        let mut options: Vec<(LoadTargetOption, String)> = Vec::new();
        if let Some(api_id) = &initial_api {
            let api_label = load.api_name(api_id, cx);
            let shown = if api_label.trim().is_empty() {
                self.fallback_name.clone()
            } else {
                api_label
            };
            options.push((
                LoadTargetOption::Api(api_id.clone()),
                t!("load.target_api", name = shown).to_string(),
            ));
        }
        options.extend(plans.iter().map(|p| {
            (
                LoadTargetOption::Plan(p.id.clone()),
                t!("run.plan_prefix", name = p.name).to_string(),
            )
        }));
        if let LoadTargetKind::LocalPlan(plan) = &target {
            options.push((
                LoadTargetOption::LocalPlan,
                t!("run.plan_local_prefix", name = plan.name).to_string(),
            ));
        }
        let (selected, label) = match &target {
            LoadTargetKind::Api(id) => (
                LoadTargetOption::Api(id.clone()),
                options
                    .iter()
                    .find(|(opt, _)| *opt == LoadTargetOption::Api(id.clone()))
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| t!("load.target_api", name = self.fallback_name).to_string()),
            ),
            LoadTargetKind::Plan(id) => (
                LoadTargetOption::Plan(id.clone()),
                plans
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| t!("run.plan_prefix", name = p.name).to_string())
                    .unwrap_or_default(),
            ),
            LoadTargetKind::LocalPlan(plan) => (
                LoadTargetOption::LocalPlan,
                t!("run.plan_local_prefix", name = plan.name).to_string(),
            ),
        };
        let view = cx.entity();
        h_flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .text_sm()
            .child(div().text_xs().font_medium().child(t!("load.target").to_string()))
            .child(pick(
                "load-target-pick",
                label,
                options,
                Some(selected),
                running,
                move |choice, window, cx| {
                    view.update(cx, |this, cx| {
                        let next = match choice {
                            LoadTargetOption::Api(id) => LoadTargetKind::Api(id),
                            LoadTargetOption::Plan(id) => LoadTargetKind::Plan(id),
                            LoadTargetOption::LocalPlan => return,
                        };
                        this.select_target(next, window, cx);
                    });
                },
            ))
            .into_any_element()
    }

    fn controls_row(&self, running: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let amount = if self.timed { &self.seconds } else { &self.count };
        let unit = if self.timed {
            t!("load.seconds")
        } else {
            t!("load.times")
        }
        .to_string();
        let sample_options: Vec<(AssertionSample, String)> = AssertionSample::ALL
            .into_iter()
            .map(|mode| (mode, sample_label(mode)))
            .collect();
        let view = cx.entity();

        h_flex()
            .flex_wrap()
            .gap_x_4()
            .gap_y_2()
            .items_center()
            .text_sm()
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(t!("load.senders").to_string())
                    .child(div().w(rems(4.4)).child(Input::new(&self.senders).small())),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(
                        [t!("load.by_count"), t!("load.by_time")]
                            .into_iter()
                            .enumerate()
                            .fold(
                                ButtonGroup::new("load-limit").compact().small().outline(),
                                |group, (index, label)| {
                                    group.child(
                                        Button::new(("load-limit", index))
                                            .label(label.to_string())
                                            .selected((index == 1) == self.timed),
                                    )
                                },
                            )
                            .on_click(cx.listener(|this, picks: &Vec<usize>, _, cx| {
                                this.timed = picks.first() == Some(&1);
                                cx.notify();
                            })),
                    )
                    .child(div().w(rems(5.4)).child(Input::new(amount).small()))
                    .child(div().text_color(muted).child(unit)),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(t!("load.ramp_up").to_string())
                    .child(div().w(rems(4.0)).child(Input::new(&self.ramp_up).small()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("load.ramp_up_unit").to_string()),
                    ),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(t!("load.assertions").to_string())
                    .child(pick(
                        "load-assertion-sample",
                        sample_label(self.assertion_sample),
                        sample_options,
                        Some(self.assertion_sample),
                        running,
                        move |choice, _, cx| {
                            view.update(cx, |this, cx| {
                                this.assertion_sample = choice;
                                cx.notify();
                            });
                        },
                    )),
            )
            .into_any_element()
    }

    fn action_row(&self, running: bool, empty_plan: bool, sent: usize, cx: &mut Context<Self>) -> AnyElement {
        if self.confirming {
            let environment = self
                .workspace
                .read(cx)
                .current_environment()
                .map(|environment| environment.name.clone())
                .unwrap_or_default();
            let (keep, go) = (cx.entity().downgrade(), cx.entity().downgrade());
            return inline_confirm(
                t!("production.title").to_string(),
                t!("load.production_ask", environment = environment).to_string(),
                None,
                t!("run.start").to_string(),
                move |_, cx| {
                    let _ = keep.update(cx, |this, cx| {
                        this.confirming = false;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = go.update(cx, |this, cx| this.start_unasked(cx));
                },
                cx,
            )
            .into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let status = self.status(cx);
        let action = if running {
            Button::new("load-stop")
                .outline()
                .label(t!("run.stop").to_string())
                .on_click(cx.listener(|this, _, _, cx| this.load.update(cx, |load, cx| load.stop(cx))))
        } else {
            Button::new("load-start")
                .primary()
                .icon(IconName::Play)
                .disabled(empty_plan)
                .label(t!("run.start").to_string())
                .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
        };

        h_flex()
            .flex_wrap()
            .gap_3()
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .flex_wrap()
                    .min_w(rems(14.))
                    .gap_2()
                    .items_center()
                    .child(action)
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .text_color(muted)
                            .font_features(crate::views::design::tabular_nums())
                            .child(status),
                    ),
            )
            .when(!running && sent > 0, |row| {
                row.child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("load-export-csv")
                                .outline()
                                .small()
                                .icon(IconName::Download)
                                .label(t!("load.export_csv").to_string())
                                .on_click(cx.listener(|this, _, w, cx| this.export_report(ExportFormat::Csv, w, cx))),
                        )
                        .child(
                            Button::new("load-export-json")
                                .outline()
                                .small()
                                .icon(IconName::Download)
                                .label(t!("load.export_json").to_string())
                                .on_click(cx.listener(|this, _, w, cx| this.export_report(ExportFormat::Json, w, cx))),
                        )
                        .child(
                            Button::new("load-export-html")
                                .outline()
                                .small()
                                .icon(IconName::Download)
                                .label(t!("load.export_html").to_string())
                                .on_click(cx.listener(|this, _, w, cx| this.export_report(ExportFormat::Html, w, cx))),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Render for LoadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, border, primary) = (theme.muted_foreground, theme.danger, theme.border, theme.primary);
        let load = self.load.read(cx);
        let running = load.running();
        let tested = load.plan().is_some();
        let empty_plan = load.active_plan_empty(cx);
        let failure = load.failure().map(str::to_string);
        let summary = load.summary().clone();
        let histogram = load.histogram().to_vec();
        let timeline = load.timeline().to_vec();
        let progress = self.progress(cx);
        let high_senders = self.parsed_senders(cx).is_some_and(|n| n > HIGH_SENDERS_WARN);
        let results_max_h = (window.bounds().size.height - px(290.)).clamp(px(170.), px(430.));
        let prompts: Vec<AnyElement> = self
            .prompts
            .iter()
            .map(|(label, input)| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(rems(11.5))
                            .flex_none()
                            .overflow_hidden()
                            .text_sm()
                            .child(crate::views::ellipsis_text(label.clone())),
                    )
                    .child(div().flex_1().child(Input::new(input).small()))
                    .into_any_element()
            })
            .collect();
        let view = cx.entity().downgrade();
        let metric = self.metric;

        v_flex()
            .gap_2p5()
            .child(div().text_xs().text_color(muted).child(t!("load.hint").to_string()))
            .child(self.target_bar(running, cx))
            .child(self.controls_row(running, cx))
            .when(high_senders, |this| this.child(render_high_concurrency_warning(cx)))
            .when(empty_plan, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(danger)
                        .child(t!("load.plan_empty").to_string()),
                )
            })
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(danger).child(error))
            })
            .when(!prompts.is_empty(), |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(div().text_sm().child(t!("editor.prompt_title").to_string()))
                        .children(prompts),
                )
            })
            .child(self.action_row(running, empty_plan, summary.sent, cx))
            .when(tested, |this| {
                this.child(
                    div()
                        .h(px(4.))
                        .w_full()
                        .rounded_full()
                        .bg(border)
                        .child(div().h_full().rounded_full().bg(primary).w(relative(progress))),
                )
            })
            .when_some(failure, |this, failure| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(danger)
                        .child(t!("load.not_sent", why = failure).to_string()),
                )
            })
            .when(summary.sent > 0, |this| {
                this.child(
                    div()
                        .id("load-results")
                        .max_h(results_max_h)
                        .overflow_y_scrollbar()
                        .child(
                            v_flex()
                                .gap_2p5()
                                .child(render_figures(&summary, cx))
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .gap_3()
                                        .child(render_latency_histogram(&histogram, cx))
                                        .child(render_timeline_chart(
                                            &timeline,
                                            metric,
                                            move |next, _, cx| {
                                                let _ = view.update(cx, |this, cx| {
                                                    this.metric = next;
                                                    cx.notify();
                                                });
                                            },
                                            cx,
                                        )),
                                )
                                .child(render_outcomes(&summary, cx)),
                        ),
                )
            })
    }
}

#[cfg(test)]
#[path = "load_dialog_tests.rs"]
mod tests;
