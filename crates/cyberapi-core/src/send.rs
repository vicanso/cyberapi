//! A saved request made ready to send (M5, F5.2–F5.4): the environment
//! variable put into the URI, the project's global headers added, the
//! template functions run, the body encoded, the query appended — what an
//! `HttpEngine` needs and nothing it has to look up.
//!
//! Header precedence (#3): the old app inserted the request's own headers,
//! then the global ones, then its defaults, each replacing a same-named one
//! before it — so a global header overrode the request's own. Here the
//! request wins: defaults, then global headers, then Basic auth, then the
//! request's own headers.
//!
//! The engine is `cyberapi-http`'s; in the browser build the prepared
//! request crosses the bridge as JSON.
//!
//! A gRPC call (`crate::grpc`) goes as the HTTP/2 POST gRPC is: its message
//! encoded with the definitions the API keeps, its headers the metadata,
//! no query.

use crate::digest::DigestLogin;
use crate::graphql::GraphQlBody;
use crate::grpc::{self, GrpcBody};
use crate::inherit::Inherited;
use crate::model::{
    ContentType, HttpMethod, HttpRequest, Variable, VariableCategory, path_param_names, replace_path_params,
    split_env_prefix,
};
use crate::prefs::{HttpVersion, Timeouts};
use crate::proxy::ProxyPrefs;
use crate::send_lite::has_commented_trailing_comma;
pub use crate::send_lite::{base64_bytes, encode_uri_bytes, encode_uri_component, form_fields, strip_json_comments};
pub use crate::send_prepare::{
    ACCEPT_ENCODING, PAGE_FILE, binary_display_path, binary_file_name, body_is_blank, fill_values, global_header_names,
    guessed_binary_content_type, is_file_value, page_file, page_file_marker, resolve_uri, sent_request, unsent_body,
};
use crate::send_prepare::{
    apply_query_and_auth, assemble_body, check_environment, names_authorization, oauth_login, rendered,
    resolve_path_uri, sent_headers, with_scheme,
};
pub(crate) use crate::send_prepare::{enabled, global_headers, raw_path_param};
pub use crate::send_vars::{missing_extractions, referenced_variables, unresolved_variables};
use crate::template::{self, FileReader, Inputs, Needs, TemplateError};
use serde::{Deserialize, Serialize};
use snafu::Snafu;

/// A request as it goes out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedRequest {
    pub method: HttpMethod,
    pub url: String,
    /// One per name, ignoring case, in the order they are sent.
    pub headers: Vec<(String, String)>,
    #[serde(with = "base64_bytes")]
    pub body: Vec<u8>,
    /// Seconds, each above zero.
    pub timeouts: Timeouts,
    /// HTTPS goes ahead whatever the server's certificate (F14.9).
    #[serde(default)]
    pub accept_invalid_certs: bool,
    /// F14.10.
    #[serde(default)]
    pub http_version: HttpVersion,
    /// The answer is a stream whatever its type says (a gRPC call's that
    /// streams from the server): a watched send reads it as it comes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub streams: bool,
    /// The proxy it goes through (#60). Never sent to the bridge: what a
    /// page asks of it goes direct, within its address rules.
    #[serde(skip)]
    pub proxy: ProxyPrefs,
    /// C2: what answers a server's Digest challenge, should it ask. Never
    /// sent to the bridge: the answer goes, as a header.
    #[serde(skip)]
    pub digest: Option<DigestLogin>,
    /// C4: what the token it is signed with is asked with; the service
    /// asks, and adds the `Authorization`. Never sent to the bridge: the
    /// token request and the token go, as requests and a header.
    #[serde(skip)]
    pub oauth: Option<crate::oauth::OAuthLogin>,
    /// C4: AWS SigV4 credentials used to sign this request (kept for `--aws-sigv4`
    /// cURL output and per-request re-signing in load tests; never sent to the bridge).
    #[serde(skip)]
    pub aws_sigv4: Option<crate::aws_sigv4::AwsSigV4Login>,
    /// R6: whether JWT Bearer signing contributed to this prepared request
    /// (kept for Copy-as-Code expiry notes and per-request re-signing in load tests).
    #[serde(skip)]
    pub jwt_bearer: bool,
    /// C5: the client certificate and the authorities its handshake takes
    /// (`certificates::tls_for`). Never sent to the bridge, which reads no
    /// files of its own for anyone.
    #[serde(skip)]
    pub tls: crate::certificates::Tls,
    /// Custom host mapping override IP (desktop and CLI only; never sent across
    /// the wire to `cyberapi-bridge`).
    #[serde(skip)]
    pub host_override: Option<std::net::IpAddr>,
}

