//! A release bridge carries the page (`static_files::WebBuild`): one built
//! before the page would ship without the module or the lazy QuickJS script
//! worker, so that is refused, and a changed page builds it again. A debug
//! bridge reads the page from disk and needs none of them.

use std::path::Path;

fn main() {
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        println!("cargo:rerun-if-changed=build.rs");
        return;
    }
    println!("cargo:rerun-if-changed=../cyberapi-web/www");
    for required in [
        "../cyberapi-web/www/wasm/cyberapi_web_bg.wasm",
        "../cyberapi-web/www/wasm/cyberapi_script_worker.wasm",
        "../cyberapi-web/www/wasm/script_worker.js",
    ] {
        if !Path::new(required).exists() {
            panic!(
                "missing release browser artifact {required}: run `scripts/web-bundle.sh --release` before a release build of the bridge"
            );
        }
    }
}
