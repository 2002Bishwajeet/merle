-- What the user keeps to put in the messages they write (#914). `html` is `body` with its looks, and empty for
-- plain text.
CREATE TABLE templates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    subject TEXT NOT NULL,
    body TEXT NOT NULL,
    html TEXT NOT NULL
);
