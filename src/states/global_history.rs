//! Cross-project recent response history with multi-dimensional client-side filtering.

use super::{AppStore, Load};
use cyberapi_core::model::{Collection, HttpMethod};
use cyberapi_core::response::{HttpResponse, RECENT_LIMIT};
use cyberapi_core::search::matches_text_or_pinyin;
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_store::{Storage, StoreError};
use gpui_kit::{AppContext as _, Context, Subscription};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

/// HTTP/gRPC status group filter for global history entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusFilter {
    #[default]
    All,
    S2xx,
    S3xx,
    S4xx,
    S5xx,
    Error,
}

impl StatusFilter {
    pub const ALL: [Self; 6] = [Self::All, Self::S2xx, Self::S3xx, Self::S4xx, Self::S5xx, Self::Error];

    /// Whether `response` matches this status group filter.
    pub fn matches(self, response: &HttpResponse) -> bool {
        if self == Self::All {
            return true;
        }
        match (response.grpc_status(), response.status) {
            (_, None) => self == Self::Error,
            (Some(grpc), Some(code)) if !grpc.is_ok() => match code {
                400..=499 => matches!(self, Self::S4xx | Self::Error),
                500.. => matches!(self, Self::S5xx | Self::Error),
                _ => self == Self::Error,
            },
            (Some(_), Some(_)) => self == Self::S2xx,
            (None, Some(code)) => matches!(
                (self, code),
                (Self::S2xx, 200..=299) | (Self::S3xx, 300..=399) | (Self::S4xx, 400..=499) | (Self::S5xx, 500..)
            ),
        }
    }
}

/// Minimum response latency threshold filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LatencyFilter {
    #[default]
    All,
    Ms200,
    Ms500,
    Sec1,
    Sec3,
}

impl LatencyFilter {
    pub const ALL: [Self; 5] = [Self::All, Self::Ms200, Self::Ms500, Self::Sec1, Self::Sec3];

    pub fn threshold(self) -> Option<Duration> {
        match self {
            Self::All => None,
            Self::Ms200 => Some(Duration::from_millis(200)),
            Self::Ms500 => Some(Duration::from_millis(500)),
            Self::Sec1 => Some(Duration::from_secs(1)),
            Self::Sec3 => Some(Duration::from_secs(3)),
        }
    }

    pub fn matches(self, latency: Duration) -> bool {
        self.threshold().is_none_or(|min| latency >= min)
    }
}

/// Active multi-dimensional filter state applied to loaded global history entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobalHistoryFilter {
    pub query: String,
    pub collection: Option<CollectionId>,
    pub method: Option<HttpMethod>,
    pub status: StatusFilter,
    pub latency: LatencyFilter,
}

impl GlobalHistoryFilter {
    pub fn is_default(&self) -> bool {
        self.query.trim().is_empty()
            && self.collection.is_none()
            && self.method.is_none()
            && self.status == StatusFilter::All
            && self.latency == LatencyFilter::All
    }

    /// Returns whether `entry` satisfies all active filter criteria.
    pub fn matches(&self, entry: &GlobalHistoryEntry) -> bool {
        if let Some(collection) = &self.collection
            && &entry.collection.id != collection
        {
            return false;
        }
        if let Some(method) = self.method
            && entry.response.request.method != method
        {
            return false;
        }
        if !self.status.matches(&entry.response) {
            return false;
        }
        if !self.latency.matches(entry.response.latency) {
            return false;
        }
        let query = self.query.trim();
        if query.is_empty() {
            return true;
        }
        matches_text_or_pinyin(&entry.search, query)
            || (query.contains(char::is_whitespace)
                && query
                    .split_whitespace()
                    .all(|part| matches_text_or_pinyin(&entry.search, part)))
    }
}

/// One recent response summary annotated with its owning project and API name.
#[derive(Clone, Debug)]
pub struct GlobalHistoryEntry {
    pub collection: Collection,
    pub api_name: Option<String>,
    pub response: Arc<HttpResponse>,
    search: String,
}

