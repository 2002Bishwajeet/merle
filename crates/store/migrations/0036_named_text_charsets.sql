-- Migration 0033 left out attachments read as text by their file name whatever type they have, such
-- as an application/csv one (#544): these too are placed again from their body the next time one is read.
UPDATE attachments SET section = NULL
WHERE NOT sealed AND charset IS NULL AND mime_type NOT LIKE 'text/%'
    AND (filename LIKE '%.txt' OR filename LIKE '%.csv' OR filename LIKE '%.ics' OR filename LIKE '%.md'
        OR filename LIKE '%.htm' OR filename LIKE '%.html');
