-- What the newest message about a meeting said, for an older invitation to it to show (#825). `occurrence` is
-- empty for all of a series. `sender` is who wrote the message: a stranger's says nothing about anyone else's.
CREATE TABLE meetings (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    uid TEXT NOT NULL,
    occurrence TEXT NOT NULL,
    organizer TEXT NOT NULL,
    sender TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    stamp INTEGER NOT NULL,
    cancelled INTEGER NOT NULL,
    starts TEXT,
    ends TEXT,
    place TEXT,
    PRIMARY KEY (account_id, uid, occurrence, organizer, sender)
) WITHOUT ROWID;

-- The invitations in bodies stored before now are still to be noted (`Store::note_owed_meetings`).
INSERT INTO settings (name, value) VALUES ('meetings_owed', '0');

-- The answers given to invitations, the newest last, each told to the `organizer` it names. One counts from when its `draft` is handed over to be sent;
-- `draft` is NULL once it was.
CREATE TABLE meeting_answers (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    uid TEXT NOT NULL,
    occurrence TEXT NOT NULL,
    organizer TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    answer TEXT NOT NULL,
    draft INTEGER
);
CREATE INDEX meeting_answers_by_meeting ON meeting_answers (account_id, uid, occurrence, organizer);
-- As for kept_files: a REPLACE fires no delete trigger, so these run only when a draft goes.
CREATE TRIGGER meeting_answer_sent AFTER DELETE ON drafts WHEN OLD.sending != 0 BEGIN
    UPDATE meeting_answers SET draft = NULL WHERE draft = OLD.id;
END;
CREATE TRIGGER meeting_answer_taken_back AFTER DELETE ON drafts WHEN OLD.sending = 0 BEGIN
    DELETE FROM meeting_answers WHERE draft = OLD.id;
END;
