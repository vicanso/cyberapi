//! A3: a folder's or the project's APIs run one after another, once or once
//! for each row of a data file — pasted, or picked on the desktop — with
//! the `prompt`s they ask for answered first, in the dialog: one dialog
//! over another is not drawn in a page. Each send shows as it ends: its
//! answer, how its assertions held, what it took for the ones after it.
//! Closing the dialog stops the run; a send picked opens its API there.

use super::run_dialog_parts::{data_error, parse_bounded_u32, render_options_row, render_row_body};
use super::run_plan_editor::{RunPlanEditor, RunPlanEditorEvent};
use crate::states::{LoadTargetKind, RunState, RunTarget, WorkspaceState};
use crate::this_build;
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use crate::views::pick::pick;
use cyberapi_core::ItemId;
use cyberapi_core::assertions::tally;
use cyberapi_core::response::format_duration;
use cyberapi_core::run::{self as rules, MAX_DELAY_MS, MAX_RETRIES, RunOptions};
use cyberapi_core::run_plan::RunPlan;
use cyberapi_service::StepResult;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::ScrollBounce;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ListSizingBehavior,
    ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, div, px, rems, uniform_list,
};
use rust_i18n::t;

/// Opens the run of `folder`, or of the whole project.
pub fn open_run_dialog(workspace: Entity<WorkspaceState>, folder: Option<ItemId>, window: &mut Window, cx: &mut App) {
    let title = {
        let workspace = workspace.read(cx);
        let name = match &folder {
            Some(folder) => workspace
                .tree()
                .get(folder)
                .map(|node| node.name().to_string())
                .unwrap_or_default(),
            None => workspace.collection().name.clone(),
        };
        t!("run.title", name = name).to_string()
    };
    let view = cx.new(|cx| RunView::new(workspace, folder, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(design::modal_width(52., 600., 880., window, cx))
            .on_ok(|_, _, _| false)
            .child(crate::views::dialog_body(view.clone()))
            .footer(
                DialogFooter::new().child(
                    Button::new("run-close")
                        .label(t!("common.close").to_string())
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

#[derive(Clone, PartialEq, Eq)]
enum ScopeOption {
    WholeProject,
    Folder(ItemId),
    Plan(String),
    LocalPlan,
}

struct RunView {
    workspace: Entity<WorkspaceState>,
    run: Entity<RunState>,
    data: Entity<EditorState>,
    /// A9: pause between sends (ms), retries per failed send, stop on failure.
    delay_ms: Entity<InputState>,
    retries: Entity<InputState>,
    bail: bool,
    /// D1: a field for each label the run's requests ask for.
    prompts: Vec<(String, Entity<InputState>)>,
    /// Inline scenario editor when creating or editing a `RunPlan`.
    editing_plan: Option<Entity<RunPlanEditor>>,
    plan_sub: Option<Subscription>,
    /// Why the data or options did not read, or a picked file could not be.
    error: Option<String>,
    /// D6: asking whether a run in production should start.
    confirming: bool,
    results_scroll: UniformListScrollHandle,
    _observe: Subscription,
}

impl RunView {
    fn new(
        workspace: Entity<WorkspaceState>,
        folder: Option<ItemId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let run = cx.new(|cx| RunState::new(workspace.clone(), folder, cx));
        let prompts = Self::build_prompts(&workspace, &run, window, cx);
        let data = cx.new(|cx| {
            EditorState::new(window, cx)
                .soft_wrap(false)
                .placeholder(t!("run.data_placeholder").to_string())
        });
        let delay_ms = cx.new(|cx| InputState::new(window, cx).placeholder("0").default_value("0"));
        let retries = cx.new(|cx| InputState::new(window, cx).placeholder("0").default_value("0"));
        let observe = cx.observe(&run, |_, _, cx| cx.notify());
        Self {
            workspace,
            run,
            data,
            delay_ms,
            retries,
            bail: false,
            prompts,
            editing_plan: None,
            plan_sub: None,
            error: None,
            confirming: false,
            results_scroll: UniformListScrollHandle::new(),
            _observe: observe,
        }
    }

    fn build_prompts(
        workspace: &Entity<WorkspaceState>,
        run: &Entity<RunState>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<(String, Entity<InputState>)> {
        let typed = crate::states::typed_prompts(&workspace.read(cx).collection().id, cx);
        run.read(cx)
            .prompts(cx)
            .into_iter()
            .map(|prompt| {
                let start = typed.get(&prompt.label).cloned().or(prompt.start).unwrap_or_default();
                let input = cx.new(|cx| InputState::new(window, cx).default_value(start));
                (prompt.label, input)
            })
            .collect()
    }

    fn select_target(&mut self, target: RunTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.confirming = false;
        self.run.update(cx, |run, cx| run.set_target(target, cx));
        if let Some(plan) = self.run.read(cx).active_plan(cx) {
            let opts = plan.options();
            self.delay_ms
                .update(cx, |input, cx| input.set_value(opts.delay_ms.to_string(), window, cx));
            self.retries
                .update(cx, |input, cx| input.set_value(opts.retries.to_string(), window, cx));
            self.bail = opts.bail;
        }
        self.prompts = Self::build_prompts(&self.workspace, &self.run, window, cx);
        cx.notify();
    }

    fn close_plan_editor(&mut self, cx: &mut Context<Self>) {
        self.editing_plan = None;
        self.plan_sub = None;
        cx.notify();
    }

    fn open_plan_editor(&mut self, existing: Option<RunPlan>, window: &mut Window, cx: &mut Context<Self>) {
        let ws = self.workspace.clone();
        let editor = cx.new(|cx| RunPlanEditor::new(ws, existing.as_ref(), window, cx));
        let sub = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            this.close_plan_editor(cx);
            match event {
                RunPlanEditorEvent::Saved(plan_id) => this.select_target(RunTarget::Plan(plan_id.clone()), window, cx),
                RunPlanEditorEvent::AppliedLocal(plan) => {
                    this.select_target(RunTarget::LocalPlan(plan.clone()), window, cx);
                }
                RunPlanEditorEvent::Deleted(deleted_id) => {
                    if matches!(this.run.read(cx).target(), RunTarget::Plan(id) if id == deleted_id) {
                        this.select_target(RunTarget::WholeProject, window, cx);
                    } else {
                        this.run.update(cx, |run, cx| run.refresh_target(cx));
                    }
                }
                RunPlanEditorEvent::Cancelled => {}
            }
        });
        self.editing_plan = Some(editor);
        self.plan_sub = Some(sub);
        cx.notify();
    }

    fn scope_options(
        target: &RunTarget,
        folders: Vec<(ItemId, String)>,
        plans: &[RunPlan],
    ) -> (ScopeOption, String, Vec<(ScopeOption, String)>) {
        let (selected, label) = match target {
            RunTarget::WholeProject => (ScopeOption::WholeProject, t!("run.whole_project").to_string()),
            RunTarget::Folder(id) => (
                ScopeOption::Folder(id.clone()),
                folders
                    .iter()
                    .find(|(fid, _)| fid == id)
                    .map(|(_, n)| n.clone())
                    .unwrap_or_else(|| t!("run.whole_project").to_string()),
            ),
            RunTarget::Plan(id) => (
                ScopeOption::Plan(id.clone()),
                plans
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| t!("run.plan_prefix", name = p.name).to_string())
                    .unwrap_or_else(|| t!("run.whole_project").to_string()),
            ),
            RunTarget::LocalPlan(plan) => (
                ScopeOption::LocalPlan,
                t!("run.plan_local_prefix", name = plan.name).to_string(),
            ),
        };
        let mut options = vec![(ScopeOption::WholeProject, t!("run.whole_project").to_string())];
        options.extend(plans.iter().map(|p| {
            (
                ScopeOption::Plan(p.id.clone()),
                t!("run.plan_prefix", name = p.name).to_string(),
            )
        }));
        if let RunTarget::LocalPlan(plan) = target {
            options.push((
                ScopeOption::LocalPlan,
                t!("run.plan_local_prefix", name = plan.name).to_string(),
            ));
        }
        options.extend(folders.into_iter().map(|(fid, n)| (ScopeOption::Folder(fid), n)));
        (selected, label, options)
    }

    fn scope_bar(&self, running: bool, cx: &mut Context<Self>) -> AnyElement {
        let ws = self.workspace.read(cx);
        let (editable, folders, plans) = (ws.editable(), ws.folder_paths(), ws.run_plans());
        let run = self.run.read(cx);
        let target = run.target().clone();
        let active_plan = run.active_plan(cx);
        let (selected, label, options) = Self::scope_options(&target, folders, plans);
        let view = cx.entity();
        let edit_label = if editable {
            t!("run.edit_plan")
        } else {
            t!("run.view_plan")
        }
        .to_string();
        let load_plan_target = match &target {
            RunTarget::Plan(id) => Some(LoadTargetKind::Plan(id.clone())),
            RunTarget::LocalPlan(plan) => Some(LoadTargetKind::LocalPlan(plan.clone())),
            _ => None,
        };

        h_flex()
            .flex_wrap()
            .min_w_0()
            .gap_2()
            .items_center()
            .text_sm()
            .child(div().child(t!("run.scope_label").to_string()))
            .child(pick(
                "run-scope-pick",
                label,
                options,
                Some(selected),
                running,
                move |c, w, cx| {
                    view.update(cx, |this, cx| {
                        let next = match c {
                            ScopeOption::WholeProject => RunTarget::WholeProject,
                            ScopeOption::Folder(fid) => RunTarget::Folder(fid),
                            ScopeOption::Plan(pid) => RunTarget::Plan(pid),
                            ScopeOption::LocalPlan => return,
                        };
                        this.select_target(next, w, cx);
                    });
                },
            ))
            .when_some(active_plan, |row, plan| {
                row.child(
                    Button::new("run-edit-plan")
                        .outline()
                        .disabled(running)
                        .icon(Icons::Pencil)
                        .label(edit_label)
                        .on_click(cx.listener(move |this, _, w, cx| this.open_plan_editor(Some(plan.clone()), w, cx))),
                )
            })
            .when(this_build::load_tests(), |row| {
                row.when_some(load_plan_target, |row, plan_target| {
                    row.child(
                        Button::new("run-load-plan")
                            .outline()
                            .disabled(running)
                            .icon(Icons::Gauge)
                            .label(t!("run.load_test_plan").to_string())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                let ws = this.workspace.clone();
                                let fallback_api = ws.read(cx).opened().cloned();
                                w.close_dialog(cx);
                                super::load_dialog::open_load_plan_dialog(ws, plan_target.clone(), fallback_api, w, cx);
                            })),
                    )
                })
            })
            .child(
                Button::new("run-new-plan")
                    .outline()
                    .disabled(running)
                    .icon(Icons::Plus)
                    .label(t!("run.new_plan").to_string())
                    .on_click(cx.listener(|this, _, w, cx| this.open_plan_editor(None, w, cx))),
            )
            .into_any_element()
    }

    fn options(&self, cx: &App) -> Result<RunOptions, String> {
        Ok(RunOptions {
            delay_ms: parse_bounded_u32(&self.delay_ms, MAX_DELAY_MS, cx)?,
            retries: parse_bounded_u32(&self.retries, MAX_RETRIES, cx)?,
            bail: self.bail,
        })
    }

    /// D6: whether starting is asked about first: in production, some of
    /// what runs may change something there.
    fn asks_first(&self, cx: &App) -> bool {
        let workspace = self.workspace.read(cx);
        let apis = &workspace.tree_data().apis;
        self.run.read(cx).planned().iter().any(|planned| {
            apis.iter()
                .find(|api| api.id == planned.api)
                .is_some_and(|api| workspace.asks_before(&api.request, cx))
        })
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if let Err(why) = self.options(cx) {
            self.error = Some(why);
            cx.notify();
            return;
        }
        if self.asks_first(cx) {
            self.confirming = true;
            cx.notify();
            return;
        }
        self.start_unasked(cx);
    }

    fn start_unasked(&mut self, cx: &mut Context<Self>) {
        self.confirming = false;
        let options = match self.options(cx) {
            Ok(options) => options,
            Err(why) => {
                self.error = Some(why);
                cx.notify();
                return;
            }
        };
        let data = self.data.read(cx).value().to_string();
        let prompts = self
            .prompts
            .iter()
            .map(|(label, input)| (label.clone(), input.read(cx).value().to_string()))
            .collect();
        let started = self.run.update(cx, |run, cx| run.start(&data, prompts, options, cx));
        self.error = started.err().map(|error| data_error(&error));
        cx.notify();
    }

    fn export_report(&self, html: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (suite, cases) = self.run.read(cx).report_cases(cx);
        if cases.is_empty() {
            return;
        }
        let stem = if suite.trim().is_empty() {
            "run-report".to_string()
        } else {
            suite.trim().to_string()
        };
        let (name, text) = if html {
            (format!("{stem}-report.html"), rules::html_report(&suite, &cases))
        } else {
            (format!("{stem}-junit.xml"), rules::junit(&suite, &cases))
        };
        let saving = cx.background_spawn(async move { this_build::save_to_downloads(&name, text.as_bytes()) });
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

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = cx.background_spawn(async move { this_build::read_text(&path) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(text) => {
                        this.error = None;
                        this.data.update(cx, |data, cx| data.set_value(text, window, cx));
                    }
                    Err(message) => this.error = Some(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn summary(&self, cx: &App) -> String {
        let run = self.run.read(cx);
        let total = run.planned().len() * run.passes();
        let elapsed = run.elapsed().map(format_duration).unwrap_or_default();
        if run.running() {
            return t!("run.running", done = run.results().len(), total = total, time = elapsed).to_string();
        }
        if run.results().is_empty() {
            let key = if matches!(run.target(), RunTarget::Plan(_) | RunTarget::LocalPlan(_)) {
                "run.planned_plan"
            } else {
                "run.planned"
            };
            return crate::i18n::counted(key, run.planned().len());
        }
        let (held, failed) = run.tally();
        let skipped = run.skipped_count();
        if skipped > 0 {
            t!(
                "run.done_skipped",
                held = held,
                failed = failed,
                skipped = skipped,
                time = elapsed
            )
            .to_string()
        } else {
            t!("run.done", held = held, failed = failed, time = elapsed).to_string()
        }
    }

    /// A step's row: its answer in two lines, then a line of what it noted
    /// — always there, so every row is as tall and the list draws only the
    /// rows in view (PERF-5).
    fn row(&self, index: usize, result: &StepResult, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, success) = (theme.muted_foreground, theme.danger, theme.success);
        let run = self.run.read(cx);
        let planned = run.planned().get(result.step).cloned();
        let name = planned.as_ref().map(|planned| planned.name.clone()).unwrap_or_default();
        let passes = run.passes();
        let running = run.running();
        let pass = (passes > 1).then(|| format!("#{}", result.pass + 1));
        let (mut passed, mut total) = tally(&result.outcomes);
        passed += result.script_tests.iter().filter(|test| test.passed).count();
        total += result.script_tests.len();
        let mut notes: Vec<(String, gpui_kit::Hsla)> = Vec::new();
        if total > 0 {
            let color = if passed == total { success } else { danger };
            notes.push((
                t!("assertions.passed", passed = passed, total = total).to_string(),
                color,
            ));
        }
        if result.attempts > 1 {
            notes.push((t!("run.attempts", count = result.attempts).to_string(), muted));
        }
        if !result.extracted.is_empty() {
            let names: Vec<&str> = result.extracted.iter().map(|(name, _)| name.as_str()).collect();
            notes.push((t!("run.took", names = names.join(", ")).to_string(), muted));
        }
        let body = render_row_body(result, &name, &mut notes, cx);
        let open = result.response.as_ref().ok().map(|r| r.id.clone());
        let (workspace, api, hover, wash) = (
            self.workspace.clone(),
            planned.map(|p| p.api),
            theme.accent,
            crate::views::design::active_wash(cx),
        );
        let notes = if notes.is_empty() {
            vec![div().child("\u{a0}")]
        } else {
            notes
                .into_iter()
                .map(|(text, color)| {
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_color(color)
                        .child(crate::views::ellipsis_text(text))
                })
                .collect()
        };
        h_flex()
            .id(("run-row", index))
            .w_full()
            .px_2()
            .py_1p5()
            .gap_2()
            .items_start()
            .rounded_md()
            .text_sm()
            .when_some(pass, |row, pass| {
                row.child(div().w(rems(2.6)).flex_none().text_color(muted).child(pass))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(body)
                    .child(h_flex().gap_3().text_xs().overflow_hidden().children(notes)),
            )
            .when(!running && open.is_some(), |row| {
                row.hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(wash))
                    .on_click(move |_, window, cx| {
                        if let (Some(api), Some(id)) = (&api, &open) {
                            workspace.update(cx, |workspace, cx| workspace.open_response(api, id, cx));
                            window.close_dialog(cx);
                        }
                    })
            })
            .into_any_element()
    }

    fn render_data_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .child(div().flex_1().text_sm().font_medium().child(t!("run.data").to_string()))
                    .when(this_build::reads_files(), |this| {
                        this.child(
                            Button::new("run-pick")
                                .outline()
                                .label(t!("import.choose_file").to_string())
                                .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(96.))
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .child(Editor::new(&self.data).w_full().h_full().bordered(false)),
            )
            .child(div().text_xs().text_color(muted).child(t!("run.data_hint").to_string()))
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_xs().text_color(danger).child(error))
            })
            .into_any_element()
    }

    fn render_action_section(&self, running: bool, empty: bool, count: usize, cx: &mut Context<Self>) -> AnyElement {
        if self.confirming {
            let env = self
                .workspace
                .read(cx)
                .current_environment()
                .map(|e| e.name.clone())
                .unwrap_or_default();
            let (keep, go) = (cx.entity().downgrade(), cx.entity().downgrade());
            return inline_confirm(
                t!("production.title").to_string(),
                t!("production.run_ask", environment = env).to_string(),
                None,
                t!("run.start").to_string(),
                move |_, cx| {
                    let _ = keep.update(cx, |this, cx| (this.confirming = false, cx.notify()).1);
                },
                move |_, cx| {
                    let _ = go.update(cx, |this, cx| this.start_unasked(cx));
                },
                cx,
            )
            .into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let summary = self.summary(cx);
        let action = if running {
            Button::new("run-stop")
                .outline()
                .label(t!("run.stop").to_string())
                .on_click(cx.listener(|this, _, _, cx| this.run.update(cx, |run, cx| run.stop(cx))))
        } else {
            Button::new("run-start")
                .primary()
                .icon(gpui_kit::assets::IconName::Play)
                .label(t!("run.start").to_string())
                .disabled(empty)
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
                    .gap_3()
                    .items_center()
                    .child(action)
                    .child(
                        div()
                            .min_w_0()
                            .text_sm()
                            .text_color(muted)
                            .font_features(crate::views::design::tabular_nums())
                            .child(summary),
                    ),
            )
            .when(!running && count > 0, |row| {
                let open_rec = outline_btn(
                    "run-open-records",
                    "run_records.open",
                    None,
                    cx.listener(|this, _, window, cx| {
                        let (id, ws) = (
                            this.run.read(cx).saved_record_id().map(str::to_string),
                            this.workspace.clone(),
                        );
                        window.close_dialog(cx);
                        super::run_records_dialog::open_run_records_dialog(ws, id, None, window, cx);
                    }),
                );
                let junit = outline_btn(
                    "run-export-junit",
                    "run.export_junit",
                    None,
                    cx.listener(|this, _, w, cx| this.export_report(false, w, cx)),
                );
                let html = outline_btn(
                    "run-export-html",
                    "run.export_html",
                    None,
                    cx.listener(|this, _, w, cx| this.export_report(true, w, cx)),
                );
                row.child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(open_rec)
                        .child(junit)
                        .child(html),
                )
            })
            .into_any_element()
    }
}