impl PreparedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Snafu, PartialEq, Eq)]
pub enum PrepareError {
    #[snafu(display("{source}"))]
    Template { source: TemplateError },
    #[snafu(display("{uri} is not a URL: {message}"))]
    Url { uri: String, message: String },
    /// The URI starts with `{{NAME}}` and no enabled environment variable
    /// has that name (#50): said as that, not as the URL it leaves behind;
    /// `within`, the named environment it was sent in (#61).
    #[snafu(display("there is no enabled environment variable {name}{}", within.as_ref().map(|within| format!(" in {within}")).unwrap_or_default()))]
    Environment { name: String, within: Option<String> },
    /// A GraphQL body's variables, once their templates ran, are not a
    /// JSON object.
    #[snafu(display("the GraphQL variables cannot be read: {message}"))]
    GraphQlVariables { message: String },
    /// A gRPC call cannot be made: no method chosen, no definitions, a
    /// message they do not read.
    #[snafu(display("{message}"))]
    Grpc { message: String },
    /// R6: signing a JWT Bearer token failed (missing secret, bad JSON, bad PEM).
    #[snafu(display("{message}"))]
    Jwt { message: String },
    /// A matching custom host mapping rule resolved to an invalid IP address.
    #[snafu(display("invalid host mapping address for {host}: {address:?}"))]
    HostMapping { host: String, address: String },
}

/// What [`prepare`] takes besides the request.
pub struct Context<'a> {
    /// The project's variables, any category.
    pub variables: &'a [Variable],
    pub template: &'a Inputs,
    pub files: &'a dyn FileReader,
    pub user_agent: &'a str,
    pub timeouts: Timeouts,
    /// F14.9.
    pub accept_invalid_certs: bool,
    /// F14.10.
    pub http_version: HttpVersion,
    /// #60.
    pub proxy: &'a ProxyPrefs,
    /// Separates multipart fields; random, from the caller.
    pub boundary: &'a str,
    /// What the API takes from its folders and project (#66).
    pub inherited: &'a Inherited,
    /// The named environment it is sent in (#61), for what an error says:
    /// `variables` are already the ones it reads (`environments::effective`).
    pub environment: Option<&'a str>,
    /// Global custom host mappings (`SendPrefs::host_mappings`); project rules
    /// come from `inherited.host_mappings`.
    pub host_mappings: &'a [crate::host_map::HostMapping],
}

fn preview_templates(text: &str, custom: &[(String, String)], depth: usize) -> String {
    if !text.contains("{{") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.get(1..).and_then(|tail| tail.find("}}")).map(|at| at + 1) else {
            break;
        };
        out.push_str(&rest[..start]);
        let inner = &after[..end];
        let whole = &rest[start..start + 2 + end + 2];
        let lookup: Option<String> = if let Some(expr) = template::parse_inner(whole, inner) {
            (expr.chain.as_slice() == ["value"] && expr.params.len() == 1).then(|| expr.params[0].trim().to_string())
        } else {
            let trimmed = inner.trim();
            (!trimmed.is_empty()
                && !trimmed.starts_with('$')
                && !trimmed.contains(['(', ')', '.', ' ', '\t', '\r', '\n', '{', '}']))
            .then(|| trimmed.to_string())
        };
        if let Some(name) = lookup.as_deref()
            && let Some((_, found)) = custom.iter().find(|(k, _)| k == name)
        {
            if found.contains("{{") && depth < 4 {
                out.push_str(&preview_templates(found, custom, depth + 1));
            } else {
                out.push_str(found);
            }
        } else {
            out.push_str(whole);
        }
        rest = &rest[start + 2 + end + 2..];
    }
    out.push_str(rest);
    out
}

