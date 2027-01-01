//! Body, header, and URL assembly helpers for [`crate::send`]: resolving
//! environment prefixes and path parameters, layering defaults/globals/inherited/auth/own
//! headers, building multipart/binary/GraphQL payloads, and formatting the
//! [`SentRequest`] record.

use crate::auth::Signed;
use crate::graphql::GraphQlBody;
use crate::inherit::Inherited;
use crate::model::{
    ContentType, HttpMethod, HttpRequest, KvParam, Variable, VariableCategory, path_param_names, replace_path_params,
    split_env_prefix,
};
use crate::prefs::HttpVersion;
use crate::response::{HeaderSource, SENT_BODY_LIMIT, SentHeader, SentRequest};
use crate::send::{Context, PrepareError, PreparedRequest};
use crate::send_lite::{encode_uri_component, form_fields, strip_json_comments};
use crate::template::{self, TemplateError};

/// The `Accept-Encoding` a request goes with when it names none: every
/// coding the engine reads.
pub const ACCEPT_ENCODING: &str = "gzip, deflate, br, zstd";

/// F9b: a file a page picked. `webfile://<id>/<filename>`. The id is not a
/// filesystem path; the bytes stay in that page, and a synced request does
/// not carry them.
pub const PAGE_FILE: &str = "webfile://";

pub(crate) fn enabled(variables: &[Variable], category: VariableCategory) -> impl Iterator<Item = &Variable> {
    variables
        .iter()
        .filter(move |variable| variable.enabled && variable.category == category)
}

/// The project's global headers that are sent: enabled, with a name and a
/// value (#50). A row left without one is unfinished, not a header to put
/// on every request; a request's own header may be empty on purpose.
pub(crate) fn global_headers(variables: &[Variable]) -> impl Iterator<Item = &Variable> {
    enabled(variables, VariableCategory::GlobalRequestHeader)
        .filter(|variable| !variable.name.trim().is_empty() && !variable.value.trim().is_empty())
}

/// The names of the global headers a request goes with.
pub fn global_header_names(variables: &[Variable]) -> Vec<String> {
    global_headers(variables)
        .map(|variable| variable.name.trim().to_string())
        .collect()
}

/// #58: what went out — `prepared`, the last hop's, with the headers the
/// engine adds as it does (`Host` over HTTP/1.1, `Accept-Encoding`,
/// `Content-Length`), each said where it came from. `globals` are the
/// project's global headers' names; `jar` says the cookies are the jar's;
/// `version` is the HTTP version it went over, empty when it never did.
pub fn sent_request(
    prepared: &PreparedRequest,
    request: &HttpRequest,
    inherited: &Inherited,
    globals: &[String],
    jar: bool,
    version: &str,
) -> SentRequest {
    let named = |list: &[KvParam], name: &str| {
        list.iter()
            .any(|kv| kv.enabled && kv.key.trim().eq_ignore_ascii_case(name))
    };
    let from = |name: &str| {
        if name.eq_ignore_ascii_case("cookie") && jar {
            HeaderSource::Cookie
        } else if named(&request.headers, name) {
            HeaderSource::Request
        } else if inherited
            .auth(&request.auth)
            .header_name(takes_query(request))
            .is_some_and(|signed| signed.eq_ignore_ascii_case(name))
            || (matches!(inherited.auth(&request.auth), crate::auth::Auth::AwsSigV4(_))
                && (name.eq_ignore_ascii_case("x-amz-security-token")
                    || name.eq_ignore_ascii_case("x-amz-date")
                    || name.eq_ignore_ascii_case("x-amz-content-sha256")))
        {
            HeaderSource::Auth
        } else if inherited
            .sent_headers()
            .any(|kv| kv.key.trim().eq_ignore_ascii_case(name))
        {
            HeaderSource::Folder
        } else if globals.iter().any(|global| global.eq_ignore_ascii_case(name)) {
            HeaderSource::Global
        } else if name.eq_ignore_ascii_case("content-type") {
            HeaderSource::Body
        } else {
            HeaderSource::Default
        }
    };
    let header = |name: &str, value: &str, from: HeaderSource| SentHeader {
        name: name.to_string(),
        value: value.to_string(),
        from,
    };
    let mut headers = Vec::new();
    let h2 = version == "HTTP/2" || (version.is_empty() && prepared.http_version == HttpVersion::Http2);
    if !h2
        && prepared.header("host").is_none()
        && let Ok(url) = url::Url::parse(&prepared.url)
    {
        let host = url.host_str().unwrap_or_default();
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        headers.push(header("Host", &authority, HeaderSource::Default));
    }
    if prepared.header("accept-encoding").is_none() {
        headers.push(header("Accept-Encoding", ACCEPT_ENCODING, HeaderSource::Default));
    }
    headers.extend(
        prepared
            .headers
            .iter()
            .map(|(name, value)| header(name, value, from(name))),
    );
    if !prepared.body.is_empty() && prepared.header("content-length").is_none() {
        let length = prepared.body.len().to_string();
        headers.push(header("Content-Length", &length, HeaderSource::Default));
    }
    let start = &prepared.body[..prepared.body.len().min(SENT_BODY_LIMIT)];
    let body = match std::str::from_utf8(start) {
        Ok(text) => Some(text.to_string()),
        // Cut inside a character: the text before it.
        Err(error) if error.error_len().is_none() => {
            Some(String::from_utf8_lossy(&start[..error.valid_up_to()]).into_owned())
        }
        Err(_) => None,
    };
    SentRequest {
        method: prepared.method.as_str().to_string(),
        url: prepared.url.clone(),
        headers,
        body,
        body_size: prepared.body.len() as u64,
        host_override: prepared.host_override.map(|ip| ip.to_string()),
    }
}

