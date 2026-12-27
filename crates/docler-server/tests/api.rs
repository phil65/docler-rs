use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use docler_server::{ApiSettings, ConverterAllowList, create_app};
use secrecy::SecretString;
use serde_json::Value;
use tower::ServiceExt as _;

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

type MultipartField<'a> = (&'a str, Option<(&'a str, &'a str)>, &'a [u8]);

fn build_multipart(boundary: &str, fields: &[MultipartField<'_>]) -> Vec<u8> {
    let mut body = Vec::new();
    for &(name, file_meta, data) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        if let Some((filename, content_type)) = file_meta {
            body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n\
                     Content-Type: {content_type}\r\n\r\n"
                )
                .as_bytes(),
            );
        } else {
            body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            );
        }
        body.extend_from_slice(data);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 10 * 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn health_and_ready_are_open_even_with_token() {
    let app = create_app(ApiSettings {
        token: Some(SecretString::from("top-secret".to_owned())),
        ..ApiSettings::default()
    });

    let resp = app
        .clone()
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["status"], "ok");

    let resp = app
        .clone()
        .oneshot(Request::get("/ready").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await["status"], "ready");

    // Protected route without token -> 401
    let resp = app
        .clone()
        .oneshot(Request::get("/v1/converters").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        resp.headers().get(header::WWW_AUTHENTICATE).unwrap(),
        "Bearer"
    );

    // Protected route with valid token -> 200
    let resp = app
        .oneshot(
            Request::get("/v1/converters")
                .header(header::AUTHORIZATION, "Bearer top-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    assert!(json["converters"].as_array().unwrap().len() >= 9);
}

#[tokio::test]
async fn convert_pdf_with_page_selection_and_reject_server_only_fields() {
    let app = create_app(ApiSettings::default());
    let pdf_bytes = fixture("pdf_sample_page_nums.pdf");
    let boundary = "docler-test-boundary";

    // 1. Valid conversion with pages=2-3
    let body = build_multipart(
        boundary,
        &[
            ("file", Some(("sample.pdf", "application/pdf")), &pdf_bytes),
            ("converter", None, br#"{"type":"unpdf"}"#),
            ("pages", None, b"2-3"),
        ],
    );
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/convert")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    let pages = json["document"]["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0]["number"], 2);
    assert_eq!(pages[1]["number"], 3);
    assert!(
        json["document"]["markdown"]
            .as_str()
            .unwrap()
            .contains(r#"<!-- docler:page_break {"next_page":2} -->"#)
    );

    // 2. Client attempting to set `base_url` -> 400
    let bad_body = build_multipart(
        boundary,
        &[
            ("file", Some(("sample.pdf", "application/pdf")), &pdf_bytes),
            (
                "converter",
                None,
                br#"{"type":"mistral","base_url":"https://evil.example"}"#,
            ),
        ],
    );
    let bad_req = Request::builder()
        .method(Method::POST)
        .uri("/v1/convert")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(bad_body))
        .unwrap();
    let resp = app.clone().oneshot(bad_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(resp).await["detail"]
            .as_str()
            .unwrap()
            .contains("base_url")
    );
}

