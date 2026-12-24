use super::super::*;
use crate::states::ApiState;
use cyberapi_core::ItemId;
use cyberapi_core::cookie::CookieScope;
use cyberapi_core::model::Collection;
use cyberapi_service::Sender;
use cyberapi_store::Storage;
use gpui_kit::AppContext as _;
use std::sync::Arc;

use cyberapi_core::model::{HttpRequest, KvParam};
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::response::Exchange;
use cyberapi_core::template::NoFiles;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_store::NewCollection;
use gpui_kit::{Entity, TestAppContext};

/// Answers every request with `200 ok`, or never.
pub(super) struct Engine {
    answers: bool,
}

impl HttpEngine for Engine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        if self.answers {
            Box::pin(async {
                Ok(Exchange {
                    status: 200,
                    body: b"ok".to_vec(),
                    ..Default::default()
                })
            })
        } else {
            Box::pin(std::future::pending())
        }
    }
}

pub(super) fn sender(storage: &Storage, answers: bool) -> Sender {
    Sender {
        storage: storage.clone(),
        engine: Arc::new(Engine { answers }),
        files: Arc::new(NoFiles("no files in tests")),
        env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
        op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
        user_agent: "CyberAPI/test".into(),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment: None,
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: CookieScope::Shared,
        scripts: Default::default(),
    }
}

pub(super) async fn project(storage: &Storage) -> Collection {
    storage
        .collections()
        .create(NewCollection {
            name: "p".into(),
            ..Default::default()
        })
        .await
        .expect("create")
}

pub(super) fn open(storage: &Storage, collection: Collection, cx: &mut TestAppContext) -> Entity<WorkspaceState> {
    let state = cx.new(|cx| WorkspaceState::new(sender(storage, true), collection, cx));
    cx.run_until_parked();
    state
}

pub(super) fn row_names(state: &Entity<WorkspaceState>, cx: &mut TestAppContext) -> Vec<String> {
    state.read_with(cx, |state, _| {
        state
            .rows()
            .iter()
            .map(|row| {
                let name = state
                    .tree()
                    .get(&row.id)
                    .map(|node| node.name().to_string())
                    .unwrap_or_default();
                format!("{}{name}", "  ".repeat(row.depth))
            })
            .collect()
    })
}

pub(super) fn find(state: &Entity<WorkspaceState>, name: &str, cx: &mut TestAppContext) -> ItemId {
    state.read_with(cx, |state, _| {
        state
            .tree()
            .roots()
            .flat_map(|root| std::iter::once(root.id().clone()).chain(state.tree().descendants(root.id())))
            .find(|id| state.tree().get(id).is_some_and(|node| node.name() == name))
            .unwrap_or_else(|| panic!("no item named {name}"))
    })
}

pub(super) fn editor(state: &Entity<WorkspaceState>, cx: &mut TestAppContext) -> Entity<ApiState> {
    state.read_with(cx, |state, _| state.api().cloned().expect("an editor"))
}

pub(super) fn stored(storage: &Storage, collection: &Collection, api: &ItemId) -> HttpRequest {
    let data = pollster::block_on(storage.tree().load(collection.id.clone())).expect("load");
    data.apis
        .into_iter()
        .find(|found| &found.id == api)
        .expect("the API")
        .request
}

pub(super) fn header(key: &str, value: &str) -> KvParam {
    KvParam {
        key: key.into(),
        value: value.into(),
        enabled: true,
        ..Default::default()
    }
}
