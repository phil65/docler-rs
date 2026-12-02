use std::future::Future;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use secrecy::SecretString;

use crate::error::{Error, Result};

/// Build a default [`reqwest::Client`] suitable for document-conversion APIs.
#[must_use]
pub fn default_client() -> Client {
    Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(300))
        .build()
        .expect("default reqwest client configuration is valid")
}

/// Resolve an API key from an explicit override or an environment variable.
pub fn resolve_env_secret(explicit: Option<SecretString>, env_var: &str) -> Result<SecretString> {
    if let Some(secret) = explicit {
        return Ok(secret);
    }
    match std::env::var(env_var) {
        Ok(val) if !val.trim().is_empty() => Ok(SecretString::from(val)),
        _ => Err(Error::MissingConfig(format!(
            "environment variable `{env_var}` is not set"
        ))),
    }
}

/// Resolve a non-secret configuration string (such as an endpoint URL) from an explicit override
/// or an environment variable.
pub fn resolve_env_string(explicit: Option<String>, env_var: &str) -> Result<String> {
    if let Some(val) = explicit
        && !val.trim().is_empty()
    {
        return Ok(val);
    }
    match std::env::var(env_var) {
        Ok(val) if !val.trim().is_empty() => Ok(val),
        _ => Err(Error::MissingConfig(format!(
            "environment variable `{env_var}` is not set"
        ))),
    }
}

/// Retry policy for transient HTTP errors.
#[derive(Debug, Clone)]
pub struct RetryConfig {
    pub max_retries: usize,
    pub initial_backoff: Duration,
    /// Cap applied to our own exponential backoff (server-supplied `Retry-After` is honored as-is).
    pub max_backoff: Duration,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            initial_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(10),
        }
    }
}

/// Send an **idempotent** HTTP request (`GET`, `DELETE`) with retries on `429`, `408`, `5xx`,
/// and connect/timeout transport errors, honoring `Retry-After`.
pub async fn send_with_retry<F>(
    converter: &str,
    retry: &RetryConfig,
    build_req: F,
) -> Result<Response>
where
    F: FnMut() -> RequestBuilder,
{
    send_inner(converter, retry, true, build_req).await
}

/// Send a **non-idempotent** HTTP `POST` (job submission / upload) with conservative retries:
/// retries **only** on `429` (rate limit) and connection errors where the request never reached
/// the server. Never retries `5xx` or timeouts so paid jobs are not submitted/billed twice.
pub async fn send_post_with_retry<F>(
    converter: &str,
    retry: &RetryConfig,
    build_req: F,
) -> Result<Response>
where
    F: FnMut() -> RequestBuilder,
{
    send_inner(converter, retry, false, build_req).await
}

async fn send_inner<F>(
    converter: &str,
    retry: &RetryConfig,
    idempotent: bool,
    mut build_req: F,
) -> Result<Response>
where
    F: FnMut() -> RequestBuilder,
{
    let mut attempt: usize = 0;
    let mut backoff = retry.initial_backoff;

    loop {
        match build_req().send().await {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    return Ok(resp);
                }

                let retryable = if idempotent {
                    is_retryable_status(status)
                } else {
                    status == StatusCode::TOO_MANY_REQUESTS
                };
                let retry_after = parse_retry_after(resp.headers());
                let body = resp.text().await.unwrap_or_default();

                if retryable && attempt < retry.max_retries {
                    // Honor server's `Retry-After` verbatim; cap only our own exponential backoff.
                    let delay = retry_after.unwrap_or_else(|| backoff.min(retry.max_backoff));
                    tracing::warn!(
                        converter,
                        status = status.as_u16(),
                        attempt = attempt + 1,
                        delay_ms = delay.as_millis(),
                        "retrying HTTP request"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                    backoff = (backoff * 2).min(retry.max_backoff);
                    continue;
                }

                return Err(Error::Http {
                    converter: converter.to_owned(),
                    status: Some(status.as_u16()),
                    message: truncate_error_body(&body),
                    retryable,
                });
            }
            Err(err) => {
                let retryable = if idempotent {
                    err.is_timeout() || err.is_connect()
                } else {
                    err.is_connect()
                };
                if retryable && attempt < retry.max_retries {
                    let delay = backoff.min(retry.max_backoff);
                    tracing::warn!(
                        converter,
                        error = %err,
                        attempt = attempt + 1,
                        delay_ms = delay.as_millis(),
                        "retrying HTTP transport error"
                    );
                    tokio::time::sleep(delay).await;
                    attempt += 1;
                    backoff = (backoff * 2).min(retry.max_backoff);
                    continue;
                }

                return Err(Error::Http {
                    converter: converter.to_owned(),
                    status: err.status().map(|s| s.as_u16()),
                    message: err.to_string(),
                    retryable,
                });
            }
        }
    }
}

/// Polling policy for async remote conversion jobs.
///
/// The default overall timeout is 300 seconds; for long documents on slower async APIs
/// (such as LlamaParse or DataLab), increase [`PollConfig::timeout`] via `.with_poll(...)`.
#[derive(Debug, Clone)]
pub struct PollConfig {
    pub initial_interval: Duration,
    pub max_interval: Duration,
    pub timeout: Duration,
}

impl Default for PollConfig {
    fn default() -> Self {
        Self {
            initial_interval: Duration::from_millis(500),
            max_interval: Duration::from_secs(5),
            timeout: Duration::from_secs(300),
        }
    }
}

/// Outcome of one polling check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollStatus<T> {
    Ready(T),
    Pending,
}

