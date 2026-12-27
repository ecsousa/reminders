use axum::http::{header, HeaderMap};
use std::env;

const DEV_FALLBACK_SECRET: &str = "reminders-local-dev-secret-not-for-production-use-0001";

#[derive(Clone, Debug)]
pub struct Config {
    pub db_folder: String,
    pub dev_username: String,
    pub dev_name: String,
    pub port: u16,
    pub profile: String,
    pub app_base_url: Option<String>,
    pub oidc_issuer_url: Option<String>,
    pub oidc_client_id: Option<String>,
    pub oidc_client_secret: Option<String>,
    pub oidc_redirect_uri: Option<String>,
    pub oidc_scopes: String,
    pub oidc_username_claim: String,
    pub oidc_name_claim: String,
    pub session_secret: Option<String>,
    pub session_ttl_seconds: u64,
    pub cookie_secure: Option<bool>,
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl Config {
    pub fn from_env() -> Self {
        let db_folder = env::var("DB_FOLDER").unwrap_or_else(|_| ".".to_string());
        let dev_username = env::var("DEV_USERNAME").unwrap_or_else(|_| "dev_user".to_string());
        let dev_name = env::var("DEV_NAME").unwrap_or_else(|_| "Dev User".to_string());
        let port = env::var("PORT")
            .unwrap_or_else(|_| "8080".to_string())
            .parse()
            .unwrap_or(8080);
        let profile = env::var("APP_PROFILE").unwrap_or_else(|_| "prod".to_string());

        let app_base_url = non_empty_env("APP_BASE_URL")
            .map(|v| v.trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty());
        let oidc_issuer_url = non_empty_env("OIDC_ISSUER_URL");
        let oidc_client_id = non_empty_env("OIDC_CLIENT_ID");
        let oidc_client_secret = non_empty_env("OIDC_CLIENT_SECRET");
        let oidc_redirect_uri = non_empty_env("OIDC_REDIRECT_URI");
        let oidc_scopes =
            non_empty_env("OIDC_SCOPES").unwrap_or_else(|| "openid profile email".to_string());
        let oidc_username_claim = non_empty_env("OIDC_USERNAME_CLAIM")
            .unwrap_or_else(|| "preferred_username".to_string());
        let oidc_name_claim =
            non_empty_env("OIDC_NAME_CLAIM").unwrap_or_else(|| "name".to_string());
        let session_secret = non_empty_env("SESSION_SECRET");
        let session_ttl_seconds = env::var("SESSION_TTL_SECONDS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(86400);
        let cookie_secure =
            non_empty_env("COOKIE_SECURE").and_then(|v| match v.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Some(true),
                "false" | "0" | "no" => Some(false),
                _ => None,
            });

        Config {
            db_folder,
            dev_username,
            dev_name,
            port,
            profile,
            app_base_url,
            oidc_issuer_url,
            oidc_client_id,
            oidc_client_secret,
            oidc_redirect_uri,
            oidc_scopes,
            oidc_username_claim,
            oidc_name_claim,
            session_secret,
            session_ttl_seconds,
            cookie_secure,
        }
    }

    pub fn is_dev(&self) -> bool {
        self.profile == "dev"
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.is_dev() {
            return Ok(());
        }

        let mut missing = Vec::new();
        if self
            .oidc_issuer_url
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            missing.push("OIDC_ISSUER_URL");
        }
        if self
            .oidc_client_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            missing.push("OIDC_CLIENT_ID");
        }
        match self.session_secret.as_deref() {
            Some(s) if s.len() >= 32 => {}
            Some(_) => {
                return Err(
                    "SESSION_SECRET must be at least 32 characters long when APP_PROFILE != 'dev'"
                        .to_string(),
                );
            }
            None => missing.push("SESSION_SECRET (min 32 chars)"),
        }

        if !missing.is_empty() {
            return Err(format!(
                "Missing required configuration for APP_PROFILE='{}': {}",
                self.profile,
                missing.join(", ")
            ));
        }

        Ok(())
    }

    pub fn effective_session_secret(&self) -> &str {
        self.session_secret
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(DEV_FALLBACK_SECRET)
    }

    pub fn resolve_base_url(&self, headers: &HeaderMap) -> String {
        if let Some(ref base) = self.app_base_url {
            let trimmed = base.trim().trim_end_matches('/');
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }

        let host = headers
            .get("x-forwarded-host")
            .or_else(|| headers.get(header::HOST))
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.split(',').next())
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| format!("localhost:{}", self.port));

        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.split(',').next())
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|p| p == "http" || p == "https")
            .unwrap_or_else(|| "http".to_string());

        format!("{}://{}", proto, host)
    }

    pub fn resolve_redirect_uri(&self, headers: &HeaderMap) -> String {
        if let Some(ref uri) = self.oidc_redirect_uri {
            let trimmed = uri.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        format!("{}/auth/callback", self.resolve_base_url(headers))
    }

    pub fn cookie_secure(&self, headers: &HeaderMap) -> bool {
        if let Some(secure) = self.cookie_secure {
            return secure;
        }
        self.resolve_base_url(headers).starts_with("https://")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_test_config(profile: &str) -> Config {
        Config {
            db_folder: ".".to_string(),
            dev_username: "dev_user".to_string(),
            dev_name: "Dev User".to_string(),
            port: 8080,
            profile: profile.to_string(),
            app_base_url: None,
            oidc_issuer_url: None,
            oidc_client_id: None,
            oidc_client_secret: None,
            oidc_redirect_uri: None,
            oidc_scopes: "openid profile email".to_string(),
            oidc_username_claim: "preferred_username".to_string(),
            oidc_name_claim: "name".to_string(),
            session_secret: None,
            session_ttl_seconds: 86400,
            cookie_secure: None,
        }
    }

    #[test]
    fn test_validate_dev_requires_no_oidc_or_secret() {
        let cfg = base_test_config("dev");
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn test_validate_prod_requires_oidc_and_secret() {
        let mut cfg = base_test_config("prod");
        assert!(cfg.validate().is_err());

        cfg.oidc_issuer_url = Some("https://idp.example.com/application/o/reminders/".to_string());
        cfg.oidc_client_id = Some("reminders-client".to_string());
        cfg.session_secret = Some("too-short".to_string());
        assert!(cfg.validate().is_err());

        cfg.session_secret = Some("0123456789abcdef0123456789abcdef".to_string());
        assert!(cfg.validate().is_ok());
    }
}
