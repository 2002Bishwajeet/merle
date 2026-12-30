-- Finds the messages just before and after one among those with its subject.
DROP INDEX messages_by_thread_subject;
CREATE INDEX messages_by_thread_subject ON messages (account_id, thread_subject, coalesce(date, -1));
