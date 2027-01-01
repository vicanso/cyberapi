//! G8 / B12: reusable project-level diff preview (`ProjectChanges`) with
//! collapsible per-API request diffs (`versions::request_text` + `diff::compare`).

use cyberapi_core::ItemId;
use cyberapi_core::diff::{self, Row};
use cyberapi_core::model::VariableCategory;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::versions::request_text;
use cyberapi_core::versions::{self, Change, ItemChange, NamedChange, ProjectChanges};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div, rems,
};
use rust_i18n::t;
use std::sync::Arc;

/// The most lines of a request's comparison shown.
const SHOWN_ROWS: usize = 400;

struct Compared {
    old: ProjectConfig,
    new: ProjectConfig,
    changes: ProjectChanges,
}

/// Interactive `G8` diff viewer comparing `old` and `new` configurations.
pub(crate) struct ProjectDiffView {
    found: Option<Arc<Compared>>,
    open: Option<(ItemId, Option<Arc<diff::Compared>>)>,
    empty_label: String,
    max_height: Pixels,
    _computing: Task<()>,
    _opening: Option<Task<()>>,
}

impl ProjectDiffView {
    pub fn new(
        old: ProjectConfig,
        new: ProjectConfig,
        empty_label: String,
        max_height: Pixels,
        cx: &mut Context<Self>,
    ) -> Self {
        let work = cx.background_spawn(async move {
            let changes = versions::changes(&old, &new);
            Arc::new(Compared { old, new, changes })
        });
        let computing = cx.spawn(async move |this, cx| {
            let compared = work.await;
            let _ = this.update(cx, |this, cx| {
                this.found = Some(compared);
                cx.notify();
            });
        });
        Self {
            found: None,
            open: None,
            empty_label,
            max_height,
            _computing: computing,
            _opening: None,
        }
    }

