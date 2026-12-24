use super::tests::login;
use super::*;
use jsonwebtoken::{DecodingKey, Validation, decode};
use pretty_assertions::assert_eq;
use std::convert::Infallible;

const RSA_PRIVATE_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDUTWZWiOCZM07b\n\
Nvjh06XRFyVCPdneXD4io+txpsyx585DI7sqC3IlQA36XjS3R9qNUaRmATlGqAnI\n\
kYq9AVy4+lVXeP+SG4w6NOVFOo/CWEp8640sjxCQ2ACK8TULyoGyW5x7pS2u6BXK\n\
0KIEC94xkOMVR85pLeVhP4H43k8pR8fjz0J3QFGpInEAaNq6ah4ndp54e+RxWma0\n\
Xe5Lrgp2H5C5SHTIbviKbOnqsBrvCHivQ58sdpbC4xBRC/Vg939Xtv+nXJDx5o0e\n\
9V7YrOjPQiRn3RPocE6o3MEEUhNu+kfurncAZHG+dsUKapq3SA1zYT1DSMJMC8id\n\
9wTudM/dAgMBAAECggEAAWr8Lx+L/R7ZNQJbezJ4S/Ldkvix3Kjte8zI2s3CtBSJ\n\
jYYo2AYdZzj1wY00zkDEsWhr2H2fF2ZbxBVbNeLyg5PryNTTXZ0mhxEdjoUA0nzI\n\
CtJW+ytwgD3YGGPVOcr3B+kYdZv3ougEioxhk5G6zdDSEANvR7JzlMn82KeXxadL\n\
0q8S94wILdrd0MT6I8rGeURsZ4WgTTg8+pAviD6ED7GXooMqql4I6T/gbaZUeu2N\n\
Y2f1tPkNpSzTGERn6y0hzUbnrk2FUdGrVJLDzUJsLGNyVabe/bpKPX4ayg4GjI2P\n\
5wh/mlmy5/7bAOy0ZYDDqEjQnvSODyyqpSfLcRg2YwKBgQD4dbdfyfcpPOxY9T/V\n\
lD2jD0kBhTQ+vhx5SDM5ckZ3dwcmMXPbBk5W436Ujf9NH1A12F2nAEYbHrJ7KbMn\n\
MgbTxAuoRVVq0ywMqJ9Sw133I4+DcEbu52uvkC0DkJk+qTnktpXelrASTKZc7LGN\n\
OXm9t43iZau/W8s8PWIB9IYg3wKBgQDavsaq2jnUuiOzvhEWaZW9P9emcpQiuciR\n\
nNRn+tbih5QiBF/sJTq1zRJXmLo6p76d+/D/eaJI1sTTnActzyu7IpQxJ8HXgcZn\n\
fkWMBK5yyvW8CM2u6nYihuNReuiM/AUNY/ESpMdsB+s9Vx8IObrML+D7TuRHjm9P\n\
6Vh2ZdD6wwKBgQDXZ6ctYrnnhKwbi7RmBHlTjwLqUIO1CblB5LiUS2CQXh9Sm3ko\n\
IFV2uxCY1mrKgCVYKVc4W+JrzLdMVCDAEH0ex06b+lBNpvr/lolahYpHowrfF05H\n\
/Va9BLAh8REK5EgO48UXD2li1BU/Zu2f1H6ZXjOiXicCZiDS/xyjOU233QKBgDg4\n\
iD8pT2vJW5u64hFsmbvGSNrS4Bf8v/wM3trKsagPSJdloHHFL83CI1C4REUHEAry\n\
0gIXdQpbiMMKex3e/VJflM79dOi6xg+beKyAF4YRfA8UBClMwYgmOw6aFGMH8xR5\n\
91/fUhIGBwQA/EzU6ZnJRH3SzQFHLnzPcJkdmhSZAoGANKzQ4BV49qRXyfPE95Ww\n\
+G0ciffJJAtTnTO2b4YkiDDwTwhzV4YtVN0nOGe7qzC63PmdOKO3EHUXBURtk+Vo\n\
Uv9Dx9fTpgUAAAhNiF8bI8wybclZcxV+Dxk0q77NxSk1AM+bTeTlhq70zaM1k5hq\n\
RoKcGLhysBrpgUlo4wkeDTI=\n\
-----END PRIVATE KEY-----";

const RSA_PUBLIC_PEM: &str = "-----BEGIN PUBLIC KEY-----\n\
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA1E1mVojgmTNO2zb44dOl\n\
0RclQj3Z3lw+IqPrcabMsefOQyO7KgtyJUAN+l40t0fajVGkZgE5RqgJyJGKvQFc\n\
uPpVV3j/khuMOjTlRTqPwlhKfOuNLI8QkNgAivE1C8qBsluce6UtrugVytCiBAve\n\
MZDjFUfOaS3lYT+B+N5PKUfH489Cd0BRqSJxAGjaumoeJ3aeeHvkcVpmtF3uS64K\n\
dh+QuUh0yG74imzp6rAa7wh4r0OfLHaWwuMQUQv1YPd/V7b/p1yQ8eaNHvVe2Kzo\n\
z0IkZ90T6HBOqNzBBFITbvpH7q53AGRxvnbFCmqat0gNc2E9Q0jCTAvInfcE7nTP\n\
3QIDAQAB\n\
-----END PUBLIC KEY-----";

