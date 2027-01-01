//! Step 8: workspace helpers for lightweight change reviews on server copies.

use super::{ReviewWaitCallback, WorkspaceState};
use crate::states::copy::ServerCopy;
use crate::states::{AppStore, Load, run_store};
use cyberapi_store::Storage;
use gpui_kit::{App, Context};

impl WorkspaceState {
    /// How many change reviews are currently open on this server project.
    pub fn open_review_count(&self) -> usize {
        self.open_review_count
    }

    /// Whether change reviews are available for this project (a server project with a reachable review store).
    pub fn supports_reviews(&self, cx: &App) -> bool {
        self.copy.is_some()
            && cx
                .try_global::<AppStore>()
                .is_some_and(|store| store.reviews(cx).is_some())
    }

    /// Whether direct sync is blocked for this reader because the project requires manager review for editors.
    pub fn requires_review_for_sync(&self) -> bool {
        self.copy.is_some() && !self.collection.role.can_manage() && self.data.settings.require_review_for_editors
    }

    /// Updates the cached open review count when callers reload the review list.
    pub fn set_open_review_count(&mut self, count: usize, cx: &mut Context<Self>) {
        if self.open_review_count != count {
            self.open_review_count = count;
            cx.notify();
        }
    }

    /// Refreshes the open change-review badge count from the server for shared projects.
    pub fn refresh_open_review_count(&mut self, cx: &mut Context<Self>) {
        if self.copy.is_none() || self.load != Load::Loaded {
            return;
        }
        let Some(reviews) = cx.try_global::<AppStore>().and_then(|store| store.reviews(cx)) else {
            return;
        };
        let collection = self.collection.id.clone();
        run_store(cx, reviews.list_reviews(collection), |this, result, cx| {
            if let Ok(list) = result {
                let open_count = list.iter().filter(|review| review.status.is_open()).count();
                this.set_open_review_count(open_count, cx);
            }
        });
    }

    pub(crate) fn copy_for_review(&self) -> Option<(ServerCopy, Storage)> {
        self.copy.as_ref().map(|copy| (copy.copy.clone(), copy.server.clone()))
    }

    /// Flushes any open request editors and invokes `done` once all local writes settle on `ServerCopy`.
    pub(crate) fn after_editors_settled(&mut self, done: ReviewWaitCallback, cx: &mut Context<Self>) {
        self.flush_editors(cx);
        if self.copy.as_ref().is_none_or(|copy| copy.copy.settled()) {
            done(self, cx);
        } else {
            self.review_wait.push(done);
        }
    }

    /// Pulls server changes cleanly after a manager approves a review, or flags `behind` when local edits exist.
    pub(crate) fn refresh_after_review_approved(&mut self, new_revision: u64, cx: &mut Context<Self>) {
        self.refresh_open_review_count(cx);
        if !self.keeps_changes(cx) {
            self.pull(cx);
            return;
        }
        if let Some(copy) = self.copy.as_mut() {
            copy.behind = copy.copy.base_revision() != Some(new_revision);
        }
        cx.notify();
    }
}
