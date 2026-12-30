//! Per-API comments thread and `@username` mention composer (#11).

use super::comments_card::{CommentCardHandlers, centered_note, render_comment_card};
use crate::states::{ApiState, AppStore, WorkspaceState};
use crate::views::design::tabular_nums;
use cyberapi_core::comments::{
    ApiComment, CommentBodyError, MAX_COMMENT_CHARS, MentionAccount, NewComment, mention_query_at,
    validate_comment_body,
};
use cyberapi_core::{AccountId, CollectionId, ItemId};
use cyberapi_store::{Entity as StoreEntity, StoreError};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use rust_i18n::t;

/// Renders the collaboration comments thread & composer inside `RequestTab::Comments`.
pub(super) struct CommentsPanel {
    workspace: Entity<WorkspaceState>,
    api: Entity<ApiState>,
    draft: Entity<TextareaState>,
    comments: Vec<ApiComment>,
    mentionable: Vec<MentionAccount>,
    loaded_for: Option<(CollectionId, ItemId)>,
    seen_epoch: u64,
    loading: bool,
    submitting: bool,
    unsynced_api: bool,
    load_error: Option<String>,
    confirm_delete: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl CommentsPanel {
    pub fn new(
        workspace: Entity<WorkspaceState>,
        api: Entity<ApiState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = cx.new(|cx| TextareaState::new(window, cx).placeholder(t!("comments.placeholder").to_string()));
        let mut subscriptions = vec![
            cx.subscribe_in(&draft, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { secondary: true, .. } => this.submit(window, cx),
                _ => {}
            }),
            cx.observe(&workspace, |this, workspace, cx| {
                let ws = workspace.read(cx);
                let epoch = ws.comments_epoch();
                let target = (ws.collection().id.clone(), this.api.read(cx).api().clone());
                let count_changed = this.loaded_for.as_ref() == Some(&target)
                    && !this.loading
                    && !this.unsynced_api
                    && this.load_error.is_none()
                    && ws.comment_count(&target.1) != u32::try_from(this.comments.len()).unwrap_or(u32::MAX);
                if (this.unsynced_api && !ws.unsynced()) || epoch != this.seen_epoch || count_changed {
                    this.loaded_for = None;
                    this.seen_epoch = epoch;
                }
                cx.notify();
            }),
        ];
        subscriptions.push(cx.observe(&api, |this, _, cx| {
            let current = (
                this.workspace.read(cx).collection().id.clone(),
                this.api.read(cx).api().clone(),
            );
            if this.loaded_for.as_ref() != Some(&current) {
                this.confirm_delete = None;
            }
            cx.notify();
        }));
        let seen_epoch = workspace.read(cx).comments_epoch();
        Self {
            workspace,
            api,
            draft,
            comments: Vec::new(),
            mentionable: Vec::new(),
            loaded_for: None,
            seen_epoch,
            loading: false,
            submitting: false,
            unsynced_api: false,
            load_error: None,
            confirm_delete: None,
            _subscriptions: subscriptions,
        }
    }

