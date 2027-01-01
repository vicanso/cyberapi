//! Conformance checks for [`ReviewStore`] and server-side review enforcement (Step 8).

use crate::conformance::Probe;
use crate::{Entity, NewCollection, NewVariable, Refusal, ReviewStore, Storage, StoreError};
use cyberapi_core::CollectionId;
use cyberapi_core::model::{HttpMethod, HttpRequest, ProjectSettings, VariableCategory};
use cyberapi_core::reviews::{NewChangeReview, ReviewStatus};
use cyberapi_core::sync::{ProjectChanges, ProjectOp};

/// Actors for multi-user review access & workflow conformance checks.
pub struct ReviewActors<'a> {
    pub manager_storage: &'a Storage,
    pub manager_reviews: &'a dyn ReviewStore,
    pub editor_storage: &'a Storage,
    pub editor_reviews: &'a dyn ReviewStore,
    pub second_editor_storage: &'a Storage,
    pub second_editor_reviews: &'a dyn ReviewStore,
    pub viewer_reviews: &'a dyn ReviewStore,
    pub outsider_reviews: &'a dyn ReviewStore,
    pub collection: CollectionId,
}

/// Core round-trip, secret scrubbing, merge, conflict, and cascade checks for [`ReviewStore`].
pub async fn reviews_round_trip(storage: &Storage, reviews: &dyn ReviewStore, probe: &dyn Probe) {
    let collection = storage
        .collections()
        .create(NewCollection {
            name: "review-roundtrip".into(),
            description: "v1".into(),
            ..Default::default()
        })
        .await
        .expect("create");
    let cid = collection.id.clone();

    assert_eq!(
        reviews
            .list_reviews(CollectionId::new("missing-proj"))
            .await
            .expect_err("missing collection"),
        StoreError::not_found(Entity::Collection, "missing-proj")
    );
    assert_eq!(
        reviews
            .get_review(cid.clone(), "missing-review".into())
            .await
            .expect_err("missing review"),
        StoreError::not_found(Entity::Review, "missing-review")
    );

    let api_a = storage
        .tree()
        .create_api(cid.clone(), None, "Users".into())
        .await
        .expect("api_a")
        .item;
    let api_b = storage
        .tree()
        .create_api(cid.clone(), None, "Orders".into())
        .await
        .expect("api_b")
        .item;
    let secret = storage
        .variables()
        .create(NewVariable {
            collection: cid.clone(),
            category: VariableCategory::Environment,
            name: "SECRET_KEY".into(),
            value: "keep-out".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("secret var");
    let plain = storage
        .variables()
        .create(NewVariable {
            collection: cid.clone(),
            category: VariableCategory::Environment,
            name: "HOST".into(),
            value: "https://api.example.com".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("plain var");

    storage
        .tree()
        .set_project_settings(
            cid.clone(),
            ProjectSettings {
                secret_variables: vec![secret.id.clone()],
                ..Default::default()
            },
        )
        .await
        .expect("set settings");

    let base_at = storage.tree().config(cid.clone()).await.expect("base config");
    let rev0 = base_at.revision;

    // Blank title is refused.
    let mut dirty = base_at.config.clone();
    if let Some(var) = dirty.variables.iter_mut().find(|v| v.id == secret.id) {
        var.value = "leaked-in-payload".into();
    }
    assert_eq!(
        reviews
            .submit_review(NewChangeReview {
                collection: cid.clone(),
                title: "   ".into(),
                description: String::new(),
                base_revision: rev0,
                proposed: dirty.clone(),
                base_config: Some(dirty.clone()),
            })
            .await
            .expect_err("blank title refused"),
        StoreError::NameRequired
    );

    // Submitting scrubs secret variable values and does not increment project revision.
    let mut proposed_direct = dirty.clone();
    if let Some(api) = proposed_direct.apis.iter_mut().find(|a| a.id == api_a.id) {
        api.request.uri = "/v2/users".into();
    }
    let direct_summary = reviews
        .submit_review(NewChangeReview {
            collection: cid.clone(),
            title: "Update users route".into(),
            description: "Move to v2".into(),
            base_revision: rev0,
            proposed: proposed_direct,
            base_config: Some(dirty),
        })
        .await
        .expect("submit direct");
    assert_eq!(direct_summary.status, ReviewStatus::Open);
    assert_eq!(direct_summary.base_revision, rev0);
    assert_eq!(
        storage
            .collections()
            .get(cid.clone())
            .await
            .expect("rev unchanged")
            .revision,
        rev0
    );

    let fetched = reviews
        .get_review(cid.clone(), direct_summary.id.clone())
        .await
        .expect("get direct");
    assert_eq!(
        fetched
            .proposed
            .variables
            .iter()
            .find(|v| v.id == secret.id)
            .expect("secret in proposed")
            .value,
        ""
    );
    assert_eq!(
        fetched
            .proposed
            .variables
            .iter()
            .find(|v| v.id == plain.id)
            .expect("plain in proposed")
            .value,
        "https://api.example.com"
    );
    if let Some(base) = &fetched.base_config {
        assert_eq!(
            base.variables
                .iter()
                .find(|v| v.id == secret.id)
                .expect("secret in base")
                .value,
            ""
        );
    }

    // Direct approve at matching revision updates live project and marks Approved.
    let rev1 = reviews
        .approve_review(cid.clone(), direct_summary.id.clone(), "LGTM".into())
        .await
        .expect("approve direct");
    assert_eq!(rev1, rev0 + 1);
    let after_direct = storage.tree().config(cid.clone()).await.expect("after direct");
    assert_eq!(after_direct.revision, rev1);
    assert_eq!(
        after_direct
            .config
            .apis
            .iter()
            .find(|a| a.id == api_a.id)
            .expect("api_a")
            .request
            .uri,
        "/v2/users"
    );
    let approved = reviews
        .get_review(cid.clone(), direct_summary.id.clone())
        .await
        .expect("get approved");
    assert_eq!(approved.summary.status, ReviewStatus::Approved);
    assert_eq!(approved.summary.merged_revision, Some(rev1));
    assert_eq!(approved.summary.review_note, "LGTM");
    assert!(approved.summary.reviewer_name.is_some());

    // Re-acting on a closed review is refused.
    assert_eq!(
        reviews
            .approve_review(cid.clone(), direct_summary.id.clone(), String::new())
            .await
            .expect_err("re-approve refused"),
        StoreError::Refused {
            reason: Refusal::ReviewClosed
        }
    );
    assert_eq!(
        reviews
            .reject_review(cid.clone(), direct_summary.id.clone(), "no".into())
            .await
            .expect_err("re-reject refused"),
        StoreError::Refused {
            reason: Refusal::ReviewClosed
        }
    );
    assert_eq!(
        reviews
            .withdraw_review(cid.clone(), direct_summary.id.clone())
            .await
            .expect_err("re-withdraw refused"),
        StoreError::Refused {
            reason: Refusal::ReviewClosed
        }
    );

    // Reject & Withdraw leave revision untouched.
    let reject_summary = reviews
        .submit_review(NewChangeReview {
            collection: cid.clone(),
            title: "Will reject".into(),
            description: String::new(),
            base_revision: rev1,
            proposed: after_direct.config.clone(),
            base_config: None,
        })
        .await
        .expect("submit reject");
    let rejected = reviews
        .reject_review(cid.clone(), reject_summary.id.clone(), "Needs tests".into())
        .await
        .expect("reject");
    assert_eq!(rejected.status, ReviewStatus::Rejected);
    assert_eq!(rejected.review_note, "Needs tests");

    let withdraw_summary = reviews
        .submit_review(NewChangeReview {
            collection: cid.clone(),
            title: "Will withdraw".into(),
            description: String::new(),
            base_revision: rev1,
            proposed: after_direct.config.clone(),
            base_config: None,
        })
        .await
        .expect("submit withdraw");
    let withdrawn = reviews
        .withdraw_review(cid.clone(), withdraw_summary.id.clone())
        .await
        .expect("withdraw");
    assert_eq!(withdrawn.status, ReviewStatus::Withdrawn);
    assert_eq!(
        storage.collections().get(cid.clone()).await.expect("get").revision,
        rev1
    );

    // Concurrent non-conflicting change auto-merges; conflicting change returns ReviewConflict.
    let mut non_conflicting = after_direct.config.clone();
    if let Some(api) = non_conflicting.apis.iter_mut().find(|a| a.id == api_b.id) {
        api.request.method = HttpMethod::Post;
    }
    let merge_ok = reviews
        .submit_review(NewChangeReview {
            collection: cid.clone(),
            title: "Update orders method".into(),
            description: String::new(),
            base_revision: rev1,
            proposed: non_conflicting,
            base_config: None,
        })
        .await
        .expect("submit merge_ok");

    let mut conflicting = after_direct.config.clone();
    if let Some(api) = conflicting.apis.iter_mut().find(|a| a.id == api_a.id) {
        api.request.uri = "/v2/members".into();
    }
    let conflict_rev = reviews
        .submit_review(NewChangeReview {
            collection: cid.clone(),
            title: "Conflicting users rename".into(),
            description: String::new(),
            base_revision: rev1,
            proposed: conflicting,
            base_config: None,
        })
        .await
        .expect("submit conflict");

    // Advance live project on `api_a` directly.
    storage
        .tree()
        .save_request(
            cid.clone(),
            api_a.id.clone(),
            HttpRequest {
                uri: "/v2/accounts".into(),
                ..Default::default()
            },
        )
        .await
        .expect("concurrent edit on api_a");

    let rev_merged = reviews
        .approve_review(cid.clone(), merge_ok.id.clone(), "Merged cleanly".into())
        .await
        .expect("approve disjoint merge");
    let after_merge = storage.tree().config(cid.clone()).await.expect("after merge");
    assert_eq!(after_merge.revision, rev_merged);
    assert_eq!(
        after_merge
            .config
            .apis
            .iter()
            .find(|a| a.id == api_a.id)
            .expect("api_a kept")
            .request
            .uri,
        "/v2/accounts"
    );
    assert_eq!(
        after_merge
            .config
            .apis
            .iter()
            .find(|a| a.id == api_b.id)
            .expect("api_b updated")
            .request
            .method,
        HttpMethod::Post
    );

    // Conflicting review refuses cleanly and stays Open.
    assert_eq!(
        reviews
            .approve_review(cid.clone(), conflict_rev.id.clone(), "try".into())
            .await
            .expect_err("conflict refused"),
        StoreError::Refused {
            reason: Refusal::ReviewConflict
        }
    );
    assert_eq!(
        reviews
            .get_review(cid.clone(), conflict_rev.id.clone())
            .await
            .expect("still open")
            .summary
            .status,
        ReviewStatus::Open
    );

    // Newest-first ordering checks.
    let listed = reviews.list_reviews(cid.clone()).await.expect("list");
    assert_eq!(listed.len(), 5);
    assert_eq!(listed[0].id, conflict_rev.id);
    assert_eq!(listed[4].id, direct_summary.id);

    // Collection deletion removes all reviews cleanly.
    storage.collections().delete(cid.clone()).await.expect("delete");
    assert_eq!(probe.rows_of(cid).await.expect("probe"), 0);
}

/// Multi-actor access control & `require_review_for_editors` enforcement checks.
pub async fn reviews_access_and_workflow(actors: ReviewActors<'_>) {
    let cid = actors.collection.clone();
    let base_at = actors.manager_storage.tree().config(cid.clone()).await.expect("base");

    // Non-member sees NotFound(Collection).
    assert_eq!(
        actors
            .outsider_reviews
            .list_reviews(cid.clone())
            .await
            .expect_err("outsider list"),
        StoreError::not_found(Entity::Collection, &cid)
    );
    assert_eq!(
        actors
            .outsider_reviews
            .submit_review(NewChangeReview {
                collection: cid.clone(),
                title: "Intrude".into(),
                description: String::new(),
                base_revision: base_at.revision,
                proposed: base_at.config.clone(),
                base_config: None,
            })
            .await
            .expect_err("outsider submit"),
        StoreError::not_found(Entity::Collection, &cid)
    );

    // Viewer can list, cannot submit.
    assert!(actors.viewer_reviews.list_reviews(cid.clone()).await.is_ok());
    assert_eq!(
        actors
            .viewer_reviews
            .submit_review(NewChangeReview {
                collection: cid.clone(),
                title: "Viewer edit".into(),
                description: String::new(),
                base_revision: base_at.revision,
                proposed: base_at.config.clone(),
                base_config: None,
            })
            .await
            .expect_err("viewer submit"),
        StoreError::Forbidden {
            needed: cyberapi_core::access::CollectionRole::Editor
        }
    );

    // Manager enables require_review_for_editors; Editor cannot toggle it off.
    let mut locked_settings = base_at.config.settings.clone();
    locked_settings.require_review_for_editors = true;
    actors
        .manager_storage
        .tree()
        .set_project_settings(cid.clone(), locked_settings.clone())
        .await
        .expect("manager locks direct sync");

    let mut unlocked_settings = locked_settings.clone();
    unlocked_settings.require_review_for_editors = false;
    assert_eq!(
        actors
            .editor_storage
            .tree()
            .set_project_settings(cid.clone(), unlocked_settings)
            .await
            .expect_err("editor settings toggle"),
        StoreError::Forbidden {
            needed: cyberapi_core::access::CollectionRole::Manager
        }
    );

    // Direct replace/merge by Editor refuses with ReviewRequired while Manager still succeeds.
    let rev = actors
        .manager_storage
        .tree()
        .config(cid.clone())
        .await
        .expect("cfg")
        .revision;
    let mut edited = actors
        .editor_storage
        .tree()
        .config(cid.clone())
        .await
        .expect("cfg")
        .config;
    edited.description = "editor bypass attempt".into();
    assert_eq!(
        actors
            .editor_storage
            .tree()
            .replace(cid.clone(), edited.clone(), Some(rev))
            .await
            .expect_err("editor replace blocked"),
        StoreError::Refused {
            reason: Refusal::ReviewRequired
        }
    );
    assert_eq!(
        actors
            .editor_storage
            .tree()
            .merge(
                cid.clone(),
                ProjectChanges {
                    ops: vec![ProjectOp::Rename {
                        item: cyberapi_core::ItemId::new("nonexistent"),
                        name: "x".into()
                    }]
                },
                Some(rev),
            )
            .await
            .expect_err("editor merge blocked"),
        StoreError::Refused {
            reason: Refusal::ReviewRequired
        }
    );

    // Editor submits review; another Editor cannot withdraw it; Author or Manager can.
    let api = actors
        .manager_storage
        .tree()
        .create_api(cid.clone(), None, "Endpoint".into())
        .await
        .expect("manager adds api")
        .item;
    let before = actors.editor_storage.tree().config(cid.clone()).await.expect("before");
    let mut proposed = before.config.clone();
    if let Some(a) = proposed.apis.iter_mut().find(|a| a.id == api.id) {
        a.request.method = HttpMethod::Put;
        a.request.uri = "/reviewed".into();
    }
    let r_withdraw = actors
        .editor_reviews
        .submit_review(NewChangeReview {
            collection: cid.clone(),
            title: "First draft".into(),
            description: String::new(),
            base_revision: before.revision,
            proposed: proposed.clone(),
            base_config: None,
        })
        .await
        .expect("submit");
    assert_eq!(
        actors
            .second_editor_reviews
            .withdraw_review(cid.clone(), r_withdraw.id.clone())
            .await
            .expect_err("non-author editor withdraw"),
        StoreError::Forbidden {
            needed: cyberapi_core::access::CollectionRole::Manager
        }
    );
    actors
        .editor_reviews
        .withdraw_review(cid.clone(), r_withdraw.id)
        .await
        .expect("author withdraws");

    let r_approve = actors
        .editor_reviews
        .submit_review(NewChangeReview {
            collection: cid.clone(),
            title: "Final draft".into(),
            description: "Ready for prod".into(),
            base_revision: before.revision,
            proposed,
            base_config: None,
        })
        .await
        .expect("submit 2");
    assert_eq!(
        actors
            .editor_reviews
            .approve_review(cid.clone(), r_approve.id.clone(), "self".into())
            .await
            .expect_err("editor approve"),
        StoreError::Forbidden {
            needed: cyberapi_core::access::CollectionRole::Manager
        }
    );
    assert_eq!(
        actors
            .editor_reviews
            .reject_review(cid.clone(), r_approve.id.clone(), "nope".into())
            .await
            .expect_err("editor reject"),
        StoreError::Forbidden {
            needed: cyberapi_core::access::CollectionRole::Manager
        }
    );

    let merged_rev = actors
        .manager_reviews
        .approve_review(cid.clone(), r_approve.id.clone(), "Ship it".into())
        .await
        .expect("manager approves");
    let after = actors.manager_storage.tree().config(cid).await.expect("after");
    assert_eq!(after.revision, merged_rev);
    assert_eq!(after.config.apis[0].request.method, HttpMethod::Put);
    assert_eq!(after.config.apis[0].request.uri, "/reviewed");
}
