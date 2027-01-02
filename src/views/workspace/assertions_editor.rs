//! An API's assertions (A1): one a row — what of the answer, the header or
//! path when it names one, how it compares, and with what — each marked
//! with how the response the panel shows holds up to it. Under them, what a
//! run takes from the answer for the requests after it (A2): a name, what
//! of the answer, and what it would take from the response shown.
//!
//! A6: a schema is no one line: its row opens it in a dialog's editor.

use super::scripts_editor::scope_label;
use crate::states::{ApiState, AppStore, WorkspaceState};
use crate::views::design;
use crate::views::name_dialog::ok_button;
use crate::views::settings::Choice;
use cyberapi_core::assertions::{Assertion, Checked, Extraction, Op, Problem, Subject, TYPES};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, IndexPath, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;

const STACK_ALL_REMS: f32 = 28.0;
const STACK_DUAL_REMS: f32 = 38.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AssertionLayout {
    stack_all: bool,
    stack_dual: bool,
}

fn assertion_layout_for(width_rems: f32) -> AssertionLayout {
    AssertionLayout {
        stack_all: width_rems < STACK_ALL_REMS,
        stack_dual: width_rems < STACK_DUAL_REMS,
    }
}

type Choices = Entity<SelectState<Vec<Choice>>>;

/// A6: where a new schema starts.
const SCHEMA_EXAMPLE: &str = "{\n    \"type\": \"object\",\n    \"required\": [\"id\"],\n    \"properties\": {\n        \"id\": { \"type\": \"integer\" }\n    }\n}\n";

pub(super) fn subject_label(subject: Subject) -> String {
    match subject {
        Subject::Status => t!("assertions.status"),
        Subject::Header => t!("assertions.header"),
        Subject::Json => t!("assertions.json"),
        Subject::Body => t!("assertions.body"),
        Subject::Latency => t!("assertions.latency"),
        Subject::Size => t!("assertions.size"),
        Subject::Schema => t!("assertions.schema"),
        Subject::Snapshot => t!("assertions.snapshot"),
    }
    .to_string()
}

pub(super) fn op_label(op: Op) -> String {
    match op {
        Op::Equals => t!("assertions.equals"),
        Op::NotEquals => t!("assertions.not_equals"),
        Op::Contains => t!("assertions.contains"),
        Op::NotContains => t!("assertions.not_contains"),
        Op::Matches => t!("assertions.matches"),
        Op::Exists => t!("assertions.exists"),
        Op::NotExists => t!("assertions.not_exists"),
        Op::Less => t!("assertions.less"),
        Op::Greater => t!("assertions.greater"),
        Op::IsType => t!("assertions.is_type"),
        Op::Conforms => t!("assertions.conforms"),
    }
    .to_string()
}

/// Why a check could not be made, said.
pub(super) fn problem_text(problem: &Problem) -> String {
    match problem {
        Problem::NoResponse => t!("assertions.no_response").to_string(),
        Problem::NotJson => t!("assertions.not_json").to_string(),
        Problem::Path(why) => t!("assertions.bad_path", why = why).to_string(),
        Problem::Pattern(why) => t!("assertions.bad_pattern", why = why).to_string(),
        Problem::NotANumber => t!("assertions.not_a_number").to_string(),
        Problem::UnknownType => t!("assertions.unknown_type", types = TYPES.join(", ")).to_string(),
        Problem::NoTarget => t!("assertions.no_target").to_string(),
        Problem::Schema(why) => t!("assertions.bad_schema", why = why).to_string(),
        Problem::NoExample => t!("assertions.no_example").to_string(),
    }
}

/// What was there, said: the value, or that nothing was.
pub(super) fn actual_text(checked: &Checked) -> String {
    match &checked.actual {
        Some(actual) => t!("assertions.actual", value = actual).to_string(),
        None => t!("assertions.absent").to_string(),
    }
}

fn target_placeholder(subject: Subject) -> String {
    match subject {
        Subject::Header => "Content-Type".into(),
        Subject::Snapshot => t!("assertions.example_name").into(),
        _ => "$.data.id".into(),
    }
}

fn expected_placeholder(subject: Subject, op: Op) -> String {
    match op {
        Op::Matches => "^ok$".into(),
        Op::IsType => TYPES.join(" / "),
        Op::Less | Op::Greater if subject == Subject::Latency => "500".into(),
        _ if subject == Subject::Status => "200".into(),
        _ if subject == Subject::Snapshot => "$.id, $.createdAt".into(),
        _ => t!("assertions.value").to_string(),
    }
}

