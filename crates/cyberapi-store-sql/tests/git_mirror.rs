//! PostgreSQL and MySQL integration tests for G9 leader advisory locks,
//! outbox enqueueing across write paths, unpushed version tracking, and catch-up.

use cyberapi_core::access::TeamRole;
use cyberapi_core::directory::TeamPlace;
use cyberapi_core::model::{ApiCategory, ApiSetting, HttpMethod, HttpRequest};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_store::{CollectionEdit, NewCollection, StoreError};
use cyberapi_store_sql::{Acceptance, CompletedMirrorJob, LeaderKey, NewAccount, SqlStore};

async fn create_user(store: &SqlStore, prefix: &str) -> (cyberapi_core::AccountId, String) {
    let name = format!("{prefix}-{}", ulid::Ulid::generate().to_string().to_lowercase());
    let id = store
        .create_account(NewAccount {
            name: name.clone(),
            display_name: prefix.into(),
            password_hash: "unused".into(),
            admin: false,
        })
        .await
        .expect("create account");
    let _ = Acceptance::default();
    (id, name)
}

async fn drain_existing(store: &SqlStore) {
    let batch = store.pending_git_mirror_batch(500).await.expect("pending");
    let done: Vec<CompletedMirrorJob> = batch
        .iter()
        .map(|job| CompletedMirrorJob {
            seq: job.seq,
            collection: job.collection.clone(),
            revision: job.revision,
            target_dir: job.target_dir.clone(),
            deleted: job.deleted,
        })
        .collect();
    store.complete_git_mirror_jobs(&done).await.expect("drain");
}

