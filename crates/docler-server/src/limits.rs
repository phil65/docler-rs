use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use tokio::sync::Semaphore;

/// Shared limits for the conversion routes.
#[derive(Debug)]
pub struct Limits {
    /// One permit per conversion allowed to run at once.
    pub slots: Arc<Semaphore>,
    /// Overall time per request: waiting for a slot, reading the upload and converting.
    pub timeout: Duration,
}

impl Limits {
    #[must_use]
    pub fn new(max_concurrent: usize, timeout: Duration) -> Self {
        Self {
            slots: Arc::new(Semaphore::new(max_concurrent.max(1))),
            timeout,
        }
    }
}

/// Middleware for the conversion routes: waits for a free slot, then runs the request, all
/// within `timeout` (`504` afterwards).
///
/// The upload is read inside the handler, so a slow upload also counts against the timeout,
/// and at most `max_concurrent` uploads are held in memory at once.
pub async fn limit_conversions(
    State(limits): State<Arc<Limits>>,
    req: Request,
    next: Next,
) -> Response {
    let slots = limits.slots.clone();
    let work = async move {
        let Ok(_permit) = slots.acquire_owned().await else {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "detail": "server is shutting down" })),
            )
                .into_response();
        };
        next.run(req).await
    };

    match tokio::time::timeout(limits.timeout, work).await {
        Ok(resp) => resp,
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({
                "detail": format!(
                    "conversion did not finish within {} s",
                    limits.timeout.as_secs()
                )
            })),
        )
            .into_response(),
    }
}