fn outline_btn(
    id: &'static str,
    label_key: &str,
    icon: Option<Icons>,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let mut b = Button::new(id)
        .outline()
        .label(t!(label_key).to_string())
        .on_click(on_click);
    if let Some(icon) = icon {
        b = b.icon(icon);
    }
    b.into_any_element()
}

impl Render for RunView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(editor) = &self.editing_plan {
            return editor.clone().into_any_element();
        }
        let border = design::subtle_hairline(cx);
        let running = self.run.read(cx).running();
        let empty = self.run.read(cx).planned().is_empty();
        let count = self.run.read(cx).results().len();
        let prompts = self.prompts.iter().map(|(label, input)| {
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
                .child(div().flex_1().child(design::form_input(Input::new(input))))
        });
        let has_prompts = !self.prompts.is_empty();
        let view = cx.entity();

        v_flex()
            .gap_3()
            .child(self.scope_bar(running, cx))
            .child(self.render_data_section(cx))
            .child(render_options_row(
                &self.delay_ms,
                &self.retries,
                self.bail,
                "run-bail",
                move |_, cx| view.update(cx, |this, cx| (this.bail = !this.bail, cx.notify()).1),
                cx,
            ))
            .when(has_prompts, |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(div().text_sm().child(t!("editor.prompt_title").to_string()))
                        .children(prompts),
                )
            })
            .child(self.render_action_section(running, empty, count, cx))
            .when(count > 0, |this| {
                let list = uniform_list(
                    "run-results",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let run = this.run.read(cx);
                        let results = run.results().get(range.clone()).unwrap_or_default();
                        results
                            .iter()
                            .zip(range)
                            .map(|(result, index)| this.row(index, result, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.results_scroll)
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .max_h(rems(25.7));
                this.child(
                    div()
                        .relative()
                        .overflow_hidden()
                        .border_t_1()
                        .border_color(border)
                        .pt_1()
                        .child(ScrollBounce::new("run-results-bounce", &self.results_scroll, list))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(Scrollbar::vertical(&self.results_scroll)),
                        ),
                )
            })
            .into_any_element()
    }
}
