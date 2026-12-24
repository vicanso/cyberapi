//! Git mirror probe, project version history, recent responses, schemas/gRPC definitions, and mock/docs URLs.

use super::{WorkspaceEvent, WorkspaceState};
use crate::states::{AppStore, GrpcDefinitions, MockState, run_serial, run_store};
use cyberapi_core::ItemId;
use cyberapi_core::graphql_schema::Schema;
use cyberapi_core::model::VariableCategory;
use cyberapi_core::response::{HttpResponse, RECENT_LIMIT};
use cyberapi_core::sync::{ProjectConfig, ProjectVersion};
use cyberapi_store::{StoreError, StoreFuture};
use gpui_kit::{App, AppContext as _, Context, Entity};
use std::sync::Arc;

impl WorkspaceState {
    #[cfg(test)]
    pub(crate) fn set_git_mirror_enabled_for_test(&mut self, enabled: bool) {
        self.git_mirror_enabled = enabled;
    }

    pub(crate) fn probe_git_mirror(&mut self, cx: &mut Context<Self>) {
        if self.copy.is_none() {
            return;
        }
        let Some(transport) = cx.try_global::<AppStore>().and_then(|store| store.bridge_transport(cx)) else {
            return;
        };
        let collection = self.collection.id.clone();
        cx.spawn(async move |this, cx| {
            let status = cx
                .background_spawn(async move {
                    cyberapi_store_bridge::git_mirror_status(&*transport, Some(collection))
                        .await
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git_mirror_enabled != status.enabled {
                    this.git_mirror_enabled = status.enabled;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// G4: reads the project's versions again.
    pub fn load_versions(&mut self, cx: &mut Context<Self>) {
        let Some(store) = cx.try_global::<AppStore>().and_then(|store| store.versions(cx)) else {
            return;
        };
        let collection = self.collection.id.clone();
        self.versions = None;
        self.versions_mirror_unpushed.clear();
        let read: StoreFuture<(Vec<ProjectVersion>, Vec<u64>)> = Box::pin(async move {
            let unpushed = store.mirror_unpushed(collection.clone());
            let versions = store.versions(collection);
            let (versions_res, unpushed_res) = futures::join!(versions, unpushed);
            let versions = versions_res?;
            Ok((versions, unpushed_res.unwrap_or_default()))
        });
        run_store(cx, read, |this, result, cx| {
            match result {
                Ok((versions, unpushed)) => {
                    this.versions = Some(Ok(versions));
                    this.versions_mirror_unpushed = unpushed;
                }
                Err(error) => {
                    this.versions = Some(Err(error));
                    this.versions_mirror_unpushed.clear();
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    /// G4: the project's versions, newest first, as last read; `None`
    /// while they are read.
    pub fn versions(&self) -> Option<&Result<Vec<ProjectVersion>, StoreError>> {
        self.versions.as_ref()
    }

    /// G9: revisions of the project whose git mirror push has failed and
    /// not yet caught up, newest first.
    pub fn versions_mirror_unpushed(&self) -> &[u64] {
        &self.versions_mirror_unpushed
    }

    /// G4: version `id` put back on the server — which keeps the project
    /// as it is now as a version too — and the copy then takes it. Not
    /// over changes the server has not had, nor by a viewer.
    pub fn restore_version(&mut self, id: String, cx: &mut Context<Self>) {
        if self.unsynced() || !self.editable() {
            return;
        }
        let store = cx.try_global::<AppStore>().and_then(|store| store.versions(cx));
        let (Some(store), Some(copy)) = (store, self.copy.as_ref()) else {
            return;
        };
        let server = copy.server.clone();
        let collection = self.collection.id.clone();
        let call: StoreFuture<u64> = Box::pin(async move {
            let config = store.version(collection.clone(), id).await?;
            let at = server.tree().config(collection.clone()).await?;
            server.tree().replace(collection, config, Some(at.revision)).await
        });
        run_serial(cx, &self.gate, call, |this, result, cx| match result {
            Ok(_) => {
                this.take_server(cx);
                this.load_versions(cx);
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// G8: version `id` and what it is compared with: version `after`, or
    /// the project as the server has it now — changes not synced yet are
    /// not in it. `None` when the project keeps no versions.
    pub fn compared_versions(
        &self,
        id: String,
        after: Option<String>,
        cx: &App,
    ) -> Option<StoreFuture<(ProjectConfig, ProjectConfig)>> {
        let store = cx.try_global::<AppStore>().and_then(|store| store.versions(cx))?;
        let server = self.copy.as_ref()?.server.clone();
        let collection = self.collection.id.clone();
        Some(Box::pin(async move {
            let old = store.version(collection.clone(), id).await?;
            let new = match after {
                Some(after) => store.version(collection, after).await?,
                None => server.tree().config(collection).await?.config,
            };
            Ok((old, new))
        }))
    }

    /// D4: reads the project's newest responses again, for its recent list.
    pub fn load_recent(&mut self, cx: &mut Context<Self>) {
        self.recent = None;
        let call = self
            .sender
            .storage
            .history()
            .recent(self.collection.id.clone(), RECENT_LIMIT);
        run_store(cx, call, |this, result, cx| {
            this.recent = Some(result.map(|responses| responses.into_iter().map(Arc::new).collect()));
            cx.notify();
        });
        cx.notify();
    }

    /// D4: the project's newest responses, newest first, as last read;
    /// `None` while they are read.
    pub fn recent(&self) -> Option<&Result<Vec<Arc<HttpResponse>>, StoreError>> {
        self.recent.as_ref()
    }

    /// D4: a response of the recent list: its API selected, the response
    /// shown and its request put back, as choosing it in the API's history
    /// does (F7.10). One of an API that is gone does nothing.
    pub fn open_response(&mut self, api: &ItemId, response: &str, cx: &mut Context<Self>) {
        if !self.data.apis.iter().any(|found| &found.id == api) {
            return;
        }
        self.select(api, cx);
        let api_id = api.clone();
        let response_id = response.to_string();
        self.with_bodies(
            vec![api_id.clone()],
            Box::new(move |this, cx| {
                if this.opened() == Some(&api_id)
                    && let Some(state) = &this.api
                    && state.read(cx).api() == &api_id
                {
                    state.update(cx, |state, cx| state.show_response(response_id, cx));
                }
            }),
            cx,
        );
    }

    /// An API's name, for a list of responses.
    pub fn api_name(&self, api: &ItemId) -> Option<&str> {
        self.data
            .apis
            .iter()
            .find(|found| &found.id == api)
            .map(|found| found.name.as_str())
    }

    /// The schema of the GraphQL endpoint at `uri`, if an API asked for it.
    pub fn schema(&self, uri: &str) -> Option<Arc<Schema>> {
        self.schemas.get(uri.trim()).cloned()
    }

    pub fn keep_schema(&mut self, uri: &str, schema: Arc<Schema>, cx: &mut Context<Self>) {
        self.schemas.insert(uri.trim().to_string(), schema);
        cx.notify();
    }

    /// The gRPC definitions loaded for the address `uri`, if an API loaded
    /// any.
    pub fn grpc_definitions(&self, uri: &str) -> Option<Arc<GrpcDefinitions>> {
        self.grpc.get(uri.trim()).cloned()
    }

    pub fn keep_grpc_definitions(&mut self, uri: &str, definitions: Arc<GrpcDefinitions>, cx: &mut Context<Self>) {
        self.grpc.insert(uri.trim().to_string(), definitions);
        cx.notify();
    }

    /// Reads the variables kept here again: the project changed.
    pub(super) fn refresh_kept_variables(&mut self, cx: &mut Context<Self>) {
        self.refresh_secrets(cx);
        self.refresh_runtime_values(cx);
        self.refresh_environments(cx);
        self.refresh_variables(VariableCategory::Environment, cx);
        self.refresh_variables(VariableCategory::GlobalRequestHeader, cx);
        self.refresh_variables(VariableCategory::Custom, cx);
    }

    /// G2: the project's mock server, made the first time it is asked for.
    pub fn mock(&mut self, cx: &mut Context<Self>) -> Entity<MockState> {
        if let Some(mock) = &self.mock {
            return mock.clone();
        }
        let workspace = cx.entity().downgrade();
        let mock = cx.new(|cx| MockState::new(workspace, cx));
        self.mock = Some(mock.clone());
        mock
    }

    /// G2: where the mock server listens, while it runs.
    pub fn mock_address(&self, cx: &App) -> Option<String> {
        self.mock.as_ref()?.read(cx).address()
    }

    /// G2b: where the project's shared mock routes live on the bridge
    /// (`/v1/mock/{project}`), when this is a server project.
    pub fn server_mock_url(&self, cx: &App) -> Option<String> {
        self.copy.as_ref()?;
        let store = cx.try_global::<AppStore>()?;
        if !store.signs_in() && store.server_address(cx).is_none() {
            return None;
        }
        Some(crate::this_build::bridge_endpoint(
            store.server_address(cx).as_deref(),
            &format!("v1/mock/{}", self.collection.id),
        ))
    }

    /// G3: where the project's read-only HTML documentation lives on the
    /// bridge (`/v1/docs/{project}`), when this is a server project.
    pub fn server_docs_url(&self, cx: &App) -> Option<String> {
        self.copy.as_ref()?;
        let store = cx.try_global::<AppStore>()?;
        if !store.signs_in() && store.server_address(cx).is_none() {
            return None;
        }
        Some(crate::this_build::bridge_endpoint(
            store.server_address(cx).as_deref(),
            &format!("v1/docs/{}", self.collection.id),
        ))
    }
}
