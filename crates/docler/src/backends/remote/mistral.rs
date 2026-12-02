use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use pulldown_cmark::{Event, Parser, Tag};
use reqwest::{Client, multipart};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};

use crate::backends::remote::http::{self, RetryConfig};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, detect_mime_type,
    strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::create_image_reference;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "mistral";
const DEFAULT_BASE_URL: &str = "https://api.mistral.ai";
const DEFAULT_MODEL: &str = "mistral-ocr-latest";
const API_KEY_ENV: &str = "MISTRAL_API_KEY";
const PDF_MIME: &str = "application/pdf";
const PRICE_PER_PAGE_USD: f64 = 0.001;

const SUPPORTED_MIMES: &[&str] = &[
    PDF_MIME,
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/avif",
];

/// Remote OCR converter backed by Mistral's OCR API (`/v1/ocr`).
#[derive(Debug, Clone)]
pub struct Mistral {
    api_key: SecretString,
    base_url: String,
    model: String,
    image_min_size: Option<u32>,
    client: Client,
    retry: RetryConfig,
}

impl Mistral {
    /// Construct a [`Mistral`] converter reading `MISTRAL_API_KEY` from the environment.
    pub fn from_env() -> Result<Self> {
        let api_key = http::resolve_env_secret(None, API_KEY_ENV)?;
        Ok(Self::new(api_key))
    }

