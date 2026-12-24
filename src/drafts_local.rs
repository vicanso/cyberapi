//! Server projects' unsynced changes, kept in this browser
//! (`docs/server-sync.md` §4).
//!
//! A draft is what the reader changed, and the server's revision it was
//! made over. A page keeps those changes (`ProjectChanges`) and the outline
//! they sit on; an older draft that still holds the whole configuration is
//! read as it was. It is there while something is unsynced: syncing, or
//! giving the changes up, removes it. In a page each
//! draft is a `localStorage` entry of its own, under the account and the
//! project, so a refresh finds it and the tabs of one browser share it —
//! the later save wins. The desktop keeps none (its server projects are
//! copies in its database), so natively the entries are this thread's, for
//! the tests.

use cyberapi_core::CollectionId;
use cyberapi_core::model::ApiSetting;
use cyberapi_core::sync::{ProjectChanges, ProjectConfig, ProjectOutline};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;
use tracing::warn;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Draft {
    /// The server's revision the changes were made over; `None` when the
    /// project was never pulled here.
    pub base: Option<u64>,
    /// An older draft: the project whole, as the reader left it. A new one
    /// leaves this out and keeps [`Self::changes`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<ProjectConfig>,
    /// What the reader changed, in order. Empty for an older whole draft.
    #[serde(skip_serializing_if = "ProjectChanges::is_empty")]
    pub changes: ProjectChanges,
    /// The server's outline the changes sit on, so a refresh offline can
    /// show them. Not sent when the reader syncs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<ProjectOutline>,
    /// Pre-edit server copies of APIs whose requests were edited, for
    /// 3-way conflict merging when `VersionStore` lacks that revision.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub base_apis: Vec<ApiSetting>,
}

impl Draft {
    /// An older draft: the project whole, over `base`.
    pub fn whole(base: Option<u64>, config: ProjectConfig) -> Self {
        Self {
            base,
            config: Some(config),
            changes: ProjectChanges::default(),
            outline: None,
            base_apis: Vec::new(),
        }
    }

    /// A page's draft: `changes` over `base`, and the outline they sit on.
    pub fn edits(base: Option<u64>, changes: ProjectChanges, outline: Option<ProjectOutline>) -> Self {
        Self {
            base,
            config: None,
            changes,
            outline,
            base_apis: Vec::new(),
        }
    }

    /// Attaches pre-edit API base snapshots for offline 3-way merge.
    pub fn with_base_apis(mut self, base_apis: Vec<ApiSetting>) -> Self {
        self.base_apis = base_apis;
        self
    }
}

const PREFIX: &str = "cyberapi.draft.";

fn prefix(scope: &str) -> String {
    format!("{PREFIX}{scope}.")
}

fn key(scope: &str, collection: &CollectionId) -> String {
    format!("{}{}", prefix(scope), collection.as_str())
}

fn decode(text: &str) -> Option<Draft> {
    match serde_json::from_str(text) {
        Ok(draft) => Some(draft),
        Err(error) => {
            warn!(%error, "a draft could not be read");
            None
        }
    }
}

/// The reader's draft of `collection`, if there is one that reads.
pub fn get(scope: &str, collection: &CollectionId) -> Option<Draft> {
    decode(&storage::read(&key(scope, collection))?)
}

/// Keeps `draft` in place of the one there was. `false` when this browser
/// could not keep it — out of room, or storage turned off.
pub fn set(scope: &str, collection: &CollectionId, draft: &Draft) -> bool {
    match serde_json::to_string(draft) {
        Ok(text) => storage::write(&key(scope, collection), &text),
        Err(error) => {
            warn!(%error, "a draft could not be saved");
            false
        }
    }
}

pub fn remove(scope: &str, collection: &CollectionId) {
    storage::delete(&key(scope, collection));
}

thread_local! {
    /// PERF-4: the drafts as last read, by key, with what their text hashed
    /// to. The home page reads them all at every poll, and each is a whole
    /// project: one whose text is as it was is not read again.
    static READ: RefCell<HashMap<String, (u64, Rc<Draft>)>> = RefCell::new(HashMap::new());
}

/// The draft `text` under `key` reads as: as it did last time, when it is
/// the same text.
fn decode_kept(key: &str, text: &str) -> Option<Rc<Draft>> {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    let hash = hasher.finish();
    let kept = READ.with(|read| {
        read.borrow()
            .get(key)
            .filter(|(read_as, _)| *read_as == hash)
            .map(|(_, draft)| draft.clone())
    });
    if kept.is_some() {
        return kept;
    }
    let draft = Rc::new(decode(text)?);
    READ.with(|read| read.borrow_mut().insert(key.to_string(), (hash, draft.clone())));
    Some(draft)
}

/// Every draft of the reader's, by project.
pub fn all(scope: &str) -> BTreeMap<CollectionId, Rc<Draft>> {
    let prefix = prefix(scope);
    let keys = storage::keys();
    // What is gone is not kept read.
    READ.with(|read| read.borrow_mut().retain(|key, _| keys.contains(key)));
    keys.into_iter()
        .filter_map(|key| {
            let id = key.strip_prefix(&prefix)?;
            // Another reader whose id starts as this one's does.
            if id.contains('.') {
                return None;
            }
            Some((CollectionId::new(id), decode_kept(&key, &storage::read(&key)?)?))
        })
        .collect()
}

