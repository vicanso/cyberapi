//! C4 / R6: OAuth 2.0 grants (`client_credentials`, `password`,
//! `authorization_code` + PKCE, `implicit`, and `device_code` per RFC 8628)
//! and client authentication (`Basic` header, form body, and `private_key_jwt`
//! per RFC 7523 §2.2).
//!
//! Pure domain rules only (`cyberapi-core`): request builders take `(now, jti)`
//! from callers so L0 stays free of clocks and OS I/O.

mod device;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_jwt_device;

pub use device::*;

use crate::jwt_bearer::{self, JwtAlgorithm, JwtBearerLogin};
use crate::model::HttpMethod;
use crate::send::PreparedRequest;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Digest as _;
use std::collections::{BTreeMap, HashMap};

/// RFC 8628 §3.4 grant type for polling the token endpoint.
pub const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// RFC 7523 §2.2 client assertion type for `private_key_jwt`.
pub const JWT_CLIENT_ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";
/// RFC 7523 short client assertion lifetime in seconds.
const CLIENT_ASSERTION_TTL_SECS: i64 = 300;

/// How a token is had.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Grant {
    /// The client's own: its id and secret.
    #[default]
    ClientCredentials,
    /// A user's: their name and password, with the client's.
    Password,
    /// A user's, in their browser: the authorization code, with PKCE.
    /// The desktop opens the browser and listens on `127.0.0.1`; a page
    /// cannot. Data model 14.
    AuthorizationCode,
    /// R6: a user's, in their browser: the implicit flow (`response_type=token`),
    /// returning `access_token` in the `#fragment`. Data model 26.
    Implicit,
    /// R6: RFC 8628 Device Authorization Grant using outbound HTTP requests
    /// and polling; works on both desktop and web. Data model 32.
    DeviceCode,
}

impl Grant {
    /// Whether this grant opens the system browser and receives a loopback redirect.
    pub fn uses_browser(self) -> bool {
        matches!(self, Self::AuthorizationCode | Self::Implicit)
    }
}

/// Where and how the client authenticates to the authorization/token endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClientAuth {
    /// A Basic `Authorization` header (`client_secret_basic`).
    #[default]
    Header,
    /// The form's `client_id` and `client_secret` (`client_secret_post`).
    Body,
    /// RFC 7523 §2.2 signed JWT assertion (`private_key_jwt`). Data model 32.
    PrivateKeyJwt,
}

fn default_client_assertion_alg() -> JwtAlgorithm {
    JwtAlgorithm::RS256
}

fn is_default_client_assertion_alg(alg: &JwtAlgorithm) -> bool {
    *alg == JwtAlgorithm::RS256
}

/// What an API, folder or project signs in with: templates, rendered as
/// the request's others are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OAuth2 {
    pub grant: Grant,
    pub token_url: String,
    /// The authorization endpoint, for [`Grant::AuthorizationCode`] / [`Grant::Implicit`].
    #[serde(skip_serializing_if = "String::is_empty")]
    pub authorization_url: String,
    /// RFC 8628 §3.1 device authorization endpoint, for [`Grant::DeviceCode`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_authorization_url: String,
    /// The loopback port the desktop listens on for the callback. `0` binds
    /// any free port (RFC 8252). Not a template.
    #[serde(default, skip_serializing_if = "port_is_zero")]
    pub redirect_port: u16,
    pub client_id: String,
    pub client_secret: String,
    /// Asymmetric JWS algorithm for [`ClientAuth::PrivateKeyJwt`].
    #[serde(
        default = "default_client_assertion_alg",
        skip_serializing_if = "is_default_client_assertion_alg"
    )]
    pub client_assertion_alg: JwtAlgorithm,
    /// PEM private key for [`ClientAuth::PrivateKeyJwt`] (template-capable).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_private_key: String,
    /// Optional JWT `kid` header parameter for [`ClientAuth::PrivateKeyJwt`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_key_id: String,
    /// The password grant's.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Space-separated; none asked for when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub scope: String,
    /// The API the token is for, where the server asks (Auth0's
    /// `audience`, RFC 8707's `resource`); none sent when empty.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub audience: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resource: String,
    pub client_auth: ClientAuth,
}

