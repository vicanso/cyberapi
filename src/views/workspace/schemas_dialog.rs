//! Modal editor for project-level shared JSON Schemas (`ProjectSettings::schemas`)
//! with live validation, Faker sample preview, `$ref` reference discovery, and
//! safe project-wide rename refactoring.

use super::WorkspaceState;
pub(super) use super::schemas_dialog_parts::reference_shared_schema_button;
use super::schemas_dialog_parts::{render_detail, render_sidebar};
use crate::states::WorkspaceEvent;
use cyberapi_core::schemas::{SchemaUsage, SharedSchema, is_valid_schema_name, validate_schema_source};
use cyberapi_core::{format, schema_docs, send};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window,
    div, px, rems,
};
use rust_i18n::t;
use std::collections::BTreeMap;

const DEFAULT_COMPONENT_SCHEMA: &str = r#"{
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "required": [
        "id"
    ],
    "properties": {
        "id": {
            "type": "string",
            "format": "uuid",
            "description": "Unique identifier"
        }
    }
}"#;

/// Opens the project shared JSON Schemas dialog (`⋯` menu, project title menu, `⌘/Ctrl-K`).
pub(super) fn open_schemas_dialog(workspace: Entity<WorkspaceState>, window: &mut Window, cx: &mut App) {
    open_schemas_dialog_mode(workspace, false, window, cx);
}

/// Opens the shared JSON Schemas dialog immediately in "+ New schema" creation mode (`+` menu).
pub(super) fn open_schemas_dialog_new(workspace: Entity<WorkspaceState>, window: &mut Window, cx: &mut App) {
    open_schemas_dialog_mode(workspace, true, window, cx);
}

fn open_schemas_dialog_mode(workspace: Entity<WorkspaceState>, start_new: bool, window: &mut Window, cx: &mut App) {
    workspace.update(cx, |state, cx| state.ensure_all_bodies_for_schemas(cx));
    let editable = workspace.read(cx).editable();
    let dialog_view = cx.new(|cx| SchemasDialogView::new(workspace.clone(), start_new, window, cx));

    window.open_dialog(cx, move |dialog, window, cx| {
        let state = dialog_view.read(cx);
        let can_delete = state.editable && !state.creating_new && state.selected.is_some();
        let just_saved = state.saved_flash;
        let muted = cx.theme().muted_foreground;
        let for_delete = dialog_view.clone();
        let for_save = dialog_view.clone();
        let vp = window.viewport_size();
        let dialog_w = rems(56.0)
            .to_pixels(cx.theme().font_size)
            .min(px(900.))
            .min((vp.width - px(48.)).max(px(520.)));

        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("schemas.title").to_string())
            .w(dialog_w)
            .child(crate::views::dialog_body(div().child(dialog_view.clone())))
            .footer(
                DialogFooter::new()
                    .when(can_delete, |footer| {
                        footer.child(
                            div().flex_none().child(
                                Button::new("schemas-delete-trigger")
                                    .ghost()
                                    .label(t!("common.delete").to_string())
                                    .on_click(move |_, _, cx| {
                                        for_delete.update(cx, |view, cx| view.request_delete(cx));
                                    }),
                            ),
                        )
                    })
                    .child(div().flex_1())
                    .when(just_saved, |footer| {
                        footer.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(muted)
                                .mr_2()
                                .child(t!("schemas.saved").to_string()),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .child(DialogClose::new().trigger(|button| button.label(t!("common.close").to_string()))),
                    )
                    .when(editable, |footer| {
                        let save_btn = Button::new("schemas-save")
                            .primary()
                            .label(t!("schemas.save").to_string())
                            .on_click(move |_, _, cx| {
                                for_save.update(cx, |view, cx| view.save(cx));
                            });
                        footer.child(div().flex_none().child(save_btn))
                    }),
            )
            .on_ok(|_, _, _| false)
    });
}

pub(super) struct SchemasDialogView {
    pub(super) workspace: Entity<WorkspaceState>,
    pub(super) editable: bool,
    pub(super) search: Entity<InputState>,
    pub(super) selected: Option<String>,
    pub(super) creating_new: bool,
    pub(super) name_input: Entity<InputState>,
    pub(super) desc_input: Entity<InputState>,
    pub(super) schema_editor: Entity<EditorState>,
    pub(super) preview_open: bool,
    pub(super) preview_seed: u64,
    pub(super) preview_text: Option<Result<String, String>>,
    pub(super) usages_cache: Vec<SchemaUsage>,
    pub(super) confirm_delete: bool,
    pub(super) error_msg: Option<String>,
    pub(super) saved_flash: bool,
    _subscriptions: Vec<Subscription>,
}

