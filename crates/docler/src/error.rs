use std::time::Duration;

/// Convenient result alias for `docler`.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors produced by `docler` and its backends.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("converter `{converter}` does not support MIME type `{mime_type}`")]
    Unsupported {
        mime_type: String,
        converter: String,
    },

    #[error(
        "invalid page selection `{requested}`{}",
        page_count.map(|c| format!(" (document has {c} pages)")).unwrap_or_default()
    )]
    InvalidPageSelection {
        requested: String,
        page_count: Option<u32>,
    },

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("missing configuration: {0}")]
    MissingConfig(String),

    #[error("PDF error: {0}")]
    Pdf(String),

    #[error("wrong or missing PDF password")]
    WrongPassword,

    #[error("backend `{converter}` failed: {message}")]
    Backend { converter: String, message: String },

    #[error(
        "HTTP error from `{converter}`{}: {message}",
        status.map(|s| format!(" (status {s})")).unwrap_or_default()
    )]
    Http {
        converter: String,
        status: Option<u16>,
        message: String,
        retryable: bool,
    },

    #[error("converter `{converter}` timed out after {after:?}")]
    Timeout { converter: String, after: Duration },

    #[error("rendering page {page} took longer than {after:?}")]
    RenderTimeout { page: u32, after: Duration },

    #[error("pipeline contract violation in `{converter}`: {message}")]
    Contract { converter: String, message: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
