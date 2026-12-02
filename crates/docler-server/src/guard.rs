use std::sync::Arc;

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use secrecy::ExposeSecret as _;
use serde_json::json;
use subtle::ConstantTimeEq as _;

use crate::settings::ApiSettings;

const OPEN_PATHS: &[&str] = &["/health", "/ready"];

/// Bearer-token authentication middleware.
///
/// Runs before request bodies are parsed so unauthenticated uploads are rejected immediately.
/// `/health` and `/ready` are always open.
pub async fn auth_guard(
    State(settings): State<Arc<ApiSettings>>,
    req: Request,
    next: Next,
) -> Response {
    if OPEN_PATHS.contains(&req.uri().path()) {
        return next.run(req).await;
    }

    let Some(expected) = settings.token.as_ref() else {
        return next.run(req).await;
    };

    let authorized = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| {
            let (scheme, token) = raw.split_once(' ')?;
            if !scheme.eq_ignore_ascii_case("bearer") {
                return None;
            }
            Some(token.trim())
        })
        .is_some_and(|sent| {
            let expected_bytes = expected.expose_secret().as_bytes();
            let sent_bytes = sent.as_bytes();
            expected_bytes.len() == sent_bytes.len() && bool::from(expected_bytes.ct_eq(sent_bytes))
        });

    if !authorized {
        let mut resp = (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "detail": "Missing or invalid bearer token" })),
        )
            .into_response();
        resp.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return resp;
    }

    next.run(req).await
}