struct Row {
    /// Stays with the row as others come and go.
    id: usize,
    enabled: bool,
    subject: Subject,
    op: Op,
    subjects: Choices,
    ops: Choices,
    target: Entity<InputState>,
    expected: Entity<InputState>,
    /// A6: the schema's text, edited in a dialog.
    schema: String,
    /// A6: an import's, until the reader edits it.
    imported: bool,
    _subscriptions: Vec<Subscription>,
    /// The comparison list's, made again with it when the subject changes.
    _ops: Subscription,
}

/// A2: an extraction's row.
struct Take {
    id: usize,
    enabled: bool,
    subject: Subject,
    subjects: Choices,
    name: Entity<InputState>,
    target: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

pub struct AssertionsEditor {
    workspace: Entity<WorkspaceState>,
    api: Entity<ApiState>,
    rows: Vec<Row>,
    takes: Vec<Take>,
    next: usize,
    width_px: Option<f32>,
    _subscriptions: Vec<Subscription>,
}

impl AssertionsEditor {
    pub fn new(
        workspace: Entity<WorkspaceState>,
        api: Entity<ApiState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let assertions = api.read(cx).request().assertions.clone();
        let extractions = api.read(cx).request().extractions.clone();
        // A new response, or assertions changed outside (F11: Docs response
        // schema): keep rows in step and redraw marks.
        let subscriptions = vec![cx.observe_in(&api, window, |this, api, window, cx| {
            let latest = api.read(cx).request().assertions.clone();
            if this.assertions(cx) != latest {
                this.rows.clear();
                for assertion in &latest {
                    this.push_row(assertion, window, cx);
                }
            }
            let latest_takes = api.read(cx).request().extractions.clone();
            if this.extractions(cx) != latest_takes {
                this.takes.clear();
                for extraction in &latest_takes {
                    this.push_take(extraction, window, cx);
                }
            }
            cx.notify();
        })];
        let mut editor = Self {
            workspace,
            api,
            rows: Vec::new(),
            takes: Vec::new(),
            next: 0,
            width_px: None,
            _subscriptions: subscriptions,
        };
        for assertion in &assertions {
            editor.push_row(assertion, window, cx);
        }
        for extraction in &extractions {
            editor.push_take(extraction, window, cx);
        }
        editor
    }

