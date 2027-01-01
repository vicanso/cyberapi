//! A release bridge carries the page (`static_files::WebBuild`): one built
//! before the page would ship without the module or the lazy QuickJS script
//! worker, so that is refused, and a changed page builds it again. A debug
//! bridge reads the page from disk and needs none of them.

use std::path::Path;

fn is_hex12(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn has_fingerprinted(names: &[String], stem: &str, ext: &str) -> bool {
    let prefix = format!("{stem}.");
    let suffix = format!(".{ext}");
    names.iter().any(|name| {
        name.strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(&suffix))
            .is_some_and(is_hex12)
    })
}

fn main() {
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }
    println!("cargo:rerun-if-changed=../cyberapi-web/www");
    let assets_dir = Path::new("../cyberapi-web/www/assets");
    let asset_entries = std::fs::read_dir(assets_dir).unwrap_or_else(|error| {
        panic!(
            "missing hashed icon directory {}: {error}; run `scripts/web-bundle.sh --release` before a release build of the bridge",
            assets_dir.display()
        );
    });
    let has_hashed_icons = asset_entries.filter_map(|entry| entry.ok()).any(|entry| {
        let name = entry.file_name();
        let Some(rev) = name.to_str() else {
            return false;
        };
        if !is_hex12(rev) {
            return false;
        }
        let icons_dir = entry.path().join("assets/icons");
        std::fs::read_dir(&icons_dir).is_ok_and(|dir| {
            dir.filter_map(|item| item.ok())
                .any(|item| item.path().extension().and_then(|ext| ext.to_str()) == Some("svg"))
        })
    });
    if !has_hashed_icons {
        panic!(
            "missing <12-hex>/assets/icons/*.svg under {}: run `scripts/web-bundle.sh --release` before a release build of the bridge",
            assets_dir.display()
        );
    }
    let manifest = "../cyberapi-web/www/wasm/asset-manifest.json";
    if !Path::new(manifest).exists() {
        panic!(
            "missing release browser artifact {manifest}: run `scripts/web-bundle.sh --release` before a release build of the bridge"
        );
    }
    let wasm_dir = Path::new("../cyberapi-web/www/wasm");
    let entries = std::fs::read_dir(wasm_dir).unwrap_or_else(|error| {
        panic!("cannot read {}: {error}", wasm_dir.display());
    });
    let names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    for (stem, ext) in [
        ("cyberapi_web_bg", "wasm"),
        ("cyberapi_web", "js"),
        ("cyberapi_script_worker", "wasm"),
        ("script_worker", "js"),
    ] {
        if !has_fingerprinted(&names, stem, ext) {
            panic!(
                "missing fingerprinted release artifact {stem}.<12-hex>.{ext} in {}: run `scripts/web-bundle.sh --release` before a release build of the bridge",
                wasm_dir.display()
            );
        }
    }
}
