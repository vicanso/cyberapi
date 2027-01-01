//! PostgreSQL and MySQL integration tests for G7 scheduled monitors,
//! AES-GCM encrypted credentials, permissions, and notification channels.

use cyberapi_core::Timestamp;
use cyberapi_core::access::{CollectionRole, Grantee};
use cyberapi_core::model::{ApiCategory, ApiSetting, Folder, HttpMethod, HttpRequest};
use cyberapi_core::monitor::{ChannelInput, ChannelKind, MonitorHealth, MonitorInput};
use cyberapi_core::prefs::WorkspacePrefs;
use cyberapi_core::run_record::{RunRecord, RunTrigger};
use cyberapi_core::sync::{ProjectChanges, ProjectConfig, ProjectOp};
use cyberapi_core::tree::Placement;
use cyberapi_core::{AccountId, CollectionId, ItemId, VariableId};
use cyberapi_store::{NewCollection, Refusal, StoreError, StoreFuture};
use cyberapi_store_sql::{MonitorRunner, NewAccount, ProjectSyncEvent, SqlStore};
use sqlx::{AnyConnection, Connection as _, Row as _};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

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

async fn monitors_and_channels(variable: &str) {
    let Ok(url) = std::env::var(variable) else {
        eprintln!("skipped: {variable} is not set");
        return;
    };
    let store_no_key = SqlStore::connect(&url).await.expect("connect");
    let ann = create_user(&store_no_key, "mon-ann").await;
    let bob = create_user(&store_no_key, "mon-bob").await;
    let stranger = create_user(&store_no_key, "mon-stranger").await;

    let project = store_no_key
        .scoped(ann.clone())
        .collections()
        .create(NewCollection {
            name: "mon-project".into(),
            ..Default::default()
        })
        .await
        .expect("create project");
    store_no_key
        .set_grant(
            &project.id,
            &Grantee::Account(bob.clone()),
            Some(CollectionRole::Viewer),
        )
        .await
        .expect("grant viewer");

    // 1. Without a key file, creating a monitor with credentials is refused,
    //    whereas creating a monitor without credentials succeeds.
    let ann_no_key = store_no_key.monitors(ann.clone());
    let mut set_creds = BTreeMap::new();
    set_creds.insert(VariableId::new("v1"), "super-secret".into());
    let refused = ann_no_key
        .create(
            project.id.clone(),
            MonitorInput {
                name: "Need key".into(),
                cron: "*/5 * * * *".into(),
                enabled: true,
                set_credentials: set_creds.clone(),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(
        refused,
        Err(StoreError::Refused {
            reason: Refusal::MonitorKeyUnconfigured
        })
    ));

    let no_cred = ann_no_key
        .create(
            project.id.clone(),
            MonitorInput {
                name: "Public check".into(),
                cron: "*/5 * * * *".into(),
                enabled: true,
                ..Default::default()
            },
        )
        .await
        .expect("create without credentials");
    ann_no_key
        .delete(project.id.clone(), no_cred.id)
        .await
        .expect("cleanup monitor");

    // 2. With 32-byte key configured: test cron/url validation, permissions,
    //    encryption at rest, claim decryption, credential preservation, and cleanup.
    let key = [0x5Au8; 32];
    let store = store_no_key.clone().with_monitor_settings(Some(key), 300, 5);
    let ann_mon = store.monitors(ann.clone());
    let bob_mon = store.monitors(bob.clone());
    let stranger_mon = store.monitors(stranger.clone());

    assert!(matches!(
        ann_mon
            .create(
                project.id.clone(),
                MonitorInput {
                    name: "Bad cron".into(),
                    cron: "invalid cron".into(),
                    enabled: true,
                    ..Default::default()
                }
            )
            .await,
        Err(StoreError::Refused {
            reason: Refusal::InvalidCron
        })
    ));
    assert!(matches!(
        ann_mon
            .create(
                project.id.clone(),
                MonitorInput {
                    name: "Too fast".into(),
                    cron: "* * * * *".into(),
                    enabled: true,
                    ..Default::default()
                }
            )
            .await,
        Err(StoreError::Refused {
            reason: Refusal::MonitorIntervalTooShort { min_secs: 300 }
        })
    ));
    assert!(matches!(
        ann_mon
            .create_channel(
                project.id.clone(),
                ChannelInput {
                    name: "Bad url".into(),
                    kind: ChannelKind::Webhook,
                    url: "ftp://example.com/hook".into(),
                    on_monitor: true,
                    enabled: true,
                    ..Default::default()
                }
            )
            .await,
        Err(StoreError::Refused {
            reason: Refusal::BadChannelUrl
        })
    ));

    let channel = ann_mon
        .create_channel(
            project.id.clone(),
            ChannelInput {
                name: "Ops Slack".into(),
                kind: ChannelKind::Slack,
                url: "https://hooks.slack.com/services/T1/B1/SECRET99".into(),
                on_monitor: true,
                on_project_change: true,
                enabled: true,
            },
        )
        .await
        .expect("create channel");

    let mut creds = BTreeMap::new();
    creds.insert(VariableId::new("v_a"), "secret-alpha".into());
    creds.insert(VariableId::new("v_b"), "secret-beta".into());
    let monitor = ann_mon
        .create(
            project.id.clone(),
            MonitorInput {
                name: "Health Monitor".into(),
                cron: "*/5 * * * *".into(),
                channel_ids: vec![channel.id.clone()],
                enabled: true,
                set_credentials: creds,
                ..Default::default()
            },
        )
        .await
        .expect("create monitor");
    assert_eq!(
        monitor.configured_secrets,
        vec![VariableId::new("v_a"), VariableId::new("v_b")]
    );

    // Check raw DB credentials column contains enc:v1: ciphertext and never plaintext.
    let mut raw_conn = AnyConnection::connect(&url).await.expect("raw conn");
    let sql = store.dialect().sql("SELECT credentials FROM monitors WHERE id = $1");
    let raw_creds: String = sqlx::query(sql)
        .bind(monitor.id.clone())
        .fetch_one(&mut raw_conn)
        .await
        .expect("raw row")
        .try_get(0)
        .expect("col 0");
    assert!(raw_creds.contains("enc:v1:"));
    assert!(!raw_creds.contains("secret-alpha"));
    assert!(!raw_creds.contains("secret-beta"));

    // Viewer can load (with redacted channel URL) and cannot mutate.
    let bob_snap = bob_mon.load(project.id.clone()).await.expect("viewer load");
    assert!(bob_snap.credentials_enabled);
    assert_eq!(bob_snap.channels[0].url, "https://hooks.slack.com/••••");
    assert_eq!(
        bob_snap.monitors[0].configured_secrets,
        vec![VariableId::new("v_a"), VariableId::new("v_b")]
    );
    assert!(matches!(
        bob_mon.delete(project.id.clone(), monitor.id.clone()).await,
        Err(StoreError::Forbidden {
            needed: CollectionRole::Editor
        })
    ));
    assert!(matches!(
        stranger_mon.load(project.id.clone()).await,
        Err(StoreError::NotFound { .. })
    ));

    // Update: empty set_credentials keeps existing, clear removes v_b.
    let updated = ann_mon
        .update(
            project.id.clone(),
            monitor.id.clone(),
            MonitorInput {
                name: "Health Monitor v2".into(),
                cron: "*/10 * * * *".into(),
                channel_ids: vec![channel.id.clone()],
                enabled: true,
                clear_credentials: vec![VariableId::new("v_b")],
                ..Default::default()
            },
        )
        .await
        .expect("update monitor");
    assert_eq!(updated.configured_secrets, vec![VariableId::new("v_a")]);

    // Claim decrypts remaining credential; second concurrent claim yields None while leased.
    let now_ts = Timestamp::parse_lenient("2026-12-06T08:00:00Z");
    let claimed = store
        .claim_monitor_run(&monitor.id, now_ts.as_second(), 120)
        .await
        .expect("claim")
        .expect("claimed");
    assert_eq!(claimed.secrets.get(&VariableId::new("v_a")), Some("secret-alpha"));
    assert_eq!(claimed.secrets.get(&VariableId::new("v_b")), None);
    assert!(
        store
            .claim_monitor_run(&monitor.id, now_ts.as_second(), 120)
            .await
            .expect("second claim")
            .is_none()
    );

    let run = store
        .add_monitor_run(
            RunRecord {
                collection: project.id.clone(),
                target_name: "All".into(),
                trigger: RunTrigger::Monitor {
                    id: monitor.id.clone(),
                    name: monitor.name.clone(),
                },
                started_at: now_ts,
                ..Default::default()
            },
            5,
        )
        .await
        .expect("add monitor run");
    store
        .finish_monitor_run(&monitor.id, now_ts, MonitorHealth::Passing, &run.id, Some(now_ts))
        .await
        .expect("finish");

    // Deleting channel cleans it from monitor.channel_ids; deleting monitor deletes its run_records.
    ann_mon
        .delete_channel(project.id.clone(), channel.id)
        .await
        .expect("delete channel");
    let after_ch = ann_mon.load(project.id.clone()).await.expect("reload");
    assert!(after_ch.channels.is_empty());
    assert!(after_ch.monitors[0].channel_ids.is_empty());

    ann_mon
        .delete(project.id.clone(), monitor.id.clone())
        .await
        .expect("delete monitor");
    let runs_after = store_no_key
        .scoped(ann)
        .runs()
        .summaries(project.id, Some(monitor.id))
        .await
        .expect("runs after delete");
    assert!(runs_after.is_empty());
}

#[tokio::test]
async fn postgres_monitors_and_channels() {
    monitors_and_channels("CYBERAPI_TEST_POSTGRES").await;
}

#[tokio::test]
async fn mysql_monitors_and_channels() {
    monitors_and_channels("CYBERAPI_TEST_MYSQL").await;
}

#[derive(Default)]
struct RecordingSyncRunner {
    events: Mutex<Vec<ProjectSyncEvent>>,
}

impl MonitorRunner for RecordingSyncRunner {
    fn run_now(&self, _: CollectionId, _: String) -> StoreFuture<RunRecord> {
        Box::pin(async { Err(StoreError::backend("unused")) })
    }

    fn on_project_synced(&self, event: ProjectSyncEvent) {
        self.events.lock().expect("events").push(event);
    }
}

async fn project_sync_events(variable: &str) {
    let Ok(url) = std::env::var(variable) else {
        eprintln!("skipped: {variable} is not set");
        return;
    };
    let store = SqlStore::connect(&url).await.expect("connect");
    let runner = Arc::new(RecordingSyncRunner::default());
    store.set_monitor_runner(runner.clone());

    let account = store
        .create_account(NewAccount {
            name: format!("sync-{}", ulid::Ulid::generate().to_string().to_lowercase()),
            display_name: "Ann Chen".into(),
            password_hash: "unused".into(),
            admin: false,
        })
        .await
        .expect("account");
    let scoped = store.scoped(account.clone());
    let project = scoped
        .collections()
        .create(NewCollection {
            name: "Billing".into(),
            ..Default::default()
        })
        .await
        .expect("project");

    let api_id = ItemId::new(ulid::Ulid::generate().to_string());
    let folder_id = ItemId::new(ulid::Ulid::generate().to_string());
    let cfg1 = ProjectConfig {
        name: "Billing".into(),
        apis: vec![ApiSetting {
            id: api_id.clone(),
            collection: project.id.clone(),
            name: "Charge".into(),
            category: ApiCategory::Http,
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: "https://example.com/charge".into(),
                ..Default::default()
            },
            ..Default::default()
        }],
        top_order: vec![api_id.clone()],
        ..Default::default()
    };

    // r0 -> r1 via replace (initial upload, no saved pre-sync snapshot version_id yet).
    let r1 = scoped
        .tree()
        .replace(project.id.clone(), cfg1.clone(), Some(0))
        .await
        .expect("replace r1");
    assert_eq!(r1, 1);

    // No-op replace bumps revision but emits zero sync notifications because nothing changed.
    let r2 = scoped
        .tree()
        .replace(project.id.clone(), cfg1.clone(), Some(1))
        .await
        .expect("noop replace r2");
    assert_eq!(r2, 2);

    // Non-sync writes (prefs) never emit sync events.
    scoped
        .prefs()
        .set_workspace(project.id.clone(), WorkspacePrefs::default())
        .await
        .expect("prefs");

    // Incremental web merge r2 -> r3: add folder + edit request + move API into folder.
    let r3 = scoped
        .tree()
        .merge(
            project.id.clone(),
            ProjectChanges {
                ops: vec![
                    ProjectOp::CreateFolder {
                        parent: None,
                        folder: Folder {
                            id: folder_id.clone(),
                            collection: project.id.clone(),
                            name: "Cards".into(),
                            ..Default::default()
                        },
                    },
                    ProjectOp::SaveRequest {
                        api: api_id.clone(),
                        request: HttpRequest {
                            method: HttpMethod::Post,
                            uri: "https://example.com/v2/charge".into(),
                            ..Default::default()
                        },
                    },
                    ProjectOp::Move {
                        item: api_id.clone(),
                        to: Placement {
                            parent: Some(folder_id.clone()),
                            before: None,
                        },
                    },
                ],
            },
            Some(2),
        )
        .await
        .expect("merge r3");
    assert_eq!(r3, 3);

    let versions = store
        .versions(account)
        .versions(project.id.clone())
        .await
        .expect("versions");
    let newest_version_id = versions.first().map(|v| v.id.clone());

    let recorded = runner.events.lock().expect("events").clone();
    assert_eq!(recorded.len(), 2, "expected upload r1 and merge r3 only");
    assert_eq!(recorded[0].collection, project.id);
    assert_eq!(recorded[0].actor, "Ann Chen");
    assert_eq!(recorded[0].revision, 1);
    assert_eq!(recorded[0].version_id, None);
    assert_eq!(recorded[0].summary.added, 1);
    assert_eq!(recorded[0].summary.total, 1);

    assert_eq!(recorded[1].revision, 3);
    assert_eq!(recorded[1].actor, "Ann Chen");
    assert_eq!(recorded[1].version_id, newest_version_id);
    assert_eq!(recorded[1].summary.added, 1);
    assert_eq!(recorded[1].summary.modified, 1);
    assert_eq!(recorded[1].summary.moved, 1);
    assert_eq!(recorded[1].summary.total, 3);
}

