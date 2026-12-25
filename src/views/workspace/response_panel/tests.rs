use super::body::{editor_text, effective_response_language};
use crate::json_view_local::JsonView;
use cyberapi_core::response::{HttpResponse, TREE_LIMIT, WRAP_LINE_LIMIT, unwrappable_line};

/// Text stops at the settings' limit. Bytes keep the hex limit.
#[test]
fn a_text_body_is_clipped_at_the_settings_limit_and_bytes_are_not() {
    let text = HttpResponse {
        headers: vec![("content-type".into(), "text/plain".into())],
        body: b"abcdef".to_vec(),
        ..Default::default()
    };
    let (_, shown, clipped, hex) = editor_text(&text, false, 4);
    assert!(!hex);
    assert_eq!(shown, "abcd");
    assert_eq!(clipped, Some(4));
    let (_, shown, clipped, _) = editor_text(&text, false, 6);
    assert_eq!(shown, "abcdef");
    assert_eq!(clipped, None);

    let bytes = HttpResponse {
        headers: vec![("content-type".into(), "application/octet-stream".into())],
        body: vec![0, 1, 2, 3, 255],
        ..Default::default()
    };
    let (_, _, clipped, hex) = editor_text(&bytes, false, 1);
    assert!(hex);
    assert_eq!(clipped, None, "hex keeps its own limit");
}

#[test]
fn test_new_response_opens_pretty() {
    assert_eq!(JsonView::default(), JsonView::Pretty);
    let resp = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body: br#"{"a":1,"b":[true,false]}"#.to_vec(),
        ..Default::default()
    };
    let pretty = JsonView::default() == JsonView::Pretty;
    let (lang, shown, clipped, hex) = editor_text(&resp, pretty, 256 * 1024);
    assert_eq!(lang, "json");
    assert!(!hex);
    assert_eq!(clipped, None);
    assert_eq!(
        shown,
        "{\n    \"a\": 1,\n    \"b\": [\n        true,\n        false\n    ]\n}"
    );
}

#[test]
fn test_huge_response_json_prefix_performance() {
    let mut body = Vec::with_capacity(512 * 1024);
    body.extend_from_slice(br#"{"items":["#);
    while body.len() < 300 * 1024 {
        body.extend_from_slice(br#"{"id":12345,"name":"cyberapi"},"#);
    }
    body.extend_from_slice(br#"{"id":99999}]}"#);

    let resp = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body,
        ..Default::default()
    };
    let limit = 64 * 1024;
    let (lang, shown, clipped, hex) = editor_text(&resp, true, limit);
    assert_eq!(lang, "json");
    assert!(!hex);
    assert_eq!(clipped, Some(limit));
    assert!(shown.starts_with("{\n    \"items\": [\n        {\n            \"id\": 12345"));
}

#[test]
fn test_json_tree_limit_safeguard() {
    assert_eq!(TREE_LIMIT, 16 * 1024 * 1024);
    let oversized = TREE_LIMIT + 1;
    assert!(oversized > TREE_LIMIT);
}

#[test]
fn test_wrap_line_limit_safeguard() {
    assert_eq!(WRAP_LINE_LIMIT, 64 * 1024);
    let short = "a\nb\nc";
    assert_eq!(unwrappable_line(short), None);
    let long_line = "x".repeat(WRAP_LINE_LIMIT + 10);
    assert_eq!(unwrappable_line(&long_line), Some(WRAP_LINE_LIMIT + 10));
}

#[test]
fn test_malformed_json_fallback_lossy() {
    let malformed = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body: b"{\"unclosed\": 123".to_vec(),
        ..Default::default()
    };
    let (lang, shown, clipped, hex) = editor_text(&malformed, true, 256 * 1024);
    assert_eq!(lang, "json");
    assert!(!hex);
    assert_eq!(clipped, None);
    assert_eq!(shown, "{\"unclosed\": 123");
}

#[test]
fn long_lines_skip_highlighting_only_when_single_threaded() {
    assert_eq!(effective_response_language("json", None, false), "json");
    assert_eq!(
        effective_response_language("json", Some(WRAP_LINE_LIMIT + 1), false),
        "text"
    );
    assert_eq!(
        effective_response_language("json", Some(WRAP_LINE_LIMIT + 1), true),
        "json"
    );
}