    /// Construct a [`Mistral`] converter with an explicit API key.
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            model: DEFAULT_MODEL.to_owned(),
            image_min_size: None,
            client: http::default_client(),
            retry: RetryConfig::default(),
        }
    }

    /// Override the Mistral API base URL (defaults to `"https://api.mistral.ai"`).
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_owned();
        self
    }

    /// Override the OCR model name (defaults to `"mistral-ocr-latest"`).
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Set the minimum image size (in pixels) for image extraction.
    #[must_use]
    pub fn with_image_min_size(mut self, image_min_size: impl Into<Option<u32>>) -> Self {
        self.image_min_size = image_min_size.into();
        self
    }

    /// Override the underlying [`reqwest::Client`].
    #[must_use]
    pub fn with_client(mut self, client: Client) -> Self {
        self.client = client;
        self
    }

    /// Override the HTTP retry policy.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryConfig) -> Self {
        self.retry = retry;
        self
    }

    async fn convert_pdf(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let filename = src
            .name
            .as_deref()
            .and_then(|n| Path::new(n).file_name())
            .and_then(|f| f.to_str())
            .filter(|f| !f.is_empty())
            .unwrap_or("document.pdf");

        let file_id = self.upload_file(&src.data, filename).await?;
        let mut guard = UploadedFileGuard {
            client: self.client.clone(),
            url: format!("{}/v1/files/{file_id}", self.base_url),
            api_key: self.api_key.clone(),
            retry: self.retry.clone(),
            file_id: file_id.clone(),
            armed: true,
        };

        let ocr_result = self.process_uploaded_pdf(&file_id, req).await;

        // Disarm the Drop guard and await the deletion on the normal path.
        guard.delete_now().await;

        let mut ocr = ocr_result?;
        ocr.pages.sort_by_key(|p| p.index);

        let mut pages = Vec::with_capacity(ocr.pages.len());
        let mut images = Vec::new();
        let mut next_img_idx: usize = 0;

        for page in ocr.pages {
            let page_number = page.index.checked_add(1).ok_or_else(|| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: "Mistral page index overflow".to_owned(),
            })?;
            let markdown = extract_page_images(
                &page.markdown,
                page.images,
                page_number,
                &mut images,
                &mut next_img_idx,
            )?;
            pages.push(RawPage::new(page_number, markdown));
        }

        Ok(RawDocument {
            pages,
            images,
            ..RawDocument::default()
        })
    }

    async fn convert_image(&self, src: &Source, mime: &str, req: &Request) -> Result<RawDocument> {
        let image_url = format!("data:{mime};base64,{}", BASE64.encode(&src.data));
        let payload = OcrRequest {
            model: &self.model,
            document: OcrDocument::ImageUrl {
                image_url: &image_url,
            },
            include_image_base64: req.images,
            image_min_size: self.image_min_size,
            pages: None,
        };

        let mut ocr = self.run_ocr(&payload).await?;
        ocr.pages.sort_by_key(|p| p.index);

        let mut parts = Vec::with_capacity(ocr.pages.len());
        let mut images = Vec::new();
        let mut next_img_idx: usize = 0;

        for page in ocr.pages {
            let markdown = extract_page_images(
                &page.markdown,
                page.images,
                1,
                &mut images,
                &mut next_img_idx,
            )?;
            parts.push(markdown);
        }

        Ok(RawDocument {
            pages: vec![RawPage::new(1, parts.join("\n\n"))],
            images,
            page_count: Some(1),
            ..RawDocument::default()
        })
    }

    async fn upload_file(&self, data: &Bytes, filename: &str) -> Result<String> {
        let url = format!("{}/v1/files", self.base_url);
        let resp = http::send_post_with_retry(CONVERTER_NAME, &self.retry, || {
            let file_part = multipart::Part::bytes(data.to_vec())
                .file_name(filename.to_owned())
                .mime_str(PDF_MIME)
                .expect("application/pdf is a valid MIME type");
            let form = multipart::Form::new()
                .text("purpose", "ocr")
                .part("file", file_part);
            self.client
                .post(&url)
                .bearer_auth(self.api_key.expose_secret())
                .multipart(form)
        })
        .await?;

        let uploaded: FileUploadResponse = resp.json().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to parse file upload response: {e}"),
        })?;
        Ok(uploaded.id)
    }

    async fn process_uploaded_pdf(&self, file_id: &str, req: &Request) -> Result<OcrResponse> {
        let signed_url = self.get_signed_url(file_id).await?;
        let pages = req
            .resolved_pages()
            .map(|ps| ps.iter().map(|p| p.saturating_sub(1)).collect());

        let payload = OcrRequest {
            model: &self.model,
            document: OcrDocument::DocumentUrl {
                document_url: &signed_url,
            },
            include_image_base64: req.images,
            image_min_size: self.image_min_size,
            pages,
        };
        self.run_ocr(&payload).await
    }

    async fn get_signed_url(&self, file_id: &str) -> Result<String> {
        let url = format!("{}/v1/files/{file_id}/url", self.base_url);
        let resp = http::send_with_retry(CONVERTER_NAME, &self.retry, || {
            self.client
                .get(&url)
                .bearer_auth(self.api_key.expose_secret())
                .query(&[("expiry", "60")])
        })
        .await?;

        let signed: SignedUrlResponse = resp.json().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to parse signed URL response: {e}"),
        })?;
        Ok(signed.url)
    }

    async fn run_ocr(&self, payload: &OcrRequest<'_>) -> Result<OcrResponse> {
        let url = format!("{}/v1/ocr", self.base_url);
        let resp = http::send_post_with_retry(CONVERTER_NAME, &self.retry, || {
            self.client
                .post(&url)
                .bearer_auth(self.api_key.expose_secret())
                .json(payload)
        })
        .await?;

        resp.json().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to parse OCR response: {e}"),
        })
    }
}

/// RAII cleanup guard ensuring an uploaded Mistral file is deleted even if the conversion future
/// is cancelled or dropped mid-flight (e.g. `tokio::time::timeout` or dropped stream).
struct UploadedFileGuard {
    client: Client,
    url: String,
    api_key: SecretString,
    retry: RetryConfig,
    file_id: String,
    armed: bool,
}

impl UploadedFileGuard {
    async fn delete_now(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        delete_uploaded_file(
            &self.client,
            &self.url,
            &self.api_key,
            &self.retry,
            &self.file_id,
        )
        .await;
    }
}

impl Drop for UploadedFileGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let client = self.client.clone();
        let url = self.url.clone();
        let api_key = self.api_key.clone();
        let retry = self.retry.clone();
        let file_id = self.file_id.clone();
        handle.spawn(async move {
            delete_uploaded_file(&client, &url, &api_key, &retry, &file_id).await;
        });
    }
}

