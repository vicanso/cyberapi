//! The page, served by the bridge itself: one origin for the page and the
//! API, so the login cookie can stay `SameSite=Strict`, and one file to
//! deploy.
//!
//! A release bridge carries `cyberapi-web/www` compiled in ([`WebBuild`]);
//! `build.rs` refuses one whose module is missing. A debug bridge reads the
//! directory from disk on every request (rust-embed without `debug-embed`),
//! so `make web-bundle` refreshes the page with no rebuild. `--www <dir>`
//! serves a directory instead, in either.
//!
//! Every answer carries its content hash as an ETag. The page (`index.html`),
//! `wasm/asset-manifest.json`, unhashed wasm files, and unversioned icon paths
//! ask to be revalidated (`no-cache`). Fingerprinted `wasm/*` and `fonts/*`
//! filenames matching `<stem>.<12-hex>.<ext>` (as produced by
//! `scripts/web-bundle.sh --release`) and hashed icon directories under
//! `assets/<12-hex>/assets/icons/*.svg` are served with
//! `Cache-Control: public, max-age=31536000, immutable`. Unhashed fonts stay
//! for a day and revalidate when the hash changes. A gzip or brotli file a
//! release bundle stores beside a file is sent instead of it to a browser that
//! accepts it.
//!
//! Under `--base-path` the page lives at `/prefix/` and nowhere else
//! ([`mounted`]): the page addresses everything relative to where it was
//! loaded from, so it needs no telling.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;

#[derive(RustEmbed)]
#[folder = "../cyberapi-web/www"]
// wasm-pack's typings and package manifest are for an npm consumer, which
// the page is not.
#[exclude = "wasm/*.d.ts"]
#[exclude = "wasm/package.json"]
#[exclude = "wasm/.gitignore"]
pub struct WebBuild;

/// `--base-path` as typed, made `/a/b`: no slash at the end, one at the
/// start; empty for the root. Each segment plain — letters, digits and
/// `- _ . ~` — so it can stand in a route and a cookie's path as it is.
pub fn normalize_base_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~');
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || !segment.chars().all(plain) {
            return Err(format!(
                "base path {raw:?}: each segment may hold letters, digits and - _ . ~ only"
            ));
        }
    }
    Ok(format!("/{trimmed}"))
}

/// Where a request's path falls for a bridge mounted at `base` (as
/// [`normalize_base_path`] leaves it).
#[derive(Debug, PartialEq, Eq)]
pub enum Mounted<'a> {
    /// Under the mount: the path below it, from its `/`.
    File(&'a str),
    /// The mount without its slash: the page's relative addresses would
    /// resolve against the parent, so it is sent to `base/`.
    NeedsSlash,
    /// Not this bridge's.
    Outside,
}

pub fn mounted<'a>(base: &str, path: &'a str) -> Mounted<'a> {
    if base.is_empty() {
        return Mounted::File(path);
    }
    match path.strip_prefix(base) {
        Some("") => Mounted::NeedsSlash,
        Some(rest) if rest.starts_with('/') => Mounted::File(rest),
        _ => Mounted::Outside,
    }
}

fn default_cache_control(key: &str) -> &'static str {
    if key == PAGE || key.starts_with("wasm/") {
        "no-cache"
    } else if key.starts_with("fonts/") {
        "public, max-age=86400"
    } else {
        "no-cache"
    }
}

fn is_hex_fingerprint(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Splits `<dir>/<stem>.<12-hex>.<ext>` into `("<dir>/<stem>.<ext>", "<12-hex>")`.
pub fn split_fingerprint(key: &str) -> Option<(String, &str)> {
    let (dir, file_name) = match key.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, key),
    };
    let (before_ext, ext) = file_name.rsplit_once('.')?;
    if ext.is_empty() {
        return None;
    }
    let (stem, hash) = before_ext.rsplit_once('.')?;
    if stem.is_empty() || !is_hex_fingerprint(hash) {
        return None;
    }
    let logical = match dir {
        Some(d) => format!("{d}/{stem}.{ext}"),
        None => format!("{stem}.{ext}"),
    };
    Some((logical, hash))
}

