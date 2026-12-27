CREATE TABLE IF NOT EXISTS reminders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    username VARCHAR(32) NOT NULL,
    creation_time DATETIME NOT NULL,
    reminder_message TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_reminders_username_creation_time
    ON reminders(username, creation_time);

CREATE TABLE IF NOT EXISTS user_configs (
    username TEXT PRIMARY KEY,
    api_key_hash TEXT NOT NULL UNIQUE,
    api_key_encrypted TEXT NOT NULL,
    notification_url TEXT,
    created_time DATETIME NOT NULL,
    updated_time DATETIME NOT NULL,
    api_key_last_used_time DATETIME
);
