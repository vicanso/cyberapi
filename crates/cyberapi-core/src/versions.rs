//! G8: what changed between two versions of a project (`sync::ProjectConfig`)
//! — a version the server kept and the project now, or the version after
//! it: the folders and APIs added, removed, renamed, moved or edited, told
//! apart by their ids; the variables and environments likewise; and whether
//! the project's name, description, settings or order changed. An edited
//! API's request is compared line by line as [`request_text`] writes it.

use crate::model::{HttpMethod, HttpRequest, VariableCategory};
use crate::monitor::ChannelKind;
use crate::sync::ProjectConfig;
use crate::{CollectionId, EnvironmentId, ItemId, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

/// What became of something both versions could have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Removed,
    /// In both: renamed (from the name it had), moved to another folder,
    /// or edited — an API's request, a folder's settings, a variable's
    /// value or state.
    Changed {
        renamed_from: Option<String>,
        moved: bool,
        edited: bool,
    },
}

/// A folder or an API that changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemChange {
    pub id: ItemId,
    /// Its name in the newer version; the older's when it was removed.
    pub name: String,
    pub folder: bool,
    pub change: Change,
}

/// A variable or a named environment that changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedChange {
    pub name: String,
    /// A variable's category; `None` for an environment.
    pub category: Option<VariableCategory>,
    /// The environment a variable is in, by name; `None` for the shared
    /// layer, and for an environment itself.
    pub environment: Option<String>,
    pub change: Change,
}

/// What changed from one version to the other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectChanges {
    /// The project's former name, when it was renamed.
    pub renamed_from: Option<String>,
    pub description: bool,
    /// How it signs in, which variables are secret, its source…
    pub settings: bool,
    /// Folders first, then APIs: those of the newer version in its order,
    /// then those removed.
    pub items: Vec<ItemChange>,
    pub variables: Vec<NamedChange>,
    pub environments: Vec<NamedChange>,
    pub run_plans: Vec<NamedChange>,
    pub schemas: Vec<NamedChange>,
    /// Items in the same folders as before, put in another order.
    pub reordered: bool,
}

/// Counts of G8 changes produced by a single server project sync (R16a).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSummary {
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub moved: usize,
    pub total: usize,
}

impl ChangeSummary {
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }
}

impl ProjectChanges {
    /// Nothing changed.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Aggregates item, variable, environment, and project metadata changes into R16a counts.
    pub fn summary(&self) -> ChangeSummary {
        let mut added = 0usize;
        let mut removed = 0usize;
        let mut modified = 0usize;
        let mut moved = 0usize;
        let all = self
            .items
            .iter()
            .map(|item| &item.change)
            .chain(self.variables.iter().map(|var| &var.change))
            .chain(self.environments.iter().map(|env| &env.change))
            .chain(self.run_plans.iter().map(|plan| &plan.change))
            .chain(self.schemas.iter().map(|schema| &schema.change));
        for change in all {
            match change {
                Change::Added => added += 1,
                Change::Removed => removed += 1,
                Change::Changed {
                    renamed_from,
                    moved: is_moved,
                    edited,
                } => {
                    if *is_moved {
                        moved += 1;
                    }
                    if *edited || renamed_from.is_some() {
                        modified += 1;
                    }
                }
            }
        }
        modified +=
            usize::from(self.renamed_from.is_some()) + usize::from(self.description) + usize::from(self.settings);
        moved += usize::from(self.reordered);
        ChangeSummary {
            added,
            removed,
            modified,
            moved,
            total: added + removed + modified + moved,
        }
    }
}

/// Server-project sync summary delivered to notification channels (R16a).
#[derive(Clone, Debug)]
pub struct ProjectChangeAlert<'a> {
    pub project_id: &'a CollectionId,
    pub project_name: &'a str,
    pub actor: &'a str,
    pub revision: u64,
    pub version_id: Option<&'a str>,
    pub synced_at: Timestamp,
    pub summary: ChangeSummary,
    pub compare_url: Option<&'a str>,
}