/// Non-failing URI preview for hover tooltips, production confirmation dialogs,
/// and pre-request cookie matching: resolves any leading `{{ENV}}` prefix,
/// substitutes `:param`/`{param}` path parameters, and expands `{{name}}` /
/// `{{value(name)}}` templates in the URL while leaving dynamic functions intact.
pub fn preview_uri(request: &HttpRequest, variables: &[Variable], inherited: &Inherited) -> String {
    let custom = custom_and_env_values(variables);
    let trimmed = request.uri.trim();
    let unresolved_prefix = matches!(
        split_env_prefix(trimmed),
        (Some(name), _) if !enabled(variables, VariableCategory::Environment).any(|v| v.name == name)
    );
    let base = resolve_uri(trimmed, variables);
    let names = path_param_names(trimmed);
    let with_paths = if names.is_empty() {
        base
    } else {
        let mut rendered_values: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for name in names {
            if let Some(raw) = raw_path_param(request, variables, inherited, &custom, &name) {
                let val = preview_templates(raw, &custom, 0);
                if !val.is_empty() {
                    let shown = if val.contains(crate::secrets::MASK) {
                        val
                    } else {
                        encode_uri_component(&val)
                    };
                    rendered_values.insert(name, shown);
                }
            }
        }
        replace_path_params(&base, |name| rendered_values.get(name).cloned())
    };
    if unresolved_prefix && let (Some(prefix), tail) = split_env_prefix(&with_paths) {
        format!("{{{{{prefix}}}}}{}", preview_templates(tail, &custom, 0))
    } else {
        preview_templates(&with_paths, &custom, 0)
    }
}

/// The enabled custom variables, followed by enabled environment variables
/// whose names are not already listed.
pub fn custom_and_env_values(variables: &[Variable]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = enabled(variables, VariableCategory::Custom)
        .map(|v| (v.name.clone(), v.value.clone()))
        .collect();
    for v in enabled(variables, VariableCategory::Environment) {
        if !out.iter().any(|(name, _)| name == &v.name) {
            out.push((v.name.clone(), v.value.clone()));
        }
    }
    out
}

pub(crate) fn append_body_texts<'a>(texts: &mut Vec<std::borrow::Cow<'a, str>>, request: &'a HttpRequest) {
    if !request.body.contains("{{") {
        return;
    }
    if request.method == HttpMethod::Grpc {
        texts.push(strip_json_comments(&GrpcBody::read(&request.body).message).into());
    } else if request.content_type == ContentType::GraphQl {
        let graphql = GraphQlBody::read(&request.body);
        texts.push(graphql.query.into());
        texts.push(strip_json_comments(&graphql.variables).into());
    } else if request.method == HttpMethod::WebSocket {
        texts.push(strip_json_comments(&request.body).into());
    } else if request.method.has_body() {
        if request.content_type.is_key_value() {
            texts.extend(
                form_fields(&request.body)
                    .into_iter()
                    .filter(|kv| kv.enabled)
                    .map(|kv| kv.value.into()),
            );
        } else if request.content_type == ContentType::Binary {
            if let Some(path) = request.body.trim().strip_prefix("file://") {
                texts.push(path.into());
            }
        } else {
            texts.push(strip_json_comments(&request.body).into());
        }
    }
}

/// Returns the URI text evaluated for templates after leading `{{ENV}}` handling:
/// when the leading prefix resolves to an enabled environment variable, includes
/// its value (so nested templates inside the host are scanned too); otherwise
/// returns only the tail after the unresolved prefix so `referenced_variables`
/// preserves `env_only = true` for that leading name.
pub(crate) fn uri_templated_tail<'a>(uri: &'a str, variables: &'a [Variable]) -> std::borrow::Cow<'a, str> {
    let trimmed = uri.trim();
    match split_env_prefix(trimmed) {
        (Some(name), rest) => match enabled(variables, VariableCategory::Environment).find(|v| v.name == name) {
            Some(variable) => format!("{}{rest}", variable.value).into(),
            None => rest.into(),
        },
        (None, _) => trimmed.into(),
    }
}

