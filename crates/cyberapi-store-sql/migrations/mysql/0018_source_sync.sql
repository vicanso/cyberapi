-- Server-side scheduled OpenAPI / import source sync execution state.
CREATE TABLE IF NOT EXISTS source_sync_state (
    collection VARCHAR(64) NOT NULL,
    scope VARCHAR(64) NOT NULL,
    url MEDIUMTEXT NOT NULL,
    last_attempt_unix BIGINT,
    last_success_unix BIGINT,
    next_run_unix BIGINT NOT NULL,
    last_status VARCHAR(16) NOT NULL,
    last_error MEDIUMTEXT,
    added_count INT NOT NULL DEFAULT 0,
    updated_count INT NOT NULL DEFAULT 0,
    PRIMARY KEY (collection, scope),
    FOREIGN KEY (collection) REFERENCES collections (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
