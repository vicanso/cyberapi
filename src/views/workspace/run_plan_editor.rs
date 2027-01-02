//! Inline editor for saved `RunPlan` test scenarios (custom step order,
//! duplicate API steps, enable toggles, and declarative skip conditions).

use super::run_dialog_parts::{parse_bounded_u32, render_options_row};
use super::{method_color, method_label};
use crate::states::WorkspaceState;
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use crate::views::pick::pick;
use cyberapi_core::ItemId;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::run::{self as rules, MAX_DELAY_MS, MAX_RETRIES};
use cyberapi_core::run_plan::{RunPlan, RunPlanStep, StepCondition, StepConditionKind};
use cyberapi_store::new_ulid;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, rems,
};
use rust_i18n::t;

/// Events emitted by [`RunPlanEditor`] back to `RunView`.
pub(super) enum RunPlanEditorEvent {
    Saved(String),
    AppliedLocal(RunPlan),
    Deleted(String),
    Cancelled,
}

impl EventEmitter<RunPlanEditorEvent> for RunPlanEditor {}

struct StepDraft {
    id: String,
    api: ItemId,
    enabled: bool,
    kind: StepConditionKind,
    var_name: Entity<InputState>,
    var_value: Entity<InputState>,
}

struct TreeApiEntry {
    id: ItemId,
    shown: String,
    method: HttpMethod,
    uri: String,
}

pub(super) struct RunPlanEditor {
    workspace: Entity<WorkspaceState>,
    plan_id: Option<String>,
    editable: bool,
    name: Entity<InputState>,
    description: Entity<InputState>,
    delay_ms: Entity<InputState>,
    retries: Entity<InputState>,
    bail: bool,
    steps: Vec<StepDraft>,
    search: Entity<InputState>,
    confirming_delete: bool,
    error: Option<String>,
}

impl RunPlanEditor {
    pub(super) fn new(
        workspace: Entity<WorkspaceState>,
        existing: Option<&RunPlan>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editable = workspace.read(cx).editable();
        let (p_name, p_desc, p_delay, p_retries) = match existing {
            Some(p) => (
                p.name.clone(),
                p.description.clone(),
                p.delay_ms.to_string(),
                p.retries.to_string(),
            ),
            None => (String::new(), String::new(), "0".into(), "0".into()),
        };
        let search = input(&t!("run.plan_search_apis"), String::new(), window, cx);
        cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()).detach();
        let steps = existing
            .map(|p| p.steps.iter().map(|s| draft_of(s, window, cx)).collect())
            .unwrap_or_default();

