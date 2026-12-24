//! RFC 8628 Device Authorization Grant response and token-poll parsers plus
//! browser-safe URL scheme validation (`http`/`https` only).

use super::{Token, format_oauth_error, parse_token_answer, parse_u64_value, read_token, said};
use serde::Deserialize;
use serde_json::Value;

/// RFC 8628 §3.2 default device polling interval in seconds.
const DEFAULT_DEVICE_INTERVAL_SECS: u64 = 5;
/// Fallback device code expiration when omitted by the server.
const DEFAULT_DEVICE_EXPIRES_IN_SECS: u64 = 600;

/// RFC 8628 §3.2 response from `device_authorization_url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}

/// Outcome of one RFC 8628 §3.5 device token poll response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicePoll {
    Token(Token),
    Pending,
    SlowDown,
    Expired,
    Denied,
    Failed(String),
}

#[derive(Deserialize)]
struct DeviceAuthAnswer {
    device_code: Option<String>,
    user_code: Option<String>,
    #[serde(alias = "verification_url")]
    verification_uri: Option<String>,
    verification_uri_complete: Option<String>,
    expires_in: Option<Value>,
    interval: Option<Value>,
    error: Option<String>,
    error_description: Option<String>,
}

/// Returns `true` only when `raw` parses as an `http` or `https` URL.
pub fn is_http_url(raw: &str) -> bool {
    url::Url::parse(raw.trim()).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

fn validate_device_uri(raw: &str, field: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if !is_http_url(trimmed) {
        return Err(format!(
            "OAuth 2.0: device authorization {field} must be an http or https address"
        ));
    }
    Ok(trimmed.to_string())
}

/// Parses an RFC 8628 §3.2 device authorization response and ensures
/// verification URLs use only `http` or `https`.
pub fn read_device_authorization(status: u16, body: &[u8]) -> Result<DeviceCodeResponse, String> {
    let ok = (200..300).contains(&status);
    let answer = serde_json::from_slice::<DeviceAuthAnswer>(body).ok();
    match answer {
        Some(DeviceAuthAnswer {
            error: Some(error),
            error_description,
            ..
        }) if !error.is_empty() => Err(format_oauth_error(status, &error, error_description.as_deref())),
        Some(ans) if ok => {
            let device_code = ans.device_code.unwrap_or_default();
            let user_code = ans.user_code.unwrap_or_default();
            let verification_uri = ans.verification_uri.unwrap_or_default();
            if device_code.is_empty() || user_code.is_empty() || verification_uri.is_empty() {
                return Err(format!("{status}, missing device authorization fields: {}", said(body)));
            }
            let verification_uri = validate_device_uri(&verification_uri, "verification_uri")?;
            let verification_uri_complete = match ans
                .verification_uri_complete
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                Some(uri) => Some(validate_device_uri(&uri, "verification_uri_complete")?),
                None => None,
            };
            Ok(DeviceCodeResponse {
                device_code,
                user_code,
                verification_uri,
                verification_uri_complete,
                expires_in: ans
                    .expires_in
                    .as_ref()
                    .and_then(parse_u64_value)
                    .filter(|&v| v > 0)
                    .unwrap_or(DEFAULT_DEVICE_EXPIRES_IN_SECS),
                interval: ans
                    .interval
                    .as_ref()
                    .and_then(parse_u64_value)
                    .filter(|&v| v > 0)
                    .unwrap_or(DEFAULT_DEVICE_INTERVAL_SECS),
            })
        }
        _ => Err(format!("{status}: {}", said(body))),
    }
}

/// Parses an RFC 8628 §3.5 device token poll response (`authorization_pending`,
/// `slow_down`, `expired_token`, `access_denied`, or a token / error).
pub fn read_device_poll(status: u16, body: &[u8]) -> DevicePoll {
    if let Some(answer) = parse_token_answer(body)
        && let Some(error) = answer.error.as_deref().filter(|e| !e.is_empty())
    {
        return match error {
            "authorization_pending" => DevicePoll::Pending,
            "slow_down" => DevicePoll::SlowDown,
            "expired_token" => DevicePoll::Expired,
            "access_denied" => DevicePoll::Denied,
            _ => DevicePoll::Failed(format_oauth_error(status, error, answer.error_description.as_deref())),
        };
    }
    match read_token(status, body) {
        Ok(token) => DevicePoll::Token(token),
        Err(why) => DevicePoll::Failed(why),
    }
}
