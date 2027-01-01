-- Step 2: login session details (id, kind, user_agent, ip_addr, last_active_at).
-- MySQL 8.0 has no ADD COLUMN IF NOT EXISTS / CREATE INDEX IF NOT EXISTS.
ALTER TABLE sessions
    ADD COLUMN id VARCHAR(64) NOT NULL DEFAULT '',
    ADD COLUMN kind VARCHAR(16) NOT NULL DEFAULT 'web',
    ADD COLUMN user_agent VARCHAR(255) NOT NULL DEFAULT '',
    ADD COLUMN ip_addr VARCHAR(64) NOT NULL DEFAULT '',
    ADD COLUMN last_active_at VARCHAR(40) NOT NULL DEFAULT '',
    ADD INDEX sessions_account_id (account, id);
UPDATE sessions SET id = SUBSTR(token_hash, 1, 26), last_active_at = created_at WHERE id = '';
