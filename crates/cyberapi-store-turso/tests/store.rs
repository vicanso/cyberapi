//! The desktop store: the shared rules, what survives a restart, and what the
//! Tauri app left on disk.

use cyberapi_core::model::{HttpMethod, HttpRequest, VariableCategory};
use cyberapi_core::prefs::{AppPrefs, ThemeMode};
use cyberapi_core::tree::Tree;
use cyberapi_core::{CollectionId, ItemId, Timestamp};
use cyberapi_store::{NewCollection, StoreError, conformance};
use cyberapi_store_turso::TursoStore;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

fn open(path: &Path) -> TursoStore {
    pollster::block_on(TursoStore::open(path)).expect("open the store")
}

/// Raw SQL against a file, as the old app (or a test) would write it.
fn raw(path: &Path, statements: &[&str]) {
    pollster::block_on(async {
        let database = turso::Builder::new_local(path.to_str().expect("utf-8 path"))
            .build()
            .await
            .expect("open");
        let conn = database.connect().expect("connect");
        for sql in statements {
            conn.execute(*sql, ()).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    });
}

fn raw_text(path: &Path, sql: &str) -> Vec<String> {
    pollster::block_on(async {
        let database = turso::Builder::new_local(path.to_str().expect("utf-8 path"))
            .build()
            .await
            .expect("open");
        let conn = database.connect().expect("connect");
        let mut rows = conn.query(sql, ()).await.expect("query");
        let mut found = Vec::new();
        while let Some(row) = rows.next().await.expect("row") {
            match row.get_value(0).expect("value") {
                turso::Value::Text(text) => found.push(text),
                other => found.push(format!("{other:?}")),
            }
        }
        found
    })
}

#[test]
fn turso_store_conforms() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = open(&dir.path().join("cyberapi.db"));
    pollster::block_on(conformance::run(&store.storage(), &store));
}

#[test]
fn turso_store_backs_up() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = open(&dir.path().join("cyberapi.db"));
    pollster::block_on(conformance::backup(&store.storage(), &store));
}

#[test]
fn turso_store_keeps_copies() {
    let dir = tempfile::tempdir().expect("a directory");
    let store = open(&dir.path().join("copies.db"));
    pollster::block_on(conformance::copies(&store.storage(), &store));
}

#[test]
fn content_changes_move_the_collection_forward() {
    let dir = tempfile::tempdir().expect("temp dir");
    let seconds = Arc::new(AtomicI64::new(1_700_000_000));
    let store = pollster::block_on(TursoStore::open_with_clock(&dir.path().join("t.db"), move || {
        let at = seconds.fetch_add(1, Ordering::SeqCst);
        Timestamp::from_unix(at)
    }))
    .expect("open");
    let storage = store.storage();
    pollster::block_on(async {
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "p".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let api = storage
            .tree()
            .create_api(collection.id.clone(), None, "a".into())
            .await
            .expect("create an API");
        let after_create = storage.collections().get(collection.id.clone()).await.expect("get");
        assert!(after_create.updated_at > collection.updated_at);
        storage
            .tree()
            .save_request(collection.id.clone(), api.item.id, HttpRequest::default())
            .await
            .expect("save");
        let after_save = storage.collections().get(collection.id).await.expect("get");
        assert!(after_save.updated_at > after_create.updated_at);
        assert_eq!(after_save.created_at, collection.created_at);
    });
}

#[test]
fn data_survives_a_restart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("cyberapi.db");
    let (collection, api) = {
        let storage = open(&path).storage();
        pollster::block_on(async {
            let collection = storage
                .collections()
                .create(NewCollection {
                    name: "kept".into(),
                    ..Default::default()
                })
                .await
                .expect("create");
            let api = storage
                .tree()
                .create_api(collection.id.clone(), None, "login".into())
                .await
                .expect("create an API");
            storage
                .prefs()
                .set_app(AppPrefs {
                    theme: ThemeMode::Dark,
                    ..Default::default()
                })
                .await
                .expect("prefs");
            // As stored, after the API moved it on.
            let collection = storage.collections().get(collection.id).await.expect("get");
            (collection, api.item)
        })
    };

    // Opening again runs the migrations again, which must change nothing.
    let storage = open(&path).storage();
    pollster::block_on(async {
        assert_eq!(
            storage.collections().get(collection.id.clone()).await.expect("get"),
            collection
        );
        assert_eq!(storage.tree().load(collection.id).await.expect("load").apis, vec![api]);
        assert_eq!(storage.prefs().app().await.expect("prefs").theme, ThemeMode::Dark);
    });
    assert_eq!(
        raw_text(&path, "SELECT value FROM cyberapi_meta WHERE key = 'schema_version'"),
        [cyberapi_store_turso::SCHEMA_VERSION.to_string()]
    );
}

