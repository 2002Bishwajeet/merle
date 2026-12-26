-- Whether Google's name was offered for the account's empty one: after that an empty name is the user's choice.
ALTER TABLE accounts ADD COLUMN google_name_offered INTEGER NOT NULL DEFAULT FALSE;
UPDATE accounts SET google_name_offered = TRUE WHERE google_asked_at IS NOT NULL;
