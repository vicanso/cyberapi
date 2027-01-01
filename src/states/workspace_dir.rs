//! B12: YAML directory export, full-config diff snapshot, whole-project replacement
//! by ID, and 10-second undo for local projects (`WorkspaceState`).

use super::{WorkspaceEvent, WorkspaceState};
use crate::states::{AppStore, run_serial};
use cyberapi_core::ItemId;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::dir_format;
use cyberapi_core::model::HttpRequest;
use cyberapi_core::self_check::GitMirrorSnapshot;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_store::{StoreError, StoreFuture};
use gpui_kit::{App, AppContext as _, Context, Task};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) struct DirUndo {
    pub previous: ProjectConfig,
    pub pinned: Vec<ItemId>,
    pub expanded: Vec<ItemId>,
}

impl WorkspaceState {
    /// B12: exports the full project (with unsaved open-tab edits folded in and
    /// `LocalItems` stripped on server projects) as deterministic YAML directory files.
    pub(super) fn export_dir_ready(&mut self, cx: &mut Context<Self>) {
        let ids = self.apis_in(None);
        self.with_bodies(
            ids,
            Box::new(|this, cx| {
                let config = this.current_syncable_config_from_memory(cx);
                let files = dir_format::export_dir(&this.collection.id, &config);
                let slug = dir_format::slug(&config.name);
                cx.emit(WorkspaceEvent::DirExportReady {
                    slug,
                    files: Arc::new(files),
                });
            }),
            cx,
        );
    }

    fn current_syncable_config_from_memory(&self, cx: &App) -> ProjectConfig {
        let data = self.tree_data_with_open(cx);
        let mut variables = self.environment.clone();
        variables.extend(self.custom.clone());
        variables.extend(self.global_headers.clone());
        let config = ProjectConfig {
            name: self.collection.name.clone(),
            description: self.collection.description.clone(),
            folders: data.folders,
            apis: data.apis,
            top_order: data.top_order,
            variables,
            settings: data.settings,
            environments: self.named.clone(),
        };
        match &self.copy {
            Some(copy) => copy.copy.local_items().syncable(&config),
            None => config,
        }
    }

    /// G9b: fetches the latest committed YAML directory snapshot for this project
    /// from the bridge's configured Git mirror repository.
    pub fn fetch_git_mirror_dir(&self, cx: &App) -> Task<Result<GitMirrorSnapshot, String>> {
        let Some(transport) = cx.try_global::<AppStore>().and_then(|store| store.bridge_transport(cx)) else {
            return Task::ready(Err("not signed in to a bridge server".into()));
        };
        let collection = self.collection.id.clone();
        cx.background_spawn(
            async move { cyberapi_store_bridge::fetch_git_mirror_project(&*transport, collection).await },
        )
    }

    /// B12: reads the complete current syncable [`ProjectConfig`] off the UI
    /// thread (with full request bodies and unsaved open-tab edits folded in)
    /// for comparing against a directory/zip import before replacing.
    pub fn full_syncable_config(&self, cx: &App) -> Task<Result<ProjectConfig, StoreError>> {
        let kept_requests: HashMap<ItemId, HttpRequest> = self
            .kept
            .iter()
            .map(|(id, api)| (id.clone(), api.read(cx).request().clone()))
            .collect();
        let copy = self.copy.as_ref().map(|c| (c.copy.clone(), c.server.clone()));
        let storage = self.sender.storage.clone();
        let id = self.collection.id.clone();

        cx.background_spawn(async move {
            let mut config = match &copy {
                Some((copy, server)) => copy.full_config(server).await?,
                None => storage.tree().config(id).await?.config,
            };
            for api in &mut config.apis {
                if let Some(edited) = kept_requests.get(&api.id) {
                    api.request = edited.clone();
                }
            }
            Ok(match copy {
                Some((copy, _)) => copy.local_items().syncable(&config),
                None => config,
            })
        })
    }

