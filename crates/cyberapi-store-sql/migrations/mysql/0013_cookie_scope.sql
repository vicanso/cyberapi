-- R19: allow scoping cookies per project (empty string = reader's shared jar).
-- Combined into one ALTER TABLE so the InnoDB foreign key on `account` keeps a leading index.
ALTER TABLE cookies
    ADD COLUMN collection VARCHAR(64) NOT NULL DEFAULT '' AFTER account,
    DROP PRIMARY KEY,
    ADD PRIMARY KEY (account, collection, ckey),
    ADD INDEX cookies_collection (collection);