#[cfg(not(target_family = "wasm"))]
mod storage {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    thread_local! {
        static ENTRIES: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
    }

    pub(super) fn read(key: &str) -> Option<String> {
        ENTRIES.with(|entries| entries.borrow().get(key).cloned())
    }

    pub(super) fn write(key: &str, text: &str) -> bool {
        ENTRIES.with(|entries| entries.borrow_mut().insert(key.to_string(), text.to_string()));
        true
    }

    pub(super) fn delete(key: &str) {
        ENTRIES.with(|entries| entries.borrow_mut().remove(key));
    }

    pub(super) fn keys() -> Vec<String> {
        ENTRIES.with(|entries| entries.borrow().keys().cloned().collect())
    }
}

/// The page runs gpui without threads (`cyberapi-web`), so a store's future
/// that keeps a draft runs on the page's thread, where `localStorage` is.
#[cfg(target_family = "wasm")]
mod storage {
    fn local() -> Option<web_sys::Storage> {
        let storage = web_sys::window()?.local_storage().ok().flatten();
        if storage.is_none() {
            tracing::warn!("this browser keeps no drafts");
        }
        storage
    }

    pub(super) fn read(key: &str) -> Option<String> {
        match local()?.get_item(key) {
            Ok(text) => text,
            Err(error) => {
                tracing::warn!(?error, "a draft could not be read");
                None
            }
        }
    }

    pub(super) fn write(key: &str, text: &str) -> bool {
        let Some(storage) = local() else {
            return false;
        };
        if let Err(error) = storage.set_item(key, text) {
            tracing::warn!(?error, "a draft could not be saved");
            return false;
        }
        true
    }

    pub(super) fn delete(key: &str) {
        if let Some(storage) = local()
            && let Err(error) = storage.remove_item(key)
        {
            tracing::warn!(?error, "a draft could not be removed");
        }
    }

    pub(super) fn keys() -> Vec<String> {
        let Some(storage) = local() else {
            return Vec::new();
        };
        let count = storage.length().unwrap_or_default();
        (0..count)
            .filter_map(|index| storage.key(index).ok().flatten())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(name: &str, base: u64) -> Draft {
        Draft::whole(
            Some(base),
            ProjectConfig {
                name: name.into(),
                ..Default::default()
            },
        )
    }

    /// A draft saved before changes were kept on their own still reads.
    #[test]
    fn an_old_draft_is_the_whole_project() {
        let read: Draft = serde_json::from_str(r#"{"base":3,"config":{"name":"shop"}}"#).expect("read");
        assert_eq!(read, draft("shop", 3));
        assert!(read.changes.is_empty());
        assert!(read.outline.is_none());
        assert!(read.base_apis.is_empty());
    }

    #[test]
    fn draft_with_base_apis_round_trips() {
        let shop = CollectionId::new("shop");
        let api = ApiSetting::default();
        let draft = Draft::edits(Some(7), ProjectChanges::default(), None).with_base_apis(vec![api.clone()]);
        assert!(set("alice", &shop, &draft));
        assert_eq!(get("alice", &shop).expect("read").base_apis, vec![api]);
        remove("alice", &shop);
    }

    #[test]
    fn drafts_are_kept_by_reader_and_project() {
        let (shop, blog) = (CollectionId::new("shop"), CollectionId::new("blog"));
        assert_eq!(get("alice", &shop), None);

        assert!(set("alice", &shop, &draft("shop", 3)));
        assert!(set("alice", &blog, &draft("blog", 1)));
        assert!(set("alice.b", &shop, &draft("not alice's", 9)));
        assert_eq!(get("alice", &shop), Some(draft("shop", 3)));
        assert!(set("alice", &shop, &draft("shop 2", 4)));
        assert_eq!(get("alice", &shop), Some(draft("shop 2", 4)), "the later save wins");

        let all = all("alice");
        assert_eq!(all.keys().cloned().collect::<Vec<_>>(), [blog.clone(), shop.clone()]);
        remove("alice", &shop);
        assert_eq!(get("alice", &shop), None);
        assert_eq!(get("alice.b", &shop), Some(draft("not alice's", 9)));
        assert_eq!(super::all("alice").len(), 1);
    }

    /// PERF-4: a draft whose text is as it was is not read again; one saved
    /// since is.
    #[test]
    fn a_draft_as_it_was_is_not_read_again() {
        let shop = CollectionId::new("shop");
        assert!(set("bob", &shop, &draft("shop", 1)));
        let first = all("bob").remove(&shop).expect("there");
        let again = all("bob").remove(&shop).expect("there");
        assert!(Rc::ptr_eq(&first, &again), "kept as read");
        assert!(set("bob", &shop, &draft("shop 2", 2)));
        let saved = all("bob").remove(&shop).expect("there");
        assert_eq!(*saved, draft("shop 2", 2), "read again once changed");
        remove("bob", &shop);
        assert!(all("bob").is_empty());
        assert!(
            READ.with(|read| read.borrow().is_empty()),
            "nothing kept of what is gone"
        );
    }
}
