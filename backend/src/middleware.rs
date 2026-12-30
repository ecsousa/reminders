use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use std::sync::Arc;
use url::Url;

use crate::{config::Config, handlers::AppState, oidc};

#[derive(Clone, Debug)]
pub struct UserInfo {
    pub username: String,
    pub name: String,
    pub auth_mode: String,
}

pub fn unauthorized_json_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": "unauthorized",
            "login_url": "/auth/login"
        })),
    )
        .into_response()
}

pub fn has_api_key_header(headers: &HeaderMap) -> bool {
    headers.contains_key("x-api-key") || headers.contains_key(header::AUTHORIZATION)
}

pub fn extract_api_key_header(headers: &HeaderMap) -> Option<String> {
    if let Some(raw_auth) = headers.get(header::AUTHORIZATION) {
        let Ok(val) = raw_auth.to_str() else {
            return Some(String::new());
        };
        let trimmed = val.trim();
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        if let (Some(scheme), Some(token)) = (parts.next(), parts.next()) {
            if scheme.eq_ignore_ascii_case("bearer") {
                return Some(token.trim().to_string());
            }
        }
        return Some(String::new());
    }
    if let Some(raw_key) = headers.get("x-api-key") {
        return match raw_key.to_str() {
            Ok(val) => Some(val.trim().to_string()),
            Err(_) => Some(String::new()),
        };
    }
    None
}

fn origin_of_url(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    match parsed.port() {
        Some(port) if port != default_port => Some(format!("{}://{}:{}", scheme, host, port)),
        _ => Some(format!("{}://{}", scheme, host)),
    }
}

pub fn verify_csrf(config: &Config, headers: &HeaderMap) -> bool {
    let mut allowed_origins = Vec::new();
    if let Some(base_origin) = origin_of_url(&config.resolve_base_url(headers)) {
        allowed_origins.push(base_origin);
    }

    if let Some(host) = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(header::HOST))
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split(',').next())
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.split(',').next())
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| p == "http" || p == "https");

        if let Some(p) = proto {
            if let Some(o) = origin_of_url(&format!("{}://{}", p, host)) {
                if !allowed_origins.contains(&o) {
                    allowed_origins.push(o);
                }
            }
        } else {
            for p in ["http", "https"] {
                if let Some(o) = origin_of_url(&format!("{}://{}", p, host)) {
                    if !allowed_origins.contains(&o) {
                        allowed_origins.push(o);
                    }
                }
            }
        }
    }

    if let Some(origin_hdr) = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) {
        if let Some(req_origin) = origin_of_url(origin_hdr.trim()) {
            return allowed_origins
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&req_origin));
        }
        return false;
    }

    if let Some(sec_fetch) = headers
        .get("sec-fetch-site")
        .and_then(|h| h.to_str().ok())
        .map(|v| v.trim().to_ascii_lowercase())
    {
        return sec_fetch == "same-origin";
    }

    if let Some(referer) = headers.get(header::REFERER).and_then(|h| h.to_str().ok()) {
        if let Some(ref_origin) = origin_of_url(referer.trim()) {
            return allowed_origins
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&ref_origin));
        }
        return false;
    }

    false
}

fn is_mutating_method(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::DELETE | Method::PATCH
    )
}

pub async fn web_api_auth_middleware(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    // Reject API key headers on web-only API routes (/api/user-info, /api/reminders*, /api/config*)
    if has_api_key_header(req.headers()) {
        return unauthorized_json_response();
    }

    if state.config.is_dev() {
        req.extensions_mut().insert(UserInfo {
            username: state.config.dev_username.clone(),
            name: state.config.dev_name.clone(),
            auth_mode: "dev".to_string(),
        });
        return next.run(req).await;
    }

    let Some(session) = oidc::read_session_cookie(&state.config, req.headers()) else {
        return unauthorized_json_response();
    };

    if is_mutating_method(req.method()) && !verify_csrf(&state.config, req.headers()) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "csrf_failed" })),
        )
            .into_response();
    }

    req.extensions_mut().insert(UserInfo {
        username: session.username,
        name: session.name,
        auth_mode: "oidc".to_string(),
    });

    next.run(req).await
}

fn is_static_subresource_path(path: &str) -> bool {
    if path == "/favicon.ico" || path == "/robots.txt" || path == "/manifest.json" {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    [
        ".ico",
        ".png",
        ".jpg",
        ".jpeg",
        ".gif",
        ".svg",
        ".webp",
        ".css",
        ".js",
        ".mjs",
        ".map",
        ".woff",
        ".woff2",
        ".ttf",
        ".eot",
        ".webmanifest",
        ".json",
        ".xml",
        ".txt",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn is_browser_document_navigation(req: &Request) -> bool {
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return false;
    }
    if is_static_subresource_path(req.uri().path()) {
        return false;
    }
    if let Some(dest) = req
        .headers()
        .get("sec-fetch-dest")
        .and_then(|h| h.to_str().ok())
    {
        return dest.trim().eq_ignore_ascii_case("document");
    }
    if let Some(accept) = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|h| h.to_str().ok())
    {
        let lower = accept.to_ascii_lowercase();
        if !lower.contains("text/html") && !lower.contains("*/*") {
            return false;
        }
    }
    true
}

pub async fn spa_auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    if state.config.is_dev() {
        return next.run(req).await;
    }

    if oidc::read_session_cookie(&state.config, req.headers()).is_some() {
        return next.run(req).await;
    }

    if !is_browser_document_navigation(&req) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let return_to = req.uri().path_and_query().map(|pq| pq.as_str().to_string());

    oidc::start_oidc_login(&state, req.headers(), return_to.as_deref()).await
}

fn is_public_icon_path(path: &str) -> bool {
    matches!(
        path,
        "/favicon.ico" | "/favicon.png" | "/apple-touch-icon.png"
    )
}

pub async fn cache_control_middleware(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    let status = resp.status();
    let is_html = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| {
            let ct = ct.trim().to_ascii_lowercase();
            ct == "text/html" || ct.starts_with("text/html;")
        })
        .unwrap_or(false);

    let cache_value = if path == "/api"
        || path.starts_with("/api/")
        || path == "/auth"
        || path.starts_with("/auth/")
    {
        "no-store"
    } else if is_public_icon_path(&path) {
        if matches!(status, StatusCode::OK | StatusCode::NOT_MODIFIED) {
            "public, max-age=86400"
        } else {
            "no-store"
        }
    } else if path.starts_with("/assets/") {
        if status == StatusCode::OK && !is_html {
            "private, max-age=31536000, immutable"
        } else {
            "no-store"
        }
    } else if is_html || path == "/" || path == "/config" || path == "/index.html" {
        "no-cache, no-store, must-revalidate"
    } else if matches!(status, StatusCode::OK | StatusCode::NOT_MODIFIED) {
        "no-cache"
    } else {
        "no-store"
    };

    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static(cache_value),
    );
    resp
}
