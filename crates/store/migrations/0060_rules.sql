-- Message rules (#163), run on each account's new Inbox mail in the order of `place`. An id is never
-- given out again.
CREATE TABLE rules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    place INTEGER NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    match_any INTEGER NOT NULL
);
CREATE INDEX rules_by_account ON rules (account_id, place);

-- `field` is 'from', 'recipients', 'subject', 'header' (of the name `header`), 'larger', 'smaller' or
-- 'attachment' (engine::Condition). Only the first four have an `operator`.
CREATE TABLE rule_conditions (
    id INTEGER PRIMARY KEY,
    rule INTEGER NOT NULL REFERENCES rules (id) ON DELETE CASCADE,
    field TEXT NOT NULL,
    header TEXT,
    operator TEXT,
    value TEXT NOT NULL
);
CREATE INDEX rule_conditions_by_rule ON rule_conditions (rule);

-- `kind` is 'move', 'copy', 'read', 'flag', 'tag', 'delete' or 'stop' (engine::RuleAction); `value` the
-- folder or the tag.
CREATE TABLE rule_actions (
    id INTEGER PRIMARY KEY,
    rule INTEGER NOT NULL REFERENCES rules (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    value TEXT NOT NULL
);
CREATE INDEX rule_actions_by_rule ON rule_actions (rule);

-- The last UID rules went through in a mailbox, or its history ended at; NULL when it was empty when
-- first seen.
ALTER TABLE mailboxes ADD COLUMN ruled_up_to INTEGER;
UPDATE mailboxes SET ruled_up_to = uid_next - 1 WHERE uid_next IS NOT NULL;

-- 1 for a copy that was moved or put back in the Inbox here: under its new UID it isn't new mail to
-- rules. Another delivery of the same message is.
ALTER TABLE mailbox_messages ADD COLUMN ruled INTEGER NOT NULL DEFAULT 0;

-- What each queued copy made on the server, for its undo: `action` is its id in the outbox, `uids` those of
-- the new messages, none when all were there before. Kept for a week.
CREATE TABLE copies_made (
    action INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    uid_validity INTEGER NOT NULL,
    uids TEXT NOT NULL,
    made_at INTEGER NOT NULL
);
CREATE INDEX copies_made_by_account ON copies_made (account_id);

-- The id of the copy that an 'uncopy' takes back.
ALTER TABLE outbox ADD COLUMN undoes INTEGER;
