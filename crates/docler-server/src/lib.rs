//! Axum HTTP API server for `docler`.

pub mod guard;
pub mod limits;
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

pub use settings::{ApiSettings, ConverterAllowList, check_bind, is_loopback};

/// Build the configured Axum [`Router`] for the Docler HTTP API.
pub fn create_app(settings: ApiSettings) -> Router {
    let max_bytes = settings.max_upload_bytes;
    let cors_origins = settings.cors_origins.clone();
    let limits = Arc::new(limits::Limits::new(
        settings.max_concurrent,
        settings.request_timeout,
    ));
    let shared_settings = Arc::new(settings);

    let conversions = Router::new()
        .route("/convert", post(routes::convert_handler))
        .route("/pdf/metadata", post(routes::pdf_metadata_handler))
        .route_layer(middleware::from_fn_with_state(
            limits,
            limits::limit_conversions,
        ));

    let v1 = Router::new()
        .route("/converters", get(routes::list_converters))
        .route("/schema", get(routes::schema))
        .merge(conversions);

    let mut app = Router::new()
        .route("/health", get(routes::health))
        .route("/ready", get(routes::ready))
        .nest("/v1", v1)
        .with_state(shared_settings.clone())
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
/// Stops on Ctrl-C or SIGTERM (`docker stop`) after in-flight requests finish.
pub async fn serve(host: &str, port: u16, settings: ApiSettings) -> Result<(), String> {
    check_bind(host, &settings)?;
    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;
    tracing::info!(
        %addr,
        converters = %settings.converters,
        max_concurrent = settings.max_concurrent,
        timeout_s = settings.request_timeout.as_secs(),
        "Docler API listening"
    );
    let app = create_app(settings);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| format!("server error: {e}"))
}

/// Resolves on Ctrl-C or SIGTERM. As PID 1 in a container the process gets no default SIGTERM
/// handling, so without this `docker stop` would wait for its timeout and then kill the server.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(error = %err, "cannot listen for Ctrl-C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sigterm) => {
                sigterm.recv().await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received, finishing in-flight requests");
}
