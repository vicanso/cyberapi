//! Database session-scoped advisory locks for multi-replica bridge coordination.
//!
//! Shared between G9 (`LeaderKey::GIT_MIRROR`) and G7 (`LeaderKey::SCHEDULER`).
//! Each held lock owns a dedicated connection outside `SqlStore::pool` so
//! holding leadership never starves request handlers, and dropping the guard
//! closes the connection to release the session lock automatically.

use crate::sql::{self, Dialect};
use crate::{SqlStore, db};
use cyberapi_store::StoreError;
use sqlx::{AnyConnection, Connection as _, Row as _};

/// Advisory lock identifiers across PostgreSQL (`bigint`) and MySQL (`GET_LOCK` name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeaderKey {
    pub pg_key: i64,
    pub mysql_name: &'static str,
}

impl LeaderKey {
    /// G9: singleton leader for the background git mirror push worker.
    pub const GIT_MIRROR: Self = Self {
        pg_key: 0x4359_4245_525f_4739,
        mysql_name: "cyberapi:git_mirror",
    };

    /// G7: singleton leader for scheduled monitoring execution.
    pub const SCHEDULER: Self = Self {
        pg_key: 0x4359_4245_525f_4737,
        mysql_name: "cyberapi:scheduler",
    };

    /// Singleton leader for bridge-side scheduled OpenAPI / source auto-sync.
    pub const SOURCE_SYNC: Self = Self {
        pg_key: 0x4359_4245_525f_5353,
        mysql_name: "cyberapi:source_sync",
    };
}

/// Active session-scoped database advisory lock.
pub struct LeaderGuard {
    conn: AnyConnection,
    dialect: Dialect,
    key: LeaderKey,
}

impl LeaderGuard {
    /// Verifies the underlying DB session is still alive and holding the lock.
    pub async fn ping(&mut self) -> bool {
        self.conn.ping().await.is_ok()
    }

    /// Explicitly unlocks and closes the dedicated session connection.
    pub async fn release(mut self) -> Result<(), StoreError> {
        let query = match self.dialect {
            Dialect::Postgres => sqlx::query(self.dialect.pick(&sql::LEADER_UNLOCK)).bind(self.key.pg_key),
            Dialect::MySql => sqlx::query(self.dialect.pick(&sql::LEADER_UNLOCK)).bind(self.key.mysql_name),
        };
        let _ = query.fetch_optional(&mut self.conn).await;
        self.conn.close().await.map_err(db)
    }
}

impl SqlStore {
    /// Attempts to become the leader for `key` on a dedicated connection.
    /// Returns `Ok(None)` without retaining a connection when another replica holds the lock.
    pub async fn try_acquire_leader(&self, key: LeaderKey) -> Result<Option<LeaderGuard>, StoreError> {
        let mut conn = AnyConnection::connect(&self.url).await.map_err(db)?;
        let row = match self.dialect {
            Dialect::Postgres => sqlx::query(self.dialect.pick(&sql::LEADER_TRY_LOCK))
                .bind(key.pg_key)
                .fetch_one(&mut conn)
                .await
                .map_err(db)?,
            Dialect::MySql => sqlx::query(self.dialect.pick(&sql::LEADER_TRY_LOCK))
                .bind(key.mysql_name)
                .fetch_one(&mut conn)
                .await
                .map_err(db)?,
        };
        let acquired = row.try_get::<i64, _>(0).map_err(db)? != 0;
        if acquired {
            Ok(Some(LeaderGuard {
                conn,
                dialect: self.dialect,
                key,
            }))
        } else {
            let _ = conn.close().await;
            Ok(None)
        }
    }
}
