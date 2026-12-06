-- A12 / G7: manual runner and scheduled monitor run records per project.
CREATE TABLE IF NOT EXISTS run_records (
    seq BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL,
    account VARCHAR(64),
    monitor_id VARCHAR(64),
    started_at VARCHAR(40) NOT NULL,
    summary MEDIUMTEXT NOT NULL,
    doc LONGTEXT NOT NULL,
    KEY run_records_collection_seq (collection, seq),
    KEY run_records_monitor_seq (collection, monitor_id, seq),
    KEY run_records_account (account),
    FOREIGN KEY (collection) REFERENCES collections (id) ON DELETE CASCADE,
    FOREIGN KEY (account) REFERENCES accounts (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
