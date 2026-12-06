//! B12: creates a new project (local, web, or desktop team server) directly
//! from a parsed CyberAPI YAML directory [`ProjectConfig`].

use super::{DashboardEvent, DashboardState, Desktop, ProjectSourceEdit, apply_source_prefs};
use crate::states::run_store;
use cyberapi_core::model::ImportSource;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_store::{NewCollection, StoreFuture};
use gpui_kit::Context;
use std::collections::BTreeMap;

impl DashboardState {
    /// B12: creates a new project pre-populated with a directory-format [`ProjectConfig`]
    /// whose IDs have already been regenerated for the new project.
    pub fn create_from_dir(
        &mut self,
        input: NewCollection,
        mut config: ProjectConfig,
        source: Option<ProjectSourceEdit>,
        cx: &mut Context<Self>,
    ) {
        let source_edit = normalize_source_edit(source);
        apply_dir_metadata(&mut config, &input, source_edit.as_ref());
        let api_count = config.apis.len();

        if let Some(desktop) = self.desktop.clone()
            && input.owner.is_some()
        {
            return self.create_team_project_from_dir(desktop, input, config, source_edit, cx);
        }

        let storage = self.storage.clone();
        let src_for_create = source_edit.clone();
        let call: StoreFuture<cyberapi_core::model::Collection> = Box::pin(async move {
            let collection = storage.collections().create(input).await?;
            storage.tree().replace(collection.id.clone(), config, None).await?;
            if let Some(src) = &src_for_create
                && let Some(url) = &src.url
            {
                let mut prefs = storage
                    .prefs()
                    .workspace(collection.id.clone())
                    .await
                    .unwrap_or_default();
                apply_source_prefs(&mut prefs, None, Some(url), src.auto_sync, src.interval_minutes, &[]);
                storage.prefs().set_workspace(collection.id.clone(), prefs).await?;
            }
            storage.collections().get(collection.id).await
        });

        run_store(cx, call, move |this, result, cx| match result {
            Ok(collection) => {
                this.listed.push(collection.clone());
                this.api_counts
                    .get_or_insert_with(BTreeMap::new)
                    .insert(collection.id.clone(), api_count);
                this.show();
                this.reload_sources(cx);
                cx.emit(DashboardEvent::Created(collection, None));
                cx.notify();
            }
            Err(error) => cx.emit(DashboardEvent::Failed(error)),
        });
    }

    fn create_team_project_from_dir(
        &mut self,
        desktop: Desktop,
        input: NewCollection,
        config: ProjectConfig,
        source_edit: Option<ProjectSourceEdit>,
        cx: &mut Context<Self>,
    ) {
        let local = self.storage.clone();
        let srv = desktop.server.clone();
        let call: StoreFuture<cyberapi_core::model::Collection> = Box::pin(async move {
            let made = srv.collections().create(input).await?;
            srv.tree().replace(made.id.clone(), config, None).await?;
            if let Some(src) = &source_edit
                && let Some(url) = &src.url
            {
                let mut prefs = local.prefs().workspace(made.id.clone()).await.unwrap_or_default();
                apply_source_prefs(&mut prefs, None, Some(url), src.auto_sync, src.interval_minutes, &[]);
                let _ = local.prefs().set_workspace(made.id.clone(), prefs).await;
            }
            srv.collections().get(made.id).await
        });

        run_store(cx, call, move |this, result, cx| match result {
            Ok(refreshed) => {
                this.pull(desktop, vec![refreshed.clone()], Some((refreshed, None)), cx);
            }
            Err(error) => cx.emit(DashboardEvent::Failed(error)),
        });
    }
}

fn normalize_source_edit(source: Option<ProjectSourceEdit>) -> Option<ProjectSourceEdit> {
    source.and_then(|mut source| {
        source.url = source
            .url
            .map(|url| url.trim().to_string())
            .filter(|url| !url.is_empty());
        (source.url.is_some() || source.public_docs == Some(true)).then_some(source)
    })
}

