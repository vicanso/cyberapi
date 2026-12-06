//! G10: Live post-deployment self-check state fetched from `cyberapi-bridge`.

use super::AppStore;
use cyberapi_core::self_check::SelfCheckReport;
use cyberapi_store_bridge::run_self_check;
use gpui_kit::{AppContext as _, Context};

/// Holds the current ephemeral bridge self-check run (never persisted).
pub struct SelfCheckState {
    loading: bool,
    outcome: Option<Result<SelfCheckReport, String>>,
    generation: u64,
}

impl SelfCheckState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut state = Self {
            loading: false,
            outcome: None,
            generation: 0,
        };
        state.reload(cx);
        state
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn outcome(&self) -> Option<&Result<SelfCheckReport, String>> {
        self.outcome.as_ref()
    }

    /// Triggers an on-demand self-check request to the bridge's `/v1/self-check`.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(transport) = AppStore::global(cx).bridge_transport(cx) else {
            self.loading = false;
            self.outcome = Some(Err("not signed in to a bridge server".into()));
            cx.notify();
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let epoch = self.generation;
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { run_self_check(&*transport).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == epoch {
                    this.loading = false;
                    this.outcome = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
