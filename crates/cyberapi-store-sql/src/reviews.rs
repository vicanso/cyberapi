//! Step 8: SQL persistence and workflow enforcement for lightweight change reviews.

use crate::scoped::Scoped;
use crate::{SqlStore, db, new_id, now, rows, sql};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::merge::merge_configs;
use cyberapi_core::reviews::{ChangeReview, ChangeReviewSummary, NewChangeReview, ReviewStatus, scrub_secrets};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::{AccountId, CollectionId};
use cyberapi_store::rules::{project_config, required_name};
use cyberapi_store::{Entity, Refusal, ReviewStore, StoreError, StoreFuture};
use sqlx::any::AnyRow;
use sqlx::{AnyConnection, Row as _};
use std::sync::Arc;

impl SqlStore {
    /// Step 8: one account's view of change reviews on server projects.
    pub fn reviews(&self, account: AccountId) -> Arc<dyn ReviewStore> {
        Arc::new(Scoped::new(self.clone(), account))
    }
}

fn display_or_name(identity: (String, String)) -> String {
    let (name, display) = identity;
    if display.trim().is_empty() { name } else { display }
}

fn summary_from_row(row: &AnyRow) -> Result<ChangeReviewSummary, StoreError> {
    let status_raw = rows::text(row, 7)?;
    let status = ReviewStatus::parse(&status_raw)
        .ok_or_else(|| StoreError::backend(format!("unknown review status `{status_raw}`")))?;
    let merged_rev = row.try_get::<Option<i64>, _>(10).map_err(db)?;
    let base_rev = row.try_get::<i64, _>(6).map_err(db)?;
    Ok(ChangeReviewSummary {
        id: rows::text(row, 0)?,
        collection: CollectionId::new(rows::text(row, 1)?),
        title: rows::text(row, 2)?,
        description: rows::text(row, 3)?,
        author_id: AccountId::new(rows::text(row, 4)?),
        author_name: rows::text(row, 5)?,
        base_revision: u64::try_from(base_rev).unwrap_or(0),
        status,
        reviewer_name: row.try_get::<Option<String>, _>(8).map_err(db)?,
        review_note: rows::text(row, 9)?,
        merged_revision: merged_rev.and_then(|rev| u64::try_from(rev).ok()),
        created_at: rows::time(row, 11)?,
        updated_at: rows::time(row, 12)?,
    })
}

fn review_from_row(row: &AnyRow) -> Result<ChangeReview, StoreError> {
    let summary = summary_from_row(row)?;
    let proposed_raw = rows::text(row, 13)?;
    let proposed: ProjectConfig = serde_json::from_str(&proposed_raw).map_err(db)?;
    let base_raw = row.try_get::<Option<String>, _>(14).map_err(db)?;
    let base_config = base_raw
        .as_deref()
        .map(serde_json::from_str::<ProjectConfig>)
        .transpose()
        .map_err(db)?;
    Ok(ChangeReview {
        summary,
        proposed,
        base_config,
    })
}

impl Scoped {
    async fn load_review_row(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        id: &str,
    ) -> Result<ChangeReview, StoreError> {
        let row = sqlx::query(self.dialect.sql(sql::REVIEW_GET))
            .bind(collection.as_str().to_string())
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .ok_or_else(|| StoreError::not_found(Entity::Review, id))?;
        review_from_row(&row)
    }

    async fn version_snapshot(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        revision: u64,
    ) -> Result<Option<ProjectConfig>, StoreError> {
        let Some(row) = sqlx::query(self.dialect.sql(sql::VERSION_BY_REVISION))
            .bind(collection.as_str().to_string())
            .bind(i64::try_from(revision).unwrap_or(i64::MAX))
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
        else {
            return Ok(None);
        };
        let doc = rows::text(&row, 0)?;
        Ok(serde_json::from_str(&doc).ok())
    }
}

