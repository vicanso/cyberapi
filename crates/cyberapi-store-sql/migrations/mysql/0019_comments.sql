-- #11: Per-API comments and @username mentions for shared server projects.
-- Note: `api_comments` intentionally avoids a foreign key to `apis(id)` so
-- `TreeStore::replace` can rewrite/delete rows without cascading away
-- surviving APIs' comments. Comments for removed APIs are explicitly deleted
-- alongside `apis` in `TreeStore::delete` and `TreeStore::replace`.
CREATE TABLE IF NOT EXISTS api_comments (
    seq BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL,
    api VARCHAR(64) NOT NULL,
    author VARCHAR(64) NOT NULL,
    body MEDIUMTEXT NOT NULL,
    mentions_json MEDIUMTEXT NOT NULL,
    created_at VARCHAR(64) NOT NULL,
    KEY api_comments_api_idx (collection, api, seq),
    FOREIGN KEY (collection) REFERENCES collections (id) ON DELETE CASCADE,
    FOREIGN KEY (author) REFERENCES accounts (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS comment_mentions (
    id VARCHAR(64) NOT NULL PRIMARY KEY,
    comment_id VARCHAR(64) NOT NULL,
    account VARCHAR(64) NOT NULL,
    read_at VARCHAR(64),
    UNIQUE KEY comment_mentions_unique (comment_id, account),
    KEY comment_mentions_unread_idx (account, read_at, comment_id),
    FOREIGN KEY (comment_id) REFERENCES api_comments (id) ON DELETE CASCADE,
    FOREIGN KEY (account) REFERENCES accounts (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
