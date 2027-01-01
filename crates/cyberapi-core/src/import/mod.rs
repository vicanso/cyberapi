//! Importing APIs (M10): text in one of five formats becomes an
//! [`ImportBundle`] — a forest of folders and APIs, and environment
//! variables — which a store writes with ids of its own.
//!
//! The formats are told apart as before (F10.2): text starting with `curl`
//! is a cURL command; JSON with `swagger` is Swagger 2.0, with `openapi`
//! OpenAPI 3, with `item` a Postman collection, with `values` a Postman
//! environment, with `resources` an Insomnia export; any other JSON is
//! CyberAPI's own export.
//!
//! B5: also a HAR archive (`log.entries`), a Hoppscotch collection
//! (`folders` and `requests`, or a list of them) or environment (`name` and
//! `variables`), a Bruno `.bru` file (text whose first block is `meta {`, a
//! method's or `vars {`) and an OpenCollection document (`opencollection`,
//! or one request's `info` with its `http` or `graphql`), Bruno's YAML.
//!
//! B8: a `.http` file (REST Client's, JetBrains HTTP Client's: requests
//! parted by `###`, told by its first request's line) and their
//! environment files (an object of environments, each an object of
//! variables).
//!
//! B4: besides its items, an import brings how the project signs in (a
//! Postman collection's auth, an OpenAPI document's security, its values
//! left empty) and named environments (a Postman environment, Insomnia's
//! sub-environments); the project keeps an auth of its own, and an
//! environment it has already only gets the variables it lacks.
//!
//! The bundle carries no ids: the old app kept the ids of its own format,
//! so importing a file twice clashed, and retried APIs left their folders
//! pointing at the old ids (#7). A store gives every item a new id.

mod apidog;
mod bruno;
mod curl;
mod graphql_sdl;
mod har;
mod hoppscotch;
mod http_file;
mod insomnia;
mod lost;
pub mod merge;
mod openapi;
mod opencollection;
mod own;
mod paw;
mod postman;
mod script;
mod thunder;
mod yaak;

pub use lost::{Lost, LostGroup, LostKind, ScriptPhase, group as group_lost};
pub use own::{api_config, export, export_project, parse_own, tree_data};

use crate::ItemId;
use crate::auth::Auth;
use crate::model::{ContentType, FolderSettings, HttpMethod, HttpRequest, KvParam};
use serde::{Deserialize, Serialize};
use snafu::Snafu;

/// One folder or API to add, with what it contains.
// Folder holds FolderSettings inline across public callers; boxing Api's
// much larger HttpRequest keeps stack footprint bounded in recursive imports.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImportItem {
    Folder {
        name: String,
        children: Vec<ImportItem>,
        /// What it sets for the APIs in it (#66): only this app's own
        /// exports say.
        #[serde(default, skip_serializing_if = "FolderSettings::is_empty")]
        settings: FolderSettings,
    },
    /// Boxed: a request is several times the size of a folder.
    Api { name: String, request: Box<HttpRequest> },
}

/// What an import adds to a project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportBundle {
    /// The top level of what is imported, in order.
    pub items: Vec<ImportItem>,
    /// Environment variables, name and value.
    pub environment: Vec<(String, String)>,
    /// What the document calls itself, for a project made from it (#65).
    pub name: Option<String>,
    /// B4: how the project signs in, as the document says; `Inherit` when
    /// it says nothing.
    #[serde(skip_serializing_if = "Auth::is_inherit")]
    pub auth: Auth,
    /// A5: project-level pre-request JavaScript imported from a collection.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    /// A5: project-level post-response JavaScript imported from a collection.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub post_response_script: String,
    /// A13: project-level shared ES module helpers imported from a CyberAPI collection.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shared_script: String,
    /// Saved run plans exported with a CyberAPI project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_plans: Vec<crate::run_plan::RunPlan>,
    /// Project-level shared JSON Schema components (`components.schemas`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub schemas: std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
    /// B4: named environments.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub environments: Vec<ImportEnvironment>,
    /// B7: the address it was fetched from, when the project is to keep it
    /// as its source. The reader's choice, not the document's.
    #[serde(skip)]
    pub source: Option<String>,
    /// B9: the address it was fetched from, when the folder imported into is
    /// to keep it as its own source.
    #[serde(skip)]
    pub folder_source: Option<String>,
    /// M1: scripts, unrecognized template expressions, unsupported auth kinds
    /// and unsupported request bodies that could not be imported as-is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<Lost>,
}

/// A named environment an import brings (B4), with its variables, name and
/// value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportEnvironment {
    pub name: String,
    pub variables: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<crate::environments::EnvironmentColor>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub protected: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Ids given to a bundle's items, depth first, and the records to write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Assigned {
    /// Each folder with its children's new ids and its settings, parents
    /// before children.
    pub folders: Vec<(ItemId, String, Vec<ItemId>, FolderSettings)>,
    pub apis: Vec<(ItemId, String, HttpRequest)>,
    /// The new ids of the bundle's top level, in order.
    pub top: Vec<ItemId>,
}

/// Gives every item a new id from `new_id` (#7).
pub fn assign_ids(items: &[ImportItem], new_id: &mut dyn FnMut() -> ItemId) -> Assigned {
    fn walk(items: &[ImportItem], new_id: &mut dyn FnMut() -> ItemId, out: &mut Assigned) -> Vec<ItemId> {
        let mut ids = Vec::new();
        for item in items {
            let id = new_id();
            match item {
                ImportItem::Api { name, request } => out.apis.push((id.clone(), name.clone(), (**request).clone())),
                ImportItem::Folder {
                    name,
                    children,
                    settings,
                } => {
                    let at = out.folders.len();
                    out.folders
                        .push((id.clone(), name.clone(), Vec::new(), settings.clone()));
                    let children = walk(children, new_id, out);
                    out.folders[at].2 = children;
                }
            }
            ids.push(id);
        }
        ids
    }
    let mut out = Assigned::default();
    out.top = walk(items, new_id, &mut out);
    out
}