/// Formats an R16a project sync notification payload for each [`ChannelKind`].
pub fn format_project_change_alert(alert: &ProjectChangeAlert<'_>, kind: ChannelKind) -> Value {
    if kind == ChannelKind::Webhook {
        return json!({
            "event": "project.synced",
            "project": { "id": alert.project_id, "name": alert.project_name },
            "actor": alert.actor,
            "revision": alert.revision,
            "versionId": alert.version_id,
            "syncedAt": alert.synced_at.to_rfc3339(),
            "summary": {
                "total": alert.summary.total,
                "added": alert.summary.added,
                "removed": alert.summary.removed,
                "modified": alert.summary.modified,
                "moved": alert.summary.moved,
            },
            "url": alert.compare_url,
        });
    }

    let unit = if alert.summary.total == 1 { "change" } else { "changes" };
    let mut lines = vec![
        format!(
            "[CyberAPI] {} synced {} {} in {} (r{})",
            alert.actor, alert.summary.total, unit, alert.project_name, alert.revision
        ),
        format!(
            "Changes: +{} added, -{} removed, ~{} modified, ->{} moved",
            alert.summary.added, alert.summary.removed, alert.summary.modified, alert.summary.moved
        ),
    ];
    if let Some(url) = alert.compare_url {
        lines.push(format!("Compare: {url}"));
    }
    let text = lines.join("\n");
    match kind {
        ChannelKind::Slack => json!({ "text": text }),
        ChannelKind::Feishu => json!({ "msg_type": "text", "content": { "text": text } }),
        ChannelKind::DingTalk => json!({
            "msgtype": "markdown",
            "markdown": {
                "title": format!("[CyberAPI] {} (r{})", alert.project_name, alert.revision),
                "text": text,
            }
        }),
        ChannelKind::WeCom => json!({
            "msgtype": "markdown",
            "markdown": { "content": text }
        }),
        ChannelKind::Webhook => Value::Null,
    }
}

/// An API's request as two of them are compared: its JSON, indented —
/// but for its body, its description and its examples, each written out
/// below it a line at a time, so a change inside one is a line of its own
/// (BUG-20). A gRPC call's definitions are told by their size and hash.
pub fn request_text(request: &HttpRequest) -> String {
    let rest = HttpRequest {
        body: String::new(),
        description: String::new(),
        examples: Vec::new(),
        request_schema: None,
        pre_request_script: String::new(),
        post_response_script: String::new(),
        ..request.clone()
    };
    let mut text = serde_json::to_value(&rest)
        .map(|json| crate::format::json(&json))
        .unwrap_or_default();
    let mut part = |title: &str, body: &str| {
        if !body.trim().is_empty() {
            text += &format!("\n--- {title} ---\n{}", body.trim_end());
        }
    };
    match request.method {
        HttpMethod::Grpc => {
            let call = crate::grpc::GrpcBody::read(&request.body);
            let told = format!(
                "service: {}\nmethod: {}\nsource: {}\ndefinitions: {}",
                call.service,
                call.method,
                call.source,
                summed(&call.descriptors)
            );
            part("call", &told);
            part("message", &indented(&call.message));
        }
        _ if request.content_type == crate::model::ContentType::Binary => part(
            "body",
            crate::send::binary_display_path(&request.body).unwrap_or(&request.body),
        ),
        _ if request.content_type == crate::model::ContentType::GraphQl => {
            let body = crate::graphql::GraphQlBody::read(&request.body);
            part("query", &body.query);
            part("variables", &indented(&body.variables));
            part("operation", &body.operation_name);
        }
        _ => part("body", &indented(&request.body)),
    }
    part("description", &request.description);
    part("pre-request script", &request.pre_request_script);
    part("post-response script", &request.post_response_script);
    if let Some(schema) = &request.request_schema {
        part("request schema", &indented(schema));
    }
    for example in &request.examples {
        let headers: String = example
            .headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\n"))
            .collect();
        let told = format!("{}\n{headers}\n{}", example.status, indented(&example.body));
        part(&format!("example: {}", example.name), &told);
    }
    text
}

/// `text` indented as JSON, when it is; as it is otherwise.
fn indented(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|json| crate::format::json(&json))
        .unwrap_or_else(|_| text.to_string())
}