        Self {
            workspace,
            plan_id: existing.map(|p| p.id.clone()),
            editable,
            name: input(&t!("run.plan_name_placeholder"), p_name, window, cx),
            description: input(&t!("run.plan_desc_placeholder"), p_desc, window, cx),
            delay_ms: input("0", p_delay, window, cx),
            retries: input("0", p_retries, window, cx),
            bail: existing.is_some_and(|p| p.bail),
            steps,
            search,
            confirming_delete: false,
            error: None,
        }
    }

    fn move_step(&mut self, index: usize, delta: isize, cx: &mut Context<Self>) {
        if let Ok(target) = usize::try_from(index as isize + delta)
            && target < self.steps.len()
            && target != index
        {
            self.steps.swap(index, target);
            cx.notify();
        }
    }

    fn build_plan(&self, cx: &App) -> Result<RunPlan, String> {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err(t!("errors.name_required").to_string());
        }
        let delay_ms = parse_bounded_u32(&self.delay_ms, MAX_DELAY_MS, cx)?;
        let retries = parse_bounded_u32(&self.retries, MAX_RETRIES, cx)?;
        let mut built_steps = Vec::with_capacity(self.steps.len());
        for draft in &self.steps {
            let var_name = draft.var_name.read(cx).value().trim().to_string();
            let var_value = draft.var_value.read(cx).value().to_string();
            if draft.kind.needs_var() && var_name.is_empty() {
                return Err(t!("run.plan_var_missing_error").to_string());
            }
            built_steps.push(RunPlanStep {
                id: draft.id.clone(),
                api: draft.api.clone(),
                enabled: draft.enabled,
                condition: draft.kind.build(var_name, var_value),
            });
        }
        Ok(RunPlan {
            id: self.plan_id.clone().unwrap_or_else(new_ulid),
            name,
            description: self.description.read(cx).value().trim().to_string(),
            steps: built_steps,
            delay_ms,
            retries,
            bail: self.bail,
        })
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let plan = match self.build_plan(cx) {
            Ok(plan) => plan,
            Err(message) => {
                self.error = Some(message);
                cx.notify();
                return;
            }
        };
        self.error = None;
        if self.editable {
            if let Some(saved) = self.workspace.update(cx, |ws, cx| ws.save_run_plan(plan, cx)) {
                cx.emit(RunPlanEditorEvent::Saved(saved.id));
            }
        } else {
            cx.emit(RunPlanEditorEvent::AppliedLocal(plan));
        }
    }

    fn tree_apis(&self, cx: &App) -> Vec<TreeApiEntry> {
        let ws = self.workspace.read(cx);
        let (data, tree) = (ws.tree_data(), ws.tree());
        rules::plan(data, None)
            .into_iter()
            .filter_map(|id| data.apis.iter().find(|api| api.id == id))
            .map(|api| TreeApiEntry {
                id: api.id.clone(),
                shown: rules::place(tree, &api.id).shown(),
                method: api.request.method,
                uri: api.request.uri.clone(),
            })
            .collect()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let title_key = if !self.editable {
            "run.plan_view_title"
        } else if self.plan_id.is_some() {
            "run.plan_edit_title"
        } else {
            "run.plan_new_title"
        };
        let save_key = if self.editable {
            "common.save"
        } else {
            "run.plan_apply_local"
        };
        let del = (self.editable && self.plan_id.is_some()).then(|| {
            Button::new("plan-delete-btn")
                .outline()
                .icon(Icons::Trash)
                .label(t!("common.delete").to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.confirming_delete = true;
                    cx.notify();
                }))
        });

        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .font_semibold()
                    .child(t!(title_key).to_string()),
            )
            .when_some(del, |row, btn| row.child(btn))
            .child(
                Button::new("plan-cancel-btn")
                    .outline()
                    .label(t!("common.cancel").to_string())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RunPlanEditorEvent::Cancelled))),
            )
            .child(
                Button::new("plan-save-btn")
                    .primary()
                    .label(t!(save_key).to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
            )
            .into_any_element()
    }

    fn render_step_row(&self, index: usize, count: usize, apis: &[TreeApiEntry], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let step = &self.steps[index];
        let (method, title, missing) = match apis.iter().find(|entry| entry.id == step.api) {
            Some(entry) => (entry.method, entry.shown.clone(), false),
            None => (
                HttpMethod::Get,
                t!("run.plan_missing_api", id = step.api.as_str()).to_string(),
                true,
            ),
        };
        let cond_opts: Vec<(StepConditionKind, String)> = StepConditionKind::ALL
            .iter()
            .map(|k| (*k, t!(k.locale_key()).to_string()))
            .collect();
        let editor = cx.entity();
        let sid = step.id.clone();

        v_flex()
            .gap_1p5()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(rems(1.6))
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .font_features(crate::views::design::tabular_nums())
                            .child(format!("{}.", index + 1)),
                    )
                    .child(
                        Checkbox::new(SharedString::from(format!("plan-step-en-{sid}")))
                            .checked(step.enabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.steps.get_mut(index) {
                                    s.enabled = !s.enabled;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(method_badge(method, missing.then_some(danger), cx))
                    .child(ellipsis_cell(title, missing.then_some(danger), false))
                    .child(icon_btn(
                        format!("plan-step-up-{sid}"),
                        Icons::ArrowUp,
                        index == 0,
                        cx.listener(move |t, _, _, cx| t.move_step(index, -1, cx)),
                    ))
                    .child(icon_btn(
                        format!("plan-step-dn-{sid}"),
                        Icons::ArrowDown,
                        index + 1 >= count,
                        cx.listener(move |t, _, _, cx| t.move_step(index, 1, cx)),
                    ))
                    .child(icon_btn(
                        format!("plan-step-rm-{sid}"),
                        Icons::Trash,
                        false,
                        cx.listener(move |t, _, _, cx| {
                            if index < t.steps.len() {
                                t.steps.remove(index);
                                cx.notify();
                            }
                        }),
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pl_6()
                    .items_center()
                    .child(
                        pick(
                            SharedString::from(format!("plan-step-cond-{sid}")),
                            t!(step.kind.locale_key()).to_string(),
                            cond_opts,
                            Some(step.kind),
                            false,
                            move |chosen, _, cx| {
                                editor.update(cx, |this, cx| {
                                    if let Some(s) = this.steps.get_mut(index) {
                                        s.kind = chosen;
                                        cx.notify();
                                    }
                                });
                            },
                        )
                        .compact(),
                    )
                    .when(step.kind.needs_var(), |r| {
                        r.child(
                            div()
                                .w(rems(9.5))
                                .child(design::compact_input(Input::new(&step.var_name))),
                        )
                    })
                    .when(step.kind.needs_value(), |r| {
                        r.child(div().text_xs().text_color(muted).child("=")).child(
                            div()
                                .w(rems(9.5))
                                .child(design::compact_input(Input::new(&step.var_value))),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_api_picker(&self, apis: &[TreeApiEntry], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, hover) = (theme.muted_foreground, theme.border, theme.accent);
        let wash = design::active_wash(cx);
        let needle = self.search.read(cx).value().trim().to_ascii_lowercase();
        let filtered: Vec<&TreeApiEntry> = apis
            .iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry.shown.to_ascii_lowercase().contains(&needle)
                    || entry.uri.to_ascii_lowercase().contains(&needle)
                    || entry.method.as_str().to_ascii_lowercase().contains(&needle)
            })
            .collect();
        let no_match = filtered.is_empty();
        let rows = filtered.into_iter().enumerate().map(|(idx, entry)| {
            let api_id = entry.id.clone();
            h_flex()
                .id(("plan-picker-row", idx))
                .min_w_0()
                .overflow_hidden()
                .gap_2()
                .px_1p5()
                .py_1()
                .items_center()
                .rounded_sm()
                .hover(move |style| style.bg(hover))
                .active(move |style| style.bg(wash))
                .child(method_badge(entry.method, None, cx))
                .child(ellipsis_cell(entry.shown.clone(), None, true))
                .child(
                    design::compact_button(Button::new(SharedString::from(format!("plan-add-{}", entry.id))).outline())
                        .flex_none()
                        .icon(Icons::Plus)
                        .label(t!("run.plan_add").to_string())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let step = RunPlanStep {
                                id: new_ulid(),
                                api: api_id.clone(),
                                enabled: true,
                                condition: StepCondition::Always,
                            };
                            this.steps.push(draft_of(&step, window, cx));
                            cx.notify();
                        })),
                )
        });
        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_sm().font_medium().child(t!("run.plan_add_apis").to_string()))
                    .child(div().flex_1().child(design::form_input(Input::new(&self.search)))),
            )
            .child(
                v_flex()
                    .id("plan-api-picker")
                    .max_h(rems(10.))
                    .overflow_y_scrollbar()
                    .gap_1()
                    .p_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .when(no_match, |b| {
                        b.child(
                            div()
                                .py_2()
                                .text_xs()
                                .text_color(muted)
                                .child(t!("run.plan_no_apis").to_string()),
                        )
                    })
                    .children(rows),
            )
            .into_any_element()
    }
}