/// Collects every templated text on `request`:
/// - `prepare_order == false` (`needs`): keeps body-first order + referenced nested vars;
/// - `prepare_order == true` (`pending_shared_calls`): mirrors exact [`prepare`] evaluation order.
fn collect_templated_texts<'a>(
    request: &'a HttpRequest,
    variables: &'a [Variable],
    inherited: &'a Inherited,
    custom: &'a [(String, String)],
    prepare_order: bool,
) -> Vec<std::borrow::Cow<'a, str>> {
    let mut texts: Vec<std::borrow::Cow<'a, str>> = Vec::new();
    let grpc = request.method == HttpMethod::Grpc;
    if !prepare_order || grpc {
        append_body_texts(&mut texts, request);
    }
    if grpc {
        texts.push(uri_templated_tail(&request.uri, variables));
    }
    if !grpc {
        if prepare_order {
            for name in path_param_names(&request.uri) {
                if let Some(raw) = raw_path_param(request, variables, inherited, custom, &name) {
                    texts.push(raw.into());
                }
            }
            texts.push(uri_templated_tail(&request.uri, variables));
        }
        texts.extend(
            request
                .query
                .iter()
                .filter(|kv| kv.enabled)
                .map(|kv| kv.value.as_str().into()),
        );
        if !prepare_order {
            texts.extend(
                request
                    .headers
                    .iter()
                    .filter(|kv| kv.enabled)
                    .map(|kv| kv.value.as_str().into()),
            );
            for name in path_param_names(&request.uri) {
                if let Some(raw) = raw_path_param(request, variables, inherited, custom, &name) {
                    texts.push(raw.into());
                }
            }
            texts.push(uri_templated_tail(&request.uri, variables));
        }
    }
    if grpc && !prepare_order {
        texts.extend(
            request
                .headers
                .iter()
                .filter(|kv| kv.enabled)
                .map(|kv| kv.value.as_str().into()),
        );
    }
    if prepare_order {
        texts.extend(inherited.auth(&request.auth).templates().into_iter().map(Into::into));
        if !grpc && request.content_type == ContentType::GraphQl {
            append_body_texts(&mut texts, request);
        }
    }
    texts.extend(global_headers(variables).map(|v| v.value.as_str().into()));
    texts.extend(inherited.sent_headers().map(|kv| kv.value.as_str().into()));
    if prepare_order {
        texts.extend(
            request
                .headers
                .iter()
                .filter(|kv| kv.enabled)
                .map(|kv| kv.value.as_str().into()),
        );
        if !grpc && request.content_type != ContentType::GraphQl {
            append_body_texts(&mut texts, request);
        }
    } else {
        texts.extend(inherited.auth(&request.auth).templates().into_iter().map(Into::into));
        for v in variables.iter().filter(|v| {
            v.enabled
                && matches!(v.category, VariableCategory::Custom | VariableCategory::Environment)
                && !v.name.is_empty()
                && v.value.contains("{{")
        }) {
            if texts.iter().any(|t| t.contains("{{") && t.contains(&v.name)) {
                texts.push(v.value.as_str().into());
            }
        }
    }
    texts
}

/// The texts whose template functions run: the body, or its form values;
/// URL templates after the leading environment prefix; path parameter, query,
/// and header values (not keys); the global headers, the folders' and the
/// auth it signs in with (#66).
pub(crate) fn templated_texts<'a>(
    request: &'a HttpRequest,
    variables: &'a [Variable],
    inherited: &'a Inherited,
) -> Vec<std::borrow::Cow<'a, str>> {
    collect_templated_texts(request, variables, inherited, &[], false)
}

/// A13: returns any shared-script function calls inside `request` (in exact [`prepare`]
/// evaluation order) not yet satisfied in `inputs.shared`.
pub fn pending_shared_calls(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
    inputs: &Inputs,
    files: &dyn FileReader,
) -> Vec<crate::script::SharedTemplateCall> {
    pending_shared_calls_with_host_mappings(request, variables, inherited, inputs, files, &[])
}

/// Like [`pending_shared_calls`], also inspecting any matching rule in
/// `global_host_mappings` alongside `inherited.host_mappings`.
pub fn pending_shared_calls_with_host_mappings(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
    inputs: &Inputs,
    files: &dyn FileReader,
    global_host_mappings: &[crate::host_map::HostMapping],
) -> Vec<crate::script::SharedTemplateCall> {
    let mut texts = collect_templated_texts(request, variables, inherited, &inputs.custom, true);
    if let Some(addr) = matching_host_mapping_address(request, variables, inherited, global_host_mappings)
        && addr.contains("{{")
    {
        texts.push(addr.into());
    }
    template::pending_shared_calls(&texts, inputs, files)
}

/// What the request's template functions need gathered before [`prepare`].
pub fn needs(request: &HttpRequest, variables: &[Variable], inherited: &Inherited) -> Needs {
    needs_with_host_mappings(request, variables, inherited, &[])
}

/// Like [`needs`], also scanning any matching rule in `global_host_mappings`
/// alongside `inherited.host_mappings`.
pub fn needs_with_host_mappings(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
    global_host_mappings: &[crate::host_map::HostMapping],
) -> Needs {
    let mut needs = Needs::default();
    for text in templated_texts(request, variables, inherited) {
        needs.add(template::needs(&text));
    }
    if let Some(addr) = matching_host_mapping_address(request, variables, inherited, global_host_mappings)
        && addr.contains("{{")
    {
        needs.add(template::needs(addr));
    }
    // F9 / R1: an imported `file://` multipart field or binary body with no
    // path yet asks for one as `{{openFile()}}` does.
    if request.method != HttpMethod::Grpc
        && request.method.has_body()
        && ((request.content_type == ContentType::Multipart
            && form_fields(&request.body)
                .iter()
                .any(|kv| kv.enabled && !kv.key.is_empty() && kv.value.trim() == "file://"))
            || (request.content_type == ContentType::Binary && request.body.trim() == "file://"))
    {
        needs.picks_file = true;
    }
    needs
}

