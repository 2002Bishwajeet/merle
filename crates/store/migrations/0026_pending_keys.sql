-- A different key that Autocrypt offers for an address whose key the user accepted, verified or
-- rejected waits here for the user to review (#399), and when the mail offering it was sent (Unix
-- seconds). Dismissing it clears the key but keeps the time, so only newer mail offers another.
ALTER TABLE public_keys ADD COLUMN pending_key BLOB;
ALTER TABLE public_keys ADD COLUMN pending_at INTEGER;
