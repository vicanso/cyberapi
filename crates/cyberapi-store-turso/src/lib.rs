//! The desktop's store (`docs/architecture.md` §4.3): every Store trait over
//! one turso file in the SQLite format, the Tauri app's tables kept as they
//! were so its `my_db.db` opens unchanged.
//!
//! One connection serves every call, one at a time: a desktop has one reader,
//! and a change that touches several rows runs in a transaction that either
//! lands whole or not at all.

#![forbid(unsafe_code)]

mod legacy;
mod rows;
mod run_records;
mod schema;
mod stores_aux;
mod stores_tree;

pub use legacy::{LegacyCopy, TAURI_IDENTIFIER, copy_legacy_data, tauri_data_dir};
pub use schema::CURRENT_VERSION as SCHEMA_VERSION;

use async_lock::Mutex;
use cyberapi_core::backup::Backup;
use cyberapi_core::model::{
    Collection, Environment, Folder, FolderSettings, ProjectSettings, Variable, legacy as columns,
};
use cyberapi_core::sync::ApiHead;
use cyberapi_core::tree::{TreeChange, TreeData};
use cyberapi_core::{CollectionId, EnvironmentId, ItemId, Timestamp, VariableId};
use cyberapi_store::rules::known_environment;
use cyberapi_store::{BackupStore, Entity, Storage, StoreError, StoreFuture};
use futures::channel::oneshot;
use rows::{API_COLUMNS, COLLECTION_COLUMNS, ENVIRONMENT_COLUMNS, FOLDER_COLUMNS, VARIABLE_COLUMNS};
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use turso::{Connection, IntoParams, Row};
use ulid::Ulid;

type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// F18: encrypts/decrypts sensitive string values stored in the local database
/// (secret variables, OAuth tokens, client certificate passwords).
/// `decrypt` returns `None` when a stored ciphertext cannot be decrypted (e.g.
/// lost master key), so the store treats that value as unset rather than failing.
pub trait ValueCipher: Send + Sync {
    fn encrypt(&self, plaintext: &str) -> String;
    fn decrypt(&self, stored: &str) -> Option<String>;
}

/// Stack given to the store's worker thread. On macOS, GPUI's background
/// executor runs on libdispatch worker threads with ~512 KB stacks (and no
/// Rust alternate signal stack), which turso's SQL parser and VDBE can
/// outgrow.
const WORKER_STACK: usize = 4 * 1024 * 1024;

type Job = Box<dyn FnOnce() + Send + 'static>;

#[derive(Clone)]
pub struct TursoStore {
    pub(crate) worker: Arc<Worker>,
}

pub(crate) struct Worker {
    pub(crate) inner: Option<Arc<Inner>>,
    jobs: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Closing `jobs` ends the worker loop after any job now running;
        // joining before dropping `inner` ensures the connection and file
        // lock are released before `drop(store)` returns.
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
        drop(self.inner.take());
    }
}

pub(crate) struct Inner {
    // Held for the connection's sake: it is the file the connection is to.
    _database: turso::Database,
    pub(crate) conn: Mutex<Connection>,
    clock: Clock,
    pub(crate) cipher: Option<Arc<dyn ValueCipher>>,
}

impl Inner {
    /// Through text and back: what is returned is exactly what a read of
    /// the row will give, to the second.
    pub(crate) fn now(&self) -> Timestamp {
        Timestamp::parse_lenient(&(self.clock)().to_rfc3339())
    }
}

pub(crate) fn backend(error: impl std::fmt::Display) -> StoreError {
    StoreError::backend(error)
}

/// How long a launch waits when the previous process still holds the file.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const LOCK_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// The previous process has not let go of the file yet (#46).
fn file_is_locked(error: &StoreError) -> bool {
    matches!(error, StoreError::Backend { message } if message.to_ascii_lowercase().contains("locked"))
}