impl Default for OAuth2 {
    fn default() -> Self {
        Self {
            grant: Grant::default(),
            token_url: String::new(),
            authorization_url: String::new(),
            device_authorization_url: String::new(),
            redirect_port: 0,
            client_id: String::new(),
            client_secret: String::new(),
            client_assertion_alg: default_client_assertion_alg(),
            client_private_key: String::new(),
            client_key_id: String::new(),
            username: String::new(),
            password: String::new(),
            scope: String::new(),
            audience: String::new(),
            resource: String::new(),
            client_auth: ClientAuth::default(),
        }
    }
}

fn port_is_zero(port: &u16) -> bool {
    *port == 0
}

impl OAuth2 {
    /// Returns a copy safe for directory/third-party exports: strips raw
    /// `client_private_key` values while preserving `{{...}}` template references.
    pub fn mask_private_key_for_export(&self) -> Self {
        if !self.client_private_key.is_empty() && !crate::mcp::names_a_template(&self.client_private_key) {
            let mut masked = self.clone();
            masked.client_private_key.clear();
            masked
        } else {
            self.clone()
        }
    }

    /// The texts that are templates: all active fields for the chosen grant/client auth.
    pub fn templates(&self) -> Vec<&str> {
        let mut texts = vec![&*self.client_id, &self.scope, &self.audience, &self.resource];
        if self.grant != Grant::Implicit {
            texts.push(self.token_url.as_str());
            if self.client_auth == ClientAuth::PrivateKeyJwt {
                texts.extend([self.client_private_key.as_str(), self.client_key_id.as_str()]);
            } else {
                texts.push(self.client_secret.as_str());
            }
        }
        if self.grant == Grant::Password {
            texts.extend([self.username.as_str(), &self.password]);
        }
        if self.grant.uses_browser() {
            texts.push(self.authorization_url.as_str());
        }
        if self.grant == Grant::DeviceCode {
            texts.push(self.device_authorization_url.as_str());
        }
        texts
    }

    /// Rendered by `render`. Active fields only for the chosen grant and client auth.
    pub fn login<E>(&self, render: impl Fn(&str) -> Result<String, E>) -> Result<OAuthLogin, E> {
        let password = self.grant == Grant::Password;
        let browser = self.grant.uses_browser();
        let implicit = self.grant == Grant::Implicit;
        let device = self.grant == Grant::DeviceCode;
        let private_key_jwt = !implicit && self.client_auth == ClientAuth::PrivateKeyJwt;
        let only = |flag: bool, text: &str| if flag { render(text) } else { Ok(String::new()) };
        Ok(OAuthLogin {
            grant: self.grant,
            token_url: only(!implicit, self.token_url.trim())?,
            authorization_url: only(browser, self.authorization_url.trim())?,
            device_authorization_url: only(device, self.device_authorization_url.trim())?,
            redirect_port: if browser { self.redirect_port } else { 0 },
            client_id: render(&self.client_id)?,
            client_secret: only(!implicit && !private_key_jwt, &self.client_secret)?,
            client_assertion_alg: self.client_assertion_alg,
            client_private_key: only(private_key_jwt, &self.client_private_key)?,
            client_key_id: only(private_key_jwt, self.client_key_id.trim())?,
            username: only(password, &self.username)?,
            password: only(password, &self.password)?,
            scope: render(self.scope.trim())?,
            audience: render(self.audience.trim())?,
            resource: render(self.resource.trim())?,
            client_auth: self.client_auth,
        })
    }
}

/// An [`OAuth2`] rendered: what a token is asked with, and what tells one
/// token from another.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OAuthLogin {
    pub grant: Grant,
    pub token_url: String,
    /// Rendered. Empty unless browser grant (`AuthorizationCode` or `Implicit`).
    pub authorization_url: String,
    /// Rendered. Empty unless [`Grant::DeviceCode`].
    pub device_authorization_url: String,
    /// The port the reader set. `0` asks the desktop to bind any free one.
    pub redirect_port: u16,
    pub client_id: String,
    pub client_secret: String,
    pub client_assertion_alg: JwtAlgorithm,
    pub client_private_key: String,
    pub client_key_id: String,
    pub username: String,
    pub password: String,
    pub scope: String,
    pub audience: String,
    pub resource: String,
    pub client_auth: ClientAuth,
}

impl Default for OAuthLogin {
    fn default() -> Self {
        Self {
            grant: Grant::default(),
            token_url: String::new(),
            authorization_url: String::new(),
            device_authorization_url: String::new(),
            redirect_port: 0,
            client_id: String::new(),
            client_secret: String::new(),
            client_assertion_alg: default_client_assertion_alg(),
            client_private_key: String::new(),
            client_key_id: String::new(),
            username: String::new(),
            password: String::new(),
            scope: String::new(),
            audience: String::new(),
            resource: String::new(),
            client_auth: ClientAuth::default(),
        }
    }
}

