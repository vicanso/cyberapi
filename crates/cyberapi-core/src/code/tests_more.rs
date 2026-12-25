//! Unit tests for Kotlin OkHttp, Dart, Ruby, PowerShell, and wget code generation.

use super::tests::{multipart, post};
use super::{CodeTarget, code};
use crate::aws_sigv4::AwsSigV4Login;
use crate::digest::DigestLogin;
use crate::model::{ContentType, HttpMethod, HttpRequest};
use crate::send::PreparedRequest;

#[test]
fn kotlin_okhttp_generates_json_multipart_binary_flags_and_escapes_dollar() {
    let (prepared, request) = post();
    let kotlin = code(CodeTarget::Kotlin, &prepared, &request, false);
    assert!(kotlin.contains("import okhttp3.OkHttpClient"));
    assert!(kotlin.contains("import okhttp3.RequestBody.Companion.toRequestBody"));
    assert!(kotlin.contains(".followRedirects(false)"));
    assert!(kotlin.contains(".followSslRedirects(false)"));
    assert!(
        kotlin.contains(
            r#".method("POST", "{\"name\":\"o'neil\"}".toRequestBody("application/json".toMediaTypeOrNull()))"#
        )
    );
    assert!(kotlin.contains(r#".addHeader("Authorization", "Bearer t-1")"#));

    let insecure = PreparedRequest {
        accept_invalid_certs: true,
        ..prepared
    };
    let insecure_kt = code(CodeTarget::Kotlin, &insecure, &request, true);
    assert!(insecure_kt.contains("X509TrustManager"));
    assert!(insecure_kt.contains(".hostnameVerifier { _, _ -> true }"));
    assert!(!insecure_kt.contains(".followRedirects(false)"));

    let (mp_prep, mp_req) = multipart();
    let mp_kt = code(CodeTarget::Kotlin, &mp_prep, &mp_req, true);
    assert!(mp_kt.contains("MultipartBody.Builder()"));
    assert!(mp_kt.contains(r#".addFormDataPart("a", "1")"#));
    assert!(mp_kt.contains(r#".addFormDataPart("f", "x.png", File("/tmp/x.png").asRequestBody("application/octet-stream".toMediaTypeOrNull()))"#));

    let get_kt = code(
        CodeTarget::Kotlin,
        &PreparedRequest::default(),
        &HttpRequest::default(),
        true,
    );
    assert!(get_kt.contains(r#".method("GET", null)"#));

    let empty_post = PreparedRequest {
        method: HttpMethod::Post,
        url: "https://api.test/ping".into(),
        body: b"$SECRET".to_vec(),
        ..Default::default()
    };
    let escaped = code(
        CodeTarget::Kotlin,
        &empty_post,
        &HttpRequest {
            method: HttpMethod::Post,
            content_type: ContentType::Plain,
            ..Default::default()
        },
        true,
    );
    assert!(escaped.contains(r#""\$SECRET".toRequestBody(null)"#));
}

#[test]
fn dart_http_generates_json_multipart_binary_and_flags() {
    let (prepared, request) = post();
    let dart = code(CodeTarget::Dart, &prepared, &request, false);
    assert!(dart.contains("import 'package:http/http.dart' as http;"));
    assert!(dart.contains(r#"http.Request("POST", Uri.parse("https://api.test/v1/orders?x=1"))"#));
    assert!(dart.contains("request.followRedirects = false;"));
    assert!(dart.contains(r#"request.headers["Authorization"] = "Bearer t-1";"#));
    assert!(dart.contains(r#"request.body = "{\"name\":\"o'neil\"}";"#));

    let (mp_prep, mp_req) = multipart();
    let mp_dart = code(CodeTarget::Dart, &mp_prep, &mp_req, true);
    assert!(mp_dart.contains("http.MultipartRequest("));
    assert!(mp_dart.contains(r#"request.fields["a"] = "1";"#));
    assert!(mp_dart.contains(r#"await http.MultipartFile.fromPath("f", "/tmp/x.png")"#));

    let insecure = PreparedRequest {
        accept_invalid_certs: true,
        url: "https://self.test/$secret".into(),
        ..Default::default()
    };
    let insecure_dart = code(CodeTarget::Dart, &insecure, &HttpRequest::default(), true);
    assert!(insecure_dart.contains("import 'dart:io';"));
    assert!(insecure_dart.contains("import 'package:http/io_client.dart';"));
    assert!(insecure_dart.contains("badCertificateCallback"));
    assert!(insecure_dart.contains(r#"Uri.parse("https://self.test/\$secret")"#));
}

#[test]
fn ruby_net_http_generates_json_multipart_binary_custom_method_and_escaping() {
    let (prepared, request) = post();
    let ruby = code(CodeTarget::Ruby, &prepared, &request, true);
    assert!(ruby.contains("require \"net/http\""));
    assert!(ruby.contains("require \"openssl\""));
    assert!(ruby.contains("Net::HTTP::Post.new(uri)"));
    assert!(ruby.contains("10.times do"));
    assert!(ruby.contains(r#"request.body = "{\"name\":\"o'neil\"}""#));

    let (mp_prep, mp_req) = multipart();
    let mp_ruby = code(CodeTarget::Ruby, &mp_prep, &mp_req, false);
    assert!(mp_ruby.contains("file_1 = File.open(\"/tmp/x.png\", \"rb\")"));
    assert!(mp_ruby.contains("request.set_form([[\"a\", \"1\"], [\"f\", file_1]], \"multipart/form-data\")"));
    assert!(mp_ruby.contains("file_1.close"));
    assert!(!mp_ruby.contains("10.times do"));

    let trace = PreparedRequest {
        method: HttpMethod::Trace,
        url: "https://cdn.test/#{item}".into(),
        accept_invalid_certs: true,
        ..Default::default()
    };
    let trace_ruby = code(CodeTarget::Ruby, &trace, &HttpRequest::default(), false);
    assert!(trace_ruby.contains("Net::HTTPGenericRequest.new(\"TRACE\", false, true, uri)"));
    assert!(trace_ruby.contains(r#"URI.parse("https://cdn.test/\#{item}")"#));
    assert!(trace_ruby.contains("OpenSSL::SSL::VERIFY_NONE"));
}

#[test]
fn powershell_generates_json_multipart_binary_flags_and_escaping() {
    let (prepared, request) = post();
    let ps = code(CodeTarget::PowerShell, &prepared, &request, false);
    assert!(ps.contains("$headers = @{"));
    assert!(ps.contains("    'Authorization' = 'Bearer t-1'"));
    assert!(!ps.contains("'Content-Type' ="), "Content-Type uses -ContentType");
    assert!(ps.contains("-ContentType 'application/json'"));
    assert!(ps.contains("-Body '{\"name\":\"o''neil\"}'"));
    assert!(ps.contains("-MaximumRedirection 0"));

    let (mp_prep, mp_req) = multipart();
    let mp_ps = code(CodeTarget::PowerShell, &mp_prep, &mp_req, true);
    assert!(mp_ps.contains("'f' = Get-Item -LiteralPath '/tmp/x.png'"));
    assert!(mp_ps.contains("-Form $form"));

    let tricky = PreparedRequest {
        method: HttpMethod::Post,
        url: "https://api.test/line".into(),
        body: b"$env:TOKEN\n\"quoted\"`".to_vec(),
        accept_invalid_certs: true,
        ..Default::default()
    };
    let tricky_ps = code(
        CodeTarget::PowerShell,
        &tricky,
        &HttpRequest {
            method: HttpMethod::Post,
            content_type: ContentType::Plain,
            ..Default::default()
        },
        true,
    );
    assert!(tricky_ps.contains("-Body \"`$env:TOKEN`n`\"quoted`\"``\""));
    assert!(tricky_ps.contains("-SkipCertificateCheck"));
}

#[test]
fn wget_generates_json_multipart_binary_and_flags() {
    let (prepared, request) = post();
    let wg = code(CodeTarget::Wget, &prepared, &request, false);
    assert!(wg.starts_with("wget -qO- \\\n  --method=POST"));
    assert!(wg.contains("--max-redirect=0"));
    assert!(wg.contains("--header='Authorization: Bearer t-1'"));
    assert!(wg.contains(r#"--body-data='{"name":"o'\''neil"}'"#));

    let (mp_prep, mp_req) = multipart();
    let mp_wg = code(CodeTarget::Wget, &mp_prep, &mp_req, true);
    assert!(mp_wg.contains("--header='Content-Type: multipart/form-data; boundary=CyberAPIFormBoundary'"));
    assert!(mp_wg.contains("--body-file=<("));
    assert!(mp_wg.contains("cat '/tmp/x.png'"));

    let text_mp = HttpRequest {
        method: HttpMethod::Post,
        content_type: ContentType::Multipart,
        body: serde_json::to_string(&[crate::model::KvParam {
            key: "k".into(),
            value: "v".into(),
            enabled: true,
            ..Default::default()
        }])
        .expect("json"),
        ..Default::default()
    };
    let text_wg = code(CodeTarget::Wget, &mp_prep, &text_mp, true);
    assert!(text_wg.contains("--body-data=$'--CyberAPIFormBoundary\\r\\n"));

    let insecure = PreparedRequest {
        accept_invalid_certs: true,
        ..Default::default()
    };
    assert!(code(CodeTarget::Wget, &insecure, &HttpRequest::default(), true).contains("--no-check-certificate"));
}

#[test]
fn new_targets_handle_binary_digest_and_signing_notes() {
    let bin_prep = PreparedRequest {
        method: HttpMethod::Post,
        url: "https://api.test/upload".into(),
        headers: vec![("Content-Type".into(), "image/png".into())],
        ..Default::default()
    };
    let bin_req = HttpRequest {
        method: HttpMethod::Post,
        content_type: ContentType::Binary,
        body: "file:///tmp/photo.png".into(),
        ..Default::default()
    };
    let of_bin = |target| code(target, &bin_prep, &bin_req, true);
    assert!(of_bin(CodeTarget::Wget).contains("--body-file='/tmp/photo.png'"));
    assert!(
        of_bin(CodeTarget::Kotlin)
            .contains("File(\"/tmp/photo.png\").asRequestBody(\"image/png\".toMediaTypeOrNull())")
    );
    assert!(of_bin(CodeTarget::Dart).contains("request.bodyBytes = await File(\"/tmp/photo.png\").readAsBytes();"));
    assert!(of_bin(CodeTarget::Ruby).contains("request.body = File.binread(\"/tmp/photo.png\")"));
    assert!(of_bin(CodeTarget::PowerShell).contains("-InFile '/tmp/photo.png'"));

    let web_req = HttpRequest {
        body: "webfile://id1/shot.png".into(),
        ..bin_req
    };
    let web_kt = code(CodeTarget::Kotlin, &bin_prep, &web_req, true);
    assert!(web_kt.contains("File(\"shot.png\")"));
    assert!(!web_kt.contains("webfile://"));

    let signed_prep = PreparedRequest {
        method: HttpMethod::Get,
        url: "https://api.test/me".into(),
        jwt_bearer: true,
        aws_sigv4: Some(AwsSigV4Login {
            region: "us-east-1".into(),
            service: "s3".into(),
            ..Default::default()
        }),
        digest: Some(DigestLogin {
            username: "admin".into(),
            password: "it's".into(),
        }),
        ..Default::default()
    };
    let plain = HttpRequest::default();
    let of_signed = |target| code(target, &signed_prep, &plain, true);
    for (target, prefix, digest_check) in [
        (CodeTarget::Wget, "# Note:", "--user='admin'"),
        (
            CodeTarget::Ruby,
            "# Note:",
            "# It signs in with Digest as \"admin\", which Net::HTTP does not",
        ),
        (CodeTarget::PowerShell, "# Note:", "-Credential $credential"),
        (
            CodeTarget::Dart,
            "// Note:",
            "// It signs in with Digest as \"admin\", which package:http does not",
        ),
        (
            CodeTarget::Kotlin,
            "// Note:",
            "// It signs in with Digest as \"admin\", which OkHttp does not",
        ),
    ] {
        let out = of_signed(target);
        assert!(out.starts_with(prefix), "{target:?}:\n{out}");
        assert!(out.contains("AWS SigV4"), "{target:?}:\n{out}");
        assert!(out.contains("JWT token"), "{target:?}:\n{out}");
        assert!(out.contains(digest_check), "{target:?}:\n{out}");
    }
}

#[test]
fn get_body_and_bodyless_get_code_generation() {
    let bodyless_prep = PreparedRequest {
        method: HttpMethod::Get,
        url: "https://api.test/items".into(),
        ..Default::default()
    };
    let bodyless_req = HttpRequest {
        method: HttpMethod::Get,
        uri: "https://api.test/items".into(),
        ..Default::default()
    };
    let bodyless_kt = code(CodeTarget::Kotlin, &bodyless_prep, &bodyless_req, true);
    assert!(bodyless_kt.contains(".method(\"GET\", null)"));
    assert!(!bodyless_kt.contains("toRequestBody"));
    let bodyless_fetch = code(CodeTarget::Fetch, &bodyless_prep, &bodyless_req, true);
    assert!(!bodyless_fetch.contains("body:"));
    assert!(!bodyless_fetch.contains("Standard fetch rejects"));

    let json_body = r#"{"query":{"match_all":{}}}"#;
    let get_body_prep = PreparedRequest {
        method: HttpMethod::Get,
        url: "https://es.test/logs/_search".into(),
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: json_body.as_bytes().to_vec(),
        ..Default::default()
    };
    let get_body_req = HttpRequest {
        method: HttpMethod::Get,
        uri: "https://es.test/logs/_search".into(),
        content_type: ContentType::Json,
        body: json_body.into(),
        ..Default::default()
    };
    let of = |target| code(target, &get_body_prep, &get_body_req, true);

    assert!(of(CodeTarget::Curl).contains("--request GET"));
    assert!(of(CodeTarget::Curl).contains("match_all"));
    assert!(of(CodeTarget::Httpie).contains("--raw "));
    assert!(of(CodeTarget::Wget).contains("--method=GET"));
    assert!(of(CodeTarget::Wget).contains("match_all"));

    let fetch_code = of(CodeTarget::Fetch);
    assert!(fetch_code.contains("Standard fetch rejects a GET with a body"));
    assert!(fetch_code.contains("method: \"GET\""));
    assert!(fetch_code.contains("match_all"));

    assert!(of(CodeTarget::Axios).contains("data: "));
    assert!(of(CodeTarget::Python).contains("data="));
    assert!(of(CodeTarget::Php).contains("'body' =>"));
    assert!(of(CodeTarget::Ruby).contains("request.body ="));
    assert!(of(CodeTarget::Dart).contains("request.body ="));
    assert!(of(CodeTarget::PowerShell).contains("-Body "));
    assert!(of(CodeTarget::Go).contains("strings.NewReader"));
    assert!(of(CodeTarget::Rust).contains(".body("));
    assert!(of(CodeTarget::Java).contains("BodyPublishers.ofString("));
    assert!(of(CodeTarget::CSharp).contains("ByteArrayContent("));
    assert!(of(CodeTarget::Swift).contains("request.httpBody ="));

    let kt = of(CodeTarget::Kotlin);
    assert!(kt.contains("rejects a non-null body on GET at runtime"));
    assert!(kt.contains(".toRequestBody("));
}
