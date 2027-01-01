//! L3 state for server-wide unread `@username` mention notifications (#11).

use super::{AppEvent, AppStore, ServerStatus};
use crate::pacing;
use cyberapi_core::comments::CommentMention;
use cyberapi_core::{CollectionId, ItemId};
use gpui_kit::{App, AppContext as _, Context, Task};
use std::collections::HashSet;
use tracing::warn;

/// Tracks unread `@mention` alerts for the signed-in reader across all shared
/// server projects, supporting refresh, mark-read, and direct deep navigation.
pub struct UnreadMentionsState {
    unread: Vec<CommentMention>,
    loading: bool,
    generation: u64,
    _poll: Option<Task<()>>,
}

impl UnreadMentionsState {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let mut state = Self {
            unread: Vec::new(),
            loading: false,
            generation: 0,
            _poll: None,
        };
        state.ensure_polling(cx);
        state
    }

    pub fn unread(&self) -> &[CommentMention] {
        &self.unread
    }

    pub fn unread_count(&self) -> usize {
        self.unread.len()
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    #[cfg(test)]
    pub(crate) fn has_poll_task(&self) -> bool {
        self._poll.is_some()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = false;
        self._poll = None;
        if !self.unread.is_empty() {
            self.unread.clear();
            cx.notify();
        }
    }

    /// Starts background polling when signed in with an active comments store.
    pub fn ensure_polling(&mut self, cx: &mut Context<Self>) {
        if self._poll.is_some() {
            return;
        }
        let Some(every) = pacing::SERVER_POLL else {
            return;
        };
        let active = cx
            .try_global::<AppStore>()
            .is_some_and(|store| store.has_account(cx) && store.comments(cx).is_some());
        if !active {
            return;
        }
        self._poll = Some(cx.spawn(async move |this, cx| {
            let mut beat = 0u32;
            loop {
                cx.background_executor().timer(every).await;
                beat = beat.wrapping_add(1);
                if pacing::page_hidden() && !beat.is_multiple_of(pacing::HIDDEN_EVERY) {
                    continue;
                }
                let should_poll = this
                    .update(cx, |this, cx| {
                        let Some(store) = cx.try_global::<AppStore>() else {
                            return false;
                        };
                        if !store.has_account(cx) || store.comments(cx).is_none() {
                            return false;
                        }
                        if store
                            .server()
                            .is_some_and(|s| matches!(s.read(cx).status(), ServerStatus::Unreachable(_)))
                        {
                            return true;
                        }
                        this.refresh(cx);
                        true
                    })
                    .unwrap_or(false);
                if !should_poll {
                    break;
                }
            }
        }));
    }

    /// Fetches unread `@mentions` from the server if signed in and reachable.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(comments) = cx.try_global::<AppStore>().and_then(|s| s.comments(cx)) else {
            return;
        };
        if !AppStore::global(cx).has_account(cx) {
            return;
        }
        self.ensure_polling(cx);
        self.loading = true;
        let gen_id = self.generation.wrapping_add(1);
        self.generation = gen_id;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(comments.unread_mentions()).await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != gen_id {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(items) => {
                        this.unread = items;
                    }
                    Err(error) => {
                        warn!(%error, "unread mentions could not be loaded");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Marks the given mention IDs read optimistically, refreshing on failure.
    pub fn mark_read(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let Some(comments) = cx.try_global::<AppStore>().and_then(|s| s.comments(cx)) else {
            return;
        };
        let wanted: HashSet<String> = ids.iter().cloned().collect();
        let before = self.unread.len();
        self.unread.retain(|item| !wanted.contains(&item.id));
        if self.unread.len() != before {
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(comments.mark_mentions_read(ids)).await;
            if let Err(error) = result {
                warn!(%error, "mentions could not be marked read");
                let _ = this.update(cx, |this, cx| this.refresh(cx));
            }
        })
        .detach();
    }

    pub fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.unread.iter().map(|m| m.id.clone()).collect();
        self.mark_read(ids, cx);
    }
}