/// The Tauri app's tables and rows, as it wrote them: everything text, empty
/// times, `children` with blanks and repeats, settings with only the fields
/// that were touched, `enabled` as `"1"` / `"0"`.
const LEGACY: &[&str] = &[
    "CREATE TABLE api_collections (id TEXT PRIMARY KEY NOT NULL check (id != ''), name TEXT DEFAULT '',
        description TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
    "CREATE TABLE api_folders (id TEXT PRIMARY KEY NOT NULL check (id != ''), collection TEXT NOT NULL check (collection != ''),
        children TEXT DEFAULT '', name TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
    "CREATE TABLE api_settings (id TEXT PRIMARY KEY NOT NULL check (id != ''), collection TEXT NOT NULL check (collection != ''),
        name TEXT DEFAULT '', category TEXT DEFAULT '', setting TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
    "CREATE TABLE variables (id TEXT PRIMARY KEY NOT NULL check (id != ''), category TEXT NOT NULL check (category != ''),
        collection TEXT NOT NULL check (collection != ''), name TEXT DEFAULT '', value TEXT DEFAULT '', enabled TEXT DEFAULT '',
        created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
    "CREATE TABLE versions (id TEXT PRIMARY KEY NOT NULL check (id != ''), version TEXT NOT NULL check (version != ''),
        created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
    "INSERT INTO versions VALUES ('v', '0.1.21', '2022-09-01T00:00:00+00:00', '2022-09-01T00:00:00+00:00')",
    "INSERT INTO api_collections VALUES ('c1', 'Orders', 'the shop', '2022-09-05T10:03:34+08:00', '2022-09-08T15:49:46+08:00')",
    "INSERT INTO api_folders VALUES ('f1', 'c1', 'a1,,a2,a1', '用户', '', '')",
    "INSERT INTO api_settings VALUES ('a1', 'c1', '登录', 'http',
        '{\"uri\":\"{{HOST}}/login\",\"method\":\"POST\",\"contentType\":\"application/json\",\"body\":\"{}\"}', '', '')",
    "INSERT INTO api_settings VALUES ('a2', 'c1', 'me', 'http', '', '', '')",
    "INSERT INTO api_settings VALUES ('a3', 'c1', 'health', 'http', '{\"uri\":\"/health\"}', '', '')",
    "INSERT INTO variables VALUES ('v1', 'env', 'c1', 'HOST', 'http://localhost', '1', '', '')",
    "INSERT INTO variables VALUES ('v2', 'env', 'c1', 'BACKUP', 'http://backup', '0', '', '')",
    "INSERT INTO variables VALUES ('v3', 'graphql', 'c1', 'odd', 'x', '1', '', '')",
];

/// The table the Tauri app's first release (app-v0.1.0, 2022) kept
/// environment variables in, which the releases after it left behind.
const OLD_ENVIRONMENTS: &str = "CREATE TABLE IF NOT EXISTS environments (
    id TEXT PRIMARY KEY NOT NULL check (id != ''),
    collection TEXT NOT NULL check (collection != ''),
    name TEXT DEFAULT '',
    value TEXT DEFAULT '',
    enabled TEXT DEFAULT '',
    created_at TEXT DEFAULT '',
    updated_at TEXT DEFAULT ''
)";