    /// B12: replaces this project whole with `incoming` (already aligned by ID
    /// or remapped for another project), keeping `LocalItems` on server copies
    /// and offering 10-second undo on local projects.
    pub fn apply_dir_import(&mut self, mut incoming: ProjectConfig, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        if self.copy.is_some() && !self.collection.role.can_manage() {
            incoming.name = self.collection.name.clone();
            incoming.description = self.collection.description.clone();
            incoming.settings.restrict_delete_to_managers = self.data.settings.restrict_delete_to_managers;
            incoming.settings.require_review_for_editors = self.data.settings.require_review_for_editors;
            if self.data.settings.restrict_delete_to_managers {
                let local = self.local_members();
                let next_folders: HashSet<&ItemId> = incoming.folders.iter().map(|f| &f.id).collect();
                let next_apis: HashSet<&ItemId> = incoming.apis.iter().map(|a| &a.id).collect();
                let drops_synced = self
                    .data
                    .folders
                    .iter()
                    .any(|f| !local.contains(&f.id) && !next_folders.contains(&f.id))
                    || self
                        .data
                        .apis
                        .iter()
                        .any(|a| !local.contains(&a.id) && !next_apis.contains(&a.id));
                if drops_synced {
                    cx.emit(WorkspaceEvent::Failed(StoreError::Forbidden {
                        needed: CollectionRole::Manager,
                    }));
                    return;
                }
            }
        }
        self.flush_editors(cx);
        for api in self.kept.values() {
            api.update(cx, |api, _| api.forget_unsaved());
        }

        if let Some(copy) = &self.copy {
            let copy = copy.copy.clone();
            let collection = self.collection.clone();
            let call: StoreFuture<ProjectConfig> =
                Box::pin(async move { copy.replace_working(collection, incoming).await });
            return run_serial(cx, &self.gate, call, |this, result, cx| match result {
                Ok(held) => {
                    let apis = held.apis.len();
                    let folders = held.folders.len();
                    this.finish_dir_replace(held, cx);
                    this.copy_written(cx);
                    cx.emit(WorkspaceEvent::DirectoryImported {
                        apis,
                        folders,
                        undo: None,
                    });
                }
                Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
            });
        }

        let pinned = self.prefs.pinned.clone();
        let expanded = self.prefs.expanded.clone();
        let storage = self.sender.storage.clone();
        let id = self.collection.id.clone();
        let replacing = incoming.clone();
        let call: StoreFuture<(ProjectConfig, ProjectConfig)> = Box::pin(async move {
            let tree = storage.tree();
            let mut tries = 2;
            let previous = loop {
                let before = tree.config(id.clone()).await?;
                match tree.replace(id.clone(), replacing.clone(), Some(before.revision)).await {
                    Ok(_) => break before.config,
                    Err(StoreError::Stale { .. }) if tries > 1 => tries -= 1,
                    Err(error) => return Err(error),
                }
            };
            let current = tree.config(id).await?.config;
            Ok((previous, current))
        });

        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok((previous, current)) => {
                this.deletes += 1;
                let count = this.deletes;
                this.dir_undo = Some((
                    count,
                    DirUndo {
                        previous,
                        pinned,
                        expanded,
                    },
                ));
                let apis = current.apis.len();
                let folders = current.folders.len();
                this.finish_dir_replace(current, cx);
                cx.emit(WorkspaceEvent::DirectoryImported {
                    apis,
                    folders,
                    undo: Some(count),
                });
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// B12: undoes local directory import `count` while within the 10-second undo window.
    pub fn undo_dir_import(&mut self, count: u64, cx: &mut Context<Self>) {
        if self.copy.is_some() || !self.editable() || self.dir_undo.as_ref().is_none_or(|(c, _)| *c != count) {
            return;
        }
        let Some((count, undo)) = self.dir_undo.take() else {
            return;
        };
        self.flush_editors(cx);
        for api in self.kept.values() {
            api.update(cx, |api, _| api.forget_unsaved());
        }
        let storage = self.sender.storage.clone();
        let id = self.collection.id.clone();
        let previous = undo.previous.clone();
        let call: StoreFuture<ProjectConfig> = Box::pin(async move {
            storage.tree().replace(id.clone(), previous, None).await?;
            Ok(storage.tree().config(id).await?.config)
        });
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(current) => {
                this.prefs.pinned = undo.pinned;
                this.prefs.expanded = undo.expanded;
                this.finish_dir_replace(current, cx);
            }
            Err(error) => {
                if this.dir_undo.is_none() {
                    this.dir_undo = Some((count, undo));
                }
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }

    fn finish_dir_replace(&mut self, held: ProjectConfig, cx: &mut Context<Self>) {
        let valid_envs: HashSet<_> = held.environments.iter().map(|env| env.id.clone()).collect();
        if self
            .prefs
            .environment
            .as_ref()
            .is_some_and(|env_id| !valid_envs.contains(env_id))
        {
            self.prefs.environment = None;
        }
        let bodies: HashSet<ItemId> = held.apis.iter().map(|api| api.id.clone()).collect();
        self.install_config(held, &bodies, true, cx);
        self.prefs
            .pinned
            .retain(|id| self.data.apis.iter().any(|api| &api.id == id));
        self.prefs
            .expanded
            .retain(|id| self.data.folders.iter().any(|folder| &folder.id == id));
        self.apart.retain(|id| self.kept.contains_key(id));
        if let Some(selected) = &self.prefs.selected
            && !Self::id_lives(&self.data.apis, &self.prefs.scratches, selected)
        {
            self.prefs.selected = self.prefs.open.first().cloned();
            self.sync_api(cx);
        }
        self.refresh_kept_variables(cx);
        self.save_prefs(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use crate::states::{AppStore, ServerCopy, WorkspaceEvent, WorkspaceState};
    use cyberapi_core::model::{ApiSetting, Collection, Folder, HttpMethod, HttpRequest};
    use cyberapi_core::sync::ProjectConfig;
    use cyberapi_core::{AccountId, ItemId};
    use cyberapi_http::NativeEngine;
    use cyberapi_store::{MemoryStore, NewCollection, ServerCopyStore};
    use futures::channel::mpsc;
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use std::sync::{Arc, Mutex};

    fn test_runtime() -> Arc<tokio::runtime::Runtime> {
        Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime"),
        )
    }

    #[gpui_kit::test]
    async fn local_dir_import_replaces_and_undoes_cleanly(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let store = MemoryStore::new();
        let storage = store.storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Original".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let old_api = storage
            .tree()
            .create_api(collection.id.clone(), None, "Old API".into())
            .await
            .expect("old api")
            .item;

        let events: Arc<Mutex<Vec<Option<u64>>>> = Arc::default();
        let workspace: Entity<WorkspaceState> = cx.update(|cx| {
            gpui_kit::init(cx);
            let engine = Arc::new(NativeEngine::new(
                runtime.handle().clone(),
                cyberapi_http::TargetPolicy::Anywhere,
            ));
            AppStore::for_test(storage.clone(), engine, cx);
            let sender = AppStore::global(cx).sender(cx);
            let ws = cx.new(|cx| WorkspaceState::new(sender, collection.clone(), cx));
            let events_ref = events.clone();
            cx.subscribe(&ws, move |_, event, _| {
                if let WorkspaceEvent::DirectoryImported { undo, .. } = event {
                    events_ref.lock().expect("lock").push(*undo);
                }
            })
            .detach();
            ws
        });
        cx.run_until_parked();

        let new_api_id = ItemId::new("01JB12NEWAPI00000000000001");
        let replacement = ProjectConfig {
            name: "Renamed From Dir".into(),
            description: "Updated desc".into(),
            apis: vec![ApiSetting {
                id: new_api_id.clone(),
                collection: collection.id.clone(),
                name: "New API".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "https://example.com/v2".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec![new_api_id.clone()],
            ..Default::default()
        };

        workspace.update(cx, |ws, cx| ws.apply_dir_import(replacement, cx));
        cx.run_until_parked();

        workspace.read_with(cx, |ws, _| {
            assert_eq!(ws.collection().name, "Renamed From Dir");
            assert_eq!(ws.tree_data().apis.len(), 1);
            assert_eq!(ws.tree_data().apis[0].id, new_api_id);
        });
        let undo_count = events
            .lock()
            .expect("lock")
            .last()
            .copied()
            .flatten()
            .expect("undo count");

        workspace.update(cx, |ws, cx| ws.undo_dir_import(undo_count, cx));
        cx.run_until_parked();

        workspace.read_with(cx, |ws, _| {
            assert_eq!(ws.collection().name, "Original");
            assert_eq!(ws.tree_data().apis.len(), 1);
            assert_eq!(ws.tree_data().apis[0].id, old_api.id);
        });
    }

    #[gpui_kit::test]
    async fn server_copy_dir_import_preserves_local_only_and_marks_unsynced(cx: &mut TestAppContext) {
        let runtime = test_runtime();
        let server_store = MemoryStore::new();
        let server = server_store.storage();
        let collection = server
            .collections()
            .create(NewCollection {
                name: "Team API".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let synced_api = server
            .tree()
            .create_api(collection.id.clone(), None, "Users".into())
            .await
            .expect("users api")
            .item;

        // Web page copy + desktop copy both go through ServerCopy::replace_working.
        let copy_tuple = ServerCopy::page(&collection, "dir-test-reader".into());
        let workspace: Entity<WorkspaceState> = cx.update(|cx| {
            gpui_kit::init(cx);
            let engine = Arc::new(NativeEngine::new(
                runtime.handle().clone(),
                cyberapi_http::TargetPolicy::Anywhere,
            ));
            AppStore::for_test(server.clone(), engine, cx);
            let sender = AppStore::global(cx).sender(cx);
            cx.new(|cx| WorkspaceState::server_copy(sender, collection.clone(), server.clone(), copy_tuple, cx))
        });
        cx.run_until_parked();

        // Create a local-only item inside the working copy and mark it local.
        workspace.update(cx, |ws, cx| {
            ws.create_api(None, "Local Scratch".into(), cx);
        });
        cx.run_until_parked();
        let local_api_id = workspace.read_with(cx, |ws, _| {
            ws.tree_data()
                .apis
                .iter()
                .find(|a| a.id != synced_api.id)
                .map(|a| a.id.clone())
                .expect("local scratch created")
        });
        workspace.update(cx, |ws, cx| ws.set_local(&local_api_id, true, cx));
        cx.run_until_parked();

        // Import incoming directory config that does NOT mention `local_api_id`.
        let added_folder_id = ItemId::new("01JB12FOLDER00000000000001");
        let incoming = ProjectConfig {
            name: "Team API v2".into(),
            folders: vec![Folder {
                id: added_folder_id.clone(),
                collection: collection.id.clone(),
                name: "V2".into(),
                ..Default::default()
            }],
            apis: vec![synced_api.clone()],
            top_order: vec![added_folder_id.clone(), synced_api.id.clone()],
            ..Default::default()
        };

        workspace.update(cx, |ws, cx| ws.apply_dir_import(incoming, cx));
        cx.run_until_parked();

        workspace.read_with(cx, |ws, _| {
            assert!(ws.unsynced(), "replaced server working copy must be unsynced");
            assert_eq!(ws.collection().name, "Team API v2");
            assert!(
                ws.tree_data().apis.iter().any(|a| a.id == local_api_id),
                "local-only API must be restored across B12 directory replacement"
            );
            assert!(
                ws.tree_data().folders.iter().any(|f| f.id == added_folder_id),
                "incoming folder must be present"
            );
        });

        // Also test Desktop ServerCopy path with LocalItems::syncable before server replace.
        let local_db = MemoryStore::new();
        local_db
            .storage()
            .collections()
            .create(NewCollection {
                id: Some(collection.id.clone()),
                name: collection.name.clone(),
                ..Default::default()
            })
            .await
            .expect("create local mirror");
        let desktop_copies: Arc<dyn ServerCopyStore> = Arc::new(local_db.clone());
        let (desktop_copy, _rx): (ServerCopy, mpsc::UnboundedReceiver<()>) = ServerCopy::desktop(
            &Collection {
                id: collection.id.clone(),
                ..collection.clone()
            },
            local_db.storage(),
            desktop_copies,
            AccountId::new("01JACC00000000000000000001"),
        );
        let held = desktop_copy
            .replace_working(
                collection.clone(),
                ProjectConfig {
                    name: "Desktop Replaced".into(),
                    top_order: vec![synced_api.id.clone()],
                    apis: vec![synced_api.clone()],
                    ..Default::default()
                },
            )
            .await
            .expect("desktop replace_working");
        assert_eq!(held.name, "Desktop Replaced");
        let desktop_config = local_db
            .storage()
            .tree()
            .config(collection.id)
            .await
            .expect("desktop tree config");
        assert_eq!(desktop_config.config.name, "Desktop Replaced");
    }

    #[gpui_kit::test]
    async fn git_mirror_import_gating_requires_editable_server_copy_and_enabled_flag(cx: &mut TestAppContext) {
        #[derive(Clone)]
        struct Viewing(MemoryStore);

        impl cyberapi_store::CollectionStore for Viewing {
            fn list(&self) -> cyberapi_store::StoreFuture<Vec<Collection>> {
                let call = self.0.list();
                Box::pin(async move {
                    let mut found = call.await?;
                    for collection in &mut found {
                        collection.role = cyberapi_core::access::CollectionRole::Viewer;
                    }
                    Ok(found)
                })
            }

            fn get(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<Collection> {
                let call = self.0.get(id);
                Box::pin(async move {
                    Ok(Collection {
                        role: cyberapi_core::access::CollectionRole::Viewer,
                        ..call.await?
                    })
                })
            }

            fn create(&self, input: NewCollection) -> cyberapi_store::StoreFuture<Collection> {
                self.0.create(input)
            }

            fn update(
                &self,
                id: cyberapi_core::CollectionId,
                edit: cyberapi_store::CollectionEdit,
            ) -> cyberapi_store::StoreFuture<Collection> {
                self.0.update(id, edit)
            }

            fn delete(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<()> {
                cyberapi_store::CollectionStore::delete(&self.0, id)
            }

            fn api_counts(
                &self,
            ) -> cyberapi_store::StoreFuture<std::collections::BTreeMap<cyberapi_core::CollectionId, usize>>
            {
                self.0.api_counts()
            }
        }

        let runtime = test_runtime();
        let memory = MemoryStore::new();
        let server = memory.storage();
        let created = server
            .collections()
            .create(NewCollection {
                name: "Mirrored".into(),
                ..Default::default()
            })
            .await
            .expect("create");

        // 1. Local project -> never eligible even if flag were set.
        let local_ws: Entity<WorkspaceState> = cx.update(|cx| {
            gpui_kit::init(cx);
            let engine = Arc::new(NativeEngine::new(
                runtime.handle().clone(),
                cyberapi_http::TargetPolicy::Anywhere,
            ));
            AppStore::for_test(server.clone(), engine, cx);
            let sender = AppStore::global(cx).sender(cx);
            cx.new(|cx| WorkspaceState::new(sender, created.clone(), cx))
        });
        cx.run_until_parked();
        local_ws.update(cx, |ws, _| ws.set_git_mirror_enabled_for_test(true));
        assert!(!local_ws.read_with(cx, |ws, _| ws.can_import_from_git_mirror()));

        // 2. Viewer server copy -> never eligible (server reports CollectionRole::Viewer).
        let viewer_server = cyberapi_store::Storage::new(
            Arc::new(Viewing(memory.clone())),
            Arc::new(memory.clone()),
            Arc::new(memory.clone()),
            Arc::new(memory.clone()),
            Arc::new(memory.clone()),
            Arc::new(memory.clone()),
            Arc::new(memory),
        );
        let mut viewer_col = created.clone();
        viewer_col.role = cyberapi_core::access::CollectionRole::Viewer;
        let viewer_copy = ServerCopy::page(&viewer_col, "viewer-reader".into());
        let viewer_ws: Entity<WorkspaceState> = cx.update(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            cx.new(|cx| WorkspaceState::server_copy(sender, viewer_col.clone(), viewer_server, viewer_copy, cx))
        });
        cx.run_until_parked();
        viewer_ws.update(cx, |ws, _| ws.set_git_mirror_enabled_for_test(true));
        assert!(!viewer_ws.read_with(cx, |ws, _| ws.can_import_from_git_mirror()));

        // 3. Editor server copy -> eligible only when `git_mirror_enabled` is true.
        let editor_copy = ServerCopy::page(&created, "editor-reader".into());
        let editor_ws: Entity<WorkspaceState> = cx.update(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            cx.new(|cx| WorkspaceState::server_copy(sender, created.clone(), server.clone(), editor_copy, cx))
        });
        cx.run_until_parked();
        assert!(!editor_ws.read_with(cx, |ws, _| ws.can_import_from_git_mirror()));
        editor_ws.update(cx, |ws, _| ws.set_git_mirror_enabled_for_test(true));
        assert!(editor_ws.read_with(cx, |ws, _| ws.can_import_from_git_mirror()));
    }
}
