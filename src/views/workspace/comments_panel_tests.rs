//! UI & render tests for [`CommentsPanel`] and `RequestTab::Comments` gating (#11).

use super::comments_panel::CommentsPanel;
use super::request_editor::RequestEditor;
use crate::Extras;
use crate::states::{ApiState, AppStore, ServerCopy, WorkspaceState};
use cyberapi_core::comments::{MentionAccount, NewComment};
use cyberapi_core::model::HttpRequest;
use cyberapi_core::prefs::{AppPrefs, RequestTab, SendPrefs, TextPrefs, Timeouts};
use cyberapi_core::sync::CopyBinding;
use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
use cyberapi_core::{AccountId, ItemId};
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_service::Sender;
use cyberapi_store::{MemoryStore, NewCollection, ServerCopyStore as _};
use gpui_kit::component::Root;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, Window, div, px, size,
};
use std::sync::Arc;

struct NoEngine;

impl HttpEngine for NoEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
}

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn setup_server_comments_env(
    cx: &mut TestAppContext,
) -> (MemoryStore, cyberapi_core::model::Collection, ItemId, AnyWindowHandle) {
    cx.update(gpui_kit::init);
    let store = MemoryStore::new();
    store
        .set_comment_actor(MentionAccount {
            id: AccountId::new("alice-id"),
            name: "alice".into(),
            display_name: "Alice".into(),
        })
        .expect("actor");
    let storage = store.storage();
    let comments = store.comments();
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "Team API".into(),
        ..Default::default()
    }))
    .expect("project");
    let api = pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "Orders".into()))
        .expect("api")
        .item;
    store
        .set_mentionable_accounts(
            collection.id.clone(),
            vec![
                MentionAccount {
                    id: AccountId::new("alice-id"),
                    name: "alice".into(),
                    display_name: "Alice".into(),
                },
                MentionAccount {
                    id: AccountId::new("bob-id"),
                    name: "bob".into(),
                    display_name: "Bob Chen".into(),
                },
            ],
        )
        .expect("members");
    let config = pollster::block_on(storage.tree().config(collection.id.clone()))
        .expect("cfg")
        .config;
    pollster::block_on(store.bind(CopyBinding {
        collection: collection.id.clone(),
        account: AccountId::new("alice-id"),
        base: Some(collection.revision),
        unsynced: false,
    }))
    .expect("bind");
    let extras = Extras {
        comments: Some(comments),
        copies: Some(Arc::new(store.clone())),
        ..Default::default()
    };
    cx.update(|cx| {
        AppStore::for_test_with(storage.clone(), Arc::new(NoEngine), extras, cx);
    });
    let _ = config;
    let window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(600.)), |window, cx| {
            Root::new(cx.new(|_| Blank), window, cx)
        })
        .into();
    (store, collection, api.id, window)
}

fn sender_for(storage: cyberapi_store::Storage) -> Sender {
    Sender {
        storage,
        engine: Arc::new(NoEngine),
        files: Arc::new(NoFiles("no files in tests")),
        env: Arc::new(NoEnv("no environment in tests")),
        op: Arc::new(NoOp("no 1Password in tests")),
        user_agent: "test".into(),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment: None,
        tokens: Arc::new(cyberapi_service::Tokens::stored()),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: cyberapi_core::cookie::CookieScope::Shared,
        scripts: Default::default(),
    }
}