impl TursoStore {
    /// Opens (or creates) the file and brings it to the current schema. Times
    /// are written in local time with their offset, as the old app wrote them.
    /// The parent directory is created (#41). A file another process still
    /// holds is tried again for a short while (#46).
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        Self::open_with_clock_and_cipher(path, || Timestamp::from_zoned(&jiff::ZonedDateTime::now()), None).await
    }

    /// F18: [`TursoStore::open`] with a [`ValueCipher`] that encrypts secret
    /// variables, OAuth tokens, and client certificate passwords at rest.
    pub async fn open_with_cipher(path: &Path, cipher: Arc<dyn ValueCipher>) -> Result<Self, StoreError> {
        Self::open_with_clock_and_cipher(
            path,
            || Timestamp::from_zoned(&jiff::ZonedDateTime::now()),
            Some(cipher),
        )
        .await
    }

    /// [`TursoStore::open`] with "now" read from `clock`, for tests that
    /// compare times.
    pub async fn open_with_clock(
        path: &Path,
        clock: impl Fn() -> Timestamp + Send + Sync + 'static,
    ) -> Result<Self, StoreError> {
        Self::open_with_clock_and_cipher(path, clock, None).await
    }

    async fn open_with_clock_and_cipher(
        path: &Path,
        clock: impl Fn() -> Timestamp + Send + Sync + 'static,
        cipher: Option<Arc<dyn ValueCipher>>,
    ) -> Result<Self, StoreError> {
        let clock: Clock = Arc::new(clock);
        let started = std::time::Instant::now();
        loop {
            match Self::open_file(path, clock.clone(), cipher.clone()).await {
                Ok(store) => return Ok(store),
                Err(error) if file_is_locked(&error) && started.elapsed() < LOCK_WAIT => {
                    std::thread::sleep(LOCK_PAUSE);
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// This store as every trait the layers above use.
    pub fn storage(&self) -> Storage {
        Storage::from_backend(Arc::new(self.clone()))
    }

    /// Opens `path`, creating its directory. One try: the lock is retried by
    /// [`TursoStore::open_with_clock`].
    async fn open_file(
        path: &Path,
        clock: Clock,
        cipher: Option<Arc<dyn ValueCipher>>,
    ) -> Result<TursoStore, StoreError> {
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|error| backend(format!("could not create {}: {error}", parent.display())))?;
        }
        let path = path
            .to_str()
            .ok_or_else(|| backend(format!("the database path is not UTF-8: {}", path.display())))?
            .to_owned();
        let (ready_tx, ready_rx) = oneshot::channel::<Result<Arc<Inner>, StoreError>>();
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let thread = thread::Builder::new()
            .name("cyberapi-turso".into())
            .stack_size(WORKER_STACK)
            .spawn(move || {
                let opened = pollster::block_on(async move {
                    let database = turso::Builder::new_local(&path).build().await.map_err(backend)?;
                    let mut conn = database.connect().map_err(backend)?;
                    schema::migrate(&mut conn).await?;
                    Ok(Arc::new(Inner {
                        _database: database,
                        conn: Mutex::new(conn),
                        clock,
                        cipher,
                    }))
                });
                let ok = opened.is_ok();
                if ready_tx.send(opened).is_err() || !ok {
                    return;
                }
                while let Ok(job) = jobs_rx.recv() {
                    job();
                }
            })
            .map_err(|error| backend(format!("could not start the store thread: {error}")))?;
        match ready_rx.await {
            Ok(Ok(inner)) => Ok(TursoStore {
                worker: Arc::new(Worker {
                    inner: Some(inner),
                    jobs: Some(jobs_tx),
                    thread: Some(thread),
                }),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err(backend("the store thread stopped while opening"))
            }
        }
    }

    /// Runs `work` with the connection to itself and "now", as a store future.
    pub(crate) fn run<T, F>(&self, work: impl FnOnce(Arc<Inner>, Timestamp) -> F + Send + 'static) -> StoreFuture<T>
    where
        F: Future<Output = Result<T, StoreError>> + Send + 'static,
        T: Send + 'static,
    {
        let worker = self.worker.clone();
        Box::pin(async move {
            let inner = worker
                .inner
                .as_ref()
                .ok_or_else(|| backend("the store worker has stopped"))?
                .clone();
            let jobs = worker
                .jobs
                .as_ref()
                .ok_or_else(|| backend("the store worker has stopped"))?;
            let (done_tx, done_rx) = oneshot::channel();
            jobs.send(Box::new(move || {
                let now = inner.now();
                let result = pollster::block_on(work(inner, now));
                let _ = done_tx.send(result);
            }))
            .map_err(|_| backend("the store worker has stopped"))?;
            done_rx.await.map_err(|_| backend("the store worker stopped"))?
        })
    }
}

pub(crate) async fn query_all<T>(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
    map: impl Fn(&Row) -> T,
) -> Result<Vec<T>, StoreError> {
    let mut rows = conn.query(sql, params).await.map_err(backend)?;
    let mut found = Vec::new();
    while let Some(row) = rows.next().await.map_err(backend)? {
        found.push(map(&row));
    }
    Ok(found)
}

pub(crate) async fn query_one<T>(
    conn: &Connection,
    sql: &str,
    params: impl IntoParams,
    map: impl Fn(&Row) -> T,
) -> Result<Option<T>, StoreError> {
    let mut rows = conn.query(sql, params).await.map_err(backend)?;
    Ok(rows.next().await.map_err(backend)?.map(|row| map(&row)))
}

pub(crate) async fn execute(conn: &Connection, sql: &str, params: impl IntoParams) -> Result<u64, StoreError> {
    conn.execute(sql, params).await.map_err(backend)
}

pub(crate) async fn get_collection(conn: &Connection, id: &CollectionId) -> Result<Collection, StoreError> {
    query_one(
        conn,
        &format!("SELECT {COLLECTION_COLUMNS} FROM api_collections WHERE id = ?1"),
        (id.as_str(),),
        rows::collection,
    )
    .await?
    .ok_or_else(|| StoreError::not_found(Entity::Collection, id))
}

pub(crate) async fn require_collection(conn: &Connection, id: &CollectionId) -> Result<(), StoreError> {
    get_collection(conn, id).await.map(|_| ())
}

/// A change to the project's content moves its `updated_at` (#21) and its
/// revision.
pub(crate) async fn touch(conn: &Connection, id: &CollectionId, now: Timestamp) -> Result<(), StoreError> {
    execute(
        conn,
        "UPDATE api_collections SET updated_at = ?1, revision = revision + 1 WHERE id = ?2",
        (now.to_rfc3339(), id.as_str()),
    )
    .await
    .map(|_| ())
}

/// The project's tree in store order: the order rows were inserted, which is
/// the order the old app read them in.
pub(crate) struct TreeFrame {
    pub(crate) folders: Vec<Folder>,
    pub(crate) top_order: Vec<ItemId>,
    pub(crate) settings: ProjectSettings,
}

pub(crate) async fn tree_frame(conn: &Connection, id: &CollectionId) -> Result<TreeFrame, StoreError> {
    let mut folders = query_all(
        conn,
        &format!("SELECT {FOLDER_COLUMNS} FROM api_folders WHERE collection = ?1 ORDER BY rowid"),
        (id.as_str(),),
        rows::folder,
    )
    .await?;
    let mut settings = folder_settings(conn, Some(id)).await?;
    for folder in &mut folders {
        if let Some(own) = settings.remove(folder.id.as_str()) {
            folder.settings = own;
        }
    }
    let top_order = query_one(
        conn,
        "SELECT items FROM top_orders WHERE collection = ?1",
        (id.as_str(),),
        |row| columns::parse_id_list(&rows::text(row, 0)),
    )
    .await?
    .unwrap_or_default();
    let settings = query_one(
        conn,
        "SELECT settings FROM project_settings WHERE collection = ?1",
        (id.as_str(),),
        |row| settings_of(&rows::text(row, 0)),
    )
    .await?
    .unwrap_or_default();
    Ok(TreeFrame {
        folders,
        top_order,
        settings,
    })
}

pub(crate) async fn tree_data(conn: &Connection, id: &CollectionId) -> Result<TreeData, StoreError> {
    let frame = tree_frame(conn, id).await?;
    let apis = query_all(
        conn,
        &format!("SELECT {API_COLUMNS} FROM api_settings WHERE collection = ?1 ORDER BY rowid"),
        (id.as_str(),),
        rows::api,
    )
    .await?;
    Ok(TreeData {
        folders: frame.folders,
        apis,
        top_order: frame.top_order,
        settings: frame.settings,
    })
}

pub(crate) async fn tree_skeleton(conn: &Connection, id: &CollectionId) -> Result<TreeData, StoreError> {
    let folders = query_all(
        conn,
        &format!("SELECT {FOLDER_COLUMNS} FROM api_folders WHERE collection = ?1 ORDER BY rowid"),
        (id.as_str(),),
        rows::folder,
    )
    .await?;
    let api_ids = query_all(
        conn,
        "SELECT id FROM api_settings WHERE collection = ?1 ORDER BY rowid",
        (id.as_str(),),
        |row| ItemId::new(rows::text(row, 0)),
    )
    .await?;
    let top_order = query_one(
        conn,
        "SELECT items FROM top_orders WHERE collection = ?1",
        (id.as_str(),),
        |row| columns::parse_id_list(&rows::text(row, 0)),
    )
    .await?
    .unwrap_or_default();
    Ok(TreeData::from_skeleton(folders, api_ids, top_order))
}

/// Method, URI, extractions, status and tags out of `setting`, not the rest of the request document.
pub(crate) async fn api_heads(conn: &Connection, id: &CollectionId) -> Result<Vec<ApiHead>, StoreError> {
    query_all(
        conn,
        "SELECT id, name, \
         CASE WHEN json_valid(setting) THEN json_extract(setting, '$.method') ELSE '' END, \
         CASE WHEN json_valid(setting) THEN json_extract(setting, '$.uri') ELSE '' END, \
         updated_at, \
         CASE WHEN json_valid(setting) THEN COALESCE(json_extract(setting, '$.extractions'), '') ELSE '' END, \
         CASE WHEN json_valid(setting) THEN COALESCE(json_extract(setting, '$.status'), '') ELSE '' END, \
         CASE WHEN json_valid(setting) THEN COALESCE(json_extract(setting, '$.tags'), '') ELSE '' END \
         FROM api_settings WHERE collection = ?1 ORDER BY rowid",
        (id.as_str(),),
        rows::api_head,
    )
    .await
}

/// A `settings` column (#66); one that cannot be read is none, as an
/// unreadable request is an empty one.
fn settings_of<T: DeserializeOwned + Default>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_default()
}

/// The folders' settings by folder id: one project's, or every one's.
async fn folder_settings(
    conn: &Connection,
    collection: Option<&CollectionId>,
) -> Result<HashMap<String, FolderSettings>, StoreError> {
    let read = |row: &Row| (rows::text(row, 0), settings_of(&rows::text(row, 1)));
    let found = match collection {
        Some(id) => {
            query_all(
                conn,
                "SELECT folder, settings FROM folder_settings WHERE collection = ?1",
                (id.as_str(),),
                read,
            )
            .await?
        }
        None => query_all(conn, "SELECT folder, settings FROM folder_settings", (), read).await?,
    };
    Ok(found.into_iter().collect())
}

/// What a folder sets (#66): a row while it sets something, none after.
pub(crate) async fn write_folder_settings(
    conn: &Connection,
    collection: &CollectionId,
    folder: &ItemId,
    settings: &FolderSettings,
) -> Result<(), StoreError> {
    if settings.is_empty() {
        execute(
            conn,
            "DELETE FROM folder_settings WHERE folder = ?1",
            (folder.as_str(),),
        )
        .await?;
    } else {
        let json = serde_json::to_string(settings).map_err(backend)?;
        execute(
            conn,
            "INSERT INTO folder_settings (folder, collection, settings) VALUES (?1, ?2, ?3)
             ON CONFLICT (folder) DO UPDATE SET collection = excluded.collection, settings = excluded.settings",
            (folder.as_str(), collection.as_str(), json),
        )
        .await?;
    }
    Ok(())
}

/// Which named environment each variable is in (#61), by variable id: one
/// project's, or every one's.
pub(crate) async fn variable_environments(
    conn: &Connection,
    collection: Option<&CollectionId>,
) -> Result<HashMap<String, EnvironmentId>, StoreError> {
    let read = |row: &Row| (rows::text(row, 0), EnvironmentId::new(rows::text(row, 1)));
    let found = match collection {
        Some(id) => {
            query_all(
                conn,
                "SELECT variable, environment FROM variable_environments WHERE collection = ?1",
                (id.as_str(),),
                read,
            )
            .await?
        }
        None => {
            query_all(
                conn,
                "SELECT variable, environment FROM variable_environments",
                (),
                read,
            )
            .await?
        }
    };
    Ok(found.into_iter().collect())
}

/// Variables as read from their table, each with its environment.
pub(crate) fn in_environments(
    variables: Vec<Option<Variable>>,
    environments: &HashMap<String, EnvironmentId>,
) -> Vec<Variable> {
    variables
        .into_iter()
        .flatten()
        .map(|variable| Variable {
            environment: environments.get(variable.id.as_str()).cloned(),
            ..variable
        })
        .collect()
}

/// Which environment a variable is in (#61): a row while it is in one.
pub(crate) async fn write_variable_environment(
    conn: &Connection,
    collection: &CollectionId,
    variable: &VariableId,
    environment: Option<&EnvironmentId>,
) -> Result<(), StoreError> {
    execute(
        conn,
        "DELETE FROM variable_environments WHERE variable = ?1",
        (variable.as_str(),),
    )
    .await?;
    if let Some(environment) = environment {
        execute(
            conn,
            "INSERT INTO variable_environments (variable, collection, environment) VALUES (?1, ?2, ?3)",
            (variable.as_str(), collection.as_str(), environment.as_str()),
        )
        .await?;
    }
    Ok(())
}

/// A project's named environments, in its order.
pub(crate) async fn environments_of(
    conn: &Connection,
    collection: &CollectionId,
) -> Result<Vec<Environment>, StoreError> {
    query_all(
        conn,
        &format!("SELECT {ENVIRONMENT_COLUMNS} FROM environments WHERE collection = ?1 ORDER BY position, rowid"),
        (collection.as_str(),),
        rows::environment,
    )
    .await
}

/// Writes `environments` as `collection`'s, in their order.
pub(crate) async fn insert_environments(
    conn: &Connection,
    collection: &CollectionId,
    environments: &[Environment],
) -> Result<(), StoreError> {
    for (position, environment) in environments.iter().enumerate() {
        execute(
            conn,
            "INSERT INTO environments (id, collection, name, position, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            (
                environment.id.as_str(),
                collection.as_str(),
                environment.name.as_str(),
                i64::try_from(position).unwrap_or(i64::MAX),
                environment.created_at.to_rfc3339(),
                environment.updated_at.to_rfc3339(),
            ),
        )
        .await?;
    }
    Ok(())
}

/// `id`, if any, is one of `collection`'s environments.
pub(crate) async fn require_environment(
    conn: &Connection,
    collection: &CollectionId,
    id: Option<&EnvironmentId>,
) -> Result<(), StoreError> {
    match id {
        Some(id) => known_environment(&environments_of(conn, collection).await?, id),
        None => Ok(()),
    }
}

/// What a project sets (#66), as [`write_folder_settings`].
pub(crate) async fn write_project_settings(
    conn: &Connection,
    collection: &CollectionId,
    settings: &ProjectSettings,
) -> Result<(), StoreError> {
    if settings.is_empty() {
        execute(
            conn,
            "DELETE FROM project_settings WHERE collection = ?1",
            (collection.as_str(),),
        )
        .await?;
    } else {
        let json = serde_json::to_string(settings).map_err(backend)?;
        execute(
            conn,
            "INSERT INTO project_settings (collection, settings) VALUES (?1, ?2)
             ON CONFLICT (collection) DO UPDATE SET settings = excluded.settings",
            (collection.as_str(), json),
        )
        .await?;
    }
    Ok(())
}

/// Writes the lists a plan changed.
pub(crate) async fn write_change(
    conn: &Connection,
    collection: &CollectionId,
    change: &TreeChange,
) -> Result<(), StoreError> {
    for (id, children) in &change.folders {
        execute(
            conn,
            "UPDATE api_folders SET children = ?1 WHERE id = ?2 AND collection = ?3",
            (columns::join_id_list(children), id.as_str(), collection.as_str()),
        )
        .await?;
    }
    if let Some(top_order) = &change.top_order {
        execute(
            conn,
            "INSERT INTO top_orders (collection, items) VALUES (?1, ?2)
             ON CONFLICT (collection) DO UPDATE SET items = excluded.items",
            (collection.as_str(), columns::join_id_list(top_order)),
        )
        .await?;
    }
    Ok(())
}

pub(crate) fn workspace_scope(collection: &CollectionId) -> String {
    format!("workspace/{collection}")
}

/// C4: the reader's OAuth tokens, a document beside their settings.
pub(crate) const OAUTH_SCOPE: &str = "oauth-tokens";

/// D3: the reader's values of a project's secret variables.
pub(crate) fn secrets_scope(collection: &CollectionId) -> String {
    format!("secrets/{collection}")
}

/// A5 / ADR 0003: the reader's persisted session runtime variables.
pub(crate) fn runtime_scope(collection: &CollectionId) -> String {
    format!("runtime/{collection}")
}

pub(crate) fn decrypt_map_values<K: Ord>(map: &mut BTreeMap<K, String>, cipher: Option<&dyn ValueCipher>) {
    let Some(cipher) = cipher else { return };
    map.retain(|_, value| {
        if value.is_empty() {
            return true;
        }
        match cipher.decrypt(value) {
            Some(plain) => {
                *value = plain;
                true
            }
            None => false,
        }
    });
}

pub(crate) fn encrypt_map_values<K>(map: &mut BTreeMap<K, String>, cipher: Option<&dyn ValueCipher>) {
    let Some(cipher) = cipher else { return };
    for value in map.values_mut() {
        if !value.is_empty() {
            *value = cipher.encrypt(value);
        }
    }
}

/// A stored document, or its defaults when there is none or it cannot be
/// read: a reader's preferences are not worth failing a launch over.
pub(crate) async fn read_doc<T: DeserializeOwned + Default>(conn: &Connection, scope: &str) -> Result<T, StoreError> {
    let doc = query_one(conn, "SELECT doc FROM prefs WHERE scope = ?1", (scope,), |row| {
        rows::text(row, 0)
    })
    .await?;
    Ok(doc.and_then(|doc| serde_json::from_str(&doc).ok()).unwrap_or_default())
}

pub(crate) async fn write_doc(conn: &Connection, scope: &str, doc: &impl serde::Serialize) -> Result<(), StoreError> {
    let doc = serde_json::to_string(doc).map_err(backend)?;
    execute(
        conn,
        "INSERT INTO prefs (scope, doc) VALUES (?1, ?2) ON CONFLICT (scope) DO UPDATE SET doc = excluded.doc",
        (scope, doc),
    )
    .await
    .map(|_| ())
}

pub(crate) fn new_id() -> String {
    Ulid::generate().to_string()
}

impl BackupStore for TursoStore {
    fn snapshot(&self) -> StoreFuture<Backup> {
        self.run(|inner, _| async move {
            let conn = inner.conn.lock().await;
            let collections = query_all(
                &conn,
                &format!("SELECT {COLLECTION_COLUMNS} FROM api_collections ORDER BY rowid"),
                (),
                rows::collection,
            )
            .await?;
            let mut folders = query_all(
                &conn,
                &format!("SELECT {FOLDER_COLUMNS} FROM api_folders ORDER BY rowid"),
                (),
                rows::folder,
            )
            .await?;
            let mut settings = folder_settings(&conn, None).await?;
            for folder in &mut folders {
                if let Some(own) = settings.remove(folder.id.as_str()) {
                    folder.settings = own;
                }
            }
            let project_settings = query_all(
                &conn,
                "SELECT collection, settings FROM project_settings ORDER BY rowid",
                (),
                |row| (CollectionId::new(rows::text(row, 0)), settings_of(&rows::text(row, 1))),
            )
            .await?;
            let apis = query_all(
                &conn,
                &format!("SELECT {API_COLUMNS} FROM api_settings ORDER BY rowid"),
                (),
                rows::api,
            )
            .await?;
            let variables = query_all(
                &conn,
                &format!("SELECT {VARIABLE_COLUMNS} FROM variables ORDER BY rowid"),
                (),
                rows::variable,
            )
            .await?;
            let variables = in_environments(variables, &variable_environments(&conn, None).await?);
            let environments = query_all(
                &conn,
                &format!("SELECT {ENVIRONMENT_COLUMNS} FROM environments ORDER BY collection, position, rowid"),
                (),
                rows::environment,
            )
            .await?;
            let top_orders = query_all(
                &conn,
                "SELECT collection, items FROM top_orders ORDER BY rowid",
                (),
                |row| {
                    (
                        CollectionId::new(rows::text(row, 0)),
                        columns::parse_id_list(&rows::text(row, 1)),
                    )
                },
            )
            .await?;
            Ok(Backup {
                collections,
                folders,
                apis,
                variables,
                top_orders,
                project_settings,
                environments,
            })
        })
    }

    fn restore(&self, backup: Backup) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            for table in [
                "api_collections",
                "api_folders",
                "folder_settings",
                "project_settings",
                "environments",
                "variable_environments",
                "api_settings",
                "variables",
                "top_orders",
                "responses",
                "run_records",
            ] {
                execute(&tx, &format!("DELETE FROM {table}"), ()).await?;
            }
            for c in &backup.collections {
                execute(
                    &tx,
                    "INSERT INTO api_collections (id, name, description, created_at, updated_at, revision)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    (
                        c.id.as_str(),
                        c.name.as_str(),
                        c.description.as_str(),
                        c.created_at.to_rfc3339(),
                        c.updated_at.to_rfc3339(),
                        i64::try_from(c.revision).unwrap_or_default(),
                    ),
                )
                .await?;
            }
            for f in &backup.folders {
                execute(
                    &tx,
                    "INSERT INTO api_folders (id, collection, children, name, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    (
                        f.id.as_str(),
                        f.collection.as_str(),
                        columns::join_id_list(&f.children),
                        f.name.as_str(),
                        f.created_at.to_rfc3339(),
                        f.updated_at.to_rfc3339(),
                    ),
                )
                .await?;
                write_folder_settings(&tx, &f.collection, &f.id, &f.settings).await?;
            }
            for (collection, settings) in &backup.project_settings {
                write_project_settings(&tx, collection, settings).await?;
            }
            for a in &backup.apis {
                execute(
                    &tx,
                    "INSERT INTO api_settings (id, collection, name, category, setting, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'http', ?4, ?5, ?6)",
                    (
                        a.id.as_str(),
                        a.collection.as_str(),
                        a.name.as_str(),
                        a.request.to_json(),
                        a.created_at.to_rfc3339(),
                        a.updated_at.to_rfc3339(),
                    ),
                )
                .await?;
            }
            for v in &backup.variables {
                execute(
                    &tx,
                    "INSERT INTO variables (id, category, collection, name, value, enabled, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    (
                        v.id.as_str(),
                        v.category.as_str(),
                        v.collection.as_str(),
                        v.name.as_str(),
                        v.value.as_str(),
                        if v.enabled { "1" } else { "0" },
                        v.created_at.to_rfc3339(),
                        v.updated_at.to_rfc3339(),
                    ),
                )
                .await?;
                write_variable_environment(&tx, &v.collection, &v.id, v.environment.as_ref()).await?;
            }
            let mut by_project: BTreeMap<&CollectionId, Vec<Environment>> = BTreeMap::new();
            for environment in &backup.environments {
                by_project
                    .entry(&environment.collection)
                    .or_default()
                    .push(environment.clone());
            }
            for (collection, environments) in by_project {
                insert_environments(&tx, collection, &environments).await?;
            }
            for (collection, items) in &backup.top_orders {
                execute(
                    &tx,
                    "INSERT INTO top_orders (collection, items) VALUES (?1, ?2)",
                    (collection.as_str(), columns::join_id_list(items)),
                )
                .await?;
            }
            tx.commit().await.map_err(backend)
        })
    }
}

