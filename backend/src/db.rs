use crate::migrations;
use crate::models::{Reminder, TriggerType, UserConfigRow};
use crate::schedule;
use chrono::{DateTime, NaiveDateTime, Utc};
use std::path::PathBuf;
use tokio_rusqlite::Connection;

const DATETIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

const REMINDER_SELECT_COLS: &str =
    "id, username, creation_time, reminder_message, trigger_type, trigger_at, recurrence_time, recurrence_days, next_trigger_at, last_triggered_at";

pub async fn init_db(db_folder: &str) -> Connection {
    let mut db_path = PathBuf::from(db_folder);
    db_path.push("reminders.db3");

    tracing::info!("Using database file at: {}", db_path.display());

    let conn = Connection::open(db_path).await.expect("Failed to open db");
    init_schema(&conn).await;
    conn
}

pub async fn init_schema(conn: &Connection) {
    init_schema_result(conn)
        .await
        .expect("Failed to initialize database schema");
}

pub async fn init_schema_result(conn: &Connection) -> Result<(), String> {
    conn.call(|conn| {
        migrations::run_migrations(conn).map_err(|msg| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(msg)))
        })
    })
    .await
    .map_err(|e| e.to_string())
}

fn now_formatted() -> (NaiveDateTime, String) {
    let now = chrono::Local::now().naive_local();
    let formatted = now.format(DATETIME_FORMAT).to_string();
    (now, formatted)
}

fn parse_dt(s: Option<String>) -> Option<NaiveDateTime> {
    s.and_then(|val| NaiveDateTime::parse_from_str(&val, DATETIME_FORMAT).ok())
}

fn row_to_reminder(row: &rusqlite::Row<'_>) -> Result<Reminder, rusqlite::Error> {
    let creation_time_str: String = row.get(2)?;
    let created_time = NaiveDateTime::parse_from_str(&creation_time_str, DATETIME_FORMAT).ok();
    let trigger_type_str: String = row.get(4)?;
    let recurrence_days_str: Option<String> = row.get(7)?;
    Ok(Reminder {
        id: row.get(0)?,
        username: row.get(1)?,
        created_time,
        reminder_message: row.get(3)?,
        trigger_type: TriggerType::from_db_str(&trigger_type_str),
        trigger_at: row.get(5)?,
        recurrence_time: row.get(6)?,
        recurrence_days: schedule::days_from_db_string(recurrence_days_str),
        next_trigger_at: row.get(8)?,
        last_triggered_at: row.get(9)?,
    })
}

