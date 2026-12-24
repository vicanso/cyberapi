//! Conformance checks for [`CommentStore`] (#11).

use crate::conformance::Probe;
use crate::{CommentStore, Entity, NewCollection, Refusal, Storage, StoreError};
use cyberapi_core::CollectionId;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::comments::{MAX_COMMENT_CHARS, NewComment};
use cyberapi_core::model::HttpRequest;

/// Actors participating in multi-user [`comments_access`] checks.
pub struct CommentActors<'a> {
    pub manager: &'a Storage,
    pub manager_comments: &'a dyn CommentStore,
    pub editor: &'a Storage,
    pub editor_comments: &'a dyn CommentStore,
    pub viewer: &'a Storage,
    pub viewer_comments: &'a dyn CommentStore,
    pub outsider_comments: &'a dyn CommentStore,
}

/// Account usernames used by [`comments_access`].
pub struct CommentScenario<'a> {
    pub collection: &'a CollectionId,
    pub editor_name: &'a str,
    pub viewer_name: &'a str,
    pub outsider_name: &'a str,
}

/// Verifies single-account CRUD, validation, non-revision bump,
/// survival across `TreeStore::replace`, and cleanup on API/project deletion.
pub async fn comments_round_trip(storage: &Storage, comments: &dyn CommentStore, probe: &dyn Probe) {
    let project = storage
        .collections()
        .create(NewCollection {
            name: "comments-rt".into(),
            ..Default::default()
        })
        .await
        .expect("create project");
    let keep = storage
        .tree()
        .create_api(project.id.clone(), None, "keep".into())
        .await
        .expect("keep api")
        .item;
    let drop_api = storage
        .tree()
        .create_api(project.id.clone(), None, "drop".into())
        .await
        .expect("drop api")
        .item;
    let rev_before = storage
        .collections()
        .get(project.id.clone())
        .await
        .expect("get before comments")
        .revision;

    let c1 = comments
        .add_comment(NewComment {
            collection: project.id.clone(),
            api: keep.id.clone(),
            body: "First note".into(),
        })
        .await
        .expect("add first");
    let c2 = comments
        .add_comment(NewComment {
            collection: project.id.clone(),
            api: keep.id.clone(),
            body: "Second note".into(),
        })
        .await
        .expect("add second");
    let _c_drop = comments
        .add_comment(NewComment {
            collection: project.id.clone(),
            api: drop_api.id.clone(),
            body: "Drop me".into(),
        })
        .await
        .expect("add drop note");

    // Comments are server-only metadata and never advance project revision.
    let rev_after = storage
        .collections()
        .get(project.id.clone())
        .await
        .expect("get after comments")
        .revision;
    assert_eq!(rev_after, rev_before, "comments must not bump Collection.revision");

    assert_eq!(
        comments
            .add_comment(NewComment {
                collection: project.id.clone(),
                api: keep.id.clone(),
                body: "   ".into(),
            })
            .await,
        Err(StoreError::Refused {
            reason: Refusal::CommentEmpty
        })
    );
    assert_eq!(
        comments
            .add_comment(NewComment {
                collection: project.id.clone(),
                api: keep.id.clone(),
                body: "x".repeat(MAX_COMMENT_CHARS + 1),
            })
            .await,
        Err(StoreError::Refused {
            reason: Refusal::CommentTooLong
        })
    );

    let listed = comments
        .list_comments(project.id.clone(), keep.id.clone())
        .await
        .expect("list keep");
    assert_eq!(listed, vec![c1.clone(), c2.clone()]);
    let counts = comments.comment_counts(project.id.clone()).await.expect("counts");
    assert_eq!(counts.get(&keep.id).copied(), Some(2));
    assert_eq!(counts.get(&drop_api.id).copied(), Some(1));

    comments
        .delete_comment(project.id.clone(), c1.id)
        .await
        .expect("delete first");
    let listed = comments
        .list_comments(project.id.clone(), keep.id.clone())
        .await
        .expect("list after delete");
    assert_eq!(listed, vec![c2.clone()]);

    // Critical guard: TreeStore::replace keeping `keep` preserves its comments,
    // while removing `drop_api` drops its comments.
    let at = storage.tree().config(project.id.clone()).await.expect("config");
    let mut next_cfg = at.config;
    next_cfg.apis.retain(|api| api.id != drop_api.id);
    if let Some(kept) = next_cfg.apis.iter_mut().find(|api| api.id == keep.id) {
        kept.name = "keep-renamed".into();
        kept.request = HttpRequest {
            uri: "https://example.test/v2".into(),
            ..Default::default()
        };
    }
    next_cfg.top_order.retain(|id| id != &drop_api.id);
    storage
        .tree()
        .replace(project.id.clone(), next_cfg, Some(at.revision))
        .await
        .expect("replace keeping first api");

    let surviving = comments
        .list_comments(project.id.clone(), keep.id.clone())
        .await
        .expect("surviving comments after replace");
    assert_eq!(surviving, vec![c2]);
    let counts = comments
        .comment_counts(project.id.clone())
        .await
        .expect("counts after replace");
    assert_eq!(counts.get(&keep.id).copied(), Some(1));
    assert!(!counts.contains_key(&drop_api.id));
    assert!(matches!(
        comments.list_comments(project.id.clone(), drop_api.id.clone()).await,
        Err(StoreError::NotFound { what: Entity::Api, .. })
    ));

    // TreeStore::delete cleans up comments of deleted APIs.
    let extra = storage
        .tree()
        .create_api(project.id.clone(), None, "extra".into())
        .await
        .expect("extra")
        .item;
    comments
        .add_comment(NewComment {
            collection: project.id.clone(),
            api: extra.id.clone(),
            body: "Will be deleted".into(),
        })
        .await
        .expect("extra comment");
    storage
        .tree()
        .delete(project.id.clone(), extra.id.clone())
        .await
        .expect("delete extra");
    let counts = comments
        .comment_counts(project.id.clone())
        .await
        .expect("counts after delete");
    assert!(!counts.contains_key(&extra.id));

    storage
        .collections()
        .delete(project.id.clone())
        .await
        .expect("delete collection");
    assert_eq!(probe.rows_of(project.id).await.expect("probe"), 0);
}

