-- The role the server marks a mailbox with, when another mailbox of the account already has it.
ALTER TABLE mailboxes ADD COLUMN spare_role TEXT;