async fn delete_uploaded_file(
    client: &Client,
    url: &str,
    api_key: &SecretString,
    retry: &RetryConfig,
    file_id: &str,
) {
    if let Err(err) = http::send_with_retry(CONVERTER_NAME, retry, || {
        client.delete(url).bearer_auth(api_key.expose_secret())
    })
    .await
    {
        tracing::warn!(
            converter = CONVERTER_NAME,
            file_id = %file_id,
            error = %err,
            "failed to delete uploaded Mistral file"
        );
    }
}

#[async_trait]
impl Converter for Mistral {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.iter().copied().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let mime = strip_mime_params(mime_type).to_ascii_lowercase();
        match mime.as_str() {
            PDF_MIME => Some(Capabilities {
                unit: PageUnit::PdfPage,
                page_selection: Selection::Native,
                numbering: Numbering::Source,
                password: false,
                images: true,
                remote: true,
                price_per_page_usd: Some(PRICE_PER_PAGE_USD),
            }),
            "image/png" | "image/jpeg" | "image/webp" | "image/avif" => Some(Capabilities {
                unit: PageUnit::Whole,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images: true,
                remote: true,
                price_per_page_usd: Some(PRICE_PER_PAGE_USD),
            }),
            _ => None,
        }
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let mime = strip_mime_params(&src.mime_type).to_ascii_lowercase();
        if mime == PDF_MIME {
            self.convert_pdf(src, req).await
        } else if mime.starts_with("image/") {
            self.convert_image(src, &mime, req).await
        } else {
            Err(Error::Unsupported {
                mime_type: src.mime_type.clone(),
                converter: CONVERTER_NAME.to_owned(),
            })
        }
    }
}

#[derive(Serialize)]
struct OcrRequest<'a> {
    model: &'a str,
    document: OcrDocument<'a>,
    include_image_base64: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    image_min_size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pages: Option<Vec<u32>>,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum OcrDocument<'a> {
    DocumentUrl { document_url: &'a str },
    ImageUrl { image_url: &'a str },
}

#[derive(Deserialize)]
struct FileUploadResponse {
    id: String,
}

#[derive(Deserialize)]
struct SignedUrlResponse {
    url: String,
}

#[derive(Deserialize)]
struct OcrResponse {
    #[serde(default)]
    pages: Vec<OcrPage>,
}

#[derive(Deserialize)]
struct OcrPage {
    index: u32,
    markdown: String,
    #[serde(default)]
    images: Vec<OcrImage>,
}

#[derive(Deserialize)]
struct OcrImage {
    id: String,
    #[serde(default)]
    image_base64: Option<String>,
}

/// Decode all images on one page, normalize their IDs to `img-{n}`, and rewrite Markdown
/// references so they match `img.filename()` (or drop refs whose bytes were omitted).
fn extract_page_images(
    markdown: &str,
    ocr_images: Vec<OcrImage>,
    page_number: u32,
    out_images: &mut Vec<Image>,
    next_img_idx: &mut usize,
) -> Result<String> {
    if ocr_images.is_empty() {
        return Ok(markdown.to_owned());
    }

    let mut replacements: HashMap<String, Option<(String, String)>> =
        HashMap::with_capacity(ocr_images.len());

    for ocr_img in ocr_images {
        let Some(raw_b64) = ocr_img
            .image_base64
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            replacements.insert(ocr_img.id, None);
            continue;
        };

        let (mime_type, data) = decode_mistral_image(raw_b64, &ocr_img.id)?;
        let id = format!("img-{}", *next_img_idx);
        *next_img_idx += 1;

        let image = Image {
            id: id.clone(),
            page: Some(page_number),
            mime_type,
            data,
            description: None,
        };
        let filename = image.filename();
        replacements.insert(ocr_img.id, Some((id, filename)));
        out_images.push(image);
    }

    Ok(rewrite_markdown_images(markdown, &replacements))
}

