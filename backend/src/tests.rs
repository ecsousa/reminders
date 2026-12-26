use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, Method, Request, StatusCode},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use rsa::{pkcs8::EncodePrivateKey, traits::PublicKeyParts, RsaPrivateKey, RsaPublicKey};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower::ServiceExt;
use url::Url;

use crate::{
    build_app,
    config::Config,
    crypto, db,
    handlers::AppState,
    models::{Reminder, TriggerRemindersResponse, UserConfigResponse, UserInfoResponse},
    oidc::{self, OidcClient, OIDC_TX_COOKIE_NAME, SESSION_COOKIE_NAME},
};

#[derive(Clone)]
struct RsaKeyPair {
    kid: String,
    encoding_key: EncodingKey,
    jwk: Value,
}

impl RsaKeyPair {
    fn generate(kid: &str) -> Self {
        let mut rng = rand::thread_rng();
        let priv_key = RsaPrivateKey::new(&mut rng, 2048).expect("RSA keygen failed");
        let pub_key = RsaPublicKey::from(&priv_key);
        let pem = priv_key
            .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .expect("PEM encoding failed");
        let encoding_key =
            EncodingKey::from_rsa_pem(pem.as_bytes()).expect("EncodingKey::from_rsa_pem failed");

        let n = URL_SAFE_NO_PAD.encode(pub_key.n().to_bytes_be());
        let e = URL_SAFE_NO_PAD.encode(pub_key.e().to_bytes_be());
        let jwk = json!({
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": kid,
            "n": n,
            "e": e
        });

        Self {
            kid: kid.to_string(),
            encoding_key,
            jwk,
        }
    }

    fn sign_jwt(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(self.kid.clone());
        jsonwebtoken::encode(&header, claims, &self.encoding_key).expect("JWT signing failed")
    }
}

struct MockIdpState {
    issuer: String,
    active_key: RsaKeyPair,
    next_id_token: Option<String>,
    next_access_token: Option<String>,
    userinfo_response: Value,
    jwks_fetches: usize,
    last_token_form: HashMap<String, String>,
}

async fn start_mock_idp(initial_key: RsaKeyPair) -> (String, Arc<Mutex<MockIdpState>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let issuer = format!("http://{}/application/o/reminders/", addr);

    let state = Arc::new(Mutex::new(MockIdpState {
        issuer: issuer.clone(),
        active_key: initial_key,
        next_id_token: None,
        next_access_token: Some("mock-access-token".to_string()),
        userinfo_response: json!({
            "sub": "user-2",
            "preferred_username": "userinfo_alice",
            "name": "Alice From UserInfo"
        }),
        jwks_fetches: 0,
        last_token_form: HashMap::new(),
    }));

    let router = Router::new()
        .route(
            "/application/o/reminders/.well-known/openid-configuration",
            get(|State(st): State<Arc<Mutex<MockIdpState>>>| async move {
                let guard = st.lock().await;
                let base = guard.issuer.trim_end_matches('/');
                Json(json!({
                    "issuer": guard.issuer,
                    "authorization_endpoint": format!("{}/authorize", base),
                    "token_endpoint": format!("{}/token", base),
                    "jwks_uri": format!("{}/jwks", base),
                    "userinfo_endpoint": format!("{}/userinfo", base),
                    "end_session_endpoint": format!("{}/end-session", base),
                }))
            }),
        )
        .route(
            "/application/o/reminders/jwks",
            get(|State(st): State<Arc<Mutex<MockIdpState>>>| async move {
                let mut guard = st.lock().await;
                guard.jwks_fetches += 1;
                Json(json!({ "keys": [guard.active_key.jwk] }))
            }),
        )
        .route(
            "/application/o/reminders/token",
            post(
                |State(st): State<Arc<Mutex<MockIdpState>>>, body: axum::body::Bytes| async move {
                    let form: HashMap<String, String> =
                        url::form_urlencoded::parse(&body).into_owned().collect();
                    let mut guard = st.lock().await;
                    guard.last_token_form = form;
                    let id_token = guard.next_id_token.clone().unwrap_or_default();
                    let access_token = guard.next_access_token.clone();
                    Json(json!({
                        "id_token": id_token,
                        "access_token": access_token,
                        "token_type": "Bearer"
                    }))
                },
            ),
        )
        .route(
            "/application/o/reminders/userinfo",
            get(|State(st): State<Arc<Mutex<MockIdpState>>>| async move {
                let guard = st.lock().await;
                Json(guard.userinfo_response.clone())
            }),
        )
        .with_state(state.clone());

    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    (issuer, state)
}