/// Extracts the 12-hex directory hash from `assets/<12-hex>/assets/icons/<name>.svg`.
pub fn split_icon_rev(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("assets/")?;
    let (rev, icon) = rest.split_once("/assets/icons/")?;
    if !is_hex_fingerprint(rev) {
        return None;
    }
    let stem = icon.strip_suffix(".svg")?;
    (!stem.is_empty() && !stem.contains('/')).then_some(rev)
}

/// `Cache-Control` policy for a static asset path below the mount.
pub fn cache_control_for_key(key: &str) -> &'static str {
    if ((key.starts_with("wasm/") || key.starts_with("fonts/")) && split_fingerprint(key).is_some())
        || split_icon_rev(key).is_some()
    {
        return "public, max-age=31536000, immutable";
    }
    default_cache_control(key)
}

/// The stored file a request path names: `index.html` for the root, and
/// nothing for a path that climbs out or is not plain.
pub fn key_for(path: &str) -> Option<String> {
    let key = path.trim_start_matches('/');
    let key = if key.is_empty() { "index.html" } else { key };
    let plain = key
        .split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
        && !key.contains('\\');
    plain.then(|| key.to_string())
}

/// Quality weight for `target` in `Accept-Encoding` (`0.0` when absent or
/// refused with `q=0`). An explicit match overrides `*`.
fn encoding_quality(headers: &HeaderMap, target: &str) -> f32 {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|part| {
            let mut pieces = part.split(';');
            let name = pieces.next().unwrap_or_default().trim();
            if !name.eq_ignore_ascii_case(target) && name != "*" {
                return None;
            }
            let q = pieces
                .find_map(|p| p.trim().strip_prefix("q="))
                .and_then(|q| q.parse::<f32>().ok())
                .unwrap_or(1.0);
            Some((name.eq_ignore_ascii_case(target), q))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)))
        .map(|(_, q)| q)
        .unwrap_or(0.0)
}

const PRECOMPRESSED_ENCODINGS: [(&str, &str); 2] = [("br", ".br"), ("gzip", ".gz")];

/// Pre-compressed asset encodings accepted by `headers`, ordered by descending
/// `q` weight with `br > gzip` on ties.
pub fn preferred_encodings(headers: &HeaderMap) -> Vec<(&'static str, &'static str)> {
    let mut accepted: Vec<(&'static str, &'static str, f32)> = PRECOMPRESSED_ENCODINGS
        .into_iter()
        .filter_map(|(encoding, suffix)| {
            let q = encoding_quality(headers, encoding);
            (q > 0.0).then_some((encoding, suffix, q))
        })
        .collect();
    accepted.sort_by(|a, b| b.2.total_cmp(&a.2));
    accepted
        .into_iter()
        .map(|(encoding, suffix, _)| (encoding, suffix))
        .collect()
}

/// Whether `Accept-Encoding` accepts `br` and does not prefer `gzip` over it.
pub fn prefers_br(headers: &HeaderMap) -> bool {
    let br = encoding_quality(headers, "br");
    br > 0.0 && br >= encoding_quality(headers, "gzip")
}

/// Whether `Accept-Encoding` takes gzip (and does not refuse it with
/// `q=0`).
pub fn accepts_gzip(headers: &HeaderMap) -> bool {
    encoding_quality(headers, "gzip") > 0.0
}

pub fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

const PAGE: &str = "index.html";
const MAP_START: &str = "/*ASSET_REV*/";
const MAP_END: &str = "/*/ASSET_REV*/";

/// Builds logical-path -> fingerprinted-path mappings from embedded or listed keys.
pub fn asset_map_from_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for key in keys {
        let base = key
            .strip_suffix(".gz")
            .or_else(|| key.strip_suffix(".br"))
            .unwrap_or(key);
        if (base.starts_with("wasm/") || base.starts_with("fonts/"))
            && let Some((logical, _hash)) = split_fingerprint(base)
        {
            map.insert(logical, base.to_string());
        } else if let Some(rev) = split_icon_rev(base)
            && !map.contains_key("assets/icons")
        {
            map.insert("assets/icons".to_string(), format!("assets/{rev}"));
        }
    }
    map
}

/// Logical-path -> fingerprinted-path mapping for the embedded release assets,
/// so `index.html` requests `<stem>.<hash>.<ext>` directly and a browser or
/// proxy never pairs JS from one build with Wasm from another.
pub fn embedded_asset_map() -> BTreeMap<String, String> {
    let keys: Vec<_> = WebBuild::iter().collect();
    asset_map_from_keys(keys.iter().map(AsRef::as_ref))
}