/// Verifies Viewer+ access, outsider refusal, `@username` unread mentions,
/// mark-read, author-or-manager delete ACL, and survival across `replace`.
pub async fn comments_access(actors: CommentActors<'_>, scenario: CommentScenario<'_>) {
    let collection = scenario.collection.clone();
    let api = actors
        .manager
        .tree()
        .create_api(collection.clone(), None, "orders".into())
        .await
        .expect("create api")
        .item;

    // Outsiders cannot inspect or post comments.
    for result in [
        actors
            .outsider_comments
            .list_comments(collection.clone(), api.id.clone())
            .await
            .map(|_| ()),
        actors
            .outsider_comments
            .comment_counts(collection.clone())
            .await
            .map(|_| ()),
        actors
            .outsider_comments
            .mentionable_accounts(collection.clone())
            .await
            .map(|_| ()),
        actors
            .outsider_comments
            .add_comment(NewComment {
                collection: collection.clone(),
                api: api.id.clone(),
                body: "nope".into(),
            })
            .await
            .map(|_| ()),
    ] {
        assert!(matches!(
            result,
            Err(StoreError::NotFound {
                what: Entity::Collection,
                ..
            })
        ));
    }

    // Viewer+ sees project-scoped mentionable accounts, excluding outsiders.
    let mentionable = actors
        .viewer_comments
        .mentionable_accounts(collection.clone())
        .await
        .expect("mentionable");
    assert!(mentionable.iter().any(|a| a.name == scenario.editor_name));
    assert!(mentionable.iter().any(|a| a.name == scenario.viewer_name));
    assert!(!mentionable.iter().any(|a| a.name == scenario.outsider_name));

    // Viewer posts a comment mentioning editor (valid), outsider (ignored), and email (ignored).
    let viewer_comment = actors
        .viewer_comments
        .add_comment(NewComment {
            collection: collection.clone(),
            api: api.id.clone(),
            body: format!(
                "Please check @{} (not @{}, mail x@{}.dev)",
                scenario.editor_name, scenario.outsider_name, scenario.editor_name
            ),
        })
        .await
        .expect("viewer adds comment");
    assert_eq!(viewer_comment.mentions, vec![scenario.editor_name.to_string()]);

    let unread = actors
        .editor_comments
        .unread_mentions()
        .await
        .expect("editor unread mentions");
    let mention = unread
        .iter()
        .find(|m| m.comment_id == viewer_comment.id)
        .expect("unread mention created");
    assert_eq!(mention.api, api.id);
    assert_eq!(mention.api_name, "orders");
    assert_eq!(mention.author_name, scenario.viewer_name);

    // Non-author Editor cannot delete Viewer's comment -> Forbidden.
    assert_eq!(
        actors
            .editor_comments
            .delete_comment(collection.clone(), viewer_comment.id.clone())
            .await,
        Err(StoreError::Forbidden {
            needed: CollectionRole::Manager
        })
    );
    // Viewer can delete their own comment.
    actors
        .viewer_comments
        .delete_comment(collection.clone(), viewer_comment.id.clone())
        .await
        .expect("author deletes own comment");
    assert!(
        actors
            .editor_comments
            .unread_mentions()
            .await
            .expect("unread after comment delete")
            .iter()
            .all(|m| m.comment_id != viewer_comment.id),
        "deleting a comment removes its mention notifications"
    );

    // Viewer posts another comment; Manager deletes it and Editor marks mention read.
    let kept_comment = actors
        .viewer_comments
        .add_comment(NewComment {
            collection: collection.clone(),
            api: api.id.clone(),
            body: format!("Ping @{} again", scenario.editor_name),
        })
        .await
        .expect("viewer second comment");
    let unread = actors.editor_comments.unread_mentions().await.expect("unread");
    let mention_id = unread
        .iter()
        .find(|m| m.comment_id == kept_comment.id)
        .expect("second mention")
        .id
        .clone();
    actors
        .editor_comments
        .mark_mentions_read(vec![mention_id])
        .await
        .expect("mark read");
    assert!(
        actors
            .editor_comments
            .unread_mentions()
            .await
            .expect("unread after mark read")
            .iter()
            .all(|m| m.comment_id != kept_comment.id)
    );
    actors
        .manager_comments
        .delete_comment(collection.clone(), kept_comment.id)
        .await
        .expect("manager deletes viewer comment");

    // Verify unread comment stays across TreeStore::replace by Editor.
    let survive = actors
        .editor_comments
        .add_comment(NewComment {
            collection: collection.clone(),
            api: api.id.clone(),
            body: format!("@{} survives replace", scenario.viewer_name),
        })
        .await
        .expect("editor comments");
    let at = actors.editor.tree().config(collection.clone()).await.expect("cfg");
    actors
        .editor
        .tree()
        .replace(collection.clone(), at.config, Some(at.revision))
        .await
        .expect("replace");
    assert_eq!(
        actors
            .viewer_comments
            .list_comments(collection.clone(), api.id.clone())
            .await
            .expect("listed after replace"),
        vec![survive]
    );
    assert!(
        !actors
            .viewer_comments
            .unread_mentions()
            .await
            .expect("viewer unread")
            .is_empty()
    );
}
