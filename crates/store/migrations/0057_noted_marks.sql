-- Whether the user's junk mark was noted with the action (#614), for a refusal or an undo to take back.
-- The junk filter's own moves note none.
ALTER TABLE outbox ADD COLUMN noted INTEGER NOT NULL DEFAULT 0;
UPDATE outbox SET noted = 1 WHERE action IN ('junk', 'notjunk');