pub fn with_asset_map(html: &[u8], map: &BTreeMap<String, String>) -> Vec<u8> {
    let text = String::from_utf8_lossy(html);
    let Some(start) = text.find(MAP_START).map(|at| at + MAP_START.len()) else {
        return html.to_vec();
    };
    let Some(end) = text[start..].find(MAP_END).map(|at| start + at) else {
        return html.to_vec();
    };
    let json = serde_json::to_string(map).unwrap_or_else(|_| "{}".to_string());
    format!("{}{json}{}", &text[..start], &text[end..]).into_bytes()
}

/// Whether `If-None-Match` matches `etag`, including when `CompressionLayer`
/// turned `etag` into a weak validator (`W/"…"`).
fn matches_etag(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|tags| {
            tags.split(',')
                .map(str::trim)
                .any(|tag| tag == "*" || tag.trim_start_matches("W/") == etag)
        })
}

/// A GET of the page's files: `path_and_query` below the mount.
pub fn serve(headers: &HeaderMap, path_and_query: &str) -> Response {
    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_and_query, None),
    };
    serve_with_query(headers, path, query)
}

fn build_cached_response(
    headers: &HeaderMap,
    etag: &str,
    cache_ctrl: &'static str,
    content_type: &str,
    encoding: Option<&str>,
    body: Vec<u8>,
) -> Response {
    let fresh = matches_etag(headers, etag);
    let mut response = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Response::new(Body::from(body))
    };
    let response_headers = response.headers_mut();
    let mut set = |name, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            response_headers.insert(name, value);
        }
    };
    set(header::ETAG, etag);
    set(header::CACHE_CONTROL, cache_ctrl);
    set(header::VARY, "Accept-Encoding");
    if !fresh {
        set(header::CONTENT_TYPE, content_type);
        if let Some(encoding) = encoding {
            set(header::CONTENT_ENCODING, encoding);
        }
    }
    response
}

fn select_asset_with<T>(
    headers: &HeaderMap,
    key: &str,
    mut get: impl FnMut(&str) -> Option<T>,
) -> Option<(T, Option<&'static str>)> {
    for (encoding, suffix) in preferred_encodings(headers) {
        if let Some(file) = get(&format!("{key}{suffix}")) {
            return Some((file, Some(encoding)));
        }
    }
    get(key).map(|file| (file, None))
}

fn select_embedded_asset(headers: &HeaderMap, key: &str) -> Option<(rust_embed::EmbeddedFile, Option<&'static str>)> {
    select_asset_with(headers, key, WebBuild::get)
}

