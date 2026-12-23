-- Files agents attach to their drafts and sends (#416), kept decoded in chunks with the rest of
-- the encrypted database rather than on disk. `draft` is NULL until the draft that carries the
-- file is saved.
CREATE TABLE kept_files (
    id INTEGER PRIMARY KEY,
    draft INTEGER,
    content_type TEXT NOT NULL,
    size INTEGER,
    kept_at INTEGER NOT NULL
);
CREATE INDEX kept_files_draft ON kept_files (draft);
CREATE TABLE kept_file_chunks (
    file_id INTEGER NOT NULL REFERENCES kept_files (id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    bytes BLOB NOT NULL,
    PRIMARY KEY (file_id, seq)
) WITHOUT ROWID;
-- As for draft_images: a REPLACE fires no delete trigger, so this runs only when a draft goes.
CREATE TRIGGER kept_files_gone AFTER DELETE ON drafts BEGIN
    DELETE FROM kept_files WHERE draft = old.id;
END;