fn make_config(profile: &str, issuer: Option<String>, secret: Option<String>) -> Config {
    Config {
        db_folder: ".".to_string(),
        dev_username: "dev_user".to_string(),
        dev_name: "Dev User".to_string(),
        port: 8080,
        profile: profile.to_string(),
        config_file: "/nonexistent/config.yaml".to_string(),
        base_url: None,
        redirect_url: None,
        mcp_keys: HashMap::new(),
        app_base_url: Some("https://reminders.example.com".to_string()),
        oidc_issuer_url: issuer,
        oidc_client_id: Some("reminders-client".to_string()),
        oidc_client_secret: Some("super-client-secret".to_string()),
        oidc_redirect_uri: None,
        oidc_scopes: "openid profile email".to_string(),
        oidc_username_claim: "preferred_username".to_string(),
        oidc_name_claim: "name".to_string(),
        session_secret: secret,
        session_ttl_seconds: 86400,
        cookie_secure: None,
    }
}

async fn make_app_state(config: Config) -> Arc<AppState> {
    let conn = tokio_rusqlite::Connection::open_in_memory().await.unwrap();
    db::init_schema(&conn).await;
    Arc::new(AppState {
        db: conn,
        config,
        web_client: reqwest::Client::new(),
        oidc: Arc::new(OidcClient::new()),
    })
}

fn extract_set_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(header::SET_COOKIE) {
        let s = val.to_str().ok()?;
        let prefix = format!("{}=", name);
        if s.starts_with(&prefix) {
            return Some(s.to_string());
        }
    }
    None
}

