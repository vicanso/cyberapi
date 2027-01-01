//! Tests for `pm.*`, `bru`/`req`/`res`, `CryptoJS`, Chai `expect`, and Insomnia alias.

use cyberapi_core::model::{ContentType, HttpMethod, KvParam};
use cyberapi_core::script::{
    RuntimeMutation, RuntimeValues, ScriptErrorKind, ScriptInfo, ScriptLayer, ScriptPhase, ScriptPhaseInput,
    ScriptRequestDraft, ScriptResponseView, ScriptScope, ScriptVariableLayers,
};
use cyberapi_script::run_phase_in_process;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;

fn base_input(phase: ScriptPhase, source: &str) -> ScriptPhaseInput {
    ScriptPhaseInput {
        phase,
        layers: vec![ScriptLayer {
            scope: ScriptScope::Api {
                id: cyberapi_core::ItemId::new("api1"),
                name: "Create User".into(),
            },
            source: source.to_string(),
        }],
        shared_layers: Vec::new(),
        template_calls: Vec::new(),
        request: ScriptRequestDraft {
            method: HttpMethod::Post,
            uri: "https://api.example.com/v1/users".into(),
            query: vec![KvParam {
                key: "page".into(),
                value: "1".into(),
                enabled: true,
                ..Default::default()
            }],
            headers: vec![KvParam {
                key: "X-Own".into(),
                value: "1".into(),
                enabled: true,
                ..Default::default()
            }],
            inherited_headers: vec![
                KvParam {
                    key: "Authorization".into(),
                    value: "Bearer old".into(),
                    enabled: true,
                    ..Default::default()
                },
                KvParam {
                    key: "X-Keep".into(),
                    value: "yes".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            removed_inherited_headers: Vec::new(),
            content_type: ContentType::Json,
            body: r#"{"hello":"world"}"#.into(),
        },
        response: (phase == ScriptPhase::PostResponse).then(|| ScriptResponseView {
            status: 200,
            status_text: "OK".into(),
            latency_ms: 42,
            body_size: 46,
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Request-Id".into(), "req-9".into()),
            ],
            body: br#"{"token":"tok_abc","items":[1,2,3],"nested":{"ok":true}}"#.to_vec(),
            body_omitted_for_script: false,
        }),
        cookies: BTreeMap::from([("sid".into(), "cookie-1".into())]),
        variables: ScriptVariableLayers {
            shared_vars: vec![("v".into(), "shared".into()), ("base".into(), "https://shared".into())],
            env_name: "staging".into(),
            env_vars: vec![("v".into(), "env".into()), ("envOnly".into(), "e1".into())],
            folder_vars: vec![("v".into(), "folder".into())],
            api_vars: vec![("v".into(), "api".into())],
            run_row_vars: vec![("rowOnly".into(), "r1".into())],
            runtime: RuntimeValues(BTreeMap::from([("v".into(), "runtime".into())])),
            dynamic_vars_seed: 99,
        },
        info: ScriptInfo {
            event_name: phase.event_name().into(),
            request_name: "Create User".into(),
            request_id: "api1".into(),
            iteration: 0,
            iteration_count: 1,
        },
    }
}

#[test]
fn variable_precedence_and_runtime_writes() {
    let script = r#"
        pm.test("precedence & bags", () => {
            pm.expect(pm.variables.get("v")).to.equal("runtime");
            pm.expect(pm.environment.name).to.equal("staging");
            pm.expect(pm.environment.get("envOnly")).to.equal("e1");
            pm.expect(pm.collectionVariables.get("base")).to.equal("https://shared");
            pm.expect(pm.variables.get("rowOnly")).to.equal("r1");
            pm.environment.set("token", "rt-tok");
            pm.expect(pm.environment.get("token")).to.equal("rt-tok");
            pm.expect(pm.variables.get("token")).to.equal("rt-tok");
            pm.environment.unset("envOnly");
            // ADR 0003: unset only removes from RuntimeValues, project env stays readable
            pm.expect(pm.environment.get("envOnly")).to.equal("e1");
            const interpolated = pm.variables.replaceIn("row={{rowOnly}},tok={{token}}");
            pm.expect(interpolated).to.equal("row=r1,tok=rt-tok");
        });
    "#;
    let out = run_phase_in_process(base_input(ScriptPhase::PreRequest, script));
    assert_eq!(out.error, None);
    assert!(out.tests.iter().all(|t| t.passed), "{:?}", out.tests);
    assert_eq!(out.runtime.get("token"), Some("rt-tok"));
    assert_eq!(
        out.mutations,
        vec![
            RuntimeMutation::Set {
                key: "token".into(),
                value: "rt-tok".into(),
            },
            RuntimeMutation::Unset { key: "envOnly".into() },
        ]
    );
}

#[test]
fn request_mutations_and_inherited_header_override() {
    let script = r#"
        pm.request.method = "PUT";
        pm.request.url = "https://next.example.com/items";
        pm.request.url.query.upsert({ key: "page", value: "2" });
        pm.request.url.query.add({ key: "sort", value: "asc" });
        pm.request.headers.upsert({ key: "authorization", value: "Bearer new" });
        pm.request.headers.remove("x-own");
        pm.request.body.update({ changed: true });
        pm.expect(pm.cookies.get("sid")).to.equal("cookie-1");
        pm.expect(pm.request.headers.has("X-Keep", "yes")).to.be.true;
    "#;
    let out = run_phase_in_process(base_input(ScriptPhase::PreRequest, script));
    assert_eq!(out.error, None);
    assert_eq!(out.request.method, HttpMethod::Put);
    assert_eq!(out.request.uri, "https://next.example.com/items");
    assert_eq!(out.request.removed_inherited_headers, vec!["authorization", "x-own"]);
    assert!(
        out.request
            .headers
            .iter()
            .all(|kv| !kv.key.eq_ignore_ascii_case("x-own"))
    );
    assert!(
        out.request
            .headers
            .iter()
            .any(|kv| kv.key.eq_ignore_ascii_case("authorization") && kv.value == "Bearer new")
    );
    assert_eq!(out.request.query.len(), 2);
    assert!(out.request.body.contains("\"changed\": true"));
}

#[test]
fn binary_body_cannot_be_mutated_and_post_blocks_request_writes() {
    let mut input = base_input(ScriptPhase::PreRequest, r#"pm.request.body.update("/etc/passwd");"#);
    input.request.content_type = ContentType::Binary;
    input.request.body = "file:///tmp/secret.bin".into();
    let out = run_phase_in_process(input);
    assert!(out.error.is_some());

    let post_out = run_phase_in_process(base_input(
        ScriptPhase::PostResponse,
        r#"pm.request.headers.upsert({ key: "X-A", value: "1" });"#,
    ));
    assert!(post_out.error.is_some());
}

#[test]
fn crypto_js_and_web_globals_match_vectors() {
    let script = r#"
        const cjs = require("crypto-js");
        const sigHex = cjs.HmacSHA256("message", "secret").toString(CryptoJS.enc.Hex);
        const sigB64 = CryptoJS.HmacSHA256("message", "secret").toString(CryptoJS.enc.Base64);
        const parsed = CryptoJS.HmacSHA256(
            CryptoJS.enc.Utf8.parse("message"),
            CryptoJS.enc.Utf8.parse("secret")
        ).toString();
        pm.expect(sigHex).to.equal("8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b");
        pm.expect(sigB64).to.equal("i19IcCmVwVmMVz2x4hhmqbgl1KeU0WnXBgoDYFeWNgs=");
        pm.expect(parsed).to.equal(sigHex);
        pm.expect(btoa("abc")).to.equal("YWJj");
        pm.expect(atob("YWJj")).to.equal("abc");
        const u = new URL("https://example.com/a?x=1");
        u.searchParams.set("y", "2");
        pm.expect(u.toString()).to.equal("https://example.com/a?x=1&y=2");
    "#;
    let out = run_phase_in_process(base_input(ScriptPhase::PreRequest, script));
    assert_eq!(out.error, None);
}

#[test]
fn post_response_tests_chai_and_json_schema() {
    let script = r#"
        pm.test("status and json body", () => {
            pm.response.to.be.ok;
            pm.response.to.be.success;
            pm.response.to.be.json;
            pm.response.to.have.status(200);
            pm.response.to.have.header("content-type", "application/json");
            pm.response.to.have.jsonBody("nested.ok", true);
            pm.response.to.have.jsonSchema({
                type: "object",
                required: ["token", "items"],
                properties: {
                    token: { type: "string" },
                    items: { type: "array", minItems: 3 }
                }
            });
            const data = pm.response.json();
            pm.expect(data).to.have.nested.property("nested.ok", true);
            pm.expect(data.items).to.have.lengthOf(3);
            pm.expect(data.items).to.have.lengthOf.above(2);
            pm.expect(data).to.include.keys("token");
            pm.expect(data.token).to.match(/^tok_/);
            pm.expect(() => { throw new Error("boom"); }).to.throw(/boom/);
            pm.environment.set("saved_tok", data.token);
        });
        pm.test("async rejected cleanly", async () => {
            pm.expect(true).to.be.true;
        });
        pm.test("continues after failure", () => {
            pm.expect(1).to.equal(2);
        });
        pm.test("runs after failure", () => {
            pm.expect([1, 2]).to.deep.equal([1, 2]);
        });
    "#;
    let out = run_phase_in_process(base_input(ScriptPhase::PostResponse, script));
    assert_eq!(out.error, None);
    assert_eq!(out.tests.len(), 4);
    assert!(out.tests[0].passed, "{:?}", out.tests[0]);
    assert!(!out.tests[1].passed);
    assert!(!out.tests[2].passed);
    assert!(out.tests[3].passed, "{:?}", out.tests[3]);
    assert_eq!(out.runtime.get("saved_tok"), Some("tok_abc"));
}

#[test]
fn bruno_and_insomnia_compatibility() {
    let pre = run_phase_in_process(base_input(
        ScriptPhase::PreRequest,
        r#"
            insomnia.environment.set("ins", "ok");
            bru.setVar("b", bru.interpolate("{{ins}}"));
            req.setHeader("X-Bruno", "1");
            req.setBody({ a: 1 });
        "#,
    ));
    assert_eq!(pre.error, None);
    assert_eq!(pre.runtime.get("ins"), Some("ok"));
    assert_eq!(pre.runtime.get("b"), Some("ok"));
    assert!(pre.request.body.contains("    \"a\": 1"));

    let post = run_phase_in_process(base_input(
        ScriptPhase::PostResponse,
        r#"
            pm.test("bru res", () => {
                expect(res.status).to.equal(200);
                expect(res.getBody().token).to.equal("tok_abc");
                expect(res.getHeader("x-request-id")).to.equal("req-9");
            });
        "#,
    ));
    assert_eq!(post.error, None);
    assert_eq!(post.tests.len(), 1);
    assert!(post.tests[0].passed);
}

#[test]
fn pre_phase_blocks_response_access_and_reports_forbidden_api() {
    let pre_resp = run_phase_in_process(base_input(ScriptPhase::PreRequest, "pm.response.code;"));
    assert_eq!(
        pre_resp.error.as_ref().map(|e| e.kind),
        Some(ScriptErrorKind::UncaughtException)
    );

    let forb = run_phase_in_process(base_input(
        ScriptPhase::PreRequest,
        "pm.sendRequest('https://evil.test');",
    ));
    assert_eq!(forb.error.as_ref().map(|e| e.kind), Some(ScriptErrorKind::ForbiddenApi));

    let req_fs = run_phase_in_process(base_input(ScriptPhase::PreRequest, "require('fs');"));
    assert_eq!(
        req_fs.error.as_ref().map(|e| e.kind),
        Some(ScriptErrorKind::ForbiddenApi)
    );
}

#[test]
fn lazy_globals_and_properties_keep_identity_and_allow_overwrite() {
    let script = r#"
        if (!('CryptoJS' in globalThis)) throw new Error('missing CryptoJS property');
        if (!('pm' in globalThis)) throw new Error('missing pm property');
        if (!('insomnia' in globalThis)) throw new Error('missing insomnia property');
        if (!('expect' in globalThis)) throw new Error('missing expect property');
        if (!('test' in globalThis)) throw new Error('missing test property');
        if (typeof expect !== 'function') throw new Error('expect must be callable');
        if (typeof test !== 'function') throw new Error('test must be callable');
        if (pm !== insomnia) throw new Error('pm/insomnia root identity mismatch');
        if (pm.request !== pm.request) throw new Error('pm.request identity mismatch');
        if (pm.variables !== insomnia.variables) throw new Error('pm/insomnia identity mismatch');
        if (CryptoJS.SHA256('abc').toString().length !== 64) throw new Error('bad sha256');
        expect(1 + 1).to.equal(2);
        CryptoJS = 7;
        if (CryptoJS !== 7) throw new Error('overwrite failed');
        expect = 9;
        if (expect !== 9) throw new Error('expect overwrite failed');
        pm = 11;
        if (pm !== 11 || typeof insomnia !== 'object') throw new Error('pm overwrite broke insomnia');
        insomnia.environment = { custom: 42 };
        if (insomnia.environment.custom !== 42) throw new Error('pm property overwrite failed');
    "#;
    let out = run_phase_in_process(base_input(ScriptPhase::PreRequest, script));
    assert_eq!(out.error, None);
}

#[test]
fn crypto_js_hashes_hmacs_and_encodings_parity() {
    let script = r#"
        pm.test("crypto-js hashes and encodings", () => {
            pm.expect(require("crypto-js")).to.equal(CryptoJS);
            pm.expect(CryptoJS.MD5("abc").toString()).to.equal("900150983cd24fb0d6963f7d28e17f72");
            pm.expect(CryptoJS.SHA1("abc").toString()).to.equal("a9993e364706816aba3e25717850c26c9cd0d89d");
            pm.expect(CryptoJS.SHA256("abc").toString()).to.equal(
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            );
            pm.expect(CryptoJS.SHA512("abc").toString()).to.equal(
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
            );
            pm.expect(CryptoJS.HmacMD5("abc", "key").toString()).to.equal("d2fe98063f876b03193afb49b4979591");
            pm.expect(CryptoJS.HmacSHA1("abc", "key").toString()).to.equal(
                "4fd0b215276ef12f2b3e4c8ecac2811498b656fc"
            );
            pm.expect(CryptoJS.HmacSHA256("abc", "key").toString()).to.equal(
                "9c196e32dc0175f86f4b1cb89289d6619de6bee699e4c378e68309ed97a1a6ab"
            );
            pm.expect(CryptoJS.HmacSHA512("abc", "key").toString(CryptoJS.enc.Base64)).to.be.a("string");

            const wa = CryptoJS.enc.Utf8.parse("hello world?");
            pm.expect(CryptoJS.enc.Hex.stringify(wa)).to.equal("68656c6c6f20776f726c643f");
            pm.expect(CryptoJS.enc.Utf8.stringify(CryptoJS.enc.Hex.parse("68656c6c6f"))).to.equal("hello");
            const b64 = CryptoJS.enc.Base64.stringify(wa);
            pm.expect(b64).to.equal("aGVsbG8gd29ybGQ/");
            pm.expect(CryptoJS.enc.Utf8.stringify(CryptoJS.enc.Base64.parse(b64))).to.equal("hello world?");
            const b64u = CryptoJS.enc.Base64url.stringify(wa);
            pm.expect(b64u).to.equal("aGVsbG8gd29ybGQ_");
            pm.expect(CryptoJS.enc.Utf8.stringify(CryptoJS.enc.Base64url.parse(b64u))).to.equal("hello world?");
            pm.expect(CryptoJS.enc.Latin1.stringify(CryptoJS.enc.Latin1.parse("\u00ff"))).to.equal("\u00ff");

            const a = CryptoJS.enc.Utf8.parse("foo");
            const b = CryptoJS.enc.Utf8.parse("bar");
            const cloned = a.clone().concat(b);
            pm.expect(CryptoJS.enc.Utf8.stringify(cloned)).to.equal("foobar");
            pm.expect(CryptoJS.enc.Utf8.stringify(a)).to.equal("foo");
        });
    "#;
    let out = run_phase_in_process(base_input(ScriptPhase::PostResponse, script));
    assert_eq!(out.error, None);
    assert_eq!(out.tests.len(), 1);
    assert!(out.tests[0].passed, "{:?}", out.tests[0]);
}

#[test]
fn url_atob_btoa_and_sandbox_traps_parity() {
    let script = r##"
        pm.test("URL, URLSearchParams, atob/btoa & hidden globals", () => {
            const u = new URL("https://api.example.com/v1/items?a=1&b=2#sec");
            pm.expect(u.hostname).to.equal("api.example.com");
            pm.expect(u.pathname).to.equal("/v1/items");
            pm.expect(u.hash).to.equal("#sec");
            u.searchParams.set("a", "9");
            u.searchParams.append("c", "hi there");
            pm.expect(u.searchParams.get("a")).to.equal("9");
            pm.expect(u.href).to.include("c=hi+there");

            const encoded = btoa("cyber\u00e9");
            pm.expect(atob(encoded)).to.equal("cyber\u00e9");
            pm.expect(() => btoa("\u2603")).to.throw();

            pm.expect(typeof process).to.equal("undefined");
            pm.expect(typeof Deno).to.equal("undefined");
            pm.expect(typeof Bun).to.equal("undefined");
        });
    "##;
    let out = run_phase_in_process(base_input(ScriptPhase::PostResponse, script));
    assert_eq!(out.error, None);
    assert_eq!(out.tests.len(), 1);
    assert!(out.tests[0].passed, "{:?}", out.tests[0]);

    for expr in [
        "fetch('https://evil.test')",
        "new XMLHttpRequest()",
        "new WebSocket('wss://evil.test')",
        "postman.setNextRequest('other')",
        "pm.execution.setNextRequest('other')",
        "bru.setNextRequest('other')",
    ] {
        let out = run_phase_in_process(base_input(ScriptPhase::PreRequest, expr));
        assert_eq!(
            out.error.as_ref().map(|e| e.kind),
            Some(ScriptErrorKind::ForbiddenApi),
            "{expr}"
        );
        if expr.contains("setNextRequest") {
            let msg = out.error.as_ref().map(|e| e.message.as_str()).unwrap_or("");
            assert!(msg.contains("RunPlan"), "{msg}");
        }
    }
}

#[test]
fn chai_expect_json_schema_and_response_assertions() {
    let script = r#"
        pm.test("passing assertions", () => {
            pm.response.to.have.status(200);
            pm.response.to.be.ok;
            pm.response.to.be.json;
            pm.response.to.have.header("x-request-id", "req-9");
            pm.expect(3.14159).to.be.closeTo(3.14, 0.01);
            pm.expect("b").to.be.oneOf(["a", "b", "c"]);
            pm.expect([1, 2, 3]).to.include(2);
            pm.expect({ a: 1, b: 2 }).to.have.keys("a", "b");
            pm.expect(10).to.satisfy((n) => n % 2 === 0);
        });
        pm.test("jsonSchema fails clearly on invalid payload", () => {
            pm.response.to.have.jsonSchema({
                type: "object",
                required: ["missing_field"]
            });
        });
    "#;
    let out = run_phase_in_process(base_input(ScriptPhase::PostResponse, script));
    assert_eq!(out.error, None);
    assert_eq!(out.tests.len(), 2);
    assert!(out.tests[0].passed, "{:?}", out.tests[0]);
    assert!(!out.tests[1].passed);
    assert!(out.tests[1].error.as_deref().unwrap_or_default().contains("schema"));
}
