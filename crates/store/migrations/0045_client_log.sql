-- What the owner and their clients do on a server (docs/SECURITY-SERVER.md, LOG-2 to LOG-4), kept as the agents'
-- activity log is. `session` is a client session's internal number, NULL for the server's own command line, and
-- `source` is where the action came from: 'cli', or an address.
CREATE TABLE client_log (
    id         INTEGER PRIMARY KEY,
    at         INTEGER NOT NULL,
    session    INTEGER,
    action     TEXT NOT NULL,
    account_id INTEGER,
    mailbox_id INTEGER,
    outcome    TEXT NOT NULL,
    source     TEXT NOT NULL
);

CREATE TRIGGER client_log_is_not_changed BEFORE UPDATE ON client_log
BEGIN
    SELECT RAISE(ABORT, 'the client log is append-only');
END;

CREATE TRIGGER client_log_is_kept_a_year BEFORE DELETE ON client_log
WHEN OLD.at > unixepoch() - 365 * 86400
BEGIN
    SELECT RAISE(ABORT, 'the client log is kept for 365 days');
END;
