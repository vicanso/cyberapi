//! Step 8: GPUI state backing the lightweight change reviews dialog.

use super::sync_merge::{ReviewSubmissionSnapshot, prepare_review_submission};
use super::{AppStore, WorkspaceState, run_store};
use crate::i18n;
use cyberapi_core::CollectionId;
use cyberapi_core::reviews::{ChangeReview, ChangeReviewSummary, NewChangeReview};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_store::{ReviewStore, StoreFuture};
use gpui_kit::{App, Context, Entity};
use rust_i18n::t;
use std::sync::Arc;

/// Loaded change review paired with the baseline configuration to diff against.
#[derive(Clone, Debug)]
pub struct ReviewDetail {
    pub review: ChangeReview,
    pub old_config: ProjectConfig,
}

/// Interactive state for listing, submitting, diffing, approving, rejecting, and withdrawing reviews.
pub struct ReviewsState {
    workspace: Entity<WorkspaceState>,
    collection: CollectionId,
    list: Option<Result<Vec<ChangeReviewSummary>, String>>,
    selected_id: Option<String>,
    detail: Option<Result<ReviewDetail, String>>,
    submit_mode: bool,
    draft: Option<Result<ReviewSubmissionSnapshot, String>>,
    busy: bool,
    error: Option<String>,
}

impl ReviewsState {
    pub fn new(workspace: Entity<WorkspaceState>, start_submit: bool, cx: &mut Context<Self>) -> Self {
        let collection = workspace.read(cx).collection().id.clone();
        let mut state = Self {
            workspace,
            collection,
            list: None,
            selected_id: None,
            detail: None,
            submit_mode: start_submit,
            draft: None,
            busy: false,
            error: None,
        };
        state.reload(None, cx);
        if start_submit {
            state.open_submit(cx);
        }
        state
    }

    pub fn workspace(&self) -> &Entity<WorkspaceState> {
        &self.workspace
    }

    pub fn list(&self) -> Option<&Result<Vec<ChangeReviewSummary>, String>> {
        self.list.as_ref()
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected_id.as_deref()
    }

    pub fn detail(&self) -> Option<&Result<ReviewDetail, String>> {
        self.detail.as_ref()
    }

    pub fn submit_mode(&self) -> bool {
        self.submit_mode
    }

    pub fn draft(&self) -> Option<&Result<ReviewSubmissionSnapshot, String>> {
        self.draft.as_ref()
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        if self.error.take().is_some() {
            cx.notify();
        }
    }

    fn store(&self, cx: &App) -> Option<Arc<dyn ReviewStore>> {
        cx.try_global::<AppStore>().and_then(|store| store.reviews(cx))
    }

    pub fn reload(&mut self, select_id: Option<String>, cx: &mut Context<Self>) {
        let Some(reviews) = self.store(cx) else {
            self.list = Some(Err(
                t!("errors.backend", message = "review store unavailable").to_string()
            ));
            cx.notify();
            return;
        };
        let collection = self.collection.clone();
        run_store(
            cx,
            reviews.list_reviews(collection),
            move |this, result, cx| match result {
                Ok(items) => {
                    let open_count = items.iter().filter(|item| item.status.is_open()).count();
                    this.workspace
                        .update(cx, |ws, cx| ws.set_open_review_count(open_count, cx));
                    let next_selected = select_id
                        .filter(|wanted| items.iter().any(|item| &item.id == wanted))
                        .or_else(|| {
                            this.selected_id
                                .as_ref()
                                .filter(|kept| items.iter().any(|item| &item.id == *kept))
                                .cloned()
                        })
                        .or_else(|| {
                            items
                                .iter()
                                .find(|item| item.status.is_open())
                                .or_else(|| items.first())
                                .map(|item| item.id.clone())
                        });
                    this.list = Some(Ok(items));
                    if let Some(id) = next_selected {
                        if !this.submit_mode {
                            this.select(id, cx);
                        } else {
                            this.selected_id = Some(id);
                            cx.notify();
                        }
                    } else {
                        this.selected_id = None;
                        this.detail = None;
                        cx.notify();
                    }
                }
                Err(error) => {
                    this.list = Some(Err(i18n::store_error(&error)));
                    cx.notify();
                }
            },
        );
    }

