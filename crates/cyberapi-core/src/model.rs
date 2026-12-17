//! The records a project is made of (section 4 of
//! `docs/gpui-refactor-feature-analysis.md`).
//!
//! These are the domain's shapes, not the old database's: `enabled` is a
//! `bool` rather than `"1"` / `"0"`, times are [`Timestamp`]s, a folder's
//! children are a list rather than a comma-separated string, and an API's
//! request is parsed rather than kept as JSON text. The `legacy` helpers at
//! the bottom convert the columns that need it; each store maps the rest.

use crate::access::CollectionRole;
use crate::auth::Auth;
use crate::prefs::RequestSettings;
use crate::{CollectionId, EnvironmentId, ItemId, TeamId, Timestamp, VariableId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A project: the top-level container. Variables are scoped to it too.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub id: CollectionId,
    pub name: String,
    pub description: String,
    pub created_at: Timestamp,
    /// Also moved by any change to the project's tree, requests or variables,
    /// so "last modified" means the project, not only its name (#21).
    pub updated_at: Timestamp,
    /// Counts the changes to what the project shares: its name, tree,
    /// requests and variables. The browser build polls it to see other
    /// readers' changes (`docs/architecture.md` §7).
    #[serde(default)]
    pub revision: u64,
    /// The team the project belongs to in the browser build; `None` on the
    /// desktop.
    #[serde(default)]
    pub owner: Option<TeamId>,
    /// What the reader may do with it — not stored, worked out per reader. The
    /// desktop's only user manages everything.
    #[serde(default)]
    pub role: CollectionRole,
}

/// A folder of a project's tree. Its `children` — folders and APIs mixed — is
/// the only record of who is inside whom, and their order is the display
/// order (4.2).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: ItemId,
    pub collection: CollectionId,
    pub name: String,
    pub children: Vec<ItemId>,
    /// What it sets for the APIs in it (#66), kept apart from the old
    /// app's columns.
    #[serde(default, skip_serializing_if = "FolderSettings::is_empty")]
    pub settings: FolderSettings,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What a folder sets for every API in it, at any depth (#66): how they
/// sign in, unless one says otherwise, and headers they all send.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FolderSettings {
    #[serde(skip_serializing_if = "Auth::is_inherit")]
    pub auth: Auth,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KvParam>,
    /// F3: what the folder is for, as plain text. Its own, not its APIs'.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// D5: variables of the APIs in it, read as a run's values are; an
    /// inner folder's before an outer one's (`crate::inherit`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<KvParam>,
    /// B9: the http(s) address this folder syncs its APIs from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Server-side periodic auto-sync interval in minutes (`5`, `15`, `30`, or
    /// `60`) for this folder's `source`, executed on `cyberapi-bridge`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_auto_sync_minutes: Option<u32>,
    /// A5: pre-request JavaScript run before APIs in this folder.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    /// A5: post-response JavaScript run after APIs in this folder.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub post_response_script: String,
    /// A13: shared ES module helpers/template functions exported for this folder.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shared_script: String,
}

impl FolderSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// What a project sets for every API in it (#66): how they sign in, unless
/// a folder or the API says otherwise. Its headers are its global headers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectSettings {
    /// Inheriting here, with nothing above, is none.
    #[serde(skip_serializing_if = "Auth::is_inherit")]
    pub auth: Auth,
    /// D3: the variables whose values are each reader's own
    /// (`crate::secrets`); their own values stay empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secret_variables: Vec<crate::VariableId>,
    /// B7: the address the project was imported from, to sync from again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ImportSource>,
    /// D6: the environments marked as production: sending what may change
    /// something there is asked about first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub protected_environments: Vec<EnvironmentId>,
    /// R4: an explicit palette color per named environment. An environment
    /// marked as production without an explicit color defaults to `Red`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub environment_colors: BTreeMap<EnvironmentId, crate::environments::EnvironmentColor>,
    /// The online documentation page (`GET /v1/docs/{project}`) can be
    /// opened without signing in. Off until an editor turns it on. Secret
    /// values stay masked either way.
    #[serde(default, skip_serializing_if = "is_false")]
    pub public_docs: bool,
    /// A5: pre-request JavaScript run before every API in this project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    /// A5: post-response JavaScript run after every API in this project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub post_response_script: String,
    /// A13: shared ES module helpers/template functions exported across this project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shared_script: String,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl ProjectSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// D6: whether `environment` is marked as production; none never is.
    pub fn protects(&self, environment: Option<&EnvironmentId>) -> bool {
        environment.is_some_and(|environment| self.protected_environments.contains(environment))
    }

    /// R4: effective palette color for `environment`, falling back to `Red`
    /// when it is marked as production without an explicit color.
    pub fn environment_color(
        &self,
        environment: Option<&EnvironmentId>,
    ) -> Option<crate::environments::EnvironmentColor> {
        let id = environment?;
        self.environment_colors.get(id).copied().or_else(|| {
            self.protects(Some(id))
                .then_some(crate::environments::EnvironmentColor::Red)
        })
    }
}