#[cfg(feature = "conformance")]
impl cyberapi_store::conformance::Probe for TursoStore {
    fn rows_of(&self, collection: CollectionId) -> StoreFuture<usize> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let id = collection.as_str();
            let mut total = 0;
            for (sql, key) in [
                ("SELECT count(*) FROM api_collections WHERE id = ?1", id.to_string()),
                ("SELECT count(*) FROM api_folders WHERE collection = ?1", id.to_string()),
                (
                    "SELECT count(*) FROM api_settings WHERE collection = ?1",
                    id.to_string(),
                ),
                ("SELECT count(*) FROM variables WHERE collection = ?1", id.to_string()),
                ("SELECT count(*) FROM top_orders WHERE collection = ?1", id.to_string()),
                (
                    "SELECT count(*) FROM folder_settings WHERE collection = ?1",
                    id.to_string(),
                ),
                (
                    "SELECT count(*) FROM project_settings WHERE collection = ?1",
                    id.to_string(),
                ),
                (
                    "SELECT count(*) FROM environments WHERE collection = ?1",
                    id.to_string(),
                ),
                (
                    "SELECT count(*) FROM variable_environments WHERE collection = ?1",
                    id.to_string(),
                ),
                ("SELECT count(*) FROM responses WHERE collection = ?1", id.to_string()),
                ("SELECT count(*) FROM run_records WHERE collection = ?1", id.to_string()),
                ("SELECT count(*) FROM cookies WHERE collection = ?1", id.to_string()),
                (
                    "SELECT count(*) FROM prefs WHERE scope = ?1",
                    workspace_scope(&collection),
                ),
                (
                    "SELECT count(*) FROM prefs WHERE scope = ?1",
                    secrets_scope(&collection),
                ),
                (
                    "SELECT count(*) FROM prefs WHERE scope = ?1",
                    runtime_scope(&collection),
                ),
            ] {
                let count = query_one(&conn, sql, (key,), |row| rows::text(row, 0)).await?;
                total += count.and_then(|count| count.parse::<usize>().ok()).unwrap_or(0);
            }
            Ok(total)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_database_is_recognized() {
        assert!(file_is_locked(&StoreError::backend(
            "File is locked by another process"
        )));
        assert!(file_is_locked(&StoreError::backend("database is locked")));
        assert!(!file_is_locked(&StoreError::backend(
            "I/O error (open): entity not found"
        )));
        assert!(!file_is_locked(&StoreError::NameRequired));
    }
}
