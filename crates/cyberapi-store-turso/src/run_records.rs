//! A12: persisted run records in the local Turso database.

use crate::{TursoStore, backend, execute, new_id, query_all, query_one, require_collection, rows};
use cyberapi_core::Timestamp;
use cyberapi_core::run_record::RunRecord;
use cyberapi_store::{Entity, RunRecordStore, StoreError, StoreFuture};

impl RunRecordStore for TursoStore {
    fn add(&self, mut record: RunRecord, keep: usize) -> StoreFuture<RunRecord> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &record.collection).await?;
            record.id = new_id();
            if record.started_at == Timestamp::default() {
                record.started_at = now;
            }
            record.recount();
            let monitor_id = record.trigger.monitor_id().map(str::to_string);
            let doc = serde_json::to_string(&record).map_err(backend)?;
            let summary = serde_json::to_string(&record.clone().summary()).map_err(backend)?;
            let collection = record.collection.as_str();
            execute(
                &tx,
                "INSERT INTO run_records (id, collection, monitor_id, started_at, summary, doc)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (
                    record.id.as_str(),
                    collection,
                    monitor_id.as_deref(),
                    record.started_at.to_rfc3339(),
                    summary,
                    doc,
                ),
            )
            .await?;

            let offset = keep.max(1) - 1;
            let oldest_rowid = match monitor_id.as_deref() {
                None => {
                    query_one(
                        &tx,
                        &format!(
                            "SELECT rowid FROM run_records WHERE collection = ?1 AND monitor_id IS NULL
                         ORDER BY rowid DESC LIMIT 1 OFFSET {offset}"
                        ),
                        (collection,),
                        |row| rows::text(row, 0),
                    )
                    .await?
                }
                Some(mid) => {
                    query_one(
                        &tx,
                        &format!(
                            "SELECT rowid FROM run_records WHERE collection = ?1 AND monitor_id = ?2
                         ORDER BY rowid DESC LIMIT 1 OFFSET {offset}"
                        ),
                        (collection, mid),
                        |row| rows::text(row, 0),
                    )
                    .await?
                }
            };
            if let Some(rowid) = oldest_rowid.and_then(|val| val.parse::<i64>().ok()) {
                match monitor_id.as_deref() {
                    None => {
                        execute(
                            &tx,
                            "DELETE FROM run_records WHERE collection = ?1 AND monitor_id IS NULL AND rowid < ?2",
                            (collection, rowid),
                        )
                        .await?;
                    }
                    Some(mid) => {
                        execute(
                            &tx,
                            "DELETE FROM run_records WHERE collection = ?1 AND monitor_id = ?2 AND rowid < ?3",
                            (collection, mid, rowid),
                        )
                        .await?;
                    }
                }
            }
            tx.commit().await.map_err(backend)?;
            Ok(record)
        })
    }

    fn summaries(
        &self,
        collection: cyberapi_core::CollectionId,
        monitor: Option<String>,
    ) -> StoreFuture<Vec<RunRecord>> {
        self.run(move |inner, _| async move {
            let docs =
                {
                    let conn = inner.conn.lock().await;
                    require_collection(&conn, &collection).await?;
                    match monitor.as_deref() {
                    None => query_all(
                        &conn,
                        "SELECT summary FROM run_records WHERE collection = ?1 ORDER BY rowid DESC",
                        (collection.as_str(),),
                        |row| rows::text(row, 0),
                    )
                    .await?,
                    Some(mid) => query_all(
                        &conn,
                        "SELECT summary FROM run_records WHERE collection = ?1 AND monitor_id = ?2 ORDER BY rowid DESC",
                        (collection.as_str(), mid),
                        |row| rows::text(row, 0),
                    )
                    .await?,
                }
                };
            docs.iter()
                .map(|doc| serde_json::from_str(doc).map_err(backend))
                .collect()
        })
    }

    fn get(&self, collection: cyberapi_core::CollectionId, id: String) -> StoreFuture<RunRecord> {
        self.run(move |inner, _| async move {
            let doc = {
                let conn = inner.conn.lock().await;
                require_collection(&conn, &collection).await?;
                query_one(
                    &conn,
                    "SELECT doc FROM run_records WHERE collection = ?1 AND id = ?2",
                    (collection.as_str(), id.as_str()),
                    |row| rows::text(row, 0),
                )
                .await?
            };
            match doc {
                Some(doc) => serde_json::from_str(&doc).map_err(backend),
                None => Err(StoreError::NotFound {
                    what: Entity::RunRecord,
                    id,
                }),
            }
        })
    }
}
