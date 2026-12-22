-- Where each attachment sits in its message (#416), so one can be read out of the stored body
-- without parsing the whole message. `section` is the IMAP section path, NULL for a row listed
-- before this migration; `sealed` marks an attachment of an encrypted message, never read out;
-- `body_start`..`body_end` is its still transfer-encoded content in the stored body, NULL when
-- the body was stored without it.
ALTER TABLE attachments ADD COLUMN section TEXT;
ALTER TABLE attachments ADD COLUMN encoding TEXT;
ALTER TABLE attachments ADD COLUMN sealed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE attachments ADD COLUMN body_start INTEGER;
ALTER TABLE attachments ADD COLUMN body_end INTEGER;