/// Migration 7's `CREATE TABLE IF NOT EXISTS` kept that old table in place
/// of the named environments' (#61), and every write of one failed (“table
/// environments has no column named position”). It gives way, its rows
/// kept under another name — in a file copied now, and in one a build
/// before the repair already took to schema 7.
#[test]
fn the_tauri_apps_old_environments_table_gives_way() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("my_db.db");
    raw(&path, LEGACY);
    raw(
        &path,
        &[
            OLD_ENVIRONMENTS,
            "INSERT INTO environments VALUES ('e1', 'c1', 'HOST', 'http://old', '1', '', '')",
        ],
    );
    let c1 = CollectionId::from("c1");
    let named = |path: &Path| -> Vec<String> {
        let storage = open(path).storage();
        pollster::block_on(async {
            storage
                .variables()
                .create_environment(c1.clone(), "dev".into())
                .await
                .expect("a named environment");
            storage
                .variables()
                .environments(c1.clone())
                .await
                .expect("the named environments")
                .into_iter()
                .map(|environment| environment.name)
                .collect()
        })
    };
    assert_eq!(named(&path), ["dev"]);
    assert_eq!(
        raw_text(&path, "SELECT value FROM legacy_environments"),
        ["http://old"],
        "the old rows kept"
    );

    // As a build before the repair left it: schema 7, the old table in place.
    raw(
        &path,
        &[
            "DROP INDEX IF EXISTS environments_collection",
            "DROP TABLE environments",
            "ALTER TABLE legacy_environments RENAME TO environments",
            "CREATE INDEX IF NOT EXISTS environments_collection ON environments (collection)",
        ],
    );
    assert_eq!(
        raw_text(&path, "SELECT value FROM cyberapi_meta WHERE key = 'schema_version'"),
        [cyberapi_store_turso::SCHEMA_VERSION.to_string()]
    );
    assert_eq!(named(&path), ["dev"]);
    assert_eq!(raw_text(&path, "SELECT value FROM legacy_environments"), ["http://old"]);

    // Repaired, a file stays as it is: the environments made are there.
    let storage = open(&path).storage();
    let kept = pollster::block_on(storage.variables().environments(c1)).expect("the named environments");
    assert_eq!(kept.len(), 1);
    assert_eq!(
        raw_text(
            &path,
            "SELECT name FROM sqlite_master WHERE name LIKE 'legacy_environments%' AND type = 'table'"
        ),
        ["legacy_environments"],
        "no second copy"
    );
}

#[test]
fn reads_what_the_tauri_app_wrote() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("my_db.db");
    raw(&path, LEGACY);

    let storage = open(&path).storage();
    let c1 = CollectionId::from("c1");
    pollster::block_on(async {
        let collections = storage.collections().list().await.expect("list");
        assert_eq!(collections.len(), 1);
        assert_eq!(collections[0].name, "Orders");
        assert_eq!(collections[0].created_at.to_rfc3339(), "2022-09-05T10:03:34+08:00");

        let data = storage.tree().load(c1.clone()).await.expect("load");
        assert_eq!(data.folders[0].children, [ItemId::from("a1"), ItemId::from("a2")]);
        assert_eq!(
            data.folders[0].created_at,
            Timestamp::default(),
            "an empty time reads as the epoch"
        );
        assert_eq!(data.apis[0].request.method, HttpMethod::Post);
        assert_eq!(data.apis[0].request.uri, "{{HOST}}/login");
        assert_eq!(
            data.apis[1].request,
            HttpRequest::default(),
            "an empty setting is an empty request"
        );
        // With no stored top-level order, the old app's: APIs, then folders.
        let tree = Tree::build(&data);
        assert_eq!(tree.top_level_ids(), [ItemId::from("a3"), ItemId::from("f1")]);

        let env = storage
            .variables()
            .list(c1.clone(), VariableCategory::Environment)
            .await
            .expect("variables");
        let summary: Vec<(&str, bool)> = env.iter().map(|v| (v.name.as_str(), v.enabled)).collect();
        assert_eq!(summary, [("BACKUP", false), ("HOST", true)]);

        // Written back in the old columns' own forms.
        storage
            .tree()
            .move_item(
                c1.clone(),
                ItemId::from("a3"),
                cyberapi_core::tree::Placement {
                    parent: Some(ItemId::from("f1")),
                    before: None,
                },
            )
            .await
            .expect("move");
        storage
            .variables()
            .update(
                c1.clone(),
                env[1].id.clone(),
                cyberapi_store::VariableEdit {
                    name: "HOST".into(),
                    value: "http://localhost".into(),
                    enabled: false,
                    environment: None,
                },
            )
            .await
            .expect("update");
    });
    assert_eq!(
        raw_text(&path, "SELECT children FROM api_folders WHERE id = 'f1'"),
        ["a1,a2,a3"]
    );
    assert_eq!(raw_text(&path, "SELECT enabled FROM variables WHERE id = 'v1'"), ["0"]);
    assert_eq!(
        raw_text(&path, "SELECT version FROM versions"),
        ["0.1.21"],
        "the old app's version table is left as it is"
    );
}

#[test]
fn a_missing_data_directory_is_created() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("fresh").join("cyberapi.db");
    drop(open(&path));
    assert!(path.is_file(), "the database exists");
}

