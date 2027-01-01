//! Item-level 3-way conflict resolution and retry-safe push for server copies
//! (`docs/server-sync.md` §3.3, §3.4).

use super::copy::{self, ServerCopy};
use crate::drafts_local::{self, Draft};
use crate::local_items;
use cyberapi_core::local_only::LocalItems;
use cyberapi_core::model::{ApiSetting, Collection, Folder};
use cyberapi_core::sync::{CopyBinding, ProjectChanges, ProjectConfig, ProjectOp, ProjectOutline, apply_changes};
use cyberapi_core::{
    merge::{AutoMergeSummary, MergeOutcome, merge_configs, merge_configs_with_partial_base},
    {AccountId, CollectionId, ItemId},
};
use cyberapi_store::{ServerCopyStore, Storage, StoreError, StoreFuture, VersionStore};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const MAX_AUTO_RETRIES: usize = 3;

/// Interactive conflict state handed to `open_merge_conflict_dialog`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedMerge {
    pub collection: Collection,
    pub outcome: MergeOutcome,
    pub mine_folders: Vec<Folder>,
    pub theirs: ProjectConfig,
    pub theirs_rev: u64,
    pub local_count: usize,
}

/// Resolved merge pushed cleanly with 0 conflicts.
pub struct AutoMergeDone {
    pub summary: AutoMergeSummary,
    pub held: Option<ProjectConfig>,
    pub binding: Option<CopyBinding>,
}

/// Outcome of resolving or pushing a 3-way merge against the server.
pub enum MergeResolution {
    AutoMerged(Box<AutoMergeDone>),
    Conflict(Box<PreparedMerge>),
}

/// Context needed to sync a desktop server copy from `DashboardState`.
#[derive(Clone)]
pub struct DesktopMergeContext {
    pub local: Storage,
    pub server: Storage,
    pub copies: Arc<dyn ServerCopyStore>,
    pub versions: Option<Arc<dyn VersionStore>>,
    pub account: AccountId,
    pub scope: String,
}

/// Context needed to sync a browser draft from `DashboardState`.
#[derive(Clone)]
pub struct DraftMergeContext {
    pub server: Storage,
    pub versions: Option<Arc<dyn VersionStore>>,
    pub scope: String,
}

/// Snapshot materialized from a working copy (desktop or web) for submitting a change review (Step 8).
pub struct ReviewSubmissionSnapshot {
    pub base_revision: u64,
    pub proposed: ProjectConfig,
    pub base_config: Option<ProjectConfig>,
    pub live_server_config: ProjectConfig,
    pub local_only_count: usize,
}

/// Materializes a syncable proposed [`ProjectConfig`] and optional baseline for a change review,
/// hydrating browser outline drafts before excluding `LocalItems`.
pub fn prepare_review_submission(
    copy: ServerCopy,
    server: Storage,
    versions: Option<Arc<dyn VersionStore>>,
) -> StoreFuture<ReviewSubmissionSnapshot> {
    Box::pin(async move {
        let inputs = build_workspace_inputs(&copy, &server, versions.as_ref()).await?;
        let base_revision = copy.base_revision().unwrap_or(inputs.theirs_rev);
        let base_config = if inputs.theirs_rev == base_revision {
            Some(inputs.theirs.clone())
        } else if inputs.unhydrated_base_apis.is_empty() {
            inputs.base
        } else {
            None
        };
        Ok(ReviewSubmissionSnapshot {
            base_revision,
            proposed: inputs.mine_syncable,
            base_config,
            live_server_config: inputs.theirs,
            local_only_count: inputs.local_count,
        })
    })
}

struct PendingPush {
    summary: AutoMergeSummary,
    merged: ProjectConfig,
    prev_theirs: ProjectConfig,
    theirs_rev: u64,
    local_count: usize,
}

enum PushLoopResult {
    Written { config: Box<ProjectConfig>, revision: u64 },
    Conflict(Box<PreparedMerge>),
}

struct MergeInputs {
    base: Option<ProjectConfig>,
    mine_syncable: ProjectConfig,
    theirs: ProjectConfig,
    theirs_rev: u64,
    unhydrated_base_apis: HashSet<ItemId>,
    local_count: usize,
}

