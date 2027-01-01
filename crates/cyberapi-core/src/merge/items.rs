use super::vars::merge_folder_settings;
use super::{
    ApiConflict, ApiSnapshot, ConflictKind, FolderConflict, FolderSnapshot, ItemConflictReason, MergeConflict,
    OrderMap, merge_id_set, merge_order, merge_scalar,
};
use crate::ItemId;
use crate::model::{ApiSetting, ApiStatus, Folder, HttpRequest, normalize_tags};
use crate::sync::ProjectConfig;
use std::collections::{HashMap, HashSet};

enum Step<T> {
    Auto(T),
    Conflict(MergeConflict),
    Drop,
}

impl<T> Step<T> {
    fn push_into(self, auto: &mut Vec<T>, conflicts: &mut Vec<MergeConflict>) {
        match self {
            Self::Auto(v) => auto.push(v),
            Self::Conflict(c) => conflicts.push(c),
            Self::Drop => {}
        }
    }
}

pub(super) struct Sides<'a> {
    pub(super) base: Option<&'a ProjectConfig>,
    pub(super) mine: &'a ProjectConfig,
    pub(super) theirs: &'a ProjectConfig,
    pub(super) bp: HashMap<ItemId, Option<ItemId>>,
    pub(super) mp: HashMap<ItemId, Option<ItemId>>,
    pub(super) tp: HashMap<ItemId, Option<ItemId>>,
}

struct ItemContext {
    bp: Option<Option<ItemId>>,
    mp: Option<ItemId>,
    tp: Option<ItemId>,
}

pub(super) fn parents_of(config: &ProjectConfig) -> HashMap<ItemId, Option<ItemId>> {
    let mut map = HashMap::new();
    for folder in &config.folders {
        map.entry(folder.id.clone()).or_insert(None);
        for child in &folder.children {
            map.insert(child.clone(), Some(folder.id.clone()));
        }
    }
    for api in &config.apis {
        map.entry(api.id.clone()).or_insert(None);
    }
    map
}

pub(super) fn collect_orders(config: &ProjectConfig) -> OrderMap {
    let mut orders: OrderMap = config
        .folders
        .iter()
        .map(|folder| (Some(folder.id.clone()), folder.children.clone()))
        .collect();
    orders.insert(None, config.top_order.clone());
    orders
}

pub(super) fn merge_items(
    base: Option<&ProjectConfig>,
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
    unhydrated_base_apis: &HashSet<ItemId>,
) -> (Vec<FolderSnapshot>, Vec<ApiSnapshot>, Vec<MergeConflict>) {
    let sides = Sides {
        base,
        mine,
        theirs,
        bp: base.map(parents_of).unwrap_or_default(),
        mp: parents_of(mine),
        tp: parents_of(theirs),
    };
    let (auto_apis, api_conflicts) = merge_apis(&sides, unhydrated_base_apis);
    let (mut auto_folders, mut folder_conflicts) = merge_folders(&sides, &auto_apis, &api_conflicts);
    split_cycle_folders(&sides, &mut auto_folders, &mut folder_conflicts);
    folder_conflicts.extend(api_conflicts);
    (auto_folders, auto_apis, folder_conflicts)
}

fn split_cycle_folders(
    sides: &Sides<'_>,
    auto_folders: &mut Vec<FolderSnapshot>,
    folder_conflicts: &mut Vec<MergeConflict>,
) {
    let cycle_ids = detect_folder_cycles(auto_folders, folder_conflicts);
    if cycle_ids.is_empty() {
        return;
    }
    let mut moved_into_cycle = Vec::new();
    auto_folders.retain(|snap| {
        if cycle_ids.contains(&snap.folder.id) {
            moved_into_cycle.push(snap.clone());
            false
        } else {
            true
        }
    });
    for snap in moved_into_cycle {
        let id = snap.folder.id.clone();
        let snap_for = |cfg: Option<&ProjectConfig>, parents: &HashMap<ItemId, Option<ItemId>>| {
            cfg.and_then(|c| c.folders.iter().find(|f| f.id == id))
                .map(|folder| FolderSnapshot {
                    folder: folder.clone(),
                    parent: parents.get(&id).cloned().flatten(),
                })
        };
        folder_conflicts.push(MergeConflict::new(
            ConflictKind::Folder(Box::new(FolderConflict {
                id: id.clone(),
                name: snap.folder.name.clone(),
                base: snap_for(sides.base, &sides.bp),
                mine: snap_for(Some(sides.mine), &sides.mp),
                theirs: snap_for(Some(sides.theirs), &sides.tp),
                auto_name: Some(snap.folder.name),
                auto_settings: Some(snap.folder.settings),
                auto_parent: None,
                reasons: vec![ItemConflictReason::Cycle],
            })),
            vec![ItemConflictReason::Cycle],
        ));
    }
}

