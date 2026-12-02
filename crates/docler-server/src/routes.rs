use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use docler::{
    AzureDocIntelligence, Converter, ConverterConfig, DataLab, DoclingServe, Document,
    DocumentMetadata, Error, LlamaParse, MarkerStyle, Mistral, OcrClassifier, Page, PageUnit,
    PdfOxide, RenderOptions, Request, Source, Undoc, Unpdf, Upstage, convert, detect_mime_type,
    pdf,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::settings::ApiSettings;

/// Fields that pick the upstream host where server-side API keys and uploaded files are sent.
/// Clients must never set these over HTTP.
const SERVER_ONLY_FIELDS: &[&str] = &["base_url", "endpoint"];

/// Standard JSON error response.
pub struct ApiError {
    status: StatusCode,
    detail: String,
}

impl ApiError {
    fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
        }
    }

    fn from_docler(err: Error) -> Self {
        let status = match &err {
            Error::Unsupported { .. }
            | Error::InvalidPageSelection { .. }
            | Error::MissingConfig(_)
            | Error::Pdf(_) => StatusCode::BAD_REQUEST,
            Error::WrongPassword => StatusCode::UNAUTHORIZED,
            Error::Timeout { .. } => StatusCode::GATEWAY_TIMEOUT,
            Error::Http {
                status: Some(429), ..
            } => StatusCode::TOO_MANY_REQUESTS,
            Error::Http { .. } | Error::Backend { .. } => StatusCode::BAD_GATEWAY,
            Error::Contract { .. } | Error::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self::new(status, err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "detail": self.detail }))).into_response()
    }
}

/// Image representation returned by `/v1/convert`.
#[derive(Debug, Serialize)]
pub struct ImageOut {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    pub mime_type: String,
    pub filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Base64 image data; `None` when `images=none`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// Converted document payload returned by `/v1/convert`.
#[derive(Debug, Serialize)]
pub struct DocumentOut {
    pub markdown: String,
    pub pages: Vec<Page>,
    pub unit: PageUnit,
    pub metadata: DocumentMetadata,
}

/// Response body of `POST /v1/convert`.
#[derive(Debug, Serialize)]
pub struct ConvertResponse {
    pub document: DocumentOut,
    pub images: Vec<ImageOut>,
}

/// Per-page OCR classification entry in `POST /v1/pdf/metadata`.
#[derive(Debug, Serialize)]
pub struct PageOcrStatus {
    pub page: u32,
    pub needs_ocr: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ocr_reason: Option<String>,
}

/// Response body of `POST /v1/pdf/metadata`.
#[derive(Debug, Serialize)]
pub struct PdfMetadataResponse {
    pub page_count: u32,
    pub file_size: usize,
    pub is_encrypted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub pages: Vec<PageOcrStatus>,
}

/// `GET /health`
pub async fn health() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

/// `GET /ready`
pub async fn ready() -> Json<Value> {
    Json(json!({ "status": "ready" }))
}

/// `GET /v1/schema`
pub async fn schema() -> Json<Value> {
    let value = serde_json::to_value(ConverterConfig::json_schema()).unwrap_or_else(|_| json!({}));
    Json(value)
}

/// `GET /v1/converters`
pub async fn list_converters(State(settings): State<Arc<ApiSettings>>) -> Json<Value> {
    let placeholder_key = "placeholder";
    let converters: Vec<Box<dyn Converter>> = vec![
        Box::new(Unpdf),
        Box::new(PdfOxide),
        Box::new(Undoc),
        Box::new(Mistral::new(placeholder_key)),
        Box::new(AzureDocIntelligence::new(
            "https://example.invalid",
            placeholder_key,
        )),
        Box::new(DoclingServe::default()),
        Box::new(DataLab::new(placeholder_key)),
        Box::new(Upstage::new(placeholder_key)),
        Box::new(LlamaParse::new(placeholder_key)),
    ];

    let entries: Vec<Value> = converters
        .iter()
        .map(|conv| {
            let mimes: Vec<String> = conv
                .mime_types()
                .into_iter()
                .map(|m| m.into_owned())
                .collect();
            let sample = mimes.first().and_then(|m| conv.capabilities(m));
            let name = conv.name();
            json!({
                "allowed": settings.converters.allows(&name),
                "name": name,
                "mime_types": mimes,
                "remote": sample.as_ref().is_some_and(|c| c.remote),
                "images": sample.as_ref().is_some_and(|c| c.images),
                "price_per_page_usd": sample.and_then(|c| c.price_per_page_usd),
            })
        })
        .collect();

    Json(json!({ "converters": entries }))
}

/// `POST /v1/convert`
pub async fn convert_handler(
    State(settings): State<Arc<ApiSettings>>,
    mut multipart: Multipart,
) -> Result<Json<ConvertResponse>, ApiError> {
    let mut file_bytes: Option<Bytes> = None;
    let mut file_name: Option<String> = None;
    let mut file_content_type: Option<String> = None;
    let mut converter_raw: Option<String> = None;
    let mut pages_raw: Option<String> = None;
    let mut pdf_password: Option<String> = None;
    let mut languages_raw: Option<String> = None;
    let mut images_mode = "inline".to_owned();
    let mut markers_mode = "docler".to_owned();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::new(e.status(), format!("invalid multipart data: {e}")))?
    {
        let Some(name) = field.name().map(ToOwned::to_owned) else {
            continue;
        };
        match name.as_str() {
            "file" => {
                file_name = field.file_name().map(ToOwned::to_owned);
                file_content_type = field.content_type().map(ToOwned::to_owned);
                let data = field.bytes().await.map_err(|e| {
                    ApiError::new(e.status(), format!("failed to read upload: {e}"))
                })?;
                file_bytes = Some(data);
            }
            "converter" => {
                converter_raw = Some(read_text_field(field).await?);
            }
            "pages" => {
                let s = read_text_field(field).await?;
                if !s.trim().is_empty() {
                    pages_raw = Some(s);
                }
            }
            "pdf_password" => {
                let s = read_text_field(field).await?;
                if !s.is_empty() {
                    pdf_password = Some(s);
                }
            }
            "languages" => {
                let s = read_text_field(field).await?;
                if !s.trim().is_empty() {
                    languages_raw = Some(s);
                }
            }
            "images" => {
                images_mode = read_text_field(field).await?.trim().to_ascii_lowercase();
            }
            "markers" => {
                markers_mode = read_text_field(field).await?.trim().to_ascii_lowercase();
            }
            _ => {}
        }
    }