impl ImportBundle {
    /// Whether it brings nothing at all.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.environment.is_empty()
            && self.environments.is_empty()
            && self.auth.is_inherit()
            && self.schemas.is_empty()
    }

    /// #84: the environment variables the import brings (shared ones first,
    /// then any named environments' values not already listed).
    pub fn all_environment(&self) -> Vec<(String, String)> {
        let mut vars = self.environment.clone();
        for env in &self.environments {
            for (k, v) in &env.variables {
                if !vars.iter().any(|(existing, _)| existing == k) {
                    vars.push((k.clone(), v.clone()));
                }
            }
        }
        vars
    }

    /// How many APIs and folders it holds, at every depth.
    pub fn counts(&self) -> (usize, usize) {
        fn walk(items: &[ImportItem], apis: &mut usize, folders: &mut usize) {
            for item in items {
                match item {
                    ImportItem::Api { .. } => *apis += 1,
                    ImportItem::Folder { children, .. } => {
                        *folders += 1;
                        walk(children, apis, folders);
                    }
                }
            }
        }
        let (mut apis, mut folders) = (0, 0);
        walk(&self.items, &mut apis, &mut folders);
        (apis, folders)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Curl,
    Postman,
    /// B4: a Postman environment file.
    PostmanEnvironment,
    Insomnia,
    Swagger,
    OpenApi,
    /// B5.
    Har,
    Hoppscotch,
    HoppscotchEnvironment,
    ThunderClient,
    ThunderClientEnvironment,
    Yaak,
    Apidog,
    Bruno,
    OpenCollection,
    /// R12: Paw / RapidAPI export JSON.
    Paw,
    /// R12: GraphQL Schema Definition Language (`.graphql` / `.gql`).
    GraphQlSdl,
    /// B8: a `.http` file.
    Http,
    /// B8: `http-client.env.json`, or REST Client's environments.
    HttpEnvironment,
    CyberApi,
}

#[derive(Debug, Snafu, PartialEq, Eq)]
pub enum ImportError {
    #[snafu(display("not a cURL command, JSON or YAML: {message}"))]
    Unreadable { message: String },
    #[snafu(display("the cURL command has no URL"))]
    NoUrl,
    #[snafu(display("nothing to import"))]
    Empty,
}

/// F10.2. A document is JSON or, when it is not, YAML (#59): an OpenAPI
/// document is as often written in one as in the other.
pub fn detect(text: &str) -> Result<(Format, Option<serde_json::Value>), ImportError> {
    let text = without_bom(text);
    let trimmed = text.trim_start();
    // `get`, not a slice: four bytes may end inside a character.
    if trimmed.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("curl")) {
        return Ok((Format::Curl, None));
    }
    if bruno::is_bru(text) {
        return Ok((Format::Bruno, None));
    }
    if http_file::is_http(text) {
        return Ok((Format::Http, None));
    }
    if crate::graphql_sdl::is_sdl(text) {
        return Ok((Format::GraphQlSdl, None));
    }
    let json = document(text)?;
    let format = match &json {
        serde_json::Value::Object(map) if map.contains_key("cyberapi") => Format::CyberApi,
        serde_json::Value::Object(map) if map.contains_key("swagger") => Format::Swagger,
        serde_json::Value::Object(map) if map.contains_key("openapi") => Format::OpenApi,
        serde_json::Value::Object(map) if map.contains_key("item") => Format::Postman,
        serde_json::Value::Object(map)
            if map.get("values").is_some_and(serde_json::Value::is_array)
                && (map.contains_key("_postman_variable_scope") || map.contains_key("name")) =>
        {
            Format::PostmanEnvironment
        }
        json if yaak::is_yaak(json) => Format::Yaak,
        json if apidog::is_apidog(json) => Format::Apidog,
        serde_json::Value::Object(map) if map.get("resources").is_some_and(serde_json::Value::is_array) => {
            Format::Insomnia
        }
        serde_json::Value::Object(map) if map.get("log").is_some_and(|log| log.get("entries").is_some()) => Format::Har,
        json if opencollection::is_opencollection(json) => Format::OpenCollection,
        json if thunder::is_collection(json) => Format::ThunderClient,
        json if thunder::is_environment(json) => Format::ThunderClientEnvironment,
        json if hoppscotch::is_collection(json) => Format::Hoppscotch,
        json if hoppscotch::is_environment(json) => Format::HoppscotchEnvironment,
        json if paw::is_paw(json) => Format::Paw,
        json if http_file::is_environment(json) => Format::HttpEnvironment,
        _ => Format::CyberApi,
    };
    Ok((format, Some(json)))
}

/// JSON, or YAML that holds a mapping or a list: plain text reads as YAML
/// too, a single string, which is nothing to import. What looks like JSON
/// says why it is not JSON.
fn document(text: &str) -> Result<serde_json::Value, ImportError> {
    let json_error = match serde_json::from_str(text) {
        Ok(json) => return Ok(json),
        Err(error) => error,
    };
    let unreadable = |message: String| ImportError::Unreadable { message };
    if text.trim_start().starts_with(['{', '[']) {
        return Err(unreadable(json_error.to_string()));
    }
    match serde_saphyr::from_str::<serde_json::Value>(text) {
        Ok(yaml @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) => Ok(yaml),
        Ok(_) => Err(unreadable(json_error.to_string())),
        Err(error) => Err(unreadable(error.to_string())),
    }
}

