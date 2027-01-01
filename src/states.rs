//! The application's state (L3 in `docs/architecture.md`): gpui entities that
//! hold what is true and decide what changes. Views read them and forward
//! intent; only these call the stores.

mod ai;
mod api;
mod api_history;
mod api_stream;
mod app;
mod comments;
mod cookies;
mod copy;
mod dashboard;
#[cfg(test)]
mod desktop_copies;
mod directory;
mod global_history;
mod load;
mod mcp_local;
mod mock;
mod monitors;
mod palette;
mod reviews;
mod run;
mod run_records;
mod self_check;
mod server;
mod sync_merge;
mod update;
mod variables;
mod workspace;
mod workspace_runtime;

pub use ai::{AiRoute, AiState, AiStreamProgress, run_ai_chat, test_local_ai_connection};
pub use api::{ApiEvent, ApiState, GrpcDefinitions, remember_typed, typed_prompts};
pub use app::{AppEvent, AppState, AppStore, Route};

/// Global custom host mappings active in this build (`SendPrefs::host_mappings`).
pub fn active_host_mappings(cx: &gpui_kit::App) -> &[cyberapi_core::host_map::HostMapping] {
    if crate::this_build::supports_host_mappings()
        && let Some(store) = cx.try_global::<AppStore>()
    {
        &store.state().read(cx).prefs().sending.host_mappings
    } else {
        &[]
    }
}
pub use comments::{UnreadMentionsState, open_mention};
pub use cookies::{CookieKey, CookiesEvent, CookiesState, cookie_key};
pub use copy::{ServerCopy, keep_due_drafts};
pub use dashboard::{DashboardEvent, DashboardState, ProjectSourceEdit};
pub use directory::{DirectoryDone, DirectoryEvent, DirectoryState};
pub use global_history::{GlobalHistoryEntry, GlobalHistoryFilter, GlobalHistoryState, LatencyFilter, StatusFilter};
pub use load::{LoadState, LoadTargetKind};
pub use mcp_local::{LocalMcpEvent, LocalMcpHandle, LocalMcpState};
pub use mock::{DEFAULT_PORT as MOCK_PORT, MockHandle, MockState};
pub use monitors::{MonitorsEvent, MonitorsState, MonitorsTab};
pub use palette::{FoundApi, PaletteState, found_in};
pub use reviews::{ReviewDetail, ReviewsState};
pub use run::{Planned, RunState, RunTarget};
pub use run_records::RunRecordsState;
pub use self_check::SelfCheckState;
pub use server::{ServerEvent, ServerState, ServerStatus, SignInFailure};
pub use sync_merge::{
    DesktopMergeContext, DraftMergeContext, MergeResolution, PreparedMerge, push_resolved_desktop_dashboard,
    push_resolved_draft_dashboard, push_resolved_for_workspace, resolve_for_desktop_dashboard,
    resolve_for_draft_dashboard, resolve_for_workspace,
};
pub use update::{Delivery, Installer, UpdateEvent, UpdateInfo, UpdatePhase, UpdateState};
pub use variables::{VariablesEvent, VariablesState};
pub use workspace::{HintTarget, MarkdownScope, ProducerSendResult, WorkspaceEvent, WorkspaceState};
pub use workspace_runtime::RuntimeVarRow;

use async_lock::Mutex;
use cyberapi_store::{StoreError, StoreFuture};
use gpui_kit::{AppContext as _, Context};
use std::sync::Arc;

/// Where loading a state's data stands. A reload keeps what is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Load {
    Loading,
    Loaded,
    Failed(StoreError),
}

/// A store call that failed, in the log with where it was made: the
/// database or the server failing as a warning; the store's own answers —
/// not found, not allowed, refused — as what the reader was told.
fn log_failure(error: &StoreError, at: &'static std::panic::Location<'static>) {
    match error {
        StoreError::Backend { .. } => tracing::warn!(%error, %at, "a store call failed"),
        _ => tracing::info!(%error, %at, "a store call was refused"),
    }
}

/// Runs a store call off the main thread and hands its result back to the
/// entity that asked, if it still exists. A failure is logged too.
#[track_caller]
pub(crate) fn run_store<T, R>(
    cx: &mut Context<T>,
    call: StoreFuture<R>,
    done: impl FnOnce(&mut T, Result<R, StoreError>, &mut Context<T>) + 'static,
) where
    T: 'static,
    R: Send + 'static,
{
    let at = std::panic::Location::caller();
    cx.spawn(async move |this, cx| {
        let result = cx.background_spawn(call).await;
        if let Err(error) = &result {
            log_failure(error, at);
        }
        // The entity is gone when its view closed meanwhile: nothing to tell.
        let _ = this.update(cx, |this, cx| done(this, result, cx));
    })
    .detach();
}

/// Like [`run_store`], but one call at a time through `gate`, in the order
/// they were made, each applied before the next starts.
///
/// For changes whose answers are absolute ("this folder's children are now
/// …"): applied out of order — two requests racing over HTTP — they would
/// leave the copy disagreeing with the store. The gate is fair, so the order
/// of the calls is the order of the changes.
#[track_caller]
pub(crate) fn run_serial<T, R>(
    cx: &mut Context<T>,
    gate: &Arc<Mutex<()>>,
    call: StoreFuture<R>,
    done: impl FnOnce(&mut T, Result<R, StoreError>, &mut Context<T>) + 'static,
) where
    T: 'static,
    R: Send + 'static,
{
    let at = std::panic::Location::caller();
    let gate = gate.clone();
    let turn = gate.lock_arc();
    cx.spawn(async move |this, cx| {
        let _turn = turn.await;
        let result = cx.background_spawn(call).await;
        if let Err(error) = &result {
            log_failure(error, at);
        }
        let _ = this.update(cx, |this, cx| done(this, result, cx));
    })
    .detach();
}
