-- Step 2: login session details (id, kind, user_agent, ip_addr, last_active_at).
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS id VARCHAR(64) NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS kind VARCHAR(16) NOT NULL DEFAULT 'web';
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS user_agent VARCHAR(255) NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS ip_addr VARCHAR(64) NOT NULL DEFAULT '';
ALTER TABLE sessions ADD COLUMN IF NOT EXISTS last_active_at VARCHAR(40) NOT NULL DEFAULT '';
UPDATE sessions SET id = SUBSTR(token_hash, 1, 26), last_active_at = created_at WHERE id = '';
CREATE INDEX IF NOT EXISTS sessions_account_id ON sessions (account, id);