/// F5.2: the URI with its environment variable's value in place of
/// `{{NAME}}` — the first enabled variable of that name; left as written when
/// there is none.
pub fn resolve_uri(uri: &str, variables: &[Variable]) -> String {
    let uri = uri.trim();
    match split_env_prefix(uri) {
        (Some(name), rest) => match enabled(variables, VariableCategory::Environment).find(|v| v.name == name) {
            Some(variable) => format!("{}{rest}", variable.value),
            None => uri.to_string(),
        },
        (None, _) => uri.to_string(),
    }
}

pub(crate) fn raw_path_param<'a>(
    request: &'a HttpRequest,
    variables: &'a [Variable],
    inherited: &'a Inherited,
    custom: &'a [(String, String)],
    name: &str,
) -> Option<&'a str> {
    if let Some(v) = variables
        .iter()
        .find(|v| v.id.as_str().is_empty() && v.enabled && v.name == name && !v.value.is_empty())
    {
        return Some(v.value.as_str());
    }
    if let Some((_, val)) = custom.iter().rfind(|(key, val)| key == name && !val.is_empty()) {
        return Some(val.as_str());
    }
    if let Some(kv) = request.variables.iter().find(|kv| {
        kv.enabled
            && kv.key.trim() == name
            && !kv.value.is_empty()
            && !crate::inherit::is_self_reference(name, &kv.value)
    }) {
        return Some(kv.value.as_str());
    }
    if let Some(kv) = inherited.variables.iter().rev().find(|kv| {
        kv.enabled
            && kv.key.trim() == name
            && !kv.value.is_empty()
            && !crate::inherit::is_self_reference(name, &kv.value)
    }) {
        return Some(kv.value.as_str());
    }
    variables
        .iter()
        .find(|v| {
            v.enabled
                && matches!(v.category, VariableCategory::Custom | VariableCategory::Environment)
                && v.name == name
                && !v.value.is_empty()
        })
        .map(|v| v.value.as_str())
}

