//! Zero-dependency CPU & heap allocation benchmarks for `cyberapi-core`.
//!
//! Run in release mode for Before/After comparison:
//! `cargo test --release -p cyberapi-core --test perf_memory_bench -- --nocapture --test-threads=1`

use cyberapi_core::assertions::{self, Assertion, Op, Subject};
use cyberapi_core::diff;
use cyberapi_core::local_only::{self, LocalItems};
use cyberapi_core::model::{ApiCategory, ApiSetting, Folder, HttpMethod, HttpRequest};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::search::{match_range, matches_text_or_pinyin};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::tree::Tree;
use cyberapi_core::{CollectionId, ItemId, Timestamp};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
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

fn build_realistic_json(target_bytes: usize, salt: usize) -> Vec<u8> {
    let mut out = String::with_capacity(target_bytes + 512);
    out.push_str(r#"{"code":0,"message":"ok","data":{"orders":["#);
    let mut idx = 0usize;
    while out.len() < target_bytes {
        if idx > 0 {
            out.push(',');
        }
        let price = 1995 + ((idx + salt) % 500);
        let paid = if (idx + salt).is_multiple_of(3) {
            "true"
        } else {
            "false"
        };
        let line = format!(
            r#"{{"id":"01ARZ3NDEKTSV4RRFFQ6{idx:06}","status":"completed","paid":{paid},"amount":{price},"customer":{{"name":"Customer {idx}","tier":"gold","region":"cn-east"}},"items":[{{"sku":"SKU-{idx:04}","qty":2,"tags":["fast","api"]}},{{"sku":"SKU-B-{idx:04}","qty":1,"tags":["json"]}}]}}"#
        );
        out.push_str(&line);
        idx += 1;
    }
    out.push_str("],\"total\":");
    out.push_str(&idx.to_string());
    out.push_str("}}");
    out.into_bytes()
}

fn ulid_id(prefix: &str, idx: usize) -> String {
    format!("01ARZ3NDEKTSV4R{prefix}{idx:07}")
}

fn build_realistic_project(api_count: usize, folder_count: usize) -> (ProjectConfig, LocalItems) {
    let collection = CollectionId::new(ulid_id("COLL", 0));
    let mut folders = Vec::with_capacity(folder_count);
    for f in 0..folder_count {
        let name = match f % 4 {
            0 => format!("用户管理模块 {f}"),
            1 => format!("Orders Service {f}"),
            2 => format!("订单退款审核 {f}"),
            _ => format!("Billing & Invoices {f}"),
        };
        folders.push(Folder {
            id: ItemId::new(ulid_id("FOLD", f)),
            collection: collection.clone(),
            name,
            children: Vec::new(),
            settings: Default::default(),
            created_at: Timestamp::from_unix(1_700_000_000),
            updated_at: Timestamp::from_unix(1_700_000_000),
        });
    }

    let mut apis = Vec::with_capacity(api_count);
    for i in 0..api_count {
        let id = ItemId::new(ulid_id("APII", i));
        let folder_idx = i % folder_count;
        folders[folder_idx].children.push(id.clone());
        let (name, uri, method) = match i % 5 {
            0 => (
                format!("用户管理列表 {i}"),
                format!("https://api.example.com/v1/organizations/{{orgId}}/users?page={i}"),
                HttpMethod::Get,
            ),
            1 => (
                format!("Create order refund #{i}"),
                format!("https://api.example.com/v1/organizations/{{orgId}}/orders/{i}/refunds"),
                HttpMethod::Post,
            ),
            2 => (
                format!("获取商品详情 {i}"),
                format!("https://api.example.com/v2/catalog/items/{i}/details"),
                HttpMethod::Get,
            ),
            3 => (
                format!("订单退款审批 {i}"),
                format!("https://api.example.com/v1/settlement/batches/{i}/approve"),
                HttpMethod::Put,
            ),
            _ => (
                format!("Remove webhook endpoint {i}"),
                format!("https://api.example.com/v1/webhooks/{i}"),
                HttpMethod::Delete,
            ),
        };
        apis.push(ApiSetting {
            id,
            collection: collection.clone(),
            name,
            category: ApiCategory::Http,
            request: HttpRequest {
                method,
                uri,
                body: r#"{"page":1,"size":50,"includeMeta":true}"#.to_string(),
                ..Default::default()
            },
            created_at: Timestamp::from_unix(1_700_000_000),
            updated_at: Timestamp::from_unix(1_700_000_000),
        });
    }
    let top_order: Vec<ItemId> = folders.iter().map(|f| f.id.clone()).collect();
    let config = ProjectConfig {
        name: "Benchmark Shop API".into(),
        description: "Deterministic realistic collection for perf/memory benchmarks".into(),
        folders,
        apis,
        top_order,
        ..Default::default()
    };
    (config, LocalItems::default())
}

#[test]
fn bench_01_json_pretty_and_diff() {
    let body_a = build_realistic_json(1_500_000, 0);
    let body_b = build_realistic_json(1_200_000, 1);
    let resp_a = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body: body_a,
        ..Default::default()
    };
    let resp_b = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body: body_b,
        ..Default::default()
    };

    let (warm, _, _) = measure(|| resp_a.shown_body_text(true, 4 * 1024 * 1024));
    assert!(warm.is_some());

    let n_fmt = iterations(11);
    let mut fmt_times = Vec::with_capacity(n_fmt);
    let mut fmt_peak = 0isize;
    let mut fmt_total = 0usize;
    let mut fmt_allocs = 0usize;
    for _ in 0..n_fmt {
        let (shown, dt, mem) = measure(|| black_box(resp_a.shown_body_text(true, 4 * 1024 * 1024)));
        assert!(shown.is_some());
        fmt_times.push(dt);
        fmt_peak = fmt_peak.max(mem.peak_delta);
        fmt_total = fmt_total.max(mem.total_alloc);
        fmt_allocs = fmt_allocs.max(mem.alloc_count);
    }

    let n_diff = iterations(5);
    let mut diff_times = Vec::with_capacity(n_diff);
    let mut diff_peak = 0isize;
    let mut diff_total = 0usize;
    let mut diff_allocs = 0usize;
    for _ in 0..n_diff {
        let (cmp, dt, mem) = measure(|| {
            let a = diff::body_text(&resp_a);
            let b = diff::body_text(&resp_b);
            black_box(diff::compare(&a, &b))
        });
        assert!(!cmp.rows.is_empty());
        diff_times.push(dt);
        diff_peak = diff_peak.max(mem.peak_delta);
        diff_total = diff_total.max(mem.total_alloc);
        diff_allocs = diff_allocs.max(mem.alloc_count);
    }

    println!(
        "[BENCH-01 json_pretty_1.5MiB] p50={:.2}ms peak={}B total={}B allocs={}",
        median(&mut fmt_times).as_secs_f64() * 1000.0,
        fmt_peak,
        fmt_total,
        fmt_allocs
    );
    println!(
        "[BENCH-01 diff_json_1.2MiB]   p50={:.2}ms peak={}B total={}B allocs={}",
        median(&mut diff_times).as_secs_f64() * 1000.0,
        diff_peak,
        diff_total,
        diff_allocs
    );
    #[cfg(not(debug_assertions))]
    {
        assert!(fmt_peak < 8_000_000, "json_pretty peak regression: {fmt_peak}");
        assert!(fmt_allocs <= 32, "json_pretty alloc regression: {fmt_allocs}");
        assert!(diff_peak < 10_000_000, "diff_json peak regression: {diff_peak}");
        assert!(diff_allocs < 20_000, "diff_json alloc regression: {diff_allocs}");
    }
}