    fn push_take(&mut self, extraction: &Extraction, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next;
        self.next += 1;
        let subject_index = Subject::EXTRACTED
            .iter()
            .position(|each| *each == extraction.subject)
            .unwrap_or(0);
        let subjects = Self::choices(
            Subject::EXTRACTED
                .iter()
                .map(|subject| subject_label(*subject))
                .collect(),
            subject_index,
            window,
            cx,
        );
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("token")
                .default_value(extraction.name.clone())
        });
        let target = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(target_placeholder(extraction.subject))
                .default_value(extraction.target.clone())
        });
        let changed = |this: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                this.write_takes(cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(
                &subjects,
                window,
                move |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                    if let SelectEvent::Confirm(Some(index)) = event
                        && let Some(subject) = Subject::EXTRACTED.get(*index)
                        && let Some(take) = this.takes.iter_mut().find(|take| take.id == id)
                    {
                        take.subject = *subject;
                        take.target.update(cx, |input, cx| {
                            input.set_placeholder(target_placeholder(*subject), window, cx)
                        });
                        this.write_takes(cx);
                    }
                },
            ),
            cx.subscribe(&name, changed),
            cx.subscribe(&target, changed),
        ];
        self.takes.push(Take {
            id,
            enabled: extraction.enabled,
            subject: extraction.subject,
            subjects,
            name,
            target,
            _subscriptions: subscriptions,
        });
    }

    /// The extractions, as the API keeps them.
    fn extractions(&self, cx: &App) -> Vec<Extraction> {
        self.takes.iter().map(|take| Self::extraction(take, cx)).collect()
    }

    fn extraction(take: &Take, cx: &App) -> Extraction {
        Extraction {
            enabled: take.enabled,
            name: take.name.read(cx).value().trim().to_string(),
            subject: take.subject,
            target: if take.subject.has_target() {
                take.target.read(cx).value().trim().to_string()
            } else {
                String::new()
            },
        }
    }

    fn write_takes(&mut self, cx: &mut Context<Self>) {
        let extractions = self.extractions(cx);
        self.api.update(cx, |api, cx| api.set_extractions(extractions, cx));
        cx.notify();
    }

    /// What the row would take from the response shown, said.
    fn taken(&self, take: &Take, cx: &App) -> Option<(String, bool)> {
        let extraction = Self::extraction(take, cx);
        if !extraction.enabled || (extraction.subject.has_target() && extraction.target.is_empty()) {
            return None;
        }
        match self.api.read(cx).taken(&extraction)? {
            Ok(Some(value)) => Some((t!("assertions.taken", value = value).to_string(), true)),
            Ok(None) => Some((t!("assertions.absent").to_string(), false)),
            Err(problem) => Some((problem_text(&problem), false)),
        }
    }

    fn render_takes(&self, layout: AssertionLayout, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, warning) = (theme.border, theme.muted_foreground, theme.warning);
        let rows: Vec<AnyElement> = self
            .takes
            .iter()
            .map(|take| {
                let id = take.id;
                let taken = self.taken(take, cx);
                let has_target = take.subject.has_target();
                let stacked = layout.stack_all && has_target;
                let checkbox = Checkbox::new(("extraction-enabled", id))
                    .checked(take.enabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(take) = this.takes.iter_mut().find(|take| take.id == id) {
                            take.enabled = !take.enabled;
                        }
                        this.write_takes(cx);
                    }));
                let remove = design::compact_icon_button(Button::new(("extraction-remove", id)).ghost())
                    .icon(IconName::Close)
                    .tooltip(SharedString::from(t!("common.delete").to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.takes.retain(|take| take.id != id);
                        this.write_takes(cx);
                    }));
                let line1 = h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(checkbox)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .when(!take.enabled, |this| this.opacity(0.45))
                            .child(
                                div()
                                    .when(stacked, |el| el.flex_1().min_w_0())
                                    .when(!stacked, |el| el.w(rems(9.25)).flex_none())
                                    .child(design::compact_input(Input::new(&take.name))),
                            )
                            .child(
                                div()
                                    .w(if stacked { rems(7.5) } else { rems(8.5) })
                                    .flex_none()
                                    .child(design::compact_select(Select::new(&take.subjects))),
                            )
                            .when(!stacked && has_target, |this| {
                                this.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(design::compact_input(Input::new(&take.target))),
                                )
                            })
                            .when(!has_target, |this| this.child(div().flex_1())),
                    )
                    .child(remove);
                v_flex()
                    .id(("extraction", id))
                    .py_1()
                    .gap_0p5()
                    .border_t_1()
                    .border_color(border)
                    .child(line1)
                    .when(stacked, |this| {
                        this.child(
                            div()
                                .pl_6()
                                .when(!take.enabled, |el| el.opacity(0.45))
                                .child(design::compact_input(Input::new(&take.target))),
                        )
                    })
                    .when_some(taken, |this, (text, found)| {
                        this.child(
                            div()
                                .pl_7()
                                .text_xs()
                                .overflow_hidden()
                                .text_color(if found { muted } else { warning })
                                .child(crate::views::ellipsis_text(text)),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        v_flex()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(t!("assertions.extract").to_string()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("assertions.extract_hint").to_string()),
            )
            .when(!empty, |this| {
                this.child(v_flex().border_b_1().border_color(border).children(rows))
            })
            .child(
                h_flex().child(
                    design::compact_button(Button::new("extraction-add").ghost())
                        .icon(IconName::Plus)
                        .label(t!("assertions.add_extract").to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.push_take(&Extraction::default(), window, cx);
                            this.write_takes(cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn choices(labels: Vec<String>, chosen: usize, window: &mut Window, cx: &mut Context<Self>) -> Choices {
        let items = labels
            .into_iter()
            .enumerate()
            .map(|(index, label)| Choice {
                label: label.into(),
                index,
            })
            .collect();
        cx.new(|cx| SelectState::new(items, Some(IndexPath::new(chosen)), window, cx))
    }

    fn op_choices(
        id: usize,
        subject: Subject,
        op: Op,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Choices, Subscription) {
        let ops = subject.ops();
        let chosen = ops.iter().position(|each| *each == op).unwrap_or(0);
        let state = Self::choices(ops.iter().map(|op| op_label(*op)).collect(), chosen, window, cx);
        let subscription = cx.subscribe_in(
            &state,
            window,
            move |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                if let SelectEvent::Confirm(Some(index)) = event {
                    this.set_op(id, *index, window, cx);
                }
            },
        );
        (state, subscription)
    }

    fn push_row(&mut self, assertion: &Assertion, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next;
        self.next += 1;
        let subject_index = Subject::ALL
            .iter()
            .position(|each| *each == assertion.subject)
            .unwrap_or(0);
        let subjects = Self::choices(
            Subject::ALL.iter().map(|subject| subject_label(*subject)).collect(),
            subject_index,
            window,
            cx,
        );
        let (ops, ops_subscription) = Self::op_choices(id, assertion.subject, assertion.op, window, cx);
        let target = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(target_placeholder(assertion.subject))
                .default_value(assertion.target.clone())
        });
        let schema = assertion.subject == Subject::Schema;
        let expected = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(expected_placeholder(assertion.subject, assertion.op))
                .default_value(if schema {
                    String::new()
                } else {
                    assertion.expected.clone()
                })
        });
        let changed = |this: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                this.write(cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(
                &subjects,
                window,
                move |this, _, event: &SelectEvent<Vec<Choice>>, window, cx| {
                    if let SelectEvent::Confirm(Some(index)) = event
                        && let Some(subject) = Subject::ALL.get(*index)
                    {
                        this.set_subject(id, *subject, window, cx);
                    }
                },
            ),
            cx.subscribe(&target, changed),
            cx.subscribe(&expected, changed),
        ];
        self.rows.push(Row {
            id,
            enabled: assertion.enabled,
            subject: assertion.subject,
            op: assertion.op,
            subjects,
            ops,
            target,
            expected,
            schema: if schema {
                assertion.expected.clone()
            } else {
                String::new()
            },
            imported: assertion.imported,
            _subscriptions: subscriptions,
            _ops: ops_subscription,
        });
    }

    /// A6: the row's schema in a dialog's editor; Save keeps it. An
    /// import's becomes the reader's own once changed.
    fn edit_schema(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter().find(|row| row.id == id) else {
            return;
        };
        let imported = row.imported;
        let text = match row.schema.trim() {
            "" => SCHEMA_EXAMPLE.to_string(),
            _ => row.schema.clone(),
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(false)
                .tab_size(crate::views::json_tab())
                .default_value(text.clone())
        });
        let this = cx.entity().downgrade();
        let workspace = self.api.read(cx).workspace().clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let save = {
                let (editor, this, before) = (editor.clone(), this.clone(), text.clone());
                move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                    let written = editor.read(cx).value().to_string();
                    let _ = this.update(cx, |this, cx| {
                        if let Some(row) = this.rows.iter_mut().find(|row| row.id == id) {
                            if written != before {
                                row.imported = false;
                            }
                            row.schema = written;
                        }
                        this.write(cx);
                    });
                    true
                }
            };
            let muted = cx.theme().muted_foreground;
            let editor_for_ref = editor.clone();
            let ws_for_ref = workspace.clone();
            crate::views::design::standard_dialog(dialog, cx)
                .title(t!("assertions.schema_title").to_string())
                .w(design::modal_width(45.5, 520., 820., window, cx))
                .child(crate::views::dialog_body(
                    v_flex()
                        .gap_2()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t!("assertions.schema_hint").to_string()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .child(super::schemas_dialog::reference_shared_schema_button(
                                            "assertion-schema-ref",
                                            editor_for_ref,
                                            ws_for_ref,
                                        )),
                                ),
                        )
                        .when(imported, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("assertions.schema_imported").to_string()),
                            )
                        })
                        .child(
                            div()
                                .h(px(360.))
                                .border_1()
                                .border_color(cx.theme().border)
                                .rounded_md()
                                .child(Editor::new(&editor).h_full().bordered(false)),
                        ),
                ))
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                        .child(ok_button("assertion-schema-save", t!("common.save").to_string(), save)),
                )
                // Enter is the editor's.
                .on_ok(|_, _, _| false)
        });
    }

    /// The comparisons follow the subject: the one picked stays when the
    /// new subject has it.
    fn set_subject(&mut self, id: usize, subject: Subject, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter().find(|row| row.id == id) else {
            return;
        };
        if row.subject == subject {
            return;
        }
        let op = if subject.ops().contains(&row.op) {
            row.op
        } else {
            subject.ops()[0]
        };
        let (ops, subscription) = Self::op_choices(id, subject, op, window, cx);
        let Some(row) = self.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        row.subject = subject;
        row.op = op;
        row.ops = ops;
        row._ops = subscription;
        // Changed, it is the reader's: an update from the import's source
        // does not take it away (BUG-11).
        row.imported = false;
        row.target.update(cx, |input, cx| {
            input.set_placeholder(target_placeholder(subject), window, cx)
        });
        row.expected.update(cx, |input, cx| {
            input.set_placeholder(expected_placeholder(subject, op), window, cx)
        });
        self.write(cx);
    }

    fn set_op(&mut self, id: usize, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        let Some(op) = row.subject.ops().get(index).copied() else {
            return;
        };
        if row.op != op {
            row.imported = false;
        }
        row.op = op;
        let subject = row.subject;
        row.expected.update(cx, |input, cx| {
            input.set_placeholder(expected_placeholder(subject, op), window, cx)
        });
        self.write(cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // #80: pre-fill with the shown response's status code (or 200) so a
        // newly added status assertion immediately evaluates instead of
        // showing only a placeholder.
        let status = self
            .api
            .read(cx)
            .shown_response()
            .and_then(|response| response.status)
            .unwrap_or(200);
        self.push_row(
            &Assertion {
                expected: status.to_string(),
                ..Default::default()
            },
            window,
            cx,
        );
        self.write(cx);
    }

    fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        self.rows.retain(|row| row.id != id);
        self.write(cx);
    }

    fn toggle(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            row.enabled = !row.enabled;
            // Turned off or on by the reader, theirs to keep so (BUG-11).
            row.imported = false;
        }
        self.write(cx);
    }

    /// The rows, as the API keeps them.
    fn assertions(&self, cx: &App) -> Vec<Assertion> {
        self.rows
            .iter()
            .map(|row| Assertion {
                enabled: row.enabled,
                subject: row.subject,
                target: if row.subject.has_target() {
                    row.target.read(cx).value().trim().to_string()
                } else {
                    String::new()
                },
                op: row.op,
                expected: if row.subject == Subject::Schema {
                    row.schema.clone()
                } else if row.op.takes_value() {
                    row.expected.read(cx).value().to_string()
                } else {
                    String::new()
                },
                imported: row.imported,
            })
            .collect()
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        let assertions = self.assertions(cx);
        self.api.update(cx, |api, cx| api.set_assertions(assertions, cx));
        cx.notify();
    }

    /// How the row's assertion fared: nothing with no response, for a row
    /// turned off, or one whose value is not written yet.
    fn outcome(&self, index: usize, row: &Row, cx: &App) -> Option<Result<Checked, Problem>> {
        let expected = match row.subject {
            Subject::Schema => row.schema.trim().is_empty(),
            // A11: the paths it ignores may be empty; it has to name an example.
            Subject::Snapshot => row.target.read(cx).value().trim().is_empty(),
            _ => row.op.takes_value() && row.expected.read(cx).value().trim().is_empty(),
        };
        if expected {
            return None;
        }
        let checks = self.api.read(cx).checks(cx)?;
        checks
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, outcome)| outcome.clone())
    }

    /// The row's mark: held, failed, or could not be checked; what was
    /// there, or why, on hover.
    fn mark(index: usize, outcome: &Result<Checked, Problem>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (icon, color, tip) = match outcome {
            Ok(checked) if checked.passed => (IconName::CircleCheck, theme.green, actual_text(checked)),
            Ok(checked) => (IconName::CircleX, theme.danger, actual_text(checked)),
            Err(problem) => (IconName::TriangleAlert, theme.warning, problem_text(problem)),
        };
        div()
            .id(("assertion-mark", index))
            .flex_none()
            .child(Icon::new(icon).small().text_color(color))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .into_any_element()
    }

    fn render_schema_controls(
        &self,
        id: usize,
        row: &Row,
        muted: gpui_kit::Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = if row.schema.trim().is_empty() {
            t!("assertions.schema_write")
        } else {
            t!("assertions.schema_edit")
        };
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_1p5()
            .items_center()
            .child(
                design::compact_button(Button::new(("assertion-schema", id)).outline())
                    .label(label.to_string())
                    .on_click(cx.listener(move |this, _, window, cx| this.edit_schema(id, window, cx))),
            )
            .when(row.imported, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("assertions.from_import").to_string()),
                )
            })
            .into_any_element()
    }

    fn render_assertion_fields(
        &self,
        row: &Row,
        layout: AssertionLayout,
        muted: gpui_kit::Hsla,
        cx: &mut Context<Self>,
    ) -> (gpui_kit::Div, Option<gpui_kit::Div>) {
        let id = row.id;
        let has_target = row.subject.has_target();
        let has_op = row.subject != Subject::Snapshot;
        let is_schema = row.subject == Subject::Schema;
        let takes_expected = row.subject == Subject::Snapshot || (!is_schema && row.op.takes_value());
        let stack_all = layout.stack_all && (has_target || is_schema || takes_expected);
        let stack_dual =
            !layout.stack_all && layout.stack_dual && has_target && has_op && (takes_expected || is_schema);

        if stack_all {
            let f1 = h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .when(!row.enabled, |el| el.opacity(0.45))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(design::compact_select(Select::new(&row.subjects))),
                )
                .when(has_op, |el| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(design::compact_select(Select::new(&row.ops))),
                    )
                });
            let f2 = h_flex()
                .pl_6()
                .gap_1p5()
                .items_center()
                .when(!row.enabled, |el| el.opacity(0.45))
                .when(has_target, |el| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(design::compact_input(Input::new(&row.target))),
                    )
                })
                .when(is_schema, |el| {
                    el.child(self.render_schema_controls(id, row, muted, cx))
                })
                .when(takes_expected, |el| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(design::compact_input(Input::new(&row.expected))),
                    )
                });
            return (f1, Some(f2));
        }

        if stack_dual {
            let f1 = h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .when(!row.enabled, |el| el.opacity(0.45))
                .child(
                    div()
                        .w(rems(8.5))
                        .flex_none()
                        .child(design::compact_select(Select::new(&row.subjects))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(design::compact_input(Input::new(&row.target))),
                );
            let second_right = if is_schema {
                self.render_schema_controls(id, row, muted, cx)
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(design::compact_input(Input::new(&row.expected)))
                    .into_any_element()
            };
            let f2 = h_flex()
                .pl_6()
                .pr(rems(2.75))
                .gap_1p5()
                .items_center()
                .when(!row.enabled, |el| el.opacity(0.45))
                .child(
                    div()
                        .w(rems(8.5))
                        .flex_none()
                        .child(design::compact_select(Select::new(&row.ops))),
                )
                .child(second_right);
            return (f1, Some(f2));
        }

        let f1 = h_flex()
            .flex_1()
            .min_w_0()
            .gap_1p5()
            .when(!row.enabled, |el| el.opacity(0.45))
            .child(
                div()
                    .w(rems(8.5))
                    .flex_none()
                    .child(design::compact_select(Select::new(&row.subjects))),
            )
            .when(has_target, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(design::compact_input(Input::new(&row.target))),
                )
            })
            .when(has_op, |el| {
                el.child(
                    div()
                        .w(rems(7.85))
                        .flex_none()
                        .child(design::compact_select(Select::new(&row.ops))),
                )
            })
            .when(is_schema, |el| {
                el.child(self.render_schema_controls(id, row, muted, cx))
            })
            .when(takes_expected, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(design::compact_input(Input::new(&row.expected))),
                )
            })
            .when(!has_target && !takes_expected, |el| el.child(div().flex_1()));
        (f1, None)
    }

    fn render_assertion_row(
        &self,
        index: usize,
        row: &Row,
        layout: AssertionLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, danger, warning) = (theme.border, theme.muted_foreground, theme.danger, theme.warning);
        let id = row.id;
        let outcome = self.outcome(index, row, cx);
        let said = match &outcome {
            Some(Ok(checked)) if !checked.passed => Some((actual_text(checked), danger)),
            Some(Err(problem)) => Some((problem_text(problem), warning)),
            _ => None,
        };
        let checkbox = Checkbox::new(("assertion-enabled", id))
            .checked(row.enabled)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(id, cx)));
        let mark_slot = div()
            .w(px(16.))
            .flex_none()
            .children(outcome.as_ref().map(|outcome| Self::mark(index, outcome, cx)));
        let remove = design::compact_icon_button(Button::new(("assertion-remove", id)).ghost())
            .icon(IconName::Close)
            .tooltip(SharedString::from(t!("common.delete").to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx)));
        let (line1_fields, line2) = self.render_assertion_fields(row, layout, muted, cx);

        v_flex()
            .id(("assertion", id))
            .py_1()
            .gap_1()
            .border_t_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(checkbox)
                    .child(line1_fields)
                    .child(mark_slot)
                    .child(remove),
            )
            .children(line2)
            .when_some(said, |this, (text, color)| {
                this.child(div().pl_7().text_xs().text_color(color).child(text))
            })
            .into_any_element()
    }
}

