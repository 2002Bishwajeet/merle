-- When a contact last wrote to the user (#691); `last_seen` counts mail the user sent them too. NULL: never,
-- or not known. The store fills it in for the contacts already here (store/src/contacts.rs,
-- `backfill_wrote_at`).
ALTER TABLE contacts ADD COLUMN wrote_at INTEGER;
