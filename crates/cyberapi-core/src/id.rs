//! Identifiers. All are ULID strings in practice, but nothing here relies on
//! that: an id read from an old database or an import is taken as it is.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

const INLINE_CAP: usize = 30;

/// Compact immutable identifier string: stores <= 30 UTF-8 bytes inline with
/// zero heap allocation (covering all 26-byte ULIDs and short IDs), falling
/// back to shared `Arc<str>` for longer imported IDs.
#[derive(Clone, Debug)]
enum CompactId {
    Inline { len: u8, buf: [u8; INLINE_CAP] },
    Heap(Arc<str>),
}

impl Default for CompactId {
    fn default() -> Self {
        Self::Inline {
            len: 0,
            buf: [0; INLINE_CAP],
        }
    }
}

impl CompactId {
    fn from_slice(s: &str) -> Self {
        let bytes = s.as_bytes();
        if bytes.len() <= INLINE_CAP {
            let mut buf = [0; INLINE_CAP];
            buf[..bytes.len()].copy_from_slice(bytes);
            Self::Inline {
                len: bytes.len() as u8,
                buf,
            }
        } else {
            Self::Heap(Arc::from(s))
        }
    }

    fn as_str(&self) -> &str {
        match self {
            Self::Inline { len, buf } => std::str::from_utf8(&buf[..usize::from(*len)]).unwrap_or(""),
            Self::Heap(s) => s,
        }
    }
}

impl PartialEq for CompactId {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for CompactId {}

impl PartialOrd for CompactId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CompactId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_str().cmp(other.as_str())
    }
}

impl Hash for CompactId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl Serialize for CompactId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CompactId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct IdVisitor;

        impl<'de> de::Visitor<'de> for IdVisitor {
            type Value = CompactId;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an identifier string")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<CompactId, E> {
                Ok(CompactId::from_slice(v))
            }
        }

        deserializer.deserialize_str(IdVisitor)
    }
}

macro_rules! string_id {
    ($(#[$attr:meta])* $name:ident) => {
        $(#[$attr])*
        #[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(CompactId);

        impl $name {
            pub fn new(id: impl AsRef<str>) -> Self {
                Self(CompactId::from_slice(id.as_ref()))
            }

            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }

            pub fn is_empty(&self) -> bool {
                self.as_str().is_empty()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self(CompactId::from_slice(id))
            }
        }

        impl From<String> for $name {
            fn from(id: String) -> Self {
                Self(CompactId::from_slice(&id))
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }
    };
}

string_id!(
    /// A project (`api_collections`).
    CollectionId
);
string_id!(
    /// A node of a project's tree: a folder or an API. The two share one id
    /// space, because a folder's `children` lists both kinds side by side.
    ItemId
);
string_id!(
    /// An environment variable, a custom variable or a global request header.
    VariableId
);
string_id!(
    /// A project's named environment (#61): dev, staging, prod.
    EnvironmentId
);
string_id!(
    /// A team of the browser build's accounts (`docs/architecture.md` §9).
    /// Every project there belongs to one; the desktop has none.
    TeamId
);
string_id!(
    /// An account of the browser build. The desktop has none.
    AccountId
);
string_id!(
    /// An invitation to make an account (`docs/server-sync.md` §5).
    InviteId
);
string_id!(
    /// An MCP token: how an AI assistant signs in as an account at the
    /// bridge's `/v1/mcp` (`docs/DEPLOY.md`, AI assistants).
    McpTokenId
);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn compact_id_inline_heap_eq_hash_and_serde() {
        #[cfg(target_pointer_width = "64")]
        assert!(std::mem::size_of::<ItemId>() <= 32);

        let ulid = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let exactly_30 = "012345678901234567890123456789";
        let thirty_one = "0123456789012345678901234567890";
        let unicode_long = "中文目录标识符_exceeds_30_bytes_utf8";

        for raw in ["", ulid, exactly_30, thirty_one, unicode_long] {
            let id = ItemId::new(raw);
            let from_string = ItemId::from(raw.to_string());
            let from_str = ItemId::from(raw);
            assert_eq!(id.as_str(), raw);
            assert_eq!(id.is_empty(), raw.is_empty());
            assert_eq!(id.to_string(), raw);
            assert_eq!(id, from_string);
            assert_eq!(id, from_str);

            let json = serde_json::to_string(&id).expect("serialize");
            let decoded: ItemId = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(decoded, id);
        }

        let ordered: BTreeSet<ItemId> = ["b", "a", thirty_one, ulid].into_iter().map(ItemId::new).collect();
        let strings: Vec<&str> = ordered.iter().map(ItemId::as_str).collect();
        assert_eq!(strings, vec![thirty_one, ulid, "a", "b"]);
    }
}