    fn target(&self, cx: &App) -> (CollectionId, ItemId) {
        (
            self.workspace.read(cx).collection().id.clone(),
            self.api.read(cx).api().clone(),
        )
    }

    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        let target = self.target(cx);
        if self.loaded_for.as_ref() == Some(&target) || self.loading {
            return;
        }
        self.reload(cx);
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(store) = AppStore::global(cx).comments(cx) else {
            return;
        };
        let (collection, api) = self.target(cx);
        let collection_check = collection.clone();
        let api_check = api.clone();
        self.loaded_for = Some((collection.clone(), api.clone()));
        self.seen_epoch = self.workspace.read(cx).comments_epoch();
        self.loading = true;
        self.unsynced_api = false;
        self.load_error = None;
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let (listed, members) = cx
                .background_spawn(async move {
                    futures::join!(
                        store.list_comments(collection.clone(), api.clone()),
                        store.mentionable_accounts(collection)
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.target(cx) != (collection_check, api_check.clone()) {
                    return;
                }
                this.loading = false;
                match listed {
                    Ok(items) => {
                        let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
                        this.comments = items;
                        this.unsynced_api = false;
                        this.load_error = None;
                        workspace.update(cx, |ws, cx| ws.set_comment_count(api_check.clone(), count, cx));
                    }
                    Err(StoreError::NotFound {
                        what: StoreEntity::Api, ..
                    }) => {
                        this.comments.clear();
                        this.unsynced_api = true;
                        this.load_error = None;
                    }
                    Err(err) => {
                        this.load_error = Some(crate::i18n::store_error(&err));
                    }
                }
                if let Ok(accounts) = members {
                    this.mentionable = accounts;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submitting || self.unsynced_api {
            return;
        }
        let raw = self.draft.read(cx).value().to_string();
        let body = match validate_comment_body(&raw) {
            Ok(body) => body,
            Err(CommentBodyError::Empty) => return,
            Err(CommentBodyError::TooLong) => {
                window.push_notification(
                    Notification::error(t!("errors.refused_comment_too_long", max = MAX_COMMENT_CHARS).to_string()),
                    cx,
                );
                return;
            }
        };
        let Some(store) = AppStore::global(cx).comments(cx) else {
            return;
        };
        let (collection, api) = self.target(cx);
        let workspace = self.workspace.clone();
        self.submitting = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(store.add_comment(NewComment {
                    collection: collection.clone(),
                    api: api.clone(),
                    body,
                }))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.submitting = false;
                match result {
                    Ok(created) => {
                        if !this.comments.iter().any(|c| c.id == created.id) {
                            this.comments.push(created);
                        }
                        this.draft.update(cx, |input, cx| input.set_value("", window, cx));
                        let count = u32::try_from(this.comments.len()).unwrap_or(u32::MAX);
                        workspace.update(cx, |ws, cx| ws.set_comment_count(api.clone(), count, cx));
                        AppStore::global(cx)
                            .mentions()
                            .clone()
                            .update(cx, |mentions, cx| mentions.refresh(cx));
                    }
                    Err(err) => {
                        window.push_notification(Notification::error(crate::i18n::store_error(&err)), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_comment(&mut self, comment_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = AppStore::global(cx).comments(cx) else {
            return;
        };
        self.confirm_delete = None;
        let (collection, api) = self.target(cx);
        let workspace = self.workspace.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(store.delete_comment(collection, comment_id.clone()))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        this.comments.retain(|c| c.id != comment_id);
                        let count = u32::try_from(this.comments.len()).unwrap_or(u32::MAX);
                        workspace.update(cx, |ws, cx| ws.set_comment_count(api.clone(), count, cx));
                        AppStore::global(cx)
                            .mentions()
                            .clone()
                            .update(cx, |mentions, cx| mentions.refresh(cx));
                        window.push_notification(Notification::success(t!("comments.deleted").to_string()), cx);
                    }
                    Err(err) => {
                        window.push_notification(Notification::error(crate::i18n::store_error(&err)), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn active_mention_candidates(&self, cx: &App) -> Option<(usize, String, Vec<MentionAccount>)> {
        if self.unsynced_api || self.mentionable.is_empty() {
            return None;
        }
        let draft = self.draft.read(cx);
        let text = draft.value();
        let cursor = draft.cursor();
        let (at_idx, query) = mention_query_at(text.as_ref(), cursor)?;
        let needle = query.to_lowercase();
        let matches: Vec<MentionAccount> = self
            .mentionable
            .iter()
            .filter(|account| {
                needle.is_empty()
                    || account.name.to_lowercase().contains(&needle)
                    || account.display_name.to_lowercase().contains(&needle)
            })
            .take(6)
            .cloned()
            .collect();
        if matches.is_empty() {
            None
        } else {
            Some((at_idx, query.to_string(), matches))
        }
    }

    fn insert_mention(&mut self, account: &MentionAccount, window: &mut Window, cx: &mut Context<Self>) {
        let (text, cursor) = {
            let draft = self.draft.read(cx);
            (draft.value().to_string(), draft.cursor())
        };
        let Some((at_idx, query)) = mention_query_at(&text, cursor) else {
            return;
        };
        let replace_end = at_idx + 1 + query.len();
        let insertion = format!("@{} ", account.name);
        let mut next = String::with_capacity(text.len() + insertion.len());
        next.push_str(&text[..at_idx]);
        next.push_str(&insertion);
        next.push_str(&text[replace_end..]);
        let next_cursor = at_idx + insertion.len();
        self.draft.update(cx, |draft, cx| {
            draft.set_value(next, window, cx);
            draft.set_selected_range(next_cursor..next_cursor, cx);
            draft.focus(window, cx);
        });
        cx.notify();
    }

    fn can_delete(&self, comment: &ApiComment, cx: &App) -> bool {
        if self.workspace.read(cx).collection().role.can_manage() {
            return true;
        }
        current_account_id(cx).is_some_and(|me| me == comment.author)
    }

    #[cfg(test)]
    pub(super) fn set_draft_for_test(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.update(cx, |draft, cx| {
            draft.set_value(text.to_string(), window, cx);
            let len = text.len();
            draft.set_selected_range(len..len, cx);
        });
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn draft_text(&self, cx: &App) -> String {
        self.draft.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub(super) fn insert_mention_for_test(
        &mut self,
        account: &MentionAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert_mention(account, window, cx);
    }

    #[cfg(test)]
    pub(super) fn submit_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(window, cx);
    }

    #[cfg(test)]
    pub(super) fn delete_for_test(&mut self, comment_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_comment(comment_id, window, cx);
    }

    #[cfg(test)]
    pub(super) fn loaded_comment_count(&self) -> usize {
        self.comments.len()
    }

    #[cfg(test)]
    pub(super) fn has_comment_body(&self, body: &str) -> bool {
        self.comments.iter().any(|c| c.body == body)
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.unsynced_api {
            return centered_note(Icons::CloudOff, t!("comments.unsynced_api").to_string(), None, None, cx);
        }
        if let Some(error) = &self.load_error {
            let panel = cx.entity().clone();
            return centered_note(
                Icons::CircleAlert,
                error.clone(),
                None,
                Some((
                    t!("common.retry").to_string(),
                    Box::new(move |_, cx| panel.update(cx, |this, cx| this.reload(cx))),
                )),
                cx,
            );
        }
        if self.loading && self.comments.is_empty() {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t!("dashboard.loading").to_string())
                .into_any_element();
        }
        if self.comments.is_empty() {
            return centered_note(
                Icons::MessageSquare,
                t!("comments.empty_title").to_string(),
                Some(t!("comments.empty_hint").to_string()),
                None,
                cx,
            );
        }
        div()
            .id("comments-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .px_3()
            .py_2()
            .child(
                v_flex()
                    .gap_2()
                    .children(self.comments.iter().map(|c| self.render_comment_card(c, cx))),
            )
            .into_any_element()
    }

    fn render_comment_card(&self, comment: &ApiComment, cx: &mut Context<Self>) -> AnyElement {
        let can_delete = self.can_delete(comment, cx);
        let confirming = self.confirm_delete.as_deref() == Some(comment.id.as_str());
        let id = comment.id.clone();
        let panel = cx.entity().clone();
        let on_ask_delete = can_delete.then(|| {
            let panel = panel.clone();
            let id = id.clone();
            Box::new(move |_: &mut Window, cx: &mut App| {
                panel.update(cx, |this, cx| {
                    this.confirm_delete = Some(id.clone());
                    cx.notify();
                });
            }) as super::comments_card::CardAction
        });
        let cancel_panel = panel.clone();
        let confirm_panel = panel;
        render_comment_card(
            comment,
            confirming,
            CommentCardHandlers {
                on_ask_delete,
                on_cancel_delete: Box::new(move |_, cx| {
                    cancel_panel.update(cx, |this, cx| {
                        this.confirm_delete = None;
                        cx.notify();
                    });
                }),
                on_confirm_delete: Box::new(move |window, cx| {
                    confirm_panel.update(cx, |this, cx| this.delete_comment(id.clone(), window, cx));
                }),
            },
            cx,
        )
    }

    fn render_autocomplete(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, _, matches) = self.active_mention_candidates(cx)?;
        let theme = cx.theme();
        let border = theme.border;
        let bg = theme.popover;
        let hover_bg = theme.accent.opacity(0.6);
        let wash = crate::views::design::active_wash(cx);
        let muted = theme.muted_foreground;

        Some(
            v_flex()
                .id("comment-mention-menu")
                .mb_1p5()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(bg)
                .shadow_sm()
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .font_semibold()
                        .text_color(muted)
                        .child(t!("comments.mention_header").to_string()),
                )
                .children(matches.into_iter().map(|account| {
                    let picked = account.clone();
                    let label = account.label().to_string();
                    let name = format!("@{}", account.name);
                    h_flex()
                        .id(SharedString::from(format!("comment-mention-{}", account.id)))
                        .px_2()
                        .py_1()
                        .gap_2()
                        .items_center()
                        .rounded_sm()
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(wash))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.insert_mention(&picked, window, cx);
                        }))
                        .child(Icon::new(Icons::AtSign).xsmall().text_color(muted))
                        .child(div().text_xs().font_medium().child(label))
                        .child(div().text_xs().text_color(muted).child(name))
                }))
                .into_any_element(),
        )
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let border = crate::views::design::subtle_hairline(cx);
        let muted = theme.muted_foreground;
        let raw = self.draft.read(cx).value();
        let char_count = raw.trim().chars().count();
        let over_limit = char_count > MAX_COMMENT_CHARS;
        let empty = char_count == 0;
        let count_color = if over_limit {
            theme.danger
        } else if char_count > MAX_COMMENT_CHARS.saturating_sub(200) {
            theme.warning
        } else {
            muted
        };

        v_flex()
            .key_context("CommentCompose")
            .on_action(cx.listener(|this, _: &super::Send, window, cx| {
                cx.stop_propagation();
                this.submit(window, cx);
            }))
            .flex_none()
            .p_3()
            .gap_2()
            .border_t_1()
            .border_color(border)
            .children(self.render_autocomplete(cx))
            .child(
                Textarea::new(&self.draft)
                    .h(px(74.))
                    .disabled(self.unsynced_api || self.submitting),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(count_color)
                                    .font_features(tabular_nums())
                                    .child(
                                        t!("comments.char_count", count = char_count, max = MAX_COMMENT_CHARS)
                                            .to_string(),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("comments.send_hint", shortcut = "⌘/Ctrl+Enter").to_string()),
                            ),
                    )
                    .child(
                        Button::new("comment-send")
                            .primary()
                            .small()
                            .icon(Icons::Send)
                            .label(t!("comments.send").to_string())
                            .loading(self.submitting)
                            .disabled(self.unsynced_api || self.submitting || empty || over_limit)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
            .into_any_element()
    }
    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = crate::views::design::subtle_hairline(cx);
        let muted = cx.theme().muted_foreground;
        let count = self.comments.len();
        let title = if count > 0 {
            format!("{} ({count})", t!("comments.tab"))
        } else {
            t!("comments.tab").to_string()
        };
        h_flex()
            .flex_none()
            .h(px(34.))
            .px_3()
            .border_b_1()
            .border_color(border)
            .items_center()
            .justify_between()
            .child(div().text_xs().font_semibold().text_color(muted).child(title))
            .child(
                Button::new("comments-refresh")
                    .ghost()
                    .small()
                    .icon(Icons::RefreshCw)
                    .loading(self.loading)
                    .tooltip(t!("comments.refresh").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
            .into_any_element()
    }
}

impl Render for CommentsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_loaded(cx);
        v_flex()
            .id("comments-panel")
            .size_full()
            .min_h_0()
            .child(self.render_header(cx))
            .child(self.render_list(cx))
            .child(self.render_composer(cx))
    }
}

fn current_account_id(cx: &App) -> Option<AccountId> {
    let store = AppStore::global(cx);
    store
        .state()
        .read(cx)
        .me()
        .map(|me| me.account.id.clone())
        .or_else(|| store.server().and_then(|s| s.read(cx).account()))
}
