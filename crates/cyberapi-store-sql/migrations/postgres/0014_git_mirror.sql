-- G9: server-side one-way git mirror tracking and outbox queue.
-- `git_mirror_projects` intentionally omits ON DELETE CASCADE so deleted
-- projects retain their last mirrored path until the deletion commit pushes.
CREATE TABLE IF NOT EXISTS git_mirror_projects (
    collection VARCHAR(64) NOT NULL PRIMARY KEY,
    last_dir TEXT NOT NULL,
    pushed_revision BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS git_mirror_queue (
    seq BIGSERIAL PRIMARY KEY,
    collection VARCHAR(64) NOT NULL,
    revision BIGINT NOT NULL,
    project_name TEXT NOT NULL,
    target_dir TEXT NOT NULL,
    actor_name VARCHAR(255) NOT NULL,
    actor_display TEXT NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    doc TEXT NOT NULL,
    failed INTEGER NOT NULL DEFAULT 0,
    last_error TEXT NOT NULL,
    created_at VARCHAR(40) NOT NULL
);
CREATE INDEX IF NOT EXISTS git_mirror_queue_collection ON git_mirror_queue (collection, seq);