#[gpui_kit::test]
fn request_editor_shows_comments_tab_only_on_synced_server_apis(cx: &mut TestAppContext) {
    let (store, collection, api_id, handle) = setup_server_comments_env(cx);
    let local_project = pollster::block_on(store.storage().collections().create(NewCollection {
        name: "Local".into(),
        ..Default::default()
    }))
    .expect("local");
    let local_api = pollster::block_on(store.storage().tree().create_api(
        local_project.id.clone(),
        None,
        "LocalCall".into(),
    ))
    .expect("local api")
    .item;

    let storage = store.storage();
    let copies: Arc<dyn cyberapi_store::ServerCopyStore> = Arc::new(store.clone());
    let (server_ws, server_api, local_ws, local_api_state) = cx.update(|cx| {
        let copy = ServerCopy::desktop(&collection, storage.clone(), copies, AccountId::new("alice-id"));
        let sws = cx.new(|cx| {
            WorkspaceState::server_copy(
                sender_for(storage.clone()),
                collection.clone(),
                storage.clone(),
                copy,
                cx,
            )
        });
        let sapi = cx.new(|cx| {
            ApiState::new(
                sender_for(storage.clone()),
                sws.downgrade(),
                &cyberapi_core::model::ApiSetting {
                    id: api_id.clone(),
                    collection: collection.id.clone(),
                    name: "Orders".into(),
                    request: HttpRequest::default(),
                    ..Default::default()
                },
                true,
                false,
                Arc::default(),
                cx,
            )
        });
        let lws = cx.new(|cx| WorkspaceState::new(sender_for(storage.clone()), local_project.clone(), cx));
        let lapi = cx.new(|cx| {
            ApiState::new(
                sender_for(storage.clone()),
                lws.downgrade(),
                &local_api,
                true,
                false,
                Arc::default(),
                cx,
            )
        });
        (sws, sapi, lws, lapi)
    });

    cx.run_until_parked();
    let (server_editor, local_editor) = handle
        .update(cx, |_, window, cx| {
            let se = cx.new(|cx| RequestEditor::new(server_ws.clone(), server_api.clone(), window, cx));
            let le = cx.new(|cx| RequestEditor::new(local_ws.clone(), local_api_state.clone(), window, cx));
            (se, le)
        })
        .expect("editors");

    cx.update(|cx| {
        assert!(
            server_editor.read(cx).visible_tabs(cx).contains(&RequestTab::Comments),
            "synced server API should expose Comments tab"
        );
        assert!(
            !local_editor.read(cx).visible_tabs(cx).contains(&RequestTab::Comments),
            "local project API must hide Comments tab"
        );
        assert_eq!(
            local_editor.read(cx).effective_tab(RequestTab::Comments, cx),
            RequestTab::Query
        );
    });

    // Creating a new API locally and marking it local-only must hide Comments tab and fall back.
    server_ws.update(cx, |ws, cx| ws.create_api(None, "Private".into(), cx));
    cx.run_until_parked();
    let private_id = server_ws
        .read_with(cx, |ws, _| ws.selected().cloned())
        .expect("private api selected");
    server_ws.update(cx, |ws, cx| ws.set_local(&private_id, true, cx));
    cx.run_until_parked();
    let private_api = server_ws.read_with(cx, |ws, _| ws.api().expect("private api").clone());
    let private_editor = cx
        .update_window(handle, |_, window, cx| {
            cx.new(|cx| RequestEditor::new(server_ws.clone(), private_api, window, cx))
        })
        .expect("private editor");

    cx.update(|cx| {
        assert!(
            !private_editor.read(cx).visible_tabs(cx).contains(&RequestTab::Comments),
            "local-only server API must hide Comments tab"
        );
        assert_eq!(
            private_editor.read(cx).effective_tab(RequestTab::Comments, cx),
            RequestTab::Query
        );
    });

    // Also verify scratch item hides Comments tab.
    let scratch_api = cx.update(|cx| {
        cx.new(|cx| {
            ApiState::new(
                sender_for(store.storage()),
                local_ws.downgrade(),
                &cyberapi_core::model::ApiSetting {
                    id: ItemId::new("scratch-1"),
                    collection: collection.id.clone(),
                    name: "Scratch".into(),
                    request: HttpRequest::default(),
                    ..Default::default()
                },
                true,
                true,
                Arc::default(),
                cx,
            )
        })
    });
    let scratch_editor = handle
        .update(cx, |_, window, cx| {
            cx.new(|cx| RequestEditor::new(server_ws.clone(), scratch_api, window, cx))
        })
        .expect("scratch editor");
    cx.update(|cx| {
        assert!(!scratch_editor.read(cx).visible_tabs(cx).contains(&RequestTab::Comments));
    });

    // When `query_in_url` hides Query on a bodyless GET without path params,
    // hidden `Comments` tab must fall back to the first visible tab (`Headers`),
    // never hidden `Query`.
    cx.update(|cx| {
        AppStore::global(cx).state().clone().update(cx, |app, cx| {
            app.set_text(
                TextPrefs {
                    query_in_url: true,
                    ..AppPrefs::default().text
                },
                cx,
            );
        });
    });
    let get_no_path_editor = handle
        .update(cx, |_, window, cx| {
            cx.new(|cx| RequestEditor::new(local_ws.clone(), local_api_state.clone(), window, cx))
        })
        .expect("get_no_path_editor");
    cx.update(|cx| {
        assert_eq!(
            get_no_path_editor.read(cx).effective_tab(RequestTab::Comments, cx),
            RequestTab::Headers
        );
    });
}

