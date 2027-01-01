-- Step 8: lightweight change reviews for server projects.
CREATE TABLE IF NOT EXISTS change_reviews (
    seq             BIGINT AUTO_INCREMENT PRIMARY KEY,
    id              VARCHAR(64)  NOT NULL UNIQUE,
    collection      VARCHAR(64)  NOT NULL,
    title           VARCHAR(255) NOT NULL,
    description     TEXT         NOT NULL,
    author_id       VARCHAR(64)  NOT NULL,
    author_name     VARCHAR(255) NOT NULL,
    base_revision   BIGINT       NOT NULL,
    status          VARCHAR(32)  NOT NULL,
    reviewer_name   VARCHAR(255),
    review_note     TEXT         NOT NULL,
    merged_revision BIGINT,
    proposed_doc    LONGTEXT     NOT NULL,
    base_doc        LONGTEXT,
    created_at      VARCHAR(64)  NOT NULL,
    updated_at      VARCHAR(64)  NOT NULL,
    KEY change_reviews_collection_idx (collection, created_at, seq),
    FOREIGN KEY (collection) REFERENCES collections (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
