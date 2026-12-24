use super::*;
use crate::prefs::Timeouts;
use pretty_assertions::assert_eq;
use std::convert::Infallible;

pub(super) fn login(grant: Grant, client_auth: ClientAuth) -> OAuthLogin {
    OAuth2 {
        grant,
        token_url: " https://id.test/token ".into(),
        client_id: "app id".into(),
        client_secret: "{{S}}".into(),
        username: "me".into(),
        password: "p&w".into(),
        scope: "read write".into(),
        client_auth,
        ..Default::default()
    }
    .login(|text| Ok::<_, Infallible>(text.replace("{{S}}", "s:cret")))
    .expect("rendered")
}

#[test]
fn the_client_signs_in_with_basic_or_in_the_form() {
    let (form, authorization) = login(Grant::ClientCredentials, ClientAuth::Header).token_form(None);
    assert_eq!(form, "grant_type=client_credentials&scope=read+write");
    let basic = base64::engine::general_purpose::STANDARD.encode("app+id:s%3Acret");
    assert_eq!(authorization, Some(format!("Basic {basic}")));

    let (form, authorization) = login(Grant::ClientCredentials, ClientAuth::Body).token_form(None);
    assert_eq!(
        form,
        "grant_type=client_credentials&scope=read+write&client_id=app+id&client_secret=s%3Acret"
    );
    assert_eq!(authorization, None);
}

#[test]
fn the_password_grant_sends_the_user_and_a_public_client_its_id() {
    let mut public = login(Grant::Password, ClientAuth::Header);
    public.client_secret.clear();
    let (form, authorization) = public.token_form(None);
    assert_eq!(
        form,
        "grant_type=password&username=me&password=p%26w&scope=read+write&client_id=app+id"
    );
    assert_eq!(authorization, None);
    assert_eq!(login(Grant::ClientCredentials, ClientAuth::Header).username, "");
}

#[test]
fn an_audience_and_a_resource_go_when_given() {
    let mut login = login(Grant::ClientCredentials, ClientAuth::Header);
    login.audience = "https://api.test".into();
    login.resource = "urn:api".into();
    let (form, _) = login.token_form(None);
    assert_eq!(
        form,
        "grant_type=client_credentials&scope=read+write&audience=https%3A%2F%2Fapi.test&resource=urn%3Aapi"
    );
}

