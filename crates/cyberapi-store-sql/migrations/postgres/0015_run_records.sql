-- A12 / G7: manual runner and scheduled monitor run records per project.
CREATE TABLE IF NOT EXISTS run_records (
    seq BIGSERIAL PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    account VARCHAR(64) REFERENCES accounts(id) ON DELETE CASCADE,
    monitor_id VARCHAR(64),
    started_at VARCHAR(40) NOT NULL,
    summary TEXT NOT NULL,
    doc TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS run_records_collection_seq ON run_records (collection, seq DESC);
CREATE INDEX IF NOT EXISTS run_records_monitor_seq ON run_records (collection, monitor_id, seq DESC);
