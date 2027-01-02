//! A project's variables of one category, in a dialog (M8), a layer at a
//! time (#61): the shared ones, or a named environment's, which stand in
//! for the shared ones of the same name. The environments are made,
//! renamed and deleted here, in the dialog itself (a dialog over a dialog
//! does not show in the page).

use crate::i18n;
use crate::states::{Load, VariablesEvent, VariablesState, WorkspaceState};
use crate::views::design;
use crate::views::env_color::{color_picker, env_dot};
use crate::views::inline_confirm::inline_confirm;
use cyberapi_core::environments::EnvironmentColor;
use cyberapi_core::model::{Variable, VariableCategory};
use cyberapi_core::{EnvironmentId, VariableId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;
use std::collections::HashMap;

/// The title and what the category is for.
fn describe(category: VariableCategory) -> (String, String) {
    match category {
        VariableCategory::Environment => (t!("variables.env_title").into(), t!("variables.env_hint").into()),
        VariableCategory::Custom => (t!("variables.custom_title").into(), t!("variables.custom_hint").into()),
        VariableCategory::GlobalRequestHeader => (
            t!("variables.headers_title").into(),
            t!("variables.headers_hint").into(),
        ),
    }
}

pub fn open_variables_dialog(
    workspace: &Entity<WorkspaceState>,
    category: VariableCategory,
    window: &mut Window,
    cx: &mut App,
) {
    let (storage, collection, editable, layer) = {
        let workspace = workspace.read(cx);
        (
            workspace.storage().clone(),
            workspace.collection().id.clone(),
            workspace.editable(),
            // The reader's environment's layer first (#61).
            workspace
                .current_environment()
                .map(|environment| environment.id.clone()),
        )
    };
    let weak = workspace.downgrade();
    let state = cx.new(|cx| VariablesState::new(storage, weak, collection, category, layer, cx));
    let workspace = workspace.clone();
    let editor = cx.new(|cx| VariablesEditor::new(state, workspace, editable, window, cx));
    let (title, _) = describe(category);
    window.open_dialog(cx, move |dialog, window, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(design::modal_width(54., 620., 900., window, cx))
            .child(crate::views::dialog_body(editor.clone()))
            .footer(design::dialog_close_footer(t!("common.close").to_string()))
            // No button to confirm: Enter is a field's — a new environment's
            // name (#61) — not the dialog's to close.
            .on_ok(|_, _, _| false)
    });
}

struct Row {
    name: Entity<InputState>,
    value: Entity<InputState>,
    /// D3: made for a secret variable: masked, the reader's own value.
    secret: bool,
    _subscriptions: [Subscription; 2],
}

/// D8: one cell in the multi-environment matrix view (`(environment, name)`).
struct MatrixCell {
    input: Entity<InputState>,
    variable_id: Option<VariableId>,
    placeholder: String,
    secret: bool,
    creating: bool,
    _subscription: Subscription,
}

/// An environment's name being typed: a new one's, or `renaming`'s.
struct Naming {
    input: Entity<InputState>,
    renaming: Option<EnvironmentId>,
    _subscription: Subscription,
}

struct VariablesEditor {
    state: Entity<VariablesState>,
    /// D6: whose settings say which environments are production.
    workspace: Entity<WorkspaceState>,
    /// A viewer reads them only (§9.2).
    editable: bool,
    rows: HashMap<VariableId, Row>,
    /// D8: side-by-side matrix mode across Shared and all named environments.
    matrix: bool,
    matrix_cells: HashMap<(Option<EnvironmentId>, String), MatrixCell>,
    syncing: bool,
    naming: Option<Naming>,
    /// The environment asked about before it goes, with its variables.
    deleting: Option<EnvironmentId>,
    /// A5: temporarily reveal sensitive session runtime variable values in the dialog.
    reveal_runtime: bool,
    _subscriptions: Vec<Subscription>,
}

