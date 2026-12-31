-- What each line of a draft is and which of it is bold, italic, a link or an image: `body` was Markdown before, and
-- is the text alone now (#210). The drafts there are move in `drafts::backfill_formatting`.
ALTER TABLE drafts ADD COLUMN formatting TEXT NOT NULL DEFAULT '';
