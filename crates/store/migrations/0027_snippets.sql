-- The start of a message's readable text, on one line, for the message list (#252). Filled when
-- the body is stored; bodies stored before this are filled after open, off the UI thread
-- (`Store::fill_owed_snippets`).
ALTER TABLE messages ADD COLUMN snippet TEXT NOT NULL DEFAULT '';