#[gpui_kit::test]
fn comments_panel_renders_thread_and_mention_autocomplete_in_light_and_dark(cx: &mut TestAppContext) {
    let (store, collection, api_id, _blank) = setup_server_comments_env(cx);
    pollster::block_on(store.comments().add_comment(NewComment {
        collection: collection.id.clone(),
        api: api_id.clone(),
        body: "Looks solid @bob!".into(),
    }))
    .expect("seed comment");

    let storage = store.storage();
    let copies: Arc<dyn cyberapi_store::ServerCopyStore> = Arc::new(store.clone());
    let (ws, api) = cx.update(|cx| {
        let copy = ServerCopy::desktop(&collection, storage.clone(), copies, AccountId::new("alice-id"));
        let ws = cx.new(|cx| {
            WorkspaceState::server_copy(
                sender_for(storage.clone()),
                collection.clone(),
                storage.clone(),
                copy,
                cx,
            )
        });
        let api = cx.new(|cx| {
            ApiState::new(
                sender_for(storage.clone()),
                ws.downgrade(),
                &cyberapi_core::model::ApiSetting {
                    id: api_id.clone(),
                    collection: collection.id.clone(),
                    name: "Orders".into(),
                    request: HttpRequest::default(),
                    ..Default::default()
                },
                true,
                false,
                Arc::default(),
                cx,
            )
        });
        (ws, api)
    });
    cx.run_until_parked();

    let mut holder: Option<Entity<CommentsPanel>> = None;
    let handle: AnyWindowHandle = cx
        .open_window(size(px(640.), px(480.)), |window, cx| {
            let panel = cx.new(|cx| CommentsPanel::new(ws.clone(), api.clone(), window, cx));
            holder = Some(panel.clone());
            Root::new(panel, window, cx)
        })
        .into();
    let panel = holder.expect("panel created");
    cx.run_until_parked();

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update_window(handle, |_, window, cx| {
            Theme::change(mode, Some(window), cx);
            window.render_frame(cx);
        })
        .expect("frame");
    }

    // Exercise typing `@bo`, picking `@bob`, submitting, and deleting.
    let mention_target = MentionAccount {
        id: AccountId::new("bob-id"),
        name: "bob".into(),
        display_name: "Bob Chen".into(),
    };
    cx.update_window(handle, |_, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.set_draft_for_test("Ping @bo", window, cx);
            panel.insert_mention_for_test(&mention_target, window, cx);
            assert_eq!(panel.draft_text(cx), "Ping @bob ");
            panel.submit_for_test(window, cx);
        });
    })
    .expect("submit");
    cx.run_until_parked();

    let listed = pollster::block_on(store.comments().list_comments(collection.id.clone(), api_id.clone()))
        .expect("listed after submit");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].body, "Ping @bob");
    assert_eq!(listed[1].mentions, vec!["bob".to_string()]);
    cx.update(|cx| {
        assert_eq!(ws.read(cx).comment_count(&api_id), 2);
    });

    // Render again with 2 comments and autocomplete visible in dark mode.
    cx.update_window(handle, |_, window, cx| {
        panel.update(cx, |panel, cx| panel.set_draft_for_test("Ask @", window, cx));
        window.render_frame(cx);
    })
    .expect("frame");

    let del_id = listed[1].id.clone();
    cx.update_window(handle, |_, window, cx| {
        panel.update(cx, |panel, cx| panel.delete_for_test(del_id, window, cx));
    })
    .expect("delete");
    cx.run_until_parked();

    let after_del = pollster::block_on(store.comments().list_comments(collection.id.clone(), api_id.clone()))
        .expect("listed after delete");
    assert_eq!(after_del.len(), 1);
    cx.update(|cx| {
        assert_eq!(ws.read(cx).comment_count(&api_id), 1);
    });

    // Teammate posts a comment remotely -> `refresh_comment_counts` updates
    // count, and `CommentsPanel` invalidates stale cache and reloads on render.
    let bob = MentionAccount {
        id: AccountId::new("bob-id"),
        name: "bob".into(),
        display_name: "Bob Chen".into(),
    };
    store.set_comment_actor(bob).expect("bob actor");
    pollster::block_on(store.comments().add_comment(NewComment {
        collection: collection.id.clone(),
        api: api_id.clone(),
        body: "Remote follow-up".into(),
    }))
    .expect("remote comment");
    ws.update(cx, |ws, cx| ws.refresh_comment_counts(cx));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
    })
    .expect("render after count change");
    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(ws.read(cx).comment_count(&api_id), 2);
        assert_eq!(panel.read(cx).loaded_comment_count(), 2);
    });

    // Same-count edge case (delete 1 + add 1 remotely) reloads when Comments
    // tab is reopened or navigated to via mention (`set_tab` bumps epoch).
    let old_id = after_del[0].id.clone();
    pollster::block_on(store.comments().delete_comment(collection.id.clone(), old_id)).expect("del old");
    pollster::block_on(store.comments().add_comment(NewComment {
        collection: collection.id,
        api: api_id.clone(),
        body: "Replaced note".into(),
    }))
    .expect("add replacement");
    ws.update(cx, |ws, cx| ws.set_tab(&api, RequestTab::Comments, cx));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
    })
    .expect("render after tab reactivation");
    cx.run_until_parked();

    cx.update(|cx| {
        assert!(panel.read(cx).has_comment_body("Replaced note"));
    });
}
