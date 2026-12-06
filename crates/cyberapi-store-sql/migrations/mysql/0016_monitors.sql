-- G7: scheduled monitors, encrypted credentials, and notification channels.
CREATE TABLE IF NOT EXISTS notification_channels (
    seq BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL,
    name MEDIUMTEXT NOT NULL,
    kind VARCHAR(32) NOT NULL,
    url MEDIUMTEXT NOT NULL,
    on_monitor INT NOT NULL DEFAULT 1,
    on_project_change INT NOT NULL DEFAULT 0,
    enabled INT NOT NULL DEFAULT 1,
    created_at VARCHAR(40) NOT NULL,
    KEY notification_channels_collection_seq (collection, seq),
    FOREIGN KEY (collection) REFERENCES collections (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS monitors (
    seq BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL,
    name MEDIUMTEXT NOT NULL,
    folder VARCHAR(64),
    environment VARCHAR(64),
    cron VARCHAR(128) NOT NULL,
    delay_ms INT NOT NULL DEFAULT 0,
    retries INT NOT NULL DEFAULT 0,
    bail INT NOT NULL DEFAULT 0,
    channel_ids MEDIUMTEXT NOT NULL,
    credentials LONGTEXT NOT NULL,
    enabled INT NOT NULL DEFAULT 1,
    last_run_at VARCHAR(40),
    next_run_at VARCHAR(40),
    next_run_unix BIGINT,
    running_until_unix BIGINT,
    last_status VARCHAR(32),
    last_run_id VARCHAR(64),
    created_at VARCHAR(40) NOT NULL,
    KEY monitors_collection_seq (collection, seq),
    KEY monitors_due (enabled, next_run_unix),
    FOREIGN KEY (collection) REFERENCES collections (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