/// The `Authorization` value of a token.
pub fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

impl OAuthLogin {
    /// What its token is kept under: a SHA-256 of every active field, preserving
    /// legacy key hashes whenever neither `DeviceCode` nor `PrivateKeyJwt` is used.
    pub fn key(&self) -> String {
        let grant = match self.grant {
            Grant::ClientCredentials => "client_credentials",
            Grant::Password => "password",
            Grant::AuthorizationCode => "authorization_code",
            Grant::Implicit => "implicit",
            Grant::DeviceCode => "device_code",
        };
        let client_auth = match self.client_auth {
            ClientAuth::Header => "header",
            ClientAuth::Body => "body",
            ClientAuth::PrivateKeyJwt => "private_key_jwt",
        };
        let port = self.redirect_port.to_string();
        let mut fields = vec![
            grant,
            &self.token_url,
            &self.client_id,
            &self.client_secret,
            &self.username,
            &self.password,
            &self.scope,
            &self.audience,
            &self.resource,
            client_auth,
        ];
        if self.grant.uses_browser() {
            fields.push(&self.authorization_url);
            fields.push(&port);
        }
        if self.grant == Grant::DeviceCode {
            fields.push(&self.device_authorization_url);
        }
        if self.client_auth == ClientAuth::PrivateKeyJwt {
            fields.push(self.client_assertion_alg.as_str());
            fields.push(&self.client_private_key);
            fields.push(&self.client_key_id);
        }
        let mut hash = sha2::Sha256::new();
        for field in fields {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field.as_bytes());
        }
        hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Generates an RFC 7523 §2.2 `private_key_jwt` client assertion for `aud`.
    pub fn client_assertion(&self, aud: &str, now: i64, jti: &str) -> Result<String, String> {
        if self.client_assertion_alg.is_symmetric() {
            return Err("OAuth 2.0: private_key_jwt requires an asymmetric algorithm (RS/PS/ES/EdDSA)".into());
        }
        if self.client_private_key.trim().is_empty() {
            return Err("OAuth 2.0: private_key_jwt requires a PEM private key".into());
        }
        if self.client_id.trim().is_empty() {
            return Err("OAuth 2.0: private_key_jwt requires a client ID".into());
        }
        let aud = aud.trim();
        if aud.is_empty() {
            return Err("OAuth 2.0: private_key_jwt requires an audience URL".into());
        }
        let mut header_map = Map::new();
        header_map.insert("typ".into(), Value::String("JWT".into()));
        let kid = self.client_key_id.trim();
        if !kid.is_empty() {
            header_map.insert("kid".into(), Value::String(kid.to_string()));
        }
        let mut payload_map = Map::new();
        payload_map.insert("iss".into(), Value::String(self.client_id.clone()));
        payload_map.insert("sub".into(), Value::String(self.client_id.clone()));
        payload_map.insert("aud".into(), Value::String(aud.to_string()));
        payload_map.insert("jti".into(), Value::String(jti.to_string()));
        payload_map.insert("iat".into(), Value::Number(now.into()));
        payload_map.insert("exp".into(), Value::Number((now + CLIENT_ASSERTION_TTL_SECS).into()));
        let login = JwtBearerLogin {
            algorithm: self.client_assertion_alg,
            secret: self.client_private_key.clone(),
            secret_base64: false,
            payload: serde_json::to_string(&Value::Object(payload_map)).map_err(|e| e.to_string())?,
            header: serde_json::to_string(&Value::Object(header_map)).map_err(|e| e.to_string())?,
            ..Default::default()
        };
        jwt_bearer::sign(&login)
    }

    /// Form body and optional Basic header for a token or refresh request (non-JWT auth).
    pub fn token_form(&self, refresh: Option<&str>) -> (String, Option<String>) {
        self.build_token_form(refresh, None)
            .unwrap_or_else(|_| (String::new(), None))
    }

    /// Form body and optional Basic header for a token or refresh request, signing
    /// `private_key_jwt` assertions when configured.
    pub fn token_form_with(
        &self,
        refresh: Option<&str>,
        now: i64,
        jti: &str,
    ) -> Result<(String, Option<String>), String> {
        self.build_token_form(refresh, Some((self.token_url.trim(), now, jti)))
    }

