//! End-to-end integration tests for `Bridge` + `SqlStore` + `git2` mirroring.
//!
//! Creates a per-test isolated PostgreSQL database (just like `tests/bridge.rs`),
//! skipping when `CYBERAPI_TEST_POSTGRES` is unset.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use cyberapi_bridge::{Bridge, GitMirrorOptions};
use cyberapi_core::model::{ApiCategory, ApiSetting, HttpMethod, HttpRequest};
use cyberapi_core::sync::{ProjectConfig, ProjectVersion};
use cyberapi_core::version::MODEL;
use cyberapi_http::{NativeEngine, TargetPolicy};
use cyberapi_store::NewCollection;
use cyberapi_store_bridge::{Call, MODEL_HEADER, Reply, STORE_PATH};
use cyberapi_store_sql::SqlStore;
use git2::{FileMode, Repository, Signature};
use http_body_util::BodyExt as _;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use tower::ServiceExt as _;

const SETUP_TOKEN: &str = "mirror-setup";

async fn isolated_store(name_prefix: &str) -> Option<SqlStore> {
    let Ok(url) = std::env::var("CYBERAPI_TEST_POSTGRES") else {
        eprintln!("skipped: CYBERAPI_TEST_POSTGRES is not set");
        return None;
    };
    sqlx::any::install_default_drivers();
    let name = format!("{name_prefix}_{}", ulid::Ulid::generate().to_string().to_lowercase());
    let admin = sqlx::AnyPool::connect(&url).await.expect("connect");
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .expect("create test database");
    let (server, _) = url.rsplit_once('/').expect("db in url");
    Some(
        SqlStore::connect(&format!("{server}/{name}"))
            .await
            .expect("connect isolated db"),
    )
}

async fn setup_admin(app: &Router) -> String {
    let body = json!({
        "token": SETUP_TOKEN,
        "name": "ann",
        "displayName": "Ann",
        "password": "password-123"
    })
    .to_string();
    let req = Request::builder()
        .method("POST")
        .uri("/v1/setup")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .expect("request");
    let resp = app.clone().oneshot(req).await.expect("setup");
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("session cookie");
    cookie.split(';').next().expect("cookie pair").to_string()
}

async fn store_rpc<T: serde::de::DeserializeOwned>(app: &Router, cookie: &str, call: Call) -> T {
    let body = serde_json::to_vec(&call).expect("serialize");
    let req = Request::builder()
        .method("POST")
        .uri(STORE_PATH)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie)
        .header(MODEL_HEADER, MODEL.to_string())
        .body(Body::from(body))
        .expect("request");
    let resp = app.clone().oneshot(req).await.expect("store rpc");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let reply: Reply = serde_json::from_slice(&bytes).expect("reply");
    match reply {
        Reply::Ok(val) => serde_json::from_value(val).expect("decode value"),
        Reply::Err(err) => panic!("unexpected store error: {err:?}"),
    }
}

fn read_blob(repo: &Repository, rev: &str, path: &str) -> Option<String> {
    let tree = repo.revparse_single(rev).ok()?.peel_to_tree().ok()?;
    let entry = tree.get_path(Path::new(path)).ok()?;
    let blob = entry.to_object(repo).ok()?.peel_to_blob().ok()?;
    Some(String::from_utf8_lossy(blob.content()).into_owned())
}

