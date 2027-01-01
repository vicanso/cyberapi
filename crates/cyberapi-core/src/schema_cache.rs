//! Bounded caches for compiled JSON Schema validators and assertion regexes.

use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

const VALIDATOR_CAP: usize = 32;
const REGEX_CAP: usize = 64;
const JSON_DOC_CAP: usize = 16;

fn fnv1a_str(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in text.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

type CacheSlot<T> = OnceLock<Mutex<VecDeque<(u64, String, Arc<T>)>>>;

fn validator_cache() -> &'static Mutex<VecDeque<(u64, String, Arc<jsonschema::Validator>)>> {
    static CACHE: CacheSlot<jsonschema::Validator> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(VALIDATOR_CAP)))
}

fn regex_cache() -> &'static Mutex<VecDeque<(u64, String, Arc<regex::Regex>)>> {
    static CACHE: CacheSlot<regex::Regex> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(REGEX_CAP)))
}

fn json_doc_cache() -> &'static Mutex<VecDeque<(u64, String, Arc<Value>)>> {
    static CACHE: CacheSlot<Value> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(JSON_DOC_CAP)))
}

fn get_or_insert_cached<T, E>(
    mutex: &Mutex<VecDeque<(u64, String, Arc<T>)>>,
    cap: usize,
    key: &str,
    build: impl FnOnce(&str) -> Result<T, E>,
) -> Result<Arc<T>, E> {
    let key_hash = fnv1a_str(key);
    {
        let mut cache = mutex.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = cache.iter().position(|(h, raw, _)| *h == key_hash && raw == key)
            && let Some(entry) = cache.remove(pos)
        {
            let hit = entry.2.clone();
            cache.push_back(entry);
            return Ok(hit);
        }
    }

    let built = Arc::new(build(key)?);
    let mut cache = mutex.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = cache.iter().position(|(h, raw, _)| *h == key_hash && raw == key)
        && let Some(entry) = cache.remove(pos)
    {
        let hit = entry.2.clone();
        cache.push_back(entry);
        return Ok(hit);
    }
    if cache.len() >= cap {
        cache.pop_front();
    }
    cache.push_back((key_hash, key.to_string(), built.clone()));
    Ok(built)
}

/// Returns a cached [`jsonschema::Validator`] for raw JSON schema source,
/// compiling at most once per LRU/FIFO cache slot.
pub(crate) fn validator(schema_text: &str) -> Result<Arc<jsonschema::Validator>, String> {
    get_or_insert_cached(validator_cache(), VALIDATOR_CAP, schema_text, |raw| {
        let doc: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        jsonschema::validator_for(&doc).map_err(|e| e.to_string())
    })
}

/// Returns a cached [`jsonschema::Validator`] with `shared` components injected when referenced.
pub(crate) fn validator_with_schemas(
    schema_text: &str,
    shared: &std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
) -> Result<Arc<jsonschema::Validator>, String> {
    if shared.is_empty()
        || (!schema_text.contains("#/components/schemas/")
            && !schema_text.contains("#/definitions/")
            && !schema_text.contains("#\\/"))
    {
        return validator(schema_text);
    }
    let fp = crate::schemas::shared_fingerprint(shared);
    let cache_key = format!("{schema_text}\x00{fp}");
    get_or_insert_cached(validator_cache(), VALIDATOR_CAP, &cache_key, |_| {
        let doc = crate::schemas::with_shared_schemas(schema_text, shared)?;
        jsonschema::validator_for(&doc).map_err(|e| e.to_string())
    })
}

/// Returns a cached compiled [`regex::Regex`] for `pattern`.
pub(crate) fn compile_regex(pattern: &str) -> Result<Arc<regex::Regex>, regex::Error> {
    get_or_insert_cached(regex_cache(), REGEX_CAP, pattern, regex::Regex::new)
}

/// Returns a cached parsed JSON `Value` for immutable example bodies.
pub(crate) fn json_doc(text: &str) -> Result<Arc<Value>, String> {
    get_or_insert_cached(json_doc_cache(), JSON_DOC_CAP, text, |raw| {
        serde_json::from_str(raw).map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_reuse_same_arc_and_enforce_bound() {
        let schema = r#"{"type":"object","required":["a"]}"#;
        let first = validator(schema).expect("compile");
        let second = validator(schema).expect("hit");
        assert!(Arc::ptr_eq(&first, &second));

        for i in 0..(VALIDATOR_CAP + 8) {
            let s = format!(r#"{{"type":"object","title":"k{i}"}}"#);
            assert!(validator(&s).is_ok());
        }
        assert!(validator_cache().lock().expect("lock").len() <= VALIDATOR_CAP);

        let r1 = compile_regex(r#"^\d+$"#).expect("regex");
        let r2 = compile_regex(r#"^\d+$"#).expect("regex hit");
        assert!(Arc::ptr_eq(&r1, &r2));

        let shared = std::collections::BTreeMap::from([(
            "Item".to_string(),
            crate::schemas::SharedSchema {
                description: String::new(),
                schema: r#"{"type":"object","required":["id"],"properties":{"id":{"type":"integer"}}}"#.to_string(),
            },
        )]);
        let ref_schema = r##"{"$ref":"#/components/schemas/Item"}"##;
        let v1 = validator_with_schemas(ref_schema, &shared).expect("compile shared");
        let v2 = validator_with_schemas(ref_schema, &shared).expect("hit shared");
        assert!(Arc::ptr_eq(&v1, &v2));
        assert!(v1.is_valid(&serde_json::json!({"id": 7})));
        assert!(!v1.is_valid(&serde_json::json!({})));
    }
}