/// B7: where a project's APIs came from: an http(s) address, and the
/// folder they went into (`None` the top level). A file's path is not kept:
/// it is another on each machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportSource {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<ItemId>,
    /// Server-side periodic auto-sync interval in minutes (`5`, `15`, `30`, or
    /// `60`) executed on `cyberapi-bridge` for server projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_sync_minutes: Option<u32>,
}

/// What kind of request an API holds. Only HTTP exists; the column was left
/// room for GraphQL.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApiCategory {
    #[default]
    Http,
}

/// An API: a named, saved request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiSetting {
    pub id: ItemId,
    pub collection: CollectionId,
    pub name: String,
    pub category: ApiCategory,
    pub request: HttpRequest,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The request an API saves (4.3). Every field may be missing from what the
/// old app wrote — it saved only what had been touched — so each defaults;
/// it is read as [`StoredRequest`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredRequest", rename_all = "camelCase")]
pub struct HttpRequest {
    pub method: HttpMethod,
    /// May start with an environment variable: `{{HOST}}/users/v1/me`.
    pub uri: String,
    pub content_type: ContentType,
    /// Text for JSON / XML / plain bodies; the JSON of a `KvParam` list for
    /// form and multipart bodies (4.3).
    pub body: String,
    pub query: Vec<KvParam>,
    pub headers: Vec<KvParam>,
    /// How it signs in (#66), kept as `authentication`.
    #[serde(rename = "authentication", skip_serializing_if = "Auth::is_inherit")]
    pub auth: Auth,
    /// What this API overrides of the settings' sending (#71).
    #[serde(skip_serializing_if = "RequestSettings::is_empty")]
    pub settings: RequestSettings,
    /// What its answers are checked against (A1).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<crate::assertions::Assertion>,
    /// What a run takes from its answers for the requests after it (A2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extractions: Vec<crate::assertions::Extraction>,
    /// F3: what the API is for, as plain text (Markdown shows as written).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// F3: answers kept as examples of what it returns, with the project.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
    /// D5: its own variables, read as a run's values are — before its
    /// folders' and the environment's of the same names (`crate::inherit`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<KvParam>,
    /// F11: a JSON Schema for its request body, as text (OpenAPI's, or
    /// written in Docs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_schema: Option<String>,
    /// A5: pre-request JavaScript run before sending this API.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    /// A5: post-response JavaScript run after receiving a response for this API.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub post_response_script: String,
    /// What a newer version keeps in a request that this one does not
    /// read, written back as it came (`docs/batch4-design.md` §2.1): a
    /// request saved here keeps it.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// What a request is read from: what [`HttpRequest`] writes, and the auth
/// list the old app and the versions before #66 kept, whose first enabled
/// entry was Basic's (`docs/batch4-design.md` §4).
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct StoredRequest {
    method: HttpMethod,
    uri: String,
    content_type: ContentType,
    body: String,
    query: Vec<KvParam>,
    headers: Vec<KvParam>,
    auth: Vec<KvParam>,
    /// Read apart: one this version cannot read is no auth of its own, not
    /// a request lost.
    authentication: Option<serde_json::Value>,
    settings: RequestSettings,
    assertions: Vec<crate::assertions::Assertion>,
    extractions: Vec<crate::assertions::Extraction>,
    description: String,
    examples: Vec<Example>,
    variables: Vec<KvParam>,
    request_schema: Option<String>,
    pre_request_script: String,
    post_response_script: String,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl From<StoredRequest> for HttpRequest {
    fn from(stored: StoredRequest) -> Self {
        let auth = match stored.authentication {
            Some(written) => serde_json::from_value(written).unwrap_or_default(),
            None => Auth::from_legacy(&stored.auth),
        };
        Self {
            method: stored.method,
            uri: stored.uri,
            content_type: stored.content_type,
            body: stored.body,
            query: stored.query,
            headers: stored.headers,
            auth,
            settings: stored.settings,
            assertions: stored.assertions,
            extractions: stored.extractions,
            description: stored.description,
            examples: stored.examples,
            variables: stored.variables,
            request_schema: stored.request_schema.filter(|schema| !schema.trim().is_empty()),
            pre_request_script: stored.pre_request_script,
            post_response_script: stored.post_response_script,
            extra: stored.extra,
        }
    }
}

impl HttpRequest {
    /// Whether the editor has a Body tab for it (F4.12): a method that sends
    /// one, a GraphQL query, which a GET sends as parameters, or a gRPC
    /// call's message.
    pub fn has_body_tab(&self) -> bool {
        self.method.has_body()
            || self.content_type == ContentType::GraphQl
            || matches!(self.method, HttpMethod::Grpc | HttpMethod::WebSocket)
    }

    /// Reads `api_settings.setting`. What cannot be read is an empty request
    /// rather than an error (F4.1): one damaged row must not hide a project.
    pub fn from_json_lenient(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        // A struct of strings, enums and vectors of them cannot fail to
        // serialize.
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// F3: an answer kept with an API as an example of what it returns: what
/// its status, headers and body were, the body as text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Example {
    pub name: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Example {
    /// The most of a body an example keeps: it goes everywhere the
    /// project does.
    pub const BODY_LIMIT: usize = 256 * 1024;

    /// `response` as an example named `name`; `None` for one with no
    /// status, a body that is no text, or one longer than
    /// [`Self::BODY_LIMIT`].
    pub fn of(response: &crate::response::HttpResponse, name: &str) -> Option<Self> {
        let status = response.status?;
        if response.body.len() > Self::BODY_LIMIT || response.body_omitted.is_some() {
            return None;
        }
        let body = String::from_utf8(response.body.clone()).ok()?;
        Some(Self {
            name: name.trim().to_string(),
            status,
            headers: response.headers.clone(),
            body,
        })
    }

    /// Its `Content-Type`, if it says one.
    pub fn content_type(&self) -> Option<&str> {
        self.headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map(|(_, value)| value.as_str())
    }
}

/// One row of a key / value list: query, headers, auth, form fields (F4.10).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KvParam {
    pub key: String,
    pub value: String,
    /// Missing means disabled: the old app tested `!kv.enabled`.
    pub enabled: bool,
    /// F10: what the parameter, header or field is for.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Type recorded from an OpenAPI or Swagger parameter: `string`,
    /// `array<string>`, `array<array>`, `object`, or `oneOf` / `anyOf` /
    /// `allOf`. Empty means it was never recorded.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub schema_type: String,
    /// Whether the document says the parameter is required. `None` was
    /// never recorded, which is not the same as optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// The parameter's `format`, kept as written (`date-time`, `int64`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub format: String,
    /// Enum values. Strings are the original text; numbers and booleans
    /// are their JSON text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schema_enum: Vec<String>,
}

impl KvParam {
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Records the four facts from an OpenAPI or Swagger parameter,
    /// including clearing them when the document leaves them empty.
    pub fn with_param_schema(
        mut self,
        schema_type: impl Into<String>,
        required: Option<bool>,
        format: impl Into<String>,
        schema_enum: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.schema_type = schema_type.into();
        self.required = required;
        self.format = format.into();
        self.schema_enum = schema_enum.into_iter().map(Into::into).collect();
        self
    }

    /// The four facts as `from` has them, including when it recorded none.
    pub fn with_schema_of(self, from: &Self) -> Self {
        self.with_param_schema(
            from.schema_type.clone(),
            from.required,
            from.format.clone(),
            from.schema_enum.clone(),
        )
    }

    /// Whether a type, required flag, format or enum was recorded.
    pub fn schema_recorded(&self) -> bool {
        self.required.is_some()
            || !self.schema_type.is_empty()
            || !self.format.is_empty()
            || !self.schema_enum.is_empty()
    }

    /// Enum values joined for a table cell.
    pub fn enum_text(&self) -> String {
        self.schema_enum.join(" | ")
    }
}

/// A key / value list as text, one `key: value` per line and a disabled
/// row behind `//`: the lists' bulk edit, as other clients write it, and
/// the way headers are copied out of a browser.
pub fn kv_text(list: &[KvParam]) -> String {
    list.iter()
        .map(|kv| {
            let off = if kv.enabled { "" } else { "//" };
            format!("{off}{}: {}", kv.key, kv.value)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// [`kv_text`] read back. A line without `:` is a key alone; blank lines
/// are skipped. A value keeps any `:` after the first (`Host: a:8080`).
pub fn kv_from_text(text: &str) -> Vec<KvParam> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (enabled, line) = match line.strip_prefix("//") {
                Some(rest) => (false, rest.trim_start()),
                None => (true, line),
            };
            let (key, value) = line.split_once(':').unwrap_or((line, ""));
            KvParam {
                key: key.trim().to_string(),
                value: value.trim().to_string(),
                enabled,
                ..Default::default()
            }
        })
        .filter(|kv| !kv.key.is_empty() || !kv.value.is_empty())
        .collect()
}

/// The request method. The old app stored the text and sent anything it did
/// not know as GET (F5.5); this keeps that, so an odd value reads as GET.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Options,
    Head,
    Connect,
    Trace,
    /// A gRPC unary call (`crate::grpc`): sent as HTTP/2 POSTs are, to a
    /// service's method, with a message its definitions encode.
    Grpc,
    /// E1: a WebSocket connection (`crate::ws`), its body the message to
    /// send next.
    WebSocket,
}

impl HttpMethod {
    /// The methods the editor offers (F4.2), in its order.
    pub const EDITABLE: [Self; 9] = [
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
        Self::Options,
        Self::Head,
        Self::Grpc,
        Self::WebSocket,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Options => "OPTIONS",
            Self::Head => "HEAD",
            Self::Connect => "CONNECT",
            Self::Trace => "TRACE",
            Self::Grpc => "gRPC",
            Self::WebSocket => "WS",
        }
    }

    /// Case-insensitive; empty or unknown is GET.
    pub fn parse_lenient(text: &str) -> Self {
        match text.trim().to_ascii_uppercase().as_str() {
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "PATCH" => Self::Patch,
            "DELETE" => Self::Delete,
            "OPTIONS" => Self::Options,
            "HEAD" => Self::Head,
            "CONNECT" => Self::Connect,
            "TRACE" => Self::Trace,
            "GRPC" => Self::Grpc,
            "WS" => Self::WebSocket,
            _ => Self::Get,
        }
    }

    /// Only these show a Body tab and send a body (F4.5); a DELETE too, a
    /// batch delete's ids, say, though only when it has one (#62).
    pub fn has_body(&self) -> bool {
        matches!(self, Self::Post | Self::Put | Self::Patch | Self::Delete)
    }
}

impl From<String> for HttpMethod {
    fn from(text: String) -> Self {
        Self::parse_lenient(&text)
    }
}

impl From<HttpMethod> for &'static str {
    fn from(method: HttpMethod) -> Self {
        method.as_str()
    }
}

