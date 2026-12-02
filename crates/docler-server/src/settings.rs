use std::net::IpAddr;

use secrecy::SecretString;

pub const TOKEN_ENV: &str = "DOCLER_API_TOKEN";
pub const CORS_ORIGINS_ENV: &str = "DOCLER_API_CORS_ORIGINS";
pub const MAX_UPLOAD_MB_ENV: &str = "DOCLER_API_MAX_UPLOAD_MB";
pub const DEFAULT_MAX_UPLOAD_MB: usize = 100;

/// Settings for the Docler HTTP API server.
#[derive(Debug, Clone)]
pub struct ApiSettings {
    /// Bearer token clients must send (`Authorization: Bearer <token>`).
    /// Required when binding to any non-loopback address.
    pub token: Option<SecretString>,
    /// Allowed CORS origins; empty disables CORS.
    pub cors_origins: Vec<String>,
    /// Maximum request body size in bytes (larger uploads receive `413 Payload Too Large`).
    pub max_upload_bytes: usize,
}

impl Default for ApiSettings {
    fn default() -> Self {
        Self {
            token: None,
            cors_origins: Vec::new(),
            max_upload_bytes: DEFAULT_MAX_UPLOAD_MB * 1024 * 1024,
        }
    }
}

impl ApiSettings {
    /// Read settings from `DOCLER_API_*` environment variables.
    #[must_use]
    pub fn from_env() -> Self {
        let token = std::env::var(TOKEN_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(SecretString::from);

        let cors_origins = std::env::var(CORS_ORIGINS_ENV)
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();

        let max_upload_mb = std::env::var(MAX_UPLOAD_MB_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&mb| mb > 0)
            .unwrap_or(DEFAULT_MAX_UPLOAD_MB);

        Self {
            token,
            cors_origins,
            max_upload_bytes: max_upload_mb.saturating_mul(1024 * 1024),
        }
    }
}

/// Whether `host` only accepts local loopback connections.
#[must_use]
pub fn is_loopback(host: &str) -> bool {
    let trimmed = host.trim().trim_matches(|c| c == '[' || c == ']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Refuse to serve on a non-loopback address without `DOCLER_API_TOKEN`.
pub fn check_bind(host: &str, settings: &ApiSettings) -> Result<(), String> {
    if settings.token.is_none() && !is_loopback(host) {
        return Err(format!(
            "set {TOKEN_ENV} to serve the Docler API on `{host}` (not a loopback address)"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_and_bind_checks() {
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("::1"));
        assert!(is_loopback("[::1]"));
        assert!(is_loopback("localhost"));
        assert!(!is_loopback("0.0.0.0"));
        assert!(!is_loopback("192.168.1.10"));

        let no_token = ApiSettings::default();
        assert!(check_bind("127.0.0.1", &no_token).is_ok());
        assert!(check_bind("0.0.0.0", &no_token).is_err());

        let with_token = ApiSettings {
            token: Some(SecretString::from("secret".to_owned())),
            ..ApiSettings::default()
        };
        assert!(check_bind("0.0.0.0", &with_token).is_ok());
    }
}
