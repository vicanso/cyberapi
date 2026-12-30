//! Application icon source for the About dialog: desktop embeds the PNG bytes
//! directly, while the browser build loads `./icon.png` relative to the page URL
//! so the 111 KiB PNG stays out of `cyberapi_web_bg.wasm`.

/// Returns the application icon [`gpui_kit::ImageSource`] for the current target.
#[cfg(not(target_family = "wasm"))]
pub fn app_icon() -> gpui_kit::ImageSource {
    use gpui_kit::{Image, ImageFormat, ImageSource};
    use std::sync::{Arc, OnceLock};

    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    let image = ICON
        .get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../resources/icons/128x128@2x.png").to_vec(),
            ))
        })
        .clone();
    ImageSource::Image(image)
}

/// Returns the application icon [`gpui_kit::ImageSource`] for the browser build.
#[cfg(target_family = "wasm")]
pub fn app_icon() -> gpui_kit::ImageSource {
    use gpui_kit::{ImageSource, Resource, SharedUri};
    use std::sync::OnceLock;

    static URI: OnceLock<SharedUri> = OnceLock::new();
    let uri = URI
        .get_or_init(|| {
            web_sys::window()
                .and_then(|window| window.location().href().ok())
                .and_then(|href| web_sys::Url::new_with_base("./icon.png", &href).ok())
                .map(|url| String::from(url.href()))
                .unwrap_or_else(|| "http://localhost/icon.png".to_string())
                .into()
        })
        .clone();
    ImageSource::Resource(Resource::Uri(uri))
}