struct PageHydrationArgs<'a> {
    id: &'a CollectionId,
    base_rev: Option<u64>,
    raw_working: ProjectConfig,
    changes: ProjectChanges,
    base_outline: Option<ProjectOutline>,
    base_apis: HashMap<ItemId, ApiSetting>,
    body_ids: HashSet<ItemId>,
    is_legacy: bool,
    local_items: &'a LocalItems,
    theirs: &'a ProjectConfig,
    versions: Option<&'a Arc<dyn VersionStore>>,
}

/// Resolves a workspace `PushPlan` conflict using 3-way merge.
/// Auto-merges and pushes with `Some(theirs_rev)` when 0 conflicts remain.
pub fn resolve_for_workspace(
    copy: ServerCopy,
    server: Storage,
    versions: Option<Arc<dyn VersionStore>>,
    collection: Collection,
) -> StoreFuture<MergeResolution> {
    Box::pin(async move {
        let inputs = build_workspace_inputs(&copy, &server, versions.as_ref()).await?;
        let outcome = merge_configs_with_partial_base(
            inputs.base.as_ref(),
            &inputs.mine_syncable,
            &inputs.theirs,
            &inputs.unhydrated_base_apis,
        );
        if !outcome.conflicts.is_empty() {
            return Ok(MergeResolution::Conflict(Box::new(PreparedMerge {
                collection,
                outcome,
                mine_folders: inputs.mine_syncable.folders,
                theirs: inputs.theirs,
                theirs_rev: inputs.theirs_rev,
                local_count: inputs.local_count,
            })));
        }
        let pending = PendingPush {
            summary: outcome.auto_summary,
            merged: outcome.merged,
            prev_theirs: inputs.theirs,
            theirs_rev: inputs.theirs_rev,
            local_count: inputs.local_count,
        };
        finish_workspace_push(&copy, &server, collection, pending).await
    })
}

/// Pushes a user-resolved workspace merge configuration against `Some(theirs_rev)`.
/// Re-enters 3-way merge if the server moved again meanwhile.
pub fn push_resolved_for_workspace(
    copy: ServerCopy,
    server: Storage,
    collection: Collection,
    resolved: ProjectConfig,
    prev_theirs: ProjectConfig,
    theirs_rev: u64,
    local_count: usize,
) -> StoreFuture<MergeResolution> {
    Box::pin(async move {
        let pending = PendingPush {
            summary: AutoMergeSummary::default(),
            merged: copy.local_items().syncable(&resolved),
            prev_theirs,
            theirs_rev,
            local_count,
        };
        finish_workspace_push(&copy, &server, collection, pending).await
    })
}

/// Resolves a dashboard desktop copy sync conflict via 3-way merge.
pub fn resolve_for_desktop_dashboard(
    ctx: DesktopMergeContext,
    collection: Collection,
    base_rev: Option<u64>,
) -> StoreFuture<MergeResolution> {
    Box::pin(async move {
        let id = collection.id.clone();
        let raw_mine = ctx.local.tree().config(id.clone()).await?.config;
        let own = local_items::get(&ctx.scope, &id);
        let mine_syncable = own.syncable(&raw_mine);
        let local_count = count_local(&raw_mine, &mine_syncable);

        let remote = ctx.server.tree().config(id.clone()).await?;
        let stored_base = match ctx.copies.base_config(id.clone()).await? {
            Some(base) => Some(base),
            None => load_version_config(ctx.versions.as_ref(), &id, base_rev).await,
        };
        let outcome = merge_configs(stored_base.as_ref(), &mine_syncable, &remote.config);
        if !outcome.conflicts.is_empty() {
            return Ok(MergeResolution::Conflict(Box::new(PreparedMerge {
                collection,
                outcome,
                mine_folders: mine_syncable.folders,
                theirs: remote.config,
                theirs_rev: remote.revision,
                local_count,
            })));
        }
        let pending = PendingPush {
            summary: outcome.auto_summary,
            merged: outcome.merged,
            prev_theirs: remote.config,
            theirs_rev: remote.revision,
            local_count,
        };
        finish_desktop_dashboard_push(&ctx, collection, pending).await
    })
}