fn merge_apis(sides: &Sides<'_>, unhydrated_base_apis: &HashSet<ItemId>) -> (Vec<ApiSnapshot>, Vec<MergeConflict>) {
    let b_map: HashMap<&ItemId, &ApiSetting> = sides
        .base
        .into_iter()
        .flat_map(|b| b.apis.iter().map(|a| (&a.id, a)))
        .collect();
    let m_map: HashMap<&ItemId, &ApiSetting> = sides.mine.apis.iter().map(|a| (&a.id, a)).collect();
    let t_map: HashMap<&ItemId, &ApiSetting> = sides.theirs.apis.iter().map(|a| (&a.id, a)).collect();

    let mut seen = HashSet::new();
    let mut auto = Vec::new();
    let mut conflicts = Vec::new();
    for api in sides
        .mine
        .apis
        .iter()
        .chain(&sides.theirs.apis)
        .chain(sides.base.into_iter().flat_map(|b| b.apis.iter()))
    {
        if !seen.insert(api.id.clone()) {
            continue;
        }
        let id = &api.id;
        let b = b_map.get(id).copied();
        let ctx = ItemContext {
            bp: b.map(|_| sides.bp.get(id).cloned().flatten()),
            mp: sides.mp.get(id).cloned().flatten(),
            tp: sides.tp.get(id).cloned().flatten(),
        };
        let unhydrated = unhydrated_base_apis.contains(id);
        let step = match (m_map.get(id).copied(), t_map.get(id).copied()) {
            (Some(ma), Some(ta)) => merge_both_api(b, ma, ta, &ctx, unhydrated),
            (Some(ma), None) => push_deleted_api(b, Some(ma), None, &ctx, unhydrated),
            (None, Some(ta)) => push_deleted_api(b, None, Some(ta), &ctx, false),
            (None, None) => Step::Drop,
        };
        step.push_into(&mut auto, &mut conflicts);
    }
    (auto, conflicts)
}

fn core_request(req: &HttpRequest) -> HttpRequest {
    HttpRequest {
        status: ApiStatus::None,
        tags: Vec::new(),
        ..req.clone()
    }
}

fn merge_both_api(
    b: Option<&ApiSetting>,
    ma: &ApiSetting,
    ta: &ApiSetting,
    ctx: &ItemContext,
    unhydrated_body: bool,
) -> Step<ApiSnapshot> {
    let name = merge_scalar(b.map(|a| &a.name), &ma.name, &ta.name);
    let category = merge_scalar(b.map(|a| &a.category), &ma.category, &ta.category);
    let base_core = if unhydrated_body {
        None
    } else {
        b.map(|a| core_request(&a.request))
    };
    let core_req = merge_scalar(
        base_core.as_ref(),
        &core_request(&ma.request),
        &core_request(&ta.request),
    );
    let status = merge_scalar(b.map(|a| &a.request.status), &ma.request.status, &ta.request.status);
    let tags = normalize_tags(merge_id_set(
        b.map(|a| a.request.tags.as_slice()),
        &ma.request.tags,
        &ta.request.tags,
    ));
    let request = core_req.zip(status).map(|(mut req, status)| {
        req.status = status;
        req.tags = tags;
        req
    });
    let parent = merge_scalar(ctx.bp.as_ref(), &ctx.mp, &ctx.tp);
    if let (Some(name), Some(category), Some(request), Some(parent)) =
        (name.clone(), category, request.clone(), parent.clone())
    {
        let updated_at = if request == ma.request && ta.request != ma.request {
            ma.updated_at
        } else {
            ta.updated_at
        };
        return Step::Auto(ApiSnapshot {
            api: ApiSetting {
                name,
                category,
                request,
                updated_at,
                ..ta.clone()
            },
            parent,
        });
    }
    let mut reasons = Vec::new();
    if name.is_none() {
        reasons.push(ItemConflictReason::Renamed);
    }
    if parent.is_none() {
        reasons.push(ItemConflictReason::Moved);
    }
    if request.is_none() || category.is_none() {
        reasons.push(ItemConflictReason::Edited);
    }
    Step::Conflict(MergeConflict::new(
        ConflictKind::Api(Box::new(ApiConflict {
            id: ma.id.clone(),
            name: ma.name.clone(),
            base: b.map(|api| ApiSnapshot {
                api: api.clone(),
                parent: ctx.bp.clone().flatten(),
            }),
            mine: Some(ApiSnapshot {
                api: ma.clone(),
                parent: ctx.mp.clone(),
            }),
            theirs: Some(ApiSnapshot {
                api: ta.clone(),
                parent: ctx.tp.clone(),
            }),
            auto_name: name,
            auto_category: category,
            auto_request: request,
            auto_parent: parent,
            reasons: reasons.clone(),
        })),
        reasons,
    ))
}