#[test]
fn a_token_is_kept_under_a_hash_of_what_asked_for_it() {
    let login = login(Grant::Password, ClientAuth::Header);
    let key = login.key();
    assert_eq!(key.len(), 64);
    assert!(!key.contains("s:cret") && !key.contains("p&w"));
    assert_eq!(key, login.clone().key(), "the same, the same key");
    let mut other = login.clone();
    other.password = "changed".into();
    assert_ne!(other.key(), key, "a changed password asks anew");
    let mut moved = login;
    moved.username = "mep&w".into();
    moved.password = String::new();
    assert_ne!(moved.key(), key, "fields do not run into each other");
    let kept = KeptTokens(BTreeMap::from([(
        key.clone(),
        KeptToken {
            access_token: "t".into(),
            refresh_token: None,
            expires_at: Some(100),
        },
    )]));
    let json = serde_json::to_string(&kept).expect("JSON");
    assert_eq!(json, format!(r#"{{"{key}":{{"accessToken":"t","expiresAt":100}}}}"#));
    assert_eq!(serde_json::from_str::<KeptTokens>(&json).expect("read"), kept);
}

#[test]
fn legacy_login_key_hashes_stay_identical_after_model_32() {
    // Recomputes the pre-MODEL-32 SHA-256 layout directly so any accidental change
    // to existing grant/client_auth hashes fails immediately.
    let expected_legacy_hash = |fields: &[&str]| -> String {
        let mut h = sha2::Sha256::new();
        for f in fields {
            h.update((f.len() as u64).to_be_bytes());
            h.update(f.as_bytes());
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    };
    let cc = login(Grant::ClientCredentials, ClientAuth::Header);
    let expected = expected_legacy_hash(&[
        "client_credentials",
        "https://id.test/token",
        "app id",
        "s:cret",
        "",
        "",
        "read write",
        "",
        "",
        "header",
    ]);
    assert_eq!(cc.key(), expected);

    let mut code = login(Grant::AuthorizationCode, ClientAuth::Body);
    code.authorization_url = "https://id.test/authorize".into();
    code.redirect_port = 8080;
    let expected_code = expected_legacy_hash(&[
        "authorization_code",
        "https://id.test/token",
        "app id",
        "s:cret",
        "",
        "",
        "read write",
        "",
        "",
        "body",
        "https://id.test/authorize",
        "8080",
    ]);
    assert_eq!(code.key(), expected_code);
}

#[test]
fn a_refresh_asks_with_the_refresh_token() {
    let (form, authorization) = login(Grant::Password, ClientAuth::Header).token_form(Some("r1"));
    assert_eq!(form, "grant_type=refresh_token&refresh_token=r1&scope=read+write");
    assert!(authorization.is_some());
}

#[test]
fn the_token_request_goes_as_the_api_would() {
    let api = PreparedRequest {
        url: "https://api.test/a".into(),
        headers: vec![
            ("User-Agent".into(), "CyberAPI/1".into()),
            ("X-Other".into(), "x".into()),
        ],
        timeouts: Timeouts::default(),
        accept_invalid_certs: true,
        ..Default::default()
    };
    let asked = login(Grant::ClientCredentials, ClientAuth::Body).token_request(&api, None);
    assert_eq!(asked.method, HttpMethod::Post);
    assert_eq!(asked.url, "https://id.test/token");
    assert_eq!(
        asked.headers,
        vec![
            ("User-Agent".to_string(), "CyberAPI/1".to_string()),
            ("Accept".into(), "application/json".into()),
            ("Content-Type".into(), "application/x-www-form-urlencoded".into()),
        ]
    );
    assert!(asked.accept_invalid_certs);
    assert!(String::from_utf8_lossy(&asked.body).starts_with("grant_type=client_credentials"));
}

#[test]
fn the_answer_is_read_as_json_or_a_form() {
    assert_eq!(
        read_token(
            200,
            br#"{"access_token":"t1","token_type":"bearer","expires_in":3600,"refresh_token":"r"}"#
        ),
        Ok(Token {
            access_token: "t1".into(),
            expires_in: Some(3600),
            refresh_token: Some("r".into()),
        })
    );
    assert_eq!(
        read_token(200, br#"{"access_token":"t1","expires_in":"60"}"#)
            .expect("token")
            .expires_in,
        Some(60)
    );
    assert_eq!(
        read_token(200, b"access_token=t2&token_type=bearer&scope=x"),
        Ok(Token {
            access_token: "t2".into(),
            ..Default::default()
        })
    );
}

#[test]
fn why_there_is_no_token_is_said() {
    assert_eq!(
        read_token(
            401,
            br#"{"error":"invalid_client","error_description":"Client authentication failed"}"#
        ),
        Err("401 invalid_client: Client authentication failed".into())
    );
    assert_eq!(read_token(400, b"error=invalid_grant"), Err("400 invalid_grant".into()));
    assert_eq!(
        read_token(500, b" Internal Server Error "),
        Err("500: Internal Server Error".into())
    );
    assert_eq!(
        read_token(200, br#"{"token":"x"}"#),
        Err(r#"200, with no access_token: {"token":"x"}"#.into())
    );
    let long = "x".repeat(300);
    assert_eq!(
        read_token(502, long.as_bytes()),
        Err(format!("502: {}…", "x".repeat(200)))
    );
}

#[test]
fn it_is_kept_by_its_fields() {
    let oauth = OAuth2 {
        token_url: "https://id.test/token".into(),
        client_id: "a".into(),
        ..Default::default()
    };
    let json = serde_json::to_string(&oauth).expect("JSON");
    assert_eq!(
        json,
        r#"{"grant":"clientCredentials","tokenUrl":"https://id.test/token","clientId":"a","clientSecret":"","clientAuth":"header"}"#
    );
    assert_eq!(serde_json::from_str::<OAuth2>(&json).expect("read"), oauth);

    let code = OAuth2 {
        grant: Grant::AuthorizationCode,
        authorization_url: "https://id.test/authorize".into(),
        redirect_port: 8080,
        token_url: "https://id.test/token".into(),
        client_id: "app".into(),
        ..Default::default()
    };
    let json = serde_json::to_string(&code).expect("JSON");
    assert!(json.contains(r#""grant":"authorizationCode""#), "{json}");
    assert!(
        json.contains(r#""authorizationUrl":"https://id.test/authorize""#),
        "{json}"
    );
    assert!(json.contains(r#""redirectPort":8080"#), "{json}");
    assert_eq!(serde_json::from_str::<OAuth2>(&json).expect("read"), code);
    assert_eq!(
        serde_json::from_str::<OAuth2>(r#"{"grant":"authorizationCode"}"#).expect("an old shape, plus the new grant"),
        OAuth2 {
            grant: Grant::AuthorizationCode,
            ..Default::default()
        }
    );

    let device_jwt = OAuth2 {
        grant: Grant::DeviceCode,
        device_authorization_url: "https://id.test/device/code".into(),
        token_url: "https://id.test/token".into(),
        client_id: "cli-app".into(),
        client_auth: ClientAuth::PrivateKeyJwt,
        client_assertion_alg: JwtAlgorithm::ES256,
        client_private_key: "{{PEM}}".into(),
        client_key_id: "kid-1".into(),
        ..Default::default()
    };
    let json = serde_json::to_string(&device_jwt).expect("JSON");
    assert!(json.contains(r#""grant":"deviceCode""#), "{json}");
    assert!(json.contains(r#""clientAuth":"privateKeyJwt""#), "{json}");
    assert!(json.contains(r#""clientAssertionAlg":"ES256""#), "{json}");
    assert_eq!(serde_json::from_str::<OAuth2>(&json).expect("read"), device_jwt);
}

#[test]
fn pkce_is_s256_of_the_verifier() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    assert_eq!(code_challenge(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    let made = code_verifier(&[7u8; 32]);
    assert_eq!(made.len(), 43);
    assert!(
        made.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    );
}

#[test]
fn the_code_is_exchanged_without_the_scope_and_the_browser_url_carries_pkce() {
    let mut login = login(Grant::AuthorizationCode, ClientAuth::Header);
    login.authorization_url = "https://id.test/authorize?audience=kept".into();
    login.redirect_port = 0;
    login.audience = "https://api.test".into();
    let (form, authorization) = login.code_form("the code", "http://127.0.0.1:9/callback", "verifier");
    assert_eq!(
        form,
        "grant_type=authorization_code&code=the+code&redirect_uri=http%3A%2F%2F127.0.0.1%3A9%2Fcallback&code_verifier=verifier&audience=https%3A%2F%2Fapi.test"
    );
    assert!(authorization.is_some());
    assert!(!form.contains("scope="), "the scope is not sent again");
    let (plain, _) = login.token_form(None);
    assert!(plain.starts_with("grant_type=authorization_code"));
    assert!(!plain.contains("client_credentials"));
    let (refresh, _) = login.token_form(Some("r1"));
    assert!(refresh.starts_with("grant_type=refresh_token"));

    let url = authorize_url(&login, &redirect_uri(9), "st", "ch").expect("url");
    let url = url::Url::parse(&url).expect("parsed");
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(url.path(), "/authorize");
    assert_eq!(query.get("response_type").map(String::as_str), Some("code"));
    assert_eq!(query.get("client_id").map(String::as_str), Some("app id"));
    assert_eq!(
        query.get("redirect_uri").map(String::as_str),
        Some("http://127.0.0.1:9/callback")
    );
    assert_eq!(query.get("state").map(String::as_str), Some("st"));
    assert_eq!(query.get("code_challenge").map(String::as_str), Some("ch"));
    assert_eq!(query.get("code_challenge_method").map(String::as_str), Some("S256"));
    assert_eq!(query.get("scope").map(String::as_str), Some("read write"));
    let raw = url.query().unwrap_or("");
    assert!(raw.contains("audience=kept"), "{raw}");
    assert!(raw.contains("audience=https%3A%2F%2Fapi.test"), "{raw}");
    assert_eq!(redirect_port_of("http://127.0.0.1:8080/callback"), 8080);
    assert_eq!(redirect_port_of("http://localhost:8080/callback"), 8080);
    assert_eq!(redirect_port_of("https://id.test/callback"), 0);
}

#[test]
fn a_client_credentials_token_is_not_retold_by_the_authorization_url() {
    let login = login(Grant::ClientCredentials, ClientAuth::Header);
    let mut with_url = login.clone();
    with_url.authorization_url = "https://id.test/authorize".into();
    with_url.redirect_port = 8080;
    assert_eq!(with_url.key(), login.key());
    let mut code = login;
    code.grant = Grant::AuthorizationCode;
    code.authorization_url = "https://id.test/authorize".into();
    let moved = {
        let mut other = code.clone();
        other.authorization_url = "https://id.test/other".into();
        other
    };
    assert_ne!(moved.key(), code.key());
    code.redirect_port = 9;
    let other_port = {
        let mut other = code.clone();
        other.redirect_port = 10;
        other
    };
    assert_ne!(other_port.key(), code.key());
}

#[test]
fn implicit_grant_url_and_fragment_parsing() {
    let oauth = OAuth2 {
        grant: Grant::Implicit,
        authorization_url: "https://id.test/authorize".into(),
        token_url: "https://ignored.test/token".into(),
        redirect_port: 8899,
        client_id: "spa-client".into(),
        client_secret: "ignored-secret".into(),
        scope: "openid profile".into(),
        audience: "https://api.test".into(),
        ..Default::default()
    };
    assert!(
        serde_json::to_string(&oauth)
            .expect("json")
            .contains(r#""grant":"implicit""#)
    );
    let login = oauth.login(|s| Ok::<_, Infallible>(s.into())).expect("login");
    assert!(login.token_url.is_empty());
    assert!(login.client_secret.is_empty());
    assert_eq!(login.redirect_port, 8899);

    let url = authorize_url(&login, &redirect_uri(8899), "st-1", "unused-challenge").expect("url");
    let parsed = url::Url::parse(&url).expect("parsed");
    let query: HashMap<_, _> = parsed.query_pairs().into_owned().collect();
    assert_eq!(query.get("response_type").map(String::as_str), Some("token"));
    assert_eq!(query.get("client_id").map(String::as_str), Some("spa-client"));
    assert_eq!(query.get("state").map(String::as_str), Some("st-1"));
    assert!(!query.contains_key("code_challenge"));
    assert!(!query.contains_key("code_challenge_method"));

    assert_eq!(
        read_implicit_fragment(
            "#access_token=tok-1&token_type=Bearer&expires_in=3600&state=st-1",
            "st-1"
        ),
        Ok(Token {
            access_token: "tok-1".into(),
            expires_in: Some(3600),
            refresh_token: None,
        })
    );
    assert_eq!(
        read_implicit_fragment("access_token=tok-1&state=wrong", "st-1"),
        Err("OAuth 2.0: the callback's state did not match".into())
    );
    assert_eq!(
        read_implicit_fragment("error=access_denied&error_description=no+way&state=st-1", "st-1"),
        Err("OAuth 2.0: access_denied: no way".into())
    );
    assert_eq!(
        read_implicit_fragment("state=st-1", "st-1"),
        Err("OAuth 2.0: the callback had no access_token".into())
    );
}