fn apply_dir_metadata(config: &mut ProjectConfig, input: &NewCollection, source_edit: Option<&ProjectSourceEdit>) {
    config.name = input.name.clone();
    config.description = input.description.clone();
    let Some(src) = source_edit else {
        return;
    };
    if let Some(public) = src.public_docs {
        config.settings.public_docs = public;
    }
    if let Some(url) = &src.url {
        let keep_folder = config
            .settings
            .source
            .as_ref()
            .filter(|existing| &existing.url == url)
            .and_then(|existing| existing.folder.clone());
        config.settings.source = Some(ImportSource {
            url: url.clone(),
            folder: keep_folder,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::states::{AppStore, DashboardEvent};
    use cyberapi_core::model::{ApiSetting, Environment, HttpMethod, HttpRequest, Variable, VariableCategory};
    use cyberapi_core::{CollectionId, EnvironmentId, ItemId, VariableId};
    use cyberapi_http::NativeEngine;
    use cyberapi_store::MemoryStore;
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::sync::{Arc, Mutex};

    #[gpui_kit::test]
    async fn create_from_dir_writes_project_tree_variables_and_emits_created(cx: &mut TestAppContext) {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("runtime"),
        );
        let store = MemoryStore::new();
        let storage = store.storage();
        let created_ids: Arc<Mutex<Vec<CollectionId>>> = Arc::default();

        let dashboard = cx.update(|cx| {
            gpui_kit::init(cx);
            let engine = Arc::new(NativeEngine::new(
                runtime.handle().clone(),
                cyberapi_http::TargetPolicy::Anywhere,
            ));
            AppStore::for_test(storage.clone(), engine, cx);
            let ds = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
            let created_ref = created_ids.clone();
            cx.subscribe(&ds, move |_, event, _| {
                if let DashboardEvent::Created(collection, _) = event {
                    created_ref.lock().expect("lock").push(collection.id.clone());
                }
            })
            .detach();
            ds
        });
        cx.run_until_parked();

        let placeholder = CollectionId::new("01JOLD00000000000000000001");
        let env_id = EnvironmentId::new("01JENVNEW00000000000000001");
        let api_id = ItemId::new("01JAPINEW00000000000000001");
        let var_id = VariableId::new("01JVARNEW00000000000000001");
        let config = ProjectConfig {
            name: "Should Be Replaced".into(),
            apis: vec![ApiSetting {
                id: api_id.clone(),
                collection: placeholder.clone(),
                name: "Health".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://example.com/health".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec![api_id.clone()],
            environments: vec![Environment {
                id: env_id.clone(),
                collection: placeholder.clone(),
                name: "Prod".into(),
                created_at: Default::default(),
                updated_at: Default::default(),
            }],
            variables: vec![Variable {
                id: var_id,
                collection: placeholder,
                category: VariableCategory::Environment,
                name: "BASE".into(),
                value: "https://prod.example.com".into(),
                enabled: true,
                environment: Some(env_id.clone()),
                created_at: Default::default(),
                updated_at: Default::default(),
            }],
            ..Default::default()
        };

        dashboard.update(cx, |ds, cx| {
            ds.create_from_dir(
                NewCollection {
                    name: "Imported Dir Project".into(),
                    description: "Created cleanly".into(),
                    ..Default::default()
                },
                config,
                None,
                cx,
            );
        });
        cx.run_until_parked();

        let new_id = created_ids.lock().expect("lock").pop().expect("created event");
        let saved = storage.tree().config(new_id.clone()).await.expect("saved config");
        assert_eq!(saved.config.name, "Imported Dir Project");
        assert_eq!(saved.config.description, "Created cleanly");
        assert_eq!(saved.config.apis.len(), 1);
        assert_eq!(saved.config.apis[0].id, api_id);
        assert_eq!(saved.config.environments.len(), 1);
        assert_eq!(dashboard.read_with(cx, |ds, _| ds.api_count(&new_id)), Some(1));
    }
}