fn decode_mistral_image(raw: &str, original_id: &str) -> Result<(String, Bytes)> {
    if raw.starts_with("data:") {
        let (mime, data) = http::decode_data_uri(raw).ok_or_else(|| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("invalid image data URI for `{original_id}`"),
        })?;
        return Ok((strip_mime_params(&mime).to_ascii_lowercase(), data));
    }

    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = BASE64
        .decode(cleaned.as_bytes())
        .map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("invalid base64 image data for `{original_id}`: {e}"),
        })?;

    let detected = detect_mime_type(&decoded, None);
    let mime = if detected.starts_with("image/") {
        detected
    } else if let Some(guess) = mime_guess::from_path(original_id).first()
        && guess.type_() == "image"
    {
        guess.essence_str().to_owned()
    } else {
        "image/jpeg".to_owned()
    };

    Ok((mime, Bytes::from(decoded)))
}

fn rewrite_markdown_images(
    markdown: &str,
    replacements: &HashMap<String, Option<(String, String)>>,
) -> String {
    if replacements.is_empty() {
        return markdown.to_owned();
    }

    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for (event, range) in Parser::new(markdown).into_offset_iter() {
        if let Event::Start(Tag::Image { dest_url, .. }) = event
            && let Some(target_replacement) = replacements.get(dest_url.as_ref())
        {
            match target_replacement {
                Some((new_id, new_filename)) => {
                    let snippet = &markdown[range.clone()];
                    let rewritten = if snippet == format!("![{dest_url}]({dest_url})") {
                        create_image_reference(new_id, new_filename)
                    } else if let Some(pos) = snippet.rfind("](") {
                        let (prefix, suffix) = snippet.split_at(pos + 2);
                        if let Some(rest) = suffix.strip_prefix(dest_url.as_ref()) {
                            format!("{prefix}{new_filename}{rest}")
                        } else if let Some(rest) = suffix.strip_prefix(&format!("<{dest_url}>")) {
                            format!("{prefix}{new_filename}{rest}")
                        } else {
                            continue;
                        }
                    } else {
                        continue;
                    };
                    edits.push((range, rewritten));
                }
                None => {
                    edits.push((range, String::new()));
                }
            }
        }
    }

    if edits.is_empty() {
        return markdown.to_owned();
    }

    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0;
    for (range, replacement) in edits {
        if range.start < cursor {
            continue;
        }
        out.push_str(&markdown[cursor..range.start]);
        out.push_str(&replacement);
        cursor = range.end;
    }
    out.push_str(&markdown[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::json;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::convert;

    fn fast_retry() -> RetryConfig {
        RetryConfig {
            max_retries: 0,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(5),
        }
    }

    fn pdf_fixture() -> Bytes {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/pdf_sample_page_nums.pdf");
        Bytes::from(
            std::fs::read(&p).unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display())),
        )
    }

    #[tokio::test]
    async fn pdf_happy_path_with_page_selection_and_image_rewrite() {
        let server = MockServer::start().await;

        let jpeg_bytes = b"\xFF\xD8\xFF\xE0fakejpeg";
        let jpeg_data_uri = format!("data:image/jpeg;base64,{}", BASE64.encode(jpeg_bytes));
        let png_bytes = b"\x89PNG\r\n\x1a\nfakepng";
        let png_raw_b64 = BASE64.encode(png_bytes);

        Mock::given(method("POST"))
            .and(path("/v1/files"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "file-123"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/files/file-123/url"))
            .and(query_param("expiry", "60"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "url": "https://signed.example/file-123"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/ocr"))
            .and(header("authorization", "Bearer test-key"))
            .and(body_json(json!({
                "model": "mistral-ocr-latest",
                "document": {
                    "type": "document_url",
                    "document_url": "https://signed.example/file-123"
                },
                "include_image_base64": true,
                "pages": [1, 2]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pages": [
                    {
                        "index": 1,
                        "markdown": "# Page 2\n\n![../unsafe/fig.jpeg](../unsafe/fig.jpeg)",
                        "images": [
                            {
                                "id": "../unsafe/fig.jpeg",
                                "image_base64": jpeg_data_uri
                            }
                        ]
                    },
                    {
                        "index": 2,
                        "markdown": "# Page 3\n\n![raw-img](raw-img)",
                        "images": [
                            {
                                "id": "raw-img",
                                "image_base64": png_raw_b64
                            }
                        ]
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/v1/files/file-123"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "deleted": true
            })))
            .expect(1)
            .mount(&server)
            .await;

        let converter = Mistral::new("test-key")
            .with_base_url(server.uri())
            .with_retry(fast_retry());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME).with_name("sample.pdf");
        let req = Request::pages("2-3").unwrap();
        let doc = convert(&converter, src, &req).await.unwrap();

        assert_eq!(doc.unit, PageUnit::PdfPage);
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].number, 2);
        assert_eq!(doc.pages[0].markdown, "# Page 2\n\n![img-0](img-0.jpg)");
        assert_eq!(doc.pages[1].number, 3);
        assert_eq!(doc.pages[1].markdown, "# Page 3\n\n![img-1](img-1.png)");

        assert_eq!(doc.images.len(), 2);
        assert_eq!(doc.images[0].id, "img-0");
        assert_eq!(doc.images[0].page, Some(2));
        assert_eq!(doc.images[0].mime_type, "image/jpeg");
        assert_eq!(doc.images[0].data, Bytes::from_static(jpeg_bytes));
        assert_eq!(doc.images[1].id, "img-1");
        assert_eq!(doc.images[1].page, Some(3));
        assert_eq!(doc.images[1].mime_type, "image/png");
        assert_eq!(doc.images[1].data, Bytes::from_static(png_bytes));
    }

    #[tokio::test]
    async fn pdf_ocr_error_still_deletes_uploaded_file() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/v1/files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "file-err"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/files/file-err/url"))
            .and(query_param("expiry", "60"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "url": "https://signed.example/file-err"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/ocr"))
            .respond_with(ResponseTemplate::new(500).set_body_string("upstream failure"))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/v1/files/file-err"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "deleted": true
            })))
            .expect(1)
            .mount(&server)
            .await;

        let converter = Mistral::new("test-key")
            .with_base_url(server.uri())
            .with_retry(fast_retry());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME);
        let err = convert(&converter, src, &Request::default())
            .await
            .unwrap_err();

        assert!(matches!(
            err,
            Error::Http {
                status: Some(500),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn image_ocr_sends_data_uri_without_file_upload() {
        let server = MockServer::start().await;

        let input_png = b"\x89PNG\r\n\x1a\ninput-image";
        let expected_data_uri = format!("data:image/png;base64,{}", BASE64.encode(input_png));
        let crop_png = b"\x89PNG\r\n\x1a\ncrop";
        let crop_data_uri = format!("data:image/png;base64,{}", BASE64.encode(crop_png));

        Mock::given(method("POST"))
            .and(path("/v1/files"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/ocr"))
            .and(header("authorization", "Bearer test-key"))
            .and(body_json(json!({
                "model": "mistral-ocr-latest",
                "document": {
                    "type": "image_url",
                    "image_url": expected_data_uri
                },
                "include_image_base64": true
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pages": [
                    {
                        "index": 0,
                        "markdown": "Extracted text\n\n![crop-0.png](crop-0.png)",
                        "images": [
                            {
                                "id": "crop-0.png",
                                "image_base64": crop_data_uri
                            }
                        ]
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let converter = Mistral::new("test-key")
            .with_base_url(server.uri())
            .with_retry(fast_retry());

        let src = Source::from_bytes(Bytes::from_static(input_png), "image/png");
        let doc = convert(&converter, src, &Request::default()).await.unwrap();

        assert_eq!(doc.unit, PageUnit::Whole);
        assert_eq!(doc.pages.len(), 1);
        assert_eq!(doc.pages[0].number, 1);
        assert_eq!(
            doc.pages[0].markdown,
            "Extracted text\n\n![img-0](img-0.png)"
        );
        assert_eq!(doc.images.len(), 1);
        assert_eq!(doc.images[0].id, "img-0");
        assert_eq!(doc.images[0].page, Some(1));
        assert_eq!(doc.images[0].mime_type, "image/png");
        assert_eq!(doc.images[0].data, Bytes::from_static(crop_png));
    }
}
