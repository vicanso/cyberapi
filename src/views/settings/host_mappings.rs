//! Editable table of custom host mappings (`curl --resolve`) shared between
//! Settings -> Requests (global rules) and the Project Settings dialog (project
//! rules). On web builds (`!this_build::supports_host_mappings()`), renders an
//! honest read-only explanation instead of an editable table.

use super::{SettingsView, setting_row};
use crate::this_build;
use crate::views::design::{self, subtle_hairline};
use cyberapi_core::host_map::{HostMapping, is_valid_host_pattern, parse_ip_literal};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, rems,
};
use rust_i18n::t;

/// Emitted whenever any row in [`HostMappingsEditor`] changes, blurs, toggles,
/// or is added/removed.
pub(crate) enum HostMappingsEvent {
    Changed,
}

impl EventEmitter<HostMappingsEvent> for HostMappingsEditor {}

struct MappingRow {
    id: u64,
    enabled: bool,
    host: Entity<InputState>,
    port: Entity<InputState>,
    address: Entity<InputState>,
    description: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

/// Reusable table editor for `Vec<HostMapping>`.
pub(crate) struct HostMappingsEditor {
    id_prefix: &'static str,
    desktop_supported: bool,
    editable: bool,
    show_add_button: bool,
    show_errors: bool,
    next_id: u64,
    rows: Vec<MappingRow>,
}

impl HostMappingsEditor {
    /// Creates an editor seeded with `mappings`. When `desktop_supported` is
    /// false (web build), renders a read-only explanation (plus any existing
    /// synced entries read-only) and never accepts edits.
    pub(crate) fn new(
        id_prefix: &'static str,
        mappings: &[HostMapping],
        editable: bool,
        show_add_button: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let desktop_supported = this_build::supports_host_mappings();
        let mut editor = Self {
            id_prefix,
            desktop_supported,
            editable: desktop_supported && editable,
            show_add_button,
            show_errors: false,
            next_id: 0,
            rows: Vec::with_capacity(mappings.len()),
        };
        for mapping in mappings {
            editor.push_row(mapping, window, cx);
        }
        editor
    }

    #[cfg(test)]
    pub(crate) fn row_inputs(&self, index: usize) -> (&Entity<InputState>, &Entity<InputState>, &Entity<InputState>) {
        let row = &self.rows[index];
        (&row.host, &row.port, &row.address)
    }

    fn new_field(
        value: String,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Subscription) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value)
        });
        let sub = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                cx.emit(HostMappingsEvent::Changed);
                cx.notify();
            }
            InputEvent::Blur | InputEvent::PressEnter { .. } => {
                this.show_errors = true;
                cx.emit(HostMappingsEvent::Changed);
                cx.notify();
            }
            _ => {}
        });
        (input, sub)
    }

    fn push_row(&mut self, mapping: &HostMapping, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let id = self.next_id;
        self.next_id += 1;
        let port_text = mapping.port.map(|p| p.to_string()).unwrap_or_default();
        let (host, s1) = Self::new_field(mapping.host.clone(), "api.example.com".into(), window, cx);
        let (port, s2) = Self::new_field(port_text, "*".into(), window, cx);
        let (address, s3) = Self::new_field(mapping.address.clone(), "127.0.0.1".into(), window, cx);
        let (description, s4) = Self::new_field(
            mapping.description.clone(),
            t!("host_mappings.description_placeholder").to_string(),
            window,
            cx,
        );
        self.rows.push(MappingRow {
            id,
            enabled: mapping.enabled,
            host: host.clone(),
            port,
            address,
            description,
            _subscriptions: vec![s1, s2, s3, s4],
        });
        host
    }

    /// Appends a new enabled blank row and focuses its host field.
    pub(crate) fn add_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        let host = self.push_row(&HostMapping::default(), window, cx);
        host.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Reveals validation errors on all malformed rows (e.g. when Save fails).
    pub(crate) fn reveal_errors(&mut self, cx: &mut Context<Self>) {
        self.show_errors = true;
        cx.notify();
    }

    /// Validates all non-blank rows and returns the parsed rules, or the first
    /// validation error message.
    pub(crate) fn validate_and_collect(&self, cx: &App) -> Result<Vec<HostMapping>, String> {
        let mut out = Vec::new();
        for row in &self.rows {
            if let Some(mapping) = row_result(row, cx)? {
                out.push(mapping);
            }
        }
        Ok(out)
    }

    fn toggle_row(&mut self, row_id: u64, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        if let Some(row) = self.rows.iter_mut().find(|r| r.id == row_id) {
            row.enabled = !row.enabled;
            self.show_errors = true;
            cx.emit(HostMappingsEvent::Changed);
            cx.notify();
        }
    }

    fn remove_row(&mut self, row_id: u64, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        self.rows.retain(|r| r.id != row_id);
        self.show_errors = true;
        cx.emit(HostMappingsEvent::Changed);
        cx.notify();
    }

    fn render_table(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let danger = theme.danger;
        let hairline = subtle_hairline(cx);
        let editable = self.editable;
        let prefix = self.id_prefix;

        let flex_cell = |min_rem: f32, child: AnyElement| div().flex_1().min_w(rems(min_rem)).child(child);
        let port_cell = |child: AnyElement| div().w(rems(4.2)).flex_none().child(child);

        let header = h_flex()
            .gap_1p5()
            .px_2()
            .py_1p5()
            .bg(theme.muted)
            .text_xs()
            .font_medium()
            .text_color(muted)
            .child(div().w(rems(1.3)).flex_none())
            .child(flex_cell(
                6.,
                t!("host_mappings.col_host").to_string().into_any_element(),
            ))
            .child(port_cell(t!("host_mappings.col_port").to_string().into_any_element()))
            .child(flex_cell(
                6.,
                t!("host_mappings.col_address").to_string().into_any_element(),
            ))
            .child(flex_cell(
                4.,
                t!("host_mappings.col_description").to_string().into_any_element(),
            ))
            .when(editable, |row| {
                row.child(div().w(design::COMPACT_CONTROL_HEIGHT).flex_none())
            });

        let body = v_flex().children(self.rows.iter().map(|row| {
            let row_id = row.id;
            let error = self.show_errors.then(|| row_result(row, cx).err()).flatten();
            let input = |state: &Entity<InputState>| {
                design::compact_input(Input::new(state))
                    .disabled(!editable)
                    .into_any_element()
            };
            v_flex()
                .border_t_1()
                .border_color(hairline)
                .px_2()
                .py_1p5()
                .gap_1()
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(
                            Checkbox::new(SharedString::from(format!("{prefix}-enabled-{row_id}")))
                                .checked(row.enabled)
                                .disabled(!editable)
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(row_id, cx))),
                        )
                        .child(flex_cell(6., input(&row.host)))
                        .child(port_cell(input(&row.port)))
                        .child(flex_cell(6., input(&row.address)))
                        .child(flex_cell(4., input(&row.description)))
                        .when(editable, |flex| {
                            flex.child(
                                design::compact_icon_button(
                                    Button::new(SharedString::from(format!("{prefix}-remove-{row_id}"))).ghost(),
                                )
                                .icon(IconName::Trash)
                                .tooltip(SharedString::from(t!("host_mappings.remove").to_string()))
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_row(row_id, cx))),
                            )
                        }),
                )
                .when_some(error, |col, message| {
                    col.child(div().pl_6().text_xs().text_color(danger).child(message))
                })
        }));

        div()
            .w_full()
            .rounded(theme.radius)
            .border_1()
            .border_color(hairline)
            .overflow_hidden()
            .child(header)
            .child(body)
            .into_any_element()
    }
}

