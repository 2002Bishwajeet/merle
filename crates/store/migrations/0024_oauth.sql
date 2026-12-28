-- Accounts that sign in with OAuth 2.0 (#165) name their provider ('google' or 'microsoft'); NULL
-- signs in with a password. The refresh token, like a password, stays in the OS keyring.
ALTER TABLE accounts ADD COLUMN oauth TEXT;
