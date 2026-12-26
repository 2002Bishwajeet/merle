-- Whether the user chose the account's photo or chose to have none: a photo from Google never takes its
-- place. When Google was last asked for the photo, in seconds since the epoch; NULL while it may not be.
ALTER TABLE accounts ADD COLUMN photo_chosen INTEGER NOT NULL DEFAULT FALSE;
ALTER TABLE accounts ADD COLUMN google_asked_at INTEGER;
UPDATE accounts SET photo_chosen = TRUE WHERE photo IS NOT NULL;
