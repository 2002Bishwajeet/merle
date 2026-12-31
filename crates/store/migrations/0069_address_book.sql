-- The address book (#162). `contacts` only counts the addresses mail was seen from and sent to. `card` is the
-- whole vCard, and the columns before it what Merle shows of it. `words` is what the search looks in, and `sorts` what
-- the list is ordered by.
CREATE TABLE address_book (
    id INTEGER PRIMARY KEY,
    -- The account whose server has the contact too; NULL: kept only here.
    account_id INTEGER REFERENCES accounts (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    phone TEXT NOT NULL,
    organisation TEXT NOT NULL,
    notes TEXT NOT NULL,
    sorts TEXT NOT NULL,
    words TEXT NOT NULL,
    uid TEXT NOT NULL,
    card TEXT NOT NULL,
    -- Where the server has it and in which version. `served` is the card that the edits in `card` were made from: the
    -- server's, or the one added while nothing synced. With it the two can be merged.
    href TEXT,
    etag TEXT,
    served TEXT,
    -- What the server is still to be told: 1 `card`, 2 that the contact was deleted.
    waiting INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX address_book_sorts ON address_book (sorts, id);
CREATE INDEX address_book_uid ON address_book (uid);
CREATE UNIQUE INDEX address_book_href ON address_book (account_id, href) WHERE href IS NOT NULL;

CREATE TABLE address_book_emails (
    contact_id INTEGER NOT NULL REFERENCES address_book (id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    email TEXT NOT NULL,
    -- `email` in lower case, as `contacts` has it.
    address TEXT NOT NULL,
    -- What autocomplete looks in, as `contacts.words`.
    words TEXT NOT NULL,
    PRIMARY KEY (contact_id, position)
) WITHOUT ROWID;
CREATE INDEX address_book_emails_address ON address_book_emails (address);

-- The address book on its server (CardDAV) that an account's contacts sync with. No row: they don't.
CREATE TABLE contacts_servers (
    account_id INTEGER PRIMARY KEY REFERENCES accounts (id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    -- Whether the contacts kept only here were given to it, which happens once.
    given INTEGER NOT NULL DEFAULT 0
);

-- The cards on that server that Merle can't keep or show, in the version it looked at, so that they aren't downloaded
-- again until they change. A Merle that shows more of them has to empty it.
CREATE TABLE passed_over_cards (
    account_id INTEGER NOT NULL REFERENCES contacts_servers (account_id) ON DELETE CASCADE,
    href TEXT NOT NULL,
    etag TEXT NOT NULL,
    PRIMARY KEY (account_id, href)
) WITHOUT ROWID;
