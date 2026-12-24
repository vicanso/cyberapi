//! API config copy, code snippet generation, workspace export, and Markdown documentation export.

use super::{MarkdownScope, WorkspaceEvent, WorkspaceState};
use cyberapi_core::ItemId;
use cyberapi_core::code::CodeTarget;
use cyberapi_core::export::ExportFormat;
use cyberapi_core::model::{HttpMethod, HttpRequest, Variable};
use cyberapi_core::template::Answers;
use cyberapi_service::Sender;
use gpui_kit::{App, AppContext as _, Context};

impl WorkspaceState {
    /// F3.9: the API's record as JSON, which an import reads back.
    pub fn api_config(&self, id: &ItemId) -> Option<String> {
        let api = self.data.apis.iter().find(|api| &api.id == id)?;
        Some(cyberapi_core::import::api_config(api))
    }

    /// F3.9: `id`'s record, once its request has been read, for the clipboard.
    pub fn copy_api_config(&mut self, id: ItemId, cx: &mut Context<Self>) {
        self.with_bodies(
            vec![id.clone()],
            Box::new(move |this, cx| {
                if let Some(text) = this.api_config(&id) {
                    cx.emit(WorkspaceEvent::ApiConfig(text));
                }
            }),
            cx,
        );
    }

    /// The method of the API `id`.
    pub fn api_method(&self, id: &ItemId) -> Option<HttpMethod> {
        self.data
            .apis
            .iter()
            .find(|api| &api.id == id)
            .map(|api| api.request.method)
    }

