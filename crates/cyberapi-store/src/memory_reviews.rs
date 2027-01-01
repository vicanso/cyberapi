//! In-memory [`ReviewStore`] implementation for [`MemoryStore`].

use super::{MemoryStore, new_id};
use crate::rules::{project_config, required_name};
use crate::{Entity, Refusal, ReviewStore, StoreError, StoreFuture};
use cyberapi_core::CollectionId;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::merge::merge_configs;
use cyberapi_core::reviews::{ChangeReview, ChangeReviewSummary, NewChangeReview, ReviewStatus, scrub_secrets};

impl ReviewStore for MemoryStore {
    fn list_reviews(&self, collection: CollectionId) -> StoreFuture<Vec<ChangeReviewSummary>> {
        self.run(move |state, _| {
            state.collection(&collection)?;
            let mut out: Vec<ChangeReviewSummary> = state
                .reviews
                .iter()
                .filter(|r| r.summary.collection == collection)
                .map(|r| r.summary.clone())
                .collect();
            out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
            Ok(out)
        })
    }

    fn get_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReview> {
        self.run(move |state, _| {
            state.collection(&collection)?;
            state
                .reviews
                .iter()
                .find(|r| r.summary.collection == collection && r.summary.id == id)
                .cloned()
                .ok_or_else(|| StoreError::not_found(Entity::Review, &id))
        })
    }

    fn submit_review(&self, input: NewChangeReview) -> StoreFuture<ChangeReviewSummary> {
        self.run(move |state, now| {
            let (actor_id, actor_name, role) = state.active_review_actor();
            if role < CollectionRole::Editor {
                return Err(StoreError::Forbidden {
                    needed: CollectionRole::Editor,
                });
            }
            let current = state.collection(&input.collection)?.clone();
            let title = required_name(&input.title)?;
            let mut proposed = project_config(&input.collection, input.proposed)?;
            scrub_secrets(&mut proposed);
            let mut base_config = if current.revision == input.base_revision {
                Some(state.config_of(&input.collection)?.config)
            } else if let Some(snapshot) = state
                .version_configs
                .get(&(input.collection.clone(), input.base_revision))
            {
                Some(snapshot.clone())
            } else {
                input.base_config
            };
            if let Some(base) = base_config.as_mut() {
                scrub_secrets(base);
            }
            let summary = ChangeReviewSummary {
                id: new_id(),
                collection: input.collection.clone(),
                title,
                description: input.description,
                author_id: actor_id,
                author_name: actor_name,
                base_revision: input.base_revision,
                status: ReviewStatus::Open,
                reviewer_name: None,
                review_note: String::new(),
                merged_revision: None,
                created_at: now,
                updated_at: now,
            };
            state.reviews.push(ChangeReview {
                summary: summary.clone(),
                proposed,
                base_config,
            });
            Ok(summary)
        })
    }

    fn approve_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<u64> {
        self.run(move |state, now| {
            let (_, reviewer_name, role) = state.active_review_actor();
            if role < CollectionRole::Manager {
                return Err(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                });
            }
            let current = state.config_of(&collection)?;
            let pos = state
                .reviews
                .iter()
                .position(|r| r.summary.collection == collection && r.summary.id == id)
                .ok_or_else(|| StoreError::not_found(Entity::Review, &id))?;
            if !state.reviews[pos].summary.status.is_open() {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewClosed,
                });
            }
            let review = state.reviews[pos].clone();
            let next_config = if current.revision == review.summary.base_revision {
                review.proposed
            } else if let Some(base) = review.base_config.as_ref() {
                let outcome = merge_configs(Some(base), &review.proposed, &current.config);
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
            let next_revision = state.replace_project(collection, next_config, Some(current.revision), now)?;
            let summary = &mut state.reviews[pos].summary;
            summary.status = ReviewStatus::Approved;
            summary.reviewer_name = Some(reviewer_name);
            summary.review_note = note;
            summary.merged_revision = Some(next_revision);
            summary.updated_at = now;
            Ok(next_revision)
        })
    }

    fn reject_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<ChangeReviewSummary> {
        self.run(move |state, now| {
            let (_, reviewer_name, role) = state.active_review_actor();
            if role < CollectionRole::Manager {
                return Err(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                });
            }
            state.collection(&collection)?;
            let review = state
                .reviews
                .iter_mut()
                .find(|r| r.summary.collection == collection && r.summary.id == id)
                .ok_or_else(|| StoreError::not_found(Entity::Review, &id))?;
            if !review.summary.status.is_open() {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewClosed,
                });
            }
            review.summary.status = ReviewStatus::Rejected;
            review.summary.reviewer_name = Some(reviewer_name);
            review.summary.review_note = note;
            review.summary.updated_at = now;
            Ok(review.summary.clone())
        })
    }

    fn withdraw_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReviewSummary> {
        self.run(move |state, now| {
            let (actor_id, _, role) = state.active_review_actor();
            state.collection(&collection)?;
            let review = state
                .reviews
                .iter_mut()
                .find(|r| r.summary.collection == collection && r.summary.id == id)
                .ok_or_else(|| StoreError::not_found(Entity::Review, &id))?;
            if review.summary.author_id != actor_id && role < CollectionRole::Manager {
                return Err(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                });
            }
            if !review.summary.status.is_open() {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewClosed,
                });
            }
            review.summary.status = ReviewStatus::Withdrawn;
            review.summary.updated_at = now;
            Ok(review.summary.clone())
        })
    }
}
