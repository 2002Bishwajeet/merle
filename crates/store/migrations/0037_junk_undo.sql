-- What an undo of a junk mark puts back (#543): how the message was `marked` before, and whether the
-- mark `swapped` the opposite keyword off it.
ALTER TABLE junk_marks ADD COLUMN previous INTEGER;
ALTER TABLE junk_marks ADD COLUMN swapped INTEGER NOT NULL DEFAULT 0;

-- messages.junk_due is from now on the UID of the first new Inbox copy to judge, rather than 1: a
-- message delivered twice has several. The 1 of a message still to judge covers them all.
