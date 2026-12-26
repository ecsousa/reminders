use crate::models::{Reminder, UserConfigRow};
use chrono::NaiveDateTime;
use std::path::PathBuf;
use tokio_rusqlite::Connection;

const DATETIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

pub async fn init_db(db_folder: &str) -> Connection {
    let mut db_path = PathBuf::from(db_folder);
    db_path.push("reminders.db3");

    tracing::info!("Using database file at: {}", db_path.display());

    let conn = Connection::open(db_path).await.expect("Failed to open db");
    init_schema(&conn).await;
    conn
}

pub async fn init_schema(conn: &Connection) {
    conn.call(|conn| {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS reminders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                username VARCHAR(32) NOT NULL,
                creation_time DATETIME NOT NULL,
                reminder_message TEXT NOT NULL
            )",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_reminders_username_creation_time ON reminders(username, creation_time)",
            [],
        )?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS user_configs (
                username TEXT PRIMARY KEY,
                api_key_hash TEXT NOT NULL UNIQUE,
                api_key_encrypted TEXT NOT NULL,
                notification_url TEXT,
                created_time DATETIME NOT NULL,
                updated_time DATETIME NOT NULL,
                api_key_last_used_time DATETIME
            )",
            [],
        )?;
        Ok::<(), rusqlite::Error>(())
    })
    .await
    .expect("Failed to initialize database schema");
}

fn now_formatted() -> (NaiveDateTime, String) {
    let now = chrono::Local::now().naive_local();
    let formatted = now.format(DATETIME_FORMAT).to_string();
    (now, formatted)
}

fn parse_dt(s: Option<String>) -> Option<NaiveDateTime> {
    s.and_then(|val| NaiveDateTime::parse_from_str(&val, DATETIME_FORMAT).ok())
}

pub async fn save_reminder(
    conn: &Connection,
    mut reminder: Reminder,
) -> Result<Reminder, tokio_rusqlite::Error> {
    let (now, formatted_date) = now_formatted();
    let username = reminder.username.clone().unwrap_or_default();
    let message = reminder.reminder_message.clone();

    conn.call(move |conn| {
        conn.execute(
            "INSERT INTO reminders (username, creation_time, reminder_message) VALUES (?1, ?2, ?3)",
            (&username, &formatted_date, &message),
        )?;
        let id = conn.last_insert_rowid();
        reminder.id = Some(id);
        reminder.created_time = Some(now);
        Ok(reminder)
    })
    .await
}

pub async fn find_all_by_username(
    conn: &Connection,
    username: String,
) -> Result<Vec<Reminder>, tokio_rusqlite::Error> {
    conn.call(move |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, username, creation_time, reminder_message FROM reminders WHERE username = ?1 ORDER BY creation_time ASC",
        )?;
        let reminder_iter = stmt.query_map([&username], |row| {
            let creation_time_str: String = row.get(2)?;
            let created_time = NaiveDateTime::parse_from_str(&creation_time_str, DATETIME_FORMAT).ok();
            Ok(Reminder {
                id: row.get(0)?,
                username: row.get(1)?,
                created_time,
                reminder_message: row.get(3)?,
            })
        })?;

        let mut reminders = Vec::new();
        for r in reminder_iter {
            reminders.push(r?);
        }
        Ok(reminders)
    })
    .await
}

pub async fn delete_by_id_and_username(
    conn: &Connection,
    id: i64,
    username: String,
) -> Result<usize, tokio_rusqlite::Error> {
    conn.call(move |conn| {
        let deleted = conn.execute(
            "DELETE FROM reminders WHERE id = ?1 AND username = ?2",
            (id, &username),
        )?;
        Ok(deleted)
    })
    .await
}

