use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use reqwest::{Client, multipart};
use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;

use crate::backends::remote::http::{self, RetryConfig};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, detect_mime_type,
    strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::create_image_reference;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "upstage";
const DEFAULT_BASE_URL: &str = "https://api.upstage.ai";
const DEFAULT_MODEL: &str = "document-parse";
const DEFAULT_OCR: &str = "auto";
const API_KEY_ENV: &str = "UPSTAGE_API_KEY";
const PDF_MIME: &str = "application/pdf";
const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const PPTX_MIME: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const DOC_MIME: &str = "application/msword";
const PRICE_PER_PAGE_USD: f64 = 0.01;
const IMAGE_PLACEHOLDER: &str = "![image](/image/placeholder)";

const SUPPORTED_MIMES: &[&str] = &[
    PDF_MIME,
    "image/jpeg",
    "image/png",
    "image/bmp",
    "image/tiff",
    "image/heic",
    DOC_MIME,
    DOCX_MIME,
    PPTX_MIME,
    XLSX_MIME,
];

/// Remote document converter backed by Upstage's Document Digitization API
/// (`/v1/document-digitization`).
#[derive(Debug, Clone)]
pub struct Upstage {
    api_key: SecretString,
    base_url: String,
    model: String,
    ocr: String,
    chart_recognition: bool,
    client: Client,
    retry: RetryConfig,
}

impl Upstage {
    /// Construct an [`Upstage`] converter reading `UPSTAGE_API_KEY` from the environment.
    pub fn from_env() -> Result<Self> {
        let api_key = http::resolve_env_secret(None, API_KEY_ENV)?;
        Ok(Self::new(api_key))
    }

    /// Construct an [`Upstage`] converter with an explicit API key.
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            model: DEFAULT_MODEL.to_owned(),
            ocr: DEFAULT_OCR.to_owned(),
            chart_recognition: true,
            client: http::default_client(),
            retry: RetryConfig::default(),
        }
    }

    /// Override the Upstage API base URL (defaults to `"https://api.upstage.ai"`).
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_owned();
        self
    }

    /// Override the model name (defaults to `"document-parse"`).
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Override the OCR mode (e.g. `"auto"` or `"force"`, defaults to `"auto"`).
    #[must_use]
    pub fn with_ocr(mut self, ocr: impl Into<String>) -> Self {
        self.ocr = ocr.into();
        self
    }

    /// Enable or disable chart recognition (defaults to `true`).
    #[must_use]
    pub fn with_chart_recognition(mut self, chart_recognition: bool) -> Self {
        self.chart_recognition = chart_recognition;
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
}

#[async_trait]
impl Converter for Upstage {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.iter().copied().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let mime = strip_mime_params(mime_type).to_ascii_lowercase();
        let unit = match mime.as_str() {
            PDF_MIME => PageUnit::PdfPage,
            "image/jpeg" | "image/png" | "image/bmp" | "image/tiff" | "image/heic" => {
                PageUnit::Whole
            }
            DOC_MIME | DOCX_MIME => PageUnit::ExplicitBreak,
            PPTX_MIME => PageUnit::Slide,
            XLSX_MIME => PageUnit::Sheet,
            _ => return None,
        };

        Some(Capabilities {
            unit,
            page_selection: Selection::None,
            numbering: Numbering::Source,
            password: false,
            images: true,
            remote: true,
            price_per_page_usd: Some(PRICE_PER_PAGE_USD),
        })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let mime = strip_mime_params(&src.mime_type).to_ascii_lowercase();
        if self.capabilities(&mime).is_none() {
            return Err(Error::Unsupported {
                mime_type: src.mime_type.clone(),
                converter: CONVERTER_NAME.to_owned(),
            });
        }

        let filename = src
            .name
            .as_deref()
            .and_then(|n| Path::new(n).file_name())
            .and_then(|f| f.to_str())
            .filter(|f| !f.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| default_filename(&mime).to_owned());

        let url = format!("{}/v1/document-digitization", self.base_url);
        let chart_recognition = if self.chart_recognition {
            "true"
        } else {
            "false"
        };

        let resp = http::send_post_with_retry(CONVERTER_NAME, &self.retry, || {
            let file_part = multipart::Part::bytes(src.data.to_vec())
                .file_name(filename.clone())
                .mime_str(&mime)
                .expect("supported MIME type is valid");

            let mut form = multipart::Form::new()
                .part("document", file_part)
                .text("model", self.model.clone())
                .text("ocr", self.ocr.clone())
                .text("output_formats", r#"["markdown"]"#)
                .text("chart_recognition", chart_recognition);

            if req.images {
                form = form.text("base64_encoding", r#"["figure","chart"]"#);
            }

            self.client
                .post(&url)
                .bearer_auth(self.api_key.expose_secret())
                .multipart(form)
        })
        .await?;

        let parsed: UpstageResponse = resp.json().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to parse Upstage response: {e}"),
        })?;