/// A7b: whether `request` or any header/auth/variable it sends calls a
/// dynamic template function (`uuid`, `random`, `randomString`, `now`,
/// `timestamp`, `ts`).
pub fn has_dynamic_templates(request: &HttpRequest, variables: &[Variable], inherited: &Inherited) -> bool {
    has_dynamic_templates_with_host_mappings(request, variables, inherited, &[])
}

/// Like [`has_dynamic_templates`], also checking any matching rule in
/// `global_host_mappings` alongside `inherited.host_mappings`.
pub fn has_dynamic_templates_with_host_mappings(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
    global_host_mappings: &[crate::host_map::HostMapping],
) -> bool {
    templated_texts(request, variables, inherited)
        .iter()
        .any(|text| template::has_dynamic(text))
        || matching_host_mapping_address(request, variables, inherited, global_host_mappings)
            .is_some_and(template::has_dynamic)
}

fn matching_host_mapping_address<'a>(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &'a Inherited,
    global_host_mappings: &'a [crate::host_map::HostMapping],
) -> Option<&'a str> {
    if inherited.host_mappings.is_empty() && global_host_mappings.is_empty() {
        return None;
    }
    let preview = preview_uri(request, variables, inherited);
    let candidate = match request.method {
        HttpMethod::Grpc => grpc::address_url(&preview),
        HttpMethod::WebSocket => crate::ws::address(&preview),
        _ => with_scheme(&preview),
    };
    let url = url::Url::parse(&candidate).ok()?;
    let url::Host::Domain(host) = url.host()? else {
        return None;
    };
    let port = url.port_or_known_default()?;
    crate::host_map::matching_rule(&inherited.host_mappings, global_host_mappings, host, port)
        .map(|rule| rule.address.as_str())
}

fn resolve_url_host_override(url: &url::Url, cx: &Context<'_>) -> Result<Option<std::net::IpAddr>, PrepareError> {
    if cx.inherited.host_mappings.is_empty() && cx.host_mappings.is_empty() {
        return Ok(None);
    }
    let Some(url::Host::Domain(host)) = url.host() else {
        return Ok(None);
    };
    let Some(port) = url.port_or_known_default() else {
        return Ok(None);
    };
    crate::host_map::resolve_host_mapping(&cx.inherited.host_mappings, cx.host_mappings, host, port, |text| {
        template::render(text, cx.template, cx.files)
    })
}

fn toggle_single_line(
    raw: &str,
    marker: &str,
    marker_with_space: &str,
    uncomment: bool,
    has_non_blank: bool,
    min_indent: usize,
) -> (String, usize, isize) {
    let content_len = raw.trim_end_matches('\r').len();
    let cr = &raw[content_len..];
    let content = &raw[..content_len];
    if uncomment {
        let indent = content.len() - content.trim_start_matches([' ', '\t']).len();
        let after = &content[indent..];
        let removed = if after.starts_with(marker_with_space) {
            marker_with_space.len()
        } else if after.starts_with(marker) {
            marker.len()
        } else {
            0
        };
        (
            format!("{}{}{cr}", &content[..indent], &content[indent + removed..]),
            indent,
            -(removed as isize),
        )
    } else if has_non_blank && content.trim().is_empty() {
        (raw.to_string(), 0, 0)
    } else {
        let indent = if has_non_blank { min_indent } else { content.len() };
        (
            format!("{}{marker_with_space}{}{cr}", &content[..indent], &content[indent..]),
            indent,
            marker_with_space.len() as isize,
        )
    }
}

