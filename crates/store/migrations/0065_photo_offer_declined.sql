-- "No thanks" to the offer of a photo, which is not made again for that account.
ALTER TABLE accounts ADD COLUMN photo_offer_declined INTEGER NOT NULL DEFAULT FALSE;
