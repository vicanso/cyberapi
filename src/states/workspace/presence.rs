//! Ephemeral active-API teammate presence for shared server projects
//! (`POST /v1/presence`).
//!
//! Only runs when `self.copy.is_some()`. Scratch items and `local_only`
//! entries are stripped via `cyberapi_core::presence::sanitize_presence_api`
//! so private local item IDs never leave the machine.

use super::WorkspaceState;
use crate::pacing;
use crate::states::{AppStore, Load, ServerStatus};
use cyberapi_core::ItemId;
use cyberapi_core::presence::{ApiViewer, PresenceHeartbeat, sanitize_presence_api};
use gpui_kit::{AppContext as _, Context};

impl WorkspaceState {
    /// Active teammates currently viewing this shared project.
    pub fn peers(&self) -> &[ApiViewer] {
        &self.peers
    }

    /// Teammates currently viewing `id` (`local_only` and scratch items are
    /// never matched since their IDs are private to this machine).
    pub fn viewers_for(&self, id: &ItemId) -> Vec<&ApiViewer> {
        self.peers.iter().filter(|peer| peer.api.as_ref() == Some(id)).collect()
    }

    /// Privacy-filtered active API ID for presence heartbeats: `None` for
    /// local projects, scratch tabs, or `local_only` items/subtrees.
    pub fn presence_api(&self) -> Option<ItemId> {
        self.copy.as_ref()?;
        let opened = self.opened();
        let is_scratch = opened.is_some_and(|id| self.is_scratch(id));
        sanitize_presence_api(opened, is_scratch, &self.local_members())
    }

    pub(super) fn note_presence_change(&mut self, cx: &mut Context<Self>) {
        if self.copy.is_none() || self.load != Load::Loaded {
            return;
        }
        let next = self.presence_api();
        if self.last_presence_api.is_none() {
            self.last_presence_api = Some(next);
            self.send_presence(false, cx);
        } else if self.last_presence_api.as_ref() != Some(&next) {
            self.last_presence_api = Some(next);
            self.schedule_presence_debounce(cx);
        }
    }