fn read_user_config_sync(
    conn: &rusqlite::Connection,
    username: &str,
) -> Result<Option<UserConfigRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT username, api_key_encrypted, notification_url, api_key_last_used_time
         FROM user_configs WHERE username = ?1",
    )?;
    let mut rows = stmt.query([username])?;
    if let Some(row) = rows.next()? {
        let last_used: Option<String> = row.get(3)?;
        Ok(Some(UserConfigRow {
            username: row.get(0)?,
            api_key_encrypted: row.get(1)?,
            notification_url: row.get(2)?,
            api_key_last_used_time: parse_dt(last_used),
        }))
    } else {
        Ok(None)
    }
}

pub async fn get_or_create_user_config(
    conn: &Connection,
    username: String,
    api_key_hash: String,
    api_key_encrypted: String,
) -> Result<UserConfigRow, tokio_rusqlite::Error> {
    let (_, now_str) = now_formatted();
    conn.call(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO user_configs
                (username, api_key_hash, api_key_encrypted, notification_url, created_time, updated_time, api_key_last_used_time)
             VALUES (?1, ?2, ?3, NULL, ?4, ?4, NULL)",
            (&username, &api_key_hash, &api_key_encrypted, &now_str),
        )?;
        let row = read_user_config_sync(conn, &username)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        Ok(row)
    })
    .await
}

pub async fn get_user_config(
    conn: &Connection,
    username: String,
) -> Result<Option<UserConfigRow>, tokio_rusqlite::Error> {
    conn.call(move |conn| read_user_config_sync(conn, &username))
        .await
}

pub async fn rotate_user_api_key(
    conn: &Connection,
    username: String,
    new_hash: String,
    new_encrypted: String,
) -> Result<UserConfigRow, tokio_rusqlite::Error> {
    let (_, now_str) = now_formatted();
    conn.call(move |conn| {
        let updated = conn.execute(
            "UPDATE user_configs
             SET api_key_hash = ?1, api_key_encrypted = ?2, api_key_last_used_time = NULL, updated_time = ?3
             WHERE username = ?4",
            (&new_hash, &new_encrypted, &now_str, &username),
        )?;
        if updated == 0 {
            conn.execute(
                "INSERT INTO user_configs
                    (username, api_key_hash, api_key_encrypted, notification_url, created_time, updated_time, api_key_last_used_time)
                 VALUES (?1, ?2, ?3, NULL, ?4, ?4, NULL)",
                (&username, &new_hash, &new_encrypted, &now_str),
            )?;
        }
        let row = read_user_config_sync(conn, &username)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        Ok(row)
    })
    .await
}

pub async fn update_user_notification_url(
    conn: &Connection,
    username: String,
    notification_url: Option<String>,
    fallback_hash: String,
    fallback_encrypted: String,
) -> Result<UserConfigRow, tokio_rusqlite::Error> {
    let (_, now_str) = now_formatted();
    conn.call(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO user_configs
                (username, api_key_hash, api_key_encrypted, notification_url, created_time, updated_time, api_key_last_used_time)
             VALUES (?1, ?2, ?3, NULL, ?4, ?4, NULL)",
            (&username, &fallback_hash, &fallback_encrypted, &now_str),
        )?;
        conn.execute(
            "UPDATE user_configs
             SET notification_url = ?1, updated_time = ?2
             WHERE username = ?3",
            (&notification_url, &now_str, &username),
        )?;
        let row = read_user_config_sync(conn, &username)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        Ok(row)
    })
    .await
}

pub async fn find_username_by_api_key_hash(
    conn: &Connection,
    api_key_hash: String,
) -> Result<Option<String>, tokio_rusqlite::Error> {
    conn.call(move |conn| {
        let mut stmt = conn.prepare("SELECT username FROM user_configs WHERE api_key_hash = ?1")?;
        let mut rows = stmt.query([&api_key_hash])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    })
    .await
}

pub async fn touch_api_key_last_used(
    conn: &Connection,
    username: String,
) -> Result<(), tokio_rusqlite::Error> {
    let (_, now_str) = now_formatted();
    conn.call(move |conn| {
        conn.execute(
            "UPDATE user_configs SET api_key_last_used_time = ?1 WHERE username = ?2",
            (&now_str, &username),
        )?;
        Ok(())
    })
    .await
}