const P256_PRIVATE_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg6gpE7D0A3vQ4Rhwh\n\
iFhB4Ql4ppq+r1BHsP0/yLF561ShRANCAAR4dpLwmRbSAKhxB+6VHNB42u3FMa1p\n\
I2wZ6UEPzhnZbR9tgwtDYXPTC46hs6yfEHpHM99LjQE+hZKrmxdkoZF/\n\
-----END PRIVATE KEY-----";

const P256_PUBLIC_PEM: &str = "-----BEGIN PUBLIC KEY-----\n\
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEeHaS8JkW0gCocQfulRzQeNrtxTGt\n\
aSNsGelBD84Z2W0fbYMLQ2Fz0wuOobOsnxB6RzPfS40BPoWSq5sXZKGRfw==\n\
-----END PUBLIC KEY-----";

const ED25519_PRIVATE_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MC4CAQAwBQYDK2VwBCIEILHRdNnFQ5u89TSgCH8PNXpTBXV6TV9jEm5Pr67BZY+S\n\
-----END PRIVATE KEY-----";

const ED25519_PUBLIC_PEM: &str = "-----BEGIN PUBLIC KEY-----\n\
MCowBQYDK2VwAyEAjEkPk860W+IPIawKrdm87SFkYtrUiwL+seJc9XY0eWY=\n\
-----END PUBLIC KEY-----";

#[test]
fn private_key_jwt_signs_and_verifies_assertions_for_rsa_ec_and_eddsa() {
    #[derive(Deserialize)]
    struct Claims {
        iss: String,
        sub: String,
        aud: String,
        jti: String,
        iat: i64,
        exp: i64,
    }

    for (alg, pem, pub_pem, kid) in [
        (JwtAlgorithm::RS256, RSA_PRIVATE_PEM, RSA_PUBLIC_PEM, "rsa-1"),
        (JwtAlgorithm::PS256, RSA_PRIVATE_PEM, RSA_PUBLIC_PEM, ""),
        (JwtAlgorithm::ES256, P256_PRIVATE_PEM, P256_PUBLIC_PEM, "ec-1"),
        (JwtAlgorithm::EdDSA, ED25519_PRIVATE_PEM, ED25519_PUBLIC_PEM, "ed-1"),
    ] {
        let login = OAuth2 {
            grant: Grant::ClientCredentials,
            token_url: "https://id.test/token".into(),
            client_id: "svc-client".into(),
            client_auth: ClientAuth::PrivateKeyJwt,
            client_assertion_alg: alg,
            client_private_key: pem.into(),
            client_key_id: kid.into(),
            scope: "api".into(),
            ..Default::default()
        }
        .login(|s| Ok::<_, Infallible>(s.into()))
        .expect("login");
        let (form, auth_header) = login.token_form_with(None, 1_700_000_000, "jti-abc").expect("form");
        assert!(auth_header.is_none());
        let pairs: HashMap<String, String> = url::form_urlencoded::parse(form.as_bytes()).into_owned().collect();
        assert_eq!(pairs.get("client_id").map(String::as_str), Some("svc-client"));
        assert_eq!(
            pairs.get("client_assertion_type").map(String::as_str),
            Some(JWT_CLIENT_ASSERTION_TYPE)
        );
        let assertion = pairs.get("client_assertion").expect("client_assertion");
        let decoding = match alg {
            JwtAlgorithm::ES256 => DecodingKey::from_ec_pem(pub_pem.as_bytes()).expect("ec pub"),
            JwtAlgorithm::EdDSA => DecodingKey::from_ed_pem(pub_pem.as_bytes()).expect("ed pub"),
            _ => DecodingKey::from_rsa_pem(pub_pem.as_bytes()).expect("rsa pub"),
        };
        let mut validation = Validation::new(alg.to_jwt());
        validation.validate_exp = false;
        validation.set_audience(&["https://id.test/token"]);
        let verified = decode::<Claims>(assertion, &decoding, &validation).expect("verified JWT");
        assert_eq!(verified.header.kid.as_deref(), (!kid.is_empty()).then_some(kid));
        assert_eq!(verified.claims.iss, "svc-client");
        assert_eq!(verified.claims.sub, "svc-client");
        assert_eq!(verified.claims.aud, "https://id.test/token");
        assert_eq!(verified.claims.jti, "jti-abc");
        assert_eq!(verified.claims.iat, 1_700_000_000);
        assert_eq!(verified.claims.exp, 1_700_000_300);
    }

    let mut sym = login(Grant::ClientCredentials, ClientAuth::PrivateKeyJwt);
    sym.client_assertion_alg = JwtAlgorithm::HS256;
    sym.client_private_key = "secret".into();
    assert!(sym.token_form_with(None, 100, "j1").is_err());
}

