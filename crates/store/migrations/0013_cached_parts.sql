-- Attachments downloaded from the server, decoded, in chunks (#24). Keyed by the message, so a
-- new UIDVALIDITY or the message's removal drops them with it.
CREATE TABLE cached_parts (
    id INTEGER PRIMARY KEY,
    message_id INTEGER NOT NULL REFERENCES messages (id) ON DELETE CASCADE,
    part TEXT NOT NULL,
    size INTEGER NOT NULL,
    used_at INTEGER NOT NULL,
    UNIQUE (message_id, part)
);
CREATE TABLE cached_chunks (
    part_id INTEGER NOT NULL REFERENCES cached_parts (id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    bytes BLOB NOT NULL,
    PRIMARY KEY (part_id, seq)
);