/// Pushes a user-resolved dashboard desktop merge against `Some(theirs_rev)`.
pub fn push_resolved_desktop_dashboard(
    ctx: DesktopMergeContext,
    collection: Collection,
    resolved: ProjectConfig,
    prev_theirs: ProjectConfig,
    theirs_rev: u64,
    local_count: usize,
) -> StoreFuture<MergeResolution> {
    Box::pin(async move {
        let own = local_items::get(&ctx.scope, &collection.id);
        let pending = PendingPush {
            summary: AutoMergeSummary::default(),
            merged: own.syncable(&resolved),
            prev_theirs,
            theirs_rev,
            local_count,
        };
        finish_desktop_dashboard_push(&ctx, collection, pending).await
    })
}

/// Resolves a dashboard browser draft sync conflict via 3-way merge.
pub fn resolve_for_draft_dashboard(
    ctx: DraftMergeContext,
    collection: Collection,
    draft: Draft,
) -> StoreFuture<MergeResolution> {
    Box::pin(async move {
        let id = collection.id.clone();
        let remote = ctx.server.tree().config(id.clone()).await?;
        let own = local_items::get(&ctx.scope, &id);
        let (base_opt, mine_syncable, unhydrated, local_count) =
            hydrate_draft_inputs(&id, &draft, &own, &remote.config, ctx.versions.as_ref()).await?;
        let outcome = merge_configs_with_partial_base(base_opt.as_ref(), &mine_syncable, &remote.config, &unhydrated);
        if !outcome.conflicts.is_empty() {
            return Ok(MergeResolution::Conflict(Box::new(PreparedMerge {
                collection,
                outcome,
                mine_folders: mine_syncable.folders,
                theirs: remote.config,
                theirs_rev: remote.revision,
                local_count,
            })));
        }
        let pending = PendingPush {
            summary: outcome.auto_summary,
            merged: outcome.merged,
            prev_theirs: remote.config,
            theirs_rev: remote.revision,
            local_count,
        };
        finish_draft_dashboard_push(&ctx, collection, Some(&draft), pending).await
    })
}

/// Pushes a user-resolved dashboard draft merge against `Some(theirs_rev)`.
pub fn push_resolved_draft_dashboard(
    ctx: DraftMergeContext,
    collection: Collection,
    resolved: ProjectConfig,
    prev_theirs: ProjectConfig,
    theirs_rev: u64,
    local_count: usize,
) -> StoreFuture<MergeResolution> {
    Box::pin(async move {
        let own = local_items::get(&ctx.scope, &collection.id);
        let pending = PendingPush {
            summary: AutoMergeSummary::default(),
            merged: own.syncable(&resolved),
            prev_theirs,
            theirs_rev,
            local_count,
        };
        finish_draft_dashboard_push(&ctx, collection, None, pending).await
    })
}

async fn finish_workspace_push(
    copy: &ServerCopy,
    server: &Storage,
    collection: Collection,
    pending: PendingPush,
) -> Result<MergeResolution, StoreError> {
    let summary = pending.summary;
    match push_loop(server, &collection, pending).await? {
        PushLoopResult::Written { config, revision } => {
            let held = copy.apply_merged(collection, *config, revision).await?;
            let _ = copy.keep_waiting(server).await;
            Ok(MergeResolution::AutoMerged(Box::new(AutoMergeDone {
                summary,
                held: Some(held),
                binding: copy.binding_after_merge(revision),
            })))
        }
        PushLoopResult::Conflict(prepared) => Ok(MergeResolution::Conflict(prepared)),
    }
}

async fn finish_desktop_dashboard_push(
    ctx: &DesktopMergeContext,
    collection: Collection,
    pending: PendingPush,
) -> Result<MergeResolution, StoreError> {
    let summary = pending.summary;
    match push_loop(&ctx.server, &collection, pending).await? {
        PushLoopResult::Written { config, revision } => {
            let id = collection.id.clone();
            let mut own = local_items::get(&ctx.scope, &id);
            let updated_collection = Collection {
                name: config.name.clone(),
                description: config.description.clone(),
                ..collection
            };
            let restored = own.restore((*config).clone());
            ctx.copies.keep_copy(updated_collection, restored).await?;
            let held = ctx.local.tree().config(id.clone()).await?.config;
            own.keep(&held);
            own.level_with(&own.syncable(&held));
            local_items::set(&ctx.scope, &id, &own);
            let binding = CopyBinding {
                collection: id.clone(),
                account: ctx.account.clone(),
                base: Some(revision),
                unsynced: false,
            };
            ctx.copies.bind(binding.clone()).await?;
            ctx.copies.set_base_config(id, Some(*config)).await?;
            Ok(MergeResolution::AutoMerged(Box::new(AutoMergeDone {
                summary,
                held: Some(held),
                binding: Some(binding),
            })))
        }
        PushLoopResult::Conflict(prepared) => Ok(MergeResolution::Conflict(prepared)),
    }
}