    pub(super) fn schedule_presence_debounce(&mut self, cx: &mut Context<Self>) {
        if self.copy.is_none() || self.load != Load::Loaded {
            return;
        }
        self.presence_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pacing::PRESENCE_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.send_presence(false, cx));
        }));
    }

    /// Sends a lightweight presence heartbeat (`leaving: false`) or explicit
    /// departure notice (`leaving: true`) when `self.copy.is_some()`.
    pub fn send_presence(&mut self, leaving: bool, cx: &mut Context<Self>) {
        if self.copy.is_none() {
            return;
        }
        if leaving {
            if !self.peers.is_empty() {
                self.peers.clear();
                cx.notify();
            }
            self.leave_presence_on_release(cx);
            return;
        }
        if self.presence_suppressed(cx) {
            return;
        }
        let Some(transport) = cx.try_global::<AppStore>().and_then(|s| s.bridge_transport(cx)) else {
            return;
        };
        let api = self.presence_api();
        let heartbeat = PresenceHeartbeat {
            collection: self.collection.id.clone(),
            api: api.clone(),
            leaving: false,
        };
        self.last_presence_api = Some(api);
        self.presence_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { cyberapi_store_bridge::send_presence(&*transport, &heartbeat).await })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(peers) => {
                    if this.peers != peers {
                        this.peers = peers;
                        cx.notify();
                    }
                }
                Err(error) => {
                    tracing::debug!(%error, "presence heartbeat skipped");
                    if !this.peers.is_empty() {
                        this.peers.clear();
                        cx.notify();
                    }
                }
            });
        }));
    }

    /// Announces departure when leaving or closing a server workspace.
    pub fn leave_presence(&mut self, cx: &mut Context<Self>) {
        self.send_presence(true, cx);
    }

    /// Sends a detached `leaving: true` notice without notifying entity
    /// observers, safe to call from `Entity::on_release`.
    pub(super) fn leave_presence_on_release(&mut self, cx: &gpui_kit::App) {
        if self.copy.is_none() {
            return;
        }
        self.presence_debounce = None;
        self.presence_task = None;
        self.last_presence_api = Some(None);
        let Some(transport) = cx.try_global::<AppStore>().and_then(|s| s.bridge_transport(cx)) else {
            return;
        };
        let heartbeat = PresenceHeartbeat {
            collection: self.collection.id.clone(),
            api: None,
            leaving: true,
        };
        cx.background_spawn(async move {
            let _ = cyberapi_store_bridge::send_presence(&*transport, &heartbeat).await;
        })
        .detach();
    }

    fn presence_suppressed(&self, cx: &gpui_kit::App) -> bool {
        if self.unreachable().is_some() || pacing::page_hidden() {
            return true;
        }
        cx.try_global::<AppStore>()
            .and_then(|store| store.server())
            .is_some_and(|server| matches!(server.read(cx).status(), ServerStatus::Unreachable(_)))
    }

    #[cfg(test)]
    pub(crate) fn set_peers_for_test(&mut self, peers: Vec<ApiViewer>, cx: &mut Context<Self>) {
        self.peers = peers;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::Extras;
    use crate::states::copy::ServerCopy;
    use cyberapi_core::AccountId;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_core::presence::{ApiViewer, PresenceHeartbeat, PresenceReply};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use cyberapi_store_bridge::{PRESENCE_PATH, Response as BridgeResponse, Transport};
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const TEST_BEAT: Duration = Duration::from_secs(10);

    struct DummyEngine;

    impl HttpEngine for DummyEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    fn answers() -> Arc<dyn HttpEngine> {
        Arc::new(DummyEngine)
    }

    async fn project(storage: &Storage) -> Collection {
        storage
            .collections()
            .create(NewCollection {
                name: "Shared".into(),
                ..Default::default()
            })
            .await
            .expect("project")
    }

    #[derive(Default)]
    struct MockPresenceTransport {
        sent: Mutex<Vec<PresenceHeartbeat>>,
        reply_peers: Mutex<Vec<ApiViewer>>,
    }

    impl Transport for MockPresenceTransport {
        fn post(
            &self,
            path: &str,
            body: Vec<u8>,
        ) -> Pin<Box<dyn Future<Output = Result<BridgeResponse, String>> + Send>> {
            if path != PRESENCE_PATH {
                return Box::pin(async {
                    Ok(BridgeResponse {
                        status: 404,
                        body: Vec::new(),
                    })
                });
            }
            let hb: PresenceHeartbeat = serde_json::from_slice(&body).expect("presence json");
            self.sent.lock().expect("lock").push(hb);
            let peers = self.reply_peers.lock().expect("lock").clone();
            Box::pin(async move {
                Ok(BridgeResponse {
                    status: 200,
                    body: serde_json::to_vec(&PresenceReply { peers }).expect("encode"),
                })
            })
        }
    }

    fn init_app_with_transport(transport: Arc<MockPresenceTransport>, cx: &mut TestAppContext) {
        let store = MemoryStore::new().storage();
        cx.update(|cx| {
            AppStore::init(
                store,
                answers(),
                AppPrefs::default(),
                Extras {
                    ai_transport: Some(transport),
                    ..Default::default()
                },
                cx,
            );
        });
    }

    fn test_sender(storage: &Storage) -> Sender {
        Sender {
            storage: storage.clone(),
            engine: answers(),
            files: Arc::new(cyberapi_core::template::NoFiles("none")),
            env: Arc::new(cyberapi_core::template::NoEnv("none")),
            op: Arc::new(cyberapi_core::template::NoOp("none")),
            user_agent: "CyberAPI/test".into(),
            timeouts: Default::default(),
            sending: Default::default(),
            inherited: Default::default(),
            environment: None,
            tokens: Default::default(),
            secrets: Default::default(),
            runtime: Vec::new(),
            cookie_scope: Default::default(),
            scripts: Default::default(),
        }
    }

    #[gpui_kit::test]
    async fn presence_strips_scratch_and_local_only_and_sends_leave(cx: &mut TestAppContext) {
        let transport = Arc::new(MockPresenceTransport::default());
        init_app_with_transport(transport.clone(), cx);

        let server = MemoryStore::new().storage();
        let col = project(&server).await;
        let synced_api = server
            .tree()
            .create_api(col.id.clone(), None, "Synced".into())
            .await
            .expect("synced")
            .item;
        let col = server.collections().get(col.id.clone()).await.expect("col");

        // 1. Local project never sends presence heartbeats.
        let local_storage = MemoryStore::new().storage();
        let local_col = local_storage
            .collections()
            .create(NewCollection {
                name: "Local".into(),
                ..Default::default()
            })
            .await
            .expect("local col");
        let _local_ws: Entity<WorkspaceState> =
            cx.new(|cx| WorkspaceState::new(test_sender(&local_storage), local_col, cx));
        cx.run_until_parked();
        assert!(transport.sent.lock().expect("lock").is_empty());

        // 2. Server copy sends initial heartbeat (no API selected), then tracks synced vs private APIs.
        *transport.reply_peers.lock().expect("lock") = vec![ApiViewer {
            account: AccountId::new("u2"),
            name: "bob".into(),
            display_name: "Bob".into(),
            api: Some(synced_api.id.clone()),
        }];
        let ws = cx.new(|cx| {
            let copy = ServerCopy::page(&col, "alice".into());
            WorkspaceState::with_poll(
                test_sender(&server),
                col.clone(),
                Some((server.clone(), copy)),
                Some(TEST_BEAT),
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(ws.read_with(cx, |s, _| s.viewers_for(&synced_api.id).len()), 1);

        // Select synced API -> debounce sends Some(synced_api.id).
        ws.update(cx, |s, cx| s.select(&synced_api.id, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(pacing::PRESENCE_DEBOUNCE);
        cx.run_until_parked();
        assert_eq!(
            transport.sent.lock().expect("lock").last().and_then(|h| h.api.clone()),
            Some(synced_api.id.clone())
        );

        // Create and select scratch tab -> privacy guard strips `api` to `None`.
        ws.update(cx, |s, cx| s.new_scratch("Scratch".into(), cx));
        cx.run_until_parked();
        cx.executor().advance_clock(pacing::PRESENCE_DEBOUNCE);
        cx.run_until_parked();
        assert_eq!(
            transport.sent.lock().expect("lock").last().and_then(|h| h.api.clone()),
            None,
            "scratch tab ID must never leak in presence"
        );

        // Create a `local_only` folder with a child API -> privacy guard strips `api` to `None`.
        ws.update(cx, |s, cx| s.create_folder(None, "Local Folder".into(), cx));
        cx.run_until_parked();
        let local_folder = ws
            .read_with(cx, |s, _| s.selected().cloned())
            .expect("local folder selected");
        ws.update(cx, |s, cx| s.set_local(&local_folder, true, cx));
        cx.run_until_parked();
        ws.update(cx, |s, cx| {
            s.create_api(Some(local_folder), "Secret Child API".into(), cx)
        });
        cx.run_until_parked();
        cx.executor().advance_clock(pacing::PRESENCE_DEBOUNCE);
        cx.run_until_parked();
        let sent_private = transport.sent.lock().expect("lock").last().cloned().expect("sent");
        assert_eq!(sent_private.api, None, "local-only subtree API ID must never leak");

        // `leaving: true` clears peers and sends leaving flag.
        ws.update(cx, |s, cx| s.leave_presence(cx));
        cx.run_until_parked();
        let left = transport.sent.lock().expect("lock").last().cloned().expect("left");
        assert!(left.leaving);
        assert_eq!(left.api, None);
        assert!(ws.read_with(cx, |s, _| s.peers().is_empty()));

        // `page_hidden()` suppresses non-leaving heartbeats cleanly.
        struct VisibleGuard;
        impl Drop for VisibleGuard {
            fn drop(&mut self) {
                crate::set_page_visible(true);
            }
        }
        let _visible_guard = VisibleGuard;
        crate::set_page_visible(false);
        let count_before = transport.sent.lock().expect("lock").len();
        ws.update(cx, |s, cx| s.select(&synced_api.id, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(pacing::PRESENCE_DEBOUNCE);
        cx.run_until_parked();
        assert_eq!(transport.sent.lock().expect("lock").len(), count_before);
    }

    #[gpui_kit::test]
    async fn copy_looked_refreshes_presence_when_pulling(cx: &mut TestAppContext) {
        let transport = Arc::new(MockPresenceTransport::default());
        init_app_with_transport(transport.clone(), cx);

        let server = MemoryStore::new().storage();
        let col = project(&server).await;
        let synced_api = server
            .tree()
            .create_api(col.id.clone(), None, "Synced".into())
            .await
            .expect("synced")
            .item;
        let col = server.collections().get(col.id.clone()).await.expect("col");

        let ws = cx.new(|cx| {
            let copy = ServerCopy::page(&col, "alice".into());
            WorkspaceState::with_poll(
                test_sender(&server),
                col.clone(),
                Some((server.clone(), copy)),
                Some(TEST_BEAT),
                cx,
            )
        });
        cx.run_until_parked();
        ws.update(cx, |s, cx| s.select(&synced_api.id, cx));
        cx.run_until_parked();
        cx.executor().advance_clock(pacing::PRESENCE_DEBOUNCE);
        cx.run_until_parked();

        // Another user edits the server project -> revision bumps while local active API stays the same.
        server
            .tree()
            .create_api(col.id.clone(), None, "Remote Added".into())
            .await
            .expect("remote");
        let updated_col = server.collections().get(col.id.clone()).await.expect("updated");
        assert!(updated_col.revision > col.revision);

        let sent_before = transport.sent.lock().expect("lock").len();
        ws.update(cx, |s, cx| s.copy_looked(updated_col, cx));
        cx.run_until_parked();

        let sent = transport.sent.lock().expect("lock");
        assert!(
            sent.len() > sent_before,
            "Step::Pull must still send presence heartbeat"
        );
        let last = sent.last().expect("last heartbeat");
        assert!(!last.leaving);
        assert_eq!(last.api.as_ref(), Some(&synced_api.id));
    }

    struct WorkspaceHolder {
        view: Option<Entity<crate::WorkspaceView>>,
    }

    impl gpui_kit::Render for WorkspaceHolder {
        fn render(&mut self, _: &mut gpui_kit::Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
            use gpui_kit::{ParentElement as _, Styled as _};
            gpui_kit::div().size_full().children(self.view.clone())
        }
    }

    #[gpui_kit::test]
    async fn workspace_view_rebuild_preserves_presence_while_state_release_sends_leave(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let transport = Arc::new(MockPresenceTransport::default());
        cx.update(gpui_kit::init);
        init_app_with_transport(transport.clone(), cx);

        let server = MemoryStore::new().storage();
        let col = project(&server).await;
        let synced_api = server
            .tree()
            .create_api(col.id.clone(), None, "Synced".into())
            .await
            .expect("synced")
            .item;
        let col = server.collections().get(col.id.clone()).await.expect("col");
        *transport.reply_peers.lock().expect("lock") = vec![ApiViewer {
            account: AccountId::new("u2"),
            name: "bob".into(),
            display_name: "Bob".into(),
            api: Some(synced_api.id.clone()),
        }];

        let ws = cx.new(|cx| {
            let copy = ServerCopy::page(&col, "alice".into());
            WorkspaceState::with_poll(
                test_sender(&server),
                col.clone(),
                Some((server.clone(), copy)),
                None,
                cx,
            )
        });
        cx.run_until_parked();

        let mut holder_slot: Option<Entity<WorkspaceHolder>> = None;
        let window: gpui_kit::AnyWindowHandle = cx
            .open_window(gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(600.)), |window, cx| {
                let view = cx.new(|cx| crate::WorkspaceView::with_state(ws.clone(), window, cx));
                let holder = cx.new(|_| WorkspaceHolder { view: Some(view) });
                holder_slot = Some(holder.clone());
                gpui_kit::component::Root::new(holder, window, cx)
            })
            .into();
        let holder = holder_slot.expect("holder");
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .expect("first frame");
        cx.run_until_parked();

        // Simulate `CyberApi::follow_settings` rebuilding `WorkspaceView` on language change.
        let old_view = holder
            .read_with(cx, |h, _| h.view.as_ref().map(|v| v.downgrade()))
            .expect("old view");
        let ws_rebuild = ws.clone();
        cx.update_window(window, |_, window, cx| {
            holder.update(cx, |h, cx| {
                h.view = Some(cx.new(|cx| crate::WorkspaceView::with_state(ws_rebuild, window, cx)));
                cx.notify();
            });
            window.render_frame(cx);
        })
        .expect("rebuild view");
        cx.run_until_parked();
        assert!(old_view.upgrade().is_none(), "old WorkspaceView actually dropped");
        assert!(
            transport.sent.lock().expect("lock").iter().all(|h| !h.leaving),
            "rebuilding WorkspaceView must not emit leaving: true"
        );
        assert_eq!(ws.read_with(cx, |s, _| s.peers().len()), 1);

        // Leaving the project drops the last WorkspaceState handle and triggers leaving: true.
        let weak_ws = ws.downgrade();
        drop(ws);
        cx.update_window(window, |_, window, cx| {
            holder.update(cx, |h, cx| {
                h.view = None;
                cx.notify();
            });
            window.render_frame(cx);
        })
        .expect("leave workspace");
        cx.run_until_parked();

        assert!(weak_ws.upgrade().is_none(), "WorkspaceState dropped on leave");
        let last = transport
            .sent
            .lock()
            .expect("lock")
            .last()
            .cloned()
            .expect("leave sent");
        assert!(last.leaving);
        assert_eq!(last.api, None);
    }
}
