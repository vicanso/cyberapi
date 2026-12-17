-- Server-side scheduled OpenAPI / import source sync execution state.
CREATE TABLE IF NOT EXISTS source_sync_state (
    collection VARCHAR(64) NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    scope VARCHAR(64) NOT NULL,
    url TEXT NOT NULL,
    last_attempt_unix BIGINT,
    last_success_unix BIGINT,
    next_run_unix BIGINT NOT NULL,
    last_status VARCHAR(16) NOT NULL,
    last_error TEXT,
    added_count INTEGER NOT NULL DEFAULT 0,
    updated_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (collection, scope)
);
