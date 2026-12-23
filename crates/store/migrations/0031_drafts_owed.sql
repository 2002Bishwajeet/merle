-- Drafts the user changed since their last save to the server was queued (#439), so a draft kept
-- just before a quit or crash still reaches the server's Drafts after the next start.
ALTER TABLE drafts ADD COLUMN owed INTEGER NOT NULL DEFAULT 0;