fn push_deleted_api(
    b: Option<&ApiSetting>,
    ma: Option<&ApiSetting>,
    ta: Option<&ApiSetting>,
    ctx: &ItemContext,
    unhydrated_body: bool,
) -> Step<ApiSnapshot> {
    let (present, parent, reason) = match (ma, ta) {
        (Some(a), None) => (a, ctx.mp.clone(), ItemConflictReason::DeletedByTheirs),
        (None, Some(a)) => (a, ctx.tp.clone(), ItemConflictReason::DeletedByMine),
        _ => return Step::Drop,
    };
    let Some(base_api) = b else {
        return Step::Auto(ApiSnapshot {
            api: present.clone(),
            parent,
        });
    };
    let changed = base_api.name != present.name
        || base_api.category != present.category
        || (!unhydrated_body && base_api.request != present.request)
        || ctx.bp.as_ref() != Some(&parent);
    if !changed {
        return Step::Drop;
    }
    let reasons = vec![reason];
    Step::Conflict(MergeConflict::new(
        ConflictKind::Api(Box::new(ApiConflict {
            id: present.id.clone(),
            name: present.name.clone(),
            base: Some(ApiSnapshot {
                api: base_api.clone(),
                parent: ctx.bp.clone().flatten(),
            }),
            mine: ma.map(|a| ApiSnapshot {
                api: a.clone(),
                parent: ctx.mp.clone(),
            }),
            theirs: ta.map(|a| ApiSnapshot {
                api: a.clone(),
                parent: ctx.tp.clone(),
            }),
            auto_name: None,
            auto_category: None,
            auto_request: None,
            auto_parent: None,
            reasons: reasons.clone(),
        })),
        reasons,
    ))
}

fn merge_folders(
    sides: &Sides<'_>,
    auto_apis: &[ApiSnapshot],
    api_conflicts: &[MergeConflict],
) -> (Vec<FolderSnapshot>, Vec<MergeConflict>) {
    let b_map: HashMap<&ItemId, &Folder> = sides
        .base
        .into_iter()
        .flat_map(|b| b.folders.iter().map(|f| (&f.id, f)))
        .collect();
    let m_map: HashMap<&ItemId, &Folder> = sides.mine.folders.iter().map(|f| (&f.id, f)).collect();
    let t_map: HashMap<&ItemId, &Folder> = sides.theirs.folders.iter().map(|f| (&f.id, f)).collect();
    let used_parents = collect_used_parents(sides, &b_map, auto_apis, api_conflicts);

    let mut seen = HashSet::new();
    let mut auto = Vec::new();
    let mut conflicts = Vec::new();
    for folder in sides
        .mine
        .folders
        .iter()
        .chain(&sides.theirs.folders)
        .chain(sides.base.into_iter().flat_map(|b| b.folders.iter()))
    {
        if !seen.insert(folder.id.clone()) {
            continue;
        }
        let id = &folder.id;
        let b = b_map.get(id).copied();
        let ctx = ItemContext {
            bp: b.map(|_| sides.bp.get(id).cloned().flatten()),
            mp: sides.mp.get(id).cloned().flatten(),
            tp: sides.tp.get(id).cloned().flatten(),
        };
        let step = match (m_map.get(id).copied(), t_map.get(id).copied()) {
            (Some(mf), Some(tf)) => merge_both_folder(b, mf, tf, &ctx),
            (Some(mf), None) => {
                let live =
                    used_parents.contains(id) || has_changed_descendant(sides.mine, sides.base, id, &m_map, &b_map);
                push_deleted_folder(b, Some(mf), None, &ctx, live)
            }
            (None, Some(tf)) => {
                let live =
                    used_parents.contains(id) || has_changed_descendant(sides.theirs, sides.base, id, &t_map, &b_map);
                push_deleted_folder(b, None, Some(tf), &ctx, live)
            }
            (None, None) => Step::Drop,
        };
        step.push_into(&mut auto, &mut conflicts);
    }
    (auto, conflicts)
}

