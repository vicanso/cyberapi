//! Zero-body-decode summary reader for stored [`HttpResponse`] JSON documents.

use crate::model::HttpRequest;
use crate::response::{HttpResponse, HttpStats};
use crate::{CollectionId, ItemId, Timestamp};
use serde::Deserialize;
use serde::de::{self, Visitor};
use std::fmt;
use std::time::Duration;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SummaryMirror {
    id: String,
    api: ItemId,
    collection: CollectionId,
    request: HttpRequest,
    url: String,
    status: Option<u16>,
    headers: Vec<(String, String)>,
    #[serde(deserialize_with = "deserialize_base64_len")]
    body: u64,
    error: Option<String>,
    body_size: u64,
    #[serde(with = "crate::response::micros")]
    latency: Duration,
    stats: HttpStats,
    created_at: Timestamp,
    body_omitted: Option<u64>,
    truncated: bool,
    notice: Option<String>,
}

fn decoded_base64_len(text: &str) -> Result<u64, &'static str> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return Ok(0);
    }
    if !bytes.len().is_multiple_of(4) {
        return Err("invalid base64 length");
    }
    let pad = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let data_len = bytes.len() - pad;
    if !bytes[..data_len]
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    {
        return Err("invalid base64 character");
    }
    Ok(((bytes.len() / 4) * 3 - pad) as u64)
}

fn deserialize_base64_len<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: de::Deserializer<'de>,
{
    struct Base64LenVisitor;

    impl<'de> Visitor<'de> for Base64LenVisitor {
        type Value = u64;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a base64-encoded byte string")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<u64, E> {
            decoded_base64_len(v).map_err(de::Error::custom)
        }
    }

    deserializer.deserialize_str(Base64LenVisitor)
}

pub(crate) fn from_json(doc: &str) -> Result<HttpResponse, serde_json::Error> {
    let mirror: SummaryMirror = serde_json::from_str(doc)?;
    let body_omitted = mirror.body_omitted.or((mirror.body > 0).then_some(mirror.body));
    Ok(HttpResponse {
        id: mirror.id,
        api: mirror.api,
        collection: mirror.collection,
        request: mirror.request,
        url: mirror.url,
        status: mirror.status,
        headers: mirror.headers,
        body: Vec::new(),
        error: mirror.error,
        body_size: mirror.body_size,
        latency: mirror.latency,
        stats: mirror.stats,
        created_at: mirror.created_at,
        body_omitted,
        body_file: None,
        body_file_size: None,
        truncated: mirror.truncated,
        notice: mirror.notice,
        stream: None,
        sent: None,
        script_logs: Vec::new(),
        script_tests: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HttpMethod, HttpRequest};
    use crate::response::{SentRequest, StreamInfo};
    use crate::script::{ScriptLogEntry, ScriptLogLevel, ScriptScope, ScriptTestResult};
    use pretty_assertions::assert_eq;

    #[test]
    fn summary_from_json_matches_full_deserialize_then_summary() {
        for payload in [b"".as_slice(), b"a", b"ab", b"abc", br#"{"ok":true,"items":[1,2,3]}"#] {
            let full = HttpResponse {
                id: "01JABCDEFGHJKMNPQRSTVWXYZ0".into(),
                api: ItemId::new("01JABCDEFGHJKMNPQRSTVWXYZ1"),
                collection: CollectionId::new("01JABCDEFGHJKMNPQRSTVWXYZ2"),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "https://api.example.com/v1/orders".into(),
                    body: "{\"a\":1}".into(),
                    ..Default::default()
                },
                url: "https://api.example.com/v1/orders".into(),
                status: Some(201),
                headers: vec![("content-type".into(), "application/json".into())],
                body: payload.to_vec(),
                error: None,
                body_size: payload.len() as u64,
                latency: Duration::from_micros(42_500),
                created_at: Timestamp::from_unix(1_700_000_123),
                body_omitted: None,
                truncated: false,
                notice: Some("note".into()),
                stream: Some(StreamInfo::default()),
                sent: Some(SentRequest {
                    method: "POST".into(),
                    url: "https://api.example.com/v1/orders".into(),
                    ..Default::default()
                }),
                script_logs: vec![ScriptLogEntry {
                    level: ScriptLogLevel::Log,
                    scope: ScriptScope::Project,
                    message: "hello".into(),
                    elapsed_ms: 5,
                }],
                script_tests: vec![ScriptTestResult {
                    name: "ok".into(),
                    scope: ScriptScope::Project,
                    passed: true,
                    error: None,
                }],
                ..Default::default()
            };
            let json = serde_json::to_string(&full).expect("serialize");
            assert_eq!(from_json(&json).expect("summary_from_json"), full.summary());
        }
    }
}
