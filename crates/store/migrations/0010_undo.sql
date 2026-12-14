-- Undo (#21). A queued action the replay has started to make on the server: undo then queues its
-- reverse instead of dropping it.
ALTER TABLE outbox ADD COLUMN claimed INTEGER NOT NULL DEFAULT 0;
-- What a move back looks for in its mailbox, whose UIDs for the messages aren't known yet.
ALTER TABLE outbox ADD COLUMN message_ids TEXT;
-- `moved` now lists the messages any action changed, as "uid:message", or ":message" for a move
-- back, which takes no UIDs: a refused action is taken back only from messages no later action
-- changed.

-- `sending` is 1 for a draft handed over to be sent and 2 once the sender took it. It goes no
-- earlier than `send_at`, the end of the window in which sending can be undone.
ALTER TABLE drafts ADD COLUMN send_at INTEGER;
-- The end of the draft's data went to the SMTP server and no answer came back yet: if this is
-- still set when the sender next looks, the message may have gone out, so it isn't sent again.
ALTER TABLE drafts ADD COLUMN uncertain INTEGER NOT NULL DEFAULT 0;

CREATE TABLE settings (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
