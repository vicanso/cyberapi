//! End-to-end store, runner, and multi-tab GPUI workspace memory/perf benchmarks.
//!
//! Run in release mode for Before/After comparison:
//! `cargo test --release -p cyberapi-gui --test perf_workspace_and_store_bench -- --nocapture --test-threads=1`

use cyberapi_core::assertions::{Assertion, Op, Subject};
use cyberapi_core::import::ImportItem;
use cyberapi_core::inherit::Inherited;
use cyberapi_core::model::{HttpMethod, HttpRequest, VariableCategory};
use cyberapi_core::response::{Exchange, HttpResponse, HttpStats};
use cyberapi_core::run::RunOptions;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::template::{Answers, NoEnv, NoFiles, NoOp};
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_gui::WorkspaceView;
use cyberapi_gui::states::AppStore;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_service::{RunStep, ScriptEngine, Sender, Tokens, run_with_options};
use cyberapi_store::{MemoryStore, NewCollection, NewVariable, Storage};
use cyberapi_store_turso::TursoStore;
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, px, size};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct CountingPeakAlloc;

static LIVE_BYTES: AtomicIsize = AtomicIsize::new(0);
static PEAK_BYTES: AtomicIsize = AtomicIsize::new(0);
static TOTAL_ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: CountingPeakAlloc = CountingPeakAlloc;

unsafe impl GlobalAlloc for CountingPeakAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            record_alloc(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE_BYTES.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(ptr, layout, new_size) };
        if !next.is_null() {
            let diff = new_size as isize - layout.size() as isize;
            let live = LIVE_BYTES.fetch_add(diff, Ordering::Relaxed) + diff;
            update_peak(live);
            TOTAL_ALLOC_BYTES.fetch_add(new_size, Ordering::Relaxed);
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        next
    }
}

fn record_alloc(size: usize) {
    let live = LIVE_BYTES.fetch_add(size as isize, Ordering::Relaxed) + size as isize;
    update_peak(live);
    TOTAL_ALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
    ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
}

