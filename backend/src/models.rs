use chrono::NaiveDateTime;
use serde::{Deserialize, Deserializer, Serialize};

pub mod date_format {
    use chrono::NaiveDateTime;
    use serde::{self, Deserialize, Deserializer, Serializer};

    const FORMAT: &str = "%Y-%m-%d %H:%M:%S";

    pub fn serialize<S>(date: &Option<NaiveDateTime>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if let Some(d) = date {
            let s = format!("{}", d.format(FORMAT));
            serializer.serialize_str(&s)
        } else {
            serializer.serialize_none()
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<NaiveDateTime>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s: Option<String> = Option::deserialize(deserializer)?;
        if let Some(s) = s {
            NaiveDateTime::parse_from_str(&s, FORMAT)
                .map(Some)
                .map_err(serde::de::Error::custom)
        } else {
            Ok(None)
        }
    }
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TriggerType {
    #[default]
    Webhook,
    WebhookNotBefore,
    Scheduled,
    Recurring,
}

impl TriggerType {
    pub fn as_str(&self) -> &'static str {
        match self {
            TriggerType::Webhook => "webhook",
            TriggerType::WebhookNotBefore => "webhook_not_before",
            TriggerType::Scheduled => "scheduled",
            TriggerType::Recurring => "recurring",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "webhook_not_before" => TriggerType::WebhookNotBefore,
            "scheduled" => TriggerType::Scheduled,
            "recurring" => TriggerType::Recurring,
            _ => TriggerType::Webhook,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Reminder {
    pub id: Option<i64>,
    pub username: Option<String>,
    #[serde(with = "date_format", default)]
    pub created_time: Option<NaiveDateTime>,
    pub reminder_message: String,
    #[serde(default)]
    pub trigger_type: TriggerType,
    #[serde(default)]
    pub trigger_at: Option<String>,
    #[serde(default)]
    pub recurrence_time: Option<String>,
    #[serde(default)]
    pub recurrence_days: Option<Vec<String>>,
    #[serde(default)]
    pub next_trigger_at: Option<String>,
    #[serde(default)]
    pub last_triggered_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderCreateRequest {
    pub reminder_message: String,
}

#[derive(Debug, Deserialize)]
pub struct ReminderUpdateRequest {
    pub reminder_message: String,
    pub trigger_type: TriggerType,
    #[serde(default)]
    pub trigger_at: Option<String>,
    #[serde(default)]
    pub recurrence_time: Option<String>,
    #[serde(default)]
    pub recurrence_days: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
pub struct RemindersResponse {
    pub reminders: Vec<Reminder>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserInfoResponse {
    pub username: String,
    pub name: String,
    pub auth_mode: String,
}

#[derive(Debug, Clone)]
pub struct UserConfigRow {
    pub username: String,
    pub api_key_encrypted: String,
    pub notification_url: Option<String>,
    pub timezone: Option<String>,
    pub api_key_last_used_time: Option<NaiveDateTime>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserConfigResponse {
    pub api_key: Option<String>,
    #[serde(with = "date_format")]
    pub api_key_last_used_time: Option<NaiveDateTime>,
    pub notification_url: Option<String>,
    pub timezone: Option<String>,
    pub needs_rotation: bool,
}

#[derive(Debug, Deserialize)]
pub struct UpdateConfigRequest {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub notification_url: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub timezone: Option<Option<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TriggerRemindersResponse {
    pub triggered: usize,
    pub failed: usize,
}