/// Toggles `marker` (`"//"` for JSON, `"#"` for GraphQL) line comments across
/// the lines covered by `selected` in `text`, returning
/// `(replace_range, replacement, new_selection)`.
pub fn toggle_line_comment(
    text: &str,
    selected: std::ops::Range<usize>,
    marker: &str,
) -> (std::ops::Range<usize>, String, std::ops::Range<usize>) {
    struct Line<'a> {
        start: usize,
        end: usize,
        text: &'a str,
    }

    let start = selected.start.min(text.len());
    let end = selected.end.min(text.len()).max(start);
    let mut lines = Vec::new();
    let mut pos = 0;
    for raw in text.split('\n') {
        let line_end = pos + raw.len();
        lines.push(Line {
            start: pos,
            end: line_end,
            text: raw,
        });
        pos = line_end + 1;
    }
    if lines.is_empty() {
        lines.push(Line {
            start: 0,
            end: 0,
            text: "",
        });
    }

    let start_row = lines
        .iter()
        .position(|line| start <= line.end)
        .unwrap_or(lines.len() - 1);
    let mut end_row = lines.iter().position(|line| end <= line.end).unwrap_or(lines.len() - 1);
    let ended_at_next_line_start = end > start && end_row > start_row && end == lines[end_row].start;
    if ended_at_next_line_start {
        end_row -= 1;
    }

    let target = &lines[start_row..=end_row];
    let replace_range = target.first().map(|l| l.start).unwrap_or(0)..target.last().map(|l| l.end).unwrap_or(0);
    let has_non_blank = target.iter().any(|l| !l.text.trim().is_empty());
    let uncomment = has_non_blank
        && target
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .all(|l| l.text.trim_start().starts_with(marker));
    let min_indent = if !uncomment && has_non_blank {
        target
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .map(|l| l.text.len() - l.text.trim_start_matches([' ', '\t']).len())
            .min()
            .unwrap_or(0)
    } else {
        0
    };
    let marker_with_space = format!("{marker} ");

    let mut replaced_lines = Vec::with_capacity(target.len());
    let mut new_start = start;
    let mut new_end = end;
    let mut running_offset = replace_range.start;

    for (idx, line) in target.iter().enumerate() {
        let (new_line, indent, delta) = toggle_single_line(
            line.text,
            marker,
            &marker_with_space,
            uncomment,
            has_non_blank,
            min_indent,
        );
        let map_col = |col: usize| -> usize {
            if delta >= 0 {
                let added = delta as usize;
                if col >= indent { col + added } else { col }
            } else {
                let removed = (-delta) as usize;
                if col <= indent {
                    col
                } else if col <= indent + removed {
                    indent
                } else {
                    col - removed
                }
            }
        };

        if idx == 0 {
            let col = start.saturating_sub(line.start);
            new_start = running_offset + map_col(col);
        }
        if idx + 1 == target.len() && !ended_at_next_line_start {
            let col = end.saturating_sub(line.start);
            new_end = running_offset + map_col(col);
        }
        running_offset += new_line.len() + 1;
        replaced_lines.push(new_line);
    }

    let replacement = replaced_lines.join("\n");
    if ended_at_next_line_start {
        new_end = replace_range.start + replacement.len() + 1;
    }
    (replace_range, replacement, new_start..new_end.max(new_start))
}

/// Toggles `//` line comments on the line(s) covered by `selected` in `text`.
pub fn toggle_json_comment(
    text: &str,
    selected: std::ops::Range<usize>,
) -> (std::ops::Range<usize>, String, std::ops::Range<usize>) {
    toggle_line_comment(text, selected, "//")
}

/// A JSON body indented as everywhere ([`crate::format::json`]), as the
/// editor's Format does it (F4.7). Comment lines go, as sending drops them; `{{…}}` templates stay
/// as written, in a string or in place of a value. `Err` says why the body
/// is no JSON.
pub fn format_json(body: &str) -> Result<String, String> {
    let text = strip_json_comments(body);
    // Each template stands in as something JSON takes — its own string
    // outside a string, plain text inside one — and is put back after.
    let token = |n: usize| format!("\u{E000}{n}\u{E001}");
    let mut templates: Vec<(&str, bool)> = Vec::new();
    let mut held = String::with_capacity(text.len());
    let (mut in_string, mut escaped) = (false, false);
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with("{{")
            && let Some(end) = text[at..].find("}}").map(|found| at + found + 2)
        {
            let stand_in = token(templates.len());
            if in_string {
                held.push_str(&stand_in);
            } else {
                held.push_str(&format!("\"{stand_in}\""));
            }
            templates.push((&text[at..end], in_string));
            at = end;
            continue;
        }
        let Some(ch) = text[at..].chars().next() else { break };
        match ch {
            '\\' if in_string => escaped = !escaped,
            '"' if !escaped => in_string = !in_string,
            _ => escaped = false,
        }
        if ch != '\\' {
            escaped = false;
        }
        held.push(ch);
        at += ch.len_utf8();
    }
    let value: serde_json::Value = serde_json::from_str(&held).map_err(|error| error.to_string())?;
    let mut pretty = crate::format::json(&value);
    for (n, (template, in_string)) in templates.into_iter().enumerate() {
        let stand_in = if in_string {
            token(n)
        } else {
            format!("\"{}\"", token(n))
        };
        pretty = pretty.replacen(&stand_in, template, 1);
    }
    Ok(pretty)
}

