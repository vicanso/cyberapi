//! A key / value list (F4.10): query, headers, form fields. A blank
//! row is always last, and typing in it adds the next; each row can be
//! turned off or removed immediately, with single-step undo in the header.
//! Changes are reported 200 ms after the last one.
//!
//! The list can also be edited as text, a `key: value` a line (`kv_text`),
//! which takes a block of headers pasted whole.
//!
//! A list whose values are templates (query, headers, form fields) offers
//! the template hints as one types `{{` in a value (M6).

use super::template_hints::{self, FieldHints, HintKey, HintSource, Hints};
use super::workspace::ToggleComment;
use crate::this_build;
use cyberapi_core::model::{KvParam, kv_from_text, kv_text};
use cyberapi_core::send;
use gpui_kit::base::input::Position;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, PathPromptOptions, Rems, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px, relative, rems,
};
use rust_i18n::t;
use std::collections::HashMap;
use std::time::Duration;

pub(crate) const KEY_CONTEXT: &str = "KvEditor";

const REPORT_DELAY: Duration = Duration::from_millis(200);
const KEY_COL_RATIO: f32 = 0.28;
const KEY_COL_TIGHT_RATIO: f32 = 0.40;
const KEY_COL_TIGHT_WITH_DESC_RATIO: f32 = 0.34;
const DESC_COL_RATIO: f32 = 0.28;
const DESC_COL_COMPACT_RATIO: f32 = 0.18;
const TIGHT_TABLE_REMS: f32 = 18.0;

pub enum KvEvent {
    Changed(Vec<KvParam>),
}

/// What kind of list it is.
#[derive(Clone, Copy, Default)]
pub struct KvOptions {
    /// Rows can take a file (multipart, F4.8), where files can be read.
    pub files: bool,
    /// Keys are fixed by the caller (e.g. URL path parameters, F12): key
    /// inputs are read-only, rows are not added or removed here, and there
    /// is no bulk editor.
    pub fixed_keys: bool,
    /// Rows offered ready made, name and a start of the value: the
    /// headers one types most.
    pub presets: &'static [(&'static str, &'static str)],
    /// A line of the list as text, shown while the text is empty (#43):
    /// `name: value` when not given.
    pub example: &'static str,
}

struct Row {
    enabled: bool,
    /// Type, required, format and enum. The row editors do not show them,
    /// and writing a value must not drop them.
    schema_type: String,
    required: Option<bool>,
    format: String,
    schema_enum: Vec<String>,
    key: Entity<InputState>,
    value: Entity<InputState>,
    description: Entity<InputState>,
    _subscriptions: [Subscription; 3],
}

/// Facts the text editor cannot spell, kept by key the way descriptions are.
struct KeptSchema {
    schema_type: String,
    required: Option<bool>,
    format: String,
    schema_enum: Vec<String>,
}

impl KeptSchema {
    fn of(kv: &KvParam) -> Self {
        Self {
            schema_type: kv.schema_type.clone(),
            required: kv.required,
            format: kv.format.clone(),
            schema_enum: kv.schema_enum.clone(),
        }
    }

    fn apply(&self, kv: &mut KvParam) {
        kv.schema_type = self.schema_type.clone();
        kv.required = self.required;
        kv.format = self.format.clone();
        kv.schema_enum = self.schema_enum.clone();
    }
}

