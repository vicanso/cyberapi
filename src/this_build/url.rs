//! Browser URL hash deep links and address-bar synchronization (Web only).
//!
//! CyberAPI is served from `cyberapi-bridge` at `/` or `--base-path /prefix/`,
//! where arbitrary pathnames return 404 and relative asset URLs resolve against
//! `location.href`. Navigation state therefore lives in the `#key=value` URL
//! fragment (`#project=…`, `#project=…&api=…`, `#project=…&version=…`,
//! `#project=…&monitor=…&run=…`) without altering `location.pathname`.

use cyberapi_core::{CollectionId, ItemId};

/// Deep link parsed from the browser URL hash (project / API / G7 monitor run / R16a version).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLink {
    Project {
        collection: CollectionId,
        api: Option<ItemId>,
    },
    RunRecord {
        collection: CollectionId,
        monitor: Option<String>,
        run: Option<String>,
    },
    Version {
        collection: CollectionId,
        version: Option<String>,
    },
}

impl DeepLink {
    pub fn collection(&self) -> &CollectionId {
        match self {
            Self::Project { collection, .. }
            | Self::RunRecord { collection, .. }
            | Self::Version { collection, .. } => collection,
        }
    }
}

/// Top-level classification of a browser URL hash for in-app navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserHash {
    Dashboard,
    DeepLink(DeepLink),
    Other,
}

#[cfg(any(target_family = "wasm", test))]
fn encode_hash_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_hash_value(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_digit(bytes[i + 1]), hex_digit(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

pub(crate) fn parse_deep_link_hash(hash: &str) -> Option<DeepLink> {
    let query = hash.trim().trim_start_matches('#');
    if query.is_empty() {
        return None;
    }
    let mut project: Option<String> = None;
    let mut api: Option<String> = None;
    let mut monitor: Option<String> = None;
    let mut run: Option<String> = None;
    let mut version: Option<String> = None;
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let decoded = decode_hash_value(v.trim());
        let v = decoded.trim();
        if v.is_empty() {
            continue;
        }
        match k.trim() {
            "project" => project = Some(v.to_string()),
            "api" => api = Some(v.to_string()),
            "monitor" => monitor = Some(v.to_string()),
            "run" => run = Some(v.to_string()),
            "version" => version = Some(v.to_string()),
            _ => {}
        }
    }
    let collection = CollectionId::new(project?);
    if run.is_some() || monitor.is_some() {
        return Some(DeepLink::RunRecord {
            collection,
            monitor,
            run,
        });
    }
    if let Some(v) = version {
        return Some(DeepLink::Version {
            collection,
            version: (v != "latest").then_some(v),
        });
    }
    Some(DeepLink::Project {
        collection,
        api: api.map(ItemId::new),
    })
}

/// Classifies an arbitrary `location.hash` string for in-tab navigation.
pub fn parse_browser_hash(hash: &str) -> BrowserHash {
    let trimmed = hash.trim().trim_start_matches('#');
    if trimmed.is_empty() {
        return BrowserHash::Dashboard;
    }
    match parse_deep_link_hash(hash) {
        Some(link) => BrowserHash::DeepLink(link),
        None => BrowserHash::Other,
    }
}

#[cfg(any(target_family = "wasm", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HistoryWrite {
    None,
    Replace,
    Push,
}

#[cfg(any(target_family = "wasm", test))]
fn normalize_hash(hash: &str) -> String {
    let trimmed = hash.trim().trim_start_matches('#');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("#{trimmed}")
    }
}

#[cfg(any(target_family = "wasm", test))]
fn has_invite_param(hash: &str) -> bool {
    let query = hash.trim().trim_start_matches('#');
    query.split('&').any(|pair| {
        pair.split_once('=')
            .is_some_and(|(k, v)| k.trim() == "invite" && !v.trim().is_empty())
    })
}

#[cfg(any(target_family = "wasm", test))]
fn format_page_hash(collection: Option<&CollectionId>, api: Option<&ItemId>) -> String {
    let Some(collection) = collection else {
        return String::new();
    };
    let mut out = format!("#project={}", encode_hash_value(collection.as_str()));
    if let Some(api) = api {
        out.push_str("&api=");
        out.push_str(&encode_hash_value(api.as_str()));
    }
    out
}