/// The body's content type (F4.6). JSON is the default, and what an empty or
/// unknown stored value reads as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum ContentType {
    #[default]
    Json,
    Form,
    Multipart,
    /// R1: the entire request body is a single file (`file://…` on desktop,
    /// `webfile://<id>/<name>` in the browser).
    Binary,
    Xml,
    Plain,
    /// A GraphQL request: the body keeps a [`crate::graphql::GraphQlBody`],
    /// sent as JSON (a POST) or as query parameters (a GET).
    GraphQl,
}

impl ContentType {
    /// The choices the editor offers, in its order.
    pub const ALL: [Self; 7] = [
        Self::Json,
        Self::Form,
        Self::Multipart,
        Self::Binary,
        Self::Xml,
        Self::Plain,
        Self::GraphQl,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::Form => "application/x-www-form-urlencoded",
            Self::Multipart => "multipart/form-data",
            Self::Binary => "application/octet-stream",
            Self::Xml => "application/xml",
            Self::Plain => "text/plain",
            // What is stored; the request goes as `application/json`.
            Self::GraphQl => "application/graphql",
        }
    }

    pub fn parse_lenient(text: &str) -> Self {
        match text.trim() {
            "application/x-www-form-urlencoded" => Self::Form,
            "multipart/form-data" => Self::Multipart,
            "application/octet-stream" => Self::Binary,
            "application/xml" => Self::Xml,
            "text/plain" => Self::Plain,
            "application/graphql" => Self::GraphQl,
            _ => Self::Json,
        }
    }

    /// Form and multipart bodies are edited and stored as a `KvParam` list;
    /// the others are text (4.3).
    pub fn is_key_value(&self) -> bool {
        matches!(self, Self::Form | Self::Multipart)
    }
}

