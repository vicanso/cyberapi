//! How a request signs in (#66, `docs/batch4-design.md` §4): inherited,
//! none, Basic, a bearer token, an API key in a header or the query,
//! Digest (C2), or an OAuth 2.0 token (C4).
//! Its values are templates, rendered as the request's others are.
//!
//! What the old app and the versions before #66 kept — a list whose first
//! enabled entry was Basic's user and password — reads as `Basic`; nothing
//! writes it any more.

use crate::aws_sigv4::{AwsSigV4, AwsSigV4Login};
use crate::digest::DigestLogin;
use crate::jwt_bearer::{JwtBearer, JwtBearerLogin};
use crate::model::KvParam;
use crate::oauth::{OAuth2, OAuthLogin};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// How a request signs in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Auth {
    /// The folder's, or the project's above it. Until those can have one,
    /// none.
    #[default]
    Inherit,
    /// None, whatever is above.
    None,
    Basic {
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
    },
    Bearer {
        #[serde(default)]
        token: String,
    },
    /// R6: a JSON Web Token (`crate::jwt_bearer`), signed right before sending.
    #[serde(rename = "jwtBearer")]
    JwtBearer(Box<JwtBearer>),
    /// C2: a user and a password, answering the server's challenge
    /// (`crate::digest`).
    Digest {
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
    },
    /// A key under a name of the API's choosing.
    ApiKey {
        #[serde(default)]
        name: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        place: KeyPlace,
    },
    /// C4: a token the service asks the token endpoint for
    /// (`crate::oauth`), sent as a bearer token.
    /// Boxed: it is several times the size of the others.
    #[serde(rename = "oauth2")]
    OAuth2(Box<OAuth2>),
    /// C4: AWS Signature Version 4 (`crate::aws_sigv4`), signed as the final
    /// step of request preparation once templates and body are finalized.
    #[serde(rename = "awsSigV4")]
    AwsSigV4(Box<AwsSigV4>),
}

impl From<OAuth2> for Auth {
    fn from(oauth: OAuth2) -> Self {
        Self::OAuth2(Box::new(oauth))
    }
}

impl From<AwsSigV4> for Auth {
    fn from(aws: AwsSigV4) -> Self {
        Self::AwsSigV4(Box::new(aws))
    }
}

impl From<JwtBearer> for Auth {
    fn from(jwt: JwtBearer) -> Self {
        Self::JwtBearer(Box::new(jwt))
    }
}

/// Where an API key goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyPlace {
    #[default]
    Header,
    Query,
}

/// What signing in adds to a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signed {
    Header { name: String, value: String },
    Query { name: String, value: String },
}

impl Auth {
    /// The kinds, in the order the editor offers them.
    pub const KINDS: [AuthKind; 9] = [
        AuthKind::Inherit,
        AuthKind::None,
        AuthKind::Basic,
        AuthKind::Bearer,
        AuthKind::JwtBearer,
        AuthKind::ApiKey,
        AuthKind::Digest,
        AuthKind::OAuth2,
        AuthKind::AwsSigV4,
    ];

    pub fn is_inherit(&self) -> bool {
        *self == Self::Inherit
    }

    pub fn kind(&self) -> AuthKind {
        match self {
            Self::Inherit => AuthKind::Inherit,
            Self::None => AuthKind::None,
            Self::Basic { .. } => AuthKind::Basic,
            Self::Bearer { .. } => AuthKind::Bearer,
            Self::JwtBearer(_) => AuthKind::JwtBearer,
            Self::ApiKey { .. } => AuthKind::ApiKey,
            Self::Digest { .. } => AuthKind::Digest,
            Self::OAuth2(_) => AuthKind::OAuth2,
            Self::AwsSigV4(_) => AuthKind::AwsSigV4,
        }
    }

    /// Whether it signs in itself, rather than inheriting or not at all.
    pub fn signs(&self) -> bool {
        matches!(
            self,
            Self::Basic { .. }
                | Self::Bearer { .. }
                | Self::JwtBearer(_)
                | Self::ApiKey { .. }
                | Self::Digest { .. }
                | Self::OAuth2(_)
                | Self::AwsSigV4(_)
        )
    }

