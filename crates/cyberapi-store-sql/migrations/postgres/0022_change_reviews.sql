-- Step 8: lightweight change reviews for server projects.
CREATE TABLE IF NOT EXISTS change_reviews (
    seq             BIGSERIAL PRIMARY KEY,
    id              VARCHAR(64)  NOT NULL UNIQUE,
    collection      VARCHAR(64)  NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    title           VARCHAR(255) NOT NULL,
    description     TEXT         NOT NULL,
    author_id       VARCHAR(64)  NOT NULL,
    author_name     VARCHAR(255) NOT NULL,
    base_revision   BIGINT       NOT NULL,
    status          VARCHAR(32)  NOT NULL,
    reviewer_name   VARCHAR(255),
    review_note     TEXT         NOT NULL,
    merged_revision BIGINT,
    proposed_doc    TEXT         NOT NULL,
    base_doc        TEXT,
    created_at      VARCHAR(64)  NOT NULL,
    updated_at      VARCHAR(64)  NOT NULL
);
CREATE INDEX IF NOT EXISTS change_reviews_collection_idx
    ON change_reviews (collection, created_at DESC, seq DESC);
