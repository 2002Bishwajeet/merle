-- What gravatar.com last answered for an account, asked only when the user wants to know: the address it was
-- asked about, NULL while it never was, and the picture it has, scaled down, as a PNG; NULL when it has none.
ALTER TABLE accounts ADD COLUMN gravatar_address TEXT;
ALTER TABLE accounts ADD COLUMN gravatar BLOB;