impl VariablesEditor {
    fn new(
        state: Entity<VariablesState>,
        workspace: Entity<WorkspaceState>,
        editable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.sync_rows(window, cx)),
            // D3: which are secret is the project's settings.
            cx.observe_in(&workspace, window, |this, _, window, cx| this.sync_rows(window, cx)),
            cx.subscribe_in(&state, window, |_, _, event, window, cx| match event {
                VariablesEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
            }),
        ];
        Self {
            state,
            workspace,
            editable,
            rows: HashMap::new(),
            matrix: false,
            matrix_cells: HashMap::new(),
            syncing: false,
            naming: None,
            deleting: None,
            reveal_runtime: false,
            _subscriptions: subscriptions,
        }
    }

    /// #61: a name for a new environment, or for `renaming`.
    fn start_naming(&mut self, renaming: Option<EnvironmentId>, window: &mut Window, cx: &mut Context<Self>) {
        let current = renaming.as_ref().and_then(|id| {
            self.state
                .read(cx)
                .environments()
                .iter()
                .find(|environment| &environment.id == id)
                .map(|environment| environment.name.clone())
        });
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("variables.environment_name").to_string())
                .default_value(current.unwrap_or_default())
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.finish_naming(window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.deleting = None;
        self.naming = Some(Naming {
            input,
            renaming,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn finish_naming(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(naming) = self.naming.take() else { return };
        let name = naming.input.read(cx).value().trim().to_string();
        if !name.is_empty() {
            self.state.update(cx, |state, cx| match naming.renaming {
                Some(id) => state.rename_environment(id, name, cx),
                None => state.create_environment(name, cx),
            });
        }
        cx.notify();
    }

    /// The layers: the shared one, each environment, and — for an editor —
    /// a new one; the one shown, renamed or deleted under them.
    fn render_layers(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let state = self.state.read(cx);
        let layer = state.layer().cloned();
        let has_environments = !state.environments().is_empty();
        let matrix = self.matrix && has_environments;
        let duplicates = state.duplicate_count();
        let muted = cx.theme().muted_foreground;
        let button =
            |id: gpui_kit::ElementId, label: String, chosen: Option<EnvironmentId>, color: Option<EnvironmentColor>| {
                let selected = !matrix && layer == chosen;
                design::compact_button(Button::new(id))
                    .when(selected, |button| button.primary())
                    .when(!selected, |button| button.ghost())
                    .when_some(color, |button, color| {
                        button
                            .accessibility_label(label.clone())
                            .child(env_dot(color, selected, cx))
                            .child(
                                div()
                                    .max_w(rems(14.))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(crate::views::ellipsis_text(label.clone())),
                            )
                    })
                    .when(color.is_none(), |button| button.label(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let was_matrix = this.matrix;
                        this.matrix = false;
                        this.naming = None;
                        this.deleting = None;
                        let chosen = chosen.clone();
                        this.state.update(cx, |state, cx| state.set_layer(chosen, cx));
                        if was_matrix {
                            this.sync_rows(window, cx);
                        }
                    }))
            };
        let mut buttons = vec![button(
            "variables-layer-shared".into(),
            t!("variables.shared").to_string(),
            None,
            None,
        )];
        for (index, environment) in state.environments().iter().enumerate() {
            let mut name = environment.name.clone();
            let color = self.workspace.read(cx).environment_color(Some(&environment.id));
            if self.workspace.read(cx).protects(&environment.id) {
                name += &t!("environments.production_mark");
            }
            buttons.push(button(
                ("variables-layer", index).into(),
                name,
                Some(environment.id.clone()),
                color,
            ));
        }
        let shown = (!matrix)
            .then(|| {
                layer
                    .as_ref()
                    .and_then(|id| state.environments().iter().find(|environment| &environment.id == id))
                    .cloned()
            })
            .flatten();
        let editable = self.editable;
        let bar = h_flex()
            .gap_1()
            .flex_wrap()
            .items_center()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .mr_1()
                    .child(t!("variables.layer").to_string()),
            )
            .children(buttons)
            .when(has_environments, |bar| {
                bar.child(
                    design::compact_button(Button::new("variables-matrix"))
                        .when(matrix, |button| button.primary())
                        .when(!matrix, |button| button.ghost())
                        .icon(gpui_kit::assets::IconName::Table)
                        .label(t!("variables.matrix").to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.matrix = !this.matrix;
                            this.naming = None;
                            this.deleting = None;
                            this.sync_rows(window, cx);
                        })),
                )
            })
            .when(editable && self.naming.is_none(), |bar| {
                bar.child(
                    design::compact_button(Button::new("environment-new").ghost())
                        .icon(IconName::Plus)
                        .label(t!("variables.new_environment").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.start_naming(None, window, cx))),
                )
            })
            .when(editable && duplicates > 0, |bar| {
                bar.child(
                    design::compact_button(Button::new("variables-deduplicate").ghost())
                        .icon(gpui_kit::assets::IconName::WandSparkles)
                        .label(t!("variables.deduplicate", count = duplicates).to_string())
                        .tooltip(t!("variables.deduplicate_about").to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let removed = this.state.update(cx, |state, cx| state.deduplicate(cx));
                            if removed > 0 {
                                window.push_notification(
                                    Notification::success(t!("variables.deduplicated", count = removed).to_string()),
                                    cx,
                                );
                            }
                        })),
                )
            });
        let below: Option<gpui_kit::AnyElement> = if let Some(naming) = &self.naming {
            Some(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(rems(17.))
                            .child(design::compact_input(Input::new(&naming.input))),
                    )
                    .child(
                        design::compact_button(Button::new("environment-name-ok").primary())
                            .label(if naming.renaming.is_some() {
                                t!("variables.rename_environment").to_string()
                            } else {
                                t!("common.create").to_string()
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.finish_naming(window, cx))),
                    )
                    .child(
                        design::compact_button(Button::new("environment-name-cancel").ghost())
                            .label(t!("common.cancel").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.naming = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else if let (Some(environment), Some(deleting)) = (&shown, &self.deleting) {
            let (view, keep) = (cx.entity().downgrade(), cx.entity().downgrade());
            let id = deleting.clone();
            Some(
                div()
                    .id(format!("env-delete-confirm-{id}"))
                    .w_full()
                    .child(inline_confirm(
                        t!("variables.delete_environment_title", name = environment.name).to_string(),
                        t!("variables.delete_environment_hint").to_string(),
                        None,
                        t!("common.delete").to_string(),
                        move |_, cx| {
                            let _ = keep.update(cx, |this, cx| {
                                this.deleting = None;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            let id = id.clone();
                            let _ = view.update(cx, |this, cx| {
                                this.deleting = None;
                                this.state.update(cx, |state, cx| state.delete_environment(id, cx));
                            });
                        },
                        cx,
                    ))
                    .into_any_element(),
            )
        } else if let (Some(environment), true) = (&shown, editable) {
            let (rename, delete) = (environment.id.clone(), environment.id.clone());
            let (production, marked, explicit_color) = (
                environment.id.clone(),
                self.workspace.read(cx).protects(&environment.id),
                self.workspace.read(cx).explicit_environment_color(&environment.id),
            );
            let workspace_for_color = self.workspace.downgrade();
            let env_for_color = environment.id.clone();
            Some(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .items_center()
                    // D6.
                    .child(
                        Checkbox::new("environment-production")
                            .checked(marked)
                            .label(t!("environments.production").to_string())
                            .mr_2()
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                let (id, on) = (production.clone(), *checked);
                                this.workspace
                                    .update(cx, |workspace, cx| workspace.set_production(id, on, cx));
                            })),
                    )
                    // R4.
                    .child(color_picker(
                        explicit_color,
                        move |picked, _, cx| {
                            let id = env_for_color.clone();
                            let _ = workspace_for_color
                                .update(cx, |workspace, cx| workspace.set_environment_color(id, picked, cx));
                        },
                        cx,
                    ))
                    .child(
                        design::compact_button(Button::new("environment-rename").ghost())
                            .icon(gpui_kit::assets::IconName::Pencil)
                            .label(t!("variables.rename_environment").to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_naming(Some(rename.clone()), window, cx)
                            })),
                    )
                    .child(
                        design::compact_button(Button::new("environment-delete").ghost())
                            .icon(gpui_kit::assets::IconName::Trash)
                            .label(t!("variables.delete_environment").to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.deleting = Some(delete.clone());
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };
        v_flex().gap_2().child(bar).children(below).into_any_element()
    }

    /// One click removes the row (#47). The request lists still ask twice
    /// (F4.10); waiting out that pause here left the row in place.
    fn remove(&mut self, id: VariableId, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.delete(&id, cx));
    }

    /// Inputs for variables that have none yet; a row keeps its inputs while
    /// it is typed in, and is made again when it turns secret or back (D3).
    fn sync_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let variables = self.state.read(cx).variables().to_vec();
        self.rows
            .retain(|id, _| variables.iter().any(|variable| &variable.id == id));
        for variable in variables {
            let secret = self.state.read(cx).is_secret(&variable.id, cx);
            let shown = self.state.read(cx).shown_value(&variable, cx);
            if let Some(row) = self.rows.get(&variable.id)
                && row.secret == secret
            {
                if !row.name.read(cx).focus_handle(cx).is_focused(window)
                    && row.name.read(cx).value().as_ref() != variable.name
                {
                    let name_input = row.name.clone();
                    self.syncing = true;
                    name_input.update(cx, |input, cx| input.set_value(variable.name.clone(), window, cx));
                    self.syncing = false;
                }
                if let Some(row) = self.rows.get(&variable.id)
                    && !row.value.read(cx).focus_handle(cx).is_focused(window)
                    && row.value.read(cx).value().as_ref() != shown
                {
                    let val_input = row.value.clone();
                    self.syncing = true;
                    val_input.update(cx, |input, cx| input.set_value(shown, window, cx));
                    self.syncing = false;
                }
                continue;
            }
            let name = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(t!("variables.name").to_string())
                    .default_value(variable.name.clone())
            });
            let value = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(match secret {
                        true => t!("variables.secret_value").to_string(),
                        false => t!("variables.value").to_string(),
                    })
                    .masked(secret)
                    .default_value(shown)
            });
            let (for_name, for_value) = (variable.id.clone(), variable.id.clone());
            let subscriptions = [
                cx.subscribe(&name, move |this, input, event: &InputEvent, cx| {
                    if !this.syncing && matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.state.update(cx, |state, cx| state.set_name(&for_name, text, cx));
                    }
                }),
                cx.subscribe(&value, move |this, input, event: &InputEvent, cx| {
                    if !this.syncing && matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        this.state.update(cx, |state, cx| state.set_value(&for_value, text, cx));
                    }
                }),
            ];
            self.rows.insert(
                variable.id.clone(),
                Row {
                    name,
                    value,
                    secret,
                    _subscriptions: subscriptions,
                },
            );
        }
        if self.matrix {
            self.sync_matrix_cells(window, cx);
        }
        cx.notify();
    }

    /// D8: keeps input fields for `(layer, variable_name)` cells in the matrix
    /// view without recreating active inputs while typing.
    fn sync_matrix_cells(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (category, variables, environments) = {
            let state = self.state.read(cx);
            (
                state.category(),
                state.variables().to_vec(),
                state.environments().to_vec(),
            )
        };
        if environments.is_empty() {
            self.matrix = false;
            self.matrix_cells.clear();
            return;
        }
        let names = cyberapi_core::environments::matrix_names(&variables, category);
        let layers: Vec<Option<EnvironmentId>> = std::iter::once(None)
            .chain(environments.iter().map(|env| Some(env.id.clone())))
            .collect();
        self.matrix_cells
            .retain(|(env, key), _| names.iter().any(|name| name == key) && layers.iter().any(|layer| layer == env));
        for name in &names {
            let row_secret = self.state.read(cx).is_name_secret(name, cx);
            let shared_var = cyberapi_core::environments::layer_variable(&variables, category, None, name);
            let shared_shown = match shared_var.filter(|v| v.enabled) {
                Some(_) if row_secret => cyberapi_core::secrets::MASK.to_string(),
                Some(v) => v.value.clone(),
                None => String::new(),
            };
            for layer in &layers {
                let var = cyberapi_core::environments::layer_variable(&variables, category, layer.as_ref(), name);
                let var_id = var.map(|v| v.id.clone());
                let secret = row_secret || var.is_some_and(|v| self.state.read(cx).is_secret(&v.id, cx));
                let shown = var.map(|v| self.state.read(cx).shown_value(v, cx)).unwrap_or_default();
                let placeholder = if secret {
                    t!("variables.secret_value").to_string()
                } else if layer.is_some() && !shared_shown.is_empty() {
                    format!("← {shared_shown}")
                } else {
                    t!("variables.matrix_missing").to_string()
                };
                let cell_key = (layer.clone(), name.clone());
                if let Some(cell) = self.matrix_cells.get_mut(&cell_key)
                    && cell.secret == secret
                {
                    let mut next_input_val: Option<(Entity<InputState>, String)> = None;
                    let mut next_placeholder: Option<(Entity<InputState>, String)> = None;
                    if cell.creating
                        && let Some(new_id) = var_id.clone()
                    {
                        cell.creating = false;
                        cell.variable_id = Some(new_id.clone());
                        let typed = cell.input.read(cx).value().to_string();
                        if typed != shown {
                            self.state.update(cx, |state, cx| state.set_value(&new_id, typed, cx));
                        }
                    } else if cell.variable_id != var_id {
                        cell.variable_id = var_id;
                        next_input_val = Some((cell.input.clone(), shown.clone()));
                    } else if !cell.creating
                        && !cell.input.read(cx).focus_handle(cx).is_focused(window)
                        && cell.input.read(cx).value().as_ref() != shown
                    {
                        next_input_val = Some((cell.input.clone(), shown.clone()));
                    }
                    if cell.placeholder != placeholder {
                        cell.placeholder = placeholder.clone();
                        next_placeholder = Some((cell.input.clone(), placeholder));
                    }
                    if let Some((input, val)) = next_input_val {
                        self.syncing = true;
                        input.update(cx, |input, cx| input.set_value(val, window, cx));
                        self.syncing = false;
                    }
                    if let Some((input, ph)) = next_placeholder {
                        input.update(cx, |input, cx| input.set_placeholder(ph, window, cx));
                    }
                    continue;
                }
                let input_placeholder = placeholder.clone();
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(input_placeholder)
                        .masked(secret)
                        .default_value(shown)
                });
                let (cell_layer, cell_name) = (layer.clone(), name.clone());
                let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                    if this.syncing || !matches!(event, InputEvent::Change) {
                        return;
                    }
                    let text = input.read(cx).value().to_string();
                    let existing = {
                        let state = this.state.read(cx);
                        cyberapi_core::environments::layer_variable(
                            state.variables(),
                            category,
                            cell_layer.as_ref(),
                            &cell_name,
                        )
                        .map(|v| (v.id.clone(), v.enabled))
                    };
                    if let Some((id, enabled)) = existing {
                        this.state.update(cx, |state, cx| {
                            if !enabled && !text.is_empty() {
                                state.toggle(&id, cx);
                            }
                            state.set_value(&id, text, cx);
                        });
                    } else if !text.is_empty()
                        && let Some(cell) = this.matrix_cells.get_mut(&(cell_layer.clone(), cell_name.clone()))
                        && !cell.creating
                    {
                        cell.creating = true;
                        let (env, key) = (cell_layer.clone(), cell_name.clone());
                        this.state.update(cx, |state, cx| state.create_at(env, key, text, cx));
                    }
                });
                self.matrix_cells.insert(
                    cell_key,
                    MatrixCell {
                        input,
                        variable_id: var_id,
                        placeholder,
                        secret,
                        creating: false,
                        _subscription: subscription,
                    },
                );
            }
        }
    }

    /// D8: renders the side-by-side matrix table across Shared and all named environments.
    fn render_matrix(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let state = self.state.read(cx);
        let category = state.category();
        let variables = state.variables();
        let environments = state.environments();
        let names = cyberapi_core::environments::matrix_names(variables, category);
        let theme = cx.theme();
        let (border, muted, warning) = (theme.border, theme.muted_foreground, theme.warning);
        if names.is_empty() {
            return div()
                .py_4()
                .text_sm()
                .text_color(muted)
                .child(t!("variables.empty").to_string())
                .into_any_element();
        }
        let editable = self.editable;
        let cell = move || {
            div()
                .h_full()
                .flex_1()
                .min_w(rems(10.0))
                .flex()
                .items_center()
                .border_l_1()
                .border_color(border)
        };
        let mut header = h_flex()
            .min_h(px(28.))
            .h(rems(2.0))
            .bg(theme.muted)
            .text_xs()
            .text_color(muted)
            .child(
                div()
                    .w(rems(11.5))
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .px_2()
                    .child(t!("variables.name").to_string()),
            )
            .child(cell().px_2().child(t!("variables.shared").to_string()));
        for environment in environments {
            let mut label = environment.name.clone();
            if self.workspace.read(cx).protects(&environment.id) {
                label += &t!("environments.production_mark");
            }
            header = header.child(
                cell().px_2().child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .child(crate::views::ellipsis_text(label)),
                ),
            );
        }

        let layers: Vec<Option<EnvironmentId>> = std::iter::once(None)
            .chain(environments.iter().map(|env| Some(env.id.clone())))
            .collect();
        let rows: Vec<gpui_kit::AnyElement> = names
            .iter()
            .enumerate()
            .map(|(row_idx, name)| {
                let shared_var = cyberapi_core::environments::layer_variable(variables, category, None, name);
                let shared_has_value =
                    shared_var.is_some_and(|v| v.enabled && (!v.value.is_empty() || state.is_secret(&v.id, cx)));
                let mut row = h_flex()
                    .id(("matrix-row", row_idx))
                    .min_h(px(30.))
                    .h(rems(2.14))
                    .items_center()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        div()
                            .w(rems(11.5))
                            .flex_none()
                            .h_full()
                            .flex()
                            .items_center()
                            .px_2()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(crate::views::ellipsis_text(name.clone())),
                            ),
                    );
                for layer in &layers {
                    let var = cyberapi_core::environments::layer_variable(variables, category, layer.as_ref(), name);
                    let own_has_value =
                        var.is_some_and(|v| v.enabled && (!v.value.is_empty() || state.is_secret(&v.id, cx)));
                    let missing = !own_has_value && (layer.is_none() || !shared_has_value);
                    let cell_elem = if let Some(matrix_cell) = self.matrix_cells.get(&(layer.clone(), name.clone())) {
                        let secret = matrix_cell.secret;
                        cell().when(missing, |this| this.bg(warning.opacity(0.08))).child(
                            Input::new(&matrix_cell.input)
                                .small()
                                .appearance(false)
                                .disabled(!editable && !secret)
                                .when(secret, |input| input.mask_toggle()),
                        )
                    } else {
                        cell()
                    };
                    row = row.child(cell_elem);
                }
                row.into_any_element()
            })
            .collect();

        div()
            .id("variables-matrix-scroll")
            .w_full()
            .overflow_x_scrollbar()
            .rounded(theme.radius)
            .border_1()
            .border_color(border)
            .child(v_flex().min_w_full().child(header).children(rows))
            .into_any_element()
    }
    fn variables_list_max_h(
        &self,
        window: &Window,
        matrix: bool,
        any_secret: bool,
        stood_in_for_len: usize,
        runtime_len: usize,
        cx: &App,
    ) -> Pixels {
        let state = self.state.read(cx);
        let rem = cx.theme().font_size;
        let mut reserve = px(185.) + rem * 11.2;
        if !state.environments().is_empty() {
            reserve += rem * 1.5;
        }
        if self.naming.is_some() {
            reserve += px(8.) + rem * 2.4;
        } else if self.deleting.is_some() && !matrix && state.layer().is_some() {
            reserve += px(20.) + rem * 6.5;
        } else if !matrix && state.layer().is_some() && self.editable {
            reserve += px(16.) + rem * 2.5;
        }
        if any_secret {
            reserve += px(12.) + rem * 1.3;
        }
        if stood_in_for_len > 0 {
            reserve += px(16.) + rem * (1.5 + 1.45 * stood_in_for_len.min(4) as f32);
        }
        if runtime_len > 0 {
            reserve += px(20.) + rem * (2.2 + 1.5 * runtime_len.min(4) as f32);
        }
        (window.bounds().size.height - reserve).clamp(px(72.), px(420.))
    }

    fn render_variable_row(&self, index: usize, variable: &Variable, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.rows.get(&variable.id)?;
        let border = cx.theme().border;
        let editable = self.editable;
        let (toggle_id, delete_id, secret_id) = (variable.id.clone(), variable.id.clone(), variable.id.clone());
        let secret = row.secret;
        let cell = move || div().h_full().flex().items_center().border_l_1().border_color(border);
        Some(
            h_flex()
                .id(("variable", index))
                .min_h(px(30.))
                .h(rems(2.14))
                .items_center()
                .border_t_1()
                .border_color(border)
                .child(
                    div().w_8().flex_none().flex().justify_center().child(
                        Checkbox::new(("variable-enabled", index))
                            .checked(variable.enabled)
                            .disabled(!editable)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.toggle(&toggle_id, cx));
                            })),
                    ),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .when(!variable.enabled, |this| this.opacity(0.45))
                        .child(
                            cell()
                                .w(rems(14.25))
                                .flex_none()
                                .child(Input::new(&row.name).small().appearance(false).disabled(!editable)),
                        )
                        // D3: a viewer types their own secret value too.
                        .child(
                            cell().flex_1().min_w_0().child(
                                Input::new(&row.value)
                                    .small()
                                    .appearance(false)
                                    .disabled(!editable && !secret)
                                    .when(secret, |input| input.mask_toggle()),
                            ),
                        ),
                )
                .when(editable, |this| {
                    this.child(
                        h_flex()
                            .w(rems(3.85))
                            .flex_none()
                            .justify_end()
                            .items_center()
                            .gap_0p5()
                            .pr_0p5()
                            .child(
                                design::compact_icon_button(Button::new(("variable-secret", index)).ghost())
                                    .icon(match secret {
                                        true => gpui_kit::assets::IconName::Lock,
                                        false => gpui_kit::assets::IconName::LockOpen,
                                    })
                                    .tooltip(match secret {
                                        true => t!("variables.unmake_secret").to_string(),
                                        false => t!("variables.make_secret").to_string(),
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state
                                            .update(cx, |state, cx| state.set_secret(&secret_id, !secret, cx));
                                    })),
                            )
                            .child(
                                design::compact_icon_button(Button::new(("variable-delete", index)).ghost())
                                    .icon(IconName::Close)
                                    .tooltip(t!("common.delete").to_string())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove(delete_id.clone(), cx);
                                    })),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        let shown: Vec<Variable> = self.state.read(cx).shown().cloned().collect();
        let theme = cx.theme();
        let (border, muted, table_bg, radius) = (theme.border, theme.muted_foreground, theme.muted, theme.radius);
        let editable = self.editable;
        let cell = move || div().h_full().flex().items_center().border_l_1().border_color(border);
        let header = h_flex()
            .min_h(px(28.))
            .h(rems(2.0))
            .bg(table_bg)
            .text_xs()
            .text_color(muted)
            .child(div().w_8().flex_none())
            .child(
                cell()
                    .w(rems(14.25))
                    .flex_none()
                    .px_2()
                    .child(t!("variables.name").to_string()),
            )
            .child(
                cell()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .child(t!("variables.value").to_string()),
            )
            .when(editable, |this| this.child(div().w(rems(3.85)).flex_none()));
        let rows: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .filter_map(|(index, variable)| self.render_variable_row(index, variable, cx))
            .collect();
        v_flex()
            .rounded(radius)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(header)
            .children(rows)
            .into_any_element()
    }

    fn render_compared(stood_in_for: Vec<(String, String)>, rem: Pixels, muted: Hsla) -> Option<AnyElement> {
        if stood_in_for.is_empty() {
            return None;
        }
        let rows = v_flex()
            .id("variables-compared")
            .max_h(rem * 5.8)
            .overflow_y_scrollbar()
            .children(stood_in_for.into_iter().map(|(name, value)| {
                h_flex()
                    .pl_8()
                    .opacity(0.7)
                    .child(
                        div()
                            .w(rems(14.25))
                            .flex_none()
                            .px_2()
                            .overflow_hidden()
                            .child(crate::views::ellipsis_text(name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .overflow_hidden()
                            .child(crate::views::ellipsis_text(value)),
                    )
            }));
        Some(
            v_flex()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .child(t!("variables.stood_in_for").to_string())
                .child(rows)
                .into_any_element(),
        )
    }

    fn render_footer_action(&self, muted: Hsla, cx: &mut Context<Self>) -> AnyElement {
        if self.editable {
            h_flex()
                .child(
                    design::compact_button(Button::new("variable-add").outline())
                        .icon(IconName::Plus)
                        .label(t!("variables.add").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.matrix {
                                this.matrix = false;
                                this.state.update(cx, |state, cx| {
                                    state.set_layer(None, cx);
                                    state.add(cx);
                                });
                            } else {
                                this.state.update(cx, |state, cx| state.add(cx));
                            }
                        })),
                )
                .into_any_element()
        } else {
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("variables.read_only").to_string())
                .into_any_element()
        }
    }
    fn layer_context_info(&self, matrix: bool, cx: &App) -> (String, String, Vec<(String, String)>, bool) {
        let state = self.state.read(cx);
        let (_, hint) = describe(state.category());
        // #61: what the layer shown is for.
        let layer_hint = if matrix {
            t!("variables.matrix_hint").to_string()
        } else {
            state
                .layer()
                .and_then(|id| state.environments().iter().find(|environment| &environment.id == id))
                .map(|environment| t!("variables.environment_hint", name = environment.name).to_string())
                .unwrap_or_else(|| t!("variables.shared_hint").to_string())
        };
        let stood_in_for: Vec<(String, String)> = if matrix {
            Vec::new()
        } else {
            state
                .stood_in_for()
                .into_iter()
                .map(|variable| {
                    let value = match state.is_secret(&variable.id, cx) {
                        true => cyberapi_core::secrets::MASK.to_string(),
                        false => variable.value.clone(),
                    };
                    (variable.name.clone(), value)
                })
                .collect()
        };
        let any_secret = if matrix {
            state
                .variables()
                .iter()
                .any(|variable| state.is_secret(&variable.id, cx))
        } else {
            state.shown().any(|variable| state.is_secret(&variable.id, cx))
        };
        (hint, layer_hint, stood_in_for, any_secret)
    }
}

