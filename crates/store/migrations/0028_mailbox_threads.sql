-- Each thread's newest message in each mailbox, so listing a mailbox walks an index instead of
-- grouping all its copies (#426). Snoozed copies don't count: a thread whose copies in a mailbox
-- are all snoozed has no row there. Undated messages count as date -1, so they sort last.
-- No foreign keys: a mailbox or message being deleted takes its rows out through the triggers.
CREATE TABLE mailbox_threads (
    mailbox_id INTEGER NOT NULL,
    thread_id INTEGER NOT NULL,
    newest_date INTEGER NOT NULL,
    newest_id INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, thread_id)
) WITHOUT ROWID;
CREATE INDEX mailbox_threads_newest ON mailbox_threads (mailbox_id, newest_date DESC, newest_id DESC);
INSERT INTO mailbox_threads
    SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
    FROM mailbox_messages c JOIN messages m ON m.id = c.message_id
    WHERE NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
    GROUP BY c.mailbox_id, m.thread_id;

-- A copy that shows can only raise its thread's newest date and id. One that stops showing changes
-- them only if its message held one, and then the pair is counted again from its copies. CROSS JOIN
-- keeps SQLite on the thread's messages rather than on every copy in the mailbox.

CREATE TRIGGER copy_added_lists AFTER INSERT ON mailbox_messages
WHEN NOT EXISTS (SELECT 1 FROM snoozed WHERE message_id = NEW.message_id AND mailbox_id = NEW.mailbox_id)
BEGIN
    INSERT INTO mailbox_threads SELECT NEW.mailbox_id, thread_id, coalesce(date, -1), id
        FROM messages WHERE id = NEW.message_id
        ON CONFLICT DO UPDATE SET newest_date = max(newest_date, excluded.newest_date),
            newest_id = max(newest_id, excluded.newest_id);
END;

CREATE TRIGGER copy_moved_in_lists AFTER UPDATE OF mailbox_id ON mailbox_messages
WHEN NEW.mailbox_id != OLD.mailbox_id
    AND NOT EXISTS (SELECT 1 FROM snoozed WHERE message_id = NEW.message_id AND mailbox_id = NEW.mailbox_id)
BEGIN
    INSERT INTO mailbox_threads SELECT NEW.mailbox_id, thread_id, coalesce(date, -1), id
        FROM messages WHERE id = NEW.message_id
        ON CONFLICT DO UPDATE SET newest_date = max(newest_date, excluded.newest_date),
            newest_id = max(newest_id, excluded.newest_id);
END;

CREATE TRIGGER copy_woken_lists AFTER DELETE ON snoozed
WHEN EXISTS (SELECT 1 FROM mailbox_messages WHERE message_id = OLD.message_id AND mailbox_id = OLD.mailbox_id)
BEGIN
    INSERT INTO mailbox_threads SELECT OLD.mailbox_id, thread_id, coalesce(date, -1), id
        FROM messages WHERE id = OLD.message_id
        ON CONFLICT DO UPDATE SET newest_date = max(newest_date, excluded.newest_date),
            newest_id = max(newest_id, excluded.newest_id);
END;

CREATE TRIGGER message_joined_thread_lists AFTER UPDATE OF thread_id ON messages
WHEN NEW.thread_id != OLD.thread_id
BEGIN
    INSERT INTO mailbox_threads SELECT c.mailbox_id, NEW.thread_id, coalesce(NEW.date, -1), NEW.id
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
    INSERT INTO mailbox_threads SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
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
    INSERT INTO mailbox_threads SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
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
    INSERT INTO mailbox_threads SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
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
    INSERT INTO mailbox_threads SELECT c.mailbox_id, m.thread_id, max(coalesce(m.date, -1)), max(m.id)
        FROM messages m CROSS JOIN mailbox_messages c
        WHERE m.thread_id = OLD.thread_id AND c.message_id = m.id
        AND c.mailbox_id IN (SELECT mailbox_id FROM mailbox_messages WHERE message_id = NEW.id)
        AND NOT EXISTS (SELECT 1 FROM snoozed s WHERE s.message_id = c.message_id AND s.mailbox_id = c.mailbox_id)
        GROUP BY c.mailbox_id, m.thread_id;
END;

-- A message's copies go before it does, while its thread can still be looked up.
CREATE TRIGGER message_deleted_takes_copies BEFORE DELETE ON messages BEGIN
    DELETE FROM mailbox_messages WHERE message_id = OLD.id;
END;
