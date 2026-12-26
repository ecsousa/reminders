use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use cookie::{Cookie, SameSite};
use jsonwebtoken::{jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::RwLock;
use url::Url;

use crate::{
    config::Config,
    crypto::{self, HKDF_INFO_OIDC_TX, HKDF_INFO_SESSION},
    handlers::AppState,
    middleware,
};

pub const OIDC_TX_COOKIE_NAME: &str = "reminders_oidc_tx";
pub const SESSION_COOKIE_NAME: &str = "reminders_session";
const OIDC_TX_TTL_SECS: i64 = 600;
const MAX_SESSION_COOKIE_VALUE_BYTES: usize = 3600;

#[derive(Clone, Debug, Deserialize)]
pub struct OidcDiscovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
    #[serde(default)]
    pub userinfo_endpoint: Option<String>,
    #[serde(default)]
    pub end_session_endpoint: Option<String>,
}

pub struct OidcClient {
    discovery: RwLock<Option<OidcDiscovery>>,
    jwks: RwLock<Option<JwkSet>>,
}

impl Default for OidcClient {
    fn default() -> Self {
        Self::new()
    }
}

impl OidcClient {
    pub fn new() -> Self {
        Self {
            discovery: RwLock::new(None),
            jwks: RwLock::new(None),
        }
    }

    pub async fn get_discovery(&self, state: &AppState) -> Result<OidcDiscovery, String> {
        {
            let guard = self.discovery.read().await;
            if let Some(ref d) = *guard {
                return Ok(d.clone());
            }
        }

        let issuer = state
            .config
            .oidc_issuer_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "OIDC_ISSUER_URL is not configured".to_string())?;

        let discovery_url = format!(
            "{}/.well-known/openid-configuration",
            issuer.trim_end_matches('/')
        );

        let resp = state
            .web_client
            .get(&discovery_url)
            .send()
            .await
            .map_err(|e| format!("Failed to fetch OIDC discovery document: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!(
                "OIDC discovery endpoint returned HTTP {}",
                resp.status()
            ));
        }

        let doc: OidcDiscovery = resp
            .json()
            .await
            .map_err(|e| format!("Invalid OIDC discovery JSON: {}", e))?;

        let mut guard = self.discovery.write().await;
        *guard = Some(doc.clone());
        Ok(doc)
    }

    async fn fetch_and_cache_jwks(
        &self,
        state: &AppState,
        jwks_uri: &str,
    ) -> Result<JwkSet, String> {
        let resp = state
            .web_client
            .get(jwks_uri)
            .send()
            .await
            .map_err(|e| format!("Failed to fetch JWKS: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("JWKS endpoint returned HTTP {}", resp.status()));
        }

        let jwks: JwkSet = resp
            .json()
            .await
            .map_err(|e| format!("Invalid JWKS JSON: {}", e))?;

        let mut guard = self.jwks.write().await;
        *guard = Some(jwks.clone());
        Ok(jwks)
    }

    async fn get_jwks(&self, state: &AppState, jwks_uri: &str) -> Result<JwkSet, String> {
        {
            let guard = self.jwks.read().await;
            if let Some(ref j) = *guard {
                return Ok(j.clone());
            }
        }
        self.fetch_and_cache_jwks(state, jwks_uri).await
    }

    pub async fn verify_id_token(
        &self,
        state: &AppState,
        discovery: &OidcDiscovery,
        id_token: &str,
        expected_nonce: &str,
    ) -> Result<Value, String> {
        let header = jsonwebtoken::decode_header(id_token)
            .map_err(|e| format!("Invalid ID token header: {}", e))?;

        let alg = match header.alg {
            Algorithm::RS256
            | Algorithm::RS384
            | Algorithm::RS512
            | Algorithm::ES256
            | Algorithm::ES384
            | Algorithm::EdDSA => header.alg,
            other => {
                return Err(format!("Unsupported ID token algorithm: {:?}", other));
            }
        };

        let jwks = self.get_jwks(state, &discovery.jwks_uri).await?;
        let jwk = match find_jwk(&jwks, header.kid.as_deref()) {
            Some(k) => k.clone(),
            None => {
                // Re-fetch JWKS once on cache miss (key rotation support)
                let refreshed = self
                    .fetch_and_cache_jwks(state, &discovery.jwks_uri)
                    .await?;
                find_jwk(&refreshed, header.kid.as_deref())
                    .cloned()
                    .ok_or_else(|| "No matching signing key found in JWKS".to_string())?
            }
        };

        let decoding_key = DecodingKey::from_jwk(&jwk)
            .map_err(|e| format!("Failed to construct decoding key from JWK: {}", e))?;

        let client_id = state
            .config
            .oidc_client_id
            .as_deref()
            .ok_or_else(|| "OIDC_CLIENT_ID is not configured".to_string())?;

        let mut validation = Validation::new(alg);
        validation.set_audience(&[client_id]);
        validation.set_issuer(&[discovery.issuer.as_str()]);
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.leeway = 60;

        let token_data = jsonwebtoken::decode::<Value>(id_token, &decoding_key, &validation)
            .map_err(|e| format!("ID token validation failed: {}", e))?;

        let token_nonce = token_data
            .claims
            .get("nonce")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "ID token missing nonce claim".to_string())?;

        if !crypto::constant_time_eq(token_nonce, expected_nonce) {
            return Err("ID token nonce mismatch".to_string());
        }

        Ok(token_data.claims)
    }
}