fn cookie_pair_from_set_cookie(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

#[tokio::test]
async fn test_unauthenticated_spa_redirects_and_api_returns_401_and_ignores_authentik_headers() {
    let key = RsaKeyPair::generate("kid-1");
    let (issuer, _idp) = start_mock_idp(key).await;
    let config = make_config(
        "prod",
        Some(issuer.clone()),
        Some("0123456789abcdef0123456789abcdef".to_string()),
    );
    let state = make_app_state(config).await;
    let app = build_app(state);

    // 1. /healthz is unauthenticated 200 OK
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 2. Unauthenticated / -> 302 to OIDC authorization_endpoint with PKCE S256, state, nonce
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FOUND);
    let location = resp
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    let auth_url = Url::parse(location).unwrap();
    assert_eq!(auth_url.path(), "/application/o/reminders/authorize");
    let q: HashMap<String, String> = auth_url.query_pairs().into_owned().collect();
    assert_eq!(q.get("response_type").map(String::as_str), Some("code"));
    assert_eq!(
        q.get("client_id").map(String::as_str),
        Some("reminders-client")
    );
    assert_eq!(
        q.get("redirect_uri").map(String::as_str),
        Some("https://reminders.example.com/auth/callback")
    );
    assert_eq!(
        q.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert!(!q.get("code_challenge").unwrap().is_empty());
    assert!(!q.get("state").unwrap().is_empty());
    assert!(!q.get("nonce").unwrap().is_empty());

    let tx_cookie = extract_set_cookie(resp.headers(), OIDC_TX_COOKIE_NAME).unwrap();
    assert!(tx_cookie.contains("HttpOnly"));
    assert!(tx_cookie.contains("SameSite=Lax"));
    assert!(tx_cookie.contains("Secure"));

    // 3. Unauthenticated /api/reminders -> 401 JSON (even with spoofed X-authentik headers)
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/reminders")
                .header("X-authentik-username", "spoofed")
                .header("X-authentik-name", "Spoofed User")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["error"], "unauthorized");
    assert_eq!(json["login_url"], "/auth/login");

    // 4. Unmatched /api/* route returns 401 JSON (never 302) when unauthenticated
    let missing_api = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_api.status(), StatusCode::UNAUTHORIZED);
    let missing_body: Value = serde_json::from_slice(
        &axum::body::to_bytes(missing_api.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(missing_body["error"], "unauthorized");

    // 5. Unauthenticated /favicon.ico returns 401 without setting reminders_oidc_tx
    let favicon_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/favicon.ico")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(favicon_resp.status(), StatusCode::UNAUTHORIZED);
    assert!(extract_set_cookie(favicon_resp.headers(), OIDC_TX_COOKIE_NAME).is_none());

    // 6. validate_return_to rejects /auth/* and /api/* prefixes to prevent loops
    assert_eq!(oidc::validate_return_to(Some("/auth/login")), "/");
    assert_eq!(oidc::validate_return_to(Some("/auth/callback")), "/");
    assert_eq!(oidc::validate_return_to(Some("/api/reminders")), "/");
    assert_eq!(oidc::validate_return_to(Some("//evil.com")), "/");
    assert_eq!(oidc::validate_return_to(Some("/config")), "/config");
}

#[tokio::test]
async fn test_oidc_callback_happy_path_rotation_userinfo_and_logout_and_csrf() {
    let key1 = RsaKeyPair::generate("kid-1");
    let key2 = RsaKeyPair::generate("kid-2");
    let (issuer, idp) = start_mock_idp(key1.clone()).await;

    let config = make_config(
        "prod",
        Some(issuer.clone()),
        Some("0123456789abcdef0123456789abcdef".to_string()),
    );
    let state = make_app_state(config).await;
    let app = build_app(state.clone());

    // Step 1: Start login from /config
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::FOUND);
    let tx_set_cookie = extract_set_cookie(login_resp.headers(), OIDC_TX_COOKIE_NAME).unwrap();
    let tx_cookie_header = cookie_pair_from_set_cookie(&tx_set_cookie);
    let auth_url = Url::parse(
        login_resp
            .headers()
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let q: HashMap<String, String> = auth_url.query_pairs().into_owned().collect();
    let state_param = q.get("state").unwrap().clone();
    let nonce_param = q.get("nonce").unwrap().clone();
    let challenge = q.get("code_challenge").unwrap().clone();

    // Prepare signed RS256 ID token
    let now = chrono::Utc::now().timestamp();
    let id_token = key1.sign_jwt(&json!({
        "iss": issuer,
        "sub": "user-1",
        "aud": "reminders-client",
        "exp": now + 300,
        "iat": now,
        "nonce": nonce_param,
        "preferred_username": "alice",
        "name": "Alice Example"
    }));
    {
        let mut guard = idp.lock().await;
        guard.next_id_token = Some(id_token);
    }

    // Step 2: Callback
    let cb_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/auth/callback?code=authcode123&state={}",
                    state_param
                ))
                .header(header::COOKIE, &tx_cookie_header)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_resp.status(), StatusCode::FOUND);
    assert_eq!(
        cb_resp
            .headers()
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap(),
        "/config"
    );

    // Verify PKCE code_verifier sent to token endpoint matches code_challenge
    {
        let guard = idp.lock().await;
        let verifier = guard.last_token_form.get("code_verifier").unwrap();
        assert_eq!(crypto::pkce_s256_challenge(verifier), challenge);
        assert_eq!(
            guard
                .last_token_form
                .get("client_secret")
                .map(String::as_str),
            Some("super-client-secret")
        );
    }

    let session_set_cookie = extract_set_cookie(cb_resp.headers(), SESSION_COOKIE_NAME).unwrap();
    assert!(session_set_cookie.contains("HttpOnly"));
    assert!(session_set_cookie.contains("SameSite=Lax"));
    let session_cookie_header = cookie_pair_from_set_cookie(&session_set_cookie);

    // Step 3: Authenticated /api/user-info
    let user_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/user-info")
                .header(header::COOKIE, &session_cookie_header)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(user_resp.status(), StatusCode::OK);
    let user_body = axum::body::to_bytes(user_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let user_info: UserInfoResponse = serde_json::from_slice(&user_body).unwrap();
    assert_eq!(user_info.username, "alice");
    assert_eq!(user_info.name, "Alice Example");
    assert_eq!(user_info.auth_mode, "oidc");

    // Step 4: CSRF rejection on cross-site POST /api/reminders
    let csrf_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/reminders")
                .header(header::COOKIE, &session_cookie_header)
                .header(header::ORIGIN, "https://evil.example.com")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"reminderMessage":"bad"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(csrf_bad.status(), StatusCode::FORBIDDEN);

    // Step 5: Valid same-origin POST /api/reminders
    let csrf_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/reminders")
                .header(header::COOKIE, &session_cookie_header)
                .header(header::ORIGIN, "https://reminders.example.com")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"reminderMessage":"hello"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(csrf_ok.status(), StatusCode::OK);

    // Step 6: JWKS key rotation + userinfo fallback
    // Rotate IdP active key to key2 and omit preferred_username/name from ID token
    let login_resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/login?next=/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let tx_cookie2 = cookie_pair_from_set_cookie(
        &extract_set_cookie(login_resp2.headers(), OIDC_TX_COOKIE_NAME).unwrap(),
    );
    let auth_url2 = Url::parse(
        login_resp2
            .headers()
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let q2: HashMap<String, String> = auth_url2.query_pairs().into_owned().collect();
    let id_token_rotated = key2.sign_jwt(&json!({
        "iss": issuer,
        "sub": "user-2",
        "aud": "reminders-client",
        "exp": now + 300,
        "iat": now,
        "nonce": q2.get("nonce").unwrap()
    }));
    {
        let mut guard = idp.lock().await;
        guard.active_key = key2;
        guard.next_id_token = Some(id_token_rotated);
    }

    let cb_resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/auth/callback?code=rotated&state={}",
                    q2.get("state").unwrap()
                ))
                .header(header::COOKIE, &tx_cookie2)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_resp2.status(), StatusCode::FOUND);
    {
        let guard = idp.lock().await;
        assert_eq!(
            guard.jwks_fetches, 2,
            "JWKS should be re-fetched once on kid miss"
        );
    }
    let session2 = cookie_pair_from_set_cookie(
        &extract_set_cookie(cb_resp2.headers(), SESSION_COOKIE_NAME).unwrap(),
    );
    let user_resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/user-info")
                .header(header::COOKIE, &session2)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let user_info2: UserInfoResponse = serde_json::from_slice(
        &axum::body::to_bytes(user_resp2.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(user_info2.username, "userinfo_alice");
    assert_eq!(user_info2.name, "Alice From UserInfo");

    // Step 7: Logout redirects 303 to end_session_endpoint and clears cookie
    let logout_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/auth/logout")
                .header(header::COOKIE, &session_cookie_header)
                .header(header::ORIGIN, "https://reminders.example.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout_resp.status(), StatusCode::SEE_OTHER);
    let logout_loc = logout_resp
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(logout_loc.contains("/end-session?"));
    assert!(logout_loc.contains("client_id=reminders-client"));
    assert!(logout_loc.contains("id_token_hint="));
    assert!(logout_loc.contains("post_logout_redirect_uri="));
    let cleared = extract_set_cookie(logout_resp.headers(), SESSION_COOKIE_NAME).unwrap();
    assert!(cleared.contains("Max-Age=0"));
}

#[tokio::test]
async fn test_oidc_callback_rejects_errors_bad_state_tampered_cookie_bad_nonce_and_expired_jwt() {
    let key = RsaKeyPair::generate("kid-1");
    let (issuer, idp) = start_mock_idp(key.clone()).await;
    let config = make_config(
        "prod",
        Some(issuer.clone()),
        Some("0123456789abcdef0123456789abcdef".to_string()),
    );
    let state = make_app_state(config).await;
    let app = build_app(state);

    // 1. IdP error param -> 401 HTML with manual login link (no redirect)
    let err_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/callback?error=access_denied&error_description=User+cancelled")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(err_resp.status(), StatusCode::UNAUTHORIZED);
    let html = String::from_utf8(
        axum::body::to_bytes(err_resp.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("/auth/login"));
    assert!(!html.contains("User cancelled"));

    // Start valid login to obtain real tx cookie & state/nonce
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let tx_cookie = cookie_pair_from_set_cookie(
        &extract_set_cookie(login_resp.headers(), OIDC_TX_COOKIE_NAME).unwrap(),
    );
    let auth_url = Url::parse(
        login_resp
            .headers()
            .get(header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap(),
    )
    .unwrap();
    let q: HashMap<String, String> = auth_url.query_pairs().into_owned().collect();
    let valid_state = q.get("state").unwrap().clone();
    let valid_nonce = q.get("nonce").unwrap().clone();

    // 2. Bad state -> 400
    let bad_state = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/callback?code=abc&state=wrong-state")
                .header(header::COOKIE, &tx_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_state.status(), StatusCode::BAD_REQUEST);

    // 3. Tampered cookie -> 400
    let tampered = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/auth/callback?code=abc&state={}", valid_state))
                .header(
                    header::COOKIE,
                    format!("{}=tamperedvalue", OIDC_TX_COOKIE_NAME),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tampered.status(), StatusCode::BAD_REQUEST);

    // 4. Wrong nonce in ID token -> 401
    let now = chrono::Utc::now().timestamp();
    {
        let mut guard = idp.lock().await;
        guard.next_id_token = Some(key.sign_jwt(&json!({
            "iss": issuer,
            "sub": "u1",
            "aud": "reminders-client",
            "exp": now + 300,
            "iat": now,
            "nonce": "wrong-nonce",
            "preferred_username": "alice"
        })));
    }
    let bad_nonce = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/auth/callback?code=abc&state={}", valid_state))
                .header(header::COOKIE, &tx_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_nonce.status(), StatusCode::UNAUTHORIZED);

    // 5. Expired JWT -> 401
    {
        let mut guard = idp.lock().await;
        guard.next_id_token = Some(key.sign_jwt(&json!({
            "iss": issuer,
            "sub": "u1",
            "aud": "reminders-client",
            "exp": now - 600,
            "iat": now - 900,
            "nonce": valid_nonce,
            "preferred_username": "alice"
        })));
    }
    let expired_jwt = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/auth/callback?code=abc&state={}", valid_state))
                .header(header::COOKIE, &tx_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(expired_jwt.status(), StatusCode::UNAUTHORIZED);

    // 6. UserInfo sub mismatch (OIDC Core 1.0 §5.3.2) -> ignore userinfo and fail 401
    {
        let mut guard = idp.lock().await;
        guard.userinfo_response = json!({
            "sub": "different-subject",
            "preferred_username": "attacker",
            "name": "Attacker"
        });
        guard.next_id_token = Some(key.sign_jwt(&json!({
            "iss": issuer,
            "sub": "expected-subject",
            "aud": "reminders-client",
            "exp": now + 300,
            "iat": now,
            "nonce": valid_nonce
        })));
    }
    let sub_mismatch = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/auth/callback?code=abc&state={}", valid_state))
                .header(header::COOKIE, &tx_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sub_mismatch.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn test_dev_mode_bypass_and_config_lifecycle_and_needs_rotation() {
    let config = make_config("dev", None, None);
    assert!(config.validate().is_ok());
    let state = make_app_state(config.clone()).await;
    let app = build_app(state.clone());

    // 1. /api/user-info works without OIDC or cookies
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/user-info")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ui: UserInfoResponse = serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ui.username, "dev_user");
    assert_eq!(ui.name, "Dev User");
    assert_eq!(ui.auth_mode, "dev");

    // 2. /auth/login and /auth/logout redirect to /
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(login_resp.headers().get(header::LOCATION).unwrap(), "/");

    let logout_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/auth/logout")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout_resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(logout_resp.headers().get(header::LOCATION).unwrap(), "/");

    // 3. GET /api/config auto-provisions key; second GET returns same key
    let cfg_resp1 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cfg_resp1.status(), StatusCode::OK);
    let cfg1: UserConfigResponse = serde_json::from_slice(
        &axum::body::to_bytes(cfg_resp1.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    let key1 = cfg1.api_key.clone().unwrap();
    assert!(key1.starts_with("rem_"));
    assert!(!cfg1.needs_rotation);
    assert!(cfg1.notification_url.is_none());

    let cfg_resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let cfg2: UserConfigResponse = serde_json::from_slice(
        &axum::body::to_bytes(cfg_resp2.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cfg2.api_key.as_deref(), Some(key1.as_str()));

    // 4. PUT /api/config validates URL (rejects invalid, accepts Docker/private http URL, clears on empty)
    let bad_url = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/config")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"notification_url":"ftp://apprise:8000/notify"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_url.status(), StatusCode::BAD_REQUEST);

    let ok_url = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/config")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"notification_url":"http://apprise:8000/notify/my-key"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_url.status(), StatusCode::OK);
    let cfg3: UserConfigResponse = serde_json::from_slice(
        &axum::body::to_bytes(ok_url.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        cfg3.notification_url.as_deref(),
        Some("http://apprise:8000/notify/my-key")
    );

    // 5. Rotate API key invalidates old key and produces new key
    let rot_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/config/rotate-api-key")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rot_resp.status(), StatusCode::OK);
    let cfg_rot: UserConfigResponse = serde_json::from_slice(
        &axum::body::to_bytes(rot_resp.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    let key2 = cfg_rot.api_key.clone().unwrap();
    assert_ne!(key1, key2);

    // Old key rejected on trigger-reminders (even in dev mode!)
    let old_key_trigger = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/trigger-reminders")
                .header(header::AUTHORIZATION, format!("Bearer {}", key1))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(old_key_trigger.status(), StatusCode::UNAUTHORIZED);

    // 6. Secret rotation safety: same DB, new SESSION_SECRET -> needs_rotation: true, api_key: null,
    //    while key2 hash STILL authenticates trigger-reminders!
    let mut rotated_secret_cfg = config.clone();
    rotated_secret_cfg.session_secret =
        Some("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz".to_string());
    let state_new_secret = Arc::new(AppState {
        db: state.db.clone(),
        config: rotated_secret_cfg,
        web_client: reqwest::Client::new(),
        oidc: Arc::new(OidcClient::new()),
    });
    let app_new_secret = build_app(state_new_secret);

    let cfg_after_secret = app_new_secret
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cfg_after_secret.status(), StatusCode::OK);
    let cfg_ns: UserConfigResponse = serde_json::from_slice(
        &axum::body::to_bytes(cfg_after_secret.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(cfg_ns.api_key.is_none());
    assert!(cfg_ns.needs_rotation);

    // Key2 still authenticates trigger-reminders (0 reminders -> 200 OK)
    let trigger_after_secret = app_new_secret
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/trigger-reminders")
                .header("X-API-Key", &key2)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(trigger_after_secret.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_scoped_trigger_reminders_isolation_and_api_key_endpoint_restrictions() {
    // Start a mock Apprise/notification receiver to record exact incoming requests
    let recorded: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let rec_clone = recorded.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let notify_addr = listener.local_addr().unwrap();
    let notify_router = Router::new().route(
        "/notify/alice-hook",
        post(
            move |uri: axum::extract::OriginalUri, Json(body): Json<Value>| {
                let rec = rec_clone.clone();
                async move {
                    rec.lock().await.push((uri.0.to_string(), body));
                    StatusCode::OK
                }
            },
        ),
    );
    tokio::spawn(async move {
        axum::serve(listener, notify_router).await.unwrap();
    });

    let config = make_config(
        "prod",
        Some("https://idp.example.com/application/o/reminders/".to_string()),
        Some("0123456789abcdef0123456789abcdef".to_string()),
    );
    let state = make_app_state(config.clone()).await;
    let app = build_app(state.clone());

    // Create session cookie for alice and bob
    let alice_cookie = format!(
        "{}={}",
        SESSION_COOKIE_NAME,
        oidc::build_session_cookie_value(&config, "alice".into(), "Alice".into(), None).unwrap()
    );
    let bob_cookie = format!(
        "{}={}",
        SESSION_COOKIE_NAME,
        oidc::build_session_cookie_value(&config, "bob".into(), "Bob".into(), None).unwrap()
    );

    // Provision API keys for alice and bob
    let alice_cfg: UserConfigResponse = serde_json::from_slice(
        &axum::body::to_bytes(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/config")
                        .header(header::COOKIE, &alice_cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .into_body(),
            usize::MAX,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let alice_key = alice_cfg.api_key.unwrap();

    let _bob_cfg = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::COOKIE, &bob_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    // Seed reminders for both alice and bob
    db::save_reminder(
        &state.db,
        Reminder {
            id: None,
            username: Some("alice".to_string()),
            created_time: None,
            reminder_message: "Alice task 1".to_string(),
        },
    )
    .await
    .unwrap();
    db::save_reminder(
        &state.db,
        Reminder {
            id: None,
            username: Some("bob".to_string()),
            created_time: None,
            reminder_message: "Bob secret task".to_string(),
        },
    )
    .await
    .unwrap();

    // 1. Trigger with unset notification_url -> 400 and alice's reminder remains untouched
    let unset_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/trigger-reminders")
                .header(header::AUTHORIZATION, format!("Bearer {}", alice_key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unset_resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        db::find_all_by_username(&state.db, "alice".to_string())
            .await
            .unwrap()
            .len(),
        1
    );

    // 2. API key must be rejected on /api/reminders, /api/config, and /api/user-info
    for path in ["/api/reminders", "/api/config", "/api/user-info"] {
        let r1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header(header::AUTHORIZATION, format!("Bearer {}", alice_key))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r1.status(),
            StatusCode::UNAUTHORIZED,
            "Bearer rejected on {}",
            path
        );

        let r2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("X-API-Key", &alice_key)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            r2.status(),
            StatusCode::UNAUTHORIZED,
            "X-API-Key rejected on {}",
            path
        );
    }

    // 3. Configure alice's notification_url
    let alice_url = format!("http://{}/notify/alice-hook", notify_addr);
    let set_url_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/config")
                .header(header::COOKIE, &alice_cookie)
                .header(header::ORIGIN, "https://reminders.example.com")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::to_string(&json!({ "notification_url": alice_url })).unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(set_url_resp.status(), StatusCode::OK);

    // 4. Trigger with Alice's Bearer key -> posts ONLY Alice's reminder, no ?tag=, deletes only Alice's
    let trig_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/trigger-reminders")
                .header(header::AUTHORIZATION, format!("Bearer {}", alice_key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(trig_resp.status(), StatusCode::OK);
    let trig_json: TriggerRemindersResponse = serde_json::from_slice(
        &axum::body::to_bytes(trig_resp.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(trig_json.triggered, 1);
    assert_eq!(trig_json.failed, 0);

    {
        let calls = recorded.lock().await;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "/notify/alice-hook"); // No ?tag= appended
        assert_eq!(calls[0].1["title"], "Reminder");
        assert_eq!(calls[0].1["body"], "Alice task 1");
    }

    // Alice's reminders are deleted, Bob's remain untouched
    assert!(db::find_all_by_username(&state.db, "alice".to_string())
        .await
        .unwrap()
        .is_empty());
    let bob_rems = db::find_all_by_username(&state.db, "bob".to_string())
        .await
        .unwrap();
    assert_eq!(bob_rems.len(), 1);
    assert_eq!(bob_rems[0].reminder_message, "Bob secret task");

    // Verify api_key_last_used_time was recorded and X-API-Key also works
    let alice_cfg_after: UserConfigResponse = serde_json::from_slice(
        &axum::body::to_bytes(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/config")
                        .header(header::COOKIE, &alice_cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .into_body(),
            usize::MAX,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(alice_cfg_after.api_key_last_used_time.is_some());

    let x_api_key_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/trigger-reminders")
                .header("X-API-Key", &alice_key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(x_api_key_resp.status(), StatusCode::OK);

    // Case-insensitive Bearer scheme per RFC 7235
    let upper_bearer_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/trigger-reminders")
                .header(header::AUTHORIZATION, format!("BEARER {}", alice_key))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upper_bearer_resp.status(), StatusCode::OK);

    // Non-ASCII Authorization header must fail 401 (never fall through)
    let non_ascii_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/trigger-reminders")
                .header(
                    header::AUTHORIZATION,
                    axum::http::HeaderValue::from_bytes(b"Bearer \xff\xfe").unwrap(),
                )
                .header(header::COOKIE, &alice_cookie)
                .header(header::ORIGIN, "https://reminders.example.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(non_ascii_resp.status(), StatusCode::UNAUTHORIZED);

    // Authenticated unmatched /api/* returns 404 JSON
    let auth_404 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/does-not-exist")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_404.status(), StatusCode::NOT_FOUND);
}
