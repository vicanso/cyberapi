-- G9: server-side one-way git mirror tracking and outbox queue.
-- `git_mirror_projects` intentionally omits ON DELETE CASCADE so deleted
-- projects retain their last mirrored path until the deletion commit pushes.
CREATE TABLE IF NOT EXISTS git_mirror_projects (
    collection VARCHAR(64) NOT NULL PRIMARY KEY,
    last_dir VARCHAR(512) NOT NULL,
    pushed_revision BIGINT NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS git_mirror_queue (
    seq BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    collection VARCHAR(64) NOT NULL,
    revision BIGINT NOT NULL,
    project_name MEDIUMTEXT NOT NULL,
    target_dir VARCHAR(512) NOT NULL,
    actor_name VARCHAR(255) NOT NULL,
    actor_display MEDIUMTEXT NOT NULL,
    deleted INT NOT NULL DEFAULT 0,
    doc LONGTEXT NOT NULL,
    failed INT NOT NULL DEFAULT 0,
    last_error MEDIUMTEXT NOT NULL,
    created_at VARCHAR(40) NOT NULL,
    KEY git_mirror_queue_collection (collection, seq)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