async fn finish_draft_dashboard_push(
    ctx: &DraftMergeContext,
    collection: Collection,
    expected_draft: Option<&Draft>,
    pending: PendingPush,
) -> Result<MergeResolution, StoreError> {
    let summary = pending.summary;
    match push_loop(&ctx.server, &collection, pending).await? {
        PushLoopResult::Written { config, .. } => {
            let id = &collection.id;
            let mut own = local_items::get(&ctx.scope, id);
            own.level_with(&config);
            local_items::set(&ctx.scope, id, &own);
            if expected_draft.is_none_or(|expected| drafts_local::get(&ctx.scope, id).as_ref() == Some(expected)) {
                drafts_local::remove(&ctx.scope, id);
            }
            Ok(MergeResolution::AutoMerged(Box::new(AutoMergeDone {
                summary,
                held: None,
                binding: None,
            })))
        }
        PushLoopResult::Conflict(prepared) => Ok(MergeResolution::Conflict(prepared)),
    }
}

async fn push_loop(
    server: &Storage,
    collection: &Collection,
    pending: PendingPush,
) -> Result<PushLoopResult, StoreError> {
    let mut candidate = pending.merged;
    let mut prev_theirs = pending.prev_theirs;
    let mut theirs_rev = pending.theirs_rev;
    let local_count = pending.local_count;
    for _ in 0..MAX_AUTO_RETRIES {
        match server
            .tree()
            .replace(collection.id.clone(), candidate.clone(), Some(theirs_rev))
            .await
        {
            Ok(revision) => {
                return Ok(PushLoopResult::Written {
                    config: Box::new(candidate),
                    revision,
                });
            }
            Err(StoreError::Stale { .. }) => {
                let remote = server.tree().config(collection.id.clone()).await?;
                let outcome = merge_configs(Some(&prev_theirs), &candidate, &remote.config);
                if !outcome.conflicts.is_empty() {
                    return Ok(PushLoopResult::Conflict(Box::new(PreparedMerge {
                        collection: collection.clone(),
                        outcome,
                        mine_folders: candidate.folders,
                        theirs: remote.config,
                        theirs_rev: remote.revision,
                        local_count,
                    })));
                }
                candidate = outcome.merged;
                prev_theirs = remote.config;
                theirs_rev = remote.revision;
            }
            Err(error) => return Err(error),
        }
    }
    Err(StoreError::Stale {
        base: theirs_rev,
        revision: theirs_rev,
    })
}

async fn build_workspace_inputs(
    copy: &ServerCopy,
    server: &Storage,
    versions: Option<&Arc<dyn VersionStore>>,
) -> Result<MergeInputs, StoreError> {
    let id = copy.collection_id().clone();
    let base_rev = copy.base_revision();
    let local_items = copy.local_items();
    let remote = server.tree().config(id.clone()).await?;

    if !copy.is_page() {
        let local = copy
            .local_storage()
            .ok_or_else(|| StoreError::backend("missing desktop copy storage"))?;
        let raw_mine = local.tree().config(id.clone()).await?.config;
        let mine_syncable = local_items.syncable(&raw_mine);
        let local_count = count_local(&raw_mine, &mine_syncable);
        let stored_base = match copy.copy_store() {
            Some(copies) => match copies.base_config(id.clone()).await? {
                Some(base) => Some(base),
                None => load_version_config(versions, &id, base_rev).await,
            },
            None => load_version_config(versions, &id, base_rev).await,
        };
        return Ok(MergeInputs {
            base: stored_base,
            mine_syncable,
            theirs: remote.config,
            theirs_rev: remote.revision,
            unhydrated_base_apis: HashSet::new(),
            local_count,
        });
    }

    let raw_working = copy.held_config()?;
    let (base, mine_syncable, unhydrated_base_apis, local_count) = hydrate_page_inputs(PageHydrationArgs {
        id: &id,
        base_rev,
        raw_working,
        changes: copy.changes(),
        base_outline: copy.base_outline(),
        base_apis: copy.base_apis(),
        body_ids: copy.body_ids(),
        is_legacy: copy.is_legacy(),
        local_items: &local_items,
        theirs: &remote.config,
        versions,
    })
    .await;

    Ok(MergeInputs {
        base,
        mine_syncable,
        theirs: remote.config,
        theirs_rev: remote.revision,
        unhydrated_base_apis,
        local_count,
    })
}

