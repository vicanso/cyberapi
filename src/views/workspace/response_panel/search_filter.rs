//! JSONPath response filter (#63 / #74) and custom body/wire search bar.

use super::{ResponseTab, shows_events};
use crate::json_view_local::JsonView;
use cyberapi_core::response::{BodyKind, TREE_LIMIT, format_size};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{EditorState, Input};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Window, div,
};
use rust_i18n::t;
use std::sync::Arc;

/// What the response filter found (#63): in which response, for which
/// path — the matches, or why there are none to show; `None` while it runs.
pub(super) struct Found {
    pub(super) response: String,
    pub(super) path: String,
    pub(super) outcome: Option<Result<Arc<serde_json::Value>, NotFiltered>>,
}

/// What a filter found that is nothing: no match.
pub(super) fn no_match(matches: &serde_json::Value) -> bool {
    matches.as_array().is_some_and(Vec::is_empty)
}

#[derive(Clone)]
pub(super) enum NotFiltered {
    /// The path does not read: why.
    Path(String),
    /// The body is not one JSON document (NDJSON, say).
    NotJson,
    TooLarge(usize),
}

impl super::ResponsePanel {
    /// The filter that applies now: one typed, on a JSON body shown Pretty
    /// or as a tree.
    pub(super) fn active_filter(&self, cx: &App) -> Option<String> {
        let path = self.filter.read(cx).value().trim().to_string();
        (self.filtering && !path.is_empty() && self.shown_json(cx) && self.response_view(cx) != JsonView::Raw)
            .then_some(path)
    }

    /// What the active filter found in the shown response, once found.
    pub(super) fn found_now(&self, cx: &App) -> Option<&Found> {
        let path = self.active_filter(cx)?;
        self.found
            .as_ref()
            .filter(|found| Some(&found.response) == self.shown.as_ref() && found.path == path)
    }

    /// The matches of the active filter, when it found them.
    pub(super) fn matches(&self, cx: &App) -> Option<Arc<serde_json::Value>> {
        self.found_now(cx)?.outcome.as_ref()?.as_ref().ok().cloned()
    }