fn kept_schemas(list: &[KvParam]) -> HashMap<String, KeptSchema> {
    list.iter()
        .filter(|kv| !kv.key.is_empty() && kv.schema_recorded())
        .map(|kv| (kv.key.clone(), KeptSchema::of(kv)))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KvActionsLayout {
    fixed_keys: bool,
    has_presets: bool,
    files: bool,
    show_undo: bool,
}

#[derive(Clone, Copy)]
struct TableLayout {
    tight: bool,
    key_ratio: f32,
    desc_ratio: Option<f32>,
    actions_width: Rems,
}

fn is_tight_table(width_rems: f32) -> bool {
    width_rems < TIGHT_TABLE_REMS
}

fn restore_row_index(deleted_index: usize, data_row_count: usize) -> usize {
    deleted_index.min(data_row_count)
}

fn any_description_present<S: AsRef<str>>(descriptions: impl IntoIterator<Item = S>) -> bool {
    descriptions.into_iter().any(|desc| !desc.as_ref().trim().is_empty())
}

fn description_column_width(collapsed: bool, has_descriptions: bool) -> Option<f32> {
    if collapsed {
        None
    } else if has_descriptions {
        Some(DESC_COL_RATIO)
    } else {
        Some(DESC_COL_COMPACT_RATIO)
    }
}

fn table_column_ratios(tight: bool, desc_ratio: Option<f32>) -> (f32, Option<f32>) {
    match desc_ratio {
        None if tight => (KEY_COL_TIGHT_RATIO, None),
        None => (KEY_COL_RATIO, None),
        Some(desc) if tight => (KEY_COL_TIGHT_WITH_DESC_RATIO, Some(desc.min(DESC_COL_COMPACT_RATIO))),
        Some(desc) => (KEY_COL_RATIO, Some(desc)),
    }
}

fn kv_actions_width(layout: KvActionsLayout) -> Rems {
    let header_icons = usize::from(layout.has_presets) + usize::from(!layout.fixed_keys);
    let row_icons = usize::from(layout.files) + usize::from(!layout.fixed_keys);
    let icon_slots = header_icons.max(row_icons);
    if icon_slots == 0 && !layout.show_undo {
        return rems(0.);
    }
    let icons_rem = (icon_slots as f32) * 1.75 + (icon_slots.saturating_sub(1) as f32) * 0.125;
    let undo_rem = if layout.show_undo { 4.25 } else { 0.0 };
    let undo_gap = if layout.show_undo && icon_slots > 0 { 0.125 } else { 0.0 };
    rems(icons_rem + undo_rem + undo_gap + 0.35)
}

fn lists_match_for_echo(current: &[KvParam], incoming: &[KvParam]) -> bool {
    if current == incoming {
        return true;
    }
    let kept_current: Vec<&KvParam> = current
        .iter()
        .filter(|kv| !kv.key.trim().is_empty() || !kv.value.trim().is_empty())
        .collect();
    kept_current.len() == incoming.len() && kept_current.into_iter().zip(incoming).all(|(a, b)| a == b)
}

/// The list as text, while it is edited so; parameter descriptions stay with
/// their keys across the round-trip (F10), and so does a recorded schema.
struct Bulk {
    text: Entity<EditorState>,
    descriptions: HashMap<String, String>,
    schemas: HashMap<String, KeptSchema>,
    _events: Subscription,
    _hints: Option<[Subscription; 2]>,
}

pub struct KvEditor {
    rows: Vec<Row>,
    bulk: Option<Bulk>,
    options: KvOptions,
    report: Option<Task<()>>,
    /// The most recently deleted row and its index, kept for header Undo.
    last_removed: Option<(usize, KvParam)>,
    /// User override for Description column visibility; `None` auto-hides on ultra-narrow tables.
    description_collapsed: Option<bool>,
    /// Last prepainted table width in pixels, used to adapt ultra-narrow layouts.
    width_px: Option<f32>,
    /// Where the values' template hints come from, in a list of templates.
    hints: Option<HintSource>,
    /// The hints open under a row's value.
    menu: Option<FieldHints>,
    /// Hints that wait for an answer a `get` path reads.
    hints_later: Option<Task<()>>,
}

impl EventEmitter<KvEvent> for KvEditor {}

impl KvEditor {
    pub fn new(list: &[KvParam], options: KvOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self {
            rows: Vec::new(),
            bulk: None,
            options,
            report: None,
            last_removed: None,
            description_collapsed: None,
            width_px: None,
            hints: None,
            menu: None,
            hints_later: None,
        };
        editor.set_list(list, window, cx);
        editor
    }

    /// Values are templates: typing `{{` in one offers the hints.
    pub fn hints(mut self, source: HintSource) -> Self {
        self.hints = Some(source);
        self
    }

    /// F9: whether rows offer a file picker (multipart), updated when a
    /// request is reloaded in place.
    pub fn set_files(&mut self, files: bool, cx: &mut Context<Self>) {
        self.options.files = files;
        cx.notify();
    }

    /// Shows `list` in place of what the rows hold, without reporting it.
    pub fn set_list(&mut self, list: &[KvParam], window: &mut Window, cx: &mut Context<Self>) {
        let preserve_undo = self.bulk.is_none() && lists_match_for_echo(&self.list(cx), list);
        if let Some(bulk) = &mut self.bulk {
            bulk.descriptions = list
                .iter()
                .filter(|kv| !kv.key.is_empty() && !kv.description.is_empty())
                .map(|kv| (kv.key.clone(), kv.description.clone()))
                .collect();
            bulk.schemas = kept_schemas(list);
            let text = kv_text(list);
            bulk.text.update(cx, |editor, cx| editor.set_value(text, window, cx));
        }
        self.rows.clear();
        for kv in list {
            self.push_row(kv, window, cx);
        }
        if !self.options.fixed_keys {
            self.push_row(
                &KvParam {
                    enabled: true,
                    ..Default::default()
                },
                window,
                cx,
            );
        }
        self.report = None;
        if !preserve_undo {
            self.last_removed = None;
        }
        self.menu = None;
        self.hints_later = None;
        cx.notify();
    }

    /// What the three columns are called (F10).
    fn labels(&self) -> (String, String, String) {
        (
            t!("editor.key").to_string(),
            t!("editor.value").to_string(),
            t!("docs.description").to_string(),
        )
    }

    fn push_row(&mut self, kv: &KvParam, window: &mut Window, cx: &mut Context<Self>) {
        let (key_label, value_label, description_label) = self.labels();
        // UI-2: a distinct placeholder on the key field so the blank row at
        // the bottom does not read as a second copy of the table header.
        let key_placeholder = if self.options.fixed_keys {
            key_label
        } else {
            t!("editor.add_key").to_string()
        };
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(key_placeholder)
                .default_value(kv.key.clone())
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(value_label)
                .default_value(kv.value.clone())
        });
        let description = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(description_label)
                .default_value(kv.description.clone())
        });
        let watch_key = cx.subscribe_in(&key, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) && !this.options.fixed_keys {
                this.edited(window, cx);
            }
        });
        let watch_value = cx.subscribe_in(
            &value,
            window,
            |this, value, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.edited(window, cx);
                    this.refresh_hints(value, cx);
                }
                InputEvent::Blur => this.close_hints(value, cx),
                _ => {}
            },
        );
        let watch_description = cx.subscribe_in(&description, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.edited(window, cx);
            }
        });
        let subscriptions = [watch_key, watch_value, watch_description];
        self.rows.push(Row {
            enabled: kv.enabled,
            schema_type: kv.schema_type.clone(),
            required: kv.required,
            format: kv.format.clone(),
            schema_enum: kv.schema_enum.clone(),
            key,
            value,
            description,
            _subscriptions: subscriptions,
        });
    }

    fn row_param(&self, row: &Row, cx: &gpui_kit::App) -> KvParam {
        KvParam {
            key: row.key.read(cx).value().to_string(),
            value: row.value.read(cx).value().to_string(),
            enabled: row.enabled,
            description: row.description.read(cx).value().to_string(),
            schema_type: row.schema_type.clone(),
            required: row.required,
            format: row.format.clone(),
            schema_enum: row.schema_enum.clone(),
        }
    }

    fn data_row_count(&self) -> usize {
        if self.options.fixed_keys {
            self.rows.len()
        } else {
            self.rows.len().saturating_sub(1)
        }
    }

    fn width_rems(&self, window: &Window) -> f32 {
        let rem = f32::from(window.rem_size()).max(12.0);
        let width_px = self.width_px.unwrap_or_else(|| f32::from(window.viewport_size().width));
        width_px / rem
    }

    fn is_description_collapsed(&self, tight: bool) -> bool {
        self.description_collapsed.unwrap_or(tight)
    }

    fn description_width_for(&self, tight: bool, cx: &gpui_kit::App) -> Option<f32> {
        let collapsed = self.is_description_collapsed(tight);
        let has_descriptions =
            !collapsed && any_description_present(self.rows.iter().map(|row| row.description.read(cx).value()));
        description_column_width(collapsed, has_descriptions)
    }

    fn toggle_description(&mut self, window: &Window, cx: &mut Context<Self>) {
        let tight = is_tight_table(self.width_rems(window));
        self.description_collapsed = Some(!self.is_description_collapsed(tight));
        cx.notify();
    }

    /// The rows as a list; the blank last one is not part of it.
    pub fn list(&self, cx: &gpui_kit::App) -> Vec<KvParam> {
        if let Some(bulk) = &self.bulk {
            return kv_from_text(&bulk.text.read(cx).value())
                .into_iter()
                .map(|mut kv| {
                    if let Some(description) = bulk.descriptions.get(&kv.key) {
                        kv.description = description.clone();
                    }
                    if let Some(schema) = bulk.schemas.get(&kv.key) {
                        schema.apply(&mut kv);
                    }
                    kv
                })
                .collect();
        }
        self.rows
            .iter()
            .map(|row| self.row_param(row, cx))
            .filter(|kv| !kv.key.is_empty() || !kv.value.is_empty())
            .collect()
    }

    fn edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Typing in the blank row makes the next one.
        if !self.options.fixed_keys
            && let Some(last) = self.rows.last()
            && (!last.key.read(cx).value().is_empty()
                || !last.value.read(cx).value().is_empty()
                || !last.description.read(cx).value().is_empty())
        {
            self.push_row(
                &KvParam {
                    enabled: true,
                    ..Default::default()
                },
                window,
                cx,
            );
        }
        self.report_later(cx);
    }

    /// The hints for `value`'s caret, under its row. Ones that wait for an
    /// answer show once it is read, if the field still reads the same.
    fn refresh_hints(&mut self, value: &Entity<InputState>, cx: &mut Context<Self>) {
        let Some(source) = self.hints.clone() else { return };
        let Some(row) = self.rows.iter().position(|row| &row.value == value) else {
            return;
        };
        let (text, caret) = {
            let input = value.read(cx);
            (input.value().to_string(), input.cursor())
        };
        self.hints_later = None;
        match source.hints(&text, caret, cx) {
            Hints::Now(hints) => self.menu = FieldHints::new(row, hints),
            Hints::Later(hints) => {
                // Not the last list, while this one is read.
                self.menu = None;
                let value = value.downgrade();
                self.hints_later = Some(cx.spawn(async move |this, cx| {
                    let hints = hints.await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(value) = value.upgrade() else { return };
                        let input = value.read(cx);
                        if input.value().as_ref() != text || input.cursor() != caret {
                            return;
                        }
                        let row = this.rows.iter().position(|row| row.value == value);
                        this.menu = row.and_then(|row| FieldHints::new(row, hints));
                        cx.notify();
                    });
                }));
            }
        }
        cx.notify();
    }

    fn close_hints(&mut self, value: &Entity<InputState>, cx: &mut Context<Self>) {
        let open = self.menu.as_ref().map(|menu| menu.field);
        if open.is_some_and(|row| self.rows.get(row).is_some_and(|row| &row.value == value)) {
            self.menu = None;
            cx.notify();
        }
    }

    /// The keys the open hints take before their field does.
    fn hint_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        let row = menu.field;
        match menu.key(event) {
            HintKey::Moved => cx.stop_propagation(),
            HintKey::Choose(hint) => {
                cx.stop_propagation();
                self.choose_hint(row, hint, window, cx);
            }
            HintKey::Close => {
                cx.stop_propagation();
                self.menu = None;
            }
            HintKey::Leave => self.menu = None,
            HintKey::Pass => return,
        }
        cx.notify();
    }

    fn choose_hint(
        &mut self,
        row: usize,
        hint: cyberapi_core::template_hints::Hint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if let Some(value) = self.rows.get(row).map(|row| row.value.clone()) {
            // Written, the field's change opens what comes next, a
            // variable after `value(`.
            template_hints::apply(&value, &hint, window, cx);
        }
        cx.notify();
    }

    fn report_later(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.report = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPORT_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                let list = this.list(cx);
                cx.emit(KvEvent::Changed(list));
            });
        }));
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(index) {
            row.enabled = !row.enabled;
            self.report_later(cx);
        }
    }

    fn toggle_required(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(index) {
            row.required = match row.required {
                Some(true) => Some(false),
                _ => Some(true),
            };
            self.report_later(cx);
        }
    }

    /// F4.10: removes the row immediately and holds it for one-click header undo.
    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.options.fixed_keys || index + 1 >= self.rows.len() {
            return;
        }
        let removed = self.row_param(&self.rows[index], cx);
        self.rows.remove(index);
        self.last_removed = Some((index, removed));
        self.menu = None;
        self.hints_later = None;
        self.report_later(cx);
    }

    /// Restores the last removed row at its clamped index with all metadata intact.
    fn undo_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, kv)) = self.last_removed.take() else {
            return;
        };
        let insert_at = restore_row_index(index, self.data_row_count());
        self.push_row(&kv, window, cx);
        if let Some(row) = self.rows.pop() {
            self.rows.insert(insert_at, row);
        }
        self.menu = None;
        self.hints_later = None;
        self.report_later(cx);
    }

    /// A preset row, before the blank one, its value's end taking the keys:
    /// the rest of it is the reader's to type.
    fn add_preset(&mut self, key: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.rows.len().saturating_sub(1);
        self.push_row(
            &KvParam {
                key: key.into(),
                value: value.into(),
                enabled: true,
                ..Default::default()
            },
            window,
            cx,
        );
        if let Some(row) = self.rows.pop() {
            let input = row.value.downgrade();
            self.rows.insert(at, row);
            // Once the row is drawn: a field not drawn yet loses focus.
            window.on_next_frame(move |window, cx| {
                if let Some(input) = input.upgrade() {
                    input.update(cx, |input, cx| {
                        // The presets' values are ASCII: characters are columns.
                        let end = input.value().chars().count() as u32;
                        input.set_cursor_position(Position::new(0, end), window, cx);
                    });
                }
            });
        }
        self.report_later(cx);
    }

    /// From rows to text and back; the text, read, becomes the rows.
    fn toggle_bulk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.is_some() {
            let list = self.list(cx);
            self.bulk = None;
            self.set_list(&list, window, cx);
            // What was typed last may not have been reported yet.
            self.report_later(cx);
            return;
        }
        let current = self.list(cx);
        let descriptions = current
            .iter()
            .filter(|kv| !kv.key.is_empty() && !kv.description.is_empty())
            .map(|kv| (kv.key.clone(), kv.description.clone()))
            .collect();
        let schemas = kept_schemas(&current);
        let text = kv_text(&current);
        let hints = self.hints.clone();
        let example = match self.options.example {
            "" => "name: value",
            example => example,
        };
        let text = cx.new(|cx| {
            let mut text = EditorState::new(window, cx)
                .language("text")
                .soft_wrap(true)
                .placeholder(example)
                .default_value(text);
            if let Some(source) = &hints {
                template_hints::complete_in(&mut text, source);
            }
            text
        });
        text.update(cx, |text, cx| text.focus(window, cx));
        let events = cx.subscribe(&text, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.report_later(cx);
            }
        });
        let follow = hints.map(|_| template_hints::watch(&text, window, cx));
        self.bulk = Some(Bulk {
            text,
            descriptions,
            schemas,
            _events: events,
            _hints: follow,
        });
        self.last_removed = None;
        self.menu = None;
        self.hints_later = None;
        cx.notify();
    }

    /// F4.8: a file for a multipart field, as `file://` and its path. A page
    /// (F9b) keeps the bytes itself and stores a marker that is not a path.
    fn pick_file(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if this_build::picks_page_files() {
            let picked = this_build::pick_file_bytes();
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Some(picked)) = picked.await else {
                    return;
                };
                let _ = this.update_in(cx, |this, window, cx| match picked {
                    this_build::PageFile::TooBig => {
                        window.push_notification(Notification::warning(t!("editor.file_too_big").to_string()), cx);
                    }
                    this_build::PageFile::Chosen { marker } => {
                        if let Some(row) = this.rows.get(index) {
                            if row.key.read(cx).value().trim().is_empty() {
                                row.key.update(cx, |input, cx| input.set_value("file", window, cx));
                            }
                            row.value.update(cx, |input, cx| input.set_value(marker, window, cx));
                            this.edited(window, cx);
                        }
                    }
                });
            })
            .detach();
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(row) = this.rows.get(index) {
                    if row.key.read(cx).value().trim().is_empty() {
                        row.key.update(cx, |input, cx| input.set_value("file", window, cx));
                    }
                    let value = format!("file://{}", path.display());
                    row.value.update(cx, |input, cx| input.set_value(value, window, cx));
                    this.edited(window, cx);
                }
            });
        })
        .detach();
    }

    fn render_bulk(&self, bulk: &Bulk, toggle: Button, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let bulk_text = bulk.text.clone();
        v_flex()
            .key_context(KEY_CONTEXT)
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .child(
                h_flex()
                    .min_h(px(26.))
                    .h(rems(1.86))
                    .pl_2()
                    .pr_0p5()
                    .bg(theme.muted)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().child(t!("editor.bulk_hint").to_string()))
                    .child(toggle),
            )
            .child(
                div()
                    .h(px(240.))
                    .border_t_1()
                    .border_color(theme.border)
                    .on_action(move |_: &ToggleComment, window, cx| {
                        bulk_text.update(cx, |editor, cx| {
                            let text = editor.value().to_string();
                            let selected = editor.selected_range();
                            let (range, replacement, next_selection) = send::toggle_line_comment(&text, selected, "//");
                            editor.set_selected_range(range, cx);
                            editor.replace(replacement, window, cx);
                            editor.set_selected_range(next_selection, cx);
                        });
                    })
                    .child(Editor::new(&bulk.text).w_full().h_full().bordered(false)),
            )
            .into_any_element()
    }

    fn render_header_actions(&self, actions_width: Rems, toggle: Button, cx: &mut Context<Self>) -> AnyElement {
        let fixed_keys = self.options.fixed_keys;
        let undo = (!fixed_keys && self.last_removed.is_some()).then(|| {
            super::design::compact_button(Button::new("kv-undo").ghost().compact())
                .icon(gpui_kit::assets::IconName::Undo2)
                .label(t!("undo.undo").to_string())
                .tooltip(t!("editor.kv_undo_tooltip").to_string())
                .on_click(cx.listener(|this, _, window, cx| this.undo_remove(window, cx)))
        });
        let presets = (!self.options.presets.is_empty()).then(|| {
            let (view, presets) = (cx.entity().downgrade(), self.options.presets);
            super::design::compact_icon_button(Button::new("kv-presets").ghost())
                .icon(gpui_kit::assets::IconName::ListPlus)
                .tooltip(t!("editor.common_headers").to_string())
                .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |menu, _, _| {
                    presets.iter().fold(menu, |menu, (key, value)| {
                        let view = view.clone();
                        menu.item(
                            PopupMenuItem::new(format!("{key}: {value}")).on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| this.add_preset(key, value, window, cx));
                            }),
                        )
                    })
                })
        });
        h_flex()
            .w(actions_width)
            .flex_none()
            .justify_end()
            .items_center()
            .gap_0p5()
            .pr_0p5()
            .children(undo)
            .children(presets)
            .when(!fixed_keys, |this| this.child(toggle))
            .into_any_element()
    }

    fn render_header(&self, layout: TableLayout, toggle: Button, cx: &mut Context<Self>) -> AnyElement {
        let (key_label, value_label, description_label) = self.labels();
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let cell = move || div().h_full().flex().items_center().border_l_1().border_color(border);
        h_flex()
            .min_h(px(28.))
            .h(rems(2.0))
            .bg(theme.muted)
            .text_xs()
            .text_color(muted)
            .child(
                div()
                    .when(layout.tight, |el| el.w_6())
                    .when(!layout.tight, |el| el.w_8())
                    .flex_none(),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        cell()
                            .w(relative(layout.key_ratio))
                            .min_w_0()
                            .flex_none()
                            .overflow_hidden()
                            .when(layout.tight, |el| el.px_1())
                            .when(!layout.tight, |el| el.px_2())
                            .child(div().min_w_0().overflow_hidden().child(super::ellipsis_text(key_label))),
                    )
                    .child(
                        cell()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .when(layout.tight, |el| el.pl_1())
                            .when(!layout.tight, |el| el.pl_2())
                            .when(layout.desc_ratio.is_some(), |cell| {
                                cell.when(layout.tight, |c| c.pr_1()).when(!layout.tight, |c| c.pr_2())
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(super::ellipsis_text(value_label)),
                            )
                            .when(layout.desc_ratio.is_none(), |cell| {
                                cell.pr_0p5().justify_between().gap_0p5().child(
                                    super::design::compact_icon_button(Button::new("kv-toggle-desc").ghost())
                                        .icon(IconName::PanelRightOpen)
                                        .tooltip(t!("editor.show_description").to_string())
                                        .on_click(
                                            cx.listener(|this, _, window, cx| this.toggle_description(window, cx)),
                                        ),
                                )
                            }),
                    )
                    .when_some(layout.desc_ratio, |row, ratio| {
                        row.child(
                            cell()
                                .w(relative(ratio))
                                .min_w_0()
                                .flex_none()
                                .overflow_hidden()
                                .pl_1p5()
                                .pr_0p5()
                                .justify_between()
                                .gap_0p5()
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(super::ellipsis_text(description_label)),
                                )
                                .child(
                                    super::design::compact_icon_button(Button::new("kv-toggle-desc").ghost())
                                        .icon(IconName::PanelRightClose)
                                        .tooltip(t!("editor.hide_description").to_string())
                                        .on_click(
                                            cx.listener(|this, _, window, cx| this.toggle_description(window, cx)),
                                        ),
                                ),
                        )
                    }),
            )
            .when(layout.actions_width != rems(0.), |bar| {
                bar.child(self.render_header_actions(layout.actions_width, toggle, cx))
            })
            .into_any_element()
    }

    fn render_required_badge(&self, index: usize, row: &Row, tight: bool, cx: &mut Context<Self>) -> AnyElement {
        let fixed_keys = self.options.fixed_keys;
        let theme = cx.theme();
        let (muted, warning) = (theme.muted_foreground, theme.warning);
        let is_required = if fixed_keys {
            row.required.unwrap_or(true)
        } else {
            row.required == Some(true)
        };
        let req_label = if is_required {
            t!("docs.required")
        } else {
            t!("docs.optional")
        };
        let req_tip = if row.schema_type.trim().is_empty() {
            req_label.to_string()
        } else {
            format!("{} · {req_label}", row.schema_type.trim())
        };
        div()
            .id(("kv-required", index))
            .flex_none()
            .when(tight, |el| el.px_0p5())
            .when(!tight, |el| el.px_1p5())
            .text_xs()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(if is_required { warning } else { muted.opacity(0.35) })
            .when(!fixed_keys, |el| {
                let wash = super::design::active_wash(cx);
                el.rounded_sm()
                    .hover(|s| s.text_color(if is_required { warning } else { muted.opacity(0.8) }))
                    .active(move |s| s.bg(wash))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_required(index, cx)))
            })
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(req_tip.clone()).build(window, cx))
            .child("*")
            .into_any_element()
    }

    fn render_row_cells(
        &self,
        index: usize,
        row: &Row,
        blank: bool,
        layout: TableLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fixed_keys = self.options.fixed_keys;
        let (menu, view) = (self.menu.as_ref(), cx.entity().downgrade());
        let border = cx.theme().border;
        let cell = move || div().h_full().flex().items_center().border_l_1().border_color(border);
        let has_menu = menu.is_some_and(|menu| menu.field == index);
        let value_tip = (!has_menu)
            .then(|| {
                let val = row.value.read(cx).value();
                self.hints.as_ref().and_then(|source| source.preview_tooltip(&val, cx))
            })
            .flatten();
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(!blank && !row.enabled, |this| this.opacity(0.45))
            .child(
                cell()
                    .w(relative(layout.key_ratio))
                    .min_w_0()
                    .flex_none()
                    .overflow_hidden()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&row.key)
                                .small()
                                .appearance(false)
                                .disabled(fixed_keys)
                                .when(layout.tight, |input| input.px_1()),
                        ),
                    )
                    .when(!blank, |this| {
                        this.child(self.render_required_badge(index, row, layout.tight, cx))
                    }),
            )
            .child(
                cell()
                    .id(("kv-value-cell", index))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .relative()
                    .when_some(value_tip, |cell, tip| {
                        cell.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                        })
                    })
                    .child(
                        Input::new(&row.value)
                            .small()
                            .appearance(false)
                            .when(layout.tight, |input| input.px_1()),
                    )
                    .when_some(menu.filter(|menu| menu.field == index), |cell, menu| {
                        let view = view.clone();
                        cell.capture_key_down(
                            cx.listener(|this, event: &KeyDownEvent, window, cx| this.hint_key(event, window, cx)),
                        )
                        .child(menu.render(
                            move |hint, window, cx| {
                                let _ = view.update(cx, |this, cx| this.choose_hint(index, hint, window, cx));
                            },
                            cx,
                        ))
                    }),
            )
            .when_some(layout.desc_ratio, |row_cells, ratio| {
                let desc = row.description.read(cx).value().to_string();
                row_cells.child(
                    cell()
                        .id(("kv-desc-cell", index))
                        .w(relative(ratio))
                        .min_w_0()
                        .flex_none()
                        .overflow_hidden()
                        .pr_1()
                        .when(!desc.trim().is_empty(), |cell| {
                            cell.tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(desc.clone()).build(window, cx)
                            })
                        })
                        .child(Input::new(&row.description).small().appearance(false)),
                )
            })
            .into_any_element()
    }

    fn render_row(&self, index: usize, row: &Row, layout: TableLayout, cx: &mut Context<Self>) -> AnyElement {
        let fixed_keys = self.options.fixed_keys;
        let blank = !fixed_keys && index + 1 == self.rows.len();
        let files = self.options.files && (this_build::reads_files() || this_build::picks_page_files());
        let file_value = files.then(|| row.value.read(cx).value().to_string()).and_then(|value| {
            if let Some(path) = value.strip_prefix("file://") {
                return Some(path.to_string());
            }
            cyberapi_core::send::page_file(&value).map(|(_, name)| t!("editor.page_file", name = name).to_string())
        });
        let remove = super::design::compact_icon_button(Button::new(("kv-remove", index)).ghost())
            .icon(IconName::Close)
            .tooltip(SharedString::from(t!("common.delete").to_string()))
            .on_click(cx.listener(move |this, _, _, cx| this.remove(index, cx)));
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        h_flex()
            .id(("kv-row", index))
            .min_h(px(30.))
            .h(rems(2.14))
            .items_center()
            .border_t_1()
            .border_color(border)
            .when(!blank, |this| {
                this.on_action(cx.listener(move |this, _: &ToggleComment, _, cx| {
                    this.toggle(index, cx);
                }))
            })
            .child(
                div()
                    .when(layout.tight, |el| el.w_6())
                    .when(!layout.tight, |el| el.w_8())
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!blank, |this| {
                        this.child(
                            Checkbox::new(("kv-enabled", index))
                                .checked(row.enabled)
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx))),
                        )
                    })
                    .when(blank, |this| {
                        this.child(Icon::new(IconName::Plus).xsmall().text_color(muted.opacity(0.6)))
                    }),
            )
            .child(self.render_row_cells(index, row, blank, layout, cx))
            .when(layout.actions_width != rems(0.), |row_el| {
                row_el.child(
                    h_flex()
                        .w(layout.actions_width)
                        .flex_none()
                        .justify_end()
                        .items_center()
                        .gap_0p5()
                        .pr_0p5()
                        .when(files, |this| {
                            let tip = match file_value.as_deref() {
                                Some(path) if !path.trim().is_empty() => path.to_string(),
                                _ => t!("editor.choose_file").to_string(),
                            };
                            this.child(
                                super::design::compact_icon_button(Button::new(("kv-file", index)).ghost())
                                    .icon(gpui_kit::assets::IconName::Paperclip)
                                    .selected(file_value.is_some())
                                    .tooltip(tip)
                                    .on_click(
                                        cx.listener(move |this, _, window, cx| this.pick_file(index, window, cx)),
                                    ),
                            )
                        })
                        .when(!blank && !fixed_keys, |this| this.child(remove)),
                )
            })
            .into_any_element()
    }
}