#[test]
fn device_code_grant_parses_authorization_poll_states_and_masks_private_key() {
    let oauth = OAuth2 {
        grant: Grant::DeviceCode,
        device_authorization_url: "https://id.test/device/code".into(),
        token_url: "https://id.test/token".into(),
        client_id: "device-cli".into(),
        scope: "openid offline_access".into(),
        client_auth: ClientAuth::PrivateKeyJwt,
        client_assertion_alg: JwtAlgorithm::RS256,
        client_private_key: RSA_PRIVATE_PEM.into(),
        client_key_id: "dev-kid".into(),
        ..Default::default()
    };
    assert!(!oauth.grant.uses_browser());
    assert!(oauth.mask_private_key_for_export().client_private_key.is_empty());
    let templated = OAuth2 {
        client_private_key: "{{DEVICE_PEM}}".into(),
        ..oauth.clone()
    };
    assert_eq!(
        templated.mask_private_key_for_export().client_private_key,
        "{{DEVICE_PEM}}"
    );

    let login = oauth.login(|s| Ok::<_, Infallible>(s.into())).expect("login");
    let key1 = login.key();
    let mut moved_device = login.clone();
    moved_device.device_authorization_url = "https://id.test/device/v2".into();
    assert_ne!(moved_device.key(), key1);

    let (auth_form, auth_hdr) = login
        .device_authorization_form_with(1_700_000_000, "j1")
        .expect("dev form");
    assert!(auth_hdr.is_none());
    assert!(auth_form.contains("scope=openid+offline_access"), "{auth_form}");
    assert!(auth_form.contains("client_assertion="), "{auth_form}");

    let (poll_form, _) = login
        .device_token_form_with("dev-code-1", 1_700_000_005, "j2")
        .expect("poll form");
    let pairs: HashMap<String, String> = url::form_urlencoded::parse(poll_form.as_bytes()).into_owned().collect();
    assert_eq!(pairs.get("grant_type").map(String::as_str), Some(DEVICE_GRANT_TYPE));
    assert_eq!(pairs.get("device_code").map(String::as_str), Some("dev-code-1"));

    let dev = read_device_authorization(
        200,
        br#"{"device_code":"dc1","user_code":"ABCD-EFGH","verification_uri":"https://id.test/activate","verification_uri_complete":"https://id.test/activate?user_code=ABCD-EFGH","expires_in":900,"interval":5}"#,
    )
    .expect("device response");
    assert_eq!(dev.device_code, "dc1");
    assert_eq!(dev.user_code, "ABCD-EFGH");
    assert_eq!(dev.expires_in, 900);
    assert_eq!(dev.interval, 5);

    assert_eq!(
        read_device_poll(400, br#"{"error":"authorization_pending"}"#),
        DevicePoll::Pending
    );
    assert_eq!(read_device_poll(400, br#"{"error":"slow_down"}"#), DevicePoll::SlowDown);
    assert_eq!(
        read_device_poll(400, br#"{"error":"expired_token"}"#),
        DevicePoll::Expired
    );
    assert_eq!(
        read_device_poll(400, br#"{"error":"access_denied"}"#),
        DevicePoll::Denied
    );
    assert_eq!(
        read_device_poll(200, br#"{"access_token":"tok","expires_in":60}"#),
        DevicePoll::Token(Token {
            access_token: "tok".into(),
            expires_in: Some(60),
            refresh_token: None,
        })
    );
}

#[test]
fn read_device_authorization_rejects_non_http_and_invalid_urls() {
    assert!(is_http_url("https://id.test/activate"));
    assert!(is_http_url("http://127.0.0.1:8080/device"));
    assert!(!is_http_url("file:///etc/passwd"));
    assert!(!is_http_url("javascript:alert(1)"));
    assert!(!is_http_url("not a url"));

    for bad in [
        br#"{"device_code":"dc","user_code":"U1","verification_uri":"javascript:alert(1)"}"#.as_slice(),
        br#"{"device_code":"dc","user_code":"U1","verification_uri":"file:///Applications/Calc.app"}"#,
        br#"{"device_code":"dc","user_code":"U1","verification_uri":"https://id.test/ok","verification_uri_complete":"javascript:alert(1)"}"#,
        br#"{"device_code":"dc","user_code":"U1","verification_uri":"https://id.test/ok","verification_uri_complete":"file:///tmp/evil"}"#,
        br#"{"device_code":"dc","user_code":"U1","verification_uri":"not a valid url"}"#,
    ] {
        let err = read_device_authorization(200, bad).expect_err("must reject unsafe URI scheme");
        assert!(err.contains("http or https"), "unexpected error: {err}");
    }
}
