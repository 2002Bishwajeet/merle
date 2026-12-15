-- Finding recipients' keys (#160): where each contact's key came from (`KeyOrigin::key`) and what
-- the user decided about it (`Acceptance::key`). Imported keys stay verified, as they were.
ALTER TABLE public_keys ADD COLUMN origin TEXT NOT NULL DEFAULT 'imported';
ALTER TABLE public_keys ADD COLUMN acceptance TEXT NOT NULL DEFAULT 'verified';
UPDATE public_keys SET origin = 'autocrypt', acceptance = 'undecided' WHERE autocrypt_at IS NOT NULL;

-- When each address's key was last looked up online (Unix seconds), whether one was found or
-- not, so an address is looked up at most once a day.
CREATE TABLE key_lookups (address TEXT PRIMARY KEY, at INTEGER NOT NULL) WITHOUT ROWID;