/// What base64 `text` holds, told by its size and hash: a gRPC call's
/// definitions, too long a line to compare.
fn summed(text: &str) -> String {
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(text.as_bytes());
    let short: String = hash.iter().take(6).map(|byte| format!("{byte:02x}")).collect();
    format!("{} characters, sha256 {short}…", text.len())
}

/// Each item's folder (`None` the top level).
fn parents(config: &ProjectConfig) -> HashMap<&ItemId, &ItemId> {
    config
        .folders
        .iter()
        .flat_map(|folder| folder.children.iter().map(move |child| (child, &folder.id)))
        .collect()
}

/// What `items_old` became in `items_new`, by id, with what tells each
/// one: its id, its name, and whether its content is the same.
fn compared<T>(
    old: &[T],
    new: &[T],
    id: fn(&T) -> &ItemId,
    name: fn(&T) -> &str,
    same: fn(&T, &T) -> bool,
    moved: impl Fn(&ItemId) -> bool,
    folder: bool,
) -> Vec<ItemChange> {
    let older: HashMap<&ItemId, &T> = old.iter().map(|item| (id(item), item)).collect();
    let mut changes = Vec::new();
    for item in new {
        let change = match older.get(id(item)) {
            None => Some(Change::Added),
            Some(was) => {
                let renamed_from = (name(was) != name(item)).then(|| name(was).to_string());
                let (moved, edited) = (moved(id(item)), !same(was, item));
                (renamed_from.is_some() || moved || edited).then_some(Change::Changed {
                    renamed_from,
                    moved,
                    edited,
                })
            }
        };
        if let Some(change) = change {
            changes.push(ItemChange {
                id: id(item).clone(),
                name: name(item).to_string(),
                folder,
                change,
            });
        }
    }
    let newer: Vec<&ItemId> = new.iter().map(id).collect();
    for item in old {
        if !newer.contains(&id(item)) {
            changes.push(ItemChange {
                id: id(item).clone(),
                name: name(item).to_string(),
                folder,
                change: Change::Removed,
            });
        }
    }
    changes
}

/// What changed from `old` to `new`.
pub fn changes(old: &ProjectConfig, new: &ProjectConfig) -> ProjectChanges {
    let (parents_old, parents_new) = (parents(old), parents(new));
    let moved = |id: &ItemId| parents_old.get(id) != parents_new.get(id);
    let mut items = compared(
        &old.folders,
        &new.folders,
        |folder| &folder.id,
        |folder| folder.name.as_str(),
        |was, now| was.settings == now.settings,
        moved,
        true,
    );
    items.extend(compared(
        &old.apis,
        &new.apis,
        |api| &api.id,
        |api| api.name.as_str(),
        |was, now| was.request == now.request,
        moved,
        false,
    ));
    // The same items under each folder, in another order.
    let order_of = |config: &ProjectConfig| -> HashMap<Option<ItemId>, Vec<ItemId>> {
        let mut orders: HashMap<Option<ItemId>, Vec<ItemId>> = config
            .folders
            .iter()
            .map(|folder| (Some(folder.id.clone()), folder.children.clone()))
            .collect();
        orders.insert(None, config.top_order.clone());
        orders
    };
    let (orders_old, orders_new) = (order_of(old), order_of(new));
    let reordered = orders_new.iter().any(|(folder, order)| {
        orders_old.get(folder).is_some_and(|before| {
            let kept: Vec<&ItemId> = order.iter().filter(|id| before.contains(id)).collect();
            let was: Vec<&ItemId> = before.iter().filter(|id| order.contains(id)).collect();
            kept != was
        })
    });

    let variables = diff_variables(old, new);
    let environments = diff_environments(old, new);
    let (run_plans, plans_reordered) = diff_run_plans(old, new);
    let schemas = diff_schemas(old, new);
    let settings_without_diffed = |settings: &crate::model::ProjectSettings| crate::model::ProjectSettings {
        run_plans: Vec::new(),
        schemas: Default::default(),
        ..settings.clone()
    };
    let other_settings_changed = settings_without_diffed(&old.settings) != settings_without_diffed(&new.settings);

    ProjectChanges {
        renamed_from: (old.name != new.name).then(|| old.name.clone()),
        description: old.description != new.description,
        settings: other_settings_changed || plans_reordered,
        items,
        variables,
        environments,
        run_plans,
        schemas,
        reordered,
    }
}

