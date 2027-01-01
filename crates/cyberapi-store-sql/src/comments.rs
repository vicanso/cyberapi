//! #11: SQL persistence for per-API comments and `@username` mentions.

use crate::scoped::Scoped;
use crate::{SqlStore, db, new_id, now, rows, sql};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::comments::{
    ApiComment, CommentBodyError, CommentMention, MentionAccount, NewComment, parse_mentions, validate_comment_body,
};
use cyberapi_core::{AccountId, CollectionId, ItemId, Timestamp};
use cyberapi_store::{CommentStore, Entity, Refusal, StoreError, StoreFuture};
use sqlx::{AnyConnection, Row as _};
use std::collections::BTreeMap;
use std::sync::Arc;

impl SqlStore {
    /// #11: one account's view of per-API comments and `@username` mentions.
    pub fn comments(&self, account: AccountId) -> Arc<dyn CommentStore> {
        Arc::new(Scoped::new(self.clone(), account))
    }
}

impl Scoped {
    async fn require_api_in_collection(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        api: &ItemId,
    ) -> Result<(), StoreError> {
        let found = sqlx::query(self.dialect.sql(sql::API_EXISTS))
            .bind(collection.as_str().to_string())
            .bind(api.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?;
        if found.is_none() {
            return Err(StoreError::not_found(Entity::Api, api));
        }
        Ok(())
    }

    async fn mentionable_in(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<Vec<MentionAccount>, StoreError> {
        let cid = collection.as_str().to_string();
        let rows_found = sqlx::query(self.dialect.sql(sql::COLLECTION_MENTIONABLE_ACCOUNTS))
            .bind(cid.clone())
            .bind(cid.clone())
            .bind(cid)
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
        let mut out = Vec::with_capacity(rows_found.len());
        for row in rows_found {
            out.push(MentionAccount {
                id: AccountId::new(rows::text(&row, 0)?),
                name: rows::text(&row, 1)?,
                display_name: rows::text(&row, 2)?,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }

    pub(crate) async fn actor_identity(&self, conn: &mut AnyConnection) -> Result<(String, String), StoreError> {
        let row = sqlx::query(self.dialect.sql(sql::ACCOUNT_INFO))
            .bind(self.account())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .ok_or_else(|| StoreError::not_found(Entity::Account, &self.account))?;
        Ok((rows::text(&row, 1)?, rows::text(&row, 2)?))
    }
}

impl CommentStore for Scoped {
    fn list_comments(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<ApiComment>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.require_api_in_collection(&mut conn, &collection, &api).await?;
            let found = sqlx::query(this.dialect.sql(sql::API_COMMENTS_OF_API))
                .bind(collection.as_str().to_string())
                .bind(api.as_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            found
                .into_iter()
                .map(|row| {
                    let mentions_raw = rows::text(&row, 7)?;
                    let mentions: Vec<String> = serde_json::from_str(&mentions_raw).unwrap_or_default();
                    Ok(ApiComment {
                        id: rows::text(&row, 0)?,
                        collection: CollectionId::new(rows::text(&row, 1)?),
                        api: ItemId::new(rows::text(&row, 2)?),
                        author: AccountId::new(rows::text(&row, 3)?),
                        author_name: rows::text(&row, 4)?,
                        author_display_name: rows::text(&row, 5)?,
                        body: rows::text(&row, 6)?,
                        mentions,
                        created_at: rows::time(&row, 8)?,
                    })
                })
                .collect()
        })
    }

    fn comment_counts(&self, collection: CollectionId) -> StoreFuture<BTreeMap<ItemId, u32>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let found = sqlx::query(this.dialect.sql(sql::API_COMMENT_COUNTS))
                .bind(collection.as_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            let mut counts = BTreeMap::new();
            for row in found {
                let api = ItemId::new(rows::text(&row, 0)?);
                let count = u32::try_from(row.try_get::<i64, _>(1).map_err(db)?).unwrap_or(u32::MAX);
                if count > 0 {
                    counts.insert(api, count);
                }
            }
            Ok(counts)
        })
    }

    fn add_comment(&self, input: NewComment) -> StoreFuture<ApiComment> {
        self.run(|this| async move {
            let body = validate_comment_body(&input.body).map_err(|err| StoreError::Refused {
                reason: match err {
                    CommentBodyError::Empty => Refusal::CommentEmpty,
                    CommentBodyError::TooLong => Refusal::CommentTooLong,
                },
            })?;
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &input.collection, CollectionRole::Viewer).await?;
            this.require_api_in_collection(&mut tx, &input.collection, &input.api)
                .await?;
            let (author_name, author_display_name) = this.actor_identity(&mut tx).await?;
            let mentionable = this.mentionable_in(&mut tx, &input.collection).await?;
            let parsed = parse_mentions(&body);
            let mut mentions = Vec::new();
            let mut targets = Vec::new();
            for candidate in parsed {
                if let Some(target) = mentionable.iter().find(|account| account.name == candidate) {
                    mentions.push(target.name.clone());
                    if target.id != this.account && !targets.iter().any(|seen: &MentionAccount| seen.id == target.id) {
                        targets.push(target.clone());
                    }
                }
            }
            let id = new_id();
            let created_at = now();
            let mentions_json = serde_json::to_string(&mentions).map_err(db)?;
            sqlx::query(this.dialect.sql(sql::API_COMMENT_INSERT))
                .bind(id.clone())
                .bind(input.collection.as_str().to_string())
                .bind(input.api.as_str().to_string())
                .bind(this.account())
                .bind(body.clone())
                .bind(mentions_json)
                .bind(created_at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            for target in targets {
                sqlx::query(this.dialect.pick(&sql::COMMENT_MENTION_INSERT))
                    .bind(new_id())
                    .bind(id.clone())
                    .bind(target.id.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            tx.commit().await.map_err(db)?;
            Ok(ApiComment {
                id,
                collection: input.collection,
                api: input.api,
                author: this.account,
                author_name,
                author_display_name,
                body,
                mentions,
                created_at,
            })
        })
    }

    fn delete_comment(&self, collection: CollectionId, comment_id: String) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = this.require(&mut tx, &collection, CollectionRole::Viewer).await?;
            let row = sqlx::query(this.dialect.sql(sql::API_COMMENT_AUTHOR))
                .bind(comment_id.clone())
                .bind(collection.as_str().to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?
                .ok_or_else(|| StoreError::not_found(Entity::Comment, &comment_id))?;
            let author = AccountId::new(rows::text(&row, 0)?);
            if author != this.account && role < CollectionRole::Manager {
                return Err(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                });
            }
            sqlx::query(this.dialect.sql(sql::API_COMMENT_DELETE))
                .bind(comment_id)
                .bind(collection.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(())
        })
    }

    fn mentionable_accounts(&self, collection: CollectionId) -> StoreFuture<Vec<MentionAccount>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.mentionable_in(&mut conn, &collection).await
        })
    }

    fn unread_mentions(&self) -> StoreFuture<Vec<CommentMention>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            let account = this.account();
            let found = sqlx::query(this.dialect.sql(sql::COMMENT_MENTIONS_UNREAD))
                .bind(account.clone())
                .bind(account.clone())
                .bind(account.clone())
                .bind(account)
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            found
                .into_iter()
                .map(|row| {
                    let read_at_raw: Option<String> = row.try_get(11).map_err(db)?;
                    Ok(CommentMention {
                        id: rows::text(&row, 0)?,
                        comment_id: rows::text(&row, 1)?,
                        collection: CollectionId::new(rows::text(&row, 2)?),
                        collection_name: rows::text(&row, 3)?,
                        api: ItemId::new(rows::text(&row, 4)?),
                        api_name: rows::text(&row, 5)?,
                        author: AccountId::new(rows::text(&row, 6)?),
                        author_name: rows::text(&row, 7)?,
                        author_display_name: rows::text(&row, 8)?,
                        body: rows::text(&row, 9)?,
                        created_at: rows::time(&row, 10)?,
                        read_at: read_at_raw.as_deref().map(Timestamp::parse_lenient),
                    })
                })
                .collect()
        })
    }

    fn mark_mentions_read(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.run(|this| async move {
            if ids.is_empty() {
                return Ok(());
            }
            let read_at = now().to_rfc3339();
            let account = this.account();
            let mut tx = this.pool.begin().await.map_err(db)?;
            for id in ids {
                sqlx::query(this.dialect.sql(sql::COMMENT_MENTION_MARK_READ))
                    .bind(read_at.clone())
                    .bind(account.clone())
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            tx.commit().await.map_err(db)?;
            Ok(())
        })
    }
}