fn find_jwk<'a>(jwks: &'a JwkSet, kid: Option<&str>) -> Option<&'a jsonwebtoken::jwk::Jwk> {
    if let Some(kid) = kid {
        jwks.find(kid)
    } else if jwks.keys.len() == 1 {
        jwks.keys.first()
    } else {
        None
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct OidcTx {
    state: String,
    nonce: String,
    code_verifier: String,
    return_to: String,
    exp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionPayload {
    pub username: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token_hint: Option<String>,
    pub iat: i64,
    pub exp: i64,
}

#[derive(Debug, Deserialize)]
pub struct LoginQuery {
    pub next: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
    access_token: Option<String>,
}

pub fn validate_return_to(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "/".to_string();
    };
    let s = raw.trim();
    if !s.starts_with('/')
        || s.starts_with("//")
        || s.contains('\\')
        || s.chars().any(|c| c.is_control())
        || s == "/auth"
        || s.starts_with("/auth/")
        || s == "/api"
        || s.starts_with("/api/")
    {
        return "/".to_string();
    }
    s.to_string()
}

pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(header::COOKIE) {
        if let Ok(header_str) = val.to_str() {
            for cookie in Cookie::split_parse(header_str).flatten() {
                if cookie.name() == name {
                    return Some(cookie.value().to_string());
                }
            }
        }
    }
    None
}

fn build_cookie_header(name: &str, value: &str, max_age_secs: i64, secure: bool) -> HeaderValue {
    let mut builder = Cookie::build((name.to_string(), value.to_string()))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .max_age(cookie::time::Duration::seconds(max_age_secs));
    if secure {
        builder = builder.secure(true);
    }
    let built = builder.build();
    HeaderValue::from_str(&built.to_string()).expect("Valid Set-Cookie header")
}

fn clear_cookie_header(name: &str, secure: bool) -> HeaderValue {
    build_cookie_header(name, "", 0, secure)
}

pub fn read_session_cookie(config: &Config, headers: &HeaderMap) -> Option<SessionPayload> {
    let raw = extract_cookie(headers, SESSION_COOKIE_NAME)?;
    let secret = config.effective_session_secret();
    let plaintext = crypto::decrypt(
        secret,
        HKDF_INFO_SESSION,
        SESSION_COOKIE_NAME.as_bytes(),
        &raw,
    )
    .ok()?;
    let payload: SessionPayload = serde_json::from_slice(&plaintext).ok()?;
    let now = chrono::Utc::now().timestamp();
    if now >= payload.exp || payload.username.trim().is_empty() {
        return None;
    }
    Some(payload)
}