    fn build_token_form(
        &self,
        refresh: Option<&str>,
        jwt: Option<(&str, i64, &str)>,
    ) -> Result<(String, Option<String>), String> {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        match (refresh, self.grant) {
            (Some(refresh), _) => {
                form.append_pair("grant_type", "refresh_token");
                form.append_pair("refresh_token", refresh);
            }
            (None, Grant::ClientCredentials) => {
                form.append_pair("grant_type", "client_credentials");
            }
            (None, Grant::Password) => {
                form.append_pair("grant_type", "password");
                form.append_pair("username", &self.username);
                form.append_pair("password", &self.password);
            }
            (None, Grant::AuthorizationCode) => {
                form.append_pair("grant_type", "authorization_code");
            }
            (None, Grant::Implicit) => {
                form.append_pair("grant_type", "implicit");
            }
            (None, Grant::DeviceCode) => {
                form.append_pair("grant_type", DEVICE_GRANT_TYPE);
            }
        }
        self.append_common_params(&mut form, true);
        let authorization = self.client_into_with(&mut form, jwt)?;
        Ok((form.finish(), authorization))
    }

    /// Form body and optional Basic header for an authorization code exchange (non-JWT auth).
    pub fn code_form(&self, code: &str, redirect_uri: &str, verifier: &str) -> (String, Option<String>) {
        self.build_code_form(code, redirect_uri, verifier, None)
            .unwrap_or_else(|_| (String::new(), None))
    }

    /// Form body and optional Basic header for exchanging an authorization `code`.
    pub fn code_form_with(
        &self,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
        now: i64,
        jti: &str,
    ) -> Result<(String, Option<String>), String> {
        self.build_code_form(code, redirect_uri, verifier, Some((self.token_url.trim(), now, jti)))
    }

    fn build_code_form(
        &self,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
        jwt: Option<(&str, i64, &str)>,
    ) -> Result<(String, Option<String>), String> {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code");
        form.append_pair("code", code);
        form.append_pair("redirect_uri", redirect_uri);
        form.append_pair("code_verifier", verifier);
        self.append_common_params(&mut form, false);
        let authorization = self.client_into_with(&mut form, jwt)?;
        Ok((form.finish(), authorization))
    }

    /// RFC 8628 §3.1 form body for POST `device_authorization_url`.
    pub fn device_authorization_form_with(&self, now: i64, jti: &str) -> Result<(String, Option<String>), String> {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        self.append_common_params(&mut form, true);
        let aud = if self.token_url.trim().is_empty() {
            self.device_authorization_url.trim()
        } else {
            self.token_url.trim()
        };
        let authorization = self.client_into_with(&mut form, Some((aud, now, jti)))?;
        Ok((form.finish(), authorization))
    }

    /// RFC 8628 §3.4 form body for polling `token_url` with `device_code`.
    pub fn device_token_form_with(
        &self,
        device_code: &str,
        now: i64,
        jti: &str,
    ) -> Result<(String, Option<String>), String> {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", DEVICE_GRANT_TYPE);
        form.append_pair("device_code", device_code);
        self.append_common_params(&mut form, false);
        let authorization = self.client_into_with(&mut form, Some((self.token_url.trim(), now, jti)))?;
        Ok((form.finish(), authorization))
    }

    fn append_common_params(&self, form: &mut url::form_urlencoded::Serializer<String>, include_scope: bool) {
        if include_scope && !self.scope.is_empty() {
            form.append_pair("scope", &self.scope);
        }
        if !self.audience.is_empty() {
            form.append_pair("audience", &self.audience);
        }
        if !self.resource.is_empty() {
            form.append_pair("resource", &self.resource);
        }
    }