/// Q-1: whether `url` points at this machine or a private network, as far
/// as it says: a loopback, private, link-local or unique-local address, or
/// a name such as `localhost`, `*.local`, `*.internal` or one without a
/// dot. A project's source is project data any editor sets; fetching one
/// of these reads what only the reader's machine reaches. A public name may
/// still resolve to such an address — this does not ask.
pub fn local_address(url: &str) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr};
    use url::Host;
    let private_v4 = |address: Ipv4Addr| {
        let [a, b, ..] = address.octets();
        address.is_loopback()
            || address.is_private()
            || address.is_link_local()
            || address.is_unspecified()
            // Shared address space (RFC 6598).
            || a == 100 && (64..128).contains(&b)
    };
    let private_v6 = |address: Ipv6Addr| {
        let first = address.segments()[0];
        address.is_loopback()
            || address.is_unspecified()
            || first & 0xfe00 == 0xfc00
            || first & 0xffc0 == 0xfe80
            || address.to_ipv4_mapped().is_some_and(private_v4)
    };
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    match parsed.host() {
        Some(Host::Ipv4(address)) => private_v4(address),
        Some(Host::Ipv6(address)) => private_v6(address),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            !name.contains('.')
                || [
                    ".localhost",
                    ".local",
                    ".internal",
                    ".lan",
                    ".home.arpa",
                    ".intranet",
                    ".corp",
                ]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        }
        None => false,
    }
}

/// BUG-26: `text` without the byte-order mark an editor on Windows may
/// start a file with: no format reads it, and `trim` keeps it.
fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// F10.1–F10.3: whatever was pasted or picked.
pub fn parse(text: &str) -> Result<ImportBundle, ImportError> {
    let text = without_bom(text);
    let (format, json) = detect(text)?;
    let name = json.as_ref().and_then(|json| json_name(format, json));
    let mut bundle = match (format, json) {
        (Format::Curl, _) => curl::parse(text)?,
        (Format::Bruno, _) => bruno::parse(text),
        (Format::Http, _) => http_file::parse(text),
        (Format::HttpEnvironment, Some(json)) => http_file::parse_environment(&json),
        (Format::Postman, Some(json)) => postman::parse(&json),
        (Format::PostmanEnvironment, Some(json)) => postman::parse_environment(&json),
        (Format::Insomnia, Some(json)) => insomnia::parse(&json),
        (Format::Swagger | Format::OpenApi, Some(json)) => openapi::parse(&json),
        (Format::Har, Some(json)) => har::parse(&json),
        (Format::Hoppscotch, Some(json)) => hoppscotch::parse(&json),
        (Format::HoppscotchEnvironment, Some(json)) => hoppscotch::parse_environment(&json),
        (Format::ThunderClient, Some(json)) => thunder::parse(&json),
        (Format::ThunderClientEnvironment, Some(json)) => thunder::parse_environment(&json),
        (Format::Yaak, Some(json)) => yaak::parse(&json),
        (Format::Apidog, Some(json)) => apidog::parse(&json),
        (Format::OpenCollection, Some(json)) => opencollection::parse(&json),
        (Format::Paw, Some(json)) => paw::parse(&json),
        (Format::GraphQlSdl, _) => graphql_sdl::parse(text),
        (_, Some(json)) => own::parse_value(&json),
        (_, None) => ImportBundle::default(),
    };
    if bundle.is_empty() {
        return EmptySnafu.fail();
    }
    if format != Format::CyberApi {
        lost::scan_templates(&mut bundle);
    }
    Ok(ImportBundle {
        name: name.or(bundle.name),
        ..bundle
    })
}

/// A collection's own name: Postman's and OpenCollection's `info.name`,
/// an OpenAPI or Swagger document's `info.title`, an Insomnia export's
/// workspace's name, a Hoppscotch collection's `name`.
fn json_name(format: Format, json: &serde_json::Value) -> Option<String> {
    fn text(value: Option<&serde_json::Value>) -> Option<&str> {
        value.and_then(serde_json::Value::as_str).map(str::trim)
    }
    let name = match format {
        Format::Postman => text(json.pointer("/info/name")),
        Format::OpenCollection if json.get("opencollection").is_some() => text(json.pointer("/info/name")),
        Format::Hoppscotch => hoppscotch::name(json).map(str::trim),
        Format::ThunderClient => thunder::name(json).map(str::trim),
        Format::Yaak => yaak::name(json).map(str::trim),
        Format::Apidog => apidog::name(json).map(str::trim),
        Format::Paw => paw::name(json).map(str::trim),
        Format::Swagger | Format::OpenApi => text(json.pointer("/info/title")),
        Format::Insomnia => json
            .get("resources")
            .and_then(serde_json::Value::as_array)?
            .iter()
            .find(|resource| text(resource.get("_type")) == Some("workspace"))
            .and_then(|workspace| text(workspace.get("name"))),
        Format::Curl
        | Format::PostmanEnvironment
        | Format::Har
        | Format::HoppscotchEnvironment
        | Format::ThunderClientEnvironment
        | Format::Bruno
        | Format::OpenCollection
        | Format::GraphQlSdl
        | Format::Http
        | Format::HttpEnvironment => None,
        Format::CyberApi => text(json.get("name")),
    };
    name.filter(|name| !name.is_empty()).map(str::to_string)
}

/// The request of a cURL command pasted where a URI goes: the editor fills
/// itself in from it. The body stays as pasted (#43): indenting it would
/// change the bytes that are sent. `None` for anything else.
pub fn request_from_curl(text: &str) -> Option<HttpRequest> {
    let ImportItem::Api { request, .. } = curl_command(text)?.items.into_iter().next()? else {
        return None;
    };
    Some(*request)
}

/// A cURL command, as the API it imports, named after its path (F10.5):
/// what pasting one into a project adds. `None` for anything else.
pub fn curl_command(text: &str) -> Option<ImportBundle> {
    let text = text.trim_start();
    let command = text.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("curl"))
        && text[4..].starts_with(char::is_whitespace);
    if !command {
        return None;
    }
    let mut bundle = curl::parse(text).ok()?;
    lost::scan_templates(&mut bundle);
    Some(bundle)
}

