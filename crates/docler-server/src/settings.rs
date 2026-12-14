use std::collections::BTreeSet;
use std::net::IpAddr;
use std::time::Duration;

use secrecy::SecretString;

pub const TOKEN_ENV: &str = "DOCLER_API_TOKEN";
pub const CORS_ORIGINS_ENV: &str = "DOCLER_API_CORS_ORIGINS";
pub const MAX_UPLOAD_MB_ENV: &str = "DOCLER_API_MAX_UPLOAD_MB";
pub const CONVERTERS_ENV: &str = "DOCLER_API_CONVERTERS";
pub const MAX_CONCURRENT_ENV: &str = "DOCLER_API_MAX_CONCURRENT";
pub const TIMEOUT_SECS_ENV: &str = "DOCLER_API_TIMEOUT_SECS";
pub const DEFAULT_MAX_UPLOAD_MB: usize = 100;
pub const DEFAULT_TIMEOUT_SECS: u64 = 600;

/// Converters clients may use when `DOCLER_API_CONVERTERS` is not set: the local ones and the
/// composites. Remote (paid) converters run on the server's API keys, so they are opt-in, and so
/// is `docling`, which needs gigabytes of memory.
pub const DEFAULT_CONVERTERS: &[&str] = &[
    "unpdf",
    "pdf_oxide",
    "pdf_layout",
    "undoc",
    "html",
    "text",
    "calamine",
    "csv",
    "hybrid",
    "router",
];

/// Which converter types (`ConverterConfig` tags) clients may request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConverterAllowList {
    /// Every compiled-in converter (`DOCLER_API_CONVERTERS=*`).
    All,
    /// Only these tags, e.g. `unpdf`, `mistral`, `hybrid`.
    Only(BTreeSet<String>),
}

impl ConverterAllowList {
    /// Parse a comma-separated list; `*` allows everything, `default` stands for
    /// [`DEFAULT_CONVERTERS`].
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let mut tags: BTreeSet<String> = raw
            .split(',')
            .map(|t| t.trim().to_ascii_lowercase().replace('-', "_"))
            .filter(|t| !t.is_empty())
            .collect();
        if tags.contains("*") {
            return Self::All;
        }
        if tags.remove("default") {
            tags.extend(DEFAULT_CONVERTERS.iter().map(|&t| t.to_owned()));
        }
        Self::Only(tags)
    }

    /// Whether clients may use the converter with this tag.
    #[must_use]
    pub fn allows(&self, tag: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(tags) => tags.contains(tag),
        }
    }
}

impl Default for ConverterAllowList {
    fn default() -> Self {
        Self::Only(DEFAULT_CONVERTERS.iter().map(|&t| t.to_owned()).collect())
    }
}

impl std::fmt::Display for ConverterAllowList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::All => f.write_str("*"),
            Self::Only(tags) => f.write_str(
                &tags
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(","),
            ),
        }
    }
}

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
    /// Converter types clients may request (default: local converters and composites).
    pub converters: ConverterAllowList,
    /// Conversions running at once; further requests wait for a free slot.
    pub max_concurrent: usize,
    /// Overall limit per conversion request, including the wait for a slot and the upload
    /// (`504 Gateway Timeout` afterwards).
    pub request_timeout: Duration,
}

fn default_max_concurrent() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
}

impl Default for ApiSettings {
    fn default() -> Self {
        Self {
            token: None,
            cors_origins: Vec::new(),
            max_upload_bytes: DEFAULT_MAX_UPLOAD_MB * 1024 * 1024,
            converters: ConverterAllowList::default(),
            max_concurrent: default_max_concurrent(),
            request_timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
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

        let converters = std::env::var(CONVERTERS_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map_or_else(ConverterAllowList::default, |v| {
                ConverterAllowList::parse(&v)
            });

        let max_concurrent = std::env::var(MAX_CONCURRENT_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(default_max_concurrent);

        let timeout_secs = std::env::var(TIMEOUT_SECS_ENV)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&s| s > 0)
            .unwrap_or(DEFAULT_TIMEOUT_SECS);

        Self {
            token,
            cors_origins,
            max_upload_bytes: max_upload_mb.saturating_mul(1024 * 1024),
            converters,
            max_concurrent,
            request_timeout: Duration::from_secs(timeout_secs),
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

    /// Local converters never spend the server's API keys, so the default allows all of them but
    /// `docling`.
    #[test]
    fn default_allow_list_covers_every_local_converter() {
        let default = ConverterAllowList::default();
        for info in docler::builtin_converters() {
            assert_eq!(
                default.allows(&info.name),
                !info.remote && info.name != "docling",
                "`{}` (remote: {}) has the wrong default",
                info.name,
                info.remote
            );
        }
    }

    #[test]
    fn converter_allow_list_parsing() {
        let default = ConverterAllowList::default();
        assert!(default.allows("unpdf"));
        assert!(default.allows("hybrid"));
        assert!(!default.allows("mistral"));

        let custom = ConverterAllowList::parse(" unpdf, Docling-Serve ,mistral");
        assert!(custom.allows("docling_serve"));
        assert!(custom.allows("mistral"));
        assert!(!custom.allows("azure"));
        assert_eq!(custom.to_string(), "docling_serve,mistral,unpdf");

        let more = ConverterAllowList::parse("default,mistral");
        assert!(more.allows("unpdf") && more.allows("mistral"));
        assert!(!more.allows("docling") && !more.allows("default"));
        assert_eq!(ConverterAllowList::parse("default"), default);

        assert_eq!(
            ConverterAllowList::parse("unpdf,*"),
            ConverterAllowList::All
        );
        assert!(ConverterAllowList::All.allows("llamaparse"));
    }
}
