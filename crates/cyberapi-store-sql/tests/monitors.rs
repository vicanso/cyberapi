//! PostgreSQL and MySQL integration tests for G7 scheduled monitors,
//! AES-GCM encrypted credentials, permissions, and notification channels.

use cyberapi_core::Timestamp;
use cyberapi_core::access::{CollectionRole, Grantee};
use cyberapi_core::monitor::{ChannelInput, ChannelKind, MonitorHealth, MonitorInput};
use cyberapi_core::run_record::{RunRecord, RunTrigger};
use cyberapi_core::{AccountId, VariableId};
use cyberapi_store::{NewCollection, Refusal, StoreError};
use cyberapi_store_sql::{NewAccount, SqlStore};
use sqlx::{AnyConnection, Connection as _, Row as _};
use std::collections::BTreeMap;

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
