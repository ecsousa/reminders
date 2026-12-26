use axum::http::{header, HeaderMap};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::Path;

const DEV_FALLBACK_SECRET: &str = "reminders-local-dev-secret-not-for-production-use-0001";

#[derive(Clone, Debug, Default)]
pub struct FileConfig {
    pub base_url: Option<String>,
    pub redirect_url: Option<String>,
    pub mcp_keys: HashMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub db_folder: String,
    pub dev_username: String,
    pub dev_name: String,
    pub port: u16,
    pub profile: String,
    pub config_file: String,
    pub base_url: Option<String>,
    pub redirect_url: Option<String>,
    pub mcp_keys: HashMap<String, String>,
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
        let config_file =
            env::var("CONFIG_FILE").unwrap_or_else(|_| "/data/config.yaml".to_string());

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

        let file_cfg = load_config_from_file(&config_file);

        Config {
            db_folder,
            dev_username,
            dev_name,
            port,
            profile,
            config_file,
            base_url: file_cfg.base_url,
            redirect_url: file_cfg.redirect_url,
            mcp_keys: file_cfg.mcp_keys,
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

        if let Some(configured_base) = self.get_file_config().base_url {
            let trimmed = configured_base.trim().trim_end_matches('/');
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

    pub fn get_file_config(&self) -> FileConfig {
        if Path::new(&self.config_file).exists() {
            let loaded = load_config_from_file(&self.config_file);
            if !loaded.mcp_keys.is_empty()
                || loaded.redirect_url.is_some()
                || loaded.base_url.is_some()
                || self.mcp_keys.is_empty()
            {
                return loaded;
            }
        }
        FileConfig {
            base_url: self.base_url.clone(),
            redirect_url: self.redirect_url.clone(),
            mcp_keys: self.mcp_keys.clone(),
        }
    }

    pub fn get_mcp_keys(&self) -> HashMap<String, String> {
        self.get_file_config().mcp_keys
    }
}

pub fn load_config_from_file(path: &str) -> FileConfig {
    match fs::read_to_string(path) {
        Ok(content) => {
            let cfg = parse_config_yaml(&content);
            tracing::debug!(
                "Loaded {} MCP keys (base_url: {:?}, redirect_url: {:?}) from {}",
                cfg.mcp_keys.len(),
                cfg.base_url,
                cfg.redirect_url,
                path
            );
            cfg
        }
        Err(e) => {
            tracing::debug!("Could not read config file at {}: {}", path, e);
            FileConfig::default()
        }
    }
}

pub fn parse_config_yaml(yaml_content: &str) -> FileConfig {
    let mut cfg = FileConfig::default();
    let mut in_mcp_keys = false;

    for raw_line in yaml_content.lines() {
        let line_without_comment = match raw_line.find('#') {
            Some(idx) => &raw_line[..idx],
            None => raw_line,
        };
        let trimmed = line_without_comment.trim();
        if trimmed.is_empty() {
            continue;
        }

        let is_indented_or_list =
            raw_line.starts_with(' ') || raw_line.starts_with('\t') || trimmed.starts_with('-');

        if !is_indented_or_list {
            if let Some(rest) = trimmed
                .strip_prefix("mcp-keys:")
                .or_else(|| trimmed.strip_prefix("mcp_keys:"))
            {
                in_mcp_keys = true;
                let rest = rest.trim();
                if !rest.is_empty() && rest != "[]" && rest != "{}" {
                    parse_key_entry(rest, &mut cfg.mcp_keys);
                }
            } else if let Some(rest) = trimmed
                .strip_prefix("base_url:")
                .or_else(|| trimmed.strip_prefix("base-url:"))
            {
                in_mcp_keys = false;
                let url_val = strip_quotes(rest).trim().trim_end_matches('/');
                if !url_val.is_empty() {
                    cfg.base_url = Some(url_val.to_string());
                }
            } else if let Some(rest) = trimmed
                .strip_prefix("redirect_url:")
                .or_else(|| trimmed.strip_prefix("redirect-url:"))
                .or_else(|| trimmed.strip_prefix("redirect_uri:"))
                .or_else(|| trimmed.strip_prefix("redirect-uri:"))
            {
                in_mcp_keys = false;
                let url_val = strip_quotes(rest).trim();
                if !url_val.is_empty() {
                    cfg.redirect_url = Some(url_val.to_string());
                }
            } else {
                in_mcp_keys = false;
            }
            continue;
        }

        if in_mcp_keys {
            let item = trimmed
                .strip_prefix('-')
                .map(|s| s.trim())
                .unwrap_or(trimmed);
            parse_key_entry(item, &mut cfg.mcp_keys);
        }
    }

    cfg
}

fn strip_quotes(s: &str) -> &str {
    let s = s.trim();
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn parse_key_entry(entry: &str, keys: &mut HashMap<String, String>) {
    let unquoted = strip_quotes(entry);
    if let Some((k, v)) = unquoted.split_once('=') {
        let user = strip_quotes(k).trim();
        let secret = strip_quotes(v).trim();
        if !user.is_empty() && !secret.is_empty() {
            keys.insert(user.to_string(), secret.to_string());
        }
    } else if let Some((k, v)) = unquoted.split_once(':') {
        let user = strip_quotes(k).trim();
        let secret = strip_quotes(v).trim();
        if !user.is_empty() && !secret.is_empty() {
            keys.insert(user.to_string(), secret.to_string());
        }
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
            config_file: "/nonexistent/config.yaml".to_string(),
            base_url: None,
            redirect_url: None,
            mcp_keys: HashMap::new(),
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

    #[test]
    fn test_parse_config_yaml_with_base_url_redirect_url_and_keys() {
        let yaml = r#"
base_url: https://reminders.example.com/
redirect_url: https://oauth-redirect.googleusercontent.com/r/some-id
mcp-keys:
  - dudu=someSuperSecretKey
  - alice=anotherSecret=WithEquals
"#;
        let cfg = parse_config_yaml(yaml);
        assert_eq!(
            cfg.base_url.as_deref(),
            Some("https://reminders.example.com")
        );
        assert_eq!(
            cfg.redirect_url.as_deref(),
            Some("https://oauth-redirect.googleusercontent.com/r/some-id")
        );
        assert_eq!(
            cfg.mcp_keys.get("dudu").map(String::as_str),
            Some("someSuperSecretKey")
        );
        assert_eq!(
            cfg.mcp_keys.get("alice").map(String::as_str),
            Some("anotherSecret=WithEquals")
        );
    }

    #[test]
    fn test_parse_mcp_keys_underscored_and_comments() {
        let yaml = r#"
# Main configuration
mcp_keys:
  - "bob=secret123" # inline comment
  - 'carol=secret456'
redirect_url: "https://vertexaisearch.cloud.google.com/oauth-redirect"
other_section:
  - ignored=value
"#;
        let cfg = parse_config_yaml(yaml);
        assert_eq!(cfg.mcp_keys.len(), 2);
        assert_eq!(
            cfg.mcp_keys.get("bob").map(String::as_str),
            Some("secret123")
        );
        assert_eq!(
            cfg.mcp_keys.get("carol").map(String::as_str),
            Some("secret456")
        );
        assert_eq!(
            cfg.redirect_url.as_deref(),
            Some("https://vertexaisearch.cloud.google.com/oauth-redirect")
        );
    }
}