#[cfg(any(target_family = "wasm", test))]
pub(crate) fn plan_url_sync(
    current_hash: &str,
    collection: Option<&CollectionId>,
    api: Option<&ItemId>,
    pending_api: Option<&ItemId>,
    ready: bool,
    replace_only: bool,
) -> (HistoryWrite, String) {
    if has_invite_param(current_hash) {
        return (HistoryWrite::None, String::new());
    }
    let current = normalize_hash(current_hash);
    let current_project = parse_deep_link_hash(&current).map(|link| link.collection().clone());
    match collection {
        None => {
            if current.is_empty() {
                (HistoryWrite::None, String::new())
            } else if replace_only || current_project.is_none() {
                (HistoryWrite::Replace, String::new())
            } else {
                (HistoryWrite::Push, String::new())
            }
        }
        Some(project) => {
            if !ready {
                if current_project.as_ref() == Some(project) {
                    return (HistoryWrite::None, current);
                }
                let next = format_page_hash(Some(project), pending_api);
                let write = if replace_only {
                    HistoryWrite::Replace
                } else {
                    HistoryWrite::Push
                };
                return (write, next);
            }
            let next = format_page_hash(Some(project), api);
            if current == next {
                (HistoryWrite::None, next)
            } else if replace_only || current_project.as_ref() == Some(project) {
                (HistoryWrite::Replace, next)
            } else {
                (HistoryWrite::Push, next)
            }
        }
    }
}