    /// F3.9 / F7.8 / #69: the API as code, prepared as sending would
    /// prepare its stored request.
    pub fn copy_code(&mut self, id: &ItemId, target: CodeTarget, cx: &mut Context<Self>) {
        if !self.is_scratch(id) && !self.loaded.contains_key(id) {
            let id = id.clone();
            self.with_bodies(
                vec![id.clone()],
                Box::new(move |this, cx| this.copy_code(&id, target, cx)),
                cx,
            );
            return;
        }
        let Some(api) = self.data.apis.iter().find(|api| &api.id == id) else {
            return;
        };
        let sender = Sender {
            inherited: self.inherited(id),
            environment: self.current_environment().cloned(),
            secrets: self.secrets(),
            runtime: self.runtime_values(),
            ..self.sender.clone()
        };
        let answers = Answers {
            file: None,
            prompts: crate::states::api::typed_prompts(&self.collection.id, cx),
        };
        let call = cyberapi_service::code(sender, self.collection.id.clone(), api.request.clone(), answers, target);
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(call).await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(code) => cx.emit(WorkspaceEvent::Code(target, code)),
                Err(failure) => cx.emit(WorkspaceEvent::CurlFailed(crate::i18n::send_failure(&failure))),
            });
        })
        .detach();
    }

    /// F11.1 / F11.2, B1, B2: the project, or a folder with what is in it,
    /// in `format`, and the file name it is saved as. A Postman collection
    /// takes the variables every environment shares; an OpenAPI document
    /// reads its servers in the reader's environment.
    /// Reads the requests the export names, then tells the view.
    /// F11.1 / F11.2: the project, or a folder with what is under it, in
    /// CyberAPI's format, and the file name it is saved as.
    pub fn export_ready(&mut self, folder: Option<ItemId>, format: ExportFormat, cx: &mut Context<Self>) {
        if format == ExportFormat::Directory {
            self.export_dir_ready(cx);
            return;
        }
        let ids = self.apis_in(folder.as_ref());
        self.with_bodies(
            ids,
            Box::new(move |this, cx| {
                let (name, text) = this.export(folder.as_ref(), format);
                cx.emit(WorkspaceEvent::ExportReady { name, text });
            }),
            cx,
        );
    }

    pub fn export(&self, folder: Option<&ItemId>, format: ExportFormat) -> (String, String) {
        let name = folder
            .and_then(|id| self.tree.get(id))
            .map(|node| node.name().to_string())
            .unwrap_or_else(|| self.collection.name.clone());
        let pairs = |variables: Vec<&Variable>| -> Vec<(String, String)> {
            variables
                .into_iter()
                .map(|variable| (variable.name.clone(), variable.value.clone()))
                .collect()
        };
        match format {
            ExportFormat::CyberApi | ExportFormat::Directory => (
                format!("cyberapi-{name}.json"),
                match folder {
                    None => cyberapi_core::import::export_project(&self.data, &name, &self.environment, &self.named),
                    Some(_) => cyberapi_core::import::export(&self.data, folder),
                },
            ),
            ExportFormat::Postman => {
                let shared = pairs(
                    self.environment
                        .iter()
                        .filter(|variable| variable.enabled && variable.environment.is_none())
                        .collect(),
                );
                (
                    format!("{name}.postman_collection.json"),
                    cyberapi_core::export::postman(&self.data, folder, &name, &shared),
                )
            }
            ExportFormat::OpenApi => {
                // As the project keeps them: a secret one's value is no one's
                // to export (D3).
                let effective: Vec<Variable> = self
                    .in_environment(&self.environment)
                    .into_iter()
                    .filter(|variable| variable.enabled)
                    .collect();
                (
                    format!("{name}.openapi.yaml"),
                    cyberapi_core::export::openapi(&self.data, folder, &name, &pairs(effective.iter().collect())),
                )
            }
            ExportFormat::Har => {
                let effective_env: Vec<Variable> = self
                    .in_environment(&self.environment)
                    .into_iter()
                    .filter(|variable| variable.enabled && !self.is_secret(&variable.id))
                    .collect();
                let effective_headers: Vec<Variable> = self
                    .global_headers()
                    .into_iter()
                    .filter(|variable| variable.enabled && !self.is_secret(&variable.id))
                    .collect();
                (
                    format!("{name}.har"),
                    cyberapi_core::export::har(
                        &self.data,
                        folder,
                        &pairs(effective_env.iter().collect()),
                        &pairs(effective_headers.iter().collect()),
                    ),
                )
            }
            ExportFormat::Http => {
                let mut vars: Vec<Variable> = self
                    .in_environment(&self.environment)
                    .into_iter()
                    .filter(|variable| variable.enabled && !self.is_secret(&variable.id))
                    .collect();
                for custom in self.in_environment(&self.custom) {
                    if custom.enabled
                        && !self.is_secret(&custom.id)
                        && !vars.iter().any(|existing| existing.name == custom.name)
                    {
                        vars.push(custom);
                    }
                }
                let effective_headers: Vec<Variable> = self
                    .global_headers()
                    .into_iter()
                    .filter(|variable| variable.enabled && !self.is_secret(&variable.id))
                    .collect();
                (
                    format!("{name}.http"),
                    cyberapi_core::export::http_file(
                        &self.data,
                        folder,
                        &pairs(vars.iter().collect()),
                        &pairs(effective_headers.iter().collect()),
                    ),
                )
            }
            ExportFormat::Html => {
                // F17: standalone single-file HTML docs; secrets stay empty/masked.
                let variables = self.doc_variables();
                let html = match folder {
                    Some(id) => cyberapi_core::html_docs::render_folder(
                        &self.collection,
                        &self.data,
                        id,
                        &self.named,
                        &variables,
                    ),
                    None => cyberapi_core::html_docs::render(&self.collection, &self.data, &self.named, &variables),
                };
                (format!("{name}.html"), html)
            }
            ExportFormat::Markdown => {
                // R3 / F17: standalone Markdown docs; secrets stay masked.
                let variables = self.doc_variables();
                let md = match folder {
                    Some(id) => cyberapi_core::markdown_docs::render_folder(
                        &self.collection,
                        &self.data,
                        id,
                        &self.named,
                        &variables,
                    ),
                    None => cyberapi_core::markdown_docs::render(&self.collection, &self.data, &self.named, &variables),
                };
                (format!("{name}.md"), md)
            }
        }
    }

    pub(super) fn doc_variables(&self) -> Vec<Variable> {
        self.environment
            .iter()
            .chain(self.custom.iter())
            .chain(self.global_headers.iter())
            .cloned()
            .map(|mut variable| {
                if self.is_secret(&variable.id) {
                    variable.value.clear();
                }
                variable
            })
            .collect()
    }

    /// R3: renders one API (using the editor's live request) as standalone LLM-friendly
    /// Markdown with Base URL environments, inherited headers/auth, and secrets masked.
    pub fn export_api_markdown(&self, id: &ItemId, request: &HttpRequest) -> String {
        let name = self
            .tree
            .get(id)
            .map(|node| node.name().to_string())
            .or_else(|| self.tabs().into_iter().find(|tab| &tab.id == id).map(|tab| tab.name))
            .unwrap_or_default();
        let api = cyberapi_core::model::ApiSetting {
            id: id.clone(),
            name,
            request: request.clone(),
            ..Default::default()
        };
        let variables = self.doc_variables();
        cyberapi_core::markdown_docs::render_api_with_envs(&self.data, &api, &self.named, &variables)
    }

    pub(super) fn tree_data_with_live_requests(&self, cx: &App) -> cyberapi_core::tree::TreeData {
        let mut data = self.data.clone();
        for api in &mut data.apis {
            if let Some(open) = self.kept.get(&api.id) {
                api.request = open.read(cx).request().clone();
            }
        }
        data
    }

    /// Copies standalone LLM-friendly Markdown for a single API (loading its body if needed).
    pub fn copy_api_markdown(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if let Some(open) = self.kept.get(&id) {
            let md = self.export_api_markdown(&id, open.read(cx).request());
            cx.emit(WorkspaceEvent::Markdown(MarkdownScope::Api, md));
            return;
        }
        if !self.is_scratch(&id) && !self.loaded.contains_key(&id) {
            self.with_bodies(
                vec![id.clone()],
                Box::new(move |this, cx| this.copy_api_markdown(id, cx)),
                cx,
            );
            return;
        }
        let Some(request) = self
            .data
            .apis
            .iter()
            .find(|api| api.id == id)
            .map(|api| api.request.clone())
        else {
            return;
        };
        let md = self.export_api_markdown(&id, &request);
        cx.emit(WorkspaceEvent::Markdown(MarkdownScope::Api, md));
    }

    /// Copies standalone GitHub-Flavored Markdown documentation for a folder subtree.
    pub fn copy_folder_markdown(&mut self, folder: ItemId, cx: &mut Context<Self>) {
        let ids = self.apis_in(Some(&folder));
        if !self.bodies_present(&ids) {
            self.with_bodies(ids, Box::new(move |this, cx| this.copy_folder_markdown(folder, cx)), cx);
            return;
        }
        let data = self.tree_data_with_live_requests(cx);
        let variables = self.doc_variables();
        let md = cyberapi_core::markdown_docs::render_folder(&self.collection, &data, &folder, &self.named, &variables);
        cx.emit(WorkspaceEvent::Markdown(MarkdownScope::Folder, md));
    }

    /// Copies standalone GitHub-Flavored Markdown documentation for the full project.
    pub fn copy_project_markdown(&mut self, cx: &mut Context<Self>) {
        let ids = self.apis_in(None);
        if !self.bodies_present(&ids) {
            self.with_bodies(ids, Box::new(move |this, cx| this.copy_project_markdown(cx)), cx);
            return;
        }
        let data = self.tree_data_with_live_requests(cx);
        let variables = self.doc_variables();
        let md = cyberapi_core::markdown_docs::render(&self.collection, &data, &self.named, &variables);
        cx.emit(WorkspaceEvent::Markdown(MarkdownScope::Project, md));
    }
}