        parse_upstage_response(parsed, req.images)
    }
}

fn default_filename(mime: &str) -> &'static str {
    match mime {
        PDF_MIME => "document.pdf",
        "image/jpeg" => "document.jpg",
        "image/png" => "document.png",
        "image/bmp" => "document.bmp",
        "image/tiff" => "document.tiff",
        "image/heic" => "document.heic",
        DOC_MIME => "document.doc",
        DOCX_MIME => "document.docx",
        PPTX_MIME => "document.pptx",
        XLSX_MIME => "document.xlsx",
        _ => "document.bin",
    }
}

#[derive(Deserialize)]
struct UpstageResponse {
    #[serde(default)]
    content: Option<UpstageContent>,
    #[serde(default)]
    elements: Vec<UpstageElement>,
    #[serde(default)]
    usage: Option<UpstageUsage>,
}

#[derive(Deserialize, Default)]
struct UpstageContent {
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    html: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

impl UpstageContent {
    fn preferred_markdown(&self) -> &str {
        if let Some(md) = self.markdown.as_deref()
            && !md.trim().is_empty()
        {
            return md;
        }
        if let Some(txt) = self.text.as_deref()
            && !txt.trim().is_empty()
        {
            return txt;
        }
        if let Some(html) = self.html.as_deref()
            && !html.trim().is_empty()
        {
            return html;
        }
        ""
    }
}

#[derive(Deserialize)]
struct UpstageElement {
    #[serde(default)]
    id: u32,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    content: UpstageContent,
    #[serde(default)]
    base64_encoding: Option<String>,
}

#[derive(Deserialize)]
struct UpstageUsage {
    #[serde(default)]
    pages: Option<u32>,
}

fn parse_upstage_response(response: UpstageResponse, include_images: bool) -> Result<RawDocument> {
    let usage_pages = response.usage.and_then(|u| u.pages);

    if response.elements.is_empty() {
        let fallback_md = response
            .content
            .as_ref()
            .map(UpstageContent::preferred_markdown)
            .unwrap_or("")
            .replace(IMAGE_PLACEHOLDER, "");
        let fallback_md = fallback_md.trim().to_owned();
        if fallback_md.is_empty() {
            if let Some(total) = usage_pages
                && total > 0
            {
                let pages = (1..=total).map(|p| RawPage::new(p, "")).collect();
                return Ok(RawDocument {
                    pages,
                    page_count: Some(total),
                    ..RawDocument::default()
                });
            }
            return Err(Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: "no content found in Upstage response".to_owned(),
            });
        }
        return Ok(RawDocument {
            pages: vec![RawPage::new(1, fallback_md)],
            page_count: usage_pages.or(Some(1)),
            ..RawDocument::default()
        });
    }

    let mut elements_by_page: BTreeMap<u32, Vec<UpstageElement>> = BTreeMap::new();
    for elem in response.elements {
        let page_num = if elem.page == 0 { 1 } else { elem.page };
        elements_by_page.entry(page_num).or_default().push(elem);
    }

    if let Some(total) = usage_pages {
        for page_num in 1..=total {
            elements_by_page.entry(page_num).or_default();
        }
    }

    let mut pages = Vec::with_capacity(elements_by_page.len());
    let mut images = Vec::new();
    let mut next_img_idx: usize = 0;

    for (page_num, mut page_elements) in elements_by_page {
        page_elements.sort_by_key(|e| e.id);

        let mut chunks = Vec::with_capacity(page_elements.len());
        for elem in page_elements {
            let mut md = elem.content.preferred_markdown().trim().to_owned();

            let raw_b64 = if include_images {
                elem.base64_encoding
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            } else {
                None
            };

            if let Some(b64) = raw_b64 {
                let (mime_type, data) = decode_upstage_image(b64, elem.id)?;
                let id = format!("img-{next_img_idx}");
                next_img_idx += 1;

                let image = Image {
                    id: id.clone(),
                    page: Some(page_num),
                    mime_type,
                    data,
                    description: None,
                };
                let img_ref = create_image_reference(&id, &image.filename());
                images.push(image);

                if md.contains(IMAGE_PLACEHOLDER) {
                    md = md.replacen(IMAGE_PLACEHOLDER, &img_ref, 1);
                    if md.contains(IMAGE_PLACEHOLDER) {
                        md = md.replace(IMAGE_PLACEHOLDER, "");
                    }
                } else if md.is_empty() {
                    md = img_ref;
                } else {
                    md = format!("{img_ref}\n\n{md}");
                }
            } else if md.contains(IMAGE_PLACEHOLDER) {
                md = md.replace(IMAGE_PLACEHOLDER, "");
            }

            let trimmed = md.trim();
            if !trimmed.is_empty() {
                chunks.push(trimmed.to_owned());
            }
        }

        pages.push(RawPage::new(page_num, chunks.join("\n\n")));
    }

