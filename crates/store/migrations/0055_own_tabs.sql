-- Tabs of the user's own (#692). Every tab over the Inbox, in order: `built_in` is the key of one Merle
-- comes with (engine::Category) and NULL for the user's own, whose key is 'own-' and its id. A NULL
-- `name` is the one the tab comes with. An id is never given out again, so no old move can land in a new tab.
CREATE TABLE category_tabs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    built_in TEXT UNIQUE,
    place INTEGER NOT NULL,
    name TEXT,
    hidden INTEGER NOT NULL DEFAULT 0,
    learn INTEGER NOT NULL DEFAULT 1
);
WITH built_in (key, place) AS (
    VALUES ('primary', 0), ('updates', 1), ('promotions', 2), ('social', 3), ('forums', 4))
INSERT INTO category_tabs (built_in, place, name, hidden)
    SELECT key, place,
        (SELECT value FROM settings WHERE name = 'category_name_' || key AND value != ''),
        key != 'primary' AND EXISTS (SELECT 1 FROM settings WHERE name = 'category_off_' || key AND value = '1')
    FROM built_in ORDER BY place;
DELETE FROM settings WHERE name GLOB 'category_off_*' OR name GLOB 'category_name_*';

-- What sends mail to a tab of the user's own: `kind` is 'from', 'subject' or 'list' (engine::TabRule).
CREATE TABLE category_rules (
    id INTEGER PRIMARY KEY,
    tab INTEGER NOT NULL REFERENCES category_tabs (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    value TEXT NOT NULL,
    UNIQUE (tab, kind, value)
);

-- As the in_* columns of junk_tokens, for the user's own tabs.
CREATE TABLE category_words (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    token TEXT NOT NULL,
    tab INTEGER NOT NULL REFERENCES category_tabs (id) ON DELETE CASCADE,
    seen INTEGER NOT NULL,
    PRIMARY KEY (account_id, token, tab)
) WITHOUT ROWID;
CREATE INDEX category_words_tab ON category_words (tab);

-- The accounts whose Inbox is being filed again, newest first, since the tabs changed: the messages with
-- an id under `below` are still to come. `round` is a new one each time it starts over.
CREATE TABLE category_refiling (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    round INTEGER NOT NULL,
    below INTEGER NOT NULL
);

-- `messages.category_due` can now also be 2: due once more, so no reason to fetch the body of.
-- `list_id`: the List-Id of its header, '' without one, NULL for messages stored before it was kept.
ALTER TABLE messages ADD COLUMN list_id TEXT;
CREATE INDEX messages_in_own_tabs ON messages (category) WHERE category GLOB 'own-*';
