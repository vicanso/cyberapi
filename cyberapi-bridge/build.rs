//! A release bridge carries the page (`static_files::WebBuild`): one built
//! before the page would ship without the module or the lazy QuickJS script
//! worker, so that is refused, and a changed page builds it again. A debug
//! bridge reads the page from disk and needs none of them.

use std::path::Path;

fn has_fingerprinted(names: &[String], stem: &str, ext: &str) -> bool {
    let prefix = format!("{stem}.");
    let suffix = format!(".{ext}");
    names.iter().any(|name| {
        name.strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(&suffix))
            .is_some_and(|hash| hash.len() == 12 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    })
}

fn main() {
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }
    println!("cargo:rerun-if-changed=../cyberapi-web/www");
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
