//! H3: Desktop-local OpenAI-compatible AI configuration kept in `<data_dir>/ai.json`
//! (`0600` on Unix) with the optional API key encrypted at rest via `crate::master_key`.
//!
//! Kept outside the project database, sync payloads, and backups. Never
//! written in the browser build.

use serde::{Deserialize, Serialize};

/// Desktop-local OpenAI-compatible AI provider settings (default off).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AiLocalConfig {
    pub enabled: bool,
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
}

impl AiLocalConfig {
    /// Whether local AI is opted in with a non-empty endpoint and model.
    pub fn is_configured(&self) -> bool {
        self.enabled && !self.endpoint.trim().is_empty() && !self.model.trim().is_empty()
    }
}

#[cfg(not(target_family = "wasm"))]
pub fn read() -> AiLocalConfig {
    let Some(text) = storage::read() else {
        return AiLocalConfig::default();
    };
    let mut cfg = serde_json::from_str::<AiLocalConfig>(&text).unwrap_or_default();
    cfg.api_key = crate::master_key::decrypt(&cfg.api_key).unwrap_or_default();
    cfg
}

#[cfg(target_family = "wasm")]
pub fn read() -> AiLocalConfig {
    AiLocalConfig::default()
}

#[cfg(not(target_family = "wasm"))]
pub fn write(config: &AiLocalConfig) -> bool {
    let stored = AiLocalConfig {
        enabled: config.enabled,
        endpoint: config.endpoint.trim().to_string(),
        model: config.model.trim().to_string(),
        api_key: crate::master_key::encrypt(&config.api_key),
    };
    let Ok(text) = serde_json::to_string(&stored) else {
        return false;
    };
    storage::write(&text)
}

#[cfg(target_family = "wasm")]
pub fn write(_config: &AiLocalConfig) -> bool {
    false
}

#[cfg(all(not(target_family = "wasm"), not(test)))]
mod storage {
    use std::path::PathBuf;

    fn path() -> Option<PathBuf> {
        Some(crate::paths::data_dir()?.join("ai.json"))
    }

    pub(super) fn read() -> Option<String> {
        std::fs::read_to_string(path()?).ok()
    }

    pub(super) fn write(text: &str) -> bool {
        let Some(path) = path() else { return false };
        if let Some(dir) = path.parent()
            && let Err(error) = std::fs::create_dir_all(dir)
        {
            tracing::warn!(%error, "the AI settings file could not be saved");
            return false;
        }
        if let Err(error) = std::fs::write(&path, text) {
            tracing::warn!(%error, "the AI settings file could not be saved");
            return false;
        }
        owner_only(&path);
        true
    }

    #[cfg(unix)]
    fn owner_only(path: &std::path::Path) {
        use std::fs::Permissions;
        use std::os::unix::fs::PermissionsExt as _;
        if let Err(error) = std::fs::set_permissions(path, Permissions::from_mode(0o600)) {
            tracing::warn!(%error, "the AI settings file is readable by others");
        }
    }
    #[cfg(not(unix))]
    fn owner_only(_: &std::path::Path) {}
}

#[cfg(all(not(target_family = "wasm"), test))]
mod storage {
    use std::cell::RefCell;

    thread_local! {
        static TEXT: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(super) fn read() -> Option<String> {
        TEXT.with(|text| text.borrow().clone())
    }

    pub(super) fn write(text: &str) -> bool {
        TEXT.with(|slot| *slot.borrow_mut() = Some(text.to_string()));
        true
    }

    pub(super) fn clear() {
        TEXT.with(|slot| *slot.borrow_mut() = None);
    }
}

#[cfg(all(not(target_family = "wasm"), test))]
pub(crate) fn clear_for_test() {
    storage::clear();
}

#[cfg(all(not(target_family = "wasm"), test))]
mod tests {
    use super::*;

    #[test]
    fn api_key_is_encrypted_at_rest_and_round_trips() {
        clear_for_test();
        let cfg = AiLocalConfig {
            enabled: true,
            endpoint: " https://api.example.com/v1 ".into(),
            model: " gpt-4o-mini ".into(),
            api_key: "sk-local-secret-123".into(),
        };
        assert!(write(&cfg));
        let raw = storage::read().expect("written");
        assert!(!raw.contains("sk-local-secret-123"), "raw json leaked plaintext: {raw}");
        assert!(raw.contains("enc:v1:"), "expected encrypted key in {raw}");

        let loaded = read();
        assert_eq!(
            loaded,
            AiLocalConfig {
                enabled: true,
                endpoint: "https://api.example.com/v1".into(),
                model: "gpt-4o-mini".into(),
                api_key: "sk-local-secret-123".into(),
            }
        );
        assert!(loaded.is_configured());
        clear_for_test();
    }

    #[test]
    fn default_config_is_not_configured() {
        clear_for_test();
        let cfg = read();
        assert!(!cfg.is_configured());
        assert!(
            !AiLocalConfig {
                enabled: true,
                endpoint: "https://api.example.com".into(),
                model: "".into(),
                api_key: String::new(),
            }
            .is_configured()
        );
    }
}