/// Why a JSON body would not parse, as serde words it, its line and column
/// those the editor shows: comment lines and `{{…}}` templates are taken as
/// what they become (nothing, a value). `None` for a body that parses, or
/// an empty one.
pub fn json_problem(body: &str) -> Option<String> {
    if body.trim().is_empty() {
        return None;
    }
    // Blanked rather than taken out, so the places stay where they were.
    let lines: Vec<&str> = body.split('\n').collect();
    let mut text: String = lines
        .iter()
        .enumerate()
        .map(|(i, &line)| {
            if line.trim_start().starts_with("//") {
                String::new()
            } else if has_commented_trailing_comma(&lines, i) {
                let trimmed = line.trim_end_matches([' ', '\t', '\r']);
                let prefix = trimmed.strip_suffix(',').unwrap_or(trimmed);
                format!("{prefix} {}", &line[trimmed.len()..])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut from = 0;
    while let Some(start) = text[from..].find("{{").map(|at| from + at) {
        let Some(end) = text[start..].find("}}").map(|at| start + at + 2) else {
            break;
        };
        let value = format!("0{}", " ".repeat(text[start..end].chars().count() - 1));
        text.replace_range(start..end, &value);
        from = start + value.len();
    }
    // Read, not kept: only whether it parses is asked.
    let single_err = match serde_json::from_str::<serde::de::IgnoredAny>(&text) {
        Ok(_) => return None,
        Err(error) => error,
    };
    let mut stream = serde_json::Deserializer::from_str(&text).into_iter::<serde::de::IgnoredAny>();
    let mut prev_end = 0usize;
    let mut count = 0usize;
    loop {
        if count > 0
            && let Some(ws_len) = text[prev_end..].find(|ch: char| !ch.is_ascii_whitespace())
            && !text[prev_end..prev_end + ws_len].contains('\n')
        {
            return Some(single_err.to_string());
        }
        match stream.next() {
            Some(Ok(_)) => {
                prev_end = stream.byte_offset();
                count += 1;
            }
            Some(Err(error)) => {
                return Some(if count == 0 {
                    single_err.to_string()
                } else {
                    error.to_string()
                });
            }
            None => break,
        }
    }
    (count == 0).then(|| single_err.to_string())
}

/// A10: why a JSON body does not conform to its `request_schema` (F11), by
/// the first 3 JSON pointer places. `None` when the body is blank, still has
/// `{{…}}` templates, does not parse as JSON, the schema is blank or
/// invalid, or the body conforms.
pub fn request_schema_problem(body: &str, schema: &str) -> Option<String> {
    static EMPTY: std::collections::BTreeMap<String, crate::schemas::SharedSchema> = std::collections::BTreeMap::new();
    request_schema_problem_with_schemas(body, schema, &EMPTY)
}

/// Validates a request `body` against `schema` while resolving `$ref` against `schemas`.
pub fn request_schema_problem_with_schemas(
    body: &str,
    schema: &str,
    schemas: &std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
) -> Option<String> {
    let body = body.trim();
    let schema = schema.trim();
    if body.is_empty() || schema.is_empty() || body.contains("{{") {
        return None;
    }
    let text = strip_json_comments(body);
    let doc: serde_json::Value = serde_json::from_str(&text).ok()?;
    let validator = crate::schema_cache::validator_with_schemas(schema, schemas).ok()?;
    let places: Vec<String> = validator
        .iter_errors(&doc)
        .take(3)
        .map(|error| {
            let at = error.instance_path().to_string();
            let at = if at.is_empty() { "/".to_string() } else { at };
            format!("{at}: {error}")
        })
        .collect();
    (!places.is_empty()).then(|| places.join("; "))
}

/// A gRPC call of `path` (`/package.Service/Method`) at the request's
/// address, its metadata, `body` the framed messages: an API's own call,
/// or the reflection one asking for its definitions.
pub fn grpc_call(
    request: &HttpRequest,
    cx: &Context<'_>,
    path: &str,
    body: Vec<u8>,
) -> Result<PreparedRequest, PrepareError> {
    check_environment(request, cx)?;
    let resolved_uri = rendered(&resolve_uri(&request.uri, cx.variables), cx)?;
    let address = grpc::address_url(&resolved_uri);
    let mut url = url::Url::parse(&address).map_err(|error| PrepareError::Url {
        uri: address.clone(),
        message: error.to_string(),
    })?;
    let base = url.path().trim_end_matches('/').to_string();
    url.set_path(&format!("{base}{path}"));
    let (mut headers, jwt_bearer) = sent_headers(request, cx)?;
    headers.set("Content-Type", "application/grpc");
    headers.set("TE", "trailers");
    let oauth = oauth_login(request, cx, &headers)?;
    let host_override = resolve_url_host_override(&url, cx)?;
    Ok(PreparedRequest {
        method: HttpMethod::Post,
        url: url.to_string(),
        headers: headers.0,
        body,
        timeouts: cx.timeouts.effective(),
        accept_invalid_certs: cx.accept_invalid_certs,
        http_version: HttpVersion::Http2,
        streams: false,
        proxy: cx.proxy.clone(),
        // gRPC servers ask for no Digest.
        digest: None,
        oauth,
        aws_sigv4: None,
        jwt_bearer,
        tls: Default::default(),
        host_override,
    })
}

/// F5.2–F5.4: everything the engine needs.
pub fn prepare(request: &HttpRequest, cx: &Context<'_>) -> Result<PreparedRequest, PrepareError> {
    let render = |text: &str| rendered(text, cx);

    if request.method == HttpMethod::Grpc {
        let grpc = GrpcBody::read(&request.body);
        let body = grpc
            .request(&render(&strip_json_comments(&grpc.message))?)
            .map_err(|message| PrepareError::Grpc { message })?;
        let mut call = grpc_call(request, cx, &grpc.path(), body)?;
        call.streams = grpc.server_streams();
        return Ok(call);
    }
    check_environment(request, cx)?;
    let socket = request.method == HttpMethod::WebSocket;
    let resolved_uri = resolve_path_uri(request, cx, render)?;
    // The URL, then the enabled query appended to what it already has.
    let uri = match socket {
        // E1: a WebSocket's address.
        true => crate::ws::address(&resolved_uri),
        false => with_scheme(&resolved_uri),
    };
    let mut url = url::Url::parse(&uri).map_err(|error| PrepareError::Url {
        uri: uri.clone(),
        message: error.to_string(),
    })?;
    // GraphQL over HTTP: a GET asks with parameters, a POST with a body.
    let graphql = (request.content_type == ContentType::GraphQl)
        .then(|| -> Result<GraphQlBody, PrepareError> {
            let stored = GraphQlBody::read(&request.body);
            Ok(GraphQlBody {
                query: render(&stored.query)?,
                variables: render(&strip_json_comments(&stored.variables))?,
                operation_name: stored.operation_name,
            })
        })
        .transpose()?;
    let mut jwt_bearer = apply_query_and_auth(request, cx, &mut url, graphql.as_ref(), &render)?;

    let (mut headers, jwt_header_signed) = sent_headers(request, cx)?;
    jwt_bearer |= jwt_header_signed;
    let body = assemble_body(request, cx, &mut headers, graphql.as_ref(), socket, &render)?;

    // C2: unless the request names its own Authorization (#3).
    let digest = match names_authorization(&headers) {
        true => None,
        false => cx.inherited.auth(&request.auth).digest_login(render)?,
    };
    let oauth = oauth_login(request, cx, &headers)?;
    // C4: AWS SigV4 signs as the final step once templates, URL, headers, and
    // body are finalized, unless the request names its own Authorization (#3).
    let aws_sigv4 = match names_authorization(&headers) {
        true => None,
        false => cx.inherited.auth(&request.auth).aws_sigv4_login(render)?,
    };
    if let Some(login) = &aws_sigv4 {
        for (name, value) in
            crate::aws_sigv4::sign(request.method.as_str(), &url, &headers.0, &body, login, cx.template.now)
        {
            headers.set(&name, &value);
        }
    }
    let host_override = resolve_url_host_override(&url, cx)?;
    Ok(PreparedRequest {
        method: request.method,
        url: url.to_string(),
        headers: headers.0,
        body,
        timeouts: cx.timeouts.effective(),
        accept_invalid_certs: cx.accept_invalid_certs,
        // A WebSocket upgrades an HTTP/1.1 connection.
        http_version: if socket { HttpVersion::Http1 } else { cx.http_version },
        proxy: cx.proxy.clone(),
        streams: false,
        digest,
        oauth,
        aws_sigv4,
        jwt_bearer,
        // By host, as each hop goes (the service's).
        tls: Default::default(),
        host_override,
    })
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