    /// #85: whether its credentials are filled in, so the editor's Auth tab
    /// counts it.
    pub fn has_credentials(&self) -> bool {
        match self {
            Self::Inherit | Self::None => false,
            Self::Basic { username, password } | Self::Digest { username, password } => {
                !username.trim().is_empty() || !password.trim().is_empty()
            }
            Self::Bearer { token } => !token.trim().is_empty(),
            Self::JwtBearer(jwt) => jwt.has_credentials(),
            Self::ApiKey { name, value, .. } => !name.trim().is_empty() && !value.trim().is_empty(),
            Self::OAuth2(oauth) => {
                !oauth.token_url.trim().is_empty()
                    || !oauth.authorization_url.trim().is_empty()
                    || !oauth.device_authorization_url.trim().is_empty()
                    || !oauth.client_id.trim().is_empty()
            }
            Self::AwsSigV4(aws) => aws.has_credentials(),
        }
    }

    /// Returns a copy safe to write to directory exports or third-party collections:
    /// literal `private_key_jwt` private keys are stripped while template references
    /// (`{{...}}`) remain intact.
    pub fn mask_private_key_for_export(&self) -> Self {
        match self {
            Self::OAuth2(oauth)
                if !oauth.client_private_key.is_empty() && !crate::mcp::names_a_template(&oauth.client_private_key) =>
            {
                let mut cloned = oauth.as_ref().clone();
                cloned.client_private_key.clear();
                Self::OAuth2(Box::new(cloned))
            }
            other => other.clone(),
        }
    }

    /// What the old list said: its first enabled entry, Basic's user and
    /// password; none, nothing of the request's own.
    pub fn from_legacy(list: &[KvParam]) -> Self {
        match list.iter().find(|kv| kv.enabled) {
            Some(kv) => Self::Basic {
                username: kv.key.clone(),
                password: kv.value.clone(),
            },
            None => Self::Inherit,
        }
    }

    /// The texts that are templates: Basic's and Digest's user and
    /// password, the token, the key's value, OAuth's (`OAuth2::templates`),
    /// JWT Bearer's (`JwtBearer::templates`), AWS SigV4's (`AwsSigV4::templates`).
    pub fn templates(&self) -> Vec<&str> {
        match self {
            Self::Basic { username, password } | Self::Digest { username, password } => vec![username, password],
            Self::Bearer { token } => vec![token],
            Self::JwtBearer(jwt) => jwt.templates(),
            Self::ApiKey { value, .. } => vec![value],
            Self::OAuth2(oauth) => oauth.templates(),
            Self::AwsSigV4(aws) => aws.templates(),
            Self::Inherit | Self::None => Vec::new(),
        }
    }

    /// The name of the header it sends, if it sends one — Digest's goes
    /// once the server asks for it, OAuth's once there is a token, JWT Bearer's
    /// and AWS SigV4's right before sending. A call with no query (`query` false)
    /// sends its key or JWT as a header too.
    pub fn header_name(&self, query: bool) -> Option<&str> {
        match self {
            Self::Basic { .. } | Self::Bearer { .. } | Self::Digest { .. } | Self::OAuth2(_) | Self::AwsSigV4(_) => {
                Some("Authorization")
            }
            Self::JwtBearer(jwt) if jwt.place == KeyPlace::Header || !query => Some("Authorization"),
            Self::ApiKey { name, place, .. } if *place == KeyPlace::Header || !query => {
                Some(name.trim()).filter(|name| !name.is_empty())
            }
            _ => None,
        }
    }

    /// The entry of the request's own that goes in its place, the request's
    /// winning (#3): an enabled header of the name it sends, or a query
    /// parameter of its key's. `Some((true, name))` for a header.
    pub fn shadowed(&self, headers: &[KvParam], query_list: &[KvParam], query: bool) -> Option<(bool, String)> {
        let on =
            |list: &[KvParam], same: &dyn Fn(&str) -> bool| list.iter().any(|kv| kv.enabled && same(kv.key.trim()));
        if let Some(name) = self.header_name(query) {
            return on(headers, &|key| key.eq_ignore_ascii_case(name)).then(|| (true, name.to_string()));
        }
        match self {
            Self::ApiKey { name, .. } if query && !name.trim().is_empty() => {
                let name = name.trim();
                on(query_list, &|key| key == name).then(|| (false, name.to_string()))
            }
            Self::JwtBearer(jwt) if query => {
                let name = jwt.effective_query_param();
                on(query_list, &|key| key == name).then(|| (false, name.to_string()))
            }
            _ => None,
        }
    }

