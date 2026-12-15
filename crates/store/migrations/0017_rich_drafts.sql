-- Rich-text compose (#56). Drafts kept before were written as plain text.
ALTER TABLE drafts ADD COLUMN plain INTEGER NOT NULL DEFAULT 1;
ALTER TABLE drafts ADD COLUMN quoted_html TEXT NOT NULL DEFAULT '';
-- Images pasted or dropped into a draft's text, which names them `cid:<content_id>`.
CREATE TABLE draft_images (
    draft_id INTEGER NOT NULL,
    content_id TEXT NOT NULL,
    name TEXT NOT NULL,
    content_type TEXT NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (draft_id, content_id)
) WITHOUT ROWID;
-- Not a foreign key: saving a draft replaces its row, which would delete and rewrite its images
-- every few seconds. A REPLACE fires no delete trigger, so this one runs only when a draft goes.
CREATE TRIGGER draft_images_gone AFTER DELETE ON drafts BEGIN
    DELETE FROM draft_images WHERE draft_id = old.id;
END;