impl From<String> for ContentType {
    fn from(text: String) -> Self {
        Self::parse_lenient(&text)
    }
}

impl From<ContentType> for &'static str {
    fn from(content_type: ContentType) -> Self {
        content_type.as_str()
    }
}

/// The three kinds of variable share one table and one set of operations,
/// kept apart by `(collection, category)` (M8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VariableCategory {
    /// Picked as a URI prefix: `{{HOST}}/path` (F5.2).
    #[serde(rename = "env")]
    Environment,
    /// Read by the `value(name)` template function.
    #[serde(rename = "customize")]
    Custom,
    /// Appended to every request of the project.
    #[serde(rename = "globalReqHeaders")]
    GlobalRequestHeader,
}

impl VariableCategory {
    pub const ALL: [Self; 3] = [Self::Environment, Self::Custom, Self::GlobalRequestHeader];

    /// The `variables.category` column.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Environment => "env",
            Self::Custom => "customize",
            Self::GlobalRequestHeader => "globalReqHeaders",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "env" => Some(Self::Environment),
            "customize" => Some(Self::Custom),
            "globalReqHeaders" => Some(Self::GlobalRequestHeader),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    pub id: VariableId,
    pub collection: CollectionId,
    pub category: VariableCategory,
    pub name: String,
    pub value: String,
    pub enabled: bool,
    /// The named environment it belongs to (#61); `None` is every
    /// environment's, the layer one without an environment reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentId>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A project's named environment (#61): a layer of variables over the ones
/// every environment shares. Which one is used is each reader's own
/// (`WorkspacePrefs::environment`); what they are is the project's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub id: EnvironmentId,
    pub collection: CollectionId,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Splits a URI into its environment variable and the rest (F4.3): the
/// editor shows `{{HOST}}` as a picker and the path beside it.
///
/// Only a leading `{{…}}` is a prefix, and it ends at the first `}}`. The old
/// regex was unanchored and greedy, so `{{HOST}}/a/{{id}}` read `HOST}}/a/{{id`
/// as the variable's name.
pub fn split_env_prefix(uri: &str) -> (Option<&str>, &str) {
    let Some(rest) = uri.strip_prefix("{{") else {
        return (None, uri);
    };
    match rest.find("}}") {
        Some(end) => {
            let name = rest[..end].trim();
            if name.is_empty() {
                (None, uri)
            } else {
                (Some(name), &rest[end + 2..])
            }
        }
        None => (None, uri),
    }
}

fn is_path_param_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// Byte range of the path portion of `uri` (after any `{{ENV}}` prefix or
/// scheme/host/port, and before `?` or `#`).
fn uri_path_range(uri: &str) -> std::ops::Range<usize> {
    let end = uri.find(['?', '#']).unwrap_or(uri.len());
    let before = &uri[..end];
    let (env, after_prefix) = split_env_prefix(before);
    let prefix_len = before.len() - after_prefix.len();
    if let Some((_, after_scheme)) = after_prefix.split_once("://") {
        let scheme_and_slashes = after_prefix.len() - after_scheme.len();
        return match after_scheme.find('/') {
            Some(slash) => (prefix_len + scheme_and_slashes + slash)..end,
            None => end..end,
        };
    }
    if env.is_none() && !after_prefix.starts_with('/') {
        let first_seg = after_prefix.split('/').next().unwrap_or_default();
        let looks_like_host = first_seg == "localhost"
            || first_seg.contains('.')
            || first_seg
                .split_once(':')
                .is_some_and(|(_, port)| !port.is_empty() && port.chars().all(|ch| ch.is_ascii_digit()));
        if looks_like_host {
            return match after_prefix.find('/') {
                Some(slash) => (prefix_len + slash)..end,
                None => end..end,
            };
        }
    }
    prefix_len..end
}

/// F12: names of `:param` and `{param}` path parameters in `uri`, in the
/// order they first appear, without duplicates. Single braces `{param}` are
/// matched while `{{template}}` expressions and host ports are ignored.
pub fn path_param_names(uri: &str) -> Vec<String> {
    let range = uri_path_range(uri);
    let path = &uri[range];
    let mut names = Vec::new();
    let mut push = |name: &str| {
        if is_path_param_name(name) && !names.iter().any(|seen| seen == name) {
            names.push(name.to_string());
        }
    };
    for segment in path.split('/') {
        if let Some(name) = segment.strip_prefix(':') {
            push(name);
            continue;
        }
        let bytes = segment.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    // Skip `{{...}}` template expression.
                    if let Some(close) = segment[i + 2..].find("}}") {
                        i += 2 + close + 2;
                        continue;
                    }
                    break;
                }
                if let Some(close) = segment[i + 1..].find('}') {
                    let candidate = &segment[i + 1..i + 1 + close];
                    if !candidate.contains('{') {
                        push(candidate);
                    }
                    i += 1 + close + 1;
                    continue;
                }
            }
            i += 1;
        }
    }
    names
}