    pub fn select(&mut self, id: String, cx: &mut Context<Self>) {
        self.submit_mode = false;
        self.error = None;
        self.selected_id = Some(id.clone());
        self.detail = None;
        cx.notify();

        let Some(reviews) = self.store(cx) else {
            self.detail = Some(Err(
                t!("errors.backend", message = "review store unavailable").to_string()
            ));
            cx.notify();
            return;
        };
        let collection = self.collection.clone();
        let server_opt = self.workspace.read(cx).copy_for_review().map(|(_, server)| server);
        let call: StoreFuture<ReviewDetail> = Box::pin(async move {
            let review = reviews.get_review(collection.clone(), id).await?;
            let old_config = match review.base_config.clone() {
                Some(base) => base,
                None => match server_opt {
                    Some(server) => server
                        .tree()
                        .config(collection)
                        .await
                        .map(|at| at.config)
                        .unwrap_or_default(),
                    None => ProjectConfig::default(),
                },
            };
            Ok(ReviewDetail { review, old_config })
        });
        let expected = self.selected_id.clone();
        run_store(cx, call, move |this, result, cx| {
            if this.selected_id != expected {
                return;
            }
            this.detail = Some(result.map_err(|error| i18n::store_error(&error)));
            cx.notify();
        });
    }

    pub fn open_submit(&mut self, cx: &mut Context<Self>) {
        self.submit_mode = true;
        self.error = None;
        self.draft = None;
        cx.notify();

        let weak = cx.entity().downgrade();
        let versions = cx.try_global::<AppStore>().and_then(|store| store.versions(cx));
        self.workspace.update(cx, move |ws, cx| {
            ws.after_editors_settled(
                Box::new(move |ws, cx| {
                    let Some((copy, server)) = ws.copy_for_review() else {
                        let _ = weak.update(cx, |this, cx| {
                            this.draft = Some(Err(t!("errors.collection_not_found").to_string()));
                            cx.notify();
                        });
                        return;
                    };
                    let versions_ref = versions.clone();
                    let call = prepare_review_submission(copy, server, versions_ref);
                    cx.spawn(async move |_, cx| {
                        let outcome = call.await;
                        let _ = weak.update(cx, |this, cx| {
                            this.draft = Some(outcome.map_err(|error| i18n::store_error(&error)));
                            cx.notify();
                        });
                    })
                    .detach();
                }),
                cx,
            );
        });
    }

    pub fn cancel_submit(&mut self, cx: &mut Context<Self>) {
        self.submit_mode = false;
        self.error = None;
        if let Some(id) = self.selected_id.clone()
            && self.detail.is_none()
        {
            self.select(id, cx);
            return;
        }
        cx.notify();
    }

    pub fn submit(&mut self, title: String, description: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if title.trim().is_empty() {
            self.error = Some(t!("errors.name_required").to_string());
            cx.notify();
            return;
        }
        let Some(Ok(snapshot)) = self.draft.as_ref() else {
            return;
        };
        let Some(reviews) = self.store(cx) else {
            return;
        };
        let input = NewChangeReview {
            collection: self.collection.clone(),
            title: title.trim().to_string(),
            description: description.trim().to_string(),
            base_revision: snapshot.base_revision,
            proposed: snapshot.proposed.clone(),
            base_config: snapshot.base_config.clone(),
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        run_store(cx, reviews.submit_review(input), |this, result, cx| {
            this.busy = false;
            match result {
                Ok(created) => {
                    this.submit_mode = false;
                    this.draft = None;
                    this.reload(Some(created.id), cx);
                }
                Err(error) => {
                    this.error = Some(i18n::store_error(&error));
                    cx.notify();
                }
            }
        });
    }

    pub fn approve(&mut self, id: String, note: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(reviews) = self.store(cx) else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let collection = self.collection.clone();
        run_store(
            cx,
            reviews.approve_review(collection, id.clone(), note.trim().to_string()),
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(new_revision) => {
                        this.workspace.update(cx, |ws, cx| {
                            ws.refresh_after_review_approved(new_revision, cx);
                        });
                        this.reload(Some(id), cx);
                    }
                    Err(error) => {
                        this.error = Some(i18n::store_error(&error));
                        this.reload(Some(id), cx);
                    }
                }
            },
        );
    }

    pub fn reject(&mut self, id: String, note: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(reviews) = self.store(cx) else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let collection = self.collection.clone();
        run_store(
            cx,
            reviews.reject_review(collection, id.clone(), note.trim().to_string()),
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(_) => this.reload(Some(id), cx),
                    Err(error) => {
                        this.error = Some(i18n::store_error(&error));
                        this.reload(Some(id), cx);
                    }
                }
            },
        );
    }

    pub fn withdraw(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(reviews) = self.store(cx) else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let collection = self.collection.clone();
        run_store(
            cx,
            reviews.withdraw_review(collection, id.clone()),
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(_) => this.reload(Some(id), cx),
                    Err(error) => {
                        this.error = Some(i18n::store_error(&error));
                        this.reload(Some(id), cx);
                    }
                }
            },
        );
    }
}
