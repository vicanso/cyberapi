//! Core request-shape primitives shared by full domain rules and the lean
//! script-worker build (`--no-default-features`).

use serde::{Deserialize, Serialize};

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

    /// Only these show a Body tab and send a body (F4.5); GET (#110) and
    /// DELETE (#62) too, though when empty they send no body or Content-Type.
    pub fn has_body(&self) -> bool {
        matches!(self, Self::Get | Self::Post | Self::Put | Self::Patch | Self::Delete)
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

/// Lifecycle status of an API endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApiStatus {
    #[default]
    None,
    Developing,
    Released,
    Deprecated,
}

impl ApiStatus {
    pub const ALL: [Self; 4] = [Self::None, Self::Developing, Self::Released, Self::Deprecated];

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Developing => "developing",
            Self::Released => "released",
            Self::Deprecated => "deprecated",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "developing" => Some(Self::Developing),
            "released" => Some(Self::Released),
            "deprecated" => Some(Self::Deprecated),
            _ => None,
        }
    }

    pub fn parse_lenient(text: &str) -> Self {
        Self::parse(text).unwrap_or_default()
    }
}

/// Normalizes custom API tags: trims whitespace, strips an optional leading `#`,
/// drops empty entries, and deduplicates case-sensitively while preserving order.
pub fn normalize_tags(tags: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in tags {
        let trimmed = raw.trim();
        let cleaned = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
        if cleaned.is_empty() || out.iter().any(|existing| existing == cleaned) {
            continue;
        }
        out.push(cleaned.to_owned());
    }
    out
}