#[test]
fn bench_02_search_and_tree_memory() {
    let (config, _) = build_realistic_project(1500, 200);
    let data = config.tree();
    let tree = Tree::build(&data);
    let folder_ids: Vec<ItemId> = data.folders.iter().map(|f| f.id.clone()).collect();
    let (_, _, tree_mem) = measure(|| {
        let cloned_data = data.clone();
        let built = Tree::build(&cloned_data);
        (cloned_data, built)
    });

    let queries = [
        "nomatchxyz",
        "/organizations/",
        "refund",
        "用户",
        "yhgl",
        "yonghuguanli",
        "ddtk",
        "订单退款",
        "v1/orders",
        "batches/42",
    ];

    let n = iterations(9);
    let mut count_times = Vec::with_capacity(n);
    let mut count_allocs = 0usize;
    let mut search_times = Vec::with_capacity(n);
    let mut search_allocs = 0usize;
    let mut search_peak = 0isize;

    for _ in 0..n {
        let (total_apis, dt, mem) = measure(|| {
            let mut sum = 0usize;
            for fid in &folder_ids {
                sum += tree.api_count(fid);
            }
            black_box(sum)
        });
        assert_eq!(total_apis, 1500);
        count_times.push(dt);
        count_allocs = count_allocs.max(mem.alloc_count);

        let (hits, dt, mem) = measure(|| {
            let mut hits = 0usize;
            for q in queries {
                for api in &data.apis {
                    if matches_text_or_pinyin(&api.name, q)
                        || matches_text_or_pinyin(&api.request.uri, q)
                        || match_range(&api.name, q).is_some()
                    {
                        hits += 1;
                    }
                }
            }
            black_box(hits)
        });
        assert!(hits > 0);
        search_times.push(dt);
        search_allocs = search_allocs.max(mem.alloc_count);
        search_peak = search_peak.max(mem.peak_delta);
    }

    println!(
        "[BENCH-02 tree_build_1500] live={}B peak={}B total={}B allocs={}",
        tree_mem.live, tree_mem.peak_delta, tree_mem.total_alloc, tree_mem.alloc_count
    );
    println!(
        "[BENCH-02 api_count_200f]   p50={:.2}ms allocs={}",
        median(&mut count_times).as_secs_f64() * 1000.0,
        count_allocs
    );
    println!(
        "[BENCH-02 search_1500x10q]  p50={:.2}ms peak={}B allocs={}",
        median(&mut search_times).as_secs_f64() * 1000.0,
        search_peak,
        search_allocs
    );
    #[cfg(not(debug_assertions))]
    {
        assert_eq!(count_allocs, 0, "api_count alloc regression: {count_allocs}");
        assert!(search_peak < 2_048, "search peak regression: {search_peak}");
        assert!(search_allocs <= 64, "search alloc regression: {search_allocs}");
    }
}