/// A request's URL with its query moved to the query list, as every importer
/// does (F10.3), and as the URI field does with a query typed into it
/// (#50). A URL that does not parse — `{{HOST}}/a?b=1` — is split by hand;
/// a fragment stays with the URL, where it was.
pub fn split_url(url: &str) -> (String, Vec<KvParam>) {
    let (url, fragment) = match url.split_once('#') {
        Some((url, fragment)) => (url, format!("#{fragment}")),
        None => (url, String::new()),
    };
    let Some((base, query)) = url.split_once('?') else {
        return (format!("{url}{fragment}"), Vec::new());
    };
    let pairs = url::form_urlencoded::parse(query.as_bytes())
        .map(|(key, value)| KvParam {
            key: key.into_owned(),
            value: value.into_owned(),
            enabled: true,
            ..Default::default()
        })
        .collect();
    (format!("{base}{fragment}"), pairs)
}

/// Splits a URI into `(base_without_query_or_fragment, query_opt, fragment_opt)`
/// while ignoring `?` and `#` inside `{{...}}` template expressions (R5).
pub fn split_uri_query(uri: &str) -> (&str, Option<&str>, Option<&str>) {
    let bytes = uri.as_bytes();
    let mut in_template = 0usize;
    let mut q_pos = None;
    let mut f_pos = None;
    let mut i = 0;

    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            in_template += 1;
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'}' && bytes[i + 1] == b'}' {
            in_template = in_template.saturating_sub(1);
            i += 2;
            continue;
        }
        if in_template == 0 {
            if bytes[i] == b'?' && q_pos.is_none() && f_pos.is_none() {
                q_pos = Some(i);
            } else if bytes[i] == b'#' && f_pos.is_none() {
                f_pos = Some(i);
                break;
            }
        }
        i += 1;
    }

    match (q_pos, f_pos) {
        (Some(q), Some(f)) => (&uri[..q], Some(&uri[q + 1..f]), Some(&uri[f + 1..])),
        (Some(q), None) => (&uri[..q], Some(&uri[q + 1..]), None),
        (None, Some(f)) => (&uri[..f], None, Some(&uri[f + 1..])),
        (None, None) => (uri, None, None),
    }
}

/// Splits a raw query string into `(key, value)` slices while respecting `{{...}}`
/// template expressions so `&` or `=` inside `{{fn(a=1&b=2)}}` are not split (R5).
pub fn split_query_pairs(query: &str) -> Vec<(&str, &str)> {
    if query.is_empty() {
        return Vec::new();
    }
    let bytes = query.as_bytes();
    let mut pairs = Vec::new();
    let mut in_template = 0usize;
    let mut seg_start = 0usize;
    let mut eq_pos = None;
    let mut i = 0;

    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            in_template += 1;
            i += 2;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'}' && bytes[i + 1] == b'}' {
            in_template = in_template.saturating_sub(1);
            i += 2;
            continue;
        }
        if in_template == 0 {
            if bytes[i] == b'=' && eq_pos.is_none() {
                eq_pos = Some(i);
            } else if bytes[i] == b'&' {
                let seg = &query[seg_start..i];
                if !seg.is_empty() {
                    if let Some(eq) = eq_pos {
                        pairs.push((&query[seg_start..eq], &query[eq + 1..i]));
                    } else {
                        pairs.push((seg, ""));
                    }
                }
                seg_start = i + 1;
                eq_pos = None;
            }
        }
        i += 1;
    }

    let tail = &query[seg_start..];
    if !tail.is_empty() {
        if let Some(eq) = eq_pos {
            pairs.push((&query[seg_start..eq], &query[eq + 1..]));
        } else {
            pairs.push((tail, ""));
        }
    }

    pairs
}

/// Formats `uri` + enabled `query` items into a single full URL string for
/// display in the URL input when `TextPrefs::query_in_url` is `true` (R5).
/// Preserves `#fragment` at the very end.
pub fn format_uri_with_query(uri: &str, query: &[KvParam]) -> String {
    let (base, existing_q, fragment) = split_uri_query(uri);
    let enabled_pairs: Vec<String> = query
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| {
            if kv.value.is_empty() {
                kv.key.clone()
            } else {
                format!("{}={}", kv.key, kv.value)
            }
        })
        .collect();

    let combined_q = match (existing_q.filter(|q| !q.is_empty()), enabled_pairs.is_empty()) {
        (Some(eq), false) => Some(format!("{eq}&{}", enabled_pairs.join("&"))),
        (Some(eq), true) => Some(eq.to_string()),
        (None, false) => Some(enabled_pairs.join("&")),
        (None, true) => None,
    };

    let mut out = base.to_string();
    if let Some(q) = combined_q {
        out.push('?');
        out.push_str(&q);
    }
    if let Some(frag) = fragment {
        out.push('#');
        out.push_str(frag);
    }
    out
}

/// Parses a full URL from the URL input when `TextPrefs::query_in_url` is `true`
/// into `(clean_uri_without_query, updated_query_vec)` so storage stays 100%
/// compatible with the table mode (`HttpRequest.uri` + `HttpRequest.query`, R5).
///
/// - Preserves `description` and OpenAPI schema metadata (`schema_type`,
///   `required`, `format`, `schema_enum`) from `previous_query` when keys match
///   in order.
/// - Retains disabled (`enabled == false`) parameters from `previous_query` so
///   switching modes never silently deletes disabled rows.
pub fn parse_uri_into_query(full_uri: &str, previous_query: &[KvParam]) -> (String, Vec<KvParam>) {
    let (base, query_opt, fragment) = split_uri_query(full_uri);
    let clean_uri = match fragment {
        Some(frag) => format!("{base}#{frag}"),
        None => base.to_string(),
    };

    let old_enabled: Vec<&KvParam> = previous_query
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .collect();
    let mut used = vec![false; old_enabled.len()];
    let mut new_query = Vec::new();

    if let Some(q_str) = query_opt {
        for (k, v) in split_query_pairs(q_str) {
            if k.is_empty() {
                continue;
            }
            let mut param = KvParam {
                key: k.to_string(),
                value: v.to_string(),
                enabled: true,
                ..Default::default()
            };
            if let Some((idx, matched)) = old_enabled
                .iter()
                .enumerate()
                .find(|(idx, old)| !used[*idx] && old.key == k)
            {
                used[idx] = true;
                param.description = matched.description.clone();
                param = param.with_schema_of(matched);
            }
            new_query.push(param);
        }
    }

    for disabled in previous_query
        .iter()
        .filter(|kv| !kv.enabled && !kv.key.trim().is_empty())
    {
        new_query.push(disabled.clone());
    }

    (clean_uri, new_query)
}

