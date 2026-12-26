-- Whether the server refused how an account signs in, so it needs signing in again. Read with
-- `failing_since`, and cleared with it.
ALTER TABLE accounts ADD COLUMN login_refused INTEGER NOT NULL DEFAULT 0;