    let data = file_bytes
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "missing required `file` field"))?;
    let converter_json = converter_raw.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "missing required `converter` field",
        )
    })?;

    let include_images = match images_mode.as_str() {
        "inline" => true,
        "none" => false,
        other => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("invalid `images` mode `{other}` (expected `inline` or `none`)"),
            ));
        }
    };

    let marker_style = match markers_mode.as_str() {
        "docler" => MarkerStyle::Docler,
        "comment" => MarkerStyle::Comment,
        "none" => MarkerStyle::None,
        other => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!(
                    "invalid `markers` mode `{other}` (expected `docler`, `comment`, or `none`)"
                ),
            ));
        }
    };

    let config = parse_client_config(&converter_json)?;
    let blocked: Vec<String> = config_types(&config)
        .into_iter()
        .filter(|t| !settings.converters.allows(t))
        .collect();
    if !blocked.is_empty() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            format!(
                "converter not enabled on this server: {} (enabled: {}; set DOCLER_API_CONVERTERS)",
                blocked.join(", "),
                settings.converters
            ),
        ));
    }
    let converter = config.build().map_err(ApiError::from_docler)?;

    let detected_mime = detect_mime_type(&data, file_name.as_deref().map(Path::new));
    let mime_type = if detected_mime == "application/octet-stream" {
        file_content_type.unwrap_or(detected_mime)
    } else {
        detected_mime
    };

    let mut src = Source::from_bytes(data, mime_type);
    if let Some(name) = file_name {
        src = src.with_name(name);
    }

    let mut req = match pages_raw {
        Some(spec) => Request::pages(&spec).map_err(ApiError::from_docler)?,
        None => Request::default(),
    };
    if let Some(pw) = pdf_password {
        req = req.with_password(pw);
    }
    if let Some(langs) = languages_raw {
        let parsed_langs: Vec<String> = if langs.trim_start().starts_with('[') {
            serde_json::from_str(&langs).map_err(|e| {
                ApiError::new(
                    StatusCode::BAD_REQUEST,
                    format!("invalid `languages` JSON: {e}"),
                )
            })?
        } else {
            langs
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        };
        req = req.with_languages(parsed_langs);
    }
    req = req.with_images(include_images);

    let doc = convert(converter.as_ref(), src, &req)
        .await
        .map_err(ApiError::from_docler)?;

    Ok(Json(build_convert_response(
        doc,
        include_images,
        marker_style,
    )))
}

