mod config;
mod crypto;
mod db;
mod handlers;
mod mcp;
mod middleware;
mod models;
mod oidc;
#[cfg(test)]
mod tests;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    middleware as axum_middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use reqwest::Client;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use crate::config::Config;
use crate::handlers::AppState;
use crate::oidc::OidcClient;

async fn api_not_found_fallback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if !state.config.is_dev() && oidc::read_session_cookie(&state.config, &headers).is_none() {
        return middleware::unauthorized_json_response();
    }
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))).into_response()
}

pub fn build_app(app_state: Arc<AppState>) -> Router {
    let web_api_routes = Router::new()
        .route("/user-info", get(handlers::get_user_info))
        .route(
            "/reminders",
            post(handlers::create_reminder).get(handlers::get_reminders),
        )
        .route("/reminders/{id}", delete(handlers::delete_reminder))
        .route(
            "/config",
            get(handlers::get_config).put(handlers::update_config),
        )
        .route("/config/rotate-api-key", post(handlers::rotate_api_key))
        .layer(axum_middleware::from_fn_with_state(
            app_state.clone(),
            middleware::web_api_auth_middleware,
        ));

    let api_routes = Router::new()
        .merge(web_api_routes)
        .route("/trigger-reminders", put(handlers::trigger_reminders))
        .fallback(api_not_found_fallback);

    let auth_routes = Router::new()
        .route("/auth/login", get(oidc::auth_login))
        .route("/auth/callback", get(oidc::auth_callback))
        .route("/auth/logout", post(oidc::auth_logout))
        .route("/healthz", get(oidc::healthz));

    let mcp_routes = Router::new()
        .route(
            "/mcp",
            post(mcp::handle_mcp_post)
                .get(mcp::handle_mcp_get)
                .delete(mcp::handle_mcp_delete),
        )
        .route(
            "/.well-known/oauth-protected-resource",
            get(mcp::oauth_protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(mcp::oauth_protected_resource_metadata),
        )
        .route(
            "/mcp/.well-known/oauth-protected-resource",
            get(mcp::oauth_protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(mcp::oauth_authorization_server_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server/mcp",
            get(mcp::oauth_authorization_server_metadata),
        )
        .route(
            "/mcp/.well-known/oauth-authorization-server",
            get(mcp::oauth_authorization_server_metadata),
        )
        .route(
            "/.well-known/openid-configuration",
            get(mcp::oauth_authorization_server_metadata),
        )
        .route(
            "/mcp/.well-known/openid-configuration",
            get(mcp::oauth_authorization_server_metadata),
        )
        .route(
            "/mcp/oauth/authorize",
            get(mcp::oauth_authorize).post(mcp::oauth_authorize),
        )
        .route(
            "/oauth/authorize",
            get(mcp::oauth_authorize).post(mcp::oauth_authorize),
        )
        .route(
            "/authorize",
            get(mcp::oauth_authorize).post(mcp::oauth_authorize),
        )
        .route("/mcp/oauth/token", post(mcp::oauth_token))
        .route("/oauth/token", post(mcp::oauth_token))
        .route("/token", post(mcp::oauth_token))
        .route("/mcp/oauth/register", post(mcp::oauth_register))
        .route("/oauth/register", post(mcp::oauth_register))
        .route("/register", post(mcp::oauth_register))
        .layer(CorsLayer::permissive());

    let static_dir = ServeDir::new("public").fallback(ServeFile::new("public/index.html"));
    let spa_service =
        Router::new()
            .fallback_service(static_dir)
            .layer(axum_middleware::from_fn_with_state(
                app_state.clone(),
                middleware::spa_auth_middleware,
            ));

    Router::new()
        .nest("/api", api_routes)
        .merge(auth_routes)
        .merge(mcp_routes)
        .fallback_service(spa_service)
        .with_state(app_state)
        .layer(axum_middleware::from_fn(middleware::request_logger))
        .layer(
            TraceLayer::new_for_http().make_span_with(|req: &axum::http::Request<_>| {
                tracing::info_span!(
                    "http_request",
                    method = %req.method(),
                    path = %req.uri().path(),
                )
            }),
        )
}

#[tokio::main]
async fn main() {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "reminders_backend=debug,axum=debug".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = Config::from_env();
    if let Err(err) = config.validate() {
        tracing::error!("Configuration error: {}", err);
        eprintln!("Configuration error: {}", err);
        std::process::exit(1);
    }

    let db_conn = db::init_db(&config.db_folder).await;

    let web_client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("Failed to create reqwest client");

    let app_state = Arc::new(AppState {
        db: db_conn,
        config: config.clone(),
        web_client,
        oidc: Arc::new(OidcClient::new()),
    });

    let app = build_app(app_state);

    let addr = format!("0.0.0.0:{}", config.port);
    tracing::info!("Listening on {}", addr);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