/// F12: resolves the environment prefix, substitutes any `:param` or
/// `{param}` path placeholders (percent-encoded per segment), and evaluates
/// `{{...}}` template expressions directly in the URL.
pub(crate) fn resolve_path_uri(
    request: &HttpRequest,
    cx: &Context<'_>,
    render: impl Fn(&str) -> Result<String, PrepareError>,
) -> Result<String, PrepareError> {
    let base = resolve_uri(&request.uri, cx.variables);
    let names = path_param_names(&request.uri);
    let with_paths = if names.is_empty() {
        base
    } else {
        let mut rendered_values: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for name in names {
            if let Some(raw) = raw_path_param(request, cx.variables, cx.inherited, &cx.template.custom, &name) {
                let val = render(raw)?;
                if !val.is_empty() {
                    rendered_values.insert(name, encode_uri_component(&val));
                }
            }
        }
        replace_path_params(&base, |name| rendered_values.get(name).cloned())
    };
    render(&with_paths)
}

/// F5.2: the request with the environment variable resolved and the
/// project's enabled global headers added after its own.
pub fn fill_values(request: &HttpRequest, variables: &[Variable]) -> HttpRequest {
    let mut filled = request.clone();
    filled.uri = resolve_uri(&request.uri, variables);
    filled.headers.extend(global_headers(variables).map(|variable| KvParam {
        key: variable.name.trim().to_string(),
        value: variable.value.clone(),
        enabled: true,
        ..Default::default()
    }));
    filled
}

/// Whether the request's body is empty: blank text, or no field on.
pub fn body_is_blank(request: &HttpRequest) -> bool {
    if request.content_type.is_key_value() {
        form_fields(&request.body).iter().all(|kv| !kv.enabled)
    } else {
        request.body.trim().is_empty()
    }
}

/// A body the request keeps but does not send: one its method has no Body
/// tab for, as a cURL command's `-X OPTIONS -d …` (#62).
pub fn unsent_body(request: &HttpRequest) -> bool {
    !request.has_body_tab() && !body_is_blank(request)
}

/// Where a URI without a scheme goes: plain HTTP, as a browser's address bar
/// would. The old app refused it.
pub(crate) fn with_scheme(uri: &str) -> String {
    if uri.contains("://") {
        uri.to_string()
    } else {
        format!("http://{uri}")
    }
}

pub(crate) fn rendered(text: &str, cx: &Context<'_>) -> Result<String, PrepareError> {
    template::render(text, cx.template, cx.files).map_err(|source| PrepareError::Template { source })
}

/// #50: a URI that starts with an environment variable no enabled one is
/// named as.
pub(crate) fn check_environment(request: &HttpRequest, cx: &Context<'_>) -> Result<(), PrepareError> {
    match split_env_prefix(request.uri.trim()) {
        (Some(name), _)
            if !enabled(cx.variables, VariableCategory::Environment).any(|variable| variable.name == name) =>
        {
            Err(PrepareError::Environment {
                name: name.to_string(),
                within: cx.environment.map(str::to_string),
            })
        }
        _ => Ok(()),
    }
}

/// Whether a request has a query: a gRPC call has none, and takes an API
/// key as metadata.
pub(crate) fn takes_query(request: &HttpRequest) -> bool {
    request.method != HttpMethod::Grpc
}

/// The headers every request sends, each replacing a same-named one
/// before it (#3): the User-Agent, the project's global headers, its
/// folders' (the outermost's first), its auth (#66), the request's own.
/// Also returns whether JWT Bearer signed the `Authorization` header.
pub(crate) fn sent_headers(request: &HttpRequest, cx: &Context<'_>) -> Result<(Headers, bool), PrepareError> {
    let mut headers = Headers::default();
    headers.set("User-Agent", cx.user_agent);
    for variable in global_headers(cx.variables) {
        headers.set(variable.name.trim(), &rendered(&variable.value, cx)?);
    }
    for kv in cx.inherited.sent_headers() {
        headers.set(kv.key.trim(), &rendered(&kv.value, cx)?);
    }
    let auth = cx.inherited.auth(&request.auth);
    if let Some(Signed::Header { name, value }) = auth.sign(takes_query(request), |text| rendered(text, cx))? {
        headers.set(&name, &value);
    }
    let request_has_auth_header = request
        .headers
        .iter()
        .any(|kv| kv.enabled && kv.key.trim().eq_ignore_ascii_case("authorization"));
    let mut jwt_signed = false;
    if !request_has_auth_header
        && let crate::auth::Auth::JwtBearer(jwt) = auth
        && (jwt.place == crate::auth::KeyPlace::Header || !takes_query(request))
    {
        let login = jwt.login(|text| rendered(text, cx))?;
        let token = crate::jwt_bearer::sign(&login).map_err(|message| PrepareError::Jwt { message })?;
        headers.set("Authorization", &crate::jwt_bearer::header_value(&login.prefix, &token));
        jwt_signed = true;
    }
    for kv in request
        .headers
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
    {
        headers.set(kv.key.trim(), &rendered(&kv.value, cx)?);
    }
    Ok((headers, jwt_signed))
}