fn collect_used_parents(
    sides: &Sides<'_>,
    b_map: &HashMap<&ItemId, &Folder>,
    auto_apis: &[ApiSnapshot],
    api_conflicts: &[MergeConflict],
) -> HashSet<ItemId> {
    let mut used: HashSet<ItemId> = auto_apis.iter().filter_map(|a| a.parent.clone()).collect();
    for conflict in api_conflicts {
        if let ConflictKind::Api(c) = &conflict.kind {
            used.extend(c.mine.as_ref().and_then(|s| s.parent.clone()));
            used.extend(c.theirs.as_ref().and_then(|s| s.parent.clone()));
        }
    }
    for folder in sides.mine.folders.iter().chain(&sides.theirs.folders) {
        if !b_map.contains_key(&folder.id) {
            used.extend(sides.mp.get(&folder.id).cloned().flatten());
            used.extend(sides.tp.get(&folder.id).cloned().flatten());
        }
    }
    used
}

fn merge_both_folder(b: Option<&Folder>, mf: &Folder, tf: &Folder, ctx: &ItemContext) -> Step<FolderSnapshot> {
    let name = merge_scalar(b.map(|f| &f.name), &mf.name, &tf.name);
    let settings = merge_folder_settings(b.map(|f| &f.settings), &mf.settings, &tf.settings);
    let parent = merge_scalar(ctx.bp.as_ref(), &ctx.mp, &ctx.tp);
    if let (Some(name), Some(settings), Some(parent)) = (name.clone(), settings.clone(), parent.clone()) {
        return Step::Auto(FolderSnapshot {
            folder: Folder {
                name,
                settings,
                ..tf.clone()
            },
            parent,
        });
    }
    let mut reasons = Vec::new();
    if name.is_none() {
        reasons.push(ItemConflictReason::Renamed);
    }
    if parent.is_none() {
        reasons.push(ItemConflictReason::Moved);
    }
    if settings.is_none() {
        reasons.push(ItemConflictReason::Edited);
    }
    Step::Conflict(MergeConflict::new(
        ConflictKind::Folder(Box::new(FolderConflict {
            id: mf.id.clone(),
            name: mf.name.clone(),
            base: b.map(|folder| FolderSnapshot {
                folder: folder.clone(),
                parent: ctx.bp.clone().flatten(),
            }),
            mine: Some(FolderSnapshot {
                folder: mf.clone(),
                parent: ctx.mp.clone(),
            }),
            theirs: Some(FolderSnapshot {
                folder: tf.clone(),
                parent: ctx.tp.clone(),
            }),
            auto_name: name,
            auto_settings: settings,
            auto_parent: parent,
            reasons: reasons.clone(),
        })),
        reasons,
    ))
}

fn push_deleted_folder(
    b: Option<&Folder>,
    mf: Option<&Folder>,
    tf: Option<&Folder>,
    ctx: &ItemContext,
    has_live_children: bool,
) -> Step<FolderSnapshot> {
    let (present, parent, reason) = match (mf, tf) {
        (Some(f), None) => (f, ctx.mp.clone(), ItemConflictReason::DeletedByTheirs),
        (None, Some(f)) => (f, ctx.tp.clone(), ItemConflictReason::DeletedByMine),
        _ => return Step::Drop,
    };
    let Some(base_folder) = b else {
        return Step::Auto(FolderSnapshot {
            folder: present.clone(),
            parent,
        });
    };
    let changed = base_folder.name != present.name
        || base_folder.settings != present.settings
        || ctx.bp.as_ref() != Some(&parent);
    if !changed && !has_live_children {
        return Step::Drop;
    }
    let reasons = vec![reason];
    Step::Conflict(MergeConflict::new(
        ConflictKind::Folder(Box::new(FolderConflict {
            id: present.id.clone(),
            name: present.name.clone(),
            base: Some(FolderSnapshot {
                folder: base_folder.clone(),
                parent: ctx.bp.clone().flatten(),
            }),
            mine: mf.map(|f| FolderSnapshot {
                folder: f.clone(),
                parent: ctx.mp.clone(),
            }),
            theirs: tf.map(|f| FolderSnapshot {
                folder: f.clone(),
                parent: ctx.tp.clone(),
            }),
            auto_name: None,
            auto_settings: None,
            auto_parent: None,
            reasons: reasons.clone(),
        })),
        reasons,
    ))
}