async fn hydrate_page_inputs(
    args: PageHydrationArgs<'_>,
) -> (Option<ProjectConfig>, ProjectConfig, HashSet<ItemId>, usize) {
    let mut mine_syncable = args.local_items.syncable(&args.raw_working);
    let local_count = count_local(&args.raw_working, &mine_syncable);
    let stored_base = load_version_config(args.versions, args.id, args.base_rev).await;

    if args.is_legacy {
        return (stored_base, mine_syncable, HashSet::new(), local_count);
    }

    if let Some(ref base_cfg) = stored_base {
        let members = args.local_items.members(&args.raw_working.folders);
        let syncable_ops = copy::filter_changes(&args.changes, &members);
        let mut reconstructed = base_cfg.clone();
        if apply_changes(&mut reconstructed, &syncable_ops).is_ok() {
            let reconstructed = args.local_items.syncable(&reconstructed);
            if same_item_ids(&reconstructed, &mine_syncable) {
                return (stored_base, reconstructed, HashSet::new(), local_count);
            }
        }
    }

    let base_from_versions = stored_base.is_some();
    let mut base_opt = stored_base.or_else(|| args.base_outline.map(|o| o.config(args.id)));
    let unhydrated = hydrate_stubs(
        &mut base_opt,
        &mut mine_syncable,
        args.theirs,
        &args.base_apis,
        &args.body_ids,
        base_from_versions,
    );
    (base_opt, mine_syncable, unhydrated, local_count)
}

async fn hydrate_draft_inputs(
    id: &CollectionId,
    draft: &Draft,
    own: &LocalItems,
    theirs: &ProjectConfig,
    versions: Option<&Arc<dyn VersionStore>>,
) -> Result<(Option<ProjectConfig>, ProjectConfig, HashSet<ItemId>, usize), StoreError> {
    let stored_base = load_version_config(versions, id, draft.base).await;
    if let Some(whole) = &draft.config {
        let mine_syncable = own.syncable(whole);
        let local_count = count_local(whole, &mine_syncable);
        return Ok((stored_base, mine_syncable, HashSet::new(), local_count));
    }

    let body_ids = ops_body_ids(&draft.changes);
    let raw_working = match (&draft.outline, &stored_base) {
        (Some(outline), _) => {
            let mut cfg = outline.config(id);
            let _ = apply_changes(&mut cfg, &draft.changes);
            cfg
        }
        (None, Some(base_cfg)) => {
            let mut cfg = base_cfg.clone();
            let _ = apply_changes(&mut cfg, &draft.changes);
            cfg
        }
        (None, None) => {
            let mut cfg = theirs.clone();
            let _ = apply_changes(&mut cfg, &draft.changes);
            return Ok((None, own.syncable(&cfg), HashSet::new(), 0));
        }
    };

    let mut base_apis = HashMap::new();
    for api in &draft.base_apis {
        base_apis.insert(api.id.clone(), api.clone());
    }
    let mut mine_syncable = own.syncable(&raw_working);
    let local_count = count_local(&raw_working, &mine_syncable);
    let base_from_versions = stored_base.is_some();
    let mut base_opt = stored_base.or_else(|| draft.outline.as_ref().map(|o| o.config(id)));
    let unhydrated = hydrate_stubs(
        &mut base_opt,
        &mut mine_syncable,
        theirs,
        &base_apis,
        &body_ids,
        base_from_versions,
    );
    Ok((base_opt, mine_syncable, unhydrated, local_count))
}