pub fn build_session_cookie_value(
    config: &Config,
    username: String,
    name: String,
    id_token_hint: Option<String>,
) -> Result<String, String> {
    let now = chrono::Utc::now().timestamp();
    let exp = now + config.session_ttl_seconds as i64;
    let secret = config.effective_session_secret();

    if id_token_hint.is_some() {
        let payload = SessionPayload {
            username: username.clone(),
            name: name.clone(),
            id_token_hint,
            iat: now,
            exp,
        };
        let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        let encrypted = crypto::encrypt(
            secret,
            HKDF_INFO_SESSION,
            SESSION_COOKIE_NAME.as_bytes(),
            &bytes,
        )?;
        if encrypted.len() <= MAX_SESSION_COOKIE_VALUE_BYTES {
            return Ok(encrypted);
        }
    }

    let payload = SessionPayload {
        username,
        name,
        id_token_hint: None,
        iat: now,
        exp,
    };
    let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    crypto::encrypt(
        secret,
        HKDF_INFO_SESSION,
        SESSION_COOKIE_NAME.as_bytes(),
        &bytes,
    )
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

fn error_html_response(
    status: StatusCode,
    title: &str,
    message: &str,
    clear_tx: bool,
    secure: bool,
) -> Response {
    let body = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{title}</title>
  <style>
    body {{ font-family: system-ui, -apple-system, sans-serif; background: #f5f7fa; color: #212529; display: flex; align-items: center; justify-content: center; min-height: 100vh; margin: 0; padding: 16px; }}
    .card {{ max-width: 440px; width: 100%; background: #fff; border-radius: 16px; padding: 32px; box-shadow: 0 12px 30px rgba(0,0,0,0.08); text-align: center; }}
    h1 {{ font-size: 1.4rem; margin: 0 0 12px; color: #c92a2a; }}
    p {{ margin: 0 0 24px; color: #495057; line-height: 1.5; }}
    a.btn {{ display: inline-block; padding: 10px 20px; border-radius: 10px; background: #667eea; color: #fff; text-decoration: none; font-weight: 600; }}
    a.btn:hover {{ background: #5a67d8; }}
  </style>
</head>
<body>
  <div class="card">
    <h1>{title}</h1>
    <p>{message}</p>
    <a class="btn" href="/auth/login">Try signing in again</a>
  </div>
</body>
</html>"#,
        title = escape_html(title),
        message = escape_html(message)
    );

    let mut resp = (status, Html(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if clear_tx {
        resp.headers_mut().append(
            header::SET_COOKIE,
            clear_cookie_header(OIDC_TX_COOKIE_NAME, secure),
        );
    }
    resp
}

pub async fn start_oidc_login(
    state: &AppState,
    headers: &HeaderMap,
    return_to: Option<&str>,
) -> Response {
    let secure = state.config.cookie_secure(headers);
    let discovery = match state.oidc.get_discovery(state).await {
        Ok(d) => d,
        Err(e) => {
            tracing::error!("OIDC discovery failed: {}", e);
            return error_html_response(
                StatusCode::BAD_GATEWAY,
                "Sign-in unavailable",
                "Could not contact the identity provider. Please try again shortly.",
                false,
                secure,
            );
        }
    };

    let Some(client_id) = state.config.oidc_client_id.as_deref() else {
        return error_html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Authentication misconfigured",
            "OIDC client ID is not configured.",
            false,
            secure,
        );
    };

    let (oidc_state, nonce, code_verifier) = match (
        crypto::random_base64url(32),
        crypto::random_base64url(32),
        crypto::random_base64url(32),
    ) {
        (Ok(s), Ok(n), Ok(v)) => (s, n, v),
        _ => {
            return error_html_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Sign-in error",
                "Failed to initialize sign-in request.",
                false,
                secure,
            );
        }
    };

    let code_challenge = crypto::pkce_s256_challenge(&code_verifier);
    let safe_return_to = validate_return_to(return_to);
    let now = chrono::Utc::now().timestamp();

    let tx = OidcTx {
        state: oidc_state.clone(),
        nonce: nonce.clone(),
        code_verifier,
        return_to: safe_return_to,
        exp: now + OIDC_TX_TTL_SECS,
    };

    let tx_bytes = match serde_json::to_vec(&tx) {
        Ok(b) => b,
        Err(_) => {
            return error_html_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Sign-in error",
                "Failed to serialize sign-in transaction.",
                false,
                secure,
            );
        }
    };

    let tx_encrypted = match crypto::encrypt(
        state.config.effective_session_secret(),
        HKDF_INFO_OIDC_TX,
        OIDC_TX_COOKIE_NAME.as_bytes(),
        &tx_bytes,
    ) {
        Ok(v) => v,
        Err(_) => {
            return error_html_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Sign-in error",
                "Failed to protect sign-in transaction.",
                false,
                secure,
            );
        }
    };

    let redirect_uri = state.config.resolve_redirect_uri(headers);
    let mut auth_url = match Url::parse(&discovery.authorization_endpoint) {
        Ok(u) => u,
        Err(e) => {
            tracing::error!("Invalid OIDC authorization_endpoint: {}", e);
            return error_html_response(
                StatusCode::BAD_GATEWAY,
                "Sign-in unavailable",
                "Identity provider returned an invalid authorization endpoint.",
                false,
                secure,
            );
        }
    };

    {
        let mut pairs = auth_url.query_pairs_mut();
        pairs.append_pair("response_type", "code");
        pairs.append_pair("client_id", client_id);
        pairs.append_pair("redirect_uri", &redirect_uri);
        pairs.append_pair("scope", &state.config.oidc_scopes);
        pairs.append_pair("state", &oidc_state);
        pairs.append_pair("nonce", &nonce);
        pairs.append_pair("code_challenge", &code_challenge);
        pairs.append_pair("code_challenge_method", "S256");
    }

    let mut resp = (StatusCode::FOUND, [(header::LOCATION, auth_url.as_str())]).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().append(
        header::SET_COOKIE,
        build_cookie_header(OIDC_TX_COOKIE_NAME, &tx_encrypted, OIDC_TX_TTL_SECS, secure),
    );
    resp
}

pub async fn auth_login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<LoginQuery>,
) -> Response {
    if state.config.is_dev() {
        return Redirect::to("/").into_response();
    }
    start_oidc_login(&state, &headers, query.next.as_deref()).await
}

fn extract_non_empty_claim(claims: &Value, claim_name: &str) -> Option<String> {
    claims
        .get(claim_name)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub async fn auth_callback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<CallbackQuery>,
) -> Response {
    if state.config.is_dev() {
        return Redirect::to("/").into_response();
    }

    let secure = state.config.cookie_secure(&headers);

    if let Some(ref err) = query.error {
        let has_desc = query
            .error_description
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        tracing::warn!(
            "OIDC callback received provider error='{}' (has_description={})",
            err,
            has_desc
        );
        return error_html_response(
            StatusCode::UNAUTHORIZED,
            "Sign-in failed",
            "The identity provider declined the sign-in request. Please try again.",
            true,
            secure,
        );
    }

    let (Some(code), Some(returned_state)) = (
        query.code.as_deref().filter(|s| !s.is_empty()),
        query.state.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return error_html_response(
            StatusCode::BAD_REQUEST,
            "Sign-in failed",
            "Missing authorization code or state parameter.",
            true,
            secure,
        );
    };

    let Some(tx_cookie) = extract_cookie(&headers, OIDC_TX_COOKIE_NAME) else {
        return error_html_response(
            StatusCode::BAD_REQUEST,
            "Sign-in failed",
            "Missing sign-in session cookie. Please try signing in again.",
            true,
            secure,
        );
    };

    let tx_bytes = match crypto::decrypt(
        state.config.effective_session_secret(),
        HKDF_INFO_OIDC_TX,
        OIDC_TX_COOKIE_NAME.as_bytes(),
        &tx_cookie,
    ) {
        Ok(b) => b,
        Err(_) => {
            return error_html_response(
                StatusCode::BAD_REQUEST,
                "Sign-in failed",
                "Invalid or tampered sign-in cookie.",
                true,
                secure,
            );
        }
    };

    let tx: OidcTx = match serde_json::from_slice(&tx_bytes) {
        Ok(t) => t,
        Err(_) => {
            return error_html_response(
                StatusCode::BAD_REQUEST,
                "Sign-in failed",
                "Corrupted sign-in transaction data.",
                true,
                secure,
            );
        }
    };

    let now = chrono::Utc::now().timestamp();
    if now > tx.exp {
        return error_html_response(
            StatusCode::UNAUTHORIZED,
            "Sign-in expired",
            "Your sign-in attempt expired. Please try again.",
            true,
            secure,
        );
    }

    if !crypto::constant_time_eq(returned_state, &tx.state) {
        return error_html_response(
            StatusCode::BAD_REQUEST,
            "Sign-in failed",
            "State verification failed. Please try signing in again.",
            true,
            secure,
        );
    }

    let discovery = match state.oidc.get_discovery(&state).await {
        Ok(d) => d,
        Err(e) => {
            tracing::error!("OIDC discovery failed during callback: {}", e);
            return error_html_response(
                StatusCode::BAD_GATEWAY,
                "Sign-in failed",
                "Could not contact the identity provider.",
                true,
                secure,
            );
        }
    };

    let Some(client_id) = state.config.oidc_client_id.as_deref() else {
        return error_html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Sign-in failed",
            "OIDC client ID is not configured.",
            true,
            secure,
        );
    };

    let redirect_uri = state.config.resolve_redirect_uri(&headers);
    let form_body = {
        let mut form_serializer = url::form_urlencoded::Serializer::new(String::new());
        form_serializer
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("client_id", client_id)
            .append_pair("code_verifier", &tx.code_verifier);
        if let Some(ref client_secret) = state.config.oidc_client_secret {
            form_serializer.append_pair("client_secret", client_secret.as_str());
        }
        form_serializer.finish()
    };

    let token_resp = match state
        .web_client
        .post(&discovery.token_endpoint)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(form_body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("OIDC token exchange request failed: {}", e);
            return error_html_response(
                StatusCode::UNAUTHORIZED,
                "Sign-in failed",
                "Could not complete token exchange with the identity provider.",
                true,
                secure,
            );
        }
    };

    if !token_resp.status().is_success() {
        tracing::warn!("OIDC token endpoint returned HTTP {}", token_resp.status());
        return error_html_response(
            StatusCode::UNAUTHORIZED,
            "Sign-in failed",
            "The identity provider rejected the authorization code.",
            true,
            secure,
        );
    }

    let token_body: TokenResponse = match token_resp.json().await {
        Ok(t) => t,
        Err(e) => {
            tracing::error!("Failed to parse OIDC token response: {}", e);
            return error_html_response(
                StatusCode::UNAUTHORIZED,
                "Sign-in failed",
                "Invalid token response from identity provider.",
                true,
                secure,
            );
        }
    };

    let Some(id_token) = token_body.id_token.as_deref().filter(|s| !s.is_empty()) else {
        return error_html_response(
            StatusCode::UNAUTHORIZED,
            "Sign-in failed",
            "Identity provider did not return an ID token.",
            true,
            secure,
        );
    };

    let claims = match state
        .oidc
        .verify_id_token(&state, &discovery, id_token, &tx.nonce)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("OIDC ID token verification failed: {}", e);
            return error_html_response(
                StatusCode::UNAUTHORIZED,
                "Sign-in failed",
                "Could not verify your identity token.",
                true,
                secure,
            );
        }
    };

    let mut username = extract_non_empty_claim(&claims, &state.config.oidc_username_claim);
    let mut name = extract_non_empty_claim(&claims, &state.config.oidc_name_claim);

    if (username.is_none() || name.is_none())
        && discovery.userinfo_endpoint.is_some()
        && token_body
            .access_token
            .as_deref()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    {
        if let (Some(userinfo_url), Some(access_token)) = (
            discovery.userinfo_endpoint.as_deref(),
            token_body.access_token.as_deref(),
        ) {
            if let Ok(resp) = state
                .web_client
                .get(userinfo_url)
                .bearer_auth(access_token)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(userinfo) = resp.json::<Value>().await {
                        let id_sub = claims.get("sub").and_then(|v| v.as_str());
                        let ui_sub = userinfo.get("sub").and_then(|v| v.as_str());
                        match (id_sub, ui_sub) {
                            (Some(a), Some(b)) if crypto::constant_time_eq(a, b) => {
                                if username.is_none() {
                                    username = extract_non_empty_claim(
                                        &userinfo,
                                        &state.config.oidc_username_claim,
                                    );
                                }
                                if name.is_none() {
                                    name = extract_non_empty_claim(
                                        &userinfo,
                                        &state.config.oidc_name_claim,
                                    );
                                }
                            }
                            _ => {
                                tracing::warn!(
                                    "OIDC UserInfo sub claim missing or did not match ID token sub; ignoring UserInfo response"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    let Some(username) = username else {
        return error_html_response(
            StatusCode::UNAUTHORIZED,
            "Sign-in failed",
            "Your account is missing the required username claim.",
            true,
            secure,
        );
    };
    let name = name.unwrap_or_else(|| username.clone());

    let session_cookie_val =
        match build_session_cookie_value(&state.config, username, name, Some(id_token.to_string()))
        {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("Failed to create session cookie: {}", e);
                return error_html_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Sign-in failed",
                    "Could not establish user session.",
                    true,
                    secure,
                );
            }
        };

    let safe_return_to = validate_return_to(Some(&tx.return_to));
    let mut resp = (StatusCode::FOUND, [(header::LOCATION, safe_return_to)]).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().append(
        header::SET_COOKIE,
        clear_cookie_header(OIDC_TX_COOKIE_NAME, secure),
    );
    resp.headers_mut().append(
        header::SET_COOKIE,
        build_cookie_header(
            SESSION_COOKIE_NAME,
            &session_cookie_val,
            state.config.session_ttl_seconds as i64,
            secure,
        ),
    );
    resp
}

pub async fn auth_logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let secure = state.config.cookie_secure(&headers);
    if state.config.is_dev() {
        let mut resp = Redirect::to("/").into_response();
        resp.headers_mut().append(
            header::SET_COOKIE,
            clear_cookie_header(SESSION_COOKIE_NAME, secure),
        );
        resp.headers_mut().append(
            header::SET_COOKIE,
            clear_cookie_header(OIDC_TX_COOKIE_NAME, secure),
        );
        return resp;
    }

    if !middleware::verify_csrf(&state.config, &headers) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(serde_json::json!({ "error": "csrf_failed" })),
        )
            .into_response();
    }

    let existing_session = read_session_cookie(&state.config, &headers);
    let id_token_hint = existing_session.and_then(|s| s.id_token_hint);

    let clear_session = clear_cookie_header(SESSION_COOKIE_NAME, secure);
    let clear_tx = clear_cookie_header(OIDC_TX_COOKIE_NAME, secure);

    if let Ok(discovery) = state.oidc.get_discovery(&state).await {
        if let Some(end_session) = discovery.end_session_endpoint {
            if let Ok(mut logout_url) = Url::parse(&end_session) {
                let post_logout = format!("{}/", state.config.resolve_base_url(&headers));
                {
                    let mut pairs = logout_url.query_pairs_mut();
                    if let Some(ref client_id) = state.config.oidc_client_id {
                        pairs.append_pair("client_id", client_id);
                    }
                    if let Some(ref hint) = id_token_hint {
                        pairs.append_pair("id_token_hint", hint);
                    }
                    pairs.append_pair("post_logout_redirect_uri", &post_logout);
                }
                let mut resp = (
                    StatusCode::SEE_OTHER,
                    [(header::LOCATION, logout_url.as_str())],
                )
                    .into_response();
                resp.headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                resp.headers_mut().append(header::SET_COOKIE, clear_session);
                resp.headers_mut().append(header::SET_COOKIE, clear_tx);
                return resp;
            }
        }
    }

    let html = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Signed out</title>
  <style>
    body { font-family: system-ui, -apple-system, sans-serif; background: #f5f7fa; color: #212529; display: flex; align-items: center; justify-content: center; min-height: 100vh; margin: 0; padding: 16px; }
    .card { max-width: 400px; width: 100%; background: #fff; border-radius: 16px; padding: 32px; box-shadow: 0 12px 30px rgba(0,0,0,0.08); text-align: center; }
    h1 { font-size: 1.4rem; margin: 0 0 12px; color: #343a40; }
    p { margin: 0 0 24px; color: #495057; }
    a.btn { display: inline-block; padding: 10px 20px; border-radius: 10px; background: #667eea; color: #fff; text-decoration: none; font-weight: 600; }
    a.btn:hover { background: #5a67d8; }
  </style>
</head>
<body>
  <div class="card">
    <h1>Signed out</h1>
    <p>You have been signed out of Reminders.</p>
    <a class="btn" href="/auth/login">Sign in again</a>
  </div>
</body>
</html>"#;

    let mut resp = (StatusCode::OK, Html(html)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().append(header::SET_COOKIE, clear_session);
    resp.headers_mut().append(header::SET_COOKIE, clear_tx);
    resp
}

pub async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}
