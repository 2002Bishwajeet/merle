-- What the user calls an account (#53); NULL names it by its address.
ALTER TABLE accounts ADD COLUMN name TEXT;