    /// What it adds to a request, its templates rendered by `render`: a
    /// header, a query parameter, or nothing (inheriting, none, a key with
    /// no name, Digest until the server asks, OAuth/JWT/SigV4 until signed).
    /// A call with no query takes its key as a header.
    pub fn sign<E>(&self, query: bool, render: impl Fn(&str) -> Result<String, E>) -> Result<Option<Signed>, E> {
        Ok(match self {
            Self::Inherit
            | Self::None
            | Self::Digest { .. }
            | Self::OAuth2(_)
            | Self::JwtBearer(_)
            | Self::AwsSigV4(_) => None,
            Self::Basic { username, password } => {
                let pair = format!("{}:{}", render(username)?, render(password)?);
                Some(Signed::Header {
                    name: "Authorization".into(),
                    value: format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(pair)),
                })
            }
            Self::Bearer { token } => Some(Signed::Header {
                name: "Authorization".into(),
                value: format!("Bearer {}", render(token)?),
            }),
            Self::ApiKey { name, value, place } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Ok(None);
                }
                let value = render(value)?;
                if *place == KeyPlace::Query && query {
                    Some(Signed::Query { name, value })
                } else {
                    Some(Signed::Header { name, value })
                }
            }
        })
    }
}

impl Auth {
    /// C2: Digest's user and password, rendered by `render`.
    pub fn digest_login<E>(&self, render: impl Fn(&str) -> Result<String, E>) -> Result<Option<DigestLogin>, E> {
        Ok(match self {
            Self::Digest { username, password } => Some(DigestLogin {
                username: render(username)?,
                password: render(password)?,
            }),
            _ => None,
        })
    }

    /// C4: what OAuth's token is asked with, rendered by `render`.
    pub fn oauth_login<E>(&self, render: impl Fn(&str) -> Result<String, E>) -> Result<Option<OAuthLogin>, E> {
        Ok(match self {
            Self::OAuth2(oauth) => Some(oauth.login(render)?),
            _ => None,
        })
    }

    /// C4: AWS SigV4 credentials, rendered by `render`.
    pub fn aws_sigv4_login<E>(&self, render: impl Fn(&str) -> Result<String, E>) -> Result<Option<AwsSigV4Login>, E> {
        Ok(match self {
            Self::AwsSigV4(aws) => Some(aws.login(render)?),
            _ => None,
        })
    }

    /// R6: JWT Bearer parameters, rendered by `render`.
    pub fn jwt_bearer_login<E>(&self, render: impl Fn(&str) -> Result<String, E>) -> Result<Option<JwtBearerLogin>, E> {
        Ok(match self {
            Self::JwtBearer(jwt) => Some(jwt.login(render)?),
            _ => None,
        })
    }
}

