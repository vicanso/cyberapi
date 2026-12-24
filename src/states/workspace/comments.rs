//! Per-API comment counts and cache invalidation epochs (#11).

use super::WorkspaceState;
use crate::states::{AppStore, Load, run_store};
use cyberapi_core::ItemId;
use gpui_kit::Context;

impl WorkspaceState {
    /// Cached comment count for `api` in this synced server project (`0` when local or empty).
    pub fn comment_count(&self, api: &ItemId) -> u32 {
        self.comment_counts.get(api).copied().unwrap_or(0)
    }

    /// Monotonic counter bumped whenever comments should reload (tab activation or mention jump).
    pub fn comments_epoch(&self) -> u64 {
        self.comments_epoch
    }

    pub(super) fn bump_comments_epoch(&mut self) {
        self.comments_epoch = self.comments_epoch.wrapping_add(1);
    }

    /// Updates `api`'s cached comment count immediately after posting/deleting a comment.
    pub fn set_comment_count(&mut self, api: ItemId, count: u32, cx: &mut Context<Self>) {
        let next = (count > 0).then_some(count);
        let changed = match next {
            Some(c) => self.comment_counts.insert(api, c) != Some(c),
            None => self.comment_counts.remove(&api).is_some(),
        };
        if changed {
            cx.notify();
        }
    }

    /// Refreshes per-API comment counts from the server for shared projects.
    pub fn refresh_comment_counts(&mut self, cx: &mut Context<Self>) {
        if self.copy.is_none() || self.load != Load::Loaded {
            return;
        }
        let Some(comments) = cx.try_global::<AppStore>().and_then(|s| s.comments(cx)) else {
            return;
        };
        let call = comments.comment_counts(self.collection.id.clone());
        run_store(cx, call, |this, result, cx| {
            if let Ok(counts) = result {
                let next: std::collections::HashMap<ItemId, u32> = counts.into_iter().collect();
                if this.comment_counts != next {
                    this.comment_counts = next;
                    cx.notify();
                }
            }
        });
    }
}