fn hydrate_stubs(
    base_opt: &mut Option<ProjectConfig>,
    mine: &mut ProjectConfig,
    theirs: &ProjectConfig,
    base_apis: &HashMap<ItemId, ApiSetting>,
    body_ids: &HashSet<ItemId>,
    base_from_versions: bool,
) -> HashSet<ItemId> {
    let theirs_map: HashMap<&ItemId, &ApiSetting> = theirs.apis.iter().map(|api| (&api.id, api)).collect();
    let mut base_map: HashMap<ItemId, usize> = base_opt
        .as_ref()
        .map(|cfg| {
            cfg.apis
                .iter()
                .enumerate()
                .map(|(idx, api)| (api.id.clone(), idx))
                .collect()
        })
        .unwrap_or_default();
    let mut unhydrated = HashSet::new();

    for mine_api in &mut mine.apis {
        let base_idx = base_map.remove(&mine_api.id);
        if !body_ids.contains(&mine_api.id) {
            if base_from_versions
                && let Some(idx) = base_idx
                && let Some(base_cfg) = base_opt.as_ref()
            {
                mine_api.request = base_cfg.apis[idx].request.clone();
            } else if let Some(their_api) = theirs_map.get(&mine_api.id) {
                mine_api.request = their_api.request.clone();
                if let Some(idx) = base_idx
                    && let Some(base_cfg) = base_opt.as_mut()
                {
                    base_cfg.apis[idx].request = their_api.request.clone();
                }
            }
            continue;
        }
        if base_from_versions {
            continue;
        }
        if let Some(idx) = base_idx
            && let Some(base_cfg) = base_opt.as_mut()
        {
            if let Some(cached) = base_apis.get(&mine_api.id) {
                base_cfg.apis[idx].request = cached.request.clone();
                base_cfg.apis[idx].updated_at = cached.updated_at;
            } else {
                unhydrated.insert(mine_api.id.clone());
            }
        }
    }
    if !base_from_versions && let Some(base_cfg) = base_opt.as_mut() {
        for base_api in &mut base_cfg.apis {
            if !base_map.contains_key(&base_api.id) {
                continue;
            }
            let Some(their_api) = theirs_map.get(&base_api.id) else {
                continue;
            };
            if let Some(cached) = base_apis.get(&base_api.id) {
                base_api.request = cached.request.clone();
                base_api.updated_at = cached.updated_at;
            } else if base_api.updated_at == their_api.updated_at {
                base_api.request = their_api.request.clone();
            }
        }
    }
    unhydrated
}

fn ops_body_ids(changes: &ProjectChanges) -> HashSet<ItemId> {
    let mut ids = HashSet::new();
    for op in &changes.ops {
        match op {
            ProjectOp::SaveRequest { api, .. } => {
                ids.insert(api.clone());
            }
            ProjectOp::CreateApi { api, .. } => {
                ids.insert(api.id.clone());
            }
            ProjectOp::Import { apis, .. } => ids.extend(apis.iter().map(|api| api.id.clone())),
            _ => {}
        }
    }
    ids
}

async fn load_version_config(
    versions: Option<&Arc<dyn VersionStore>>,
    id: &CollectionId,
    base_rev: Option<u64>,
) -> Option<ProjectConfig> {
    let rev = base_rev?;
    let store = versions?;
    let history = store.versions(id.clone()).await.ok()?;
    let version = history.into_iter().find(|v| v.revision == rev)?;
    store.version(id.clone(), version.id).await.ok()
}

fn count_local(raw: &ProjectConfig, syncable: &ProjectConfig) -> usize {
    raw.folders.len().saturating_sub(syncable.folders.len()) + raw.apis.len().saturating_sub(syncable.apis.len())
}

fn same_item_ids(a: &ProjectConfig, b: &ProjectConfig) -> bool {
    let mut af: Vec<&ItemId> = a.folders.iter().map(|f| &f.id).collect();
    let mut bf: Vec<&ItemId> = b.folders.iter().map(|f| &f.id).collect();
    af.sort();
    bf.sort();
    if af != bf {
        return false;
    }
    let mut aa: Vec<&ItemId> = a.apis.iter().map(|api| &api.id).collect();
    let mut ba: Vec<&ItemId> = b.apis.iter().map(|api| &api.id).collect();
    aa.sort();
    ba.sort();
    aa == ba
}