#[tokio::test]
async fn bridge_mirrors_syncs_handles_unpushed_failure_and_catches_up() {
    let Some(store) = isolated_store("cyberapi_mirror").await else {
        return;
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    let remote_dir = tmp.path().join("remote.git");
    let cache_dir = tmp.path().join("cache");
    let remote = Repository::init_bare(&remote_dir).expect("bare remote");
    let remote_url = url::Url::from_file_path(&remote_dir).expect("file url").to_string();

    // 1. Start a bridge pointing to a missing/unreachable repo URL to test failure + unpushed tracking.
    let bad_url = url::Url::from_file_path(tmp.path().join("missing.git"))
        .expect("bad url")
        .to_string();
    let engine = NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::PublicOnly { allowed: vec![] },
    );
    let broken_bridge = Bridge::new(
        store.clone(),
        Arc::new(engine),
        SETUP_TOKEN.into(),
        false,
        String::new(),
        cyberapi_bridge::MAX_SENDS,
    )
    .with_git_mirror(GitMirrorOptions {
        url: Some(bad_url),
        branch: "main".into(),
        committer_name: "CyberAPI CI".into(),
        committer_email: "ci@cyberapi.local".into(),
        cache_dir: Some(cache_dir.clone()),
        ..Default::default()
    })
    .expect("configure broken mirror");

    let app = broken_bridge.router(None);
    let cookie = setup_admin(&app).await;
    let created: cyberapi_core::model::Collection = store_rpc(
        &app,
        &cookie,
        Call::CollectionsCreate {
            input: NewCollection {
                name: "Orders".into(),
                ..Default::default()
            },
        },
    )
    .await;
    let id = created.id.clone();

    let mut cfg1 = ProjectConfig {
        name: "Orders".into(),
        description: "rev1".into(),
        ..Default::default()
    };
    cfg1.apis.push(ApiSetting {
        id: ulid::Ulid::generate().to_string().into(),
        collection: id.clone(),
        name: "Get Order".into(),
        category: ApiCategory::Http,
        request: HttpRequest {
            method: HttpMethod::Get,
            uri: "https://example.com/orders".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    cfg1.top_order.push(cfg1.apis[0].id.clone());

    // Sync r1 succeeds even though git push fails!
    let r1: u64 = store_rpc(
        &app,
        &cookie,
        Call::TreeReplace {
            collection: id.clone(),
            config: cfg1.clone(),
            base: Some(0),
        },
    )
    .await;
    assert_eq!(r1, 1);
    assert!(broken_bridge.flush_git_mirror().await.is_err());

    // Sync r2 succeeds too (r1 enters project_versions and retains mirror_unpushed=true).
    let mut cfg2 = cfg1.clone();
    cfg2.description = "rev2".into();
    let r2: u64 = store_rpc(
        &app,
        &cookie,
        Call::TreeReplace {
            collection: id.clone(),
            config: cfg2,
            base: Some(1),
        },
    )
    .await;
    assert_eq!(r2, 2);

    let versions: Vec<ProjectVersion> = store_rpc(&app, &cookie, Call::VersionsList { collection: id.clone() }).await;
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].revision, 1);
    assert!(versions[0].mirror_unpushed);

    let unpushed: Vec<u64> = store_rpc(&app, &cookie, Call::VersionsMirrorUnpushed { collection: id.clone() }).await;
    assert_eq!(unpushed, vec![2, 1]);

    // 2. Seed external commit on healthy remote, then catch up with healthy bridge worker.
    {
        let mut tb = remote.treebuilder(None).expect("tb");
        let readme = remote.blob(b"existing").expect("blob");
        tb.insert("README.md", readme, FileMode::Blob.into()).expect("insert");
        let tree = remote.find_tree(tb.write().expect("write")).expect("tree");
        let sig = Signature::now("Ops", "ops@example.com").expect("sig");
        remote
            .commit(Some("refs/heads/main"), &sig, &sig, "init", &tree, &[])
            .expect("init commit");
    }

    let db_url = {
        let base = std::env::var("CYBERAPI_TEST_POSTGRES").expect("pg env");
        let _ = base;
        // Re-use same store pool cleanly by disconnecting broken bridge.
        drop(app);
        drop(broken_bridge);
        store
    };
    let engine = NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::PublicOnly { allowed: vec![] },
    );
    let healthy_bridge = Bridge::new(
        db_url,
        Arc::new(engine),
        SETUP_TOKEN.into(),
        false,
        String::new(),
        cyberapi_bridge::MAX_SENDS,
    )
    .with_git_mirror(GitMirrorOptions {
        url: Some(remote_url),
        branch: "main".into(),
        committer_name: "CyberAPI CI".into(),
        committer_email: "ci@cyberapi.local".into(),
        cache_dir: Some(cache_dir),
        ..Default::default()
    })
    .expect("healthy mirror");

    let app2 = healthy_bridge.router(None);
    let _worker = healthy_bridge.spawn_housekeeping();

    // Poll until background worker pushes r1 and r2 and clears unpushed status.
    for _ in 0..40 {
        let left: Vec<u64> = store_rpc(&app2, &cookie, Call::VersionsMirrorUnpushed { collection: id.clone() }).await;
        if left.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    let remaining: Vec<u64> = store_rpc(&app2, &cookie, Call::VersionsMirrorUnpushed { collection: id.clone() }).await;
    assert!(remaining.is_empty(), "worker must catch up r1 & r2 and clear unpushed");

    let dir_prefix = format!(
        "personal-ann/orders-{}",
        cyberapi_core::dir_format::short_id(id.as_str())
    );
    assert_eq!(
        read_blob(&remote, "refs/heads/main", "README.md").as_deref(),
        Some("existing")
    );
    let root_yaml =
        read_blob(&remote, "refs/heads/main", &format!("{dir_prefix}/cyberapi.yaml")).expect("cyberapi.yaml");
    assert!(root_yaml.contains("rev2"));
    assert!(read_blob(&remote, "refs/heads/main", &format!("{dir_prefix}/get-order.yaml")).is_some());
}