impl Render for AssertionsEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, green, danger) = (theme.border, theme.muted_foreground, theme.green, theme.danger);
        let rem = f32::from(window.rem_size()).max(1.0);
        let layout = assertion_layout_for(self.width_px.map_or(36.0, |w| w / rem));
        let editor_entity = cx.entity().downgrade();
        let width_probe = gpui_kit::canvas(
            move |bounds, window, cx| {
                let width_px = f32::from(bounds.size.width);
                if width_px <= 0.0 {
                    return;
                }
                let rem = f32::from(window.rem_size()).max(1.0);
                let _ = editor_entity.update(cx, |this, cx| {
                    let prev_layout = this.width_px.map(|w| assertion_layout_for(w / rem));
                    let next_layout = assertion_layout_for(width_px / rem);
                    if this.width_px.is_none_or(|prev| (prev - width_px).abs() > 0.5) {
                        this.width_px = Some(width_px);
                        if prev_layout != Some(next_layout) {
                            cx.notify();
                        }
                    }
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h_0();
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| self.render_assertion_row(index, row, layout, cx))
            .collect();
        let empty = rows.is_empty();
        let script_tests = self.api.read(cx).script_tests().to_vec();
        let script_rows = (!script_tests.is_empty()).then(|| {
            let items = script_tests.into_iter().enumerate().map(|(index, test)| {
                let (icon, color) = if test.passed {
                    (IconName::CircleCheck, green)
                } else {
                    (IconName::CircleX, danger)
                };
                v_flex()
                    .id(("script-test-row", index))
                    .py_1()
                    .gap_0p5()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .child(Icon::new(icon).small().text_color(color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(crate::views::ellipsis_text(test.name)),
                            )
                            .child(div().flex_none().text_color(muted).child(scope_label(&test.scope))),
                    )
                    .when_some(test.error, |row, why| {
                        row.child(div().pl_6().text_xs().text_color(danger).child(why))
                    })
            });
            v_flex()
                .pt_2()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(muted)
                        .child(t!("assertions.script_tests_title").to_string()),
                )
                .child(v_flex().border_b_1().border_color(border).children(items))
                .into_any_element()
        });
        let can_ai_assert = self.api.read(cx).editable()
            && self.api.read(cx).shown_response().is_some()
            && AppStore::global(cx)
                .ai_route_for(Some(&self.workspace.read(cx).collection().id), cx)
                .is_some();
        v_flex()
            .id("request-assertions")
            .size_full()
            .overflow_y_scrollbar()
            .px_3()
            .py_2()
            .gap_2()
            .child(width_probe)
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("assertions.hint").to_string()),
            )
            .when(!empty, |this| {
                this.child(v_flex().border_b_1().border_color(border).children(rows))
            })
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        design::compact_button(Button::new("assertion-add").ghost())
                            .icon(IconName::Plus)
                            .label(t!("assertions.add").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    )
                    .when(can_ai_assert, |row| {
                        row.child(
                            design::compact_button(Button::new("assertion-ai-generate").ghost())
                                .icon(gpui_kit::assets::IconName::WandSparkles)
                                .label(t!("ai.generate_assertions").to_string())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(response) = this.api.read(cx).shown_response().cloned() {
                                        super::ai_actions::open_generate_assertions(
                                            this.workspace.clone(),
                                            this.api.clone(),
                                            response,
                                            window,
                                            cx,
                                        );
                                    }
                                })),
                        )
                    }),
            )
            .children(script_rows)
            .child(self.render_takes(layout, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assertion_layout_thresholds_cover_narrow_medium_and_wide() {
        assert_eq!(
            assertion_layout_for(17.5),
            AssertionLayout {
                stack_all: true,
                stack_dual: true,
            }
        );
        assert_eq!(
            assertion_layout_for(32.0),
            AssertionLayout {
                stack_all: false,
                stack_dual: true,
            }
        );
        assert_eq!(
            assertion_layout_for(40.0),
            AssertionLayout {
                stack_all: false,
                stack_dual: false,
            }
        );
    }
}
