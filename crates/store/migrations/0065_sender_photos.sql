-- What gravatar.com answered about people who write to the user (#699): the photo it has, scaled down, as a
-- PNG; NULL when it has none, or the photo was let go. An address isn't asked about again before `ask_again`.
-- `used_at` is about when the photo was last shown: past the size limit the least used go first.
CREATE TABLE sender_photos (
    address TEXT PRIMARY KEY,
    photo BLOB,
    ask_again INTEGER NOT NULL,
    used_at INTEGER NOT NULL
);