#[tokio::test]
async fn postgres_project_sync_events() {
    project_sync_events("CYBERAPI_TEST_POSTGRES").await;
}

#[tokio::test]
async fn mysql_project_sync_events() {
    project_sync_events("CYBERAPI_TEST_MYSQL").await;
}

async fn monitor_run_plan_round_trip(variable: &str) {
    let Ok(url) = std::env::var(variable) else {
        eprintln!("skipped: {variable} is not set");
        return;
    };
    let store = SqlStore::connect(&url).await.expect("connect");
    let ann = create_user(&store, "mon-plan-ann").await;
    let project = store
        .scoped(ann.clone())
        .collections()
        .create(NewCollection {
            name: "mon-plan-proj".into(),
            ..Default::default()
        })
        .await
        .expect("create project");

    let folder_id = ItemId::new(ulid::Ulid::generate().to_string());
    let api_id = ItemId::new(ulid::Ulid::generate().to_string());
    let plan_id = ulid::Ulid::generate().to_string();
    let step_id = ulid::Ulid::generate().to_string();
    let config = ProjectConfig {
        name: "mon-plan-proj".into(),
        folders: vec![Folder {
            id: folder_id.clone(),
            collection: project.id.clone(),
            name: "Auth".into(),
            children: vec![api_id.clone()],
            ..Default::default()
        }],
        apis: vec![ApiSetting {
            id: api_id.clone(),
            collection: project.id.clone(),
            name: "Login".into(),
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: "https://example.com/login".into(),
                ..Default::default()
            },
            ..Default::default()
        }],
        top_order: vec![folder_id.clone()],
        settings: cyberapi_core::model::ProjectSettings {
            run_plans: vec![cyberapi_core::run_plan::RunPlan {
                id: plan_id.clone(),
                name: "Smoke Plan".into(),
                steps: vec![cyberapi_core::run_plan::RunPlanStep {
                    id: step_id,
                    api: api_id,
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    store
        .scoped(ann.clone())
        .tree()
        .replace(project.id.clone(), config, None)
        .await
        .expect("seed config");

    let ann_mon = store.monitors(ann);
    // Rejects unknown plan_id with Entity::RunPlan NotFound.
    let err = ann_mon
        .create(
            project.id.clone(),
            MonitorInput {
                name: "Missing Plan".into(),
                plan_id: Some("01MISSINGPLAN0000000000001".into()),
                cron: "*/5 * * * *".into(),
                enabled: true,
                ..Default::default()
            },
        )
        .await
        .expect_err("missing plan_id must fail");
    assert!(matches!(
        err,
        StoreError::NotFound {
            what: cyberapi_store::Entity::RunPlan,
            ..
        }
    ));

    // Passing plan_id persists it and clears folder; reloading preserves plan_id.
    let created = ann_mon
        .create(
            project.id.clone(),
            MonitorInput {
                name: "Plan Monitor".into(),
                folder: Some(folder_id.clone()),
                plan_id: Some(plan_id.clone()),
                cron: "*/5 * * * *".into(),
                enabled: true,
                ..Default::default()
            },
        )
        .await
        .expect("create plan monitor");
    assert_eq!(created.plan_id.as_deref(), Some(plan_id.as_str()));
    assert_eq!(created.folder, None);

    let snap = ann_mon.load(project.id.clone()).await.expect("load monitors");
    assert_eq!(snap.monitors.len(), 1);
    assert_eq!(snap.monitors[0].plan_id.as_deref(), Some(plan_id.as_str()));
    assert_eq!(snap.monitors[0].folder, None);

    // Updating back to a folder clears plan_id.
    let updated = ann_mon
        .update(
            project.id.clone(),
            created.id.clone(),
            MonitorInput {
                name: "Folder Monitor".into(),
                folder: Some(folder_id.clone()),
                plan_id: None,
                cron: "*/10 * * * *".into(),
                enabled: true,
                ..Default::default()
            },
        )
        .await
        .expect("update back to folder");
    assert_eq!(updated.plan_id, None);
    assert_eq!(updated.folder, Some(folder_id));
}

#[tokio::test]
async fn postgres_monitor_run_plan_round_trip() {
    monitor_run_plan_round_trip("CYBERAPI_TEST_POSTGRES").await;
}

#[tokio::test]
async fn mysql_monitor_run_plan_round_trip() {
    monitor_run_plan_round_trip("CYBERAPI_TEST_MYSQL").await;
}
