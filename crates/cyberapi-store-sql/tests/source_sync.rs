//! PostgreSQL and MySQL integration tests for server-side scheduled source sync persistence.

use cyberapi_core::access::{CollectionRole, Grantee};
use cyberapi_core::model::{
    ApiCategory, ApiSetting, FolderSettings, HttpMethod, HttpRequest, ImportSource, ProjectSettings,
};
use cyberapi_core::{AccountId, CollectionId, ItemId, Timestamp};
use cyberapi_store::{NewCollection, StoreError};
use cyberapi_store_sql::{NewAccount, PROJECT_SCOPE, SOURCE_SYNC_ACTOR, SourceSyncRecord, SqlStore};

async fn create_user(store: &SqlStore, prefix: &str) -> AccountId {
    let name = format!("{prefix}-{}", ulid::Ulid::generate().to_string().to_lowercase());
    store
        .create_account(NewAccount {
            name,
            display_name: prefix.into(),
            password_hash: "unused".into(),
            admin: false,
        })
        .await
        .expect("create account")
}

async fn source_sync_lifecycle(variable: &str) {
    let Ok(url) = std::env::var(variable) else {
        eprintln!("skipped: {variable} is not set");
        return;
    };
    let store = SqlStore::connect(&url).await.expect("connect");
    let ann = create_user(&store, "ss-ann").await;
    let bob = create_user(&store, "ss-bob").await;
    let stranger = create_user(&store, "ss-stranger").await;

    let ann_scoped = store.scoped(ann.clone());
    let project = ann_scoped
        .collections()
        .create(NewCollection {
            name: "Scheduled APIs".into(),
            ..Default::default()
        })
        .await
        .expect("create project");
    store
        .set_grant(
            &project.id,
            &Grantee::Account(bob.clone()),
            Some(CollectionRole::Viewer),
        )
        .await
        .expect("grant viewer");

    let folder = ann_scoped
        .tree()
        .create_folder(project.id.clone(), None, "Payments".into())
        .await
        .expect("add folder")
        .item;

    let project_url = "https://example.com/project-openapi.json";
    let folder_url = "https://example.com/payments-openapi.json";
    ann_scoped
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                source: Some(ImportSource {
                    url: project_url.into(),
                    folder: None,
                    auto_sync_minutes: Some(30),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("set project source");
    ann_scoped
        .tree()
        .set_folder_settings(
            project.id.clone(),
            folder.id.clone(),
            FolderSettings {
                source: Some(folder_url.into()),
                source_auto_sync_minutes: Some(15),
                ..Default::default()
            },
        )
        .await
        .expect("set folder source");

    let t0 = 1_700_000_000_i64;
    let due_initial: Vec<_> = store
        .due_sources(t0)
        .await
        .expect("initial due_sources")
        .into_iter()
        .filter(|d| d.collection == project.id)
        .collect();
    assert_eq!(due_initial.len(), 2);
    let due_folder = due_initial
        .iter()
        .find(|d| d.folder.as_ref() == Some(&folder.id))
        .expect("folder due");
    assert_eq!(due_folder.scope, folder.id.as_str());
    assert_eq!(due_folder.url, folder_url);
    assert_eq!(due_folder.interval_minutes, 15);
    assert_eq!(due_folder.last_success_unix, None);
    let due_project = due_initial.iter().find(|d| d.folder.is_none()).expect("project due");
    assert_eq!(due_project.scope, PROJECT_SCOPE);
    assert_eq!(due_project.url, project_url);
    assert_eq!(due_project.interval_minutes, 30);
    assert_eq!(due_project.last_success_unix, None);

    // Record outcomes and verify status querying & interval scheduling.
    store
        .record_source_sync(&SourceSyncRecord {
            collection: project.id.clone(),
            scope: PROJECT_SCOPE.into(),
            folder: None,
            url: project_url.into(),
            last_attempt_unix: Some(t0),
            last_success_unix: Some(t0),
            next_run_unix: t0 + 30 * 60,
            last_status: "ok".into(),
            last_error: None,
            added_count: 3,
            updated_count: 1,
        })
        .await
        .expect("record project ok");
    store
        .record_source_sync(&SourceSyncRecord {
            collection: project.id.clone(),
            scope: folder.id.as_str().into(),
            folder: Some(folder.id.clone()),
            url: folder_url.into(),
            last_attempt_unix: Some(t0),
            last_success_unix: None,
            next_run_unix: t0 + 15 * 60,
            last_status: "error".into(),
            last_error: Some("upstream 502".into()),
            added_count: 0,
            updated_count: 0,
        })
        .await
        .expect("record folder error");

    let member_statuses = store
        .source_sync_statuses(bob.clone(), &project.id)
        .await
        .expect("viewer statuses");
    assert_eq!(member_statuses.len(), 2);
    let proj_status = member_statuses
        .iter()
        .find(|s| s.folder.is_none())
        .expect("project status");
    assert_eq!(proj_status.last_attempt_unix, Some(t0));
    assert_eq!(proj_status.last_success_unix, Some(t0));
    assert_eq!(proj_status.next_run_unix, t0 + 30 * 60);
    assert_eq!(proj_status.last_status, "ok");
    assert_eq!(proj_status.last_error, None);
    assert_eq!(proj_status.added_count, 3);
    assert_eq!(proj_status.updated_count, 1);

    let folder_status = member_statuses
        .iter()
        .find(|s| s.folder.as_ref() == Some(&folder.id))
        .expect("folder status");
    assert_eq!(folder_status.last_status, "error");
    assert_eq!(folder_status.last_error.as_deref(), Some("upstream 502"));

    let stranger_err = store
        .source_sync_statuses(stranger, &project.id)
        .await
        .expect_err("non-member denied");
    assert!(matches!(
        stranger_err,
        StoreError::Forbidden { .. } | StoreError::NotFound { .. }
    ));

    let missing_err = store
        .source_sync_statuses(ann.clone(), &CollectionId::new("missing"))
        .await
        .expect_err("missing project denied");
    assert!(matches!(missing_err, StoreError::NotFound { .. }));

    // Before next_run_unix: neither is due.
    let before_due: Vec<_> = store
        .due_sources(t0 + 10 * 60)
        .await
        .expect("due_sources before interval")
        .into_iter()
        .filter(|d| d.collection == project.id)
        .collect();
    assert!(before_due.is_empty());

    // Shortening project interval from 30m -> 5m makes it due at t0 + 10m.
    ann_scoped
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                source: Some(ImportSource {
                    url: project_url.into(),
                    folder: None,
                    auto_sync_minutes: Some(5),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("shorten project interval");
    let shortened_due: Vec<_> = store
        .due_sources(t0 + 10 * 60)
        .await
        .expect("due_sources after shorten")
        .into_iter()
        .filter(|d| d.collection == project.id)
        .collect();
    assert_eq!(shortened_due.len(), 1);
    assert_eq!(shortened_due[0].scope, PROJECT_SCOPE);
    assert_eq!(shortened_due[0].last_success_unix, Some(t0));

    // At t0 + 15m, folder becomes due as well.
    let folder_due: Vec<_> = store
        .due_sources(t0 + 15 * 60)
        .await
        .expect("due_sources at 15m")
        .into_iter()
        .filter(|d| d.collection == project.id)
        .collect();
    assert_eq!(folder_due.len(), 2);

    // Changing project URL resets due immediately even with long 60m schedule.
    store
        .record_source_sync(&SourceSyncRecord {
            collection: project.id.clone(),
            scope: PROJECT_SCOPE.into(),
            folder: None,
            url: project_url.into(),
            last_attempt_unix: Some(t0),
            last_success_unix: Some(t0),
            next_run_unix: t0 + 60 * 60,
            last_status: "ok".into(),
            last_error: None,
            added_count: 0,
            updated_count: 0,
        })
        .await
        .expect("reset project sync record");
    let project_url_v2 = "https://example.com/project-v2.json";
    ann_scoped
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                source: Some(ImportSource {
                    url: project_url_v2.into(),
                    folder: None,
                    auto_sync_minutes: Some(60),
                }),
                ..Default::default()
            },
        )
        .await
        .expect("change project url");
    let changed_url_due: Vec<_> = store
        .due_sources(t0 + 5 * 60)
        .await
        .expect("due_sources after url change")
        .into_iter()
        .filter(|d| d.collection == project.id)
        .collect();
    assert_eq!(changed_url_due.len(), 1);
    assert_eq!(changed_url_due[0].url, project_url_v2);
    assert_eq!(changed_url_due[0].last_success_unix, None);

    // Optimistic revision commit + version snapshot attribution.
    let (loaded_col, mut cfg) = store
        .load_project_for_source_sync(&project.id)
        .await
        .expect("load for sync")
        .expect("exists");
    let api_id = ItemId::new("api-sync-test");
    cfg.apis.push(ApiSetting {
        id: api_id.clone(),
        collection: project.id.clone(),
        name: "Health".into(),
        category: ApiCategory::Http,
        request: HttpRequest {
            method: HttpMethod::Get,
            uri: "https://example.com/health".into(),
            ..Default::default()
        },
        created_at: Timestamp::from_unix(t0),
        updated_at: Timestamp::from_unix(t0),
    });
    cfg.top_order.push(api_id.clone());

    let stale = store
        .commit_source_sync(&project.id, loaded_col.revision - 1, cfg.clone())
        .await
        .expect("stale commit check");
    assert_eq!(stale, None, "stale base_revision must not overwrite");

    let committed = store
        .commit_source_sync(&project.id, loaded_col.revision, cfg)
        .await
        .expect("commit")
        .expect("new revision");
    assert_eq!(committed, loaded_col.revision + 1);

    let versions = store
        .versions(ann.clone())
        .versions(project.id.clone())
        .await
        .expect("versions");
    assert!(
        versions.iter().any(|v| v.by == SOURCE_SYNC_ACTOR),
        "expected version attributed to {SOURCE_SYNC_ACTOR}, got {versions:?}"
    );
    let outline = ann_scoped.tree().outline(project.id.clone()).await.expect("outline");
    assert!(outline.outline.apis.iter().any(|a| a.id == api_id));

    // Disabling schedules prunes orphaned `source_sync_state` rows on next `due_sources`.
    ann_scoped
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                source: Some(ImportSource {
                    url: project_url_v2.into(),
                    folder: None,
                    auto_sync_minutes: None,
                }),
                ..Default::default()
            },
        )
        .await
        .expect("disable project schedule");
    ann_scoped
        .tree()
        .set_folder_settings(
            project.id.clone(),
            folder.id.clone(),
            FolderSettings {
                source: Some(folder_url.into()),
                source_auto_sync_minutes: None,
                ..Default::default()
            },
        )
        .await
        .expect("disable folder schedule");

    let remaining_due: Vec<_> = store
        .due_sources(t0 + 4000)
        .await
        .expect("due_sources after disable")
        .into_iter()
        .filter(|d| d.collection == project.id)
        .collect();
    assert!(remaining_due.is_empty());
    let statuses_after_prune = store
        .source_sync_statuses(ann.clone(), &project.id)
        .await
        .expect("statuses after prune");
    assert!(
        statuses_after_prune.is_empty(),
        "disabled targets should be pruned from source_sync_state: {statuses_after_prune:?}"
    );

    ann_scoped
        .collections()
        .delete(project.id)
        .await
        .expect("cleanup collection");
}

#[tokio::test]
async fn postgres_source_sync_lifecycle() {
    source_sync_lifecycle("CYBERAPI_TEST_POSTGRES").await;
}

#[tokio::test]
async fn mysql_source_sync_lifecycle() {
    source_sync_lifecycle("CYBERAPI_TEST_MYSQL").await;
}