pub(crate) fn apply_query_and_auth(
    request: &HttpRequest,
    cx: &Context<'_>,
    url: &mut url::Url,
    graphql: Option<&GraphQlBody>,
    render: &dyn Fn(&str) -> Result<String, PrepareError>,
) -> Result<bool, PrepareError> {
    for kv in request.query.iter().filter(|kv| kv.enabled) {
        url.query_pairs_mut().append_pair(&kv.key, &render(&kv.value)?);
    }
    // An API key in the query (#66), unless the request names it itself.
    if let Some(Signed::Query { name, value }) = cx.inherited.auth(&request.auth).sign(true, render)?
        && !url.query_pairs().any(|(key, _)| key == name)
    {
        url.query_pairs_mut().append_pair(&name, &value);
    }
    let mut jwt_bearer = false;
    if let crate::auth::Auth::JwtBearer(jwt) = cx.inherited.auth(&request.auth)
        && jwt.place == crate::auth::KeyPlace::Query
    {
        let login = jwt.login(render)?;
        let param = login.effective_query_param().to_string();
        if !url.query_pairs().any(|(key, _)| key == param) {
            let token = crate::jwt_bearer::sign(&login).map_err(|message| PrepareError::Jwt { message })?;
            url.query_pairs_mut().append_pair(&param, &token);
            jwt_bearer = true;
        }
    }
    if let Some(graphql) = graphql.filter(|_| request.sends_graphql_in_query()) {
        for (key, value) in graphql
            .query_params()
            .map_err(|message| PrepareError::GraphQlVariables { message })?
        {
            url.query_pairs_mut().append_pair(&key, &value);
        }
    }
    Ok(jwt_bearer)
}

pub(crate) fn assemble_body(
    request: &HttpRequest,
    cx: &Context<'_>,
    headers: &mut Headers,
    graphql: Option<&GraphQlBody>,
    socket: bool,
    render: &dyn Fn(&str) -> Result<String, PrepareError>,
) -> Result<Vec<u8>, PrepareError> {
    // F5.3: only GET, POST, PUT, PATCH and DELETE carry a body and its type
    // (GraphQL on GET sends query parameters instead); a request with an
    // empty body sends no automatic Content-Type (#62, #83, #110).
    let mut body = Vec::new();
    if request.method.has_body() && !request.sends_graphql_in_query() && !body_is_blank(request) {
        let content_type = match request.content_type {
            ContentType::Form => {
                let mut pairs = Vec::new();
                for kv in form_fields(&request.body).iter().filter(|kv| kv.enabled) {
                    pairs.push(format!(
                        "{}={}",
                        encode_uri_component(&kv.key),
                        encode_uri_component(&render(&kv.value)?)
                    ));
                }
                body = pairs.join("&").into_bytes();
                request.content_type.as_str().to_string()
            }
            ContentType::Multipart => {
                body = multipart(&request.body, cx, render)?;
                format!("multipart/form-data; boundary={}", cx.boundary)
            }
            ContentType::Binary => {
                let (bytes, mime) = binary_body(&request.body, cx, render)?;
                body = bytes;
                mime
            }
            ContentType::GraphQl => {
                // A subscription is answered as an event stream by the
                // servers that answer it over HTTP (graphql-sse asks for it).
                if graphql.is_some_and(GraphQlBody::is_subscription) {
                    headers.set_default("Accept", crate::sse::CONTENT_TYPE);
                }
                let payload = graphql
                    .map(GraphQlBody::payload)
                    .transpose()
                    .map_err(|message| PrepareError::GraphQlVariables { message })?;
                body = payload
                    .map(|payload| payload.to_string())
                    .unwrap_or_default()
                    .into_bytes();
                ContentType::Json.as_str().to_string()
            }
            _ => {
                body = render(&strip_json_comments(&request.body))?.into_bytes();
                request.content_type.as_str().to_string()
            }
        };
        if !body.is_empty() || request.content_type == ContentType::Binary {
            // A Content-Type the request names itself stays.
            headers.set_default("Content-Type", &content_type);
        }
    }
    // E1: a WebSocket's body is the message it sends next, not the
    // handshake's.
    if socket {
        body = render(&strip_json_comments(&request.body))?.into_bytes();
    }
    Ok(body)
}