    /// Runs the active filter over the shown body, away from the window,
    /// unless it has run already; the body shows again once it has.
    pub(super) fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(response)) = (self.active_filter(cx), self.api.read(cx).shown_response().cloned()) else {
            return;
        };
        let running = self
            .found
            .as_ref()
            .is_some_and(|found| found.response == response.id && found.path == path);
        if running {
            return;
        }
        self.found = Some(Found {
            response: response.id.clone(),
            path: path.clone(),
            outcome: None,
        });
        let cached_doc = self.api.read(cx).cached_response_json(&response.id);
        let finding = cx.background_spawn({
            let path = path.clone();
            async move {
                if response.body.len() > TREE_LIMIT {
                    return Err(NotFiltered::TooLarge(response.body.len()));
                }
                let (parsed, doc_for_cache) = match cached_doc {
                    Some(doc) => (doc, None),
                    None => {
                        let doc: Arc<serde_json::Value> = serde_json::from_slice(&response.body)
                            .map(Arc::new)
                            .map_err(|_| NotFiltered::NotJson)?;
                        (doc.clone(), Some(doc))
                    }
                };
                let filtered = cyberapi_core::json_filter::filter(&parsed, &path)
                    .map(Arc::new)
                    .map_err(NotFiltered::Path)?;
                Ok((filtered, doc_for_cache))
            }
        });
        let response_id = self.shown.clone().unwrap_or_default();
        self._finding = Some(cx.spawn_in(window, async move |this, cx| {
            let result = finding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let outcome = match result {
                    Ok((filtered, doc_for_cache)) => {
                        if let Some(doc) = doc_for_cache {
                            this.api.read(cx).store_parsed_json(response_id.clone(), Some(doc));
                        }
                        Ok(filtered)
                    }
                    Err(err) => Err(err),
                };
                this.found = Some(Found {
                    response: response_id,
                    path,
                    outcome: Some(outcome),
                });
                this.sync(window, cx);
            });
        }));
    }

    /// The editor's and the tree's filter: the active one's path once it
    /// found what to show; the whole body when there is none, or it found
    /// nothing to show — no match, which the status line says (#74); what
    /// they hold now while it runs.
    pub(super) fn wanted_filter(&self, cx: &App) -> Option<String> {
        let path = self.active_filter(cx)?;
        match self.found_now(cx).map(|found| &found.outcome) {
            Some(Some(Ok(matches))) if !no_match(matches) => Some(path),
            Some(None) => self.shown_filter.clone(),
            _ => None,
        }
    }

    /// #63: the filter's field, and what it found.
    pub(super) fn render_filter(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, warning) = (theme.muted_foreground, theme.danger, theme.warning);
        let status = match self.found_now(cx).map(|found| &found.outcome) {
            // #74: said so the whole body is not taken for what it found.
            Some(Some(Ok(matches))) if no_match(matches) => Some((t!("response.filter_no_match").to_string(), warning)),
            Some(Some(Ok(matches))) => Some((
                crate::i18n::counted("response.filter_matches", matches.as_array().map_or(0, Vec::len)),
                muted,
            )),
            Some(Some(Err(NotFiltered::Path(why)))) => {
                Some((t!("response.filter_invalid", why = why).to_string(), danger))
            }
            Some(Some(Err(NotFiltered::NotJson))) => Some((t!("response.filter_not_json").to_string(), danger)),
            Some(Some(Err(NotFiltered::TooLarge(size)))) => Some((
                t!("response.filter_too_large", size = format_size(*size as u64)).to_string(),
                danger,
            )),
            _ => None,
        };
        v_flex()
            .px_3()
            .py_1p5()
            .gap_1()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(
                crate::views::design::compact_input(Input::new(&self.filter))
                    .cleanable(true)
                    .prefix(Icon::new(gpui_kit::assets::IconName::Funnel).small().text_color(muted)),
            )
            .when_some(status, |this, (text, color)| {
                this.child(div().text_xs().text_color(color).child(text))
            })
            .into_any_element()
    }

    /// The filter's field opens, to type in; closed, its filter goes.
    pub(super) fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filtering = !self.filtering;
        if self.filtering {
            self.filter.update(cx, |input, cx| input.focus(window, cx));
        } else {
            self.filter.update(cx, |input, cx| input.set_value("", window, cx));
            let api = self.api.read(cx).api().clone();
            self.workspace
                .update(cx, |workspace, cx| workspace.set_response_filter(&api, "", cx));
        }
        self.sync(window, cx);
        cx.notify();
    }

    /// The editor currently shown that [`Self::search`] can search, when
    /// there is one.
    pub(in super::super) fn searchable_editor(&self, cx: &App) -> Option<Entity<EditorState>> {
        let api = self.api.read(cx);
        if api.sending_since().is_some() || api.live().is_some() {
            return None;
        }
        let response = api.shown_response()?;
        match self.tab_for(response) {
            ResponseTab::Wire => Some(self.wire.clone()),
            ResponseTab::Body => {
                if response.error.is_some()
                    || response.body_omitted.is_some()
                    || response.body_file.is_some()
                    || response.body.is_empty()
                {
                    return None;
                }
                if shows_events(response) && self.stream_raw.as_ref() != Some(&response.id) {
                    return None;
                }
                match response.body_kind() {
                    BodyKind::Json => (!self.response_shows_tree(cx)).then(|| self.body.clone()),
                    BodyKind::Text | BodyKind::Pdf | BodyKind::Binary => Some(self.body.clone()),
                    BodyKind::Image => (self.image.is_none() || self.image_raw).then(|| self.body.clone()),
                }
            }
            ResponseTab::Headers | ResponseTab::Cookies | ResponseTab::Info | ResponseTab::Console => None,
        }
    }

    /// #63: opens the find bar for the shown editor and focuses its field,
    /// seeding it from the editor's selection when there is one; leaves the
    /// shortcut to the workspace when no editor is shown.
    pub(in super::super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.searchable_editor(cx) else {
            cx.propagate();
            return;
        };
        cx.stop_propagation();
        self.searching = true;
        let selected = editor.read(cx).selected_text().to_string();
        if !selected.is_empty() {
            self.search
                .update(cx, |input, cx| input.set_value(selected, window, cx));
        }
        self.apply_search(true, cx);
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    pub(super) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searching {
            self.close_search(window, cx);
        } else {
            self.open_search(window, cx);
        }
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = false;
        let focus = self.searchable_editor(cx);
        self.apply_search(false, cx);
        if let Some(editor) = focus {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn apply_search(&self, scroll: bool, cx: &mut Context<Self>) {
        let active = self.searchable_editor(cx);
        let query = if self.searching {
            self.search.read(cx).value().to_string()
        } else {
            String::new()
        };
        let case_insensitive = self.search_case_insensitive;
        for editor in [&self.body, &self.wire] {
            let is_active = active
                .as_ref()
                .is_some_and(|shown| shown.entity_id() == editor.entity_id());
            editor.update(cx, |editor, cx| {
                if !is_active || query.is_empty() {
                    editor.close_search(cx);
                } else {
                    editor.set_search_query(query.clone(), case_insensitive, cx);
                    if scroll && !editor.search_session().matcher.is_empty() {
                        let _ = editor.previous_search_match(cx);
                        let _ = editor.next_search_match(cx);
                    }
                }
            });
        }
    }

    pub(super) fn step_search(&self, forward: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.searchable_editor(cx) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            if forward {
                let _ = editor.next_search_match(cx);
            } else {
                let _ = editor.previous_search_match(cx);
            }
        });
    }

    /// #63: the find bar above `editor`, with match count and navigation.
    pub(super) fn render_search(&self, editor: &Entity<EditorState>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, warning) = (theme.muted_foreground, theme.warning);
        let query_non_empty = !self.search.read(cx).value().is_empty();
        let (has_matches, count_label) = {
            let matcher = &editor.read(cx).search_session().matcher;
            (!matcher.is_empty(), matcher.label())
        };
        h_flex()
            .id("response-search-bar")
            .px_3()
            .py_1p5()
            .gap_1p5()
            .items_center()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(
                div().flex_1().min_w_0().child(
                    crate::views::design::compact_input(Input::new(&self.search))
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .suffix(
                            Button::new("response-search-case")
                                .xsmall()
                                .compact()
                                .text()
                                .icon(IconName::CaseSensitive)
                                .selected(!self.search_case_insensitive)
                                .tooltip(t!("response.search_match_case").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_case_insensitive = !this.search_case_insensitive;
                                    this.apply_search(true, cx);
                                    cx.notify();
                                })),
                        ),
                ),
            )
            .when(query_non_empty, |this| {
                this.child(
                    div()
                        .px_1()
                        .text_xs()
                        .font_features(crate::views::design::tabular_nums())
                        .text_color(if has_matches { muted } else { warning })
                        .child(count_label),
                )
            })
            .child(
                crate::views::design::compact_icon_button(Button::new("response-search-prev").ghost())
                    .icon(IconName::ChevronUp)
                    .tooltip(t!("response.search_prev").to_string())
                    .disabled(!has_matches)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_search(false, cx);
                        cx.notify();
                    })),
            )
            .child(
                crate::views::design::compact_icon_button(Button::new("response-search-next").ghost())
                    .icon(IconName::ChevronDown)
                    .tooltip(t!("response.search_next").to_string())
                    .disabled(!has_matches)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.step_search(true, cx);
                        cx.notify();
                    })),
            )
            .child(
                crate::views::design::compact_icon_button(Button::new("response-search-close").ghost())
                    .icon(IconName::Close)
                    .tooltip(t!("common.close").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))),
            )
            .into_any_element()
    }
}