/// A GET of the page's files with separate path and query string below the mount.
pub fn serve_with_query(headers: &HeaderMap, path: &str, _query: Option<&str>) -> Response {
    let Some(key) = key_for(path) else {
        return not_found();
    };
    if key == PAGE {
        let Some(file) = WebBuild::get(&key) else {
            return not_found();
        };
        let body = with_asset_map(&file.data, &embedded_asset_map());
        let hash: [u8; 32] = Sha256::digest(&body).into();
        let etag = format!("\"{}\"", hex::encode(hash));
        return build_cached_response(headers, &etag, default_cache_control(&key), "text/html", None, body);
    }
    let Some((file, encoding)) = select_embedded_asset(headers, &key) else {
        return not_found();
    };
    let etag = format!("\"{}\"", hex::encode(file.metadata.sha256_hash()));
    let content_type = mime_guess::from_path(&key).first_or_octet_stream().to_string();
    let cache_ctrl = cache_control_for_key(&key);
    build_cached_response(
        headers,
        &etag,
        cache_ctrl,
        &content_type,
        encoding,
        file.data.into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_name_plain_files_only() {
        assert_eq!(key_for("/"), Some("index.html".into()));
        assert_eq!(key_for("/wasm/cyberapi_web.js"), Some("wasm/cyberapi_web.js".into()));
        assert_eq!(key_for("/../Cargo.toml"), None);
        assert_eq!(key_for("/assets//x.svg"), None);
        assert_eq!(key_for("/a\\b"), None);
    }

    #[test]
    fn fonts_and_icons_are_kept_and_the_page_is_revalidated() {
        assert_eq!(default_cache_control("index.html"), "no-cache");
        assert_eq!(default_cache_control("wasm/cyberapi_web_bg.wasm"), "no-cache");
        assert_eq!(default_cache_control("fonts/IBMPlexSans.ttf"), "public, max-age=86400");
        assert_eq!(default_cache_control("assets/icons/globe.svg"), "no-cache");
    }

    #[test]
    fn fingerprinted_wasm_and_fonts_get_immutable_caching_while_others_revalidate() {
        assert_eq!(
            split_fingerprint("wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm"),
            Some(("wasm/cyberapi_web_bg.wasm".to_string(), "a1b2c3d4e5f6"))
        );
        assert_eq!(
            split_fingerprint("fonts/JetBrainsMono-Regular.0123456789ab.ttf"),
            Some(("fonts/JetBrainsMono-Regular.ttf".to_string(), "0123456789ab"))
        );
        assert_eq!(split_fingerprint("wasm/cyberapi_web_bg.wasm"), None);
        assert_eq!(split_fingerprint("wasm/cyberapi_web_bg.wasm.d.ts"), None);
        assert_eq!(split_fingerprint("wasm/asset-manifest.json"), None);
        assert_eq!(split_fingerprint("fonts/IBMPlexSans.ttf"), None);
        assert_eq!(split_fingerprint("index.html"), None);
        assert_eq!(split_fingerprint("wasm/cyberapi_web_bg.A1B2C3D4E5F6.wasm"), None);
        assert_eq!(split_fingerprint("wasm/cyberapi_web_bg.abc.wasm"), None);

        assert_eq!(
            cache_control_for_key("wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            cache_control_for_key("wasm/cyberapi_web.001122334455.js"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            cache_control_for_key("fonts/IBMPlexSans.ffeeddccbbaa.ttf"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(cache_control_for_key("wasm/cyberapi_web_bg.wasm"), "no-cache");
        assert_eq!(cache_control_for_key("wasm/asset-manifest.json"), "no-cache");
        assert_eq!(
            split_icon_rev("assets/a1b2c3d4e5f6/assets/icons/globe.svg"),
            Some("a1b2c3d4e5f6")
        );
        assert_eq!(
            split_icon_rev("assets/0123456789ab/assets/icons/arrow-down-0-1.svg"),
            Some("0123456789ab")
        );
        assert_eq!(split_icon_rev("assets/icons/globe.svg"), None);
        assert_eq!(split_icon_rev("assets/A1B2C3D4E5F6/assets/icons/globe.svg"), None);
        assert_eq!(split_icon_rev("assets/abc/assets/icons/globe.svg"), None);
        assert_eq!(split_icon_rev("assets/a1b2c3d4e5f6/assets/icons/sub/globe.svg"), None);
        assert_eq!(split_icon_rev("assets/a1b2c3d4e5f6/assets/icons/.svg"), None);
        assert_eq!(split_icon_rev("assets/a1b2c3d4e5f6/assets/icons/globe.png"), None);

        assert_eq!(
            cache_control_for_key("assets/a1b2c3d4e5f6/assets/icons/globe.svg"),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(cache_control_for_key("index.html"), "no-cache");
        assert_eq!(cache_control_for_key("fonts/IBMPlexSans.ttf"), "public, max-age=86400");
        assert_eq!(cache_control_for_key("assets/icons/globe.svg"), "no-cache");

        let mapped = asset_map_from_keys([
            "index.html",
            "wasm/asset-manifest.json",
            "wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm",
            "wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm.br",
            "wasm/cyberapi_web.001122334455.js.gz",
            "fonts/IBMPlexSans.ttf",
            "fonts/IBMPlexSans.ffeeddccbbaa.ttf",
            "fonts/IBMPlexSans.ffeeddccbbaa.ttf.br",
            "assets/fedcba987654/assets/icons/globe.svg",
        ]);
        assert_eq!(
            mapped,
            BTreeMap::from([
                ("assets/icons".to_string(), "assets/fedcba987654".to_string()),
                (
                    "fonts/IBMPlexSans.ttf".to_string(),
                    "fonts/IBMPlexSans.ffeeddccbbaa.ttf".to_string(),
                ),
                (
                    "wasm/cyberapi_web.js".to_string(),
                    "wasm/cyberapi_web.001122334455.js".to_string(),
                ),
                (
                    "wasm/cyberapi_web_bg.wasm".to_string(),
                    "wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm".to_string(),
                ),
            ])
        );

        let unversioned = serve(&HeaderMap::new(), "/fonts/IBMPlexSans.ttf");
        assert_eq!(unversioned.status(), StatusCode::OK);
        assert_eq!(unversioned.headers()[header::CACHE_CONTROL], "public, max-age=86400");

        if let Some(hashed) = embedded_asset_map().get("fonts/IBMPlexSans.ttf") {
            let matched = serve(&HeaderMap::new(), &format!("/{hashed}"));
            assert_eq!(matched.status(), StatusCode::OK);
            assert_eq!(
                matched.headers()[header::CACHE_CONTROL],
                "public, max-age=31536000, immutable"
            );
        }

        let wrong_hash = serve(&HeaderMap::new(), "/fonts/IBMPlexSans.deadbeef0000.ttf");
        assert_eq!(wrong_hash.status(), StatusCode::NOT_FOUND);

        let html = serve(&HeaderMap::new(), "/index.html?v=deadbeef0000");
        assert_eq!(html.status(), StatusCode::OK);
        assert_eq!(html.headers()[header::CACHE_CONTROL], "no-cache");
    }

    #[test]
    fn a_base_path_is_one_plain_prefix() {
        assert_eq!(normalize_base_path(""), Ok(String::new()));
        assert_eq!(normalize_base_path(" / "), Ok(String::new()));
        assert_eq!(normalize_base_path("cyberapi"), Ok("/cyberapi".into()));
        assert_eq!(normalize_base_path("/tools/cyberapi/"), Ok("/tools/cyberapi".into()));
        assert!(normalize_base_path("/a//b").is_err());
        assert!(normalize_base_path("/../x").is_err());
        assert!(normalize_base_path("/a b").is_err());
        assert!(normalize_base_path("/a?b").is_err());
    }

    #[test]
    fn only_paths_under_the_mount_are_the_page() {
        assert_eq!(mounted("", "/"), Mounted::File("/"));
        assert_eq!(mounted("", "/wasm/x.js"), Mounted::File("/wasm/x.js"));
        assert_eq!(mounted("/cyberapi", "/cyberapi/"), Mounted::File("/"));
        assert_eq!(
            mounted("/cyberapi", "/cyberapi/fonts/a.ttf"),
            Mounted::File("/fonts/a.ttf")
        );
        assert_eq!(mounted("/cyberapi", "/cyberapi"), Mounted::NeedsSlash);
        assert_eq!(mounted("/cyberapi", "/"), Mounted::Outside);
        assert_eq!(
            mounted("/cyberapi", "/cyberapix/"),
            Mounted::Outside,
            "a longer name is another"
        );
        assert_eq!(mounted("/cyberapi", "/other/cyberapi/"), Mounted::Outside);
    }

    #[test]
    fn gzip_is_taken_unless_refused() {
        let with = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(value));
            headers
        };
        assert!(accepts_gzip(&with("gzip, deflate, br")));
        assert!(accepts_gzip(&with("br;q=1.0, GZIP;q=0.5")));
        assert!(!accepts_gzip(&with("gzip;q=0, br")));
        assert!(!accepts_gzip(&with("identity")));
        assert!(!accepts_gzip(&HeaderMap::new()));
    }

    #[test]
    fn br_is_preferred_over_gzip_when_accepted() {
        let with = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(value));
            headers
        };
        assert!(prefers_br(&with("gzip, deflate, br, zstd")));
        assert!(prefers_br(&with("gzip, deflate, br")));
        assert!(prefers_br(&with("br")));
        assert!(prefers_br(&with("*")));
        assert!(!prefers_br(&with("gzip, deflate")));
        assert!(!prefers_br(&with("br;q=0, gzip")));
        assert!(!prefers_br(&with("gzip;q=1.0, br;q=0.5")));
        assert!(!prefers_br(&HeaderMap::new()));
    }

    #[test]
    fn preferred_encodings_respect_quality_and_br_gzip_order() {
        let with = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(value));
            headers
        };
        assert_eq!(
            preferred_encodings(&with("gzip, deflate, br, zstd")),
            vec![("br", ".br"), ("gzip", ".gz")]
        );
        assert_eq!(
            preferred_encodings(&with("gzip, deflate, br")),
            vec![("br", ".br"), ("gzip", ".gz")]
        );
        assert_eq!(preferred_encodings(&with("gzip, deflate")), vec![("gzip", ".gz")]);
        assert_eq!(preferred_encodings(&with("*")), vec![("br", ".br"), ("gzip", ".gz")]);
        assert_eq!(
            preferred_encodings(&with("br;q=0.5, gzip;q=1.0")),
            vec![("gzip", ".gz"), ("br", ".br")]
        );
        assert_eq!(preferred_encodings(&with("br;q=0, gzip;q=0.5")), vec![("gzip", ".gz")]);
        assert!(preferred_encodings(&with("identity")).is_empty());
        assert!(preferred_encodings(&HeaderMap::new()).is_empty());
    }

    #[test]
    fn select_asset_with_falls_back_across_available_variants() {
        let with = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(value));
            headers
        };
        let mut br_and_gz = |path: &str| match path {
            "app.wasm.br" => Some("br-bytes"),
            "app.wasm.gz" => Some("gz-bytes"),
            "app.wasm" => Some("raw-bytes"),
            _ => None,
        };
        assert_eq!(
            select_asset_with(&with("gzip, deflate, br, zstd"), "app.wasm", &mut br_and_gz),
            Some(("br-bytes", Some("br")))
        );

        let mut only_gz = |path: &str| match path {
            "app.wasm.gz" => Some("gz-bytes"),
            "app.wasm" => Some("raw-bytes"),
            _ => None,
        };
        assert_eq!(
            select_asset_with(&with("gzip, deflate, br, zstd"), "app.wasm", &mut only_gz),
            Some(("gz-bytes", Some("gzip")))
        );

        let mut only_raw = |path: &str| match path {
            "app.wasm" => Some("raw-bytes"),
            _ => None,
        };
        assert_eq!(
            select_asset_with(&with("gzip, deflate, br, zstd"), "app.wasm", &mut only_raw),
            Some(("raw-bytes", None))
        );
    }

    #[test]
    fn embedded_asset_map_excludes_precompressed_suffixes() {
        let map = embedded_asset_map();
        assert!(
            map.keys()
                .all(|key| !key.ends_with(".gz") && !key.ends_with(".br") && !key.ends_with(".zst")),
            "precompressed suffixes leaked into asset map: {:?}",
            map.keys().collect::<Vec<_>>()
        );
    }

    /// The page from the directory a debug build reads: its type, its tag,
    /// and nothing sent again for a tag the browser has.
    #[test]
    fn the_page_is_served_and_revalidated() {
        let page = serve(&HeaderMap::new(), "/");
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.headers()[header::CONTENT_TYPE], "text/html");
        let etag = page.headers()[header::ETAG].clone();

        let mut headers = HeaderMap::new();
        headers.insert(header::IF_NONE_MATCH, etag.clone());
        let again = serve(&headers, "/index.html");
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED);

        let weak = HeaderValue::from_str(&format!("W/{}", etag.to_str().expect("ascii"))).expect("header");
        headers.insert(header::IF_NONE_MATCH, weak);
        let weak_again = serve(&headers, "/index.html");
        assert_eq!(weak_again.status(), StatusCode::NOT_MODIFIED);

        let mapped = String::from_utf8(with_asset_map(
            b"let ASSET_REV = /*ASSET_REV*/{}/*/ASSET_REV*/;",
            &BTreeMap::from([(
                "wasm/cyberapi_web.js".to_string(),
                "wasm/cyberapi_web.1a2b3c4d5e6f.js".to_string(),
            )]),
        ))
        .expect("utf8");
        assert_eq!(
            mapped,
            r#"let ASSET_REV = /*ASSET_REV*/{"wasm/cyberapi_web.js":"wasm/cyberapi_web.1a2b3c4d5e6f.js"}/*/ASSET_REV*/;"#
        );

        let missing = serve(&HeaderMap::new(), "/no-such-file");
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let climbing = serve(&HeaderMap::new(), "/../Cargo.toml");
        assert_eq!(climbing.status(), StatusCode::NOT_FOUND);
    }
}
