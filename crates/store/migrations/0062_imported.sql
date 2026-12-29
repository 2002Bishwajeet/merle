-- Mail imported from another app's files (#830). Its folders belong to a row of `accounts` of their own, id 0
-- with the protocol 'import', which has no server. It is made by the first import.

-- What was imported and is still here, by the folder it came from and the SHA-256 of the message, so that
-- importing the same file again adds nothing twice.
CREATE TABLE imported (
    folder TEXT NOT NULL,
    digest BLOB NOT NULL,
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    PRIMARY KEY (folder, digest)
) WITHOUT ROWID;
CREATE INDEX imported_by_message ON imported (message_id);
