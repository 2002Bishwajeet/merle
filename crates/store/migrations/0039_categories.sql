-- Mail categories (#175). `category`: the one a message is filed under. `category_due`: 1 for mail
-- in an Inbox that has yet to be filed, 0 once it was, NULL for mail that never was in one.
-- `header_marks`: what the header says of how it was sent (engine::HeaderMarks), as bits; NULL for
-- messages stored before it was kept.
ALTER TABLE messages ADD COLUMN category TEXT NOT NULL DEFAULT 'primary';
ALTER TABLE messages ADD COLUMN category_due INTEGER;
ALTER TABLE messages ADD COLUMN header_marks INTEGER;
CREATE INDEX messages_category_due ON messages (account_id) WHERE category_due;
UPDATE messages SET category_due = 1 WHERE id IN (
    SELECT c.message_id FROM mailbox_messages c JOIN mailboxes b ON b.id = c.mailbox_id
    WHERE b.role = 'inbox');

CREATE TRIGGER copy_in_inbox_is_due AFTER INSERT ON mailbox_messages
WHEN (SELECT role FROM mailboxes WHERE id = NEW.mailbox_id) = 'inbox'
BEGIN
    UPDATE messages SET category_due = 1 WHERE id = NEW.message_id AND category_due IS NULL;
END;

CREATE TRIGGER copy_moved_to_inbox_is_due AFTER UPDATE OF mailbox_id ON mailbox_messages
WHEN (SELECT role FROM mailboxes WHERE id = NEW.mailbox_id) = 'inbox'
BEGIN
    UPDATE messages SET category_due = 1 WHERE id = NEW.message_id AND category_due IS NULL;
END;

-- What the user always files a sender's mail under, whatever the account.
CREATE TABLE category_senders (
    address TEXT PRIMARY KEY,
    category TEXT NOT NULL
) WITHOUT ROWID;

-- The model shares the junk filter's words: in how many messages moved to each category it saw them.
ALTER TABLE junk_tokens ADD COLUMN in_primary INTEGER NOT NULL DEFAULT 0;
ALTER TABLE junk_tokens ADD COLUMN in_updates INTEGER NOT NULL DEFAULT 0;
ALTER TABLE junk_tokens ADD COLUMN in_promotions INTEGER NOT NULL DEFAULT 0;
ALTER TABLE junk_tokens ADD COLUMN in_social INTEGER NOT NULL DEFAULT 0;
ALTER TABLE junk_tokens ADD COLUMN in_forums INTEGER NOT NULL DEFAULT 0;

-- As junk_marks, for the category the user moved each message to.
CREATE TABLE category_marks (
    message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    marked TEXT,
    learned TEXT,
    tokens TEXT NOT NULL DEFAULT ''
);
CREATE INDEX category_marks_pending ON category_marks (message_id) WHERE marked IS NOT learned;

-- What the user moved to a category and the store then lost, for when it comes back: a new UIDVALIDITY
-- or another client's move deletes the message here and fetches it again. Known by its Message-ID; its words are not kept.
CREATE TABLE category_moves (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    marked TEXT NOT NULL,
    learned TEXT,
    PRIMARY KEY (account_id, message_id)
) WITHOUT ROWID;

CREATE TRIGGER moved_message_deleted BEFORE DELETE ON messages
WHEN OLD.message_id IS NOT NULL AND EXISTS (SELECT 1 FROM accounts WHERE id = OLD.account_id)
BEGIN
    INSERT OR REPLACE INTO category_moves (account_id, message_id, marked, learned)
        SELECT OLD.account_id, OLD.message_id, marked, learned FROM category_marks
        WHERE message_id = OLD.id AND marked IS NOT NULL;
END;

CREATE TRIGGER moved_message_returned AFTER INSERT ON messages
WHEN EXISTS (SELECT 1 FROM category_moves WHERE account_id = NEW.account_id AND message_id = NEW.message_id)
BEGIN
    INSERT INTO category_marks (message_id, marked, learned)
        SELECT NEW.id, marked, learned FROM category_moves
        WHERE account_id = NEW.account_id AND message_id = NEW.message_id;
    DELETE FROM category_moves WHERE account_id = NEW.account_id AND message_id = NEW.message_id;
END;

-- A thread is listed under the category of its newest message in the mailbox, so a category view
-- walks an index as the whole mailbox's does.
DROP TRIGGER copy_added_lists;
DROP TRIGGER copy_moved_in_lists;
DROP TRIGGER copy_woken_lists;
DROP TRIGGER message_joined_thread_lists;
DROP TRIGGER copy_deleted_unlists;
DROP TRIGGER copy_moved_out_unlists;
DROP TRIGGER copy_snoozed_unlists;
DROP TRIGGER message_left_thread_unlists;
ALTER TABLE mailbox_threads ADD COLUMN category TEXT NOT NULL DEFAULT 'primary';
CREATE INDEX mailbox_threads_by_category
    ON mailbox_threads (mailbox_id, category, newest_date DESC, newest_id DESC);

CREATE TRIGGER thread_listed_files AFTER INSERT ON mailbox_threads
BEGIN
    UPDATE mailbox_threads SET category = (
        SELECT m.category FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = NEW.thread_id AND c.message_id = m.id AND c.mailbox_id = NEW.mailbox_id
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        ORDER BY coalesce(m.date, -1) DESC, m.id DESC LIMIT 1)
    WHERE mailbox_id = NEW.mailbox_id AND thread_id = NEW.thread_id;
END;

CREATE TRIGGER thread_renewed_files AFTER UPDATE OF newest_date ON mailbox_threads
WHEN NEW.newest_date != OLD.newest_date
BEGIN
    UPDATE mailbox_threads SET category = (
        SELECT m.category FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = NEW.thread_id AND c.message_id = m.id AND c.mailbox_id = NEW.mailbox_id
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        ORDER BY coalesce(m.date, -1) DESC, m.id DESC LIMIT 1)
    WHERE mailbox_id = NEW.mailbox_id AND thread_id = NEW.thread_id;
END;

CREATE TRIGGER message_filed_files_threads AFTER UPDATE OF category ON messages
WHEN NEW.category != OLD.category
BEGIN
    UPDATE mailbox_threads SET category = (
        SELECT m.category FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = NEW.thread_id AND c.message_id = m.id AND c.mailbox_id = mailbox_threads.mailbox_id
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        ORDER BY coalesce(m.date, -1) DESC, m.id DESC LIMIT 1)
    WHERE thread_id = NEW.thread_id
    AND mailbox_id IN (SELECT mailbox_id FROM mailbox_messages WHERE message_id = NEW.id)
    AND newest_date = coalesce(NEW.date, -1);
END;

-- The triggers of 0030_mailbox_threads.sql again, which now name the columns they fill.
CREATE TRIGGER copy_added_lists AFTER INSERT ON mailbox_messages
WHEN NOT EXISTS (SELECT 1 FROM snoozed WHERE message_id = NEW.message_id AND mailbox_id = NEW.mailbox_id)
BEGIN
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT NEW.mailbox_id, thread_id, coalesce(date, -1), id
        FROM messages WHERE id = NEW.message_id
        ON CONFLICT DO UPDATE SET newest_date = max(newest_date, excluded.newest_date),
            newest_id = max(newest_id, excluded.newest_id);
END;

CREATE TRIGGER copy_moved_in_lists AFTER UPDATE OF mailbox_id ON mailbox_messages
WHEN NEW.mailbox_id != OLD.mailbox_id
    AND NOT EXISTS (SELECT 1 FROM snoozed WHERE message_id = NEW.message_id AND mailbox_id = NEW.mailbox_id)
BEGIN
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT NEW.mailbox_id, thread_id, coalesce(date, -1), id
        FROM messages WHERE id = NEW.message_id
        ON CONFLICT DO UPDATE SET newest_date = max(newest_date, excluded.newest_date),
            newest_id = max(newest_id, excluded.newest_id);
END;

CREATE TRIGGER copy_woken_lists AFTER DELETE ON snoozed
WHEN EXISTS (SELECT 1 FROM mailbox_messages WHERE message_id = OLD.message_id AND mailbox_id = OLD.mailbox_id)
BEGIN
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT OLD.mailbox_id, thread_id, coalesce(date, -1), id
        FROM messages WHERE id = OLD.message_id
        ON CONFLICT DO UPDATE SET newest_date = max(newest_date, excluded.newest_date),
            newest_id = max(newest_id, excluded.newest_id);
END;

CREATE TRIGGER message_joined_thread_lists AFTER UPDATE OF thread_id ON messages
WHEN NEW.thread_id != OLD.thread_id
BEGIN
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT c.mailbox_id, NEW.thread_id, coalesce(NEW.date, -1), NEW.id
        FROM mailbox_messages c WHERE c.message_id = NEW.id
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        ON CONFLICT DO UPDATE SET newest_date = max(newest_date, excluded.newest_date),
            newest_id = max(newest_id, excluded.newest_id);
END;

CREATE TRIGGER copy_deleted_unlists AFTER DELETE ON mailbox_messages
WHEN EXISTS (SELECT 1 FROM messages m JOIN mailbox_threads t ON t.mailbox_id = OLD.mailbox_id AND t.thread_id = m.thread_id
    WHERE m.id = OLD.message_id AND (t.newest_id = m.id OR t.newest_date = coalesce(m.date, -1)))
BEGIN
    DELETE FROM mailbox_threads WHERE mailbox_id = OLD.mailbox_id
        AND thread_id = (SELECT thread_id FROM messages WHERE id = OLD.message_id);
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
        FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = (SELECT thread_id FROM messages WHERE id = OLD.message_id)
        AND c.message_id = m.id AND c.mailbox_id = OLD.mailbox_id
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        GROUP BY c.mailbox_id, m.thread_id;
END;

CREATE TRIGGER copy_moved_out_unlists AFTER UPDATE OF mailbox_id ON mailbox_messages
WHEN NEW.mailbox_id != OLD.mailbox_id
    AND EXISTS (SELECT 1 FROM messages m JOIN mailbox_threads t ON t.mailbox_id = OLD.mailbox_id AND t.thread_id = m.thread_id
        WHERE m.id = OLD.message_id AND (t.newest_id = m.id OR t.newest_date = coalesce(m.date, -1)))
BEGIN
    DELETE FROM mailbox_threads WHERE mailbox_id = OLD.mailbox_id
        AND thread_id = (SELECT thread_id FROM messages WHERE id = OLD.message_id);
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
        FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = (SELECT thread_id FROM messages WHERE id = OLD.message_id)
        AND c.message_id = m.id AND c.mailbox_id = OLD.mailbox_id
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        GROUP BY c.mailbox_id, m.thread_id;
END;

CREATE TRIGGER copy_snoozed_unlists AFTER INSERT ON snoozed
WHEN EXISTS (SELECT 1 FROM messages m JOIN mailbox_threads t ON t.mailbox_id = NEW.mailbox_id AND t.thread_id = m.thread_id
    WHERE m.id = NEW.message_id AND (t.newest_id = m.id OR t.newest_date = coalesce(m.date, -1)))
BEGIN
    DELETE FROM mailbox_threads WHERE mailbox_id = NEW.mailbox_id
        AND thread_id = (SELECT thread_id FROM messages WHERE id = NEW.message_id);
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
        FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = (SELECT thread_id FROM messages WHERE id = NEW.message_id)
        AND c.message_id = m.id AND c.mailbox_id = NEW.mailbox_id
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        GROUP BY c.mailbox_id, m.thread_id;
END;

CREATE TRIGGER message_left_thread_unlists AFTER UPDATE OF thread_id ON messages
WHEN NEW.thread_id != OLD.thread_id
    AND EXISTS (SELECT 1 FROM mailbox_messages c JOIN mailbox_threads t ON t.mailbox_id = c.mailbox_id
        WHERE c.message_id = NEW.id AND t.thread_id = OLD.thread_id
        AND (t.newest_id = NEW.id OR t.newest_date = coalesce(NEW.date, -1)))
BEGIN
    DELETE FROM mailbox_threads WHERE thread_id = OLD.thread_id
        AND mailbox_id IN (SELECT mailbox_id FROM mailbox_messages WHERE message_id = NEW.id);
    INSERT INTO mailbox_threads (mailbox_id, thread_id, newest_date, newest_id)
        SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
        FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = OLD.thread_id AND c.message_id = m.id
        AND c.mailbox_id IN (SELECT mailbox_id FROM mailbox_messages WHERE message_id = NEW.id)
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        GROUP BY c.mailbox_id, m.thread_id;
END;