    fn client_into_with(
        &self,
        form: &mut url::form_urlencoded::Serializer<String>,
        jwt: Option<(&str, i64, &str)>,
    ) -> Result<Option<String>, String> {
        if self.client_auth == ClientAuth::PrivateKeyJwt {
            let (aud, now, jti) =
                jwt.ok_or_else(|| "OAuth 2.0: private_key_jwt signing requires timestamp and jti".to_string())?;
            let assertion = self.client_assertion(aud, now, jti)?;
            if !self.client_id.is_empty() {
                form.append_pair("client_id", &self.client_id);
            }
            form.append_pair("client_assertion_type", JWT_CLIENT_ASSERTION_TYPE);
            form.append_pair("client_assertion", &assertion);
            return Ok(None);
        }
        let basic = self.client_auth == ClientAuth::Header && !self.client_secret.is_empty();
        if !basic && !self.client_id.is_empty() {
            form.append_pair("client_id", &self.client_id);
            if !self.client_secret.is_empty() {
                form.append_pair("client_secret", &self.client_secret);
            }
        }
        let encoded = |text: &str| url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>();
        Ok(basic.then(|| {
            let pair = format!("{}:{}", encoded(&self.client_id), encoded(&self.client_secret));
            format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(pair))
        }))
    }

    /// Token request using `Header`/`Body` auth (non-JWT callers/tests).
    pub fn token_request(&self, api: &PreparedRequest, refresh: Option<&str>) -> PreparedRequest {
        let (body, authorization) = self.token_form(refresh);
        self.posted_to(&self.token_url, api, body, authorization)
    }

    /// Token request supporting all client auth modes including `PrivateKeyJwt`.
    pub fn token_request_with(
        &self,
        api: &PreparedRequest,
        refresh: Option<&str>,
        now: i64,
        jti: &str,
    ) -> Result<PreparedRequest, String> {
        let (body, authorization) = self.token_form_with(refresh, now, jti)?;
        Ok(self.posted_to(&self.token_url, api, body, authorization))
    }

    /// Code exchange request supporting all client auth modes including `PrivateKeyJwt`.
    pub fn code_request_with(
        &self,
        api: &PreparedRequest,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
        now: i64,
        jti: &str,
    ) -> Result<PreparedRequest, String> {
        let (body, authorization) = self.code_form_with(code, redirect_uri, verifier, now, jti)?;
        Ok(self.posted_to(&self.token_url, api, body, authorization))
    }

    /// Device authorization POST request (RFC 8628 §3.1).
    pub fn device_authorization_request_with(
        &self,
        api: &PreparedRequest,
        now: i64,
        jti: &str,
    ) -> Result<PreparedRequest, String> {
        let (body, authorization) = self.device_authorization_form_with(now, jti)?;
        Ok(self.posted_to(&self.device_authorization_url, api, body, authorization))
    }

    /// Device token poll POST request (RFC 8628 §3.4).
    pub fn device_token_request_with(
        &self,
        api: &PreparedRequest,
        device_code: &str,
        now: i64,
        jti: &str,
    ) -> Result<PreparedRequest, String> {
        let (body, authorization) = self.device_token_form_with(device_code, now, jti)?;
        Ok(self.posted_to(&self.token_url, api, body, authorization))
    }

    fn posted_to(
        &self,
        url: &str,
        api: &PreparedRequest,
        body: String,
        authorization: Option<String>,
    ) -> PreparedRequest {
        let mut headers = Vec::new();
        if let Some(agent) = api.header("user-agent") {
            headers.push(("User-Agent".to_string(), agent.to_string()));
        }
        headers.push(("Accept".into(), "application/json".into()));
        headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
        if let Some(authorization) = authorization {
            headers.push(("Authorization".into(), authorization));
        }
        PreparedRequest {
            method: HttpMethod::Post,
            url: url.to_string(),
            headers,
            body: body.into_bytes(),
            timeouts: api.timeouts,
            accept_invalid_certs: api.accept_invalid_certs,
            http_version: api.http_version,
            proxy: api.proxy.clone(),
            ..Default::default()
        }
    }
}

/// `http://127.0.0.1:{port}/callback` (RFC 8252).
pub fn redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/callback")
}

/// The port of a loopback callback URI, or `0` when it is not one.
pub fn redirect_port_of(uri: &str) -> u16 {
    let Ok(url) = url::Url::parse(uri.trim()) else {
        return 0;
    };
    let host = url.host_str().unwrap_or("");
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
        return 0;
    }
    url.port().unwrap_or(0)
}

/// PKCE's `code_verifier`: base64url without padding of `entropy` (RFC 7636).
pub fn code_verifier(entropy: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(entropy)
}

/// PKCE's S256 `code_challenge`.
pub fn code_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
}

