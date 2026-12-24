-- Set when the server refused an action on a mailbox, which it may have made in part: sync then
-- compares every flag of the mailbox, and clears this once such a compare succeeds (#116).
ALTER TABLE mailboxes ADD COLUMN full_compare_owed INTEGER NOT NULL DEFAULT 0;
