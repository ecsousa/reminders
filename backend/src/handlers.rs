use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use reqwest::Client;
use serde_json::json;
use std::sync::Arc;
use tokio_rusqlite::Connection;
use url::Url;

use crate::{
    config::Config,
    crypto::{self, HKDF_INFO_API_KEY},
    db,
    middleware::{self, UserInfo},
    models::{
        Reminder, ReminderCreateRequest, RemindersResponse, TriggerRemindersResponse,
        UpdateConfigRequest, UserConfigResponse, UserConfigRow, UserInfoResponse,
    },
    oidc::{self, OidcClient},
};

pub struct AppState {
    pub db: Connection,
    pub config: Config,
    pub web_client: Client,
    pub oidc: Arc<OidcClient>,
}

pub async fn get_user_info(Extension(user_info): Extension<UserInfo>) -> Json<UserInfoResponse> {
    Json(UserInfoResponse {
        username: user_info.username,
        name: user_info.name,
        auth_mode: user_info.auth_mode,
    })
}

pub async fn create_reminder(
    State(state): State<Arc<AppState>>,
    Extension(user_info): Extension<UserInfo>,
    Json(payload): Json<ReminderCreateRequest>,
) -> Result<Json<Reminder>, StatusCode> {
    let reminder = Reminder {
        id: None,
        username: Some(user_info.username.clone()),
        created_time: None,
        reminder_message: payload.reminder_message,
    };

    tracing::info!("User {} is creating a new reminder", user_info.username);

    match db::save_reminder(&state.db, reminder).await {
        Ok(saved) => Ok(Json(saved)),
        Err(e) => {
            tracing::error!("Failed to save reminder: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

pub async fn get_reminders(
    State(state): State<Arc<AppState>>,
    Extension(user_info): Extension<UserInfo>,
) -> Result<Json<RemindersResponse>, StatusCode> {
    match db::find_all_by_username(&state.db, user_info.username).await {
        Ok(reminders) => Ok(Json(RemindersResponse { reminders })),
        Err(e) => {
            tracing::error!("Failed to get reminders: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

pub async fn delete_reminder(
    State(state): State<Arc<AppState>>,
    Extension(user_info): Extension<UserInfo>,
    Path(id): Path<i64>,
) -> Result<StatusCode, StatusCode> {
    tracing::info!("User {} is deleting reminder {}", user_info.username, id);

    match db::delete_by_id_and_username(&state.db, id, user_info.username).await {
        Ok(deleted_count) if deleted_count > 0 => Ok(StatusCode::NO_CONTENT),
        Ok(_) => Err(StatusCode::NOT_FOUND),
        Err(e) => {
            tracing::error!("Failed to delete reminder: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

fn generate_encrypted_api_key(config: &Config, username: &str) -> Result<(String, String), String> {
    let raw_key = crypto::generate_api_key()?;
    let key_hash = crypto::sha256_hex(&raw_key);
    let key_encrypted = crypto::encrypt(
        config.effective_session_secret(),
        HKDF_INFO_API_KEY,
        username.as_bytes(),
        raw_key.as_bytes(),
    )?;
    Ok((key_hash, key_encrypted))
}

fn row_to_config_response(config: &Config, row: UserConfigRow) -> UserConfigResponse {
    let decrypted = crypto::decrypt(
        config.effective_session_secret(),
        HKDF_INFO_API_KEY,
        row.username.as_bytes(),
        &row.api_key_encrypted,
    )
    .ok()
    .and_then(|bytes| String::from_utf8(bytes).ok());

    let needs_rotation = decrypted.is_none();

    UserConfigResponse {
        api_key: decrypted,
        api_key_last_used_time: row.api_key_last_used_time,
        notification_url: row.notification_url,
        needs_rotation,
    }
}

pub async fn get_config(
    State(state): State<Arc<AppState>>,
    Extension(user_info): Extension<UserInfo>,
) -> Result<Json<UserConfigResponse>, StatusCode> {
    let (key_hash, key_encrypted) = generate_encrypted_api_key(&state.config, &user_info.username)
        .map_err(|e| {
            tracing::error!("Failed to generate API key: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let row = db::get_or_create_user_config(
        &state.db,
        user_info.username.clone(),
        key_hash,
        key_encrypted,
    )
    .await
    .map_err(|e| {
        tracing::error!("Failed to load user config: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    Ok(Json(row_to_config_response(&state.config, row)))
}

pub async fn rotate_api_key(
    State(state): State<Arc<AppState>>,
    Extension(user_info): Extension<UserInfo>,
) -> Result<Json<UserConfigResponse>, StatusCode> {
    let (new_hash, new_encrypted) = generate_encrypted_api_key(&state.config, &user_info.username)
        .map_err(|e| {
            tracing::error!("Failed to generate rotated API key: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let row = db::rotate_user_api_key(
        &state.db,
        user_info.username.clone(),
        new_hash,
        new_encrypted,
    )
    .await
    .map_err(|e| {
        tracing::error!("Failed to rotate API key: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    tracing::info!("User {} rotated their API key", user_info.username);
    Ok(Json(row_to_config_response(&state.config, row)))
}

fn validate_notification_url(raw: Option<String>) -> Result<Option<String>, String> {
    let Some(s) = raw else {
        return Ok(None);
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = Url::parse(trimmed).map_err(|_| "Invalid notification URL".to_string())?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err("Notification URL must use http or https scheme".to_string());
    }
    if parsed.host_str().is_none() {
        return Err("Notification URL must include a host".to_string());
    }
    Ok(Some(trimmed.to_string()))
}

pub async fn update_config(
    State(state): State<Arc<AppState>>,
    Extension(user_info): Extension<UserInfo>,
    Json(payload): Json<UpdateConfigRequest>,
) -> Response {
    let validated_url = match validate_notification_url(payload.notification_url) {
        Ok(u) => u,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response();
        }
    };

    let (fallback_hash, fallback_encrypted) =
        match generate_encrypted_api_key(&state.config, &user_info.username) {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("Failed to generate fallback API key: {}", e);
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        };

    match db::update_user_notification_url(
        &state.db,
        user_info.username.clone(),
        validated_url,
        fallback_hash,
        fallback_encrypted,
    )
    .await
    {
        Ok(row) => (
            StatusCode::OK,
            Json(row_to_config_response(&state.config, row)),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("Failed to update user config: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

pub async fn trigger_reminders(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    // Auth resolution:
    // 1. Authorization: Bearer <key> or X-API-Key: <key>
    // 2. Valid web session cookie (with CSRF check)
    // 3. Dev mode fallback
    // 4. 401 Unauthorized
    let username = if middleware::has_api_key_header(&headers) {
        let api_key = middleware::extract_api_key_header(&headers).unwrap_or_default();
        if api_key.is_empty() {
            return middleware::unauthorized_json_response();
        }
        let hash = crypto::sha256_hex(&api_key);
        match db::find_username_by_api_key_hash(&state.db, hash).await {
            Ok(Some(user)) => {
                if let Err(e) = db::touch_api_key_last_used(&state.db, user.clone()).await {
                    tracing::error!("Failed to update api_key_last_used_time: {}", e);
                }
                user
            }
            Ok(None) => return middleware::unauthorized_json_response(),
            Err(e) => {
                tracing::error!("Failed to look up API key: {}", e);
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    } else if !state.config.is_dev() {
        let Some(session) = oidc::read_session_cookie(&state.config, &headers) else {
            return middleware::unauthorized_json_response();
        };
        if !middleware::verify_csrf(&state.config, &headers) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "csrf_failed" })),
            )
                .into_response();
        }
        session.username
    } else {
        state.config.dev_username.clone()
    };

    let notification_url = match db::get_user_config(&state.db, username.clone()).await {
        Ok(Some(cfg)) => cfg
            .notification_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty()),
        Ok(None) => None,
        Err(e) => {
            tracing::error!("Failed to load user config for trigger: {}", e);
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    let Some(notification_url) = notification_url else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Notification URL is not configured for this user" })),
        )
            .into_response();
    };

    tracing::info!("Triggering pending reminders for user {}", username);

    let reminders = match db::find_all_by_username(&state.db, username.clone()).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("Failed to fetch reminders to trigger: {}", e);
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    let mut triggered = 0usize;
    let mut failed = 0usize;

    for reminder in reminders {
        if let Some(id) = reminder.id {
            let payload = json!({
                "body": reminder.reminder_message,
                "title": "Reminder"
            });

            let mut success = false;
            for attempt in 1..=3 {
                let req = state
                    .web_client
                    .post(&notification_url)
                    .json(&payload)
                    .send()
                    .await;

                match req {
                    Ok(resp) if resp.status().is_success() => {
                        success = true;
                        break;
                    }
                    _ => {
                        if attempt < 3 {
                            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        }
                    }
                }
            }

            if success {
                triggered += 1;
                tracing::debug!("Successfully triggered reminder {}", id);
                if let Err(e) = db::delete_by_id_and_username(&state.db, id, username.clone()).await
                {
                    tracing::error!("Failed to delete triggered reminder {}: {}", id, e);
                }
            } else {
                failed += 1;
                tracing::error!("Failed to trigger reminder {} after retries", id);
            }
        }
    }

    (
        StatusCode::OK,
        Json(TriggerRemindersResponse { triggered, failed }),
    )
        .into_response()
}
