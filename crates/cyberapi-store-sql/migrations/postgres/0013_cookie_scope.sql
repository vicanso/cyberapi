-- R19: allow scoping cookies per project (empty string = reader's shared jar).
ALTER TABLE cookies ADD COLUMN IF NOT EXISTS collection VARCHAR(64) NOT NULL DEFAULT '';
ALTER TABLE cookies DROP CONSTRAINT cookies_pkey;
ALTER TABLE cookies ADD PRIMARY KEY (account, collection, ckey);
CREATE INDEX IF NOT EXISTS cookies_collection ON cookies (collection);