impl ReviewStore for Scoped {
    fn list_reviews(&self, collection: CollectionId) -> StoreFuture<Vec<ChangeReviewSummary>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let found = sqlx::query(this.dialect.sql(sql::REVIEWS_OF))
                .bind(collection.as_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            found.iter().map(summary_from_row).collect()
        })
    }

    fn get_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReview> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.load_review_row(&mut conn, &collection, &id).await
        })
    }

    fn submit_review(&self, input: NewChangeReview) -> StoreFuture<ChangeReviewSummary> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = this.require(&mut tx, &input.collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &input.collection).await?;
            let current = this.get_collection(&mut tx, &input.collection, role).await?;
            let title = required_name(&input.title)?;
            let mut proposed = project_config(&input.collection, input.proposed)?;
            scrub_secrets(&mut proposed);
            let mut base_config = if current.revision == input.base_revision {
                Some(
                    this.config_of(
                        &mut tx,
                        &input.collection,
                        current.name.clone(),
                        current.description.clone(),
                    )
                    .await?,
                )
            } else if let Some(snapshot) = this
                .version_snapshot(&mut tx, &input.collection, input.base_revision)
                .await?
            {
                Some(snapshot)
            } else {
                input.base_config
            };
            if let Some(base) = base_config.as_mut() {
                scrub_secrets(base);
            }
            let author_name = display_or_name(this.actor_identity(&mut tx).await?);
            let at = now();
            let at_raw = at.to_rfc3339();
            let review_id = new_id();
            let proposed_doc = serde_json::to_string(&proposed).map_err(db)?;
            let base_doc = base_config
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(db)?;
            sqlx::query(this.dialect.sql(sql::REVIEW_INSERT))
                .bind(review_id.clone())
                .bind(input.collection.as_str().to_string())
                .bind(title.clone())
                .bind(input.description.clone())
                .bind(this.account())
                .bind(author_name.clone())
                .bind(i64::try_from(input.base_revision).unwrap_or(i64::MAX))
                .bind(ReviewStatus::Open.as_str().to_string())
                .bind(proposed_doc)
                .bind(base_doc)
                .bind(at_raw.clone())
                .bind(at_raw)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(ChangeReviewSummary {
                id: review_id,
                collection: input.collection,
                title,
                description: input.description,
                author_id: AccountId::new(this.account()),
                author_name,
                base_revision: input.base_revision,
                status: ReviewStatus::Open,
                reviewer_name: None,
                review_note: String::new(),
                merged_revision: None,
                created_at: at,
                updated_at: at,
            })
        })
    }

    fn approve_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<u64> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = this.require(&mut tx, &collection, CollectionRole::Manager).await?;
            this.lock(&mut tx, &collection).await?;
            let review = this.load_review_row(&mut tx, &collection, &id).await?;
            if !review.summary.status.is_open() {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewClosed,
                });
            }
            let current = this.get_collection(&mut tx, &collection, role).await?;
            let live_config = this
                .config_of(&mut tx, &collection, current.name.clone(), current.description.clone())
                .await?;
            let merged = if current.revision == review.summary.base_revision {
                review.proposed
            } else if let Some(base) = review.base_config.as_ref() {
                let outcome = merge_configs(Some(base), &review.proposed, &live_config);
                if !outcome.conflicts.is_empty() {
                    return Err(StoreError::Refused {
                        reason: Refusal::ReviewConflict,
                    });
                }
                outcome.merged
            } else {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewConflict,
                });
            };
            let next_config = project_config(&collection, merged)?;
            let committed = this
                .commit_config_in_tx(&mut tx, &collection, &current, &next_config, role, None)
                .await?;
            sqlx::query(this.dialect.sql(sql::REVIEW_UPDATE_DECISION))
                .bind(ReviewStatus::Approved.as_str().to_string())
                .bind(Some(committed.actor.clone()))
                .bind(note)
                .bind(Some(i64::try_from(committed.next_revision).unwrap_or(i64::MAX)))
                .bind(committed.synced_at.to_rfc3339())
                .bind(collection.as_str().to_string())
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            let next_revision = committed.next_revision;
            this.finish_config_commit(collection, next_config, committed, true);
            Ok(next_revision)
        })
    }

    fn reject_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<ChangeReviewSummary> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Manager).await?;
            this.lock(&mut tx, &collection).await?;
            let review = this.load_review_row(&mut tx, &collection, &id).await?;
            if !review.summary.status.is_open() {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewClosed,
                });
            }
            let reviewer_name = display_or_name(this.actor_identity(&mut tx).await?);
            let at = now();
            sqlx::query(this.dialect.sql(sql::REVIEW_UPDATE_DECISION))
                .bind(ReviewStatus::Rejected.as_str().to_string())
                .bind(Some(reviewer_name.clone()))
                .bind(note.clone())
                .bind(None::<i64>)
                .bind(at.to_rfc3339())
                .bind(collection.as_str().to_string())
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(ChangeReviewSummary {
                status: ReviewStatus::Rejected,
                reviewer_name: Some(reviewer_name),
                review_note: note,
                updated_at: at,
                ..review.summary
            })
        })
    }

    fn withdraw_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReviewSummary> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = this.require(&mut tx, &collection, CollectionRole::Viewer).await?;
            this.lock(&mut tx, &collection).await?;
            let review = this.load_review_row(&mut tx, &collection, &id).await?;
            if review.summary.author_id.as_str() != this.account() && role < CollectionRole::Manager {
                return Err(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                });
            }
            if !review.summary.status.is_open() {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewClosed,
                });
            }
            let at = now();
            sqlx::query(this.dialect.sql(sql::REVIEW_WITHDRAW))
                .bind(ReviewStatus::Withdrawn.as_str().to_string())
                .bind(at.to_rfc3339())
                .bind(collection.as_str().to_string())
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(ChangeReviewSummary {
                status: ReviewStatus::Withdrawn,
                updated_at: at,
                ..review.summary
            })
        })
    }
}