#[test]
fn a_newer_schema_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("cyberapi.db");
    drop(open(&path));
    raw(
        &path,
        &["UPDATE cyberapi_meta SET value = '999' WHERE key = 'schema_version'"],
    );
    match pollster::block_on(TursoStore::open(&path)) {
        Err(StoreError::Backend { message }) => assert!(message.contains("newer"), "{message}"),
        Err(other) => panic!("expected a backend error, got {other:?}"),
        Ok(_) => panic!("a file from a newer build was opened"),
    }
}

/// Run by hand against a copy of a real `my_db.db`:
/// `CYBERAPI_LEGACY_DB=/path/to/copy.db cargo test -p cyberapi-store-turso -- --ignored --nocapture`
/// The file is opened, so it is migrated: never point this at the original.
#[test]
#[ignore = "needs a copy of a real Tauri database"]
fn opens_a_real_tauri_database() {
    let path = std::env::var("CYBERAPI_LEGACY_DB").expect("CYBERAPI_LEGACY_DB");
    let storage = open(Path::new(&path)).storage();
    pollster::block_on(async {
        let collections = storage.collections().list().await.expect("list");
        let (mut folders, mut apis, mut variables) = (0, 0, 0);
        for collection in &collections {
            let data = storage.tree().load(collection.id.clone()).await.expect("load");
            let tree = Tree::build(&data);
            let shown = tree.top_level_ids().len()
                + tree
                    .roots()
                    .map(|root| tree.descendants(root.id()).len())
                    .sum::<usize>();
            assert_eq!(
                shown,
                data.folders.len() + data.apis.len(),
                "every item of {} is on its tree",
                collection.name
            );
            folders += data.folders.len();
            apis += data.apis.len();
            for category in [
                VariableCategory::Environment,
                VariableCategory::Custom,
                VariableCategory::GlobalRequestHeader,
            ] {
                variables += storage
                    .variables()
                    .list(collection.id.clone(), category)
                    .await
                    .expect("variables")
                    .len();
            }
        }
        println!(
            "{} collections, {folders} folders, {apis} APIs, {variables} variables",
            collections.len()
        );
    });
}

#[test]
fn outline_survives_malformed_setting_json() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("cyberapi.db");
    let store = open(&path);
    let storage = store.storage();
    let collection = pollster::block_on(storage.collections().create(cyberapi_store::NewCollection {
        id: None,
        name: "legacy".into(),
        description: String::new(),
        owner: None,
    }))
    .expect("create collection");
    drop(store);

    raw(
        &path,
        &[
            &format!(
                "INSERT INTO api_settings (id, collection, name, category, setting, created_at, updated_at) \
                 VALUES ('a1', '{}', 'empty', 'http', '', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z')",
                collection.id
            ),
            &format!(
                "INSERT INTO api_settings (id, collection, name, category, setting, created_at, updated_at) \
                 VALUES ('a2', '{}', 'broken', 'http', '{{not json', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z')",
                collection.id
            ),
            &format!(
                "INSERT INTO api_settings (id, collection, name, category, setting, created_at, updated_at) \
                 VALUES ('a3', '{}', 'empty-object', 'http', '{{}}', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z')",
                collection.id
            ),
        ],
    );

    let storage = open(&path).storage();
    let outline = pollster::block_on(storage.tree().outline(collection.id))
        .expect("outline should survive malformed setting JSON")
        .outline;
    assert_eq!(outline.apis.len(), 3);
    assert_eq!(outline.apis[0].method, cyberapi_core::model::HttpMethod::Get);
    assert_eq!(outline.apis[0].uri, "");
    assert_eq!(outline.apis[1].method, cyberapi_core::model::HttpMethod::Get);
    assert_eq!(outline.apis[1].uri, "");
    assert_eq!(outline.apis[2].method, cyberapi_core::model::HttpMethod::Get);
    assert_eq!(outline.apis[2].uri, "");
}