fn diff_variables(old: &ProjectConfig, new: &ProjectConfig) -> Vec<NamedChange> {
    let environment_name = |config: &ProjectConfig, id: &Option<EnvironmentId>| {
        id.as_ref().map(|id| {
            config
                .environments
                .iter()
                .find(|environment| &environment.id == id)
                .map_or_else(|| id.to_string(), |environment| environment.name.clone())
        })
    };
    let mut variables = Vec::new();
    for variable in &new.variables {
        let change = match old.variables.iter().find(|was| was.id == variable.id) {
            None => Some(Change::Added),
            Some(was) => {
                let renamed_from = (was.name != variable.name).then(|| was.name.clone());
                let moved = was.environment != variable.environment || was.category != variable.category;
                let edited = was.value != variable.value || was.enabled != variable.enabled;
                (renamed_from.is_some() || moved || edited).then_some(Change::Changed {
                    renamed_from,
                    moved,
                    edited,
                })
            }
        };
        if let Some(change) = change {
            variables.push(NamedChange {
                name: variable.name.clone(),
                category: Some(variable.category),
                environment: environment_name(new, &variable.environment),
                change,
            });
        }
    }
    for variable in &old.variables {
        if !new.variables.iter().any(|now| now.id == variable.id) {
            variables.push(NamedChange {
                name: variable.name.clone(),
                category: Some(variable.category),
                environment: environment_name(old, &variable.environment),
                change: Change::Removed,
            });
        }
    }
    variables
}

fn diff_environments(old: &ProjectConfig, new: &ProjectConfig) -> Vec<NamedChange> {
    let mut environments = Vec::new();
    for environment in &new.environments {
        let change = match old.environments.iter().find(|was| was.id == environment.id) {
            None => Some(Change::Added),
            Some(was) if was.name != environment.name => Some(Change::Changed {
                renamed_from: Some(was.name.clone()),
                moved: false,
                edited: false,
            }),
            Some(_) => None,
        };
        if let Some(change) = change {
            environments.push(NamedChange {
                name: environment.name.clone(),
                category: None,
                environment: None,
                change,
            });
        }
    }
    for environment in &old.environments {
        if !new.environments.iter().any(|now| now.id == environment.id) {
            environments.push(NamedChange {
                name: environment.name.clone(),
                category: None,
                environment: None,
                change: Change::Removed,
            });
        }
    }
    environments
}

fn diff_run_plans(old: &ProjectConfig, new: &ProjectConfig) -> (Vec<NamedChange>, bool) {
    let mut run_plans = Vec::new();
    for plan in &new.settings.run_plans {
        let change = match old.settings.run_plans.iter().find(|was| was.id == plan.id) {
            None => Some(Change::Added),
            Some(was) => {
                let renamed_from = (was.name != plan.name).then(|| was.name.clone());
                let edited = was.description != plan.description
                    || was.steps != plan.steps
                    || was.delay_ms != plan.delay_ms
                    || was.retries != plan.retries
                    || was.bail != plan.bail;
                (renamed_from.is_some() || edited).then_some(Change::Changed {
                    renamed_from,
                    moved: false,
                    edited,
                })
            }
        };
        if let Some(change) = change {
            run_plans.push(NamedChange {
                name: plan.name.clone(),
                category: None,
                environment: None,
                change,
            });
        }
    }
    for plan in &old.settings.run_plans {
        if !new.settings.run_plans.iter().any(|now| now.id == plan.id) {
            run_plans.push(NamedChange {
                name: plan.name.clone(),
                category: None,
                environment: None,
                change: Change::Removed,
            });
        }
    }
    let plans_reordered = run_plans.is_empty() && old.settings.run_plans != new.settings.run_plans;
    (run_plans, plans_reordered)
}