async fn run_leader_and_outbox(variable: &str) {
    let Ok(url) = std::env::var(variable) else {
        eprintln!("skipped: {variable} is not set");
        return;
    };
    let mut store = SqlStore::connect(&url).await.expect("connect");
    drain_existing(&store).await;

    // 1. Multi-replica advisory lock mutual exclusion + release handoff.
    let contender = SqlStore::connect(&url).await.expect("second connect");
    let mut guard1 = store
        .try_acquire_leader(LeaderKey::GIT_MIRROR)
        .await
        .expect("try lock")
        .expect("first replica acquires leader lock");
    assert!(guard1.ping().await, "leader connection is alive");
    assert!(
        contender
            .try_acquire_leader(LeaderKey::GIT_MIRROR)
            .await
            .expect("second try lock")
            .is_none(),
        "second replica must not acquire lock while first holds it"
    );
    // Scheduler lock is independent of Git Mirror lock.
    let sched_guard = contender
        .try_acquire_leader(LeaderKey::SCHEDULER)
        .await
        .expect("try scheduler lock")
        .expect("independent lock key acquires");
    sched_guard.release().await.expect("release scheduler");

    guard1.release().await.expect("release leader");
    let guard2 = contender
        .try_acquire_leader(LeaderKey::GIT_MIRROR)
        .await
        .expect("reacquire after release")
        .expect("contender acquires after release");
    drop(guard2);
    // Give TCP socket close a brief beat on loopback before re-acquiring.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let guard3 = store
        .try_acquire_leader(LeaderKey::GIT_MIRROR)
        .await
        .expect("reacquire after drop")
        .expect("drop releases lock");
    guard3.release().await.expect("release");

    // 2. Enable git mirror with allowlist for our test team & personal space.
    let (ann_id, ann_name) = create_user(&store, "ann").await;
    let personal_space = format!("personal-{ann_name}");
    let team = helper::make_team(&store, &ann_id).await;
    let _notify = store.enable_git_mirror(vec![personal_space.clone(), team.clone()]);
    let ann = store.scoped(ann_id.clone());
    let versions = store.versions(ann_id.clone());

    // Project in personal space -> sync r1 -> rename r2 -> incremental edit r3.
    let project = ann
        .collections()
        .create(NewCollection {
            name: "Billing App".into(),
            ..Default::default()
        })
        .await
        .expect("create project");
    let id = project.id.clone();

    let mut cfg = ProjectConfig {
        name: "Billing App".into(),
        description: "v1".into(),
        ..Default::default()
    };
    cfg.apis.push(ApiSetting {
        id: ulid::Ulid::generate().to_string().into(),
        collection: id.clone(),
        name: "Health".into(),
        category: ApiCategory::Http,
        request: HttpRequest {
            method: HttpMethod::Get,
            uri: "https://example.com/health".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    cfg.top_order.push(cfg.apis[0].id.clone());

    let r1 = ann.tree().replace(id.clone(), cfg.clone(), Some(0)).await.expect("r1");
    assert_eq!(r1, 1);

    ann.collections()
        .update(
            id.clone(),
            CollectionEdit {
                name: "Billing v2".into(),
                description: "v2".into(),
            },
        )
        .await
        .expect("r2 rename");

    // Simulate failed push of r1 & r2, then replace whole for r3 (putting r2 in project_versions!).
    let batch = store.pending_git_mirror_batch(20).await.expect("batch");
    assert_eq!(batch.len(), 2, "expected r1 and r2 in queue");
    assert_eq!(batch[0].revision, 1);
    assert!(
        batch[0]
            .target_dir
            .starts_with(&format!("personal-{ann_name}/billing-app-"))
    );
    assert_eq!(batch[1].revision, 2);
    assert!(
        batch[1]
            .target_dir
            .starts_with(&format!("personal-{ann_name}/billing-v2-"))
    );

    let fail_seqs: Vec<i64> = batch.iter().map(|j| j.seq).collect();
    store
        .fail_git_mirror_jobs(&fail_seqs, "remote offline")
        .await
        .expect("mark failed");

    let mut cfg3 = cfg.clone();
    cfg3.name = "Billing v2".into();
    cfg3.description = "v3".into();
    let r3 = ann.tree().replace(id.clone(), cfg3, Some(2)).await.expect("r3");
    assert_eq!(r3, 3);

    // `versions` marks r2 as `mirror_unpushed: true`, and `mirror_unpushed` lists [3, 2, 1].
    let list = versions.versions(id.clone()).await.expect("versions");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].revision, 2);
    assert!(list[0].mirror_unpushed, "version at r2 must be flagged mirror_unpushed");

    let unpushed = versions.mirror_unpushed(id.clone()).await.expect("mirror_unpushed");
    assert_eq!(unpushed, vec![3, 2, 1]);

    // Transfer to team -> moves directory cleanly.
    let team_id = cyberapi_core::TeamId::new(team.clone());
    store
        .directory(ann_id.clone())
        .transfer(id.clone(), team_id.clone())
        .await
        .expect("transfer");

    // Catch up all queued revisions -> clears `mirror_unpushed`.
    let all_jobs = store.pending_git_mirror_batch(20).await.expect("all");
    assert_eq!(all_jobs.len(), 4);
    assert!(all_jobs[3].target_dir.starts_with("Core Team/billing-v2-"));
    let done: Vec<CompletedMirrorJob> = all_jobs
        .iter()
        .map(|job| CompletedMirrorJob {
            seq: job.seq,
            collection: job.collection.clone(),
            revision: job.revision,
            target_dir: job.target_dir.clone(),
            deleted: job.deleted,
        })
        .collect();
    store.complete_git_mirror_jobs(&done).await.expect("complete");

    let list_after = versions.versions(id.clone()).await.expect("versions after");
    assert!(!list_after[0].mirror_unpushed);
    assert!(
        versions
            .mirror_unpushed(id.clone())
            .await
            .expect("unpushed after")
            .is_empty()
    );

    // Project outside allowlist creates no queue rows.
    let (bob_id, _) = create_user(&store, "bob").await;
    let bob = store.scoped(bob_id);
    let hidden = bob
        .collections()
        .create(NewCollection {
            name: "Ignored".into(),
            ..Default::default()
        })
        .await
        .expect("bob create");
    bob.tree()
        .create_api(hidden.id.clone(), None, "Ping".into())
        .await
        .expect("bob api");
    assert!(store.pending_git_mirror_batch(20).await.expect("empty").is_empty());

    // Delete tracked project enqueues deletion job even after collections row goes.
    ann.collections().delete(id.clone()).await.expect("delete project");
    let del_batch = store.pending_git_mirror_batch(20).await.expect("delete batch");
    assert_eq!(del_batch.len(), 1);
    assert!(del_batch[0].deleted);
    assert_eq!(
        del_batch[0].previous_dir.as_deref(),
        Some(all_jobs[3].target_dir.as_str())
    );
    let del_done = [CompletedMirrorJob {
        seq: del_batch[0].seq,
        collection: del_batch[0].collection.clone(),
        revision: del_batch[0].revision,
        target_dir: del_batch[0].target_dir.clone(),
        deleted: true,
    }];
    store
        .complete_git_mirror_jobs(&del_done)
        .await
        .expect("complete delete");
    let _ = (
        TeamPlace {
            team: team_id,
            role: TeamRole::Member,
        },
        StoreError::NameRequired,
    );
}

mod helper {
    use super::*;
    pub async fn make_team(store: &SqlStore, account: &cyberapi_core::AccountId) -> String {
        let team = store
            .directory(account.clone())
            .create_team("Core Team".into())
            .await
            .expect("create team");
        team.id.as_str().to_string()
    }
}

#[tokio::test]
async fn postgres_leader_lock_and_git_mirror_outbox() {
    run_leader_and_outbox("CYBERAPI_TEST_POSTGRES").await;
}

#[tokio::test]
async fn mysql_leader_lock_and_git_mirror_outbox() {
    run_leader_and_outbox("CYBERAPI_TEST_MYSQL").await;
}