impl Render for KvEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = super::design::compact_icon_button(Button::new("kv-bulk").ghost())
            .icon(if self.bulk.is_some() {
                gpui_kit::assets::IconName::Table
            } else {
                gpui_kit::assets::IconName::FileText
            })
            .tooltip(if self.bulk.is_some() {
                t!("editor.table_edit").to_string()
            } else {
                t!("editor.bulk_edit").to_string()
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_bulk(window, cx)));
        if let Some(bulk) = &self.bulk {
            return self.render_bulk(bulk, toggle, cx);
        }
        let tight = is_tight_table(self.width_rems(window));
        let (key_ratio, desc_ratio) = table_column_ratios(tight, self.description_width_for(tight, cx));
        let files = self.options.files && (this_build::reads_files() || this_build::picks_page_files());
        let show_undo = !self.options.fixed_keys && self.last_removed.is_some();
        let actions_width = kv_actions_width(KvActionsLayout {
            fixed_keys: self.options.fixed_keys,
            has_presets: !self.options.presets.is_empty(),
            files,
            show_undo,
        });
        let layout = TableLayout {
            tight,
            key_ratio,
            desc_ratio,
            actions_width,
        };
        let border = cx.theme().border;
        let radius = cx.theme().radius;
        let state = cx.entity().downgrade();
        let width_probe = gpui_kit::canvas(
            move |bounds, window, cx| {
                let width_px = f32::from(bounds.size.width);
                if width_px <= 0.0 {
                    return;
                }
                let rem = f32::from(window.rem_size()).max(12.0);
                let _ = state.update(cx, |this, cx| {
                    let prev_tight = this.width_px.map(|w| is_tight_table(w / rem));
                    let next_tight = is_tight_table(width_px / rem);
                    if this.width_px.is_none_or(|prev| (prev - width_px).abs() > 1.0) {
                        this.width_px = Some(width_px);
                        if prev_tight != Some(next_tight) {
                            cx.notify();
                        }
                    }
                });
            },
            |_, _, _, _| {},
        )
        .w_full()
        .h_0();
        let header = self.render_header(layout, toggle, cx);
        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| self.render_row(index, row, layout, cx))
            .collect();
        v_flex()
            .key_context(KEY_CONTEXT)
            .rounded(radius)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(width_probe)
            .child(header)
            .children(rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};

    fn open_kv(
        cx: &mut TestAppContext,
        initial: &[KvParam],
        width: f32,
        rem: f32,
        echo: bool,
    ) -> (AnyWindowHandle, Entity<KvEditor>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::views::workspace::bind_keys(cx);
        });
        let initial = initial.to_vec();
        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(width), px(400.)), |window, cx| {
                window.set_rem_size(px(rem));
                let kv = cx.new(|cx| KvEditor::new(&initial, KvOptions::default(), window, cx));
                if echo {
                    cx.subscribe_in(&kv, window, |_, kv, KvEvent::Changed(list), window, cx| {
                        kv.update(cx, |kv, cx| kv.set_list(list, window, cx));
                    })
                    .detach();
                }
                editor = Some(kv.clone());
                Root::new(kv, window, cx)
            })
            .into();
        (window, editor.expect("kv editor built"))
    }

    #[gpui_kit::test]
    async fn ctrl_slash_toggles_focused_row_and_ignores_blank_row(cx: &mut TestAppContext) {
        let initial = [
            KvParam {
                key: "page".into(),
                value: "1".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "limit".into(),
                value: "20".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        let (window, editor) = open_kv(cx, &initial, 800., 16., false);

        for (row_idx, pick_field) in [(0, "value"), (0, "key"), (1, "desc")] {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let row = &editor.read(cx).rows[row_idx];
                let field = match pick_field {
                    "value" => row.value.clone(),
                    "key" => row.key.clone(),
                    _ => row.description.clone(),
                };
                field.update(cx, |input, cx| input.focus(window, cx));
                window.render_frame(cx);
                window.press("secondary-/", cx);
            })
            .expect("window open");
        }
        let list = cx.read(|cx| editor.read(cx).list(cx));
        assert!(list[0].enabled && !list[1].enabled);

        cx.update_window(window, |_, window, cx| {
            let blank_key = editor.read(cx).rows[2].key.clone();
            blank_key.update(cx, |input, cx| input.focus(window, cx));
            window.render_frame(cx);
            window.press("secondary-/", cx);
        })
        .expect("window open");
        assert!(cx.read(|cx| editor.read(cx).rows[2].enabled));
    }

    #[gpui_kit::test]
    async fn ctrl_slash_toggles_comment_in_bulk_mode(cx: &mut TestAppContext) {
        let initial = [
            KvParam {
                key: "X-A".into(),
                value: "1".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "X-B".into(),
                value: "2".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        let (window, editor) = open_kv(cx, &initial, 800., 16., false);

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |kv, cx| kv.toggle_bulk(window, cx));
            window.render_frame(cx);
            let bulk_text = editor.read(cx).bulk.as_ref().expect("bulk mode").text.clone();
            bulk_text.update(cx, |input, cx| {
                input.focus(window, cx);
                input.set_selected_range(0..0, cx);
            });
            window.render_frame(cx);
            window.press("secondary-/", cx);
        })
        .expect("window open");

        let list = cx.read(|cx| editor.read(cx).list(cx));
        assert!(!list[0].enabled && list[1].enabled);
    }

    #[gpui_kit::test]
    async fn bulk_editor_search_appends_typed_characters_without_reselecting(cx: &mut TestAppContext) {
        let initial = [
            KvParam {
                key: "X-A".into(),
                value: "1".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "X-B".into(),
                value: "2".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        let (window, editor) = open_kv(cx, &initial, 800., 16., false);

        let bulk_text = cx
            .update_window(window, |_, window, cx| {
                editor.update(cx, |kv, cx| kv.toggle_bulk(window, cx));
                window.render_frame(cx);
                let bulk_text = editor.read(cx).bulk.as_ref().expect("bulk mode").text.clone();
                let bulk_id = ("input", bulk_text.entity_id());
                bulk_text.update(cx, |input, cx| input.open_search(false, cx));
                window.render_frame(cx);
                window.click_at(bulk_id, gpui_kit::point(px(40.), px(20.)), cx);
                window.input("X-", cx);
                bulk_text
            })
            .expect("window open");

        assert_eq!(cx.read(|cx| bulk_text.read(cx).search_session().query.clone()), "X-");
    }

    #[test]
    fn restore_row_index_clamps_to_data_rows() {
        assert_eq!(restore_row_index(0, 2), 0);
        assert_eq!(restore_row_index(1, 2), 1);
        assert_eq!(restore_row_index(5, 2), 2);
        assert_eq!(restore_row_index(3, 0), 0);
    }

    #[test]
    fn description_column_state_compacts_and_collapses() {
        assert!(!any_description_present(["", "   "]));
        assert!(any_description_present(["", "Page number"]));
        assert_eq!(description_column_width(false, false), Some(0.18));
        assert_eq!(description_column_width(false, true), Some(0.28));
        assert_eq!(description_column_width(true, false), None);
        assert_eq!(description_column_width(true, true), None);
        assert_eq!(table_column_ratios(false, Some(0.18)), (0.28, Some(0.18)));
        assert_eq!(table_column_ratios(true, None), (0.40, None));
        assert_eq!(table_column_ratios(true, Some(0.28)), (0.34, Some(0.18)));

        let base = KvActionsLayout {
            fixed_keys: true,
            has_presets: false,
            files: false,
            show_undo: false,
        };
        assert_eq!(kv_actions_width(base), rems(0.));
        assert_eq!(
            kv_actions_width(KvActionsLayout {
                fixed_keys: false,
                ..base
            }),
            rems(2.1)
        );
        assert_eq!(
            kv_actions_width(KvActionsLayout {
                fixed_keys: false,
                has_presets: true,
                ..base
            }),
            rems(3.975)
        );
        assert!(
            kv_actions_width(KvActionsLayout {
                fixed_keys: false,
                has_presets: true,
                show_undo: true,
                ..base
            })
            .0 > 6.0
        );
    }

    #[test]
    fn lists_match_for_echo_detects_unchanged_and_kept_echoes() {
        let a = KvParam {
            key: "X-Test".into(),
            value: "1".into(),
            enabled: true,
            ..Default::default()
        };
        let blank_ws = KvParam {
            key: "  ".into(),
            value: "".into(),
            enabled: true,
            ..Default::default()
        };
        assert!(lists_match_for_echo(std::slice::from_ref(&a), std::slice::from_ref(&a)));
        assert!(lists_match_for_echo(&[a.clone(), blank_ws], std::slice::from_ref(&a)));
        assert!(!lists_match_for_echo(
            std::slice::from_ref(&a),
            &[KvParam {
                value: "2".into(),
                ..a.clone()
            }]
        ));
    }

    #[gpui_kit::test]
    async fn single_click_delete_and_undo_survives_changed_echo_and_restores_metadata(cx: &mut TestAppContext) {
        let initial = [
            KvParam {
                key: "page".into(),
                value: "1".into(),
                enabled: false,
                description: "Page index".into(),
                schema_type: "integer".into(),
                required: Some(true),
                format: "int32".into(),
                schema_enum: vec!["1".into(), "2".into()],
            },
            KvParam {
                key: "limit".into(),
                value: "20".into(),
                enabled: true,
                ..Default::default()
            },
        ];
        let (window, editor) = open_kv(cx, &initial, 800., 16., true);

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |kv, cx| kv.remove(0, cx));
            window.render_frame(cx);
        })
        .expect("window open");
        assert_eq!(cx.read(|cx| editor.read(cx).list(cx)).len(), 1);
        assert!(cx.read(|cx| editor.read(cx).last_removed.is_some()));

        cx.executor().advance_clock(REPORT_DELAY);
        cx.run_until_parked();
        assert!(cx.read(|cx| editor.read(cx).last_removed.is_some()));

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |kv, cx| {
                kv.remove(0, cx);
                kv.last_removed = Some((5, initial[0].clone()));
                kv.undo_remove(window, cx);
            });
            window.render_frame(cx);
        })
        .expect("window open");
        assert_eq!(cx.read(|cx| editor.read(cx).list(cx)), vec![initial[0].clone()]);
        assert!(cx.read(|cx| editor.read(cx).last_removed.is_none()));

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |kv, cx| {
                kv.remove(0, cx);
                kv.set_list(&initial[1..], window, cx);
            });
        })
        .expect("window open");
        assert!(cx.read(|cx| editor.read(cx).last_removed.is_none()));
    }

    #[gpui_kit::test]
    async fn description_column_compacts_toggles_and_adapts_at_240px_18px(cx: &mut TestAppContext) {
        let empty_desc = [KvParam {
            key: "Authorization".into(),
            value: "Bearer {{token}}".into(),
            enabled: true,
            ..Default::default()
        }];
        let (window, editor) = open_kv(cx, &empty_desc, 800., 16., false);

        assert_eq!(
            cx.read(|cx| editor.read(cx).description_width_for(false, cx)),
            Some(0.18)
        );
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |kv, cx| kv.toggle_description(window, cx));
            window.render_frame(cx);
        })
        .expect("window open");
        assert_eq!(cx.read(|cx| editor.read(cx).description_width_for(false, cx)), None);

        let with_desc = [KvParam {
            key: "order_id".into(),
            value: "12345".into(),
            enabled: true,
            description: "Order identifier".into(),
            ..Default::default()
        }];
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |kv, cx| {
                kv.toggle_description(window, cx);
                kv.set_list(&with_desc, window, cx);
            });
        })
        .expect("window open");
        assert_eq!(
            cx.read(|cx| editor.read(cx).description_width_for(false, cx)),
            Some(0.28)
        );
        assert_eq!(cx.read(|cx| editor.read(cx).list(cx)), with_desc);

        // At 240px + 18px rem size, Description auto-collapses so Key and Value stay legible.
        let (narrow_window, narrow_editor) = open_kv(cx, &with_desc, 240., 18., false);
        let (key_id, val_id, desc_id) = cx.read(|cx| {
            let row = &narrow_editor.read(cx).rows[0];
            (
                ("input", row.key.entity_id()),
                ("input", row.value.entity_id()),
                ("input", row.description.entity_id()),
            )
        });
        cx.update_window(narrow_window, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.find_all(desc_id).is_empty());
            let key_bounds = window.find(key_id).bounds();
            let val_bounds = window.find(val_id).bounds();
            assert!(key_bounds.size.width >= px(40.), "key input width: {key_bounds:?}");
            assert!(val_bounds.size.width >= px(70.), "value input width: {val_bounds:?}");
            narrow_editor.update(cx, |kv, cx| kv.toggle_description(window, cx));
            window.render_frame(cx);
            assert_eq!(window.find_all(desc_id).len(), 1);
        })
        .expect("narrow window open");
    }

    #[gpui_kit::test]
    async fn compact_header_and_row_actions_fit_at_14px_and_18px_without_clipping(cx: &mut TestAppContext) {
        use gpui_kit::component::Theme;

        let initial = [
            KvParam {
                key: "Authorization".into(),
                value: "Bearer token".into(),
                enabled: true,
                description: "Auth header".into(),
                ..Default::default()
            },
            KvParam {
                key: "X-Trace".into(),
                value: "1".into(),
                enabled: true,
                description: "Trace".into(),
                ..Default::default()
            },
        ];
        let options = KvOptions {
            files: true,
            presets: &[("Accept", "application/json")],
            ..Default::default()
        };

        for (font_px, win_w) in [(14., 800.), (18., 800.), (18., 460.)] {
            cx.update(|cx| {
                gpui_kit::init(cx);
                crate::views::workspace::bind_keys(cx);
                Theme::update(cx, |theme| theme.font_size = px(font_px));
            });
            let mut editor = None;
            let window: AnyWindowHandle = cx
                .open_window(size(px(win_w), px(400.)), |window, cx| {
                    window.set_rem_size(px(font_px));
                    let kv = cx.new(|cx| KvEditor::new(&initial, options, window, cx));
                    editor = Some(kv.clone());
                    Root::new(kv, window, cx)
                })
                .into();
            let editor = editor.expect("kv editor built");
            let rem = px(font_px);
            let compact = crate::views::design::COMPACT_CONTROL_HEIGHT.to_pixels(rem);

            cx.update_window(window, |_, window, cx| {
                editor.update(cx, |kv, cx| kv.remove(1, cx));
                window.render_frame(cx);
                window.render_frame(cx);

                let undo = window.find("kv-undo");
                let presets = window.find("kv-presets");
                let bulk = window.find("kv-bulk");
                let toggle_desc = window.find("kv-toggle-desc");
                let file = window.find(("kv-file", 0usize));
                let remove = window.find(("kv-remove", 0usize));

                for (name, handle) in [
                    ("kv-presets", &presets),
                    ("kv-bulk", &bulk),
                    ("kv-toggle-desc", &toggle_desc),
                    ("kv-file", &file),
                    ("kv-remove", &remove),
                ] {
                    assert!(handle.visible(), "{name} hidden at {font_px}px / {win_w}w");
                    assert_eq!(
                        handle.bounds().size,
                        size(compact, compact),
                        "{name} size mismatch at {font_px}px / {win_w}w: {:?}",
                        handle.bounds()
                    );
                }
                assert!(undo.visible(), "kv-undo hidden at {font_px}px / {win_w}w");
                assert_eq!(undo.bounds().size.height, compact);
                assert!(
                    undo.bounds().right() <= presets.bounds().left(),
                    "kv-undo overlaps kv-presets at {font_px}px/{win_w}w: undo={:?} presets={:?}",
                    undo.bounds(),
                    presets.bounds()
                );
                assert!(
                    presets.bounds().right() <= bulk.bounds().left(),
                    "kv-presets overlaps kv-bulk: presets={:?} bulk={:?}",
                    presets.bounds(),
                    bulk.bounds()
                );
                assert!(
                    bulk.bounds().right() <= px(win_w),
                    "kv-bulk clipped past window right: bulk={:?} win_w={win_w}",
                    bulk.bounds()
                );
                assert!(
                    toggle_desc.bounds().right() <= undo.bounds().left(),
                    "kv-toggle-desc overlaps header actions: desc={:?} undo={:?}",
                    toggle_desc.bounds(),
                    undo.bounds()
                );
                assert!(
                    file.bounds().right() <= remove.bounds().left(),
                    "kv-file overlaps kv-remove: file={:?} remove={:?}",
                    file.bounds(),
                    remove.bounds()
                );
                assert!(
                    (remove.bounds().right() - bulk.bounds().right()).abs() < px(1.0),
                    "kv-remove not aligned with kv-bulk: remove={:?} bulk={:?}",
                    remove.bounds(),
                    bulk.bounds()
                );

                editor.update(cx, |kv, cx| kv.toggle_description(window, cx));
                window.render_frame(cx);
                let toggle_collapsed = window.find("kv-toggle-desc");
                let undo_after = window.find("kv-undo");
                assert!(toggle_collapsed.visible());
                assert_eq!(toggle_collapsed.bounds().size, size(compact, compact));
                assert!(
                    toggle_collapsed.bounds().right() <= undo_after.bounds().left(),
                    "collapsed kv-toggle-desc overlaps actions: desc={:?} undo={:?}",
                    toggle_collapsed.bounds(),
                    undo_after.bounds()
                );
            })
            .expect("kv geometry window");
        }
    }

    #[test]
    fn kv_icons_are_available_in_assets() {
        use gpui_kit::AssetSource as _;
        for path in [
            gpui_kit::component::IconNamed::path(IconName::PanelRightClose),
            gpui_kit::component::IconNamed::path(IconName::PanelRightOpen),
            gpui_kit::component::IconNamed::path(IconName::Close),
            gpui_kit::assets::IconNamed::path(gpui_kit::assets::IconName::Undo2),
        ] {
            assert!(
                crate::assets::Assets.load(&path).ok().flatten().is_some(),
                "{path} missing"
            );
        }
    }
}