impl Render for HostMappingsEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let hairline = subtle_hairline(cx);
        let note_box = |text: String| {
            div()
                .w_full()
                .px_3()
                .py_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(hairline)
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element()
        };

        if !self.desktop_supported {
            return v_flex()
                .w_full()
                .gap_2()
                .child(note_box(t!("host_mappings.web_only_desc").to_string()))
                .when(!self.rows.is_empty(), |col| col.child(self.render_table(cx)))
                .into_any_element();
        }

        v_flex()
            .w_full()
            .gap_2()
            .child(if self.rows.is_empty() {
                note_box(t!("host_mappings.empty").to_string())
            } else {
                self.render_table(cx)
            })
            .when(self.show_add_button && self.editable, |col| {
                col.child(
                    h_flex().child(
                        design::compact_button(Button::new(SharedString::from(format!("{}-add", self.id_prefix))))
                            .icon(IconName::Plus)
                            .label(t!("host_mappings.add").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.add_empty(window, cx))),
                    ),
                )
            })
            .into_any_element()
    }
}

fn row_result(row: &MappingRow, cx: &App) -> Result<Option<HostMapping>, String> {
    let host_raw = row.host.read(cx).value().trim().to_string();
    let port_raw = row.port.read(cx).value().trim().to_string();
    let address_raw = row.address.read(cx).value().trim().to_string();
    let description = row.description.read(cx).value().trim().to_string();

    if host_raw.is_empty() && port_raw.is_empty() && address_raw.is_empty() && description.is_empty() {
        return Ok(None);
    }
    if !is_valid_host_pattern(&host_raw) {
        return Err(t!("host_mappings.invalid_host").to_string());
    }
    let port = if port_raw.is_empty() {
        None
    } else {
        let parsed = port_raw
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| t!("host_mappings.invalid_port").to_string())?;
        Some(parsed)
    };
    if host_raw == "*" && port.is_none() {
        return Err(t!("host_mappings.wildcard_needs_port").to_string());
    }
    if address_raw.is_empty() {
        return Err(t!("host_mappings.missing_address").to_string());
    }
    if !address_raw.contains("{{") && parse_ip_literal(&address_raw).is_none() {
        return Err(t!("host_mappings.invalid_address").to_string());
    }
    Ok(Some(HostMapping {
        enabled: row.enabled,
        host: host_raw,
        port,
        address: address_raw,
        description,
    }))
}

/// Settings -> Requests section rows for global custom host mappings.
pub(super) fn settings_rows(view: &SettingsView, cx: &mut Context<SettingsView>) -> Vec<AnyElement> {
    if !this_build::supports_host_mappings() {
        let muted = cx.theme().muted_foreground;
        return vec![setting_row(
            t!("settings.host_mappings").to_string(),
            Some(t!("host_mappings.web_only_desc").to_string()),
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("host_mappings.desktop_only").to_string()),
            cx,
        )];
    }

    let editor = view.host_mappings.clone();
    vec![
        setting_row(
            t!("settings.host_mappings").to_string(),
            Some(t!("settings.host_mappings_desc").to_string()),
            Button::new("settings-hm-add")
                .icon(IconName::Plus)
                .label(t!("host_mappings.add").to_string())
                .on_click(move |_, window, cx| {
                    editor.update(cx, |editor, cx| editor.add_empty(window, cx));
                }),
            cx,
        ),
        div().pb_2().child(view.host_mappings.clone()).into_any_element(),
    ]
}