    /// Toggles the line-by-line request diff for an edited API.
    fn toggle_request(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|(open, _)| open == &id) {
            self.open = None;
            self._opening = None;
            cx.notify();
            return;
        }
        let Some(found) = &self.found else {
            return;
        };
        let (found, of) = (found.clone(), id.clone());
        let work = cx.background_spawn(async move {
            let text = |config: &ProjectConfig| {
                config
                    .apis
                    .iter()
                    .find(|api| api.id == of)
                    .map(|api| request_text(&api.request))
                    .unwrap_or_default()
            };
            diff::compare(&text(&found.old), &text(&found.new))
        });
        self.open = Some((id.clone(), None));
        self._opening = Some(cx.spawn(async move |this, cx| {
            let compared = Arc::new(work.await);
            let _ = this.update(cx, |this, cx| {
                if let Some((open, shown)) = &mut this.open
                    && open == &id
                {
                    *shown = Some(compared);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn item_line(&self, index: usize, item: &ItemChange, cx: &mut Context<Self>) -> AnyElement {
        let kind = if item.folder {
            t!("versions.kind_folder")
        } else {
            t!("versions.kind_api")
        }
        .to_string();
        let line = change_line(kind, item.name.clone(), &item.change, cx);
        let opens = !item.folder && matches!(item.change, Change::Changed { edited: true, .. });
        if !opens {
            return line.into_any_element();
        }
        let open = self
            .open
            .as_ref()
            .filter(|(open, _)| open == &item.id)
            .map(|(_, compared)| compared.clone());
        let working = matches!(open, Some(None));
        let open = open.flatten();
        let id = item.id.clone();
        let theme = cx.theme();
        let rows: Vec<AnyElement> = open
            .iter()
            .flat_map(|compared| compared.rows.iter().take(SHOWN_ROWS))
            .map(|row| match row {
                Row::Folded(lines) => div()
                    .px_2()
                    .bg(theme.muted)
                    .text_color(theme.muted_foreground)
                    .child(t!("compare.folded", count = lines).to_string())
                    .into_any_element(),
                Row::Line { change, text, .. } => {
                    let (sign, background) = match change {
                        diff::Change::Same => (" ", None),
                        diff::Change::Removed => ("-", Some(theme.danger.opacity(0.15))),
                        diff::Change::Added => ("+", Some(theme.success.opacity(0.15))),
                    };
                    h_flex()
                        .when_some(background, |row, background| row.bg(background))
                        .child(div().w(rems(1.15)).flex_none().pl_1().child(sign))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(text.clone()),
                        )
                        .into_any_element()
                }
            })
            .collect();
        let cut = open
            .as_ref()
            .is_some_and(|compared| compared.cut || compared.rows.len() > SHOWN_ROWS);
        let (accent, radius) = (theme.accent, theme.radius);
        let wash = crate::views::design::active_wash(cx);
        v_flex()
            .child(
                line.id(("diff-item", index))
                    .rounded(radius)
                    .hover(move |row| row.bg(accent))
                    .active(move |row| row.bg(wash))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_request(id.clone(), cx))),
            )
            .when(working, |this| {
                this.child(
                    div()
                        .my_1()
                        .px_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(t!("compare.working").to_string()),
                )
            })
            .when(open.is_some(), |this| {
                this.child(
                    v_flex()
                        .my_1()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .children(rows)
                        .when(cut, |this| {
                            this.child(
                                div()
                                    .px_2()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("versions.rows_cut").to_string()),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for ProjectDiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().py_6().text_sm().text_color(muted).child(text).into_any_element();
        let body = match &self.found {
            None => note(t!("compare.working").to_string()),
            Some(found) if found.changes.is_empty() => note(self.empty_label.clone()),
            Some(found) => {
                let changes = &found.changes;
                let mut lines: Vec<AnyElement> = Vec::new();
                let project = t!("versions.kind_project").to_string();
                if let Some(was) = &changes.renamed_from {
                    lines.push(
                        change_line(
                            project.clone(),
                            found.new.name.clone(),
                            &Change::Changed {
                                renamed_from: Some(was.clone()),
                                moved: false,
                                edited: false,
                            },
                            cx,
                        )
                        .into_any_element(),
                    );
                }
                for (changed, key) in [
                    (changes.description, "versions.description"),
                    (changes.settings, "versions.settings"),
                    (changes.reordered, "versions.reordered"),
                ] {
                    if changed {
                        lines.push(
                            h_flex()
                                .gap_2()
                                .py_0p5()
                                .text_sm()
                                .child(
                                    div()
                                        .w(rems(5.2))
                                        .flex_none()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(project.clone()),
                                )
                                .child(div().child(t!(key).to_string()))
                                .into_any_element(),
                        );
                    }
                }
                for (index, item) in changes.items.iter().enumerate() {
                    lines.push(self.item_line(index, item, cx));
                }
                for change in changes.environments.iter().chain(&changes.variables) {
                    lines.push(named_line(change, cx).into_any_element());
                }
                let plan_kind = t!("versions.kind_run_plan").to_string();
                for change in &changes.run_plans {
                    lines.push(
                        change_line(plan_kind.clone(), change.name.clone(), &change.change, cx).into_any_element(),
                    );
                }
                let schema_kind = t!("versions.kind_schema").to_string();
                for change in &changes.schemas {
                    lines.push(
                        change_line(schema_kind.clone(), change.name.clone(), &change.change, cx).into_any_element(),
                    );
                }
                v_flex().children(lines).into_any_element()
            }
        };
        div()
            .id("project-diff-changes")
            .max_h(self.max_height)
            .overflow_y_scrollbar()
            .border_t_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .pt_1()
            .child(body)
    }
}

fn change_words(change: &Change, cx: &App) -> (String, Hsla) {
    let theme = cx.theme();
    match change {
        Change::Added => (t!("versions.added").to_string(), theme.success),
        Change::Removed => (t!("versions.removed").to_string(), theme.danger),
        Change::Changed {
            renamed_from,
            moved,
            edited,
        } => {
            let mut words = Vec::new();
            if let Some(name) = renamed_from {
                words.push(t!("versions.renamed_from", name = name).to_string());
            }
            if *moved {
                words.push(t!("versions.moved").to_string());
            }
            if *edited {
                words.push(t!("versions.edited").to_string());
            }
            (words.join(&t!("workspace.list_separator")), theme.warning)
        }
    }
}

fn change_line(kind: String, name: String, change: &Change, cx: &App) -> gpui_kit::Div {
    let (words, color) = change_words(change, cx);
    h_flex()
        .gap_2()
        .py_0p5()
        .text_sm()
        .child(
            div()
                .w(rems(5.2))
                .flex_none()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(kind),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(crate::views::ellipsis_text(name)),
        )
        .child(div().flex_none().text_xs().text_color(color).child(words))
}

fn category_name(category: Option<VariableCategory>) -> String {
    match category {
        Some(VariableCategory::Environment) => t!("versions.kind_variable"),
        Some(VariableCategory::Custom) => t!("versions.kind_custom"),
        Some(VariableCategory::GlobalRequestHeader) => t!("versions.kind_header"),
        None => t!("versions.kind_environment"),
    }
    .to_string()
}

fn named_line(change: &NamedChange, cx: &App) -> gpui_kit::Div {
    let name = match &change.environment {
        Some(environment) => format!("{} ({environment})", change.name),
        None => change.name.clone(),
    };
    change_line(category_name(change.category), name, &change.change, cx)
}
