-- The junk filter (#164). `junk_due`: 1 for new Inbox mail the filter has yet to
-- judge, 0 once it was, NULL for mail that never was the filter's to judge.
ALTER TABLE messages ADD COLUMN junk_due INTEGER;
CREATE INDEX messages_junk_due ON messages (account_id) WHERE junk_due;

-- What the filter learned per account: in how many junk and good messages it saw each word. The
-- empty word counts the messages.
CREATE TABLE junk_tokens (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    token TEXT NOT NULL,
    junk INTEGER NOT NULL DEFAULT 0,
    good INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, token)
) WITHOUT ROWID;

-- What the user marked each message: junk (1), good (0), or NULL once taken back, and what the filter
-- `learned` from it so far, with its words, one a line. The two differ until the filter catches up
-- off the UI thread; keeping the words lets it take back exactly what it counted.
CREATE TABLE junk_marks (
    message_id INTEGER PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    marked INTEGER,
    learned INTEGER,
    tokens TEXT NOT NULL DEFAULT ''
);
CREATE INDEX junk_marks_pending ON junk_marks (message_id) WHERE marked IS NOT learned;

-- The accounts whose junk settings differ from the default (engine::Junk).
CREATE TABLE junk_accounts (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    filter INTEGER NOT NULL,
    trust_server INTEGER NOT NULL
);

-- The mailboxes of a POP3 account are local, and now include Junk.
INSERT INTO mailboxes (account_id, name, role, uid_validity, uid_next, message_count)
SELECT id, 'Junk', 'junk', 1, 1, 0 FROM accounts WHERE protocol = 'pop3'
ON CONFLICT (account_id, name) DO NOTHING;
