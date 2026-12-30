mod config;
mod crypto;
mod db;
mod handlers;
mod middleware;
mod migrations;
mod models;
mod oidc;
mod schedule;
mod scheduler;
#[cfg(test)]
mod tests;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    middleware as axum_middleware,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use reqwest::Client;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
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
    build_app_with_public_dir(app_state, PathBuf::from("public"))
}

pub fn build_app_with_public_dir(app_state: Arc<AppState>, public_dir: PathBuf) -> Router {
    let web_api_routes = Router::new()
        .route("/user-info", get(handlers::get_user_info))
        .route(
            "/reminders",
            post(handlers::create_reminder).get(handlers::get_reminders),
        )
        .route(
            "/reminders/{id}",
            put(handlers::update_reminder).delete(handlers::delete_reminder),
        )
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

    let public_icon_routes = Router::new()
        .route_service(
            "/favicon.ico",
            ServeFile::new(public_dir.join("favicon.ico")),
        )
        .route_service(
            "/favicon.png",
            ServeFile::new(public_dir.join("favicon.png")),
        )
        .route_service(
            "/apple-touch-icon.png",
            ServeFile::new(public_dir.join("apple-touch-icon.png")),
        );

    let assets_dir = ServeDir::new(public_dir.join("assets"));
    let static_dir =
        ServeDir::new(&public_dir).fallback(ServeFile::new(public_dir.join("index.html")));
    let spa_service = Router::new()
        .nest_service("/assets", assets_dir)
        .fallback_service(static_dir)
        .layer(axum_middleware::from_fn_with_state(
            app_state.clone(),
            middleware::spa_auth_middleware,
        ));

    Router::new()
        .nest("/api", api_routes)
        .merge(auth_routes)
        .merge(public_icon_routes)
        .fallback_service(spa_service)
        .with_state(app_state)
        .layer(axum_middleware::from_fn(
            middleware::cache_control_middleware,
        ))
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

async fn shutdown_signal(shutdown_tx: watch::Sender<bool>) {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("Shutdown signal received, stopping background tasks");
    let _ = shutdown_tx.send(true);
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

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let scheduler_handle =
        scheduler::spawn_scheduler(app_state.clone(), Duration::from_secs(60), shutdown_rx);

    let app = build_app(app_state);

    let addr = format!("0.0.0.0:{}", config.port);
    tracing::info!("Listening on {}", addr);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown_tx))
        .await
        .unwrap();

    let _ = scheduler_handle.await;
}
