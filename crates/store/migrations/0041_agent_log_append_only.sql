-- The agents' activity log only grows (ADR-0008): no code changes a line of it, or deletes one before the year that
-- docs/SECURITY-SERVER.md promises to keep it.
CREATE TRIGGER agent_log_is_not_changed BEFORE UPDATE ON agent_log
BEGIN
    SELECT RAISE(ABORT, 'the agent log is append-only');
END;

CREATE TRIGGER agent_log_is_kept_a_year BEFORE DELETE ON agent_log
WHEN OLD.at > unixepoch() - 365 * 86400
BEGIN
    SELECT RAISE(ABORT, 'the agent log is kept for 365 days');
END;