pub(crate) fn names_authorization(headers: &Headers) -> bool {
    headers
        .0
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
}

/// C4: what OAuth's token is asked with, unless the request names its own
/// Authorization (#3).
pub(crate) fn oauth_login(
    request: &HttpRequest,
    cx: &Context<'_>,
    headers: &Headers,
) -> Result<Option<crate::oauth::OAuthLogin>, PrepareError> {
    match names_authorization(headers) {
        true => Ok(None),
        false => cx.inherited.auth(&request.auth).oauth_login(|text| rendered(text, cx)),
    }
}

/// The value a page stores for a picked file. `name` is the file's own
/// name, with no directory.
pub fn page_file_marker(id: &str, name: &str) -> String {
    format!("{PAGE_FILE}{id}/{name}")
}

/// `(id, filename)` when `value` is a file a page picked.
pub fn page_file(value: &str) -> Option<(&str, &str)> {
    let rest = value.trim().strip_prefix(PAGE_FILE)?;
    let (id, name) = rest.split_once('/')?;
    (!id.is_empty() && !name.is_empty()).then_some((id, name))
}

/// A multipart field that sends a file: a desktop path, or a page's pick.
pub fn is_file_value(value: &str) -> bool {
    value.trim().starts_with("file://") || page_file(value).is_some()
}

/// R1: the display file name of a `ContentType::Binary` body (`file://` path
/// or `webfile://<id>/<name>` marker); `None` when no file is picked.
pub fn binary_file_name(body: &str) -> Option<&str> {
    if let Some((_, name)) = page_file(body) {
        return Some(name);
    }
    let trimmed = body.trim();
    let path = trimmed.strip_prefix("file://").unwrap_or(trimmed).trim();
    path.rsplit(['/', '\\']).next().filter(|name| !name.is_empty())
}

/// R1: the user-visible path (on desktop) or filename (for an in-page file)
/// of a `ContentType::Binary` body, without internal `file://` or `webfile://`
/// markers; `None` when empty or unpicked (`"file://"`).
pub fn binary_display_path(body: &str) -> Option<&str> {
    if let Some((_, name)) = page_file(body) {
        return Some(name);
    }
    let trimmed = body.trim();
    let path = trimmed.strip_prefix("file://").unwrap_or(trimmed).trim();
    (!path.is_empty()).then_some(path)
}

/// R1: default `Content-Type` guessed from the filename of a `ContentType::Binary`
/// body, falling back to `application/octet-stream`.
pub fn guessed_binary_content_type(body: &str) -> String {
    binary_file_name(body)
        .map(|name| mime_guess::from_path(name).first_or_octet_stream().to_string())
        .unwrap_or_else(|| ContentType::Binary.as_str().to_string())
}