    let page_count = usage_pages.or_else(|| u32::try_from(pages.len()).ok());
    Ok(RawDocument {
        pages,
        images,
        page_count,
        ..RawDocument::default()
    })
}

fn decode_upstage_image(raw: &str, element_id: u32) -> Result<(String, Bytes)> {
    if raw.starts_with("data:") {
        let (mime, data) = http::decode_data_uri(raw).ok_or_else(|| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("invalid image data URI on element {element_id}"),
        })?;
        return Ok((strip_mime_params(&mime).to_ascii_lowercase(), data));
    }

    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = BASE64
        .decode(cleaned.as_bytes())
        .map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("invalid base64 image data on element {element_id}: {e}"),
        })?;

    let detected = detect_mime_type(&decoded, None);
    let mime = if detected.starts_with("image/") {
        detected
    } else {
        "image/png".to_owned()
    };

    Ok((mime, Bytes::from(decoded)))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use serde_json::json;
    use wiremock::matchers::{header, method, path};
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

    fn recorded_response_json() -> String {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/responses/upstage-response.json");
        std::fs::read_to_string(&p)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display()))
    }

    #[test]
    fn parses_recorded_upstage_response() {
        let raw_json = recorded_response_json();
        let parsed: UpstageResponse = serde_json::from_str(&raw_json).unwrap();
        let raw = parse_upstage_response(parsed, true).unwrap();

        assert_eq!(raw.page_count, Some(4));
        assert_eq!(raw.pages.len(), 4);
        let page_numbers: Vec<u32> = raw.pages.iter().map(|p| p.number).collect();
        assert_eq!(page_numbers, vec![1, 2, 3, 4]);

        assert!(raw.pages[0].markdown.contains("# Lorem ipsum"));
        assert!(raw.pages[0].markdown.contains("![img-0](img-0.jpg)"));
        assert!(raw.pages[0].markdown.contains("- Chart Type: bar"));
        assert!(
            raw.pages[1]
                .markdown
                .contains("# Cras fringilla ipsum magna")
        );
        assert!(raw.pages[1].markdown.contains("| 1 | In eleifend velit"));
        assert!(raw.pages[2].markdown.contains("Nunc ac faucibus odio."));
        assert!(raw.pages[3].markdown.contains("![img-1](img-1.jpg)"));

        for page in &raw.pages {
            assert!(
                !page.markdown.contains("/image/placeholder"),
                "page {} still contains unresolved placeholder",
                page.number
            );
        }

        assert_eq!(raw.images.len(), 2);
        assert_eq!(raw.images[0].id, "img-0");
        assert_eq!(raw.images[0].page, Some(1));
        assert_eq!(raw.images[0].mime_type, "image/jpeg");
        assert!(raw.images[0].data.starts_with(&[0xFF, 0xD8, 0xFF]));

        assert_eq!(raw.images[1].id, "img-1");
        assert_eq!(raw.images[1].page, Some(4));
        assert_eq!(raw.images[1].mime_type, "image/jpeg");
        assert!(raw.images[1].data.starts_with(&[0xFF, 0xD8, 0xFF]));

        // With images disabled, no images are extracted and placeholders are stripped.
        let parsed_no_img: UpstageResponse = serde_json::from_str(&raw_json).unwrap();
        let raw_no_img = parse_upstage_response(parsed_no_img, false).unwrap();
        assert!(raw_no_img.images.is_empty());
        for page in &raw_no_img.pages {
            assert!(!page.markdown.contains("/image/placeholder"));
        }
    }

    #[tokio::test]
    async fn pdf_page_selection_slices_and_renumbers_pages_and_images() {
        let server = MockServer::start().await;

        let png_bytes = b"\x89PNG\r\n\x1a\nfakepng";
        let png_b64 = BASE64.encode(png_bytes);
        let jpeg_bytes = b"\xFF\xD8\xFF\xE0fakejpeg";
        let jpeg_b64 = BASE64.encode(jpeg_bytes);

        Mock::given(method("POST"))
            .and(path("/v1/document-digitization"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "api": "2.0",
                "content": {
                    "html": "",
                    "markdown": "Sliced page 1 text\n\n![image](/image/placeholder)\n\n![image](/image/placeholder)\n- Chart",
                    "text": ""
                },
                "elements": [
                    {
                        "id": 0,
                        "page": 1,
                        "category": "paragraph",
                        "content": {
                            "html": "",
                            "markdown": "Sliced page 1 text",
                            "text": ""
                        }
                    },
                    {
                        "id": 1,
                        "page": 1,
                        "category": "figure",
                        "base64_encoding": png_b64,
                        "content": {
                            "html": "",
                            "markdown": "![image](/image/placeholder)",
                            "text": ""
                        }
                    },
                    {
                        "id": 2,
                        "page": 2,
                        "category": "chart",
                        "base64_encoding": jpeg_b64,
                        "content": {
                            "html": "",
                            "markdown": "![image](/image/placeholder)\n- Chart",
                            "text": ""
                        }
                    }
                ],
                "usage": {
                    "pages": 2
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let converter = Upstage::new("test-key")
            .with_base_url(server.uri())
            .with_retry(fast_retry());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME).with_name("sample.pdf");
        let req = Request::pages("2-3").unwrap();
        let doc = convert(&converter, src, &req).await.unwrap();

        assert_eq!(doc.unit, PageUnit::PdfPage);
        assert_eq!(doc.metadata.converter, "upstage");
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].number, 2);
        assert_eq!(
            doc.pages[0].markdown,
            "Sliced page 1 text\n\n![img-0](img-0.png)"
        );
        assert_eq!(doc.pages[1].number, 3);
        assert_eq!(doc.pages[1].markdown, "![img-1](img-1.jpg)\n- Chart");

        assert_eq!(doc.images.len(), 2);
        assert_eq!(doc.images[0].id, "img-0");
        assert_eq!(doc.images[0].page, Some(2));
        assert_eq!(doc.images[0].mime_type, "image/png");
        assert_eq!(doc.images[0].data, Bytes::from_static(png_bytes));

        assert_eq!(doc.images[1].id, "img-1");
        assert_eq!(doc.images[1].page, Some(3));
        assert_eq!(doc.images[1].mime_type, "image/jpeg");
        assert_eq!(doc.images[1].data, Bytes::from_static(jpeg_bytes));

        let received = server.received_requests().await.unwrap();
        assert_eq!(received.len(), 1);
        let body_str = String::from_utf8_lossy(&received[0].body);
        assert!(body_str.contains(r#"name="model""#));
        assert!(body_str.contains("document-parse"));
        assert!(body_str.contains(r#"name="ocr""#));
        assert!(body_str.contains("auto"));
        assert!(body_str.contains(r#"name="output_formats""#));
        assert!(body_str.contains(r#"["markdown"]"#));
        assert!(body_str.contains(r#"name="chart_recognition""#));
        assert!(body_str.contains("true"));
        assert!(body_str.contains(r#"name="base64_encoding""#));
        assert!(body_str.contains(r#"["figure","chart"]"#));
    }

    #[test]
    fn empty_elements_with_usage_pages_produces_blank_pages() {
        let parsed: UpstageResponse = serde_json::from_value(json!({
            "api": "2.0",
            "content": { "html": "", "markdown": "", "text": "" },
            "elements": [],
            "usage": { "pages": 2 }
        }))
        .unwrap();

        let raw = parse_upstage_response(parsed, true).unwrap();
        assert_eq!(raw.page_count, Some(2));
        assert_eq!(raw.pages.len(), 2);
        assert_eq!(raw.pages[0].number, 1);
        assert_eq!(raw.pages[0].markdown, "");
        assert_eq!(raw.pages[1].number, 2);
        assert_eq!(raw.pages[1].markdown, "");
        assert!(raw.images.is_empty());

        // Without usage.pages (or with 0), an empty response is still an error.
        for usage in [json!(null), json!({ "pages": 0 })] {
            let empty: UpstageResponse = serde_json::from_value(json!({
                "api": "2.0",
                "content": { "html": "", "markdown": "", "text": "" },
                "elements": [],
                "usage": usage
            }))
            .unwrap();
            let err = parse_upstage_response(empty, true).unwrap_err();
            assert!(
                matches!(err, Error::Backend { ref converter, .. } if converter == CONVERTER_NAME),
                "expected Error::Backend, got {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn blank_page_selection_succeeds_when_usage_pages_is_positive() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/v1/document-digitization"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "api": "2.0",
                "content": { "html": "", "markdown": "", "text": "" },
                "elements": [],
                "usage": { "pages": 1 }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let converter = Upstage::new("test-key")
            .with_base_url(server.uri())
            .with_retry(fast_retry());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME).with_name("sample.pdf");
        let req = Request::pages("2").unwrap();
        let doc = convert(&converter, src, &req).await.unwrap();

        assert_eq!(doc.pages.len(), 1);
        assert_eq!(doc.pages[0].number, 2);
        assert_eq!(doc.pages[0].markdown, "");
        assert!(doc.images.is_empty());
    }
}
