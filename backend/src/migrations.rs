use crate::crypto;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_initial_schema",
        sql: include_str!("../migrations/0001_initial_schema.sql"),
    },
    Migration {
        version: 2,
        name: "0002_reminder_scheduling_and_user_timezone",
        sql: include_str!("../migrations/0002_reminder_scheduling_and_user_timezone.sql"),
    },
];

pub fn run_migrations(conn: &mut rusqlite::Connection) -> Result<(), String> {
    run_migrations_with(conn, MIGRATIONS)
}

pub fn run_migrations_with(
    conn: &mut rusqlite::Connection,
    migrations: &[Migration],
) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            checksum TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("Failed to create schema_migrations table: {}", e))?;

    let mut applied: HashMap<i64, (String, String)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT version, name, checksum FROM schema_migrations")
            .map_err(|e| format!("Failed to query schema_migrations: {}", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("Failed to read schema_migrations: {}", e))?;

        for row in rows {
            let (version, name, checksum) =
                row.map_err(|e| format!("Failed to parse schema_migrations row: {}", e))?;
            applied.insert(version, (name, checksum));
        }
    }

    for migration in migrations {
        let checksum = crypto::sha256_hex(migration.sql);

        if let Some((stored_name, stored_checksum)) = applied.get(&migration.version) {
            if stored_checksum != &checksum {
                return Err(format!(
                    "Migration checksum mismatch for version {} ({}): stored '{}' ({}), expected '{}'",
                    migration.version, migration.name, stored_checksum, stored_name, checksum
                ));
            }
            continue;
        }

        let tx = conn.transaction().map_err(|e| {
            format!(
                "Failed to begin transaction for migration {} ({}): {}",
                migration.version, migration.name, e
            )
        })?;

        tx.execute_batch(migration.sql).map_err(|e| {
            format!(
                "Failed to execute migration {} ({}): {}",
                migration.version, migration.name, e
            )
        })?;

        let applied_at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        tx.execute(
            "INSERT INTO schema_migrations (version, name, checksum, applied_at) VALUES (?1, ?2, ?3, ?4)",
            (migration.version, migration.name, &checksum, &applied_at),
        )
        .map_err(|e| {
            format!(
                "Failed to record migration {} ({}): {}",
                migration.version, migration.name, e
            )
        })?;

        tx.commit().map_err(|e| {
            format!(
                "Failed to commit migration {} ({}): {}",
                migration.version, migration.name, e
            )
        })?;

        tracing::info!(
            "Applied database migration {} ({})",
            migration.version,
            migration.name
        );
    }

    Ok(())
}
