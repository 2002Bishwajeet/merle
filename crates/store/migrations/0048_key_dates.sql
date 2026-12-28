-- When a secret key's backup file was written, and the public key as that file held it: the key may
-- have been extended since. NULL when it was never backed up, or before Merle kept the date.
ALTER TABLE secret_keys ADD COLUMN backup_at INTEGER;
ALTER TABLE secret_keys ADD COLUMN backup_key BLOB;
-- When the user marked the kept key as checked with its owner; NULL for one checked before.
ALTER TABLE public_keys ADD COLUMN checked_at INTEGER;
