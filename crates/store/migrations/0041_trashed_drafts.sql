-- Drafts whose copy in Drafts the user moved to Trash (#577). They stay here, listed nowhere, so
-- that undo has them back whole, until the app next starts.
CREATE TABLE trashed_drafts (
    draft INTEGER PRIMARY KEY,
    -- The copy, while it is stored, and the mailbox it was in.
    message INTEGER REFERENCES messages (id) ON DELETE SET NULL,
    mailbox INTEGER NOT NULL,
    -- The outbox row of its move; NULL in a POP3 account, which has no outbox.
    action INTEGER,
    -- 1 once undone or refused: the draft is back, and waits for its copy to have a UID in Drafts
    -- again.
    restored INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX trashed_drafts_by_message ON trashed_drafts (message);
-- As for draft_images: a REPLACE fires no delete trigger, so this runs only when a draft goes.
CREATE TRIGGER trashed_drafts_gone AFTER DELETE ON drafts BEGIN
    DELETE FROM trashed_drafts WHERE draft = old.id;
END;