#[test]
fn outline_survives_small_caller_stack() {
    let handle = std::thread::Builder::new()
        .name("small-stack-caller".into())
        .stack_size(512 * 1024)
        .spawn(|| {
            let dir = tempfile::tempdir().expect("temp dir");
            let path = dir.path().join("cyberapi.db");
            let store = open(&path);
            let storage = store.storage();
            let collection = pollster::block_on(storage.collections().create(NewCollection {
                id: None,
                name: "small-stack".into(),
                description: String::new(),
                owner: None,
            }))
            .expect("create collection");
            pollster::block_on(
                storage
                    .tree()
                    .create_api(collection.id.clone(), None, "health".into()),
            )
            .expect("create api");
            let outline = pollster::block_on(storage.tree().outline(collection.id.clone()))
                .expect("outline")
                .outline;
            assert_eq!(outline.apis.len(), 1);
            drop(storage);
            drop(store);

            let methods = raw_text(
                &path,
                "SELECT CASE WHEN json_valid(setting) THEN json_extract(setting, '$.method') ELSE '' END FROM api_settings",
            );
            assert_eq!(methods.len(), 1);
        })
        .expect("spawn small stack thread");
    handle.join().expect("small stack caller thread should finish cleanly");
}

#[test]
fn migrating_v7_preserves_shared_cookies_and_isolates_projects() {
    use cyberapi_core::cookie::{Cookie, CookieScope};

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("v7.db");
    // Simulate a schema-v7 database whose `cookies` table has only `(key, doc)`.
    raw(
        &path,
        &[
            "CREATE TABLE cyberapi_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL DEFAULT '')",
            "CREATE TABLE api_collections (id TEXT PRIMARY KEY NOT NULL, name TEXT DEFAULT '', description TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '', revision INTEGER NOT NULL DEFAULT 0)",
            "CREATE TABLE api_folders (id TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, children TEXT DEFAULT '', name TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE api_settings (id TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, name TEXT DEFAULT '', category TEXT DEFAULT '', setting TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE variables (id TEXT PRIMARY KEY NOT NULL, category TEXT NOT NULL, collection TEXT NOT NULL, name TEXT DEFAULT '', value TEXT DEFAULT '', enabled TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE versions (id TEXT PRIMARY KEY NOT NULL, version TEXT NOT NULL, created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE top_orders (collection TEXT PRIMARY KEY NOT NULL, items TEXT NOT NULL DEFAULT '')",
            "CREATE TABLE prefs (scope TEXT PRIMARY KEY NOT NULL, doc TEXT NOT NULL DEFAULT '{}')",
            "CREATE TABLE responses (id TEXT NOT NULL, collection TEXT NOT NULL, api TEXT NOT NULL, doc TEXT NOT NULL, created_at TEXT NOT NULL)",
            "CREATE TABLE cookies (key TEXT PRIMARY KEY NOT NULL, doc TEXT NOT NULL)",
            "CREATE TABLE server_copies (collection TEXT PRIMARY KEY NOT NULL, account TEXT NOT NULL, base INTEGER, unsynced INTEGER NOT NULL DEFAULT 0)",
            "CREATE TABLE folder_settings (folder TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, settings TEXT NOT NULL)",
            "CREATE TABLE project_settings (collection TEXT PRIMARY KEY NOT NULL, settings TEXT NOT NULL)",
            "CREATE TABLE environments (id TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, name TEXT NOT NULL, position INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE variable_environments (variable TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, environment TEXT NOT NULL)",
            "INSERT INTO cyberapi_meta (key, value) VALUES ('schema_version', '7')",
            r#"INSERT INTO cookies (key, doc) VALUES ('api.test	/	sid', '{"name":"sid","value":"legacy-shared","domain":"api.test","path":"/","expires":null,"secure":false,"httpOnly":false,"hostOnly":true}')"#,
        ],
    );

    let storage = open(&path).storage();
    pollster::block_on(async {
        let proj = storage
            .collections()
            .create(NewCollection {
                name: "Shop".into(),
                ..Default::default()
            })
            .await
            .expect("create project");
        let shared = storage
            .cookies()
            .list(CookieScope::Shared)
            .await
            .expect("shared cookies");
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].value, "legacy-shared");

        storage
            .cookies()
            .put(
                CookieScope::Project(proj.id.clone()),
                vec![Cookie {
                    name: "sid".into(),
                    value: "proj-only".into(),
                    domain: "api.test".into(),
                    path: "/".into(),
                    ..Default::default()
                }],
            )
            .await
            .expect("put project cookie");
        let shared_after = storage.cookies().list(CookieScope::Shared).await.expect("shared still");
        assert_eq!(shared_after[0].value, "legacy-shared");
        let proj_cookies = storage
            .cookies()
            .list(CookieScope::Project(proj.id))
            .await
            .expect("project cookies");
        assert_eq!(proj_cookies.len(), 1);
        assert_eq!(proj_cookies[0].value, "proj-only");
    });
}