fn update_peak(live: isize) {
    let mut current = PEAK_BYTES.load(Ordering::Relaxed);
    while live > current {
        match PEAK_BYTES.compare_exchange_weak(current, live, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct MemSnapshot {
    live: isize,
    peak_delta: isize,
    total_alloc: usize,
    alloc_count: usize,
}

fn measure<T>(work: impl FnOnce() -> T) -> (T, Duration, MemSnapshot) {
    let base_live = LIVE_BYTES.load(Ordering::SeqCst);
    PEAK_BYTES.store(base_live, Ordering::SeqCst);
    let base_total = TOTAL_ALLOC_BYTES.load(Ordering::SeqCst);
    let base_count = ALLOC_COUNT.load(Ordering::SeqCst);

    let start = Instant::now();
    let out = work();
    let elapsed = start.elapsed();

    let end_live = LIVE_BYTES.load(Ordering::SeqCst);
    let peak = PEAK_BYTES.load(Ordering::SeqCst);
    let snap = MemSnapshot {
        live: end_live - base_live,
        peak_delta: (peak - base_live).max(0),
        total_alloc: TOTAL_ALLOC_BYTES.load(Ordering::SeqCst).saturating_sub(base_total),
        alloc_count: ALLOC_COUNT.load(Ordering::SeqCst).saturating_sub(base_count),
    };
    (out, elapsed, snap)
}

fn median(samples: &mut [Duration]) -> Duration {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

fn iterations(release_iters: usize) -> usize {
    if cfg!(debug_assertions) { 2 } else { release_iters }
}

fn build_json_payload(target_bytes: usize, tag: &str) -> Vec<u8> {
    let mut out = String::with_capacity(target_bytes + 512);
    out.push_str(r#"{"code":0,"tag":""#);
    out.push_str(tag);
    out.push_str(r#"","items":["#);
    let mut idx = 0usize;
    while out.len() < target_bytes {
        if idx > 0 {
            out.push(',');
        }
        let line = format!(
            r#"{{"id":"01ARZ3NDEKTSV4RRFFQ6{idx:06}","kind":"order","ok":true,"amount":{},"nested":{{"city":"Hangzhou","sku":"SKU-{idx:04}"}}}}"#,
            100 + (idx % 900)
        );
        out.push_str(&line);
        idx += 1;
    }
    out.push_str("]}");
    out.into_bytes()
}

fn large_request(i: usize) -> HttpRequest {
    let schema = r#"{"type":"object","required":["code","items"],"properties":{"code":{"type":"integer"},"items":{"type":"array"}}}"#;
    let padded_body = format!("{{\"index\":{i},\"pad\":\"{}\"}}", "x".repeat(6 * 1024));
    HttpRequest {
        method: HttpMethod::Post,
        uri: format!("https://bench.local/api/v1/orders/{i}"),
        body: padded_body,
        assertions: vec![Assertion {
            enabled: true,
            subject: Subject::Schema,
            op: Op::Conforms,
            expected: schema.into(),
            ..Default::default()
        }],
        request_schema: Some(schema.into()),
        pre_request_script: "pm.variables.set('rt_step', String(1));".into(),
        post_response_script: "pm.test('ok', () => pm.expect(pm.response.code).to.equal(200));".into(),
        ..Default::default()
    }
}

fn seed_history_and_tree(
    storage: &Storage,
    api_count: usize,
    history_count: usize,
    body_bytes: usize,
) -> (CollectionId, Vec<ItemId>) {
    pollster::block_on(async move {
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "History Bench".into(),
                ..Default::default()
            })
            .await
            .expect("create collection");
        let f1 = storage
            .tree()
            .create_folder(collection.id.clone(), None, "Folder A".into())
            .await
            .expect("folder 1")
            .item
            .id;
        let f2 = storage
            .tree()
            .create_folder(collection.id.clone(), None, "Folder B".into())
            .await
            .expect("folder 2")
            .item
            .id;

        let items: Vec<ImportItem> = (0..api_count)
            .map(|i| ImportItem::Api {
                name: format!("API {i}"),
                request: Box::new(large_request(i)),
            })
            .collect();
        let imported = storage
            .tree()
            .import(collection.id.clone(), Some(f1.clone()), items)
            .await
            .expect("import apis");
        let target_api = imported.apis[0].id.clone();
        let payload = build_json_payload(body_bytes, "hist");

        for h in 0..history_count {
            let response = HttpResponse {
                api: target_api.clone(),
                collection: collection.id.clone(),
                request: large_request(h),
                url: format!("https://bench.local/api/v1/orders/{h}"),
                status: Some(200),
                headers: vec![("content-type".into(), "application/json".into())],
                body: payload.clone(),
                body_size: payload.len() as u64,
                latency: Duration::from_millis(12),
                ..Default::default()
            };
            storage
                .history()
                .add(response, history_count + 5)
                .await
                .expect("add history");
        }
        (collection.id, vec![target_api, f2])
    })
}

#[test]
fn bench_04_store_history_and_tree_mutations() {
    let body_bytes = if cfg!(debug_assertions) { 64 * 1024 } else { 512 * 1024 };
    let history_count = if cfg!(debug_assertions) { 10 } else { 40 };
    let api_count = if cfg!(debug_assertions) { 40 } else { 250 };

    let dir = tempfile::tempdir().expect("tempdir");
    let turso = pollster::block_on(TursoStore::open(&dir.path().join("bench.db"))).expect("turso open");
    let turso_storage = turso.storage();
    let (turso_col, turso_ids) = seed_history_and_tree(&turso_storage, api_count, history_count, body_bytes);
    let (turso_api, turso_f2) = (turso_ids[0].clone(), turso_ids[1].clone());

    let n = iterations(5);
    let mut turso_times = Vec::with_capacity(n);
    let mut turso_peak = 0isize;
    let mut turso_total = 0usize;
    let mut turso_allocs = 0usize;
    for i in 0..n {
        let to_folder = if i % 2 == 0 { Some(turso_f2.clone()) } else { None };
        let (count, dt, mem) = measure(|| {
            pollster::block_on(async {
                let list = turso_storage
                    .history()
                    .summaries(turso_col.clone(), turso_api.clone())
                    .await
                    .expect("summaries");
                let newest = turso_storage
                    .history()
                    .get(turso_col.clone(), turso_api.clone(), list[0].id.clone())
                    .await
                    .expect("get newest");
                let recent = turso_storage
                    .history()
                    .recent(turso_col.clone(), history_count)
                    .await
                    .expect("recent");
                turso_storage
                    .tree()
                    .move_item(
                        turso_col.clone(),
                        turso_api.clone(),
                        cyberapi_core::tree::Placement {
                            parent: to_folder,
                            before: None,
                        },
                    )
                    .await
                    .expect("move");
                black_box((list.len(), newest.body.len(), recent.len()))
            })
        });
        assert_eq!(count.0, history_count);
        assert!(count.1 >= body_bytes);
        assert_eq!(count.2, history_count);
        turso_times.push(dt);
        turso_peak = turso_peak.max(mem.peak_delta);
        turso_total = turso_total.max(mem.total_alloc);
        turso_allocs = turso_allocs.max(mem.alloc_count);
    }

    let mem_store = MemoryStore::new().storage();
    let (mem_col, mem_ids) = seed_history_and_tree(&mem_store, api_count, history_count, body_bytes);
    let (mem_api, mem_f2) = (mem_ids[0].clone(), mem_ids[1].clone());
    let mut mem_times = Vec::with_capacity(n);
    let mut mem_peak = 0isize;
    let mut mem_total = 0usize;
    let mut mem_allocs = 0usize;
    for i in 0..n {
        let to_folder = if i % 2 == 0 { Some(mem_f2.clone()) } else { None };
        let (count, dt, mem) = measure(|| {
            pollster::block_on(async {
                let list = mem_store
                    .history()
                    .summaries(mem_col.clone(), mem_api.clone())
                    .await
                    .expect("summaries");
                let newest = mem_store
                    .history()
                    .get(mem_col.clone(), mem_api.clone(), list[0].id.clone())
                    .await
                    .expect("get newest");
                let recent = mem_store
                    .history()
                    .recent(mem_col.clone(), history_count)
                    .await
                    .expect("recent");
                mem_store
                    .tree()
                    .move_item(
                        mem_col.clone(),
                        mem_api.clone(),
                        cyberapi_core::tree::Placement {
                            parent: to_folder,
                            before: None,
                        },
                    )
                    .await
                    .expect("move");
                black_box((list.len(), newest.body.len(), recent.len()))
            })
        });
        assert_eq!(count.0, history_count);
        assert_eq!(count.2, history_count);
        mem_times.push(dt);
        mem_peak = mem_peak.max(mem.peak_delta);
        mem_total = mem_total.max(mem.total_alloc);
        mem_allocs = mem_allocs.max(mem.alloc_count);
    }

    println!(
        "[BENCH-04 turso_history_tree] p50={:.2}ms peak={}B total={}B allocs={}",
        median(&mut turso_times).as_secs_f64() * 1000.0,
        turso_peak,
        turso_total,
        turso_allocs
    );
    println!(
        "[BENCH-04 mem_history_tree]   p50={:.2}ms peak={}B total={}B allocs={}",
        median(&mut mem_times).as_secs_f64() * 1000.0,
        mem_peak,
        mem_total,
        mem_allocs
    );
    #[cfg(not(debug_assertions))]
    {
        assert!(turso_peak < 16_000_000, "turso history peak regression: {turso_peak}");
        assert!(mem_peak < 3_000_000, "mem history peak regression: {mem_peak}");
    }
}

struct MockRunnerEngine;

impl HttpEngine for MockRunnerEngine {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        Box::pin(async move {
            let body = format!(
                r#"{{"code":0,"url":"{}","items":[{{"id":1,"status":"ok"}},{{"id":2,"status":"ok"}}]}}"#,
                request.url
            )
            .into_bytes();
            let body_size = body.len() as u64;
            Ok(Exchange {
                status: 200,
                headers: vec![("content-type".into(), "application/json".into())],
                body,
                body_size,
                stats: HttpStats::default(),
                truncated: false,
                trailers: Vec::new(),
                stream: None,
                ..Default::default()
            })
        })
    }
}

#[test]
fn bench_05_runner_scripts_and_variables() {
    let store = MemoryStore::new().storage();
    let step_count = if cfg!(debug_assertions) { 4 } else { 25 };
    let schema = r#"{
        "type": "object",
        "required": ["code", "items"],
        "properties": {
            "code": { "type": "integer", "const": 0 },
            "items": {
                "type": "array",
                "items": { "type": "object", "required": ["id", "status"] }
            }
        }
    }"#;

    let (collection, steps) = pollster::block_on(async {
        let col = store
            .collections()
            .create(NewCollection {
                name: "Runner Bench".into(),
                ..Default::default()
            })
            .await
            .expect("create col");
        for v in 0..30 {
            let category = match v % 3 {
                0 => VariableCategory::Environment,
                1 => VariableCategory::Custom,
                _ => VariableCategory::GlobalRequestHeader,
            };
            store
                .variables()
                .create(NewVariable {
                    collection: col.id.clone(),
                    category,
                    name: format!("VAR_{v}"),
                    value: format!("val_{v}"),
                    enabled: true,
                    environment: None,
                })
                .await
                .expect("create var");
        }
        let mut steps = Vec::with_capacity(step_count);
        for i in 0..step_count {
            let api = store
                .tree()
                .create_api(col.id.clone(), None, format!("Step {i}"))
                .await
                .expect("create api")
                .item;
            steps.push(RunStep {
                api: api.id,
                name: format!("Step {i}"),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("https://bench.local/step/{i}?token={{{{VAR_0}}}}"),
                    pre_request_script: "const n = Number(pm.variables.get('counter') || '0') + 1; pm.variables.set('counter', String(n));".into(),
                    post_response_script: "pm.test('status 200', () => pm.expect(pm.response.code).to.equal(200));".into(),
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Schema,
                        op: Op::Conforms,
                        expected: schema.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                inherited: Inherited::default(),
                condition: Default::default(),
            });
        }
        (col.id, steps)
    });

    let sender = Sender {
        storage: store,
        engine: Arc::new(MockRunnerEngine),
        files: Arc::new(NoFiles("none")),
        env: Arc::new(NoEnv("none")),
        op: Arc::new(NoOp("none")),
        user_agent: "CyberAPI-Bench/1.0".into(),
        timeouts: Default::default(),
        sending: Default::default(),
        inherited: Inherited::default(),
        environment: None,
        tokens: Arc::new(Tokens::default()),
        secrets: SecretValues::default(),
        runtime: Vec::new(),
        cookie_scope: cyberapi_core::cookie::CookieScope::Shared,
        scripts: ScriptEngine::default(),
    };

    let n = iterations(3);
    let mut times = Vec::with_capacity(n);
    let mut peak = 0isize;
    let mut allocs = 0usize;
    for _ in 0..n {
        let sender = sender.clone();
        let collection = collection.clone();
        let steps = steps.clone();
        let passed = Arc::new(AtomicUsize::new(0));
        let count_ref = passed.clone();
        let (_, dt, mem) = measure(|| {
            pollster::block_on(run_with_options(
                sender,
                collection,
                steps,
                Vec::new(),
                Answers::default(),
                RunOptions::default(),
                Arc::new(|_| Box::pin(async {})),
                Arc::new(move |res| {
                    if res.held() {
                        count_ref.fetch_add(1, Ordering::Relaxed);
                    }
                }),
            ));
        });
        assert_eq!(passed.load(Ordering::Relaxed), step_count);
        times.push(dt);
        peak = peak.max(mem.peak_delta);
        allocs = allocs.max(mem.alloc_count);
    }

    println!(
        "[BENCH-05 runner_{step_count}_steps] p50={:.2}ms peak={}B allocs={}",
        median(&mut times).as_secs_f64() * 1000.0,
        peak,
        allocs
    );
    #[cfg(not(debug_assertions))]
    {
        assert!(peak < 1_200_000, "runner peak regression: {peak}");
    }
}

struct BigJsonMockEngine {
    target_bytes: usize,
}

impl HttpEngine for BigJsonMockEngine {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        let target_bytes = self.target_bytes;
        Box::pin(async move {
            let body = build_json_payload(target_bytes, &request.url);
            let body_size = body.len() as u64;
            Ok(Exchange {
                status: 200,
                headers: vec![("content-type".into(), "application/json".into())],
                body,
                body_size,
                stats: HttpStats::default(),
                truncated: false,
                trailers: Vec::new(),
                stream: None,
                ..Default::default()
            })
        })
    }
}

#[gpui_kit::test]
async fn bench_06_workspace_multi_tab_live_memory(cx: &mut TestAppContext) {
    let tab_count = 12usize;
    let body_bytes = if cfg!(debug_assertions) {
        128 * 1024
    } else {
        1024 * 1024
    };

    let storage = MemoryStore::new().storage();
    let (collection, apis) = pollster::block_on(async {
        let col = storage
            .collections()
            .create(NewCollection {
                name: "MultiTab Bench".into(),
                ..Default::default()
            })
            .await
            .expect("create col");
        let items: Vec<ImportItem> = (0..tab_count)
            .map(|i| ImportItem::Api {
                name: format!("Orders {i}"),
                request: Box::new(HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("https://bench.local/orders/{i}"),
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Json,
                        target: "$.code".into(),
                        op: Op::Equals,
                        expected: "0".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
            })
            .collect();
        let imported = storage
            .tree()
            .import(col.id.clone(), None, items)
            .await
            .expect("import");
        (col, imported.apis)
    });

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        AppStore::init_isolated(
            storage,
            Arc::new(BigJsonMockEngine {
                target_bytes: body_bytes,
            }),
            cx,
        );
    });

    let mut holder: Option<Entity<WorkspaceView>> = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(1440.), px(900.)), |window, cx| {
            let view = cx.new(|cx| WorkspaceView::new(collection.clone(), window, cx));
            holder = Some(view.clone());
            Root::new(view, window, cx)
        })
        .into();
    let view = holder.expect("workspace view");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .expect("render");
    let state = cx.read(|cx| view.read(cx).state().clone());

    let (_, dt, mem) = measure(|| {
        for api in &apis {
            state.update(cx, |state, cx| state.select(&api.id, cx));
            cx.run_until_parked();
            let api = cx.read(|cx| state.read(cx).api().cloned()).expect("selected api");
            api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .expect("render frame");
        }

        // Cycle through all 12 tabs once to simulate active switching
        for api in &apis {
            state.update(cx, |state, cx| state.select(&api.id, cx));
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .expect("render frame");
        }

        // Toggle Tree -> Pretty -> Wire -> Body on the active ResponsePanel
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            win.click(("response-json-view", 2usize), cx);
        })
        .expect("click tree");
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            win.click(("response-json-view", 0usize), cx);
        })
        .expect("click pretty");
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            win.within("response-tabs").click(4usize, cx);
        })
        .expect("click wire");
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            win.within("response-tabs").click(0usize, cx);
        })
        .expect("click body");
        cx.run_until_parked();
        cx.update_window(window, |_, win, cx| win.render_frame(cx))
            .expect("final render");
    });

    assert_eq!(cx.read(|cx| state.read(cx).tabs().len()), tab_count);
    println!(
        "[BENCH-06 workspace_12tabs_1MiB] elapsed={:.2}ms live_delta={}B peak_delta={}B total_alloc={}B",
        dt.as_secs_f64() * 1000.0,
        mem.live,
        mem.peak_delta,
        mem.total_alloc
    );
    #[cfg(not(debug_assertions))]
    {
        assert!(mem.live < 125_000_000, "workspace live_delta regression: {}", mem.live);
        assert!(
            mem.peak_delta < 135_000_000,
            "workspace peak_delta regression: {}",
            mem.peak_delta
        );
    }
    drop(view);
    let _ = window.update(cx, |_, win, _| win.remove_window());
}