impl Render for VariablesEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layers = self.render_layers(cx);
        let matrix = self.matrix && !self.state.read(cx).environments().is_empty();
        let (hint, layer_hint, stood_in_for, any_secret) = self.layer_context_info(matrix, cx);
        let muted = cx.theme().muted_foreground;
        let rem = cx.theme().font_size;
        let body: AnyElement = match self.state.read(cx).load() {
            Load::Loading => h_flex()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .child(Spinner::new().small())
                .into_any_element(),
            _ if matrix => self.render_matrix(cx),
            _ if self.state.read(cx).shown().next().is_none() => div()
                .py_4()
                .text_sm()
                .text_color(muted)
                .child(t!("variables.empty").to_string())
                .into_any_element(),
            _ => self.render_table(cx),
        };
        let show_runtime = matches!(
            self.state.read(cx).category(),
            VariableCategory::Custom | VariableCategory::Environment
        );
        let runtime_len = if show_runtime {
            self.workspace.read(cx).runtime_rows().len()
        } else {
            0
        };
        let list_max_h = self.variables_list_max_h(window, matrix, any_secret, stood_in_for.len(), runtime_len, cx);
        let compared = Self::render_compared(stood_in_for, rem, muted);
        let session_runtime = show_runtime
            .then(|| {
                super::runtime_vars_section::render_runtime_vars_section(
                    &self.workspace,
                    self.reveal_runtime,
                    |this: &mut Self, cx| {
                        this.reveal_runtime = !this.reveal_runtime;
                        cx.notify();
                    },
                    cx,
                )
            })
            .flatten()
            .map(|section| {
                div()
                    .id("variables-runtime")
                    .max_h(rem * 7.5)
                    .overflow_y_scrollbar()
                    .child(section)
            });
        v_flex()
            .gap_3()
            .child(layers)
            .child(
                v_flex()
                    .gap_0p5()
                    .text_sm()
                    .text_color(muted)
                    .child(hint)
                    .child(div().text_xs().child(layer_hint)),
            )
            .child(
                div()
                    .id("variables")
                    .max_h(list_max_h)
                    .overflow_y_scrollbar()
                    .child(body),
            )
            // D3: where a secret's value is kept.
            .when(any_secret, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("variables.secret_hint").to_string()),
                )
            })
            .children(compared)
            .children(session_runtime)
            .child(self.render_footer_action(muted, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::AppStore;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendError, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection, NewVariable};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::Arc;

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Err(SendError::Invalid {
                    message: "unused".into(),
                })
            })
        }
    }

    struct BlankHost;
    impl Render for BlankHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui_kit::test]
    async fn variables_dialog_footer_fits_at_900x600(cx: &mut TestAppContext) {
        use gpui_kit::component::{Theme, ThemeMode};

        for (win_w, win_h, dark, font_px) in [
            (900., 600., false, 14.),
            (900., 600., true, 18.),
            (1280., 800., true, 18.),
        ] {
            let store = MemoryStore::new();
            let storage = store.storage();
            let col = storage
                .collections()
                .create(NewCollection {
                    name: "Vars".into(),
                    ..Default::default()
                })
                .await
                .expect("create collection");
            let env = storage
                .variables()
                .create_environment(col.id.clone(), "Production".into())
                .await
                .expect("create environment");
            for i in 0..3 {
                storage
                    .variables()
                    .create(NewVariable {
                        collection: col.id.clone(),
                        category: VariableCategory::Environment,
                        name: format!("SHARED_{i}"),
                        value: format!("shared_{i}"),
                        enabled: true,
                        environment: None,
                    })
                    .await
                    .expect("create shared variable");
            }
            for i in 0..20 {
                let name = if i < 2 {
                    format!("SHARED_{i}")
                } else {
                    format!("VAR_{i}")
                };
                storage
                    .variables()
                    .create(NewVariable {
                        collection: col.id.clone(),
                        category: VariableCategory::Environment,
                        name,
                        value: format!("val_{i}"),
                        enabled: true,
                        environment: Some(env.id.clone()),
                    })
                    .await
                    .expect("create env variable");
            }
            cx.update(|cx| {
                gpui_kit::init(cx);
                cx.set_reduce_motion(true);
                AppStore::init(storage, Arc::new(NoEngine), AppPrefs::default(), Extras::default(), cx);
                Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
                Theme::update(cx, |theme| {
                    theme.font_size = px(font_px);
                });
            });
            let workspace = cx.new(|cx| WorkspaceState::new(AppStore::global(cx).sender(cx), col, cx));
            cx.run_until_parked();
            workspace.update(cx, |ws, cx| ws.set_environment(Some(env.id.clone()), cx));
            cx.run_until_parked();

            let handle: AnyWindowHandle = cx
                .open_window(size(px(win_w), px(win_h)), |window, cx| {
                    window.set_rem_size(px(font_px));
                    Root::new(cx.new(|_| BlankHost), window, cx)
                })
                .into();
            cx.update_window(handle, |_, window, cx| {
                open_variables_dialog(&workspace, VariableCategory::Environment, window, cx);
            })
            .expect("open variables dialog");
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                let surface = window.find("surface");
                let footer_close = window
                    .within("gpui_component::dialog::footer::DialogFooter")
                    .find("close");
                let add = window.find("variable-add");
                let close_bounds = footer_close.bounds();
                let add_bounds = add.bounds();
                let rem = cx.theme().font_size;
                assert!(footer_close.visible(), "win={win_w}x{win_h} dark={dark} font={font_px}");
                assert!(add.visible(), "win={win_w}x{win_h} dark={dark} font={font_px}");
                assert!(close_bounds.size.width < px(160.), "got {close_bounds:?}");
                assert_eq!(close_bounds.size.height, design::FORM_CONTROL_HEIGHT.to_pixels(rem));
                assert!(
                    add_bounds.bottom() <= close_bounds.top() - px(14.),
                    "variable-add clipped above footer ({win_w}x{win_h} dark={dark} font={font_px}): add={add_bounds:?} close={close_bounds:?}"
                );
                assert!(close_bounds.bottom() <= surface.bounds().bottom());
                assert!(close_bounds.bottom() <= px(win_h));

                window
                    .within("gpui_component::dialog::footer::DialogFooter")
                    .click("close", cx);
                assert!(!window.has_active_dialog(cx));
            })
            .expect("verify variables dialog");
        }
    }

    #[gpui_kit::test]
    async fn variable_row_compact_actions_fit_side_by_side_at_14px_and_18px(cx: &mut TestAppContext) {
        use gpui_kit::component::Theme;

        for font_px in [14., 18.] {
            let store = MemoryStore::new();
            let storage = store.storage();
            let col = storage
                .collections()
                .create(NewCollection {
                    name: "Vars".into(),
                    ..Default::default()
                })
                .await
                .expect("create collection");
            storage
                .variables()
                .create(NewVariable {
                    collection: col.id.clone(),
                    category: VariableCategory::Custom,
                    name: "API_KEY".into(),
                    value: "secret-value".into(),
                    enabled: true,
                    environment: None,
                })
                .await
                .expect("create variable");

            cx.update(|cx| {
                gpui_kit::init(cx);
                cx.set_reduce_motion(true);
                AppStore::init(storage, Arc::new(NoEngine), AppPrefs::default(), Extras::default(), cx);
                Theme::update(cx, |theme| theme.font_size = px(font_px));
            });
            let workspace = cx.new(|cx| WorkspaceState::new(AppStore::global(cx).sender(cx), col, cx));
            cx.run_until_parked();

            let handle: AnyWindowHandle = cx
                .open_window(size(px(900.), px(600.)), |window, cx| {
                    window.set_rem_size(px(font_px));
                    Root::new(cx.new(|_| BlankHost), window, cx)
                })
                .into();
            cx.update_window(handle, |_, window, cx| {
                open_variables_dialog(&workspace, VariableCategory::Custom, window, cx);
            })
            .expect("open variables dialog");
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                let surface = window.find("surface");
                let secret = window.find(("variable-secret", 0usize));
                let delete = window.find(("variable-delete", 0usize));
                let compact = design::COMPACT_CONTROL_HEIGHT.to_pixels(px(font_px));
                assert!(secret.visible(), "variable-secret hidden at {font_px}px");
                assert!(delete.visible(), "variable-delete hidden at {font_px}px");
                assert_eq!(secret.bounds().size, size(compact, compact));
                assert_eq!(delete.bounds().size, size(compact, compact));
                assert!(
                    secret.bounds().right() <= delete.bounds().left(),
                    "secret overlaps delete at {font_px}px: secret={:?} delete={:?}",
                    secret.bounds(),
                    delete.bounds()
                );
                assert!(
                    delete.bounds().right() <= surface.bounds().right() - px(16.),
                    "delete clipped past surface right at {font_px}px: delete={:?} surface={:?}",
                    delete.bounds(),
                    surface.bounds()
                );
            })
            .expect("verify variable row compact actions");
        }
    }
}