#[test]
fn migrating_v10_adds_server_copies_base_config_and_tolerates_bad_json() {
    use cyberapi_core::AccountId;
    use cyberapi_core::sync::{CopyBinding, ProjectConfig};
    use cyberapi_store::ServerCopyStore as _;

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("v10.db");
    raw(
        &path,
        &[
            "CREATE TABLE cyberapi_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL DEFAULT '')",
            "CREATE TABLE api_collections (id TEXT PRIMARY KEY NOT NULL, name TEXT DEFAULT '', description TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '', revision INTEGER NOT NULL DEFAULT 0)",
            "CREATE TABLE api_folders (id TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, children TEXT DEFAULT '', name TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE api_settings (id TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, name TEXT DEFAULT '', category TEXT DEFAULT '', setting TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE variables (id TEXT PRIMARY KEY NOT NULL, category TEXT NOT NULL, collection TEXT NOT NULL, name TEXT DEFAULT '', value TEXT DEFAULT '', enabled TEXT DEFAULT '', created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE versions (id TEXT PRIMARY KEY NOT NULL, version TEXT NOT NULL, created_at TEXT DEFAULT '', updated_at TEXT DEFAULT '')",
            "CREATE TABLE top_orders (collection TEXT PRIMARY KEY NOT NULL, items TEXT NOT NULL DEFAULT '')",
            "CREATE TABLE prefs (scope TEXT PRIMARY KEY NOT NULL, doc TEXT NOT NULL DEFAULT '{}')",
            "CREATE TABLE responses (id TEXT NOT NULL, collection TEXT NOT NULL, api TEXT NOT NULL, doc TEXT NOT NULL, created_at TEXT NOT NULL, summary TEXT)",
            "CREATE TABLE cookies (collection TEXT NOT NULL DEFAULT '', key TEXT NOT NULL, doc TEXT NOT NULL, PRIMARY KEY (collection, key))",
            "CREATE TABLE server_copies (collection TEXT PRIMARY KEY NOT NULL, account TEXT NOT NULL, base INTEGER, unsynced INTEGER NOT NULL DEFAULT 0)",
            "CREATE TABLE folder_settings (folder TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, settings TEXT NOT NULL)",
            "CREATE TABLE project_settings (collection TEXT PRIMARY KEY NOT NULL, settings TEXT NOT NULL)",
            "CREATE TABLE environments (id TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, name TEXT NOT NULL, position INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)",
            "CREATE TABLE variable_environments (variable TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, environment TEXT NOT NULL)",
            "CREATE TABLE run_records (id TEXT PRIMARY KEY NOT NULL, collection TEXT NOT NULL, monitor_id TEXT, started_at TEXT NOT NULL, summary TEXT NOT NULL, doc TEXT NOT NULL)",
            "INSERT INTO cyberapi_meta (key, value) VALUES ('schema_version', '10')",
            "INSERT INTO server_copies (collection, account, base, unsynced) VALUES ('c1', 'alice', 4, 1)",
        ],
    );

    let store = open(&path);
    assert_eq!(
        raw_text(&path, "SELECT value FROM cyberapi_meta WHERE key = 'schema_version'"),
        [cyberapi_store_turso::SCHEMA_VERSION.to_string()]
    );
    pollster::block_on(async {
        let c1 = CollectionId::new("c1");
        assert_eq!(store.base_config(c1.clone()).await.expect("base"), None);
        let cfg = ProjectConfig {
            name: "Shop".into(),
            description: "Base".into(),
            ..Default::default()
        };
        store
            .set_base_config(c1.clone(), Some(cfg.clone()))
            .await
            .expect("set base");
        assert_eq!(
            store.base_config(c1.clone()).await.expect("read base"),
            Some(cfg.clone())
        );

        // Updating unsynced flag via bind preserves base_config.
        store
            .bind(CopyBinding {
                collection: c1.clone(),
                account: AccountId::new("alice"),
                base: Some(4),
                unsynced: false,
            })
            .await
            .expect("rebind");
        assert_eq!(store.base_config(c1.clone()).await.expect("preserved"), Some(cfg));
    });
    drop(store);

    // Malformed base_config JSON is handled tolerantly via json_valid without failing.
    raw(
        &path,
        &["UPDATE server_copies SET base_config = '{broken' WHERE collection = 'c1'"],
    );
    let reopened = open(&path);
    pollster::block_on(async {
        assert_eq!(
            reopened
                .base_config(CollectionId::new("c1"))
                .await
                .expect("malformed reads as None"),
            None
        );
    });
}
