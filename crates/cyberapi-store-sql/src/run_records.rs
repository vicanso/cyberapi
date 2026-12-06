//! A12 / G7: manual runner and scheduled monitor run records on the server.

use crate::scoped::Scoped;
use crate::sql;
use crate::{SqlStore, db, new_id, now, rows};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::run_record::{MANUAL_RUN_LIMIT, RunRecord, RunTrigger};
use cyberapi_core::{CollectionId, Timestamp};
use cyberapi_store::{Entity, RunRecordStore, StoreError, StoreFuture};
use sqlx::Row as _;

impl RunRecordStore for Scoped {
    fn add(&self, mut record: RunRecord, keep: usize) -> StoreFuture<RunRecord> {
        self.run(move |this| async move {
            let keep = keep.clamp(1, MANUAL_RUN_LIMIT);
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &record.collection, CollectionRole::Viewer)
                .await?;
            let by = sqlx::query(this.dialect.sql(sql::ACCOUNT_INFO))
                .bind(this.account())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?
                .map(|row| rows::text(&row, 1))
                .transpose()?
                .unwrap_or_default();
            record.id = new_id();
            if record.started_at == Timestamp::default() {
                record.started_at = now();
            }
            record.trigger = RunTrigger::Manual { by };
            record.recount();
            let doc = serde_json::to_string(&record).map_err(db)?;
            let summary = serde_json::to_string(&record.clone().summary()).map_err(db)?;
            let collection = record.collection.as_str().to_string();
            let account = this.account();
            sqlx::query(this.dialect.sql(sql::RUN_RECORD_INSERT))
                .bind(record.id.clone())
                .bind(collection.clone())
                .bind(Some(account.clone()))
                .bind(None::<String>)
                .bind(record.started_at.to_rfc3339())
                .bind(summary)
                .bind(doc)
                .execute(&mut *tx)
                .await
                .map_err(db)?;

            let oldest_kept = sqlx::query(this.dialect.sql(sql::RUN_RECORD_MANUAL_OLDEST_KEPT))
                .bind(collection.clone())
                .bind(account.clone())
                .bind(keep as i64 - 1)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?;
            if let Some(row) = oldest_kept {
                sqlx::query(this.dialect.sql(sql::RUN_RECORDS_MANUAL_TRIM))
                    .bind(collection)
                    .bind(account)
                    .bind(row.try_get::<i64, _>(0).map_err(db)?)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            tx.commit().await.map_err(db)?;
            Ok(record)
        })
    }

    fn summaries(&self, collection: CollectionId, monitor: Option<String>) -> StoreFuture<Vec<RunRecord>> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let found = match monitor {
                None => sqlx::query(this.dialect.sql(sql::RUN_RECORDS_SUMMARIES_OF))
                    .bind(collection.as_str().to_string())
                    .bind(this.account())
                    .fetch_all(&mut *conn)
                    .await
                    .map_err(db)?,
                Some(mid) => sqlx::query(this.dialect.sql(sql::RUN_RECORDS_MONITOR_SUMMARIES_OF))
                    .bind(collection.as_str().to_string())
                    .bind(mid)
                    .fetch_all(&mut *conn)
                    .await
                    .map_err(db)?,
            };
            found
                .iter()
                .map(|row| serde_json::from_str(&rows::text(row, 0)?).map_err(db))
                .collect()
        })
    }

    fn get(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let row = sqlx::query(this.dialect.sql(sql::RUN_RECORD_GET))
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .bind(this.account())
                .fetch_optional(&mut *conn)
                .await
                .map_err(db)?;
            match row {
                Some(row) => serde_json::from_str(&rows::text(&row, 0)?).map_err(db),
                None => Err(StoreError::NotFound {
                    what: Entity::RunRecord,
                    id,
                }),
            }
        })
    }
}

impl SqlStore {
    /// G7: inserts one scheduled monitor run record and trims older records for
    /// that monitor beyond `keep`.
    pub async fn add_monitor_run(&self, mut record: RunRecord, keep: usize) -> Result<RunRecord, StoreError> {
        let Some(monitor_id) = record.trigger.monitor_id().map(str::to_string) else {
            return Err(StoreError::backend("monitor run record is missing a monitor id"));
        };
        let keep = keep.max(1);
        let mut tx = self.pool.begin().await.map_err(db)?;
        let collection = record.collection.as_str().to_string();
        let exists = sqlx::query(self.dialect.sql(sql::COLLECTION_EXISTS))
            .bind(collection.clone())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
        if exists.is_none() {
            return Err(StoreError::not_found(Entity::Collection, &record.collection));
        }
        record.id = new_id();
        if record.started_at == Timestamp::default() {
            record.started_at = now();
        }
        record.recount();
        let doc = serde_json::to_string(&record).map_err(db)?;
        let summary = serde_json::to_string(&record.clone().summary()).map_err(db)?;
        sqlx::query(self.dialect.sql(sql::RUN_RECORD_INSERT))
            .bind(record.id.clone())
            .bind(collection.clone())
            .bind(None::<String>)
            .bind(Some(monitor_id.clone()))
            .bind(record.started_at.to_rfc3339())
            .bind(summary)
            .bind(doc)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let oldest_kept = sqlx::query(self.dialect.sql(sql::RUN_RECORD_MONITOR_OLDEST_KEPT))
            .bind(collection.clone())
            .bind(monitor_id.clone())
            .bind(keep as i64 - 1)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
        if let Some(row) = oldest_kept {
            sqlx::query(self.dialect.sql(sql::RUN_RECORDS_MONITOR_TRIM))
                .bind(collection)
                .bind(monitor_id)
                .bind(row.try_get::<i64, _>(0).map_err(db)?)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(record)
    }
}