/// The browser's authorization URL for `AuthorizationCode` and `Implicit`.
pub fn authorize_url(login: &OAuthLogin, redirect_uri: &str, state: &str, challenge: &str) -> Result<String, String> {
    let mut url = url::Url::parse(login.authorization_url.trim()).map_err(|error| {
        format!(
            "OAuth 2.0: the authorization URL {} is not one: {error}",
            login.authorization_url
        )
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "OAuth 2.0: the authorization URL {} is no http or https address",
            login.authorization_url
        ));
    }
    {
        let mut query = url.query_pairs_mut();
        let response_type = match login.grant {
            Grant::Implicit => "token",
            _ => "code",
        };
        query.append_pair("response_type", response_type);
        query.append_pair("client_id", &login.client_id);
        query.append_pair("redirect_uri", redirect_uri);
        query.append_pair("state", state);
        if login.grant != Grant::Implicit {
            query.append_pair("code_challenge", challenge);
            query.append_pair("code_challenge_method", "S256");
        }
        if !login.scope.is_empty() {
            query.append_pair("scope", &login.scope);
        }
        if !login.audience.is_empty() {
            query.append_pair("audience", &login.audience);
        }
        if !login.resource.is_empty() {
            query.append_pair("resource", &login.resource);
        }
    }
    Ok(url.to_string())
}

/// R6: parses the URL `#fragment` from an OAuth 2.0 Implicit callback and verifies `state`.
pub fn read_implicit_fragment(fragment: &str, expected_state: &str) -> Result<Token, String> {
    let raw = fragment.trim().trim_start_matches('#');
    let pairs: HashMap<String, String> = url::form_urlencoded::parse(raw.as_bytes()).into_owned().collect();
    if let Some(error) = pairs.get("error").filter(|e| !e.is_empty()) {
        return Err(match pairs.get("error_description").filter(|d| !d.is_empty()) {
            Some(description) => format!("OAuth 2.0: {error}: {description}"),
            None => format!("OAuth 2.0: {error}"),
        });
    }
    match pairs.get("state") {
        Some(got) if got == expected_state => {}
        _ => return Err("OAuth 2.0: the callback's state did not match".into()),
    }
    let Some(access_token) = pairs.get("access_token").filter(|t| !t.is_empty()) else {
        return Err("OAuth 2.0: the callback had no access_token".into());
    };
    let expires_in = pairs.get("expires_in").and_then(|raw| raw.trim().parse::<u64>().ok());
    Ok(Token {
        access_token: access_token.clone(),
        expires_in,
        refresh_token: None,
    })
}

/// C4: the reader's tokens, by [`OAuthLogin::key`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeptTokens(pub BTreeMap<String, KeptToken>);

/// A token as kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptToken {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// When it ends, in seconds since the epoch; none, until the API refuses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

/// What the token endpoint gave.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Token {
    pub access_token: String,
    /// Seconds from when it was given; none, until the API refuses it.
    pub expires_in: Option<u64>,
    pub refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    access_token: Option<String>,
    expires_in: Option<Value>,
    refresh_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

fn parse_u64_value(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn said(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let text = text.trim();
    match text.char_indices().nth(200) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

fn format_oauth_error(status: u16, error: &str, description: Option<&str>) -> String {
    match description.filter(|d| !d.is_empty()) {
        Some(description) => format!("{status} {error}: {description}"),
        None => format!("{status} {error}"),
    }
}

fn parse_token_answer(body: &[u8]) -> Option<Answer> {
    serde_json::from_slice::<Answer>(body).ok().or_else(|| {
        let pairs: HashMap<String, String> = url::form_urlencoded::parse(body).into_owned().collect();
        (pairs.contains_key("access_token") || pairs.contains_key("error")).then(|| Answer {
            access_token: pairs.get("access_token").cloned(),
            expires_in: pairs.get("expires_in").map(|text| Value::String(text.clone())),
            refresh_token: pairs.get("refresh_token").cloned(),
            error: pairs.get("error").cloned(),
            error_description: pairs.get("error_description").cloned(),
        })
    })
}

/// The token in the endpoint's answer (§5.1): JSON, or the form some older
/// servers answer with.
pub fn read_token(status: u16, body: &[u8]) -> Result<Token, String> {
    let answer = parse_token_answer(body);
    let ok = (200..300).contains(&status);
    match answer {
        Some(Answer {
            error: Some(error),
            error_description,
            ..
        }) => Err(format_oauth_error(status, &error, error_description.as_deref())),
        Some(Answer {
            access_token: Some(access_token),
            expires_in,
            refresh_token,
            ..
        }) if ok && !access_token.is_empty() => Ok(Token {
            access_token,
            expires_in: expires_in.as_ref().and_then(parse_u64_value),
            refresh_token: refresh_token.filter(|token| !token.is_empty()),
        }),
        _ if ok => Err(format!("{status}, with no access_token: {}", said(body))),
        _ => Err(format!("{status}: {}", said(body))),
    }
}
