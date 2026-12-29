-- What the category model learned moves out of the junk filter's words (#693): category_words now holds, for
-- every tab, in how many of the messages moved there it saw each word. The empty word counts the messages.
-- `tab` is an id of category_tabs without a foreign key, whose index would double the table: delete_tab
-- deletes its words.
ALTER TABLE category_words RENAME TO own_tab_words;
CREATE TABLE category_words (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    token TEXT NOT NULL,
    tab INTEGER NOT NULL,
    seen INTEGER NOT NULL,
    PRIMARY KEY (account_id, token, tab)
) WITHOUT ROWID;
INSERT INTO category_words SELECT account_id, token, tab, seen FROM own_tab_words;
DROP TABLE own_tab_words;
INSERT INTO category_words (account_id, token, tab, seen)
    SELECT account_id, token, id, CASE built_in WHEN 'primary' THEN in_primary WHEN 'updates' THEN in_updates
        WHEN 'promotions' THEN in_promotions WHEN 'social' THEN in_social WHEN 'forums' THEN in_forums END AS times
    FROM junk_tokens JOIN category_tabs ON built_in IS NOT NULL WHERE times > 0;
DELETE FROM junk_tokens WHERE junk = 0 AND good = 0;
ALTER TABLE junk_tokens DROP COLUMN in_primary;
ALTER TABLE junk_tokens DROP COLUMN in_updates;
ALTER TABLE junk_tokens DROP COLUMN in_promotions;
ALTER TABLE junk_tokens DROP COLUMN in_social;
ALTER TABLE junk_tokens DROP COLUMN in_forums;

-- The model remembers the last messages moved to each tab and forgets the ones before (Lessons::newest):
-- `lesson` numbers those it learned from, in order. One it forgot has no `tokens` left, but keeps its number
-- to be learned from again once later ones are taken back.
ALTER TABLE category_marks ADD COLUMN lesson INTEGER;
CREATE INDEX category_marks_lessons ON category_marks (learned, lesson) WHERE tokens != '';
