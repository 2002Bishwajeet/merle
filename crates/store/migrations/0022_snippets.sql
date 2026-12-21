-- The start of a message's readable text, on one line, for the message list (#252). Filled when
-- the body is stored; messages fetched before this have none until their body is stored again.
ALTER TABLE messages ADD COLUMN snippet TEXT NOT NULL DEFAULT '';