impl GlobalHistoryEntry {
    fn new(collection: Collection, api_name: Option<String>, response: HttpResponse) -> Self {
        let status = match (response.grpc_status(), response.status) {
            (Some(grpc), _) => grpc.code.to_string(),
            (None, Some(code)) => code.to_string(),
            (None, None) => "error failed".to_string(),
        };
        let search = format!(
            "{} {} {} {} {} {status}",
            collection.name,
            api_name.as_deref().unwrap_or(""),
            response.request.method.as_str(),
            response.sent_path(),
            response.url,
        );
        Self {
            collection,
            api_name,
            response: Arc::new(response),
            search,
        }
    }
}

/// Loads recent summary responses across visible projects and resolves their names.
pub struct GlobalHistoryState {
    load: Load,
    collections: Vec<Collection>,
    entries: Vec<GlobalHistoryEntry>,
    load_gen: u64,
    _server: Option<Subscription>,
}

impl GlobalHistoryState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let server = AppStore::global(cx)
            .server()
            .cloned()
            .map(|server| cx.observe(&server, |this, _, cx| this.reload(cx)));
        let mut state = Self {
            load: Load::Loading,
            collections: Vec::new(),
            entries: Vec::new(),
            load_gen: 0,
            _server: server,
        };
        state.reload(cx);
        state
    }

    pub fn load(&self) -> &Load {
        &self.load
    }

    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }

    pub fn entries(&self) -> &[GlobalHistoryEntry] {
        &self.entries
    }

    pub fn filtered(&self, filter: &GlobalHistoryFilter) -> Vec<&GlobalHistoryEntry> {
        self.entries.iter().filter(|entry| filter.matches(entry)).collect()
    }

    /// Reloads recent responses across all currently visible projects.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let store = AppStore::global(cx);
        let storage = store.storage().clone();
        let server = store.server().cloned();
        if server.as_ref().is_some_and(|server| !server.read(cx).ready()) {
            self.load = Load::Loading;
            cx.notify();
            return;
        }
        self.load_gen = self.load_gen.wrapping_add(1);
        let load_gen = self.load_gen;
        self.load = Load::Loading;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let listed = cx.background_spawn(storage.collections().list()).await;
            let collections = match listed {
                Ok(collections) => collections,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| this.set_failed(load_gen, error, cx));
                    return;
                }
            };
            let Ok(Some(visible)) = this.update(cx, |_, cx| filter_visible(collections, server.as_ref(), cx)) else {
                return;
            };
            let result = cx
                .background_spawn(fetch_entries_for_visible(storage, visible.clone()))
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(entries) => this.apply_loaded(load_gen, visible, entries, cx),
                Err(error) => this.set_failed(load_gen, error, cx),
            });
        })
        .detach();
    }

    fn set_failed(&mut self, load_gen: u64, error: StoreError, cx: &mut Context<Self>) {
        if self.load_gen != load_gen {
            return;
        }
        self.load = Load::Failed(error);
        cx.notify();
    }

    fn apply_loaded(
        &mut self,
        load_gen: u64,
        visible: Vec<Collection>,
        entries: Vec<GlobalHistoryEntry>,
        cx: &mut Context<Self>,
    ) {
        if self.load_gen != load_gen {
            return;
        }
        self.collections = visible;
        self.entries = entries;
        self.load = Load::Loaded;
        cx.notify();
    }
}

fn filter_visible(
    collections: Vec<Collection>,
    server: Option<&gpui_kit::Entity<super::ServerState>>,
    cx: &gpui_kit::App,
) -> Option<Vec<Collection>> {
    let mut visible = if let Some(server) = server {
        let server = server.read(cx);
        if !server.ready() {
            return None;
        }
        collections.into_iter().filter(|col| !server.hides(&col.id)).collect()
    } else {
        collections
    };
    visible.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Some(visible)
}

