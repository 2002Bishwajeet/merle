-- Snooze (#23): a message's copy in a mailbox, hidden from that mailbox until `until`, when it
-- comes back unread. A copy moved out of the mailbox is no longer snoozed there.
CREATE TABLE snoozed (
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    mailbox_id INTEGER NOT NULL REFERENCES mailboxes (id) ON DELETE CASCADE,
    until INTEGER NOT NULL,
    PRIMARY KEY (message_id, mailbox_id)
) WITHOUT ROWID;
CREATE INDEX snoozed_by_mailbox ON snoozed (mailbox_id);
CREATE INDEX snoozed_by_until ON snoozed (until);
-- A copy still being moved in has no UID, and sync swaps it for the server's copy: its snooze stays.
CREATE TRIGGER copy_deleted_wakes AFTER DELETE ON mailbox_messages WHEN OLD.uid IS NOT NULL BEGIN
    DELETE FROM snoozed WHERE message_id = OLD.message_id AND mailbox_id = OLD.mailbox_id;
END;
CREATE TRIGGER copy_moved_wakes AFTER UPDATE OF mailbox_id ON mailbox_messages
WHEN NEW.mailbox_id != OLD.mailbox_id BEGIN
    DELETE FROM snoozed WHERE message_id = OLD.message_id AND mailbox_id = OLD.mailbox_id;
END;

-- A draft handed over to be sent at a time the user chose, rather than at the end of the
-- undo-send window: quitting doesn't send it early.
ALTER TABLE drafts ADD COLUMN scheduled INTEGER NOT NULL DEFAULT 0;

-- Whether the server keeps keywords made up by a client in the mailbox (PERMANENTFLAGS `\*`),
-- so snoozing tags messages with `$Snoozed` only where it can.
ALTER TABLE mailboxes ADD COLUMN keywords INTEGER NOT NULL DEFAULT 1;