/// F12: substitutes `:param` and `{param}` placeholders in the path portion
/// of `uri` using `lookup(name)` (which returns the already-encoded replacement
/// segment text when present, or `None` to leave the placeholder as written).
pub fn replace_path_params(uri: &str, mut lookup: impl FnMut(&str) -> Option<String>) -> String {
    let range = uri_path_range(uri);
    if range.is_empty() {
        return uri.to_string();
    }
    let path = &uri[range.clone()];
    let replaced_segments: Vec<String> = path
        .split('/')
        .map(|segment| {
            if let Some(name) = segment.strip_prefix(':')
                && is_path_param_name(name)
            {
                return lookup(name).unwrap_or_else(|| segment.to_string());
            }
            let bytes = segment.as_bytes();
            let mut out = String::with_capacity(segment.len());
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'{' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                        if let Some(close) = segment[i + 2..].find("}}") {
                            let end = i + 2 + close + 2;
                            out.push_str(&segment[i..end]);
                            i = end;
                            continue;
                        }
                    } else if let Some(close) = segment[i + 1..].find('}') {
                        let candidate = &segment[i + 1..i + 1 + close];
                        if is_path_param_name(candidate) {
                            if let Some(val) = lookup(candidate) {
                                out.push_str(&val);
                            } else {
                                out.push_str(&segment[i..i + 1 + close + 1]);
                            }
                            i += 1 + close + 1;
                            continue;
                        }
                    }
                }
                let Some(ch) = segment[i..].chars().next() else {
                    break;
                };
                out.push(ch);
                i += ch.len_utf8();
            }
            out
        })
        .collect();
    let mut result = String::with_capacity(uri.len());
    result.push_str(&uri[..range.start]);
    result.push_str(&replaced_segments.join("/"));
    result.push_str(&uri[range.end..]);
    result
}

