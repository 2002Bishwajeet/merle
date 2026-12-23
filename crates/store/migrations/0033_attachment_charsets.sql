-- The charset each attachment's Content-Type gives (#494), so a text attachment read out of the
-- stored body by its place converts like one read from the parsed message. Text attachments
-- listed before this are placed again from their body the next time one is read.
ALTER TABLE attachments ADD COLUMN charset TEXT;
UPDATE attachments SET section = NULL WHERE NOT sealed AND mime_type LIKE 'text/%';