#[test]
fn bench_03_fingerprint_and_assertions() {
    let (config, mut local) = build_realistic_project(1500, 200);
    let syncable = local.syncable(&config);
    local.level_with(&syncable);

    let n_fp = iterations(9);
    let mut fp_times = Vec::with_capacity(n_fp);
    let mut fp_peak = 0isize;
    let mut fp_allocs = 0usize;
    for _ in 0..n_fp {
        let (out, dt, mem) = measure(|| {
            let fp = local_only::fingerprint(&config);
            let unsynced = local.unsynced(&config);
            black_box((fp, unsynced))
        });
        assert_eq!(out.1, Some(false));
        fp_times.push(dt);
        fp_peak = fp_peak.max(mem.peak_delta);
        fp_allocs = fp_allocs.max(mem.alloc_count);
    }

    let body = build_realistic_json(32 * 1024, 0);
    let response = HttpResponse {
        status: Some(200),
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.clone(),
        ..Default::default()
    };
    let schema_text = r#"{
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "required": ["code", "message", "data"],
        "properties": {
            "code": { "type": "integer", "const": 0 },
            "message": { "type": "string" },
            "data": {
                "type": "object",
                "required": ["orders", "total"],
                "properties": {
                    "total": { "type": "integer", "minimum": 1 },
                    "orders": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["id", "status", "paid", "amount", "customer", "items"],
                            "properties": {
                                "id": { "type": "string", "minLength": 10 },
                                "status": { "type": "string", "enum": ["completed", "pending"] },
                                "paid": { "type": "boolean" },
                                "amount": { "type": "integer", "minimum": 0 },
                                "customer": {
                                    "type": "object",
                                    "required": ["name", "tier", "region"]
                                }
                            }
                        }
                    }
                }
            }
        }
    }"#;
    let example = cyberapi_core::model::Example {
        name: "ok".into(),
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    let checks = vec![
        Assertion {
            enabled: true,
            subject: Subject::Schema,
            op: Op::Conforms,
            expected: schema_text.into(),
            ..Default::default()
        },
        Assertion {
            enabled: true,
            subject: Subject::Body,
            op: Op::Matches,
            expected: r#""status":"completed""#.into(),
            ..Default::default()
        },
        Assertion {
            enabled: true,
            subject: Subject::Json,
            target: "$.data.orders[0].status".into(),
            op: Op::Equals,
            expected: "completed".into(),
            ..Default::default()
        },
        Assertion {
            enabled: true,
            subject: Subject::Snapshot,
            target: "ok".into(),
            op: Op::Equals,
            expected: String::new(),
            ..Default::default()
        },
    ];
    let parsed_json = response.body_json();
    let eval_rounds = iterations(20);
    let n_assert = iterations(5);
    let mut assert_times = Vec::with_capacity(n_assert);
    let mut assert_peak = 0isize;
    let mut assert_allocs = 0usize;

    for _ in 0..n_assert {
        let (_, dt, mem) = measure(|| {
            for _ in 0..eval_rounds {
                let outcomes =
                    assertions::check_all(&checks, &response, parsed_json.as_ref(), std::slice::from_ref(&example));
                assert_eq!(outcomes.len(), 4);
                assert!(outcomes.iter().all(|(_, o)| matches!(o, Ok(c) if c.passed)));
                black_box(outcomes);
            }
        });
        assert_times.push(dt);
        assert_peak = assert_peak.max(mem.peak_delta);
        assert_allocs = assert_allocs.max(mem.alloc_count);
    }

    println!(
        "[BENCH-03 fingerprint_1500] p50={:.2}ms peak={}B allocs={}",
        median(&mut fp_times).as_secs_f64() * 1000.0,
        fp_peak,
        fp_allocs
    );
    println!(
        "[BENCH-03 assertions_x{eval_rounds}]   p50={:.2}ms peak={}B allocs={}",
        median(&mut assert_times).as_secs_f64() * 1000.0,
        assert_peak,
        assert_allocs
    );
    #[cfg(not(debug_assertions))]
    {
        assert!(fp_peak < 256_000, "fingerprint peak regression: {fp_peak}");
        assert!(fp_allocs <= 32, "fingerprint alloc regression: {fp_allocs}");
        assert!(assert_allocs < 25_000, "assertions alloc regression: {assert_allocs}");
    }
}