/// F12: builds the `KvParam` rows for the path parameters currently present in
/// `uri`, taking any existing values and descriptions from `variables`.
pub fn sync_path_variables(uri: &str, variables: &[KvParam]) -> Vec<KvParam> {
    path_param_names(uri)
        .into_iter()
        .map(|name| {
            variables
                .iter()
                .find(|kv| kv.key.trim() == name)
                .cloned()
                .unwrap_or_else(|| KvParam {
                    key: name,
                    enabled: true,
                    ..Default::default()
                })
        })
        .collect()
}

/// F12 / Q-1: merges edited `path_rows` back into the request's `variables`,
/// keeping only the path parameters currently present in `uri`.
pub fn merge_path_variables(uri: &str, path_rows: &[KvParam], variables: &[KvParam]) -> Vec<KvParam> {
    path_param_names(uri)
        .into_iter()
        .map(|name| {
            path_rows
                .iter()
                .find(|row| row.key.trim() == name)
                .or_else(|| variables.iter().find(|existing| existing.key.trim() == name))
                .cloned()
                .map(|mut kv| {
                    kv.key = name.clone();
                    kv
                })
                .unwrap_or_else(|| KvParam {
                    key: name,
                    enabled: true,
                    ..Default::default()
                })
        })
        .collect()
}

/// Conversions for the old database's columns.
pub mod legacy {
    use crate::ItemId;

    /// Reads `api_folders.children`: comma-separated, possibly with empty
    /// entries and repeats (the old app de-duplicated on every fetch). The
    /// first occurrence of an id keeps its place.
    pub fn parse_id_list(text: &str) -> Vec<ItemId> {
        let mut ids: Vec<ItemId> = Vec::new();
        for id in text.split(',').map(str::trim).filter(|id| !id.is_empty()) {
            if !ids.iter().any(|seen| seen.as_str() == id) {
                ids.push(ItemId::from(id));
            }
        }
        ids
    }

    pub fn join_id_list(ids: &[ItemId]) -> String {
        ids.iter().map(ItemId::as_str).collect::<Vec<_>>().join(",")
    }

    /// `variables.enabled` is `"1"` or `"0"`.
    pub fn parse_enabled(text: &str) -> bool {
        text.trim() == "1"
    }