/// `POST /v1/pdf/metadata`
pub async fn pdf_metadata_handler(
    mut multipart: Multipart,
) -> Result<Json<PdfMetadataResponse>, ApiError> {
    let mut file_bytes: Option<Bytes> = None;
    let mut pdf_password: Option<String> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::new(e.status(), format!("invalid multipart data: {e}")))?
    {
        let Some(name) = field.name().map(ToOwned::to_owned) else {
            continue;
        };
        match name.as_str() {
            "file" => {
                let data = field.bytes().await.map_err(|e| {
                    ApiError::new(e.status(), format!("failed to read upload: {e}"))
                })?;
                file_bytes = Some(data);
            }
            "pdf_password" => {
                let s = read_text_field(field).await?;
                if !s.is_empty() {
                    pdf_password = Some(s);
                }
            }
            _ => {}
        }
    }

    let data = file_bytes
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "missing required `file` field"))?;

    let pw = pdf_password.clone();
    let data_clone = data.clone();
    let (info, decrypted_bytes) = tokio::task::spawn_blocking(move || {
        let info = pdf::inspect_pdf(&data_clone, pw.as_deref())?;
        let decrypted = if info.is_encrypted {
            pdf::decrypt_pdf(&data_clone, pw.as_deref())?
        } else {
            data_clone
        };
        Ok::<_, Error>((info, decrypted))
    })
    .await
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(ApiError::from_docler)?;

    let classifications = OcrClassifier::new()
        .classify(decrypted_bytes, None)
        .await
        .map_err(ApiError::from_docler)?;

    let pages = classifications
        .into_iter()
        .map(|c| PageOcrStatus {
            page: c.page,
            needs_ocr: c.needs_ocr,
            ocr_reason: c.ocr_reason,
        })
        .collect();

    Ok(Json(PdfMetadataResponse {
        page_count: info.page_count,
        file_size: info.file_size,
        is_encrypted: info.is_encrypted,
        title: info.title,
        author: info.author,
        pages,
    }))
}

async fn read_text_field(field: axum::extract::multipart::Field<'_>) -> Result<String, ApiError> {
    field
        .text()
        .await
        .map_err(|e| ApiError::new(e.status(), format!("invalid form field: {e}")))
}

fn parse_client_config(raw: &str) -> Result<ConverterConfig, ApiError> {
    let value: Value = serde_json::from_str(raw).map_err(|e| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("invalid converter JSON: {e}"),
        )
    })?;

    let mut forbidden = Vec::new();
    find_server_only_fields(&value, "", &mut forbidden);
    if !forbidden.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!(
                "config fields can only be set on the server: {}",
                forbidden.join(", ")
            ),
        ));
    }

    serde_json::from_value(value).map_err(|e| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("invalid converter config: {e}"),
        )
    })
}

/// Every converter type in `config`, including those nested in `hybrid` and `router`.
///
/// Walks the re-serialized config: it holds only known fields, and `type` is the tag of each
/// (nested) `ConverterConfig`.
fn config_types(config: &ConverterConfig) -> Vec<String> {
    fn walk(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(tag)) = map.get("type") {
                    out.push(tag.clone());
                }
                for v in map.values() {
                    walk(v, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    match serde_json::to_value(config) {
        Ok(value) => walk(&value, &mut out),
        // Fail closed: an unknown type is never on an allow-list (only `*` lets it through).
        Err(_) => out.push("<unknown>".to_owned()),
    }
    out.sort();
    out.dedup();
    out
}

fn find_server_only_fields(value: &Value, prefix: &str, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let path = format!("{prefix}{k}");
                if SERVER_ONLY_FIELDS
                    .iter()
                    .any(|&f| k.eq_ignore_ascii_case(f))
                {
                    out.push(path.clone());
                }
                find_server_only_fields(v, &format!("{path}."), out);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                find_server_only_fields(item, &format!("{prefix}{i}."), out);
            }
        }
        _ => {}
    }
}

fn build_convert_response(
    doc: Document,
    include_images: bool,
    marker_style: MarkerStyle,
) -> ConvertResponse {
    let render_opts = RenderOptions {
        markers: marker_style,
        ..RenderOptions::default()
    };
    let markdown = doc.markdown(&render_opts);

    let images = doc
        .images
        .into_iter()
        .map(|img| {
            let filename = img.filename();
            let content = include_images.then(|| BASE64.encode(&img.data));
            ImageOut {
                id: img.id,
                page: img.page,
                mime_type: img.mime_type,
                filename,
                description: img.description,
                content,
            }
        })
        .collect();

    ConvertResponse {
        document: DocumentOut {
            markdown,
            pages: doc.pages,
            unit: doc.unit,
            metadata: doc.metadata,
        },
        images,
    }
}