async fn fetch_entries_for_visible(
    storage: Storage,
    visible: Vec<Collection>,
) -> Result<Vec<GlobalHistoryEntry>, StoreError> {
    let (by_collection, merged) = fetch_recent_responses(&storage, &visible).await?;
    let represented: BTreeSet<CollectionId> = merged.iter().map(|resp| resp.collection.clone()).collect();
    let api_names = load_outline_names(&storage, represented).await;
    Ok(build_entries(merged, &by_collection, &api_names))
}

async fn fetch_recent_responses(
    storage: &Storage,
    visible: &[Collection],
) -> Result<(HashMap<CollectionId, Collection>, Vec<HttpResponse>), StoreError> {
    let recent_calls: Vec<_> = visible
        .iter()
        .map(|col| storage.history().recent(col.id.clone(), RECENT_LIMIT))
        .collect();
    let recents = futures::future::join_all(recent_calls).await;

    let mut by_collection = HashMap::new();
    let mut merged = Vec::new();
    let mut first_error = None;
    let mut any_ok = false;

    for (col, res) in visible.iter().zip(recents) {
        by_collection.insert(col.id.clone(), col.clone());
        match res {
            Ok(items) => {
                any_ok = true;
                merged.extend(items);
            }
            Err(error) => {
                warn!(%error, collection = %col.id, "failed to read recent responses");
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }

    if !visible.is_empty()
        && !any_ok
        && let Some(error) = first_error
    {
        return Err(error);
    }

    merged.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
    Ok((by_collection, merged))
}

async fn load_outline_names(storage: &Storage, ids: BTreeSet<CollectionId>) -> HashMap<(CollectionId, ItemId), String> {
    let outline_calls: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let call = storage.tree().outline(id.clone());
            async move { (id, call.await) }
        })
        .collect();
    let outlines = futures::future::join_all(outline_calls).await;

    let mut api_names = HashMap::new();
    for (id, result) in outlines {
        match result {
            Ok(at) => {
                let tree = at.outline.config(&id).tree();
                for api in tree.apis {
                    api_names.insert((id.clone(), api.id), api.name);
                }
            }
            Err(error) => warn!(%error, collection = %id, "failed to read project outline for history names"),
        }
    }
    api_names
}

