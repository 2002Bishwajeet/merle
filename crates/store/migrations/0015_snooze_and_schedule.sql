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

-- A draft handed over to be sent at a time the user chose, rather than at the end of the
-- undo-send window: quitting doesn't send it early.
ALTER TABLE drafts ADD COLUMN scheduled INTEGER NOT NULL DEFAULT 0;

-- Whether the server keeps keywords made up by a client in the mailbox (PERMANENTFLAGS `\*`),
-- so snoozing tags messages with `$Snoozed` only where it can.
ALTER TABLE mailboxes ADD COLUMN keywords INTEGER NOT NULL DEFAULT 1;