/// Navigates directly to `(collection, api)` and opens its `Comments` tab,
/// marking `mention_id` read at the same time.
pub fn open_mention(collection: CollectionId, api: ItemId, mention_id: String, cx: &mut App) {
    let store = AppStore::global(cx);
    let app_state = store.state().clone();
    let call = store.storage().collections().get(collection.clone());
    store
        .mentions()
        .clone()
        .update(cx, |mentions, cx| mentions.mark_read(vec![mention_id], cx));
    cx.spawn(async move |cx| {
        let result = cx.background_spawn(call).await;
        cx.update(|cx| {
            app_state.update(cx, |app, cx| match result {
                Ok(found) => app.open_comment_mention(found, api, cx),
                Err(error) => cx.emit(AppEvent::Failed(error)),
            });
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::Route;
    use cyberapi_core::AccountId;
    use cyberapi_core::comments::{MentionAccount, NewComment};
    use cyberapi_core::directory::Me;
    use cyberapi_core::prefs::RequestTab;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::TestAppContext;
    use std::sync::Arc;

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    #[gpui_kit::test]
    fn opening_mention_marks_read_and_targets_comments_tab(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = MemoryStore::new();
        let alice = MentionAccount {
            id: AccountId::new("alice-id"),
            name: "alice".into(),
            display_name: "Alice".into(),
        };
        let bob = MentionAccount {
            id: AccountId::new("bob-id"),
            name: "bob".into(),
            display_name: "Bob".into(),
        };
        store.set_comment_actor(alice.clone()).expect("alice");
        let project = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "Billing".into(),
            ..Default::default()
        }))
        .expect("project");
        let api = pollster::block_on(
            store
                .storage()
                .tree()
                .create_api(project.id.clone(), None, "Charge".into()),
        )
        .expect("api")
        .item;
        store
            .set_mentionable_accounts(project.id.clone(), vec![alice, bob.clone()])
            .expect("members");
        pollster::block_on(store.comments().add_comment(NewComment {
            collection: project.id.clone(),
            api: api.id.clone(),
            body: "Review @bob".into(),
        }))
        .expect("comment");
        store.set_comment_actor(bob.clone()).expect("bob");

        let extras = Extras {
            comments: Some(store.comments()),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
            AppStore::global(cx).state().clone().update(cx, |app, cx| {
                app.set_me(
                    Some(Me {
                        account: cyberapi_core::directory::AccountInfo {
                            id: bob.id.clone(),
                            name: bob.name.clone(),
                            display_name: bob.display_name.clone(),
                            admin: false,
                            disabled: false,
                            demo: false,
                            active_sessions: 0,
                        },
                        teams: Vec::new(),
                    }),
                    cx,
                );
            });
        });
        cx.run_until_parked();

        let mention_id = cx.update(|cx| {
            let unread = AppStore::global(cx).mentions().read(cx).unread();
            assert_eq!(unread.len(), 1);
            unread[0].id.clone()
        });
        cx.update(|cx| open_mention(project.id.clone(), api.id.clone(), mention_id, cx));
        cx.run_until_parked();

        cx.update(|cx| {
            let global = AppStore::global(cx);
            assert_eq!(global.mentions().read(cx).unread_count(), 0);
            let app = global.state().read(cx);
            assert!(matches!(app.route(), Route::Workspace(c) if c.id == project.id));
            assert!(app.has_opening_tab(&project.id, &api.id));
            assert_eq!(
                global
                    .state()
                    .clone()
                    .update(cx, |app, _| app.take_opening_tab(&project.id, &api.id)),
                Some(RequestTab::Comments)
            );
        });
    }

    #[gpui_kit::test]
    fn web_reload_me_refreshes_mentions_and_starts_polling(cx: &mut TestAppContext) {
        struct WebDir(Me);
        impl cyberapi_store::DirectoryStore for WebDir {
            fn me(&self) -> cyberapi_store::StoreFuture<Me> {
                let me = self.0.clone();
                Box::pin(async move { Ok(me) })
            }
            fn accounts(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::AccountInfo>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn create_team(&self, _: String) -> cyberapi_store::StoreFuture<cyberapi_core::directory::Team> {
                unreachable!()
            }
            fn rename_team(&self, _: cyberapi_core::TeamId, _: String) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn delete_team(&self, _: cyberapi_core::TeamId) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn members(
                &self,
                _: cyberapi_core::TeamId,
            ) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Member>> {
                unreachable!()
            }
            fn set_member(
                &self,
                _: cyberapi_core::TeamId,
                _: AccountId,
                _: Option<cyberapi_core::access::TeamRole>,
            ) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn grants(&self, _: CollectionId) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Grant>> {
                unreachable!()
            }
            fn set_grant(
                &self,
                _: CollectionId,
                _: cyberapi_core::access::Grantee,
                _: Option<cyberapi_core::access::CollectionRole>,
            ) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn transfer(&self, _: CollectionId, _: cyberapi_core::TeamId) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn invites(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Invite>> {
                unreachable!()
            }
            fn create_invite(
                &self,
                _: Option<cyberapi_core::directory::TeamPlace>,
            ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::NewInvite> {
                unreachable!()
            }
            fn revoke_invite(&self, _: cyberapi_core::InviteId) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn update_account(
                &self,
                _: AccountId,
                _: cyberapi_store::AccountEdit,
            ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::AccountInfo> {
                unreachable!()
            }
            fn reset_password(&self, _: AccountId, _: String) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn change_password(&self, _: String, _: String) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn mcp_tokens(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::McpToken>> {
                unreachable!()
            }
            fn issue_mcp_token(
                &self,
                _: cyberapi_core::directory::NewMcpToken,
            ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::IssuedMcpToken> {
                unreachable!()
            }
            fn revoke_mcp_token(&self, _: cyberapi_core::McpTokenId) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn sessions(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::SessionInfo>> {
                unreachable!()
            }
            fn revoke_session(&self, _: String) -> cyberapi_store::StoreFuture<()> {
                unreachable!()
            }
            fn revoke_other_sessions(&self) -> cyberapi_store::StoreFuture<u32> {
                unreachable!()
            }
            fn revoke_account_sessions(&self, _: AccountId) -> cyberapi_store::StoreFuture<u32> {
                unreachable!()
            }
        }

        cx.update(gpui_kit::init);
        let store = MemoryStore::new();
        let alice = MentionAccount {
            id: AccountId::new("alice-id"),
            name: "alice".into(),
            display_name: "Alice".into(),
        };
        let bob = MentionAccount {
            id: AccountId::new("bob-id"),
            name: "bob".into(),
            display_name: "Bob".into(),
        };
        store.set_comment_actor(alice.clone()).expect("alice");
        let project = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "WebProj".into(),
            ..Default::default()
        }))
        .expect("project");
        let api = pollster::block_on(
            store
                .storage()
                .tree()
                .create_api(project.id.clone(), None, "Ping".into()),
        )
        .expect("api")
        .item;
        store
            .set_mentionable_accounts(project.id.clone(), vec![alice, bob.clone()])
            .expect("members");
        pollster::block_on(store.comments().add_comment(NewComment {
            collection: project.id,
            api: api.id,
            body: "Web ping @bob".into(),
        }))
        .expect("comment");
        store.set_comment_actor(bob.clone()).expect("bob");

        let bob_me = Me {
            account: cyberapi_core::directory::AccountInfo {
                id: bob.id,
                name: bob.name,
                display_name: bob.display_name,
                admin: false,
                disabled: false,
                demo: false,
                active_sessions: 0,
            },
            teams: Vec::new(),
        };
        let extras = Extras {
            directory: Some(Arc::new(WebDir(bob_me))),
            comments: Some(store.comments()),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
            AppStore::global(cx)
                .state()
                .clone()
                .update(cx, |app, cx| app.reload_me(cx));
        });
        cx.run_until_parked();

        cx.update(|cx| {
            let mentions = AppStore::global(cx).mentions().read(cx);
            assert!(
                mentions.has_poll_task(),
                "AppStore init/reload_me must start mention polling"
            );
            assert_eq!(
                mentions.unread_count(),
                1,
                "reload_me must fetch unread mentions on Web"
            );
        });
    }
}