/// A body's type when nothing says it: JSON when it looks like JSON.
fn guess_content_type(body: &str) -> ContentType {
    let trimmed = body.trim();
    if (trimmed.starts_with('{') && trimmed.ends_with('}')) || (trimmed.starts_with('[') && trimmed.ends_with(']')) {
        ContentType::Json
    } else {
        ContentType::Plain
    }
}

/// A `Content-Type` value as the editor's type, if it is one of them.
fn content_type_of(value: &str) -> Option<ContentType> {
    let mime = value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    match mime.as_str() {
        "application/json" => Some(ContentType::Json),
        "application/x-www-form-urlencoded" => Some(ContentType::Form),
        "multipart/form-data" => Some(ContentType::Multipart),
        "application/octet-stream" => Some(ContentType::Binary),
        "application/xml" | "text/xml" => Some(ContentType::Xml),
        "text/plain" => Some(ContentType::Plain),
        "application/graphql" => Some(ContentType::GraphQl),
        _ => None,
    }
}

/// An API from the parts every format has.
fn api(name: &str, method: &str, url: &str) -> (String, HttpRequest) {
    let (uri, query) = split_url(url.trim());
    (
        if name.trim().is_empty() {
            uri.clone()
        } else {
            name.trim().to_string()
        },
        HttpRequest {
            method: HttpMethod::parse_lenient(method),
            uri,
            query,
            ..Default::default()
        },
    )
}

