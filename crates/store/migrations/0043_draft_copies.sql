-- A version whose copy this computer moved out of Drafts: the server still has it, elsewhere.
ALTER TABLE draft_versions ADD COLUMN moved_out INTEGER NOT NULL DEFAULT 0;
-- A version Drafts may not list yet, with no older copy of the draft listed there either.
ALTER TABLE draft_versions ADD COLUMN alone INTEGER NOT NULL DEFAULT 0;
-- The drafts whose last save the server took without saying its UID.
CREATE TABLE draft_blind_saves (
    draft INTEGER PRIMARY KEY
);
-- As for draft_images: a REPLACE fires no delete trigger, so this runs only when a draft goes.
CREATE TRIGGER draft_blind_saves_gone AFTER DELETE ON drafts BEGIN
    DELETE FROM draft_blind_saves WHERE draft = old.id;
END;