fn has_changed_descendant(
    side: &ProjectConfig,
    base: Option<&ProjectConfig>,
    folder_id: &ItemId,
    s_folders: &HashMap<&ItemId, &Folder>,
    b_folders: &HashMap<&ItemId, &Folder>,
) -> bool {
    let Some(folder) = s_folders.get(folder_id) else {
        return false;
    };
    for child in &folder.children {
        if let Some(sub) = s_folders.get(child) {
            if b_folders
                .get(child)
                .is_none_or(|bf| bf.name != sub.name || bf.settings != sub.settings)
                || has_changed_descendant(side, base, child, s_folders, b_folders)
            {
                return true;
            }
        } else if let Some(api) = side.apis.iter().find(|a| &a.id == child)
            && base
                .and_then(|b| b.apis.iter().find(|ba| &ba.id == child))
                .is_none_or(|ba| ba.name != api.name || ba.request != api.request)
        {
            return true;
        }
    }
    false
}

fn detect_folder_cycles(auto_folders: &[FolderSnapshot], folder_conflicts: &[MergeConflict]) -> HashSet<ItemId> {
    let mut parent_of: HashMap<ItemId, Option<ItemId>> = auto_folders
        .iter()
        .map(|snap| (snap.folder.id.clone(), snap.parent.clone()))
        .collect();
    for conflict in folder_conflicts {
        if let ConflictKind::Folder(c) = &conflict.kind
            && let Some(parent) = &c.auto_parent
        {
            parent_of.insert(c.id.clone(), parent.clone());
        }
    }
    let mut cyclic = HashSet::new();
    for id in parent_of.keys() {
        let mut path = Vec::new();
        let mut cur = Some(id.clone());
        while let Some(node) = cur {
            if let Some(start) = path.iter().position(|seen| seen == &node) {
                cyclic.extend(path[start..].iter().cloned());
                break;
            }
            path.push(node.clone());
            cur = parent_of.get(&node).cloned().flatten();
        }
    }
    cyclic
}

pub(super) fn normalize_tree(
    mut folders: Vec<(Folder, Option<ItemId>)>,
    mut apis: Vec<(ApiSetting, Option<ItemId>)>,
    base_orders: &OrderMap,
    mine_orders: &OrderMap,
    theirs_orders: &OrderMap,
) -> (Vec<Folder>, Vec<ApiSetting>, Vec<ItemId>) {
    folders.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    apis.sort_by(|a, b| a.0.id.cmp(&b.0.id));

    let folder_ids: HashSet<ItemId> = folders.iter().map(|(f, _)| f.id.clone()).collect();
    for (_, parent) in folders
        .iter_mut()
        .map(|(f, p)| (&f.id, p))
        .chain(apis.iter_mut().map(|(a, p)| (&a.id, p)))
    {
        if parent.as_ref().is_some_and(|p| !folder_ids.contains(p)) {
            *parent = None;
        }
    }

    let mut parent_map: HashMap<ItemId, Option<ItemId>> =
        folders.iter().map(|(f, p)| (f.id.clone(), p.clone())).collect();
    for (folder, _) in &folders {
        let mut seen = HashSet::new();
        let mut cur = parent_map.get(&folder.id).cloned().flatten();
        while let Some(p) = cur {
            if p == folder.id || !seen.insert(p.clone()) {
                parent_map.insert(folder.id.clone(), None);
                break;
            }
            cur = parent_map.get(&p).cloned().flatten();
        }
    }
    for (folder, parent) in &mut folders {
        *parent = parent_map.get(&folder.id).cloned().flatten();
    }

    let mut children_by_parent: HashMap<Option<ItemId>, HashSet<ItemId>> = HashMap::new();
    for (folder, parent) in &folders {
        children_by_parent
            .entry(parent.clone())
            .or_default()
            .insert(folder.id.clone());
    }
    for (api, parent) in &apis {
        children_by_parent
            .entry(parent.clone())
            .or_default()
            .insert(api.id.clone());
    }

    let build_children = |parent: Option<&ItemId>| -> Vec<ItemId> {
        let key = parent.cloned();
        let valid = children_by_parent.get(&key).cloned().unwrap_or_default();
        let mut list = merge_order(
            base_orders.get(&key).map(Vec::as_slice),
            mine_orders.get(&key).map(Vec::as_slice).unwrap_or(&[]),
            theirs_orders.get(&key).map(Vec::as_slice).unwrap_or(&[]),
            &valid,
        );
        let mut missing: Vec<ItemId> = valid.into_iter().filter(|id| !list.contains(id)).collect();
        missing.sort();
        list.extend(missing);
        list
    };

    let top_order = build_children(None);
    let final_folders = folders
        .into_iter()
        .map(|(mut folder, _)| {
            folder.children = build_children(Some(&folder.id));
            folder
        })
        .collect();
    let final_apis = apis.into_iter().map(|(api, _)| api).collect();
    (final_folders, final_apis, top_order)
}
