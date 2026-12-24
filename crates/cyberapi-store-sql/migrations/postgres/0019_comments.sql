-- #11: Per-API comments and @username mentions for shared server projects.
-- Note: `api_comments` intentionally avoids a foreign key to `apis(id)` so
-- `TreeStore::replace` can rewrite/delete rows without cascading away
-- surviving APIs' comments. Comments for removed APIs are explicitly deleted
-- alongside `apis` in `TreeStore::delete` and `TreeStore::replace`.
CREATE TABLE IF NOT EXISTS api_comments (
    seq BIGSERIAL PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    api VARCHAR(64) NOT NULL,
    author VARCHAR(64) NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    mentions_json TEXT NOT NULL DEFAULT '[]',
    created_at VARCHAR(64) NOT NULL
);

CREATE INDEX IF NOT EXISTS api_comments_api_idx
    ON api_comments (collection, api, seq);

CREATE TABLE IF NOT EXISTS comment_mentions (
    id VARCHAR(64) NOT NULL PRIMARY KEY,
    comment_id VARCHAR(64) NOT NULL REFERENCES api_comments(id) ON DELETE CASCADE,
    account VARCHAR(64) NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    read_at VARCHAR(64),
    UNIQUE (comment_id, account)
);

CREATE INDEX IF NOT EXISTS comment_mentions_unread_idx
    ON comment_mentions (account, read_at, comment_id);
