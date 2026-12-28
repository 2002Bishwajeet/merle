-- The photo an account is drawn with, already cropped and scaled down, as a PNG; and when its sync
-- first failed after it last worked, in seconds since the epoch.
ALTER TABLE accounts ADD COLUMN photo BLOB;
ALTER TABLE accounts ADD COLUMN failing_since INTEGER;
