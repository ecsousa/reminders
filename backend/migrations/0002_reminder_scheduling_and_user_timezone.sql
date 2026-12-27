ALTER TABLE reminders ADD COLUMN trigger_type TEXT NOT NULL DEFAULT 'webhook';
ALTER TABLE reminders ADD COLUMN trigger_at TEXT;
ALTER TABLE reminders ADD COLUMN recurrence_time TEXT;
ALTER TABLE reminders ADD COLUMN recurrence_days TEXT;
ALTER TABLE reminders ADD COLUMN next_trigger_at TEXT;
ALTER TABLE reminders ADD COLUMN last_triggered_at TEXT;

CREATE INDEX IF NOT EXISTS idx_reminders_trigger_schedule
    ON reminders(trigger_type, trigger_at, next_trigger_at);

ALTER TABLE user_configs ADD COLUMN timezone TEXT;