fn draft_of(step: &RunPlanStep, window: &mut Window, cx: &mut Context<RunPlanEditor>) -> StepDraft {
    let initial_var = step.condition.variable_name().unwrap_or("");
    let initial_val = match &step.condition {
        StepCondition::VarEquals { value, .. } | StepCondition::VarNotEquals { value, .. } => value.clone(),
        _ => String::new(),
    };
    StepDraft {
        id: if step.id.is_empty() {
            new_ulid()
        } else {
            step.id.clone()
        },
        api: step.api.clone(),
        enabled: step.enabled,
        kind: StepConditionKind::from_condition(&step.condition),
        var_name: input(&t!("run.cond_var_placeholder"), initial_var.to_string(), window, cx),
        var_value: input(&t!("run.cond_value_placeholder"), initial_val, window, cx),
    }
}

fn input(
    placeholder: &str,
    default: String,
    window: &mut Window,
    cx: &mut Context<RunPlanEditor>,
) -> Entity<InputState> {
    let ph = placeholder.to_string();
    cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(default))
}

fn method_badge(method: HttpMethod, color_override: Option<gpui_kit::Hsla>, cx: &App) -> AnyElement {
    div()
        .w(rems(3.15))
        .flex_none()
        .text_xs()
        .font_semibold()
        .text_color(color_override.unwrap_or_else(|| method_color(method, cx)))
        .child(method_label(method))
        .into_any_element()
}