pub async fn save_reminder(
    conn: &Connection,
    mut reminder: Reminder,
) -> Result<Reminder, tokio_rusqlite::Error> {
    let (now, formatted_date) = now_formatted();
    let username = reminder.username.clone().unwrap_or_default();
    let message = reminder.reminder_message.clone();
    let trigger_type = reminder.trigger_type.as_str().to_string();
    let trigger_at = reminder.trigger_at.clone();
    let recurrence_time = reminder.recurrence_time.clone();
    let recurrence_days_db = reminder
        .recurrence_days
        .as_ref()
        .map(|d| schedule::days_to_db_string(d));
    let next_trigger_at = reminder.next_trigger_at.clone();
    let last_triggered_at = reminder.last_triggered_at.clone();

    conn.call(move |conn| {
        conn.execute(
            "INSERT INTO reminders (
                username, creation_time, reminder_message,
                trigger_type, trigger_at, recurrence_time, recurrence_days, next_trigger_at, last_triggered_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            (
                &username,
                &formatted_date,
                &message,
                &trigger_type,
                &trigger_at,
                &recurrence_time,
                &recurrence_days_db,
                &next_trigger_at,
                &last_triggered_at,
            ),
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
        let sql = format!(
            "SELECT {} FROM reminders WHERE username = ?1 ORDER BY creation_time ASC",
            REMINDER_SELECT_COLS
        );
        let mut stmt = conn.prepare(&sql)?;
        let reminder_iter = stmt.query_map([&username], row_to_reminder)?;

        let mut reminders = Vec::new();
        for r in reminder_iter {
            reminders.push(r?);
        }
        Ok(reminders)
    })
    .await
}

pub async fn find_due_webhook_reminders(
    conn: &Connection,
    username: String,
    now_utc_minute: String,
) -> Result<Vec<Reminder>, tokio_rusqlite::Error> {
    conn.call(move |conn| {
        let sql = format!(
            "SELECT {} FROM reminders
             WHERE username = ?1
               AND (
                 trigger_type = 'webhook'
                 OR (trigger_type = 'webhook_not_before' AND trigger_at IS NOT NULL AND trigger_at <= ?2)
               )
             ORDER BY creation_time ASC",
            REMINDER_SELECT_COLS
        );
        let mut stmt = conn.prepare(&sql)?;
        let reminder_iter = stmt.query_map((&username, &now_utc_minute), row_to_reminder)?;

        let mut reminders = Vec::new();
        for r in reminder_iter {
            reminders.push(r?);
        }
        Ok(reminders)
    })
    .await
}

pub async fn find_due_scheduled_and_recurring(
    conn: &Connection,
    now_utc_minute: String,
) -> Result<Vec<Reminder>, tokio_rusqlite::Error> {
    conn.call(move |conn| {
        let sql = format!(
            "SELECT {} FROM reminders
             WHERE (trigger_type = 'scheduled' AND trigger_at IS NOT NULL AND trigger_at <= ?1)
                OR (trigger_type = 'recurring' AND next_trigger_at IS NOT NULL AND next_trigger_at <= ?1)
             ORDER BY creation_time ASC",
            REMINDER_SELECT_COLS
        );
        let mut stmt = conn.prepare(&sql)?;
        let reminder_iter = stmt.query_map([&now_utc_minute], row_to_reminder)?;

        let mut reminders = Vec::new();
        for r in reminder_iter {
            reminders.push(r?);
        }
        Ok(reminders)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn update_reminder(
    conn: &Connection,
    id: i64,
    username: String,
    reminder_message: String,
    trigger_type: TriggerType,
    trigger_at: Option<String>,
    recurrence_time: Option<String>,
    recurrence_days: Option<Vec<String>>,
    next_trigger_at: Option<String>,
) -> Result<Option<Reminder>, tokio_rusqlite::Error> {
    let trigger_type_str = trigger_type.as_str().to_string();
    let recurrence_days_db = recurrence_days
        .as_ref()
        .map(|d| schedule::days_to_db_string(d));

    conn.call(move |conn| {
        let updated = conn.execute(
            "UPDATE reminders
             SET reminder_message = ?1,
                 trigger_type = ?2,
                 trigger_at = ?3,
                 recurrence_time = ?4,
                 recurrence_days = ?5,
                 next_trigger_at = ?6,
                 last_triggered_at = CASE
                     WHEN trigger_type = 'recurring' AND ?2 = 'recurring' THEN last_triggered_at
                     ELSE NULL
                 END
             WHERE id = ?7 AND username = ?8",
            (
                &reminder_message,
                &trigger_type_str,
                &trigger_at,
                &recurrence_time,
                &recurrence_days_db,
                &next_trigger_at,
                id,
                &username,
            ),
        )?;

        if updated == 0 {
            return Ok(None);
        }

        let sql = format!(
            "SELECT {} FROM reminders WHERE id = ?1 AND username = ?2",
            REMINDER_SELECT_COLS
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query((id, &username))?;
        if let Some(row) = rows.next()? {
            Ok(Some(row_to_reminder(row)?))
        } else {
            Ok(None)
        }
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

pub async fn delete_scheduled_if_unchanged(
    conn: &Connection,
    id: i64,
    username: String,
    expected_trigger_at: String,
) -> Result<usize, tokio_rusqlite::Error> {
    conn.call(move |conn| {
        let deleted = conn.execute(
            "DELETE FROM reminders
             WHERE id = ?1 AND username = ?2 AND trigger_type = 'scheduled' AND trigger_at = ?3",
            (id, &username, &expected_trigger_at),
        )?;
        Ok(deleted)
    })
    .await
}

pub async fn advance_recurring_if_unchanged(
    conn: &Connection,
    id: i64,
    username: String,
    expected_next_trigger_at: String,
    new_next_trigger_at: String,
    new_last_triggered_at: Option<String>,
) -> Result<usize, tokio_rusqlite::Error> {
    conn.call(move |conn| {
        let updated = if let Some(last_triggered) = new_last_triggered_at {
            conn.execute(
                "UPDATE reminders
                 SET next_trigger_at = ?1, last_triggered_at = ?2
                 WHERE id = ?3 AND username = ?4 AND trigger_type = 'recurring' AND next_trigger_at = ?5",
                (
                    &new_next_trigger_at,
                    &last_triggered,
                    id,
                    &username,
                    &expected_next_trigger_at,
                ),
            )?
        } else {
            conn.execute(
                "UPDATE reminders
                 SET next_trigger_at = ?1
                 WHERE id = ?2 AND username = ?3 AND trigger_type = 'recurring' AND next_trigger_at = ?4",
                (
                    &new_next_trigger_at,
                    id,
                    &username,
                    &expected_next_trigger_at,
                ),
            )?
        };
        Ok(updated)
    })
    .await
}

fn read_user_config_sync(
    conn: &rusqlite::Connection,
    username: &str,
) -> Result<Option<UserConfigRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT username, api_key_encrypted, notification_url, timezone, api_key_last_used_time
         FROM user_configs WHERE username = ?1",
    )?;
    let mut rows = stmt.query([username])?;
    if let Some(row) = rows.next()? {
        let last_used: Option<String> = row.get(4)?;
        Ok(Some(UserConfigRow {
            username: row.get(0)?,
            api_key_encrypted: row.get(1)?,
            notification_url: row.get(2)?,
            timezone: row.get(3)?,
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
                (username, api_key_hash, api_key_encrypted, notification_url, timezone, created_time, updated_time, api_key_last_used_time)
             VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?4, NULL)",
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
                    (username, api_key_hash, api_key_encrypted, notification_url, timezone, created_time, updated_time, api_key_last_used_time)
                 VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?4, NULL)",
                (&username, &new_hash, &new_encrypted, &now_str),
            )?;
        }
        let row = read_user_config_sync(conn, &username)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        Ok(row)
    })
    .await
}

pub async fn update_user_config(
    conn: &Connection,
    username: String,
    notification_url_patch: Option<Option<String>>,
    timezone_patch: Option<Option<String>>,
    fallback_hash: String,
    fallback_encrypted: String,
    now_utc: DateTime<Utc>,
) -> Result<UserConfigRow, tokio_rusqlite::Error> {
    let (_, now_str) = now_formatted();
    conn.call(move |conn| {
        let tx = conn.transaction()?;

        tx.execute(
            "INSERT OR IGNORE INTO user_configs
                (username, api_key_hash, api_key_encrypted, notification_url, timezone, created_time, updated_time, api_key_last_used_time)
             VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?4, NULL)",
            (&username, &fallback_hash, &fallback_encrypted, &now_str),
        )?;

        if let Some(notification_url) = notification_url_patch {
            tx.execute(
                "UPDATE user_configs
                 SET notification_url = ?1, updated_time = ?2
                 WHERE username = ?3",
                (&notification_url, &now_str, &username),
            )?;
        }

        if let Some(timezone_val) = timezone_patch {
            tx.execute(
                "UPDATE user_configs
                 SET timezone = ?1, updated_time = ?2
                 WHERE username = ?3",
                (&timezone_val, &now_str, &username),
            )?;

            let tz = schedule::resolve_user_timezone(timezone_val.as_deref());
            let mut recurring_rows: Vec<(i64, String, Vec<String>)> = Vec::new();
            {
                let mut stmt = tx.prepare(
                    "SELECT id, recurrence_time, recurrence_days
                     FROM reminders
                     WHERE username = ?1 AND trigger_type = 'recurring'",
                )?;
                let mut rows = stmt.query([&username])?;
                while let Some(row) = rows.next()? {
                    let id: i64 = row.get(0)?;
                    let rec_time: Option<String> = row.get(1)?;
                    let rec_days: Option<String> = row.get(2)?;
                    if let (Some(t), Some(days)) = (rec_time, schedule::days_from_db_string(rec_days)) {
                        recurring_rows.push((id, t, days));
                    }
                }
            }

            for (id, rec_time, rec_days) in recurring_rows {
                if let Ok(next_dt) = schedule::compute_next_trigger_at(&rec_time, &rec_days, tz, now_utc) {
                    let next_str = schedule::format_utc_minute(next_dt);
                    tx.execute(
                        "UPDATE reminders SET next_trigger_at = ?1 WHERE id = ?2 AND username = ?3",
                        (&next_str, id, &username),
                    )?;
                }
            }
        }

        tx.commit()?;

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