/// R1: reads a `ContentType::Binary` body file (`webfile://` or `file://`)
/// and guesses its default MIME type from the file name.
pub(crate) fn binary_body(
    raw: &str,
    cx: &Context<'_>,
    render: &dyn Fn(&str) -> Result<String, PrepareError>,
) -> Result<(Vec<u8>, String), PrepareError> {
    if let Some((id, name)) = page_file(raw) {
        let bytes = cx
            .files
            .read(&format!("{PAGE_FILE}{id}"), None)
            .map_err(|message| PrepareError::Template {
                source: TemplateError::ReadFile {
                    file: name.to_string(),
                    message,
                },
            })?;
        let mime = mime_guess::from_path(name).first_or_octet_stream().to_string();
        return Ok((bytes, mime));
    }
    let trimmed = raw.trim();
    let raw_path = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    let rendered = render(raw_path)?;
    let path = match rendered.trim() {
        "" => cx.template.answers.file.as_deref().unwrap_or_default(),
        other => other,
    };
    let bytes = cx.files.read(path, None).map_err(|message| PrepareError::Template {
        source: TemplateError::ReadFile {
            file: path.to_string(),
            message,
        },
    })?;
    let mime = mime_guess::from_path(path).first_or_octet_stream().to_string();
    Ok((bytes, mime))
}

/// F5.3: enabled fields with a name; a `file://` value is the file's bytes,
/// sent under its file name (the old app sent the whole local path). A
/// page's pick (`webfile://`) is the bytes that page is holding.
pub(crate) fn multipart(
    body: &str,
    cx: &Context<'_>,
    render: &dyn Fn(&str) -> Result<String, PrepareError>,
) -> Result<Vec<u8>, PrepareError> {
    let quote = |text: &str| text.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A");
    let mut out = Vec::new();
    for kv in form_fields(body).iter().filter(|kv| kv.enabled && !kv.key.is_empty()) {
        out.extend_from_slice(format!("--{}\r\n", cx.boundary).as_bytes());
        if let Some((id, name)) = page_file(&kv.value) {
            let bytes = cx
                .files
                .read(&format!("{PAGE_FILE}{id}"), None)
                .map_err(|message| PrepareError::Template {
                    source: TemplateError::ReadFile {
                        file: name.to_string(),
                        message,
                    },
                })?;
            let mime = mime_guess::from_path(name).first_or_octet_stream();
            out.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n",
                    quote(&kv.key),
                    quote(name)
                )
                .as_bytes(),
            );
            out.extend_from_slice(&bytes);
        } else if let Some(path) = kv.value.strip_prefix("file://") {
            let rendered = render(path)?;
            let path = match rendered.trim() {
                "" => cx.template.answers.file.as_deref().unwrap_or_default(),
                other => other,
            };
            let bytes = cx.files.read(path, None).map_err(|message| PrepareError::Template {
                source: TemplateError::ReadFile {
                    file: path.to_string(),
                    message,
                },
            })?;
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            out.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n",
                    quote(&kv.key),
                    quote(name)
                )
                .as_bytes(),
            );
            out.extend_from_slice(&bytes);
        } else {
            out.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{}\"\r\n\r\n", quote(&kv.key)).as_bytes(),
            );
            out.extend_from_slice(render(&kv.value)?.as_bytes());
        }
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{}--\r\n", cx.boundary).as_bytes());
    Ok(out)
}

/// Headers by name, ignoring case; a later value replaces an earlier one in
/// its place.
#[derive(Default)]
pub(crate) struct Headers(pub(crate) Vec<(String, String)>);

impl Headers {
    pub(crate) fn set(&mut self, name: &str, value: &str) {
        match self.0.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
            Some(found) => *found = (name.to_string(), value.to_string()),
            None => self.0.push((name.to_string(), value.to_string())),
        }
    }

    pub(crate) fn set_default(&mut self, name: &str, value: &str) {
        if !self.0.iter().any(|(key, _)| key.eq_ignore_ascii_case(name)) {
            self.0.push((name.to_string(), value.to_string()));
        }
    }
}