impl SchemasDialogView {
    pub(super) fn new(
        workspace: Entity<WorkspaceState>,
        start_new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editable = workspace.read(cx).editable();
        let start_new = start_new && editable;
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("schemas.search_placeholder").to_string()));
        let name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("schemas.name_placeholder").to_string()));
        let desc_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("schemas.description_placeholder").to_string()));
        let schema_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(false)
                .tab_size(crate::views::json_tab())
                .default_value(DEFAULT_COMPONENT_SCHEMA)
        });
        let subscriptions = Self::subscribe_inputs(
            &workspace,
            &search,
            &name_input,
            &desc_input,
            &schema_editor,
            window,
            cx,
        );
        let initial_selected = if start_new {
            None
        } else {
            workspace.read(cx).shared_schemas().keys().next().cloned()
        };
        let mut view = Self {
            workspace,
            editable,
            search,
            selected: None,
            creating_new: start_new,
            name_input,
            desc_input,
            schema_editor,
            preview_open: false,
            preview_seed: 1,
            preview_text: None,
            usages_cache: Vec::new(),
            confirm_delete: false,
            error_msg: None,
            saved_flash: false,
            _subscriptions: subscriptions,
        };
        if start_new {
            view.start_new(window, cx);
        } else {
            view.select_schema(initial_selected, window, cx);
        }
        view
    }

    fn subscribe_inputs(
        workspace: &Entity<WorkspaceState>,
        search: &Entity<InputState>,
        name_input: &Entity<InputState>,
        desc_input: &Entity<InputState>,
        schema_editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        vec![
            cx.subscribe_in(search, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.confirm_delete = false;
                    cx.notify();
                }
            }),
            cx.subscribe_in(name_input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.error_msg = None;
                    this.saved_flash = false;
                    cx.notify();
                }
            }),
            cx.subscribe_in(desc_input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.error_msg = None;
                    this.saved_flash = false;
                    cx.notify();
                }
            }),
            cx.subscribe_in(schema_editor, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.error_msg = None;
                    this.saved_flash = false;
                    if this.preview_open {
                        this.refresh_preview(cx);
                    }
                    cx.notify();
                }
            }),
            cx.subscribe_in(workspace, window, |this, _, event: &WorkspaceEvent, window, cx| {
                if let WorkspaceEvent::SchemaRenamed { old, new, rewritten } = event {
                    if this.selected.as_deref() == Some(old.as_str()) {
                        this.selected = Some(new.clone());
                        this.name_input
                            .update(cx, |input, cx| input.set_value(new.clone(), window, cx));
                    }
                    this.refresh_usages(cx);
                    window.push_notification(
                        Notification::info(
                            t!("schemas.renamed_notice", old = old, new = new, count = rewritten).to_string(),
                        ),
                        cx,
                    );
                    cx.notify();
                }
            }),
            cx.observe_in(workspace, window, |this, workspace, window, cx| {
                if !this.creating_new
                    && let Some(sel) = &this.selected
                    && !workspace.read(cx).shared_schemas().contains_key(sel)
                {
                    let next = workspace.read(cx).shared_schemas().keys().next().cloned();
                    this.select_schema(next, window, cx);
                } else {
                    this.refresh_usages(cx);
                    cx.notify();
                }
            }),
        ]
    }

    pub(super) fn select_schema(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.creating_new = false;
        self.confirm_delete = false;
        self.error_msg = None;
        self.saved_flash = false;
        self.selected = name.clone();
        let entry = name
            .as_deref()
            .and_then(|key| self.workspace.read(cx).shared_schemas().get(key).cloned());
        let (name_val, desc_val, schema_val) = match (name, entry) {
            (Some(key), Some(item)) => (key, item.description, item.schema),
            _ => (String::new(), String::new(), String::new()),
        };
        self.name_input.update(cx, |i, cx| i.set_value(name_val, window, cx));
        self.desc_input.update(cx, |i, cx| i.set_value(desc_val, window, cx));
        self.schema_editor
            .update(cx, |ed, cx| ed.set_value(schema_val, window, cx));
        self.refresh_usages(cx);
        if self.preview_open {
            self.refresh_preview(cx);
        }
        cx.notify();
    }

    pub(super) fn start_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        self.creating_new = true;
        self.selected = None;
        self.confirm_delete = false;
        self.error_msg = None;
        self.saved_flash = false;
        self.usages_cache.clear();
        self.name_input
            .update(cx, |i, cx| i.set_value(String::new(), window, cx));
        self.desc_input
            .update(cx, |i, cx| i.set_value(String::new(), window, cx));
        self.schema_editor
            .update(cx, |ed, cx| ed.set_value(DEFAULT_COMPONENT_SCHEMA, window, cx));
        if self.preview_open {
            self.refresh_preview(cx);
        }
        cx.notify();
    }

    pub(super) fn refresh_usages(&mut self, cx: &App) {
        self.usages_cache = match &self.selected {
            Some(name) if !self.creating_new => self.workspace.read(cx).schema_usages(name, cx),
            _ => Vec::new(),
        };
    }

    pub(super) fn effective_shared_map(&self, cx: &App) -> BTreeMap<String, SharedSchema> {
        let mut map = self.workspace.read(cx).shared_schemas().clone();
        let raw_name = self.name_input.read(cx).value().trim().to_string();
        let key = if !self.creating_new {
            self.selected.clone().unwrap_or(raw_name)
        } else {
            raw_name
        };
        if !key.is_empty() {
            map.insert(
                key,
                SharedSchema {
                    description: self.desc_input.read(cx).value().trim().to_string(),
                    schema: self.schema_editor.read(cx).value().to_string(),
                },
            );
        }
        map
    }

    pub(super) fn refresh_preview(&mut self, cx: &App) {
        let raw = self.schema_editor.read(cx).value().to_string();
        let shared = self.effective_shared_map(cx);
        self.preview_text = Some(
            schema_docs::mock_of_schema_with_schemas(&raw, self.preview_seed, &shared).map(|val| format::json(&val)),
        );
    }

    pub(super) fn format_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        let raw = self.schema_editor.read(cx).value().to_string();
        match send::format_json(&raw) {
            Ok(pretty) => {
                self.schema_editor.update(cx, |ed, cx| ed.set_value(pretty, window, cx));
                self.error_msg = None;
                cx.notify();
            }
            Err(why) => {
                self.error_msg = Some(why);
                cx.notify();
            }
        }
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        let typed_name = self.name_input.read(cx).value().trim().to_string();
        let desc = self.desc_input.read(cx).value().trim().to_string();
        let raw = self.schema_editor.read(cx).value().to_string();
        let target_name = if self.creating_new {
            if !is_valid_schema_name(&typed_name) {
                self.error_msg = Some(t!("schemas.err_invalid_name").to_string());
                cx.notify();
                return;
            }
            if self.workspace.read(cx).shared_schemas().contains_key(&typed_name) {
                self.error_msg = Some(t!("schemas.err_duplicate", name = typed_name).to_string());
                cx.notify();
                return;
            }
            typed_name
        } else if let Some(selected) = &self.selected {
            selected.clone()
        } else {
            return;
        };

        if raw.trim().is_empty() {
            self.error_msg = Some(t!("schemas.err_empty_schema").to_string());
            cx.notify();
            return;
        }
        let shared = self.effective_shared_map(cx);
        if let Err(why) = validate_schema_source(&raw, &shared) {
            self.error_msg = Some(why);
            cx.notify();
            return;
        }

        let entry = SharedSchema {
            description: desc,
            schema: raw,
        };
        let res = self
            .workspace
            .update(cx, |ws, cx| ws.upsert_shared_schema(target_name.clone(), entry, cx));
        match res {
            Ok(()) => {
                self.creating_new = false;
                self.selected = Some(target_name);
                self.error_msg = None;
                self.saved_flash = true;
                self.refresh_usages(cx);
                if self.preview_open {
                    self.refresh_preview(cx);
                }
            }
            Err(why) => self.error_msg = Some(why),
        }
        cx.notify();
    }

    pub(super) fn rename_selected(&mut self, cx: &mut Context<Self>) {
        if !self.editable || self.creating_new {
            return;
        }
        let Some(old) = self.selected.clone() else {
            return;
        };
        let new = self.name_input.read(cx).value().trim().to_string();
        if new == old {
            return;
        }
        if !is_valid_schema_name(&new) {
            self.error_msg = Some(t!("schemas.err_invalid_name").to_string());
            cx.notify();
            return;
        }
        if self.workspace.read(cx).shared_schemas().contains_key(&new) {
            self.error_msg = Some(t!("schemas.err_duplicate", name = new).to_string());
            cx.notify();
            return;
        }
        if let Err(why) = self
            .workspace
            .update(cx, |ws, cx| ws.rename_shared_schema(old, new, cx))
        {
            self.error_msg = Some(why);
            cx.notify();
        }
    }

    pub(super) fn request_delete(&mut self, cx: &mut Context<Self>) {
        if self.editable && !self.creating_new && self.selected.is_some() {
            self.confirm_delete = true;
            cx.notify();
        }
    }

    pub(super) fn confirm_delete_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        let Some(name) = self.selected.clone() else {
            return;
        };
        self.confirm_delete = false;
        self.workspace.update(cx, |ws, cx| ws.delete_shared_schema(&name, cx));
        let next = self.workspace.read(cx).shared_schemas().keys().next().cloned();
        self.select_schema(next, window, cx);
    }
}

impl Render for SchemasDialogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body_h = (window.viewport_size().height - px(185.)).clamp(px(280.), px(500.));
        h_flex()
            .h(body_h)
            .w_full()
            .min_w_0()
            .gap_3()
            .items_stretch()
            .child(render_sidebar(self, cx))
            .child(render_detail(self, cx))
    }
}

#[cfg(test)]
#[path = "schemas_dialog_tests.rs"]
mod tests;
