use chrono::{DateTime, Duration as ChronoDuration, Utc};
use reqwest::Client;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio_rusqlite::Connection;

use crate::{
    db,
    handlers::AppState,
    models::{TriggerType, UserConfigRow},
    schedule,
};

const RECURRING_OVERDUE_GRACE_MINUTES: i64 = 15;
const FAILURE_COOLDOWN_MINUTES: i64 = 5;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SchedulerTickReport {
    pub delivered: usize,
    pub skipped_stale: usize,
    pub failed: usize,
    pub skipped_cooldown: usize,
}

/// Shared Apprise/webhook notification delivery helper (3 attempts, 1s retry).
/// Never logs the notification URL.
pub async fn send_apprise_notification(
    web_client: &Client,
    notification_url: &str,
    message: &str,
) -> bool {
    let payload = json!({
        "body": message,
        "title": "Reminder"
    });

    for attempt in 1..=3 {
        let req = web_client
            .post(notification_url)
            .json(&payload)
            .send()
            .await;

        match req {
            Ok(resp) if resp.status().is_success() => return true,
            _ => {
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    false
}

pub async fn run_scheduler_tick(
    db_conn: &Connection,
    web_client: &Client,
    now_utc: DateTime<Utc>,
    cooldowns: &mut HashMap<i64, DateTime<Utc>>,
) -> SchedulerTickReport {
    let mut report = SchedulerTickReport::default();
    let now_minute = schedule::truncate_to_minute(now_utc);
    let now_str = schedule::format_utc_minute(now_minute);

    // Prune expired cooldowns
    cooldowns.retain(|_, retry_after| *retry_after > now_utc);

    let due_reminders = match db::find_due_scheduled_and_recurring(db_conn, now_str.clone()).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("Scheduler failed to query due reminders: {}", e);
            return report;
        }
    };

    if due_reminders.is_empty() {
        return report;
    }

    let mut config_cache: HashMap<String, Option<UserConfigRow>> = HashMap::new();

    for reminder in due_reminders {
        let (Some(id), Some(username)) = (reminder.id, reminder.username.clone()) else {
            continue;
        };

        if let Some(retry_after) = cooldowns.get(&id) {
            if *retry_after > now_utc {
                report.skipped_cooldown += 1;
                continue;
            }
        }

        if !config_cache.contains_key(&username) {
            match db::get_user_config(db_conn, username.clone()).await {
                Ok(cfg) => {
                    config_cache.insert(username.clone(), cfg);
                }
                Err(e) => {
                    tracing::error!(
                        "Scheduler failed to load config for user {}: {}",
                        username,
                        e
                    );
                    report.failed += 1;
                    cooldowns.insert(
                        id,
                        now_utc + ChronoDuration::minutes(FAILURE_COOLDOWN_MINUTES),
                    );
                    continue;
                }
            }
        }

        let user_cfg = config_cache.get(&username).and_then(|c| c.as_ref());
        let notification_url = user_cfg
            .and_then(|c| c.notification_url.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match reminder.trigger_type {
            TriggerType::Scheduled => {
                let Some(original_trigger_at) = reminder.trigger_at.clone() else {
                    continue;
                };
                let Some(url) = notification_url else {
                    tracing::warn!(
                        "Skipping scheduled reminder {} for user {}: notification_url not configured",
                        id,
                        username
                    );
                    report.failed += 1;
                    cooldowns.insert(
                        id,
                        now_utc + ChronoDuration::minutes(FAILURE_COOLDOWN_MINUTES),
                    );
                    continue;
                };

                if send_apprise_notification(web_client, url, &reminder.reminder_message).await {
                    match db::delete_scheduled_if_unchanged(
                        db_conn,
                        id,
                        username.clone(),
                        original_trigger_at,
                    )
                    .await
                    {
                        Ok(deleted) => {
                            if deleted == 0 {
                                tracing::info!(
                                    "Scheduled reminder {} was modified concurrently; skipping delete",
                                    id
                                );
                            }
                            report.delivered += 1;
                            cooldowns.remove(&id);
                        }
                        Err(e) => {
                            tracing::error!(
                                "Failed to delete delivered scheduled reminder {}: {}",
                                id,
                                e
                            );
                        }
                    }
                } else {
                    tracing::error!(
                        "Failed to deliver scheduled reminder {} for user {} after retries",
                        id,
                        username
                    );
                    report.failed += 1;
                    cooldowns.insert(
                        id,
                        now_utc + ChronoDuration::minutes(FAILURE_COOLDOWN_MINUTES),
                    );
                }
            }
            TriggerType::Recurring => {
                let (Some(original_next), Some(rec_time), Some(rec_days)) = (
                    reminder.next_trigger_at.clone(),
                    reminder.recurrence_time.as_deref(),
                    reminder.recurrence_days.as_deref(),
                ) else {
                    continue;
                };

                let Ok(due_at) = schedule::parse_utc_minute(&original_next) else {
                    tracing::error!(
                        "Recurring reminder {} has invalid next_trigger_at '{}'",
                        id,
                        original_next
                    );
                    continue;
                };

                let tz =
                    schedule::resolve_user_timezone(user_cfg.and_then(|c| c.timezone.as_deref()));
                let new_next_dt =
                    match schedule::compute_next_trigger_at(rec_time, rec_days, tz, now_minute) {
                        Ok(dt) => dt,
                        Err(e) => {
                            tracing::error!(
                                "Failed to compute next trigger for recurring reminder {}: {}",
                                id,
                                e
                            );
                            continue;
                        }
                    };
                let new_next_str = schedule::format_utc_minute(new_next_dt);
                let overdue = now_minute.signed_duration_since(due_at);

                if overdue > ChronoDuration::minutes(RECURRING_OVERDUE_GRACE_MINUTES) {
                    tracing::info!(
                        "Recurring reminder {} overdue by {} minutes (> {}m grace); skipping stale occurrence and advancing to {}",
                        id,
                        overdue.num_minutes(),
                        RECURRING_OVERDUE_GRACE_MINUTES,
                        new_next_str
                    );
                    if let Err(e) = db::advance_recurring_if_unchanged(
                        db_conn,
                        id,
                        username.clone(),
                        original_next,
                        new_next_str,
                        None,
                    )
                    .await
                    {
                        tracing::error!("Failed to advance stale recurring reminder {}: {}", id, e);
                    } else {
                        report.skipped_stale += 1;
                        cooldowns.remove(&id);
                    }
                    continue;
                }

                let Some(url) = notification_url else {
                    tracing::warn!(
                        "Skipping recurring reminder {} for user {}: notification_url not configured",
                        id,
                        username
                    );
                    report.failed += 1;
                    cooldowns.insert(
                        id,
                        now_utc + ChronoDuration::minutes(FAILURE_COOLDOWN_MINUTES),
                    );
                    continue;
                };

                if send_apprise_notification(web_client, url, &reminder.reminder_message).await {
                    match db::advance_recurring_if_unchanged(
                        db_conn,
                        id,
                        username.clone(),
                        original_next,
                        new_next_str,
                        Some(now_str.clone()),
                    )
                    .await
                    {
                        Ok(updated) => {
                            if updated == 0 {
                                tracing::info!(
                                    "Recurring reminder {} was modified concurrently; skipping advance",
                                    id
                                );
                            }
                            report.delivered += 1;
                            cooldowns.remove(&id);
                        }
                        Err(e) => {
                            tracing::error!(
                                "Failed to advance delivered recurring reminder {}: {}",
                                id,
                                e
                            );
                        }
                    }
                } else {
                    tracing::error!(
                        "Failed to deliver recurring reminder {} for user {} after retries",
                        id,
                        username
                    );
                    report.failed += 1;
                    cooldowns.insert(
                        id,
                        now_utc + ChronoDuration::minutes(FAILURE_COOLDOWN_MINUTES),
                    );
                }
            }
            TriggerType::Webhook | TriggerType::WebhookNotBefore => {}
        }
    }

    report
}

pub fn spawn_scheduler(
    state: Arc<AppState>,
    interval: Duration,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut cooldowns: HashMap<i64, DateTime<Utc>> = HashMap::new();

        tracing::info!(
            "Background reminder scheduler started (interval={}s)",
            interval.as_secs()
        );

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    let report = run_scheduler_tick(
                        &state.db,
                        &state.web_client,
                        Utc::now(),
                        &mut cooldowns,
                    )
                    .await;
                    if report.delivered > 0 || report.skipped_stale > 0 || report.failed > 0 {
                        tracing::info!(
                            "Scheduler tick completed: delivered={}, skipped_stale={}, failed={}, skipped_cooldown={}",
                            report.delivered,
                            report.skipped_stale,
                            report.failed,
                            report.skipped_cooldown
                        );
                    }
                }
                res = shutdown_rx.changed() => {
                    if res.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }

        tracing::info!("Background reminder scheduler stopped");
    })
}