#[cfg(target_family = "wasm")]
thread_local! {
    static LAST_HASH: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

#[cfg(target_family = "wasm")]
static DEEP_LINK_TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Reads and consumes an incoming browser URL hash deep link once per launch.
#[cfg(not(target_family = "wasm"))]
pub fn take_deep_link() -> Option<DeepLink> {
    None
}
#[cfg(target_family = "wasm")]
pub fn take_deep_link() -> Option<DeepLink> {
    if DEEP_LINK_TAKEN.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    let hash = web_sys::window().and_then(|window| window.location().hash().ok())?;
    let normalized = normalize_hash(&hash);
    LAST_HASH.with(|slot| *slot.borrow_mut() = normalized);
    parse_deep_link_hash(&hash)
}

/// Filters duplicate browser `popstate` / `hashchange` notifications when the
/// normalized hash already matches the last seen or written hash.
#[cfg(not(target_family = "wasm"))]
pub fn accept_external_hash(_hash: &str) -> bool {
    true
}
#[cfg(target_family = "wasm")]
pub fn accept_external_hash(hash: &str) -> bool {
    let normalized = normalize_hash(hash);
    LAST_HASH.with(|slot| {
        let mut last = slot.borrow_mut();
        if *last == normalized {
            return false;
        }
        *last = normalized;
        true
    })
}

/// Updates the browser address bar to match the active Dashboard or Workspace selection.
#[cfg(not(target_family = "wasm"))]
pub fn sync_browser_url(
    _collection: Option<&CollectionId>,
    _api: Option<&ItemId>,
    _pending_api: Option<&ItemId>,
    _ready: bool,
    _replace_only: bool,
) {
}
#[cfg(target_family = "wasm")]
pub fn sync_browser_url(
    collection: Option<&CollectionId>,
    api: Option<&ItemId>,
    pending_api: Option<&ItemId>,
    ready: bool,
    replace_only: bool,
) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let location = window.location();
    let Ok(current_hash) = location.hash() else {
        return;
    };
    let (write, next_hash) = plan_url_sync(&current_hash, collection, api, pending_api, ready, replace_only);
    if write == HistoryWrite::None {
        return;
    }
    let Ok(history) = window.history() else {
        return;
    };
    let pathname = location.pathname().unwrap_or_else(|_| "/".to_string());
    let search = location.search().unwrap_or_default();
    let url = format!("{pathname}{search}{next_hash}");
    let outcome = match write {
        HistoryWrite::None => return,
        HistoryWrite::Replace => history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url)),
        HistoryWrite::Push => history.push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url)),
    };
    match outcome {
        Ok(()) => LAST_HASH.with(|slot| *slot.borrow_mut() = next_hash),
        Err(error) => tracing::warn!(?error, "the browser URL could not be updated"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_link_hash_parses_project_api_monitor_run_and_version_links() {
        assert_eq!(parse_deep_link_hash("#invite=abc123"), None);
        assert_eq!(
            parse_deep_link_hash("#project=01PROJ"),
            Some(DeepLink::Project {
                collection: CollectionId::new("01PROJ"),
                api: None,
            })
        );
        assert_eq!(
            parse_deep_link_hash("#project=01PROJ&api=01API"),
            Some(DeepLink::Project {
                collection: CollectionId::new("01PROJ"),
                api: Some(ItemId::new("01API")),
            })
        );
        assert_eq!(
            parse_deep_link_hash("#project=proj%201&api=item%2F2"),
            Some(DeepLink::Project {
                collection: CollectionId::new("proj 1"),
                api: Some(ItemId::new("item/2")),
            })
        );
        assert_eq!(
            parse_deep_link_hash("#project=01PROJ&monitor=01MON&run=01RUN"),
            Some(DeepLink::RunRecord {
                collection: CollectionId::new("01PROJ"),
                monitor: Some("01MON".into()),
                run: Some("01RUN".into()),
            })
        );
        assert_eq!(
            parse_deep_link_hash("#project=01PROJ&version=01VER"),
            Some(DeepLink::Version {
                collection: CollectionId::new("01PROJ"),
                version: Some("01VER".into()),
            })
        );
        assert_eq!(
            parse_deep_link_hash("#project=01PROJ&version=latest"),
            Some(DeepLink::Version {
                collection: CollectionId::new("01PROJ"),
                version: None,
            })
        );
    }

    #[test]
    fn browser_hash_classifies_dashboard_deep_links_and_unknown_fragments() {
        assert_eq!(parse_browser_hash(""), BrowserHash::Dashboard);
        assert_eq!(parse_browser_hash("#"), BrowserHash::Dashboard);
        assert_eq!(parse_browser_hash("  #  "), BrowserHash::Dashboard);
        assert_eq!(parse_browser_hash("#invite=abc123"), BrowserHash::Other);
        assert_eq!(parse_browser_hash("#unknown=1"), BrowserHash::Other);
        assert_eq!(
            parse_browser_hash("#project=01PROJ&api=01API"),
            BrowserHash::DeepLink(DeepLink::Project {
                collection: CollectionId::new("01PROJ"),
                api: Some(ItemId::new("01API")),
            })
        );
    }

    #[test]
    fn url_sync_planner_chooses_push_replace_or_noop_correctly() {
        let p1 = CollectionId::new("01PROJ1");
        let p2 = CollectionId::new("01PROJ2");
        let a1 = ItemId::new("01API1");
        let a2 = ItemId::new("01API2");

        // Dashboard <-> Project transitions push history entries.
        assert_eq!(
            plan_url_sync("", None, None, None, true, false),
            (HistoryWrite::None, String::new())
        );
        assert_eq!(
            plan_url_sync("", Some(&p1), None, None, false, false),
            (HistoryWrite::Push, "#project=01PROJ1".into())
        );
        assert_eq!(
            plan_url_sync("", Some(&p1), None, Some(&a1), false, false),
            (HistoryWrite::Push, "#project=01PROJ1&api=01API1".into())
        );
        assert_eq!(
            plan_url_sync("#project=01PROJ1&api=01API1", None, None, None, true, false),
            (HistoryWrite::Push, String::new())
        );

        // Opening workspace with an already matching #project hash preserves it while loading.
        assert_eq!(
            plan_url_sync("#project=01PROJ1&version=01VER", Some(&p1), None, None, false, true),
            (HistoryWrite::None, "#project=01PROJ1&version=01VER".into())
        );
        assert_eq!(
            plan_url_sync("#project=01PROJ1&api=01API1", Some(&p1), None, Some(&a1), false, true),
            (HistoryWrite::None, "#project=01PROJ1&api=01API1".into())
        );

        // Within the same project: API selection, scratch/empty selection replace in place.
        assert_eq!(
            plan_url_sync("#project=01PROJ1", Some(&p1), Some(&a1), None, true, false),
            (HistoryWrite::Replace, "#project=01PROJ1&api=01API1".into())
        );
        assert_eq!(
            plan_url_sync("#project=01PROJ1&api=01API1", Some(&p1), Some(&a2), None, true, false),
            (HistoryWrite::Replace, "#project=01PROJ1&api=01API2".into())
        );
        assert_eq!(
            plan_url_sync("#project=01PROJ1&api=01API2", Some(&p1), None, None, true, false),
            (HistoryWrite::Replace, "#project=01PROJ1".into())
        );
        assert_eq!(
            plan_url_sync("#project=01PROJ1&api=01API2", Some(&p1), Some(&a2), None, true, false),
            (HistoryWrite::None, "#project=01PROJ1&api=01API2".into())
        );

        // Cross-project switch pushes; replace_only forces Replace (startup / popstate).
        assert_eq!(
            plan_url_sync("#project=01PROJ1&api=01API1", Some(&p2), Some(&a2), None, true, false),
            (HistoryWrite::Push, "#project=01PROJ2&api=01API2".into())
        );
        assert_eq!(
            plan_url_sync("", Some(&p1), None, None, false, true),
            (HistoryWrite::Replace, "#project=01PROJ1".into())
        );
        assert_eq!(
            plan_url_sync("#project=01PROJ1&api=01API1", Some(&p2), Some(&a2), None, true, true),
            (HistoryWrite::Replace, "#project=01PROJ2&api=01API2".into())
        );
        assert_eq!(
            plan_url_sync("#project=01PROJ1", None, None, None, true, true),
            (HistoryWrite::Replace, String::new())
        );

        // Unknown fragments on Dashboard clean up with Replace, while #invite= is never touched.
        assert_eq!(
            plan_url_sync("#unknown=1", None, None, None, true, false),
            (HistoryWrite::Replace, String::new())
        );
        assert_eq!(
            plan_url_sync("#invite=secret-token", None, None, None, true, false),
            (HistoryWrite::None, String::new())
        );
        assert_eq!(
            plan_url_sync("#invite=secret-token", Some(&p1), Some(&a1), None, true, false),
            (HistoryWrite::None, String::new())
        );
    }
}
