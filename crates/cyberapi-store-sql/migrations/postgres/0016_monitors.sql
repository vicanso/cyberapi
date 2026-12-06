-- G7: scheduled monitors, encrypted credentials, and notification channels.
CREATE TABLE IF NOT EXISTS notification_channels (
    seq BIGSERIAL PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    kind VARCHAR(32) NOT NULL,
    url TEXT NOT NULL,
    on_monitor INTEGER NOT NULL DEFAULT 1,
    on_project_change INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at VARCHAR(40) NOT NULL
);
CREATE INDEX IF NOT EXISTS notification_channels_collection_seq
    ON notification_channels (collection, seq);

CREATE TABLE IF NOT EXISTS monitors (
    seq BIGSERIAL PRIMARY KEY,
    id VARCHAR(64) NOT NULL UNIQUE,
    collection VARCHAR(64) NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    folder VARCHAR(64),
    environment VARCHAR(64),
    cron VARCHAR(128) NOT NULL,
    delay_ms INTEGER NOT NULL DEFAULT 0,
    retries INTEGER NOT NULL DEFAULT 0,
    bail INTEGER NOT NULL DEFAULT 0,
    channel_ids TEXT NOT NULL,
    credentials TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_run_at VARCHAR(40),
    next_run_at VARCHAR(40),
    next_run_unix BIGINT,
    running_until_unix BIGINT,
    last_status VARCHAR(32),
    last_run_id VARCHAR(64),
    created_at VARCHAR(40) NOT NULL
);
CREATE INDEX IF NOT EXISTS monitors_collection_seq
    ON monitors (collection, seq);
CREATE INDEX IF NOT EXISTS monitors_due
    ON monitors (enabled, next_run_unix);