/// Repeatedly call `check` until it returns [`PollStatus::Ready`] or `config.timeout` elapses.
pub async fn poll_until<T, F, Fut>(converter: &str, config: &PollConfig, mut check: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<PollStatus<T>>>,
{
    let start = Instant::now();
    let mut interval = config.initial_interval;

    loop {
        match check().await? {
            PollStatus::Ready(value) => return Ok(value),
            PollStatus::Pending => {
                let elapsed = start.elapsed();
                if elapsed >= config.timeout {
                    return Err(Error::Timeout {
                        converter: converter.to_owned(),
                        after: config.timeout,
                    });
                }
                let remaining = config.timeout.saturating_sub(elapsed);
                tokio::time::sleep(interval.min(remaining)).await;
                interval = interval.mul_f32(1.5).min(config.max_interval);
            }
        }
    }
}

/// Decode a `data:<mime>;base64,<payload>` URI into `(mime_type, raw_bytes)`.
#[must_use]
pub fn decode_data_uri(uri: &str) -> Option<(String, Bytes)> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let mime = meta.strip_suffix(";base64")?.trim();
    if mime.is_empty() {
        return None;
    }
    let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = BASE64.decode(cleaned.as_bytes()).ok()?;
    Some((mime.to_owned(), Bytes::from(decoded)))
}

fn is_retryable_status(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::REQUEST_TIMEOUT
        || status.is_server_error()
}

/// Parse `Retry-After` in either delta-seconds (`"60"`) or IMF-fixdate/RFC 2822 HTTP-date form.
fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let dt = chrono::DateTime::parse_from_rfc2822(raw).ok()?;
    let target: SystemTime = dt.into();
    let now = SystemTime::now();
    Some(target.duration_since(now).unwrap_or(Duration::ZERO))
}

fn truncate_error_body(body: &str) -> String {
    const MAX_LEN: usize = 512;
    let trimmed = body.trim();
    if trimmed.len() <= MAX_LEN {
        trimmed.to_owned()
    } else {
        let end = trimmed.floor_char_boundary(MAX_LEN);
        format!("{}...", &trimmed[..end])
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn send_with_retry_retries_429_and_503_then_succeeds() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "0")
                    .set_body_string("rate limited"),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&server)
            .await;

        let client = default_client();
        let url = format!("{}/flaky", server.uri());
        let retry = RetryConfig {
            max_retries: 3,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
        };

        let resp = send_with_retry("test", &retry, || client.get(&url))
            .await
            .unwrap();
        assert_eq!(resp.text().await.unwrap(), "ok");
    }

    #[tokio::test]
    async fn send_post_with_retry_does_not_retry_5xx_but_retries_429() {
        let server = MockServer::start().await;

        // 500 on POST must NOT be retried (expect exactly 1 hit)
        Mock::given(method("POST"))
            .and(path("/submit-500"))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .expect(1)
            .mount(&server)
            .await;

        let client = default_client();
        let url_500 = format!("{}/submit-500", server.uri());
        let retry = RetryConfig {
            max_retries: 3,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
        };
        let err = send_post_with_retry("test", &retry, || client.post(&url_500))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            Error::Http {
                status: Some(500),
                retryable: false,
                ..
            }
        ));

        // 429 on POST IS retried
        Mock::given(method("POST"))
            .and(path("/submit-429"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/submit-429"))
            .respond_with(ResponseTemplate::new(200).set_body_string("accepted"))
            .expect(1)
            .mount(&server)
            .await;

        let url_429 = format!("{}/submit-429", server.uri());
        let resp = send_post_with_retry("test", &retry, || client.post(&url_429))
            .await
            .unwrap();
        assert_eq!(resp.text().await.unwrap(), "accepted");
    }

    #[tokio::test]
    async fn send_with_retry_does_not_retry_400() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/bad"))
            .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
            .expect(1)
            .mount(&server)
            .await;

        let client = default_client();
        let url = format!("{}/bad", server.uri());
        let retry = RetryConfig {
            max_retries: 3,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(20),
        };

        let err = send_with_retry("test", &retry, || client.get(&url))
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            Error::Http {
                status: Some(400),
                retryable: false,
                ..
            }
        ));
    }

    #[test]
    fn parse_retry_after_handles_seconds_and_http_date() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "60".parse().unwrap());
        assert_eq!(parse_retry_after(&headers), Some(Duration::from_secs(60)));

        // Past HTTP-date resolves to 0s without failing
        headers.insert(
            reqwest::header::RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(parse_retry_after(&headers), Some(Duration::ZERO));
    }

    #[tokio::test]
    async fn poll_until_succeeds_and_times_out() {
        let counter = Arc::new(AtomicUsize::new(0));
        let c = counter.clone();
        let cfg = PollConfig {
            initial_interval: Duration::from_millis(5),
            max_interval: Duration::from_millis(10),
            timeout: Duration::from_millis(200),
        };

        let val = poll_until("test", &cfg, move || {
            let n = c.fetch_add(1, Ordering::SeqCst);
            async move {
                if n >= 2 {
                    Ok(PollStatus::Ready("done"))
                } else {
                    Ok(PollStatus::Pending)
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(val, "done");

        let short_cfg = PollConfig {
            initial_interval: Duration::from_millis(10),
            max_interval: Duration::from_millis(10),
            timeout: Duration::from_millis(25),
        };
        let err: Error =
            poll_until::<(), _, _>("test", &short_cfg, || async { Ok(PollStatus::Pending) })
                .await
                .unwrap_err();
        assert!(matches!(err, Error::Timeout { .. }));
    }

    #[test]
    fn decode_data_uri_parses_base64() {
        let (mime, data) = decode_data_uri("data:image/png;base64,aGVsbG8=").unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(data, Bytes::from_static(b"hello"));
        assert!(decode_data_uri("https://example.com/a.png").is_none());
    }
}