fn build_entries(
    merged: Vec<HttpResponse>,
    by_collection: &HashMap<CollectionId, Collection>,
    api_names: &HashMap<(CollectionId, ItemId), String>,
) -> Vec<GlobalHistoryEntry> {
    merged
        .into_iter()
        .filter_map(|response| {
            let collection = by_collection.get(&response.collection)?.clone();
            let api_name = api_names.get(&(collection.id.clone(), response.api.clone())).cloned();
            Some(GlobalHistoryEntry::new(collection, api_name, response))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use cyberapi_core::Timestamp;
    use cyberapi_core::model::HttpRequest;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_core::sync::CopyBinding;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection, ServerCopyStore, StoreFuture};
    use gpui_kit::TestAppContext;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct StubCopies(Vec<CopyBinding>);
    impl ServerCopyStore for StubCopies {
        fn copies(&self) -> StoreFuture<Vec<CopyBinding>> {
            let bound = self.0.clone();
            Box::pin(async move { Ok(bound) })
        }
        fn bind(&self, _: CopyBinding) -> StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn unbind(&self, _: CollectionId) -> StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn keep_copy(&self, _: Collection, _: cyberapi_core::sync::ProjectConfig) -> StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
    }

    struct ResponseSpec<'a> {
        collection: &'a CollectionId,
        api: &'a ItemId,
        method: HttpMethod,
        url: &'a str,
        status: Option<u16>,
        latency_ms: u64,
        created_unix: i64,
        headers: Vec<(String, String)>,
    }

    fn make_response(spec: ResponseSpec<'_>) -> HttpResponse {
        HttpResponse {
            collection: spec.collection.clone(),
            api: spec.api.clone(),
            request: HttpRequest {
                method: spec.method,
                uri: spec.url.into(),
                ..Default::default()
            },
            url: spec.url.into(),
            status: spec.status,
            latency: Duration::from_millis(spec.latency_ms),
            created_at: Timestamp::from_unix(spec.created_unix),
            headers: spec.headers,
            body: br#"{"ok":true}"#.to_vec(),
            ..Default::default()
        }
    }

    #[gpui_kit::test]
    async fn filters_hidden_server_copies_merges_and_applies_all_dimensions(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let clock = Arc::new(AtomicI64::new(100));
        let store_clock = clock.clone();
        let store = MemoryStore::with_clock(move || Timestamp::from_unix(store_clock.load(Ordering::Relaxed)));
        let storage = store.storage();

        let alpha = pollster::block_on(storage.collections().create(NewCollection {
            name: "Alpha Shop".into(),
            ..Default::default()
        }))
        .expect("create alpha");
        let beta = pollster::block_on(storage.collections().create(NewCollection {
            name: "Beta Billing".into(),
            ..Default::default()
        }))
        .expect("create beta");
        let hidden = pollster::block_on(storage.collections().create(NewCollection {
            name: "Hidden Team Copy".into(),
            ..Default::default()
        }))
        .expect("create hidden");

        let a_login = pollster::block_on(storage.tree().create_api(alpha.id.clone(), None, "User Login".into()))
            .expect("create alpha api")
            .item
            .id;
        let b_charge = pollster::block_on(storage.tree().create_api(beta.id.clone(), None, "Charge Card".into()))
            .expect("create beta api")
            .item
            .id;
        let h_secret = pollster::block_on(
            storage
                .tree()
                .create_api(hidden.id.clone(), None, "Secret Endpoint".into()),
        )
        .expect("create hidden api")
        .item
        .id;

        clock.store(100, Ordering::Relaxed);
        pollster::block_on(storage.history().add(
            make_response(ResponseSpec {
                collection: &alpha.id,
                api: &a_login,
                method: HttpMethod::Post,
                url: "https://shop.test/v1/login",
                status: Some(200),
                latency_ms: 120,
                created_unix: 1,
                headers: vec![],
            }),
            10,
        ))
        .expect("add alpha login");
        clock.store(300, Ordering::Relaxed);
        pollster::block_on(storage.history().add(
            make_response(ResponseSpec {
                collection: &beta.id,
                api: &b_charge,
                method: HttpMethod::Get,
                url: "https://billing.test/invoices",
                status: Some(503),
                latency_ms: 1_500,
                created_unix: 3,
                headers: vec![],
            }),
            10,
        ))
        .expect("add beta charge");
        clock.store(200, Ordering::Relaxed);
        pollster::block_on(storage.history().add(
            make_response(ResponseSpec {
                collection: &alpha.id,
                api: &a_login,
                method: HttpMethod::Delete,
                url: "https://shop.test/v1/session",
                status: None,
                latency_ms: 3_200,
                created_unix: 2,
                headers: vec![],
            }),
            10,
        ))
        .expect("add alpha delete");
        clock.store(900, Ordering::Relaxed);
        pollster::block_on(storage.history().add(
            make_response(ResponseSpec {
                collection: &hidden.id,
                api: &h_secret,
                method: HttpMethod::Get,
                url: "https://hidden.test/private",
                status: Some(200),
                latency_ms: 10,
                created_unix: 9,
                headers: vec![],
            }),
            10,
        ))
        .expect("add hidden secret");

        let copies: Arc<dyn ServerCopyStore> = Arc::new(StubCopies(vec![CopyBinding {
            collection: hidden.id.clone(),
            account: cyberapi_core::AccountId::new("another-account"),
            base: Some(1),
            unsynced: false,
        }]));
        let extras = Extras {
            copies: Some(copies),
            ..Default::default()
        };
        cx.update(|cx| {
            AppStore::init(storage, Arc::new(NoEngine), AppPrefs::default(), extras, cx);
        });
        cx.run_until_parked();

        let state = cx.new(GlobalHistoryState::new);
        cx.run_until_parked();

        state.read_with(cx, |state, _| {
            assert_eq!(state.load(), &Load::Loaded);
            // Hidden account copy must be excluded from both collections and entries.
            assert_eq!(state.collections().len(), 2);
            assert!(state.collections().iter().all(|c| c.id != hidden.id));
            assert_eq!(state.entries().len(), 3);
            // Merged newest-first across projects (3000 -> 2000 -> 1000).
            assert_eq!(state.entries()[0].response.url, "https://billing.test/invoices");
            assert_eq!(state.entries()[0].api_name.as_deref(), Some("Charge Card"));
            assert_eq!(state.entries()[1].response.url, "https://shop.test/v1/session");
            assert_eq!(state.entries()[2].response.url, "https://shop.test/v1/login");
            assert_eq!(state.entries()[2].api_name.as_deref(), Some("User Login"));

            // Keyword filter (matches project name, API name, URL, or pinyin).
            let by_keyword = state.filtered(&GlobalHistoryFilter {
                query: "billing".into(),
                ..Default::default()
            });
            assert_eq!(by_keyword.len(), 1);
            assert_eq!(by_keyword[0].collection.id, beta.id);

            // Project filter.
            let by_project = state.filtered(&GlobalHistoryFilter {
                collection: Some(alpha.id.clone()),
                ..Default::default()
            });
            assert_eq!(by_project.len(), 2);

            // Method filter.
            let by_method = state.filtered(&GlobalHistoryFilter {
                method: Some(HttpMethod::Post),
                ..Default::default()
            });
            assert_eq!(by_method.len(), 1);
            assert_eq!(by_method[0].response.url, "https://shop.test/v1/login");

            // Status filter (5xx & Error).
            let by_5xx = state.filtered(&GlobalHistoryFilter {
                status: StatusFilter::S5xx,
                ..Default::default()
            });
            assert_eq!(by_5xx.len(), 1);
            assert_eq!(by_5xx[0].response.status, Some(503));

            let by_error = state.filtered(&GlobalHistoryFilter {
                status: StatusFilter::Error,
                ..Default::default()
            });
            assert_eq!(by_error.len(), 1);
            assert_eq!(by_error[0].response.status, None);

            // Latency threshold filter.
            let by_latency_1s = state.filtered(&GlobalHistoryFilter {
                latency: LatencyFilter::Sec1,
                ..Default::default()
            });
            assert_eq!(by_latency_1s.len(), 2);
            let by_latency_3s = state.filtered(&GlobalHistoryFilter {
                latency: LatencyFilter::Sec3,
                ..Default::default()
            });
            assert_eq!(by_latency_3s.len(), 1);
            assert_eq!(by_latency_3s[0].response.url, "https://shop.test/v1/session");
        });
    }

    #[test]
    fn grpc_status_classifies_ok_as_2xx_and_non_zero_as_error() {
        let col = CollectionId::new("c1");
        let api = ItemId::new("a1");
        let ok = make_response(ResponseSpec {
            collection: &col,
            api: &api,
            method: HttpMethod::Grpc,
            url: "grpc://host/Svc/Call",
            status: Some(200),
            latency_ms: 50,
            created_unix: 1,
            headers: vec![("grpc-status".into(), "0".into())],
        });
        let denied = make_response(ResponseSpec {
            collection: &col,
            api: &api,
            method: HttpMethod::Grpc,
            url: "grpc://host/Svc/Call",
            status: Some(200),
            latency_ms: 50,
            created_unix: 2,
            headers: vec![("grpc-status".into(), "7".into())],
        });
        assert!(StatusFilter::S2xx.matches(&ok));
        assert!(!StatusFilter::Error.matches(&ok));
        assert!(!StatusFilter::S2xx.matches(&denied));
        assert!(StatusFilter::Error.matches(&denied));
    }
}