/// An [`Auth`]'s kind, without its values: what the editor's list picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthKind {
    Inherit,
    None,
    Basic,
    Bearer,
    JwtBearer,
    ApiKey,
    Digest,
    OAuth2,
    AwsSigV4,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::convert::Infallible;

    fn kv(key: &str, value: &str, enabled: bool) -> KvParam {
        KvParam {
            key: key.into(),
            value: value.into(),
            enabled,
            ..Default::default()
        }
    }

    fn signed(auth: &Auth, query: bool) -> Option<Signed> {
        auth.sign(query, |text| Ok::<_, Infallible>(text.replace("{{T}}", "rendered")))
            .expect("rendered")
    }

    #[test]
    fn the_old_list_reads_as_basic() {
        assert_eq!(
            Auth::from_legacy(&[kv("off", "x", false), kv("me", "secret", true), kv("b", "c", true)]),
            Auth::Basic {
                username: "me".into(),
                password: "secret".into()
            }
        );
        assert_eq!(Auth::from_legacy(&[kv("off", "x", false)]), Auth::Inherit);
        assert_eq!(Auth::from_legacy(&[]), Auth::Inherit);
    }

    #[test]
    fn each_kind_signs_as_it_says() {
        let basic = Auth::Basic {
            username: "me".into(),
            password: "{{T}}".into(),
        };
        assert_eq!(
            signed(&basic, true),
            Some(Signed::Header {
                name: "Authorization".into(),
                value: format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode("me:rendered")
                ),
            })
        );
        let bearer = Auth::Bearer { token: "{{T}}".into() };
        assert_eq!(
            signed(&bearer, true),
            Some(Signed::Header {
                name: "Authorization".into(),
                value: "Bearer rendered".into()
            })
        );
        let key = |place| Auth::ApiKey {
            name: " X-Api-Key ".into(),
            value: "{{T}}".into(),
            place,
        };
        assert_eq!(
            signed(&key(KeyPlace::Query), true),
            Some(Signed::Query {
                name: "X-Api-Key".into(),
                value: "rendered".into()
            })
        );
        assert_eq!(
            signed(&key(KeyPlace::Query), false),
            Some(Signed::Header {
                name: "X-Api-Key".into(),
                value: "rendered".into()
            }),
            "a call with no query takes it as a header"
        );
        assert_eq!(key(KeyPlace::Query).header_name(true), None);
        assert_eq!(key(KeyPlace::Query).header_name(false), Some("X-Api-Key"));
        assert_eq!(bearer.header_name(true), Some("Authorization"));
        let nameless = Auth::ApiKey {
            name: " ".into(),
            value: "v".into(),
            place: KeyPlace::Header,
        };
        assert_eq!(signed(&nameless, true), None);
        assert_eq!(nameless.header_name(true), None);
        assert_eq!(signed(&Auth::Inherit, true), None);
        assert_eq!(signed(&Auth::None, true), None);

        // #85: empty credentials do not count for the Auth tab badge.
        assert!(!Auth::Inherit.has_credentials());
        assert!(!Auth::None.has_credentials());
        assert!(
            !Auth::Basic {
                username: String::new(),
                password: String::new()
            }
            .has_credentials()
        );
        assert!(basic.has_credentials());
        assert!(!Auth::Bearer { token: " ".into() }.has_credentials());
        assert!(bearer.has_credentials());
        assert!(!nameless.has_credentials());
        assert!(key(KeyPlace::Header).has_credentials());
    }

    #[test]
    fn the_requests_own_entry_of_the_same_name_is_told() {
        let bearer = Auth::Bearer { token: "t".into() };
        let headers = [kv("authorization", "Bearer mine", true), kv("X-Key", "k", false)];
        assert_eq!(
            bearer.shadowed(&headers, &[], true),
            Some((true, "Authorization".into()))
        );
        assert_eq!(bearer.shadowed(&headers[1..], &[], true), None, "not one turned off");
        let key = Auth::ApiKey {
            name: "X-Key".into(),
            value: "v".into(),
            place: KeyPlace::Query,
        };
        let query = [kv("X-Key", "mine", true)];
        assert_eq!(key.shadowed(&[], &query, true), Some((false, "X-Key".into())));
        assert_eq!(
            key.shadowed(&[], &[kv("x-key", "v", true)], true),
            None,
            "a query is exact"
        );
        // A gRPC call: the key is metadata, and only headers stand in.
        assert_eq!(key.shadowed(&[], &query, false), None);
        assert_eq!(
            key.shadowed(&[kv("x-key", "m", true)], &query, false),
            Some((true, "X-Key".into()))
        );
        assert_eq!(Auth::Inherit.shadowed(&headers, &query, true), None);
    }

    #[test]
    fn it_is_kept_by_its_kind() {
        let auth = Auth::ApiKey {
            name: "key".into(),
            value: "v".into(),
            place: KeyPlace::Query,
        };
        let json = serde_json::to_string(&auth).expect("JSON");
        assert_eq!(json, r#"{"kind":"apiKey","name":"key","value":"v","place":"query"}"#);
        assert_eq!(serde_json::from_str::<Auth>(&json).expect("read"), auth);
        assert_eq!(
            serde_json::from_str::<Auth>(r#"{"kind":"bearer"}"#).expect("read"),
            Auth::Bearer { token: String::new() }
        );
        let oauth = Auth::from(crate::oauth::OAuth2 {
            token_url: "https://id.test/token".into(),
            ..Default::default()
        });
        let json = serde_json::to_string(&oauth).expect("JSON");
        assert!(
            json.starts_with(r#"{"kind":"oauth2","grant":"clientCredentials","tokenUrl":"#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<Auth>(&json).expect("read"), oauth);
        assert_eq!(
            serde_json::from_str::<Auth>(r#"{"kind":"oauth2"}"#).expect("read"),
            Auth::OAuth2(Default::default())
        );
    }

    #[test]
    fn oauth_signs_once_there_is_a_token() {
        let oauth = Auth::from(crate::oauth::OAuth2 {
            token_url: "{{T}}/token".into(),
            ..Default::default()
        });
        assert_eq!(signed(&oauth, true), None);
        assert_eq!(oauth.header_name(false), Some("Authorization"));
        let login = oauth
            .oauth_login(|text| Ok::<_, Infallible>(text.replace("{{T}}", "https://id")))
            .expect("rendered")
            .expect("a login");
        assert_eq!(login.token_url, "https://id/token");
        assert_eq!(
            Auth::None.oauth_login(|text| Ok::<_, Infallible>(text.into())),
            Ok(None)
        );
    }
}