fn diff_schemas(old: &ProjectConfig, new: &ProjectConfig) -> Vec<NamedChange> {
    let mut schemas = Vec::new();
    for (name, now) in &new.settings.schemas {
        let change = match old.settings.schemas.get(name) {
            None => Some(Change::Added),
            Some(was) if was != now => Some(Change::Changed {
                renamed_from: None,
                moved: false,
                edited: true,
            }),
            Some(_) => None,
        };
        if let Some(change) = change {
            schemas.push(NamedChange {
                name: name.clone(),
                category: None,
                environment: None,
                change,
            });
        }
    }
    for name in old.settings.schemas.keys() {
        if !new.settings.schemas.contains_key(name) {
            schemas.push(NamedChange {
                name: name.clone(),
                category: None,
                environment: None,
                change: Change::Removed,
            });
        }
    }
    schemas
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApiSetting, Environment, Folder, FolderSettings, HttpMethod, Variable};
    use pretty_assertions::assert_eq;

    fn api(id: &str, name: &str, uri: &str) -> ApiSetting {
        ApiSetting {
            id: id.into(),
            name: name.into(),
            request: HttpRequest {
                uri: uri.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn folder(id: &str, name: &str, children: &[&str]) -> Folder {
        Folder {
            id: id.into(),
            name: name.into(),
            children: children.iter().map(|child| ItemId::from(*child)).collect(),
            ..Default::default()
        }
    }

    fn variable(id: &str, name: &str, value: &str) -> Variable {
        Variable {
            id: id.into(),
            collection: "c".into(),
            category: VariableCategory::Environment,
            name: name.into(),
            value: value.into(),
            enabled: true,
            environment: None,
            created_at: Default::default(),
            updated_at: Default::default(),
        }
    }

    fn old() -> ProjectConfig {
        ProjectConfig {
            name: "shop".into(),
            folders: vec![folder("f-users", "users", &["a-list", "a-one"])],
            apis: vec![
                api("a-list", "list", "/users"),
                api("a-one", "one", "/users/{id}"),
                api("a-login", "login", "/login"),
            ],
            top_order: vec!["f-users".into(), "a-login".into()],
            variables: vec![variable("v-host", "HOST", "a"), variable("v-token", "TOKEN", "t")],
            environments: vec![Environment {
                id: "e-dev".into(),
                name: "dev".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn the_same_project_has_no_changes() {
        assert!(changes(&old(), &old()).is_empty());
    }

    #[test]
    fn items_are_told_apart_by_their_ids() {
        let mut new = old();
        new.name = "store".into();
        // Renamed and moved out of `users`; edited; removed; added.
        new.folders = vec![Folder {
            settings: FolderSettings {
                description: "people".into(),
                ..Default::default()
            },
            ..folder("f-users", "users", &["a-list"])
        }];
        new.apis = vec![
            api("a-list", "list", "/users?page=1"),
            api("a-one", "get one", "/users/{id}"),
            api("a-new", "logout", "/logout"),
        ];
        new.apis[2].request.method = HttpMethod::Post;
        new.top_order = vec!["a-one".into(), "f-users".into(), "a-new".into()];
        new.variables = vec![variable("v-host", "HOST", "b"), variable("v-key", "KEY", "k")];
        new.environments[0].name = "develop".into();
        let found = changes(&old(), &new);
        assert_eq!(found.renamed_from.as_deref(), Some("shop"));
        assert!(!found.description && !found.settings);
        let items: Vec<(&str, &Change)> = found
            .items
            .iter()
            .map(|item| (item.name.as_str(), &item.change))
            .collect();
        assert_eq!(
            items,
            [
                (
                    "users",
                    &Change::Changed {
                        renamed_from: None,
                        moved: false,
                        edited: true
                    }
                ),
                (
                    "list",
                    &Change::Changed {
                        renamed_from: None,
                        moved: false,
                        edited: true
                    }
                ),
                (
                    "get one",
                    &Change::Changed {
                        renamed_from: Some("one".into()),
                        moved: true,
                        edited: false
                    }
                ),
                ("logout", &Change::Added),
                ("login", &Change::Removed),
            ]
        );
        let variables: Vec<(&str, &Change)> = found
            .variables
            .iter()
            .map(|variable| (variable.name.as_str(), &variable.change))
            .collect();
        assert_eq!(
            variables,
            [
                (
                    "HOST",
                    &Change::Changed {
                        renamed_from: None,
                        moved: false,
                        edited: true
                    }
                ),
                ("KEY", &Change::Added),
                ("TOKEN", &Change::Removed),
            ]
        );
        assert_eq!(
            found.environments,
            [NamedChange {
                name: "develop".into(),
                category: None,
                environment: None,
                change: Change::Changed {
                    renamed_from: Some("dev".into()),
                    moved: false,
                    edited: false
                },
            }]
        );
        assert!(!found.reordered, "what moved is told as moved, not as reordered");
    }

    #[test]
    fn the_same_items_in_another_order_are_reordered() {
        let mut new = old();
        new.folders[0].children.reverse();
        let found = changes(&old(), &new);
        assert!(found.reordered);
        assert!(found.items.is_empty());
    }

    #[test]
    fn a_request_is_compared_as_indented_json() {
        let text = request_text(&api("a", "a", "/users").request);
        assert!(text.contains("\n    \"uri\": \"/users\""), "{text}");
    }

    /// BUG-20: a change inside a body, a description or an example is a
    /// line of its own; a gRPC call's definitions are not a line at all.
    #[test]
    fn a_requests_long_parts_are_compared_a_line_at_a_time() {
        use crate::model::Example;
        let request = |id: u32, note: &str| HttpRequest {
            body: format!(r#"{{"user": "ann", "id": {id}, "tags": ["a", "b"]}}"#),
            description: format!("Signs in.\n{note}"),
            examples: vec![Example {
                name: "ok".into(),
                status: 200,
                headers: vec![("content-type".into(), "application/json".into())],
                body: format!(r#"{{"id": {id}}}"#),
            }],
            ..Default::default()
        };
        let (old, new) = (request_text(&request(1, "Old.")), request_text(&request(2, "New.")));
        let changed: Vec<(&str, &str)> = old.lines().zip(new.lines()).filter(|(a, b)| a != b).collect();
        assert_eq!(
            changed,
            [
                (r#"    "id": 1,"#, r#"    "id": 2,"#),
                ("Old.", "New."),
                (r#"    "id": 1"#, r#"    "id": 2"#)
            ],
            "{new}"
        );
        assert!(new.contains("--- description ---\nSigns in.\nNew."), "{new}");

        let call = HttpRequest {
            method: HttpMethod::Grpc,
            body: crate::grpc::GrpcBody {
                service: "shop.Store".into(),
                method: "Get".into(),
                message: r#"{"id": "7"}"#.into(),
                descriptors: "A".repeat(100_000),
                source: "shop.proto".into(),
            }
            .to_body(),
            ..Default::default()
        };
        let text = request_text(&call);
        assert!(text.lines().all(|line| line.len() < 200), "no long line");
        assert!(text.contains("definitions: 100000 characters, sha256 "), "{text}");
        assert!(text.contains("--- message ---\n{\n    \"id\": \"7\"\n}"), "{text}");
    }

    #[test]
    fn change_summary_counts_items_vars_envs_metadata_and_reorder() {
        assert!(changes(&old(), &old()).summary().is_empty());

        let mut new = old();
        new.name = "shop-v2".into();
        new.description = "Updated description".into();
        new.settings.public_docs = true;
        new.apis.push(api("a-health", "health", "/health"));
        new.apis.retain(|a| a.id != ItemId::new("a-login"));
        if let Some(one) = new.apis.iter_mut().find(|a| a.id == ItemId::new("a-one")) {
            one.request.uri = "/v2/users/{id}".into();
        }
        new.folders[0].children.retain(|id| *id != ItemId::new("a-one"));
        new.top_order = vec!["f-users".into(), "a-one".into(), "a-health".into()];
        new.variables.push(variable("v-key", "API_KEY", "secret-val"));
        new.environments[0].name = "develop".into();

        let summary = changes(&old(), &new).summary();
        assert!(!summary.is_empty());
        // Added: a-health, v-key => 2
        // Removed: a-login => 1
        // Modified: project name, description, settings, a-one, env dev=>develop => 5
        // Moved: a-one => 1
        assert_eq!(summary.added, 2);
        assert_eq!(summary.removed, 1);
        assert_eq!(summary.modified, 5);
        assert_eq!(summary.moved, 1);
        assert_eq!(summary.total, 9);

        let mut reordered = old();
        reordered.folders[0].children.reverse();
        let reorder_summary = changes(&old(), &reordered).summary();
        assert_eq!(
            reorder_summary,
            ChangeSummary {
                added: 0,
                removed: 0,
                modified: 0,
                moved: 1,
                total: 1,
            }
        );
    }

    #[test]
    fn format_project_change_alert_covers_every_channel_kind_without_secrets() {
        let project_id = CollectionId::new("01PROJ00000000000000000001");
        let alert = ProjectChangeAlert {
            project_id: &project_id,
            project_name: "Orders API",
            actor: "Ann Chen",
            revision: 7,
            version_id: Some("01VER00000000000000000006"),
            synced_at: Timestamp::parse_lenient("2026-12-06T08:00:00Z"),
            summary: ChangeSummary {
                added: 2,
                removed: 1,
                modified: 3,
                moved: 1,
                total: 7,
            },
            compare_url: Some(
                "https://api.example.com/#project=01PROJ00000000000000000001&version=01VER00000000000000000006",
            ),
        };

        let webhook = format_project_change_alert(&alert, ChannelKind::Webhook);
        assert_eq!(webhook["event"], "project.synced");
        assert_eq!(webhook["actor"], "Ann Chen");
        assert_eq!(webhook["revision"], 7);
        assert_eq!(webhook["versionId"], "01VER00000000000000000006");
        assert_eq!(webhook["summary"]["total"], 7);
        assert_eq!(
            webhook["url"],
            "https://api.example.com/#project=01PROJ00000000000000000001&version=01VER00000000000000000006"
        );

        let slack = format_project_change_alert(&alert, ChannelKind::Slack);
        let slack_text = slack["text"].as_str().expect("slack text");
        assert!(slack_text.contains("Ann Chen synced 7 changes in Orders API (r7)"));
        assert!(slack_text.contains("+2 added, -1 removed, ~3 modified, ->1 moved"));
        assert!(slack_text.contains("Compare: https://api.example.com/"));

        let feishu = format_project_change_alert(&alert, ChannelKind::Feishu);
        assert_eq!(feishu["msg_type"], "text");
        assert!(feishu["content"]["text"].as_str().expect("feishu").contains("(r7)"));

        let ding = format_project_change_alert(&alert, ChannelKind::DingTalk);
        assert_eq!(ding["msgtype"], "markdown");
        assert_eq!(ding["markdown"]["title"], "[CyberAPI] Orders API (r7)");

        let wecom = format_project_change_alert(&alert, ChannelKind::WeCom);
        assert_eq!(wecom["msgtype"], "markdown");
        assert!(
            wecom["markdown"]["content"]
                .as_str()
                .expect("wecom")
                .contains("Ann Chen")
        );

        let no_url = ProjectChangeAlert {
            version_id: None,
            compare_url: None,
            summary: ChangeSummary {
                added: 1,
                removed: 0,
                modified: 0,
                moved: 0,
                total: 1,
            },
            ..alert
        };
        let singular = format_project_change_alert(&no_url, ChannelKind::Slack);
        let s_text = singular["text"].as_str().expect("text");
        assert!(s_text.contains("Ann Chen synced 1 change in Orders API (r7)"));
        assert!(!s_text.contains("Compare:"));
    }

    #[test]
    fn project_settings_restrict_delete_change_is_detected() {
        let base = old();
        let mut next = base.clone();
        next.settings.restrict_delete_to_managers = true;
        let diff = changes(&base, &next);
        assert!(diff.settings);
        assert_eq!(diff.summary().modified, 1);
    }

    #[test]
    fn project_settings_require_review_change_is_detected() {
        let base = old();
        let mut next = base.clone();
        next.settings.require_review_for_editors = true;
        let diff = changes(&base, &next);
        assert!(diff.settings);
        assert_eq!(diff.summary().modified, 1);
    }

    #[test]
    fn project_settings_host_mappings_change_is_detected() {
        let base = old();
        let mut next = base.clone();
        next.settings.host_mappings.push(crate::host_map::HostMapping {
            enabled: true,
            host: "api.example.com".into(),
            port: Some(443),
            address: "127.0.0.1".into(),
            description: String::new(),
        });
        let diff = changes(&base, &next);
        assert!(diff.settings);
        assert_eq!(diff.summary().modified, 1);
    }

    #[test]
    fn api_status_and_tags_changes_appear_in_diff_and_request_text() {
        let base = old();
        let mut next = base.clone();
        next.apis[2].request.status = crate::model::ApiStatus::Deprecated;
        next.apis[2].request.tags = vec!["auth".into(), "legacy".into()];

        let diff = changes(&base, &next);
        assert_eq!(diff.summary().modified, 1);
        assert!(diff.items.iter().any(|item| item.name == "login"
            && matches!(
                item.change,
                Change::Changed {
                    edited: true,
                    moved: false,
                    renamed_from: None,
                }
            )));

        let rendered = request_text(&next.apis[2].request);
        assert!(rendered.contains("\"status\": \"deprecated\""), "{rendered}");
        assert!(rendered.contains("\"auth\""), "{rendered}");
    }

    #[test]
    fn run_plan_changes_are_classified_by_plan_id() {
        use crate::run_plan::{RunPlan, RunPlanStep, StepCondition};

        let mut base = old();
        base.settings.run_plans = vec![
            RunPlan {
                id: "p1".into(),
                name: "Smoke".into(),
                steps: vec![RunPlanStep {
                    id: "s1".into(),
                    api: ItemId::new("a-login"),
                    enabled: true,
                    condition: StepCondition::Always,
                }],
                ..Default::default()
            },
            RunPlan {
                id: "p2".into(),
                name: "Cleanup".into(),
                ..Default::default()
            },
        ];

        let mut next = base.clone();
        next.settings.run_plans[0].name = "Smoke v2".into();
        next.settings.run_plans[0].bail = true;
        next.settings.run_plans.remove(1);
        next.settings.run_plans.push(RunPlan {
            id: "p3".into(),
            name: "Regression".into(),
            ..Default::default()
        });

        let diff = changes(&base, &next);
        assert!(!diff.settings);
        assert_eq!(diff.run_plans.len(), 3);
        assert_eq!(
            diff.run_plans[0],
            NamedChange {
                name: "Smoke v2".into(),
                category: None,
                environment: None,
                change: Change::Changed {
                    renamed_from: Some("Smoke".into()),
                    moved: false,
                    edited: true,
                },
            }
        );
        assert_eq!(diff.run_plans[1].name, "Regression");
        assert_eq!(diff.run_plans[1].change, Change::Added);
        assert_eq!(diff.run_plans[2].name, "Cleanup");
        assert_eq!(diff.run_plans[2].change, Change::Removed);
        assert_eq!(diff.summary().added, 1);
        assert_eq!(diff.summary().removed, 1);
        assert_eq!(diff.summary().modified, 1);
    }

    #[test]
    fn shared_schema_diffs_list_added_edited_and_removed_without_flagging_settings() {
        let mut base = old();
        base.settings.schemas.insert(
            "User".into(),
            crate::schemas::SharedSchema {
                description: "User".into(),
                schema: r#"{"type":"object"}"#.into(),
            },
        );
        base.settings.schemas.insert(
            "Legacy".into(),
            crate::schemas::SharedSchema {
                description: String::new(),
                schema: r#"{"type":"string"}"#.into(),
            },
        );
        let mut next = base.clone();
        next.settings.schemas.get_mut("User").expect("User").description = "User v2".into();
        next.settings.schemas.remove("Legacy");
        next.settings.schemas.insert(
            "Order".into(),
            crate::schemas::SharedSchema {
                description: String::new(),
                schema: r#"{"type":"object"}"#.into(),
            },
        );
        let diff = changes(&base, &next);
        assert!(!diff.settings);
        assert_eq!(diff.schemas.len(), 3);
        assert_eq!(diff.schemas[0].name, "Order");
        assert_eq!(diff.schemas[0].change, Change::Added);
        assert_eq!(diff.schemas[1].name, "User");
        assert_eq!(
            diff.schemas[1].change,
            Change::Changed {
                renamed_from: None,
                moved: false,
                edited: true,
            }
        );
        assert_eq!(diff.schemas[2].name, "Legacy");
        assert_eq!(diff.schemas[2].change, Change::Removed);
    }
}
