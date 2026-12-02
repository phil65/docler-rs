//! Axum HTTP API server for `docler`.

pub mod guard;
pub mod routes;
pub mod settings;

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, Method, header};
use axum::routing::{get, post};
use axum::{Router, middleware};
use tower_http::cors::CorsLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;

pub use settings::{ApiSettings, check_bind, is_loopback};

/// Build the configured Axum [`Router`] for the Docler HTTP API.
pub fn create_app(settings: ApiSettings) -> Router {
    let max_bytes = settings.max_upload_bytes;
    let cors_origins = settings.cors_origins.clone();
    let shared_settings = Arc::new(settings);

    let v1 = Router::new()
        .route("/convert", post(routes::convert_handler))
        .route("/pdf/metadata", post(routes::pdf_metadata_handler))
        .route("/converters", get(routes::list_converters))
        .route("/schema", get(routes::schema));

    let mut app = Router::new()
        .route("/health", get(routes::health))
        .route("/ready", get(routes::ready))
        .nest("/v1", v1)
        .layer(DefaultBodyLimit::disable())
        .layer(RequestBodyLimitLayer::new(max_bytes))
        .layer(middleware::from_fn_with_state(
            shared_settings,
            guard::auth_guard,
        ))
        .layer(TraceLayer::new_for_http());

    if !cors_origins.is_empty() {
        let origins: Vec<HeaderValue> = cors_origins
            .iter()
            .filter_map(|o| HeaderValue::from_str(o).ok())
            .collect();
        let cors = CorsLayer::new()
            .allow_origin(origins)
            .allow_methods([Method::GET, Method::POST])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]);
        app = app.layer(cors);
    }

    app
}

/// Bind and serve the Docler HTTP API on `host:port`.
///
/// Refuses to bind to a non-loopback address unless `DOCLER_API_TOKEN` is configured.
pub async fn serve(host: &str, port: u16, settings: ApiSettings) -> Result<(), String> {
    check_bind(host, &settings)?;
    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;
    tracing::info!(%addr, "Docler API listening");
    let app = create_app(settings);
    axum::serve(listener, app)
        .await
        .map_err(|e| format!("server error: {e}"))
}