fn kv(key: &str, value: &str, enabled: bool) -> KvParam {
    KvParam {
        key: key.to_string(),
        value: value.to_string(),
        enabled,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Q-1.
    #[test]
    fn local_addresses_are_told() {
        for local in [
            "http://localhost:8080/openapi.json",
            "http://api.localhost/spec",
            "http://127.0.0.1/a",
            "http://10.1.2.3/a",
            "http://172.16.0.9/a",
            "http://192.168.1.1/a",
            "http://169.254.169.254/latest/meta-data",
            "http://100.64.0.1/a",
            "http://0.0.0.0/a",
            "http://[::1]/a",
            "http://[fd00::1]/a",
            "http://[fe80::1]/a",
            "http://[::ffff:10.0.0.1]/a",
            "http://intranet/spec",
            "https://wiki.corp/spec",
            "http://printer.local/a",
            "http://api.internal/a",
            "http://nas.home.arpa/a",
            "http://LOCALHOST./a",
        ] {
            assert!(local_address(local), "{local}");
        }
        for public in [
            "https://api.example.com/openapi.json",
            "https://8.8.8.8/a",
            "http://172.32.0.1/a",
            "http://[2001:db8::1]/a",
            "not an address",
        ] {
            assert!(!local_address(public), "{public}");
        }
    }

    /// BUG-26: a file that starts with a byte-order mark reads as without.
    #[test]
    fn a_byte_order_mark_is_left_out() {
        let http = "\u{feff}### login\nPOST https://api.test/login\n";
        assert_eq!(detect(http).map(|(format, _)| format), Ok(Format::Http));
        let names: Vec<String> = parse(http)
            .expect("imported")
            .items
            .iter()
            .map(|item| match item {
                ImportItem::Api { name, .. } | ImportItem::Folder { name, .. } => name.clone(),
            })
            .collect();
        assert_eq!(names, ["login"]);
        let postman = "\u{feff}{\"info\": {\"name\": \"shop\"}, \"item\": []}";
        assert_eq!(detect(postman).map(|(format, _)| format), Ok(Format::Postman));
        let curl = "\u{feff}curl https://api.test/ping";
        assert_eq!(detect(curl).map(|(format, _)| format), Ok(Format::Curl));
        assert!(parse(curl).is_ok());
    }

    /// C4: OAuth 2.0's grants asked without a browser come in from each
    /// format that has them; one asked in a browser inherits.
    #[test]
    fn oauth_comes_in_from_each_format() {
        use crate::auth::Auth;
        use crate::oauth::{ClientAuth, Grant, OAuth2};
        let auths = |text: &str| -> Vec<Auth> {
            fn walk(items: &[ImportItem], out: &mut Vec<Auth>) {
                for item in items {
                    match item {
                        ImportItem::Api { request, .. } => out.push(request.auth.clone()),
                        ImportItem::Folder { children, .. } => walk(children, out),
                    }
                }
            }
            let mut out = Vec::new();
            walk(&parse(text).expect("imported").items, &mut out);
            out
        };
        let oauth = |grant, client_auth, user: (&str, &str)| {
            Auth::from(OAuth2 {
                grant,
                token_url: "https://id.test/token".into(),
                client_id: "app".into(),
                client_secret: "s".into(),
                username: user.0.into(),
                password: user.1.into(),
                scope: "read".into(),
                client_auth,
                ..Default::default()
            })
        };
        let with_audience = |auth: Auth| match auth {
            Auth::OAuth2(oauth) => Auth::from(OAuth2 {
                audience: "https://api.test".into(),
                ..*oauth
            }),
            other => other,
        };
        let postman = r#"{"info": {"name": "S", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [
                {"name": "a", "request": {"method": "GET", "url": "https://api.test/a", "auth": {"type": "oauth2", "oauth2": [
                    {"key": "grant_type", "value": "password_credentials"}, {"key": "accessTokenUrl", "value": "https://id.test/token"},
                    {"key": "clientId", "value": "app"}, {"key": "clientSecret", "value": "s"}, {"key": "username", "value": "me"},
                    {"key": "password", "value": "pw"}, {"key": "scope", "value": "read"}, {"key": "client_authentication", "value": "body"},
                    {"key": "tokenRequestParams", "value": [{"key": "audience", "value": "https://api.test", "enabled": true, "send_as": "request_body"}]}]}}},
                {"name": "b", "request": {"method": "GET", "url": "https://api.test/b", "auth": {"type": "oauth2", "oauth2": [
                    {"key": "grant_type", "value": "authorization_code_with_pkce"},
                    {"key": "authUrl", "value": "https://id.test/authorize"},
                    {"key": "accessTokenUrl", "value": "https://id.test/token"},
                    {"key": "clientId", "value": "app"},
                    {"key": "redirect_uri", "value": "http://127.0.0.1:8765/callback"}]}}}
            ]}"#;
        assert_eq!(
            auths(postman),
            [
                with_audience(oauth(Grant::Password, ClientAuth::Body, ("me", "pw"))),
                Auth::from(OAuth2 {
                    grant: Grant::AuthorizationCode,
                    authorization_url: "https://id.test/authorize".into(),
                    token_url: "https://id.test/token".into(),
                    client_id: "app".into(),
                    redirect_port: 8765,
                    ..Default::default()
                })
            ]
        );
        let insomnia = r#"{"_type": "export", "__export_format": 4, "resources": [
            {"_id": "wrk_1", "_type": "workspace", "name": "S"},
            {"_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "a", "method": "GET", "url": "https://api.test/a",
             "authentication": {"type": "oauth2", "grantType": "client_credentials", "accessTokenUrl": "https://id.test/token",
                                "clientId": "app", "clientSecret": "s", "scope": "read", "credentialsInBody": false}}]}"#;
        assert_eq!(
            auths(insomnia),
            [oauth(Grant::ClientCredentials, ClientAuth::Header, ("", ""))]
        );
        let hoppscotch = r#"{"v": 12, "name": "S", "folders": [], "requests": [
            {"v": "17", "name": "a", "method": "GET", "endpoint": "https://api.test/a",
             "auth": {"authType": "oauth-2", "authActive": true, "grantTypeInfo": {"grantType": "CLIENT_CREDENTIALS",
                      "authEndpoint": "https://id.test/token", "clientID": "app", "clientSecret": "s", "scopes": "read",
                      "clientAuthentication": "IN_BODY"}}}]}"#;
        assert_eq!(
            auths(hoppscotch),
            [oauth(Grant::ClientCredentials, ClientAuth::Body, ("", ""))]
        );
        let bruno = "meta {\n  name: a\n}\n\nget {\n  url: https://api.test/a\n  auth: oauth2\n}\n\nauth:oauth2 {\n  grant_type: password\n  access_token_url: https://id.test/token\n  username: me\n  password: pw\n  client_id: app\n  client_secret: s\n  scope: read\n  credentials_placement: basic_auth_header\n}\n";
        assert_eq!(auths(bruno), [oauth(Grant::Password, ClientAuth::Header, ("me", "pw"))]);
    }

    #[test]
    fn a_pasted_curl_command_is_a_request() {
        let request = request_from_curl(" curl -X PUT 'https://a.test/x?y=1' -H 'X-A: 1'").expect("a request");
        assert_eq!(request.method, HttpMethod::Put);
        assert_eq!(request.uri, "https://a.test/x");
        assert_eq!(request.query, [kv("y", "1", true)]);
        assert_eq!(request.headers, [kv("X-A", "1", true)]);
        // A JSON body stays as pasted, so sending does not change its bytes.
        let request = request_from_curl(r#"curl https://a.test -H 'Content-Type: application/json' -d '{"a":[1]}'"#)
            .expect("a request");
        assert_eq!(request.body, r#"{"a":[1]}"#);
        // A URI, a word that only starts like one, a command without a URL.
        assert_eq!(request_from_curl("https://a.test/curl"), None);
        assert_eq!(request_from_curl("curly.test/a"), None);
        assert_eq!(request_from_curl("curl -v"), None);
        assert_eq!(request_from_curl("示例"), None);
        let bundle = curl_command("curl 'https://a.test/v1/users/login' -d 'a=1'").expect("a command");
        assert!(matches!(&bundle.items[..], [ImportItem::Api { name, .. }] if name == "login"));
        assert!(bundle.environment.is_empty());
        assert!(curl_command("  {\"item\": []}").is_none(), "only a cURL command");
    }

    #[test]
    fn formats_are_told_apart() {
        let format = |text: &str| detect(text).map(|(format, _)| format);
        assert_eq!(format("  curl https://a.test"), Ok(Format::Curl));
        assert_eq!(format(r#"{"swagger": "2.0"}"#), Ok(Format::Swagger));
        assert_eq!(format(r#"{"openapi": "3.0.1"}"#), Ok(Format::OpenApi));
        assert_eq!(format(r#"{"info": {}, "item": []}"#), Ok(Format::Postman));
        assert_eq!(format(r#"{"resources": []}"#), Ok(Format::Insomnia));
        assert_eq!(format(r#"{"log": {"entries": []}}"#), Ok(Format::Har));
        assert_eq!(
            format(r#"{"name": "a", "folders": [], "requests": []}"#),
            Ok(Format::Hoppscotch)
        );
        assert_eq!(
            format(r#"[{"name": "a", "folders": [], "requests": []}]"#),
            Ok(Format::Hoppscotch)
        );
        assert_eq!(
            format(r#"{"name": "dev", "variables": [{"key": "a", "value": "1"}]}"#),
            Ok(Format::HoppscotchEnvironment)
        );
        assert_eq!(
            format(r#"{"clientName": "Thunder Client", "collectionName": "a", "folders": [], "requests": []}"#),
            Ok(Format::ThunderClient)
        );
        assert_eq!(
            format(r#"{"clientName": "Thunder Client", "environmentName": "dev", "data": []}"#),
            Ok(Format::ThunderClientEnvironment)
        );
        assert_eq!(
            format(r#"{"yaakVersion": "2025.4.0", "yaakSchema": 4, "resources": {"workspaces": []}}"#),
            Ok(Format::Yaak)
        );
        assert_eq!(
            format(r#"{"apidogProject": "1.0.0", "apiCollection": []}"#),
            Ok(Format::Apidog)
        );
        assert_eq!(
            format(r#"{"apifoxProject": "1.0.0", "apiCollection": []}"#),
            Ok(Format::Apidog)
        );
        assert_eq!(format("meta {\n  name: a\n}\nget {\n  url: /a\n}\n"), Ok(Format::Bruno));
        // B8.
        assert_eq!(format("POST {{host}}/a\n\n{}\n"), Ok(Format::Http));
        assert_eq!(format(r#"{"dev": {"host": "h"}}"#), Ok(Format::HttpEnvironment));
        assert!(
            format("https://a.test/spec.json").is_err(),
            "an address to fetch, not a request"
        );
        assert_eq!(
            format("opencollection: 1.0.0\ninfo:\n  name: a\n"),
            Ok(Format::OpenCollection)
        );
        assert_eq!(
            format("info:\n  name: a\n  type: http\nhttp:\n  url: /a\n"),
            Ok(Format::OpenCollection)
        );
        assert_eq!(format(r#"{"paw":{"name":"Demo","requests":[]}}"#), Ok(Format::Paw));
        assert_eq!(format("type Query { user(id: ID!): String }\n"), Ok(Format::GraphQlSdl));
        assert_eq!(
            format("schema { query: Root }\ntype Root { ping: String }\n"),
            Ok(Format::GraphQlSdl)
        );
        assert_eq!(format("[]"), Ok(Format::CyberApi));
        assert!(matches!(format("hello"), Err(ImportError::Unreadable { .. })));
        // A character of several bytes across the fourth is text, not a panic.
        assert!(matches!(format("新建接口"), Err(ImportError::Unreadable { .. })));
        assert!(matches!(format("cu新"), Err(ImportError::Unreadable { .. })));
        assert_eq!(parse("[]"), Err(ImportError::Empty));
    }

    #[test]
    fn an_openapi_document_in_yaml_imports_as_its_json_would() {
        let yaml = r#"
openapi: 3.0.1
info:
  title: Pets
paths:
  /pets/{id}:
    get:
      summary: one pet
      tags: [pets]
      responses:
        200:
          description: ok
  /stores:
    post:
      summary: a store
"#;
        let json = r#"{"openapi": "3.0.1", "info": {"title": "Pets"}, "paths": {
            "/pets/{id}": {"get": {"summary": "one pet", "tags": ["pets"], "responses": {"200": {"description": "ok"}}}},
            "/stores": {"post": {"summary": "a store"}}
        }}"#;
        assert_eq!(detect(yaml).map(|(format, _)| format), Ok(Format::OpenApi));
        assert_eq!(parse(yaml), parse(json));
        assert_eq!(parse(yaml).expect("parse").name.as_deref(), Some("Pets"));
        // Plain text is a YAML string, which is nothing to import; what
        // looks like JSON says why it is not.
        assert!(matches!(detect("hello"), Err(ImportError::Unreadable { .. })));
        let Err(ImportError::Unreadable { message }) = detect(r#"{"a": "#) else {
            panic!("not JSON")
        };
        assert!(message.contains("EOF"), "{message}");
        // YAML that does not read says why.
        assert!(matches!(detect("a: [1, 2"), Err(ImportError::Unreadable { .. })));
    }

    #[test]
    fn a_collection_names_the_project_made_from_it() {
        let name = |text: &str| parse(text).expect("parse").name;
        let api = r#"{"name": "a", "request": {"method": "GET", "url": "http://a.test"}}"#;
        assert_eq!(
            name(&format!(r#"{{"info": {{"name": " Shop "}}, "item": [{api}]}}"#)),
            Some("Shop".into())
        );
        let paths = r#""paths": {"/a": {"get": {"summary": "a"}}}"#;
        assert_eq!(
            name(&format!(
                r#"{{"openapi": "3.0.1", "info": {{"title": "Pets"}}, {paths}}}"#
            )),
            Some("Pets".into())
        );
        assert_eq!(
            name(&format!(r#"{{"swagger": "2.0", "info": {{"title": ""}}, {paths}}}"#)),
            None,
            "an empty name is none"
        );
        let insomnia = r#"{"resources": [
            {"_type": "workspace", "_id": "wrk_1", "name": "Billing"},
            {"_type": "request", "_id": "req_1", "parentId": "wrk_1", "name": "a", "method": "GET", "url": "http://a.test"}
        ]}"#;
        assert_eq!(name(insomnia), Some("Billing".into()));
        assert_eq!(name("curl http://a.test/x"), None);
    }

    #[test]
    fn every_item_gets_a_new_id() {
        let items = vec![
            ImportItem::Folder {
                name: "a".into(),
                settings: Default::default(),
                children: vec![
                    ImportItem::Api {
                        name: "x".into(),
                        request: Box::default(),
                    },
                    ImportItem::Folder {
                        name: "b".into(),
                        children: vec![],
                        settings: Default::default(),
                    },
                ],
            },
            ImportItem::Api {
                name: "y".into(),
                request: Box::default(),
            },
        ];
        let mut next = 0;
        let assigned = assign_ids(&items, &mut || {
            next += 1;
            ItemId::new(format!("n{next}"))
        });
        assert_eq!(assigned.top, [ItemId::from("n1"), ItemId::from("n4")]);
        assert_eq!(
            assigned.folders,
            [
                (
                    "n1".into(),
                    "a".to_string(),
                    vec![ItemId::from("n2"), ItemId::from("n3")],
                    FolderSettings::default()
                ),
                ("n3".into(), "b".to_string(), vec![], FolderSettings::default()),
            ]
        );
        assert_eq!(
            assigned
                .apis
                .iter()
                .map(|(id, name, _)| (id.as_str(), name.as_str()))
                .collect::<Vec<_>>(),
            [("n2", "x"), ("n4", "y")]
        );
    }

    #[test]
    fn query_strings_become_lists() {
        assert_eq!(
            split_url("{{HOST}}/a?b=1&c=x%20y"),
            ("{{HOST}}/a".to_string(), vec![kv("b", "1", true), kv("c", "x y", true)])
        );
        // A key alone, an empty pair, a template, a fragment.
        assert_eq!(
            split_url("/a?flag&&t={{value(token)}}#top"),
            (
                "/a#top".to_string(),
                vec![kv("flag", "", true), kv("t", "{{value(token)}}", true)]
            )
        );
        assert_eq!(split_url("/a"), ("/a".to_string(), vec![]));
        assert_eq!(split_url("/a?"), ("/a".to_string(), vec![]));
        assert_eq!(split_url("/a#x"), ("/a#x".to_string(), vec![]));
        assert_eq!(
            content_type_of("application/json; charset=utf-8"),
            Some(ContentType::Json)
        );
        assert_eq!(content_type_of("application/vnd.api+json"), None);
        assert_eq!(guess_content_type(" [1] "), ContentType::Json);
    }

    #[test]
    fn test_split_uri_query_with_fragment_and_templates() {
        assert_eq!(
            split_uri_query("https://example.com/api/v1/users?page=1&size=20#section"),
            (
                "https://example.com/api/v1/users",
                Some("page=1&size=20"),
                Some("section")
            )
        );
        assert_eq!(
            split_uri_query("{{BASE_URL}}/items/{{id}}?filter={{expr(a?b:c)}}#frag"),
            (
                "{{BASE_URL}}/items/{{id}}",
                Some("filter={{expr(a?b:c)}}"),
                Some("frag")
            )
        );
        assert_eq!(
            split_uri_query("https://example.com/path#frag?not_query=1"),
            ("https://example.com/path", None, Some("frag?not_query=1"))
        );
    }

    #[test]
    fn test_split_query_pairs_preserves_templates() {
        let pairs = split_query_pairs("a=1&b={{fn(x=1&y=2)}}&flag&&c=hello%20world");
        assert_eq!(
            pairs,
            vec![
                ("a", "1"),
                ("b", "{{fn(x=1&y=2)}}"),
                ("flag", ""),
                ("c", "hello%20world"),
            ]
        );
    }

    #[test]
    fn test_format_uri_with_query_and_fragment() {
        let query = vec![
            kv("page", "1", true),
            kv("debug", "true", false),
            kv("tag", "{{env_tag}}", true),
            kv("flag", "", true),
        ];
        assert_eq!(
            format_uri_with_query("{{HOST}}/users#top", &query),
            "{{HOST}}/users?page=1&tag={{env_tag}}&flag#top"
        );
        assert_eq!(format_uri_with_query("{{HOST}}/users", &[]), "{{HOST}}/users");
    }

    #[test]
    fn test_parse_uri_into_query_preserves_metadata_and_disabled() {
        let prev = vec![
            KvParam {
                key: "page".into(),
                value: "1".into(),
                enabled: true,
                description: "Page number".into(),
                schema_type: "integer".into(),
                required: Some(true),
                format: "int32".into(),
                schema_enum: vec!["1".into(), "2".into()],
            },
            KvParam {
                key: "disabled_key".into(),
                value: "secret".into(),
                enabled: false,
                description: "Keep me".into(),
                ..Default::default()
            },
        ];
        let (clean_uri, updated) = parse_uri_into_query("{{HOST}}/users?page=2&sort=asc#results", &prev);
        assert_eq!(clean_uri, "{{HOST}}/users#results");
        assert_eq!(updated.len(), 3);
        assert_eq!(updated[0].key, "page");
        assert_eq!(updated[0].value, "2");
        assert!(updated[0].enabled);
        assert_eq!(updated[0].description, "Page number");
        assert_eq!(updated[0].schema_type, "integer");
        assert_eq!(updated[0].required, Some(true));
        assert_eq!(updated[0].format, "int32");
        assert_eq!(updated[0].schema_enum, vec!["1".to_string(), "2".to_string()]);

        assert_eq!(updated[1].key, "sort");
        assert_eq!(updated[1].value, "asc");
        assert!(updated[1].enabled);

        assert_eq!(updated[2].key, "disabled_key");
        assert_eq!(updated[2].value, "secret");
        assert!(!updated[2].enabled);
        assert_eq!(updated[2].description, "Keep me");
    }

    #[test]
    fn test_mode_switch_roundtrip_lossless() {
        let original_uri = "{{HOST}}/api/v1/orders#summary";
        let original_query = vec![
            KvParam {
                key: "status".into(),
                value: "open".into(),
                enabled: true,
                description: "Order status".into(),
                schema_type: "string".into(),
                required: Some(false),
                format: String::new(),
                schema_enum: vec!["open".into(), "closed".into()],
            },
            KvParam {
                key: "filter".into(),
                value: "{{expr(a=1&b=2)}}".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "archived".into(),
                value: "false".into(),
                enabled: false,
                description: "Include archived".into(),
                ..Default::default()
            },
        ];

        let inline_url = format_uri_with_query(original_uri, &original_query);
        assert_eq!(
            inline_url,
            "{{HOST}}/api/v1/orders?status=open&filter={{expr(a=1&b=2)}}#summary"
        );

        let (roundtrip_uri, roundtrip_query) = parse_uri_into_query(&inline_url, &original_query);
        assert_eq!(roundtrip_uri, original_uri);
        assert_eq!(roundtrip_query, original_query);
    }
}