fn ellipsis_cell(text: String, color: Option<gpui_kit::Hsla>, small: bool) -> AnyElement {
    let d = div().flex_1().min_w_0().overflow_hidden();
    let d = if small { d.text_xs() } else { d.text_sm() };
    d.when_some(color, |d, c| d.text_color(c))
        .child(crate::views::ellipsis_text(text))
        .into_any_element()
}

fn icon_btn(
    id: String,
    icon: Icons,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    design::compact_icon_button(Button::new(SharedString::from(id)).ghost())
        .disabled(disabled)
        .icon(icon)
        .on_click(on_click)
        .into_any_element()
}

impl Render for RunPlanEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let apis = self.tree_apis(cx);
        let step_count = self.steps.len();
        let current_name = self.name.read(cx).value().trim().to_string();
        let delete_id = self.plan_id.clone();
        let view = cx.entity();

        v_flex()
            .gap_3()
            .child(self.render_header(cx))
            .when(!self.editable, |col| {
                let note = div().px_2p5().py_1p5().rounded_md().bg(muted.opacity(0.1));
                col.child(
                    note.text_xs()
                        .text_color(muted)
                        .child(t!("run.plan_viewer_hint").to_string()),
                )
            })
            .when(self.confirming_delete, |col| {
                let (e_no, e_yes, id) = (cx.entity(), cx.entity(), delete_id.clone());
                col.child(inline_confirm(
                    t!("run.plan_delete_title").to_string(),
                    t!("run.plan_delete_desc", name = current_name).to_string(),
                    None,
                    t!("common.delete").to_string(),
                    move |_, cx| e_no.update(cx, |this, cx| (this.confirming_delete = false, cx.notify()).1),
                    move |_, cx| {
                        let id = id.clone();
                        e_yes.update(cx, |this, cx| {
                            this.confirming_delete = false;
                            if let Some(id) = id {
                                this.workspace.update(cx, |ws, cx| ws.delete_run_plan(&id, cx));
                                cx.emit(RunPlanEditorEvent::Deleted(id));
                            }
                        });
                    },
                    cx,
                ))
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(design::form_input(Input::new(&self.name))))
                    .child(div().flex_1().child(design::form_input(Input::new(&self.description)))),
            )
            .child(render_options_row(
                &self.delay_ms,
                &self.retries,
                self.bail,
                "plan-bail",
                move |_, cx| view.update(cx, |this, cx| (this.bail = !this.bail, cx.notify()).1),
                cx,
            ))
            .when_some(self.error.clone(), |col, err| {
                col.child(div().text_xs().text_color(danger).child(err))
            })
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .child(t!("run.plan_steps", count = step_count).to_string()),
                    )
                    .child(
                        v_flex()
                            .id("plan-steps-list")
                            .max_h(px(210.))
                            .overflow_y_scrollbar()
                            .gap_1p5()
                            .when(step_count == 0, |b| {
                                b.child(
                                    div()
                                        .p_3()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(border)
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t!("run.plan_steps_empty").to_string()),
                                )
                            })
                            .children((0..step_count).map(|idx| self.render_step_row(idx, step_count, &apis, cx))),
                    ),
            )
            .child(self.render_api_picker(&apis, cx))
    }
}