#[tokio::test]
async fn pdf_metadata_and_upload_limit_work() {
    let app = create_app(ApiSettings::default());
    let mixed_bytes = fixture("sample_mixed_scanned.pdf");
    let boundary = "docler-meta-boundary";

    let body = build_multipart(
        boundary,
        &[("file", Some(("mixed.pdf", "application/pdf")), &mixed_bytes)],
    );
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/pdf/metadata")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    assert_eq!(json["page_count"], 2);
    assert_eq!(json["pages"][0]["needs_ocr"], false);
    assert_eq!(json["pages"][1]["needs_ocr"], true);

    // Oversized upload -> 413
    let tiny_app = create_app(ApiSettings {
        max_upload_bytes: 128,
        ..ApiSettings::default()
    });
    let big_body = build_multipart(
        boundary,
        &[("file", Some(("mixed.pdf", "application/pdf")), &mixed_bytes)],
    );
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/pdf/metadata")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(big_body))
        .unwrap();
    let resp = tiny_app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn schema_endpoint_returns_converter_config_schema() {
    let app = create_app(ApiSettings::default());
    let resp = app
        .oneshot(Request::get("/v1/schema").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    assert_eq!(json["title"], "ConverterConfig");
}

fn convert_request(boundary: &str, converter: &[u8], pdf_bytes: &[u8]) -> Request<Body> {
    let body = build_multipart(
        boundary,
        &[
            ("file", Some(("sample.pdf", "application/pdf")), pdf_bytes),
            ("converter", None, converter),
        ],
    );
    Request::builder()
        .method(Method::POST)
        .uri("/v1/convert")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap()
}

#[tokio::test]
async fn remote_converters_are_blocked_unless_allowed() {
    let pdf_bytes = fixture("pdf_sample.pdf");
    let boundary = "docler-allow-boundary";
    let app = create_app(ApiSettings::default());

    // Remote converter, directly and nested in hybrid / router: 403 before any key is read.
    for converter in [
        br#"{"type":"mistral"}"#.as_slice(),
        br#"{"type":"hybrid","text":{"type":"unpdf"},"ocr":{"type":"mistral"}}"#,
        br#"{"type":"router","routes":[{"pattern":"*","converter":{"type":"llamaparse"}}]}"#,
    ] {
        let resp = app
            .clone()
            .oneshot(convert_request(boundary, converter, &pdf_bytes))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let json = body_json(resp).await;
        assert!(
            json["detail"].as_str().unwrap().contains("not enabled"),
            "{json}"
        );
    }

    // Local converters stay available by default.
    let resp = app
        .clone()
        .oneshot(convert_request(
            boundary,
            br#"{"type":"unpdf"}"#,
            &pdf_bytes,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // An allow-list without unpdf blocks it too.
    let only_oxide = create_app(ApiSettings {
        converters: ConverterAllowList::parse("pdf_oxide"),
        ..ApiSettings::default()
    });
    let resp = only_oxide
        .oneshot(convert_request(
            boundary,
            br#"{"type":"unpdf"}"#,
            &pdf_bytes,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn converters_endpoint_reports_allowed_flag() {
    let app = create_app(ApiSettings::default());
    let resp = app
        .oneshot(Request::get("/v1/converters").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let json = body_json(resp).await;
    let allowed = |name: &str| {
        json["converters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("{name} missing"))["allowed"]
            .as_bool()
            .unwrap()
    };
    assert!(allowed("unpdf"));
    assert!(!allowed("mistral"));
}

#[tokio::test]
async fn conversion_timeout_returns_504() {
    let app = create_app(ApiSettings {
        request_timeout: std::time::Duration::ZERO,
        ..ApiSettings::default()
    });
    let resp = app
        .oneshot(convert_request(
            "docler-timeout-boundary",
            br#"{"type":"unpdf"}"#,
            &fixture("pdf_sample.pdf"),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::GATEWAY_TIMEOUT);
}

#[tokio::test]
async fn wrong_pdf_password_is_422_not_401() {
    let app = create_app(ApiSettings::default());
    let resp = app
        .oneshot(convert_request(
            "docler-password-boundary",
            br#"{"type":"unpdf"}"#,
            &fixture("sample_encrypted.pdf"),
        ))
        .await
        .unwrap();
    // 401 is reserved for a missing or wrong API token.
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn convert_preserves_mime_charset_parameter_for_known_extensions() {
    let app = create_app(ApiSettings::default());
    let boundary = "docler-charset-boundary";

    // 1. Non-UTF-8 .txt with Content-Type: text/plain; charset=windows-1252
    let body = build_multipart(
        boundary,
        &[
            (
                "file",
                Some(("notes.txt", "text/plain; charset=windows-1252")),
                b"Gr\xFC\xDFe",
            ),
            ("converter", None, br#"{"type":"text"}"#),
        ],
    );
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/convert")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    assert_eq!(json["document"]["markdown"], "Grüße");

    // 2. HTML where HTTP Content-Type charset takes precedence over <meta charset>
    let html_bytes = b"<!doctype html><meta charset=\"utf-8\"><p>Gr\xFC\xDFe</p>";
    let body = build_multipart(
        boundary,
        &[
            (
                "file",
                Some(("page.html", "text/html; charset=windows-1252")),
                html_bytes,
            ),
            ("converter", None, br#"{"type":"html"}"#),
        ],
    );
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/convert")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let json = body_json(resp).await;
    assert_eq!(json["document"]["markdown"], "Grüße");
}