    pub fn enabled_text(enabled: bool) -> &'static str {
        if enabled { "1" } else { "0" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn documentation_stays_private_until_a_project_publishes_it() {
        let stored: ProjectSettings = serde_json::from_str("{}").expect("old settings");
        assert!(!stored.public_docs);
        assert!(stored.is_empty());
        let published = ProjectSettings {
            public_docs: true,
            ..Default::default()
        };
        assert!(!published.is_empty());
        let text = serde_json::to_string(&published).expect("json");
        assert!(text.contains("publicDocs"), "{text}");
        let back: ProjectSettings = serde_json::from_str(&text).expect("back");
        assert!(back.public_docs);
        assert!(
            !serde_json::to_string(&ProjectSettings::default())
                .expect("empty")
                .contains("publicDocs")
        );
    }

    #[test]
    fn import_source_and_folder_settings_stay_compatible_with_old_json() {
        let old_source: ImportSource =
            serde_json::from_str(r#"{"url":"https://api.example.com/openapi.json"}"#).expect("old import source");
        assert_eq!(old_source.auto_sync_minutes, None);
        let serialized_old = serde_json::to_string(&old_source).expect("serialize");
        assert!(!serialized_old.contains("autoSyncMinutes"), "{serialized_old}");

        let scheduled_source = ImportSource {
            url: "https://api.example.com/openapi.json".into(),
            folder: None,
            auto_sync_minutes: Some(15),
        };
        let json = serde_json::to_string(&scheduled_source).expect("serialize scheduled");
        assert!(json.contains("autoSyncMinutes"), "{json}");
        let back: ImportSource = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, scheduled_source);

        let old_folder: FolderSettings =
            serde_json::from_str(r#"{"source":"https://api.example.com/orders.json"}"#).expect("old folder settings");
        assert_eq!(old_folder.source_auto_sync_minutes, None);
        let folder_json = serde_json::to_string(&old_folder).expect("serialize old folder");
        assert!(!folder_json.contains("sourceAutoSyncMinutes"), "{folder_json}");
    }

    #[test]
    fn key_value_lists_go_to_text_and_back() {
        let list = vec![
            KvParam {
                key: "Host".into(),
                value: "a.test:8080".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "X-Off".into(),
                value: "1".into(),
                enabled: false,
                ..Default::default()
            },
        ];
        let text = kv_text(&list);
        assert_eq!(text, "Host: a.test:8080\n//X-Off: 1");
        assert_eq!(kv_from_text(&text), list);
        // As copied from a browser: spaces, blank lines, a key alone.
        assert_eq!(
            kv_from_text("  accept:  */*  \n\n// x-a :b\nflag"),
            [
                KvParam {
                    key: "accept".into(),
                    value: "*/*".into(),
                    enabled: true,
                    ..Default::default()
                },
                KvParam {
                    key: "x-a".into(),
                    value: "b".into(),
                    enabled: false,
                    ..Default::default()
                },
                KvParam {
                    key: "flag".into(),
                    value: String::new(),
                    enabled: true,
                    ..Default::default()
                },
            ]
        );
    }

    #[test]
    fn a_partial_request_reads_with_defaults() {
        // The shapes the old app saved: only the fields that were touched.
        let request = HttpRequest::from_json_lenient(
            r#"{"uri":"{{HOST}}/users","query":[{"key":"a","value":"1","enabled":true}]}"#,
        );
        assert_eq!(request.method, HttpMethod::Get);
        assert_eq!(request.content_type, ContentType::Json);
        assert_eq!(request.uri, "{{HOST}}/users");
        assert_eq!(request.query.len(), 1);
        assert!(request.headers.is_empty());
    }

    /// `docs/batch4-design.md` §2.1: what a newer version keeps in a
    /// request goes back as it came; what this one reads is not kept twice.
    #[test]
    fn a_newer_versions_fields_are_kept() {
        let text = r#"{"method":"PUT","uri":"/a","later":{"followRedirects":true},"laterToo":{"kind":"t"}}"#;
        let request = HttpRequest::from_json_lenient(text);
        assert_eq!(request.method, HttpMethod::Put);
        assert_eq!(request.uri, "/a");
        assert_eq!(
            request.extra.keys().collect::<Vec<_>>(),
            ["later", "laterToo"],
            "only what this version does not read, in the order written"
        );
        let written: serde_json::Value = serde_json::from_str(&request.to_json()).expect("JSON");
        assert_eq!(written["later"], serde_json::json!({"followRedirects": true}));
        assert_eq!(written["laterToo"]["kind"], "t");
        assert_eq!(HttpRequest::from_json_lenient(&request.to_json()), request);
        assert!(HttpRequest::default().extra.is_empty());
        assert!(!HttpRequest::default().to_json().contains("extra"));
    }

    /// #66: the auth list of before reads as Basic and is written as the
    /// kind it is; what `authentication` says comes first.
    #[test]
    fn the_old_auth_list_reads_as_basic_and_is_not_written_again() {
        let old = r#"{"uri":"/a","auth":[{"key":"me","value":"pw","enabled":true}]}"#;
        let request = HttpRequest::from_json_lenient(old);
        let basic = Auth::Basic {
            username: "me".into(),
            password: "pw".into(),
        };
        assert_eq!(request.auth, basic);
        let written: serde_json::Value = serde_json::from_str(&request.to_json()).expect("JSON");
        assert_eq!(written.get("auth"), None, "the list is not written");
        assert_eq!(
            written["authentication"],
            serde_json::json!({"kind": "basic", "username": "me", "password": "pw"})
        );
        assert_eq!(HttpRequest::from_json_lenient(&request.to_json()), request);

        let both = r#"{"auth":[{"key":"me","value":"pw","enabled":true}],"authentication":{"kind":"none"}}"#;
        assert_eq!(HttpRequest::from_json_lenient(both).auth, Auth::None);
        // A kind this version does not know: no auth of its own, the
        // request still read.
        let unknown = HttpRequest::from_json_lenient(r#"{"uri":"/b","authentication":{"kind":"later"}}"#);
        assert_eq!((unknown.uri.as_str(), unknown.auth), ("/b", Auth::Inherit));
        assert!(!HttpRequest::default().to_json().contains("authentication"));
    }

    #[test]
    fn a_damaged_request_is_empty() {
        assert_eq!(HttpRequest::from_json_lenient("{not json"), HttpRequest::default());
        assert_eq!(HttpRequest::from_json_lenient(""), HttpRequest::default());
    }

    #[test]
    fn a_request_round_trips_in_the_old_field_names() {
        let request = HttpRequest {
            method: HttpMethod::Post,
            uri: "/login".into(),
            content_type: ContentType::Form,
            body: "[]".into(),
            ..Default::default()
        };
        let json = request.to_json();
        assert!(json.contains(r#""method":"POST""#), "{json}");
        assert!(
            json.contains(r#""contentType":"application/x-www-form-urlencoded""#),
            "{json}"
        );
        assert_eq!(HttpRequest::from_json_lenient(&json), request);
    }

    #[test]
    fn a_missing_enabled_flag_is_disabled() {
        let request = HttpRequest::from_json_lenient(r#"{"headers":[{"key":"a","value":"b"}]}"#);
        assert!(!request.headers[0].enabled);
    }

    #[test]
    fn unknown_methods_are_get() {
        assert_eq!(HttpMethod::parse_lenient("post"), HttpMethod::Post);
        assert_eq!(HttpMethod::parse_lenient(""), HttpMethod::Get);
        assert_eq!(HttpMethod::parse_lenient("PURGE"), HttpMethod::Get);
    }

    #[test]
    fn env_prefix_is_split_at_the_first_close() {
        assert_eq!(split_env_prefix("{{HOST}}/users"), (Some("HOST"), "/users"));
        assert_eq!(split_env_prefix("{{ HOST }}/a/{{id}}"), (Some("HOST"), "/a/{{id}}"));
        assert_eq!(split_env_prefix("https://x/{{id}}"), (None, "https://x/{{id}}"));
        assert_eq!(split_env_prefix("{{HOST"), (None, "{{HOST"));
        assert_eq!(split_env_prefix("{{}}/a"), (None, "{{}}/a"));
    }

    #[test]
    fn child_lists_skip_blanks_and_repeats() {
        let ids = legacy::parse_id_list("a,,b,a, c ,");
        assert_eq!(legacy::join_id_list(&ids), "a,b,c");
        assert!(legacy::parse_id_list("").is_empty());
    }

    #[test]
    fn path_parameters_extract_and_replace_colon_and_brace_segments() {
        assert_eq!(
            path_param_names("https://api.example.com:8443/v1/users/:id/orders/{order_id}:cancel?x=:ignored"),
            vec!["id", "order_id"]
        );
        assert_eq!(
            path_param_names("{{HOST}}/v1/{{env_tpl}}/{user_id}/items/:item_id"),
            vec!["user_id", "item_id"]
        );
        assert_eq!(path_param_names("localhost:8080/health"), Vec::<String>::new());

        let replaced = replace_path_params(
            "https://api.example.com:8443/v1/users/:id/orders/{order_id}:cancel?x=1",
            |name| match name {
                "id" => Some("42".into()),
                "order_id" => Some("ord-9".into()),
                _ => None,
            },
        );
        assert_eq!(
            replaced,
            "https://api.example.com:8443/v1/users/42/orders/ord-9:cancel?x=1"
        );

        let existing = vec![
            KvParam {
                key: "u".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "user_id".into(),
                value: "7".into(),
                enabled: true,
                description: "User ID".into(),
                ..Default::default()
            },
        ];
        let merged = merge_path_variables("https://api.example.com/users/:user_id", &[], &existing);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].key, "user_id");
        assert_eq!(merged[0].value, "7");
    }

    #[test]
    fn an_old_parameter_row_has_no_schema_and_false_stays_false() {
        let old: KvParam = serde_json::from_str(r#"{"key":"page","value":"1","enabled":true}"#).expect("JSON");
        assert!(!old.schema_recorded());
        assert!(old.required.is_none());
        let recorded = old.with_param_schema("integer", Some(false), "int64", ["1", "2"]);
        let text = serde_json::to_string(&recorded).expect("JSON");
        assert!(text.contains("\"required\":false"), "{text}");
        let back: KvParam = serde_json::from_str(&text).expect("JSON");
        assert_eq!(back.schema_type, "integer");
        assert_eq!(back.required, Some(false));
        assert_eq!(back.format, "int64");
        assert_eq!(back.enum_text(), "1 | 2");
        assert!(!back.with_schema_of(&KvParam::default()).schema_recorded());
    }
}
