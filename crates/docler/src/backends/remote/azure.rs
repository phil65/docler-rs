use std::borrow::Cow;

use async_trait::async_trait;
use reqwest::Client;
use reqwest::header::CONTENT_TYPE;
use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::backends::remote::http::{
    self, PollConfig, PollStatus, RetryConfig, default_client, resolve_env_secret,
    resolve_env_string,
};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, format_page_list,
    strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::create_image_reference;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

/// Environment variable for the Azure Document Intelligence endpoint URL.
pub const ENV_ENDPOINT: &str = "AZURE_DOC_INTELLIGENCE_ENDPOINT";
/// Environment variable for the Azure Document Intelligence subscription key.
pub const ENV_API_KEY: &str = "AZURE_DOC_INTELLIGENCE_KEY";
/// Default Azure Document Intelligence model ID.
pub const DEFAULT_MODEL: &str = "prebuilt-layout";
/// Default Azure Document Intelligence REST API version.
pub const DEFAULT_API_VERSION: &str = "2024-11-30";

const CONVERTER_NAME: &str = "azure";
const API_KEY_HEADER: &str = "Ocp-Apim-Subscription-Key";
const PRICE_PER_PAGE_USD: f64 = 0.00958;

const SUPPORTED_MIME_TYPES: &[&str] = &[
    "application/pdf",
    "image/jpeg",
    "image/png",
    "image/bmp",
    "image/tiff",
    "image/heif",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "text/html",
];

/// Remote document converter backed by Azure AI Document Intelligence REST API.
#[derive(Debug, Clone)]
pub struct AzureDocIntelligence {
    endpoint: String,
    api_key: SecretString,
    model: String,
    api_version: String,
    features: Vec<String>,
    client: Client,
    retry: RetryConfig,
    poll: PollConfig,
}

impl AzureDocIntelligence {
    /// Construct from `AZURE_DOC_INTELLIGENCE_ENDPOINT` and `AZURE_DOC_INTELLIGENCE_KEY`.
    pub fn from_env() -> Result<Self> {
        let endpoint = resolve_env_string(None, ENV_ENDPOINT)?;
        let api_key = resolve_env_secret(None, ENV_API_KEY)?;
        Ok(Self::new(endpoint, api_key))
    }

    /// Construct with an explicit endpoint URL and API key.
    #[must_use]
    pub fn new(endpoint: impl Into<String>, api_key: impl Into<SecretString>) -> Self {
        let endpoint = endpoint.into().trim_end_matches('/').to_owned();
        Self {
            endpoint,
            api_key: api_key.into(),
            model: DEFAULT_MODEL.to_owned(),
            api_version: DEFAULT_API_VERSION.to_owned(),
            features: Vec::new(),
            client: default_client(),
            retry: RetryConfig::default(),
            poll: PollConfig::default(),
        }
    }

    /// Override the model ID (default: `"prebuilt-layout"`).
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Override the REST API version (default: `"2024-11-30"`).
    #[must_use]
    pub fn with_api_version(mut self, api_version: impl Into<String>) -> Self {
        self.api_version = api_version.into();
        self
    }

    /// Configure optional add-on analysis features (e.g. `"barcodes"`, `"formulas"`,
    /// `"ocrHighResolution"`).
    #[must_use]
    pub fn with_features(mut self, features: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.features = features.into_iter().map(Into::into).collect();
        self
    }

    /// Override the underlying [`reqwest::Client`].
    #[must_use]
    pub fn with_client(mut self, client: Client) -> Self {
        self.client = client;
        self
    }

    /// Override the HTTP retry configuration.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryConfig) -> Self {
        self.retry = retry;
        self
    }

    /// Override the async polling configuration.
    #[must_use]
    pub fn with_poll(mut self, poll: PollConfig) -> Self {
        self.poll = poll;
        self
    }

    async fn fetch_figures(&self, result: &AnalyzeResult, result_id: &str) -> Result<Vec<Image>> {
        let model_id = result.model_id.as_deref().unwrap_or(&self.model);
        let mut images = Vec::new();

        for figure in &result.figures {
            let Some(figure_id) = figure.id.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };

            let url = format!(
                "{}/documentintelligence/documentModels/{}/analyzeResults/{}/figures/{}",
                self.endpoint, model_id, result_id, figure_id
            );

            let resp = http::send_with_retry(CONVERTER_NAME, &self.retry, || {
                self.client
                    .get(&url)
                    .query(&[("api-version", self.api_version.as_str())])
                    .header(API_KEY_HEADER, self.api_key.expose_secret())
            })
            .await?;

            let mime_type = resp
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|ct| strip_mime_params(ct).to_ascii_lowercase())
                .filter(|ct| !ct.is_empty())
                .unwrap_or_else(|| "image/png".to_owned());

            let data = resp.bytes().await.map_err(|e| Error::Http {
                converter: CONVERTER_NAME.to_owned(),
                status: e.status().map(|s| s.as_u16()),
                message: format!("failed to read figure `{figure_id}` bytes: {e}"),
                retryable: false,
            })?;

            let id = format!("img-{}", images.len());
            let page = figure.bounding_regions.first().map(|r| r.page_number);
            let description = figure
                .caption
                .as_ref()
                .and_then(|c| c.content.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);

            images.push(Image {
                id,
                page,
                mime_type,
                data,
                description,
            });
        }

        Ok(images)
    }
}

#[async_trait]
impl Converter for AzureDocIntelligence {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIME_TYPES
            .iter()
            .map(|&m| Cow::Borrowed(m))
            .collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let normalized = strip_mime_params(mime_type).to_ascii_lowercase();
        let (unit, page_selection) = match normalized.as_str() {
            "application/pdf" => (PageUnit::PdfPage, Selection::Native),
            "image/jpeg" | "image/png" | "image/bmp" | "image/tiff" | "image/heif"
            | "text/html" => (PageUnit::Whole, Selection::None),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
                (PageUnit::ExplicitBreak, Selection::None)
            }
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => {
                (PageUnit::Sheet, Selection::None)
            }
            "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                (PageUnit::Slide, Selection::None)
            }
            _ => return None,
        };

        Some(Capabilities {
            unit,
            page_selection,
            numbering: Numbering::Source,
            password: false,
            images: true,
            remote: true,
            price_per_page_usd: Some(PRICE_PER_PAGE_USD),
        })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let analyze_url = format!(
            "{}/documentintelligence/documentModels/{}:analyze",
            self.endpoint, self.model
        );

        let mut query_params: Vec<(&str, String)> = vec![
            ("api-version", self.api_version.clone()),
            ("outputContentFormat", "markdown".to_owned()),
        ];

        if req.images {
            query_params.push(("output", "figures".to_owned()));
        }
        if let Some(pages) = req.resolved_pages()
            && !pages.is_empty()
        {
            query_params.push(("pages", format_page_list(pages)));
        }
        if let Some(locale) = req.languages.first() {
            let locale = locale.trim();
            if !locale.is_empty() {
                query_params.push(("locale", locale.to_owned()));
            }
        }
        if !self.features.is_empty() {
            query_params.push(("features", self.features.join(",")));
        }

        let content_type = strip_mime_params(&src.mime_type);

        // Step 1: Submit analysis job (expects 202 Accepted with Operation-Location header).
        let submit_resp = http::send_post_with_retry(CONVERTER_NAME, &self.retry, || {
            self.client
                .post(&analyze_url)
                .query(&query_params)
                .header(API_KEY_HEADER, self.api_key.expose_secret())
                .header(CONTENT_TYPE, content_type)
                .body(src.data.clone())
        })
        .await?;

        let operation_location = submit_resp
            .headers()
            .get("operation-location")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: "Azure analyze response missing `Operation-Location` header".to_owned(),
            })?;

        verify_same_origin(&self.endpoint, &operation_location)?;

        let apim_request_id = submit_resp
            .headers()
            .get("apim-request-id")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let result_id = extract_result_id(&operation_location).or(apim_request_id);

        // Step 2: Poll Operation-Location until succeeded or failed.
        let poll_url = operation_location.as_str();
        let analyze_result = http::poll_until(CONVERTER_NAME, &self.poll, || async {
            let poll_resp = http::send_with_retry(CONVERTER_NAME, &self.retry, || {
                self.client
                    .get(poll_url)
                    .header(API_KEY_HEADER, self.api_key.expose_secret())
            })
            .await?;

            let op: AnalyzeOperationResponse =
                poll_resp.json().await.map_err(|e| Error::Backend {
                    converter: CONVERTER_NAME.to_owned(),
                    message: format!("failed to decode Azure poll response: {e}"),
                })?;

            match op.status.to_ascii_lowercase().as_str() {
                "succeeded" => {
                    let result = op.analyze_result.ok_or_else(|| Error::Backend {
                        converter: CONVERTER_NAME.to_owned(),
                        message: "Azure operation succeeded without `analyzeResult`".to_owned(),
                    })?;
                    Ok(PollStatus::Ready(result))
                }
                "failed" => {
                    let message = match op.error {
                        Some(err) => match (err.code, err.message) {
                            (Some(code), Some(msg)) => format!("{msg} (code: {code})"),
                            (None, Some(msg)) => msg,
                            (Some(code), None) => format!("analysis failed (code: {code})"),
                            (None, None) => "analysis failed".to_owned(),
                        },
                        None => "analysis failed".to_owned(),
                    };
                    Err(Error::Backend {
                        converter: CONVERTER_NAME.to_owned(),
                        message,
                    })
                }
                "notstarted" | "running" => Ok(PollStatus::Pending),
                other => Err(Error::Backend {
                    converter: CONVERTER_NAME.to_owned(),
                    message: format!("unexpected Azure operation status `{other}`"),
                }),
            }
        })
        .await?;

        // Step 3: Fetch figure images if requested and available.
        let images = if req.images && !analyze_result.figures.is_empty() {
            if let Some(ref rid) = result_id {
                self.fetch_figures(&analyze_result, rid).await?
            } else {
                tracing::warn!(
                    converter = CONVERTER_NAME,
                    "skipping figure downloads: could not determine Azure result_id"
                );
                Vec::new()
            }
        } else {
            Vec::new()
        };

        // Step 4: Parse analyzeResult into RawDocument.
        Ok(parse_analyze_result(
            &analyze_result,
            req.resolved_pages(),
            images,
        ))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzeOperationResponse {
    status: String,
    analyze_result: Option<AnalyzeResult>,
    error: Option<AzureError>,
}

#[derive(Debug, Deserialize)]
struct AzureError {
    code: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnalyzeResult {
    model_id: Option<String>,
    #[serde(default)]
    content: String,
    #[serde(default)]
    pages: Vec<AzurePage>,
    #[serde(default)]
    figures: Vec<AzureFigure>,
    #[serde(default)]
    documents: Vec<AzureDocument>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AzurePage {
    page_number: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AzureFigure {
    id: Option<String>,
    #[serde(default)]
    bounding_regions: Vec<BoundingRegion>,
    caption: Option<FigureCaption>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BoundingRegion {
    page_number: u32,
}

#[derive(Debug, Deserialize)]
struct FigureCaption {
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AzureDocument {
    #[serde(default)]
    fields: Map<String, Value>,
}

/// Extract `{result_id}` from an Azure `Operation-Location` URL such as:
/// `https://host/documentintelligence/documentModels/prebuilt-layout/analyzeResults/{id}?api-version=...`.
fn extract_result_id(operation_location: &str) -> Option<String> {
    let without_query = operation_location.split('?').next()?;
    let mut segments = without_query.split('/');
    while let Some(seg) = segments.next() {
        if seg.eq_ignore_ascii_case("analyzeResults") {
            return segments
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
        }
    }
    None
}

/// Split Azure markdown content on `<!-- PageBreak -->` comments (tolerating optional whitespace
/// around `PageBreak`). A `<!--` in the text of the document may never be closed, so it doesn't
/// hide the page breaks after it.
fn split_page_breaks(content: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut chunk_start = 0;
    let mut search_from = 0;

    while let Some(rel_open) = content[search_from..].find("<!--") {
        let open = search_from + rel_open;
        let after_open = open + 4;
        let Some(rel_close) = content[after_open..].find("-->") else {
            break;
        };
        let close = after_open + rel_close;
        let inner = content[after_open..close].trim();

        if inner == "PageBreak" {
            chunks.push(&content[chunk_start..open]);
            chunk_start = close + 3;
            search_from = chunk_start;
        } else {
            search_from = after_open;
        }
    }

    chunks.push(&content[chunk_start..]);
    chunks
}

/// Replace the tags of the first `<figure>...</figure>` block in `markdown` with the reference to
/// its image. The caption and the text Azure read in the picture stay, after the reference.
/// Returns `true` if there was a block.
fn replace_first_figure_block(markdown: &mut String, img_ref: &str) -> bool {
    let Some(start) = markdown.find("<figure>") else {
        return false;
    };
    let after_open = start + "<figure>".len();
    let Some(rel_end) = markdown[after_open..].find("</figure>") else {
        return false;
    };
    let block = &markdown[after_open..after_open + rel_end];
    let text = block
        .replace("<figcaption>", "")
        .replace("</figcaption>", "");
    let paragraphs = text.split("\n\n").map(|part| part.trim_matches('\n'));
    let mut replacement = img_ref.to_owned();
    for paragraph in paragraphs.filter(|part| !part.trim().is_empty()) {
        replacement.push_str("\n\n");
        replacement.push_str(paragraph);
    }
    let end = after_open + rel_end + "</figure>".len();
    markdown.replace_range(start..end, &replacement);
    true
}

/// Verify that `target_url` shares the same scheme, host, and port as the configured `endpoint`
/// before forwarding the Azure API key to it.
fn verify_same_origin(endpoint: &str, target_url: &str) -> Result<()> {
    let base = reqwest::Url::parse(endpoint).map_err(|e| Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: format!("invalid Azure endpoint `{endpoint}`: {e}"),
    })?;
    let target = reqwest::Url::parse(target_url).map_err(|e| Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: format!("invalid Operation-Location URL `{target_url}`: {e}"),
    })?;
    if base.scheme() != target.scheme()
        || base.host_str() != target.host_str()
        || base.port_or_known_default() != target.port_or_known_default()
    {
        return Err(Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!(
                "refusing to send Azure API key to Operation-Location with different origin: `{target_url}`"
            ),
        });
    }
    Ok(())
}

fn parse_analyze_result(
    result: &AnalyzeResult,
    resolved_pages: Option<&[u32]>,
    mut images: Vec<Image>,
) -> RawDocument {
    let raw_chunks = split_page_breaks(&result.content);
    let page_numbers = resolve_page_numbers(raw_chunks.len(), &result.pages, resolved_pages);

    let mut pages: Vec<RawPage> = raw_chunks
        .into_iter()
        .zip(page_numbers)
        .map(|(chunk, number)| RawPage::new(number, chunk.trim()))
        .collect();

    // Insert image references cleanly into their matching pages (never emitting dangling refs).
    for img in &mut images {
        let img_ref = create_image_reference(&img.id, &img.filename());
        let target_page = if let Some(page_num) = img.page {
            if let Some(page) = pages.iter_mut().find(|p| p.number == page_num) {
                Some(page)
            } else {
                // Page was not returned; clear the invalid page number so pipeline validation
                // does not reject it.
                img.page = None;
                pages.first_mut()
            }
        } else {
            pages.first_mut()
        };

        if let Some(page) = target_page
            && !replace_first_figure_block(&mut page.markdown, &img_ref)
        {
            if page.markdown.is_empty() {
                page.markdown.push_str(&img_ref);
            } else {
                page.markdown.push_str("\n\n");
                page.markdown.push_str(&img_ref);
            }
        }
    }

    let mut extra = Map::new();
    if let Some(doc) = result.documents.first() {
        for (k, v) in &doc.fields {
            if let Some(s) = v
                .get("valueString")
                .or_else(|| v.get("content"))
                .and_then(Value::as_str)
            {
                extra.insert(k.clone(), Value::String(s.to_owned()));
            }
        }
    }

    RawDocument {
        pages,
        images,
        extra,
        ..RawDocument::default()
    }
}

fn resolve_page_numbers(
    chunk_count: usize,
    azure_pages: &[AzurePage],
    resolved_pages: Option<&[u32]>,
) -> Vec<u32> {
    if azure_pages.len() == chunk_count {
        let nums: Vec<u32> = azure_pages.iter().map(|p| p.page_number).collect();
        let strictly_ascending = nums.windows(2).all(|w| w[0] < w[1]);
        if nums.first().is_some_and(|&n| n >= 1) && strictly_ascending {
            return nums;
        }
    }

    if let Some(resolved) = resolved_pages
        && resolved.len() == chunk_count
    {
        return resolved.to_vec();
    }

    (1..=chunk_count)
        .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use bytes::Bytes;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn fixture_path(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(rel)
    }

    #[test]
    fn extract_result_id_parses_operation_location() {
        let url = "https://my-doc.cognitiveservices.azure.com/documentintelligence/documentModels/prebuilt-layout/analyzeResults/abc-123-def?api-version=2024-11-30";
        assert_eq!(extract_result_id(url).as_deref(), Some("abc-123-def"));
        assert_eq!(extract_result_id("https://example.com/other"), None);
    }

    #[test]
    fn split_page_breaks_handles_whitespace() {
        let md = "Page 1\n<!-- PageBreak -->\nPage 2<!--PageBreak-->Page 3";
        let parts = split_page_breaks(md);
        assert_eq!(parts, vec!["Page 1\n", "\nPage 2", "Page 3"]);
    }

    #[test]
    fn capabilities_cover_pdf_images_html_and_office() {
        let conv = AzureDocIntelligence::new("https://example.azure.com", "secret");

        let pdf = conv.capabilities("application/pdf").unwrap();
        assert_eq!(pdf.unit, PageUnit::PdfPage);
        assert_eq!(pdf.page_selection, Selection::Native);
        assert_eq!(pdf.numbering, Numbering::Source);
        assert!(!pdf.password);
        assert!(pdf.images);
        assert!(pdf.remote);
        assert_eq!(pdf.price_per_page_usd, Some(PRICE_PER_PAGE_USD));

        let img = conv.capabilities("image/png").unwrap();
        assert_eq!(img.unit, PageUnit::Whole);
        assert_eq!(img.page_selection, Selection::None);

        let html = conv.capabilities("text/html; charset=utf-8").unwrap();
        assert_eq!(html.unit, PageUnit::Whole);

        let docx = conv
            .capabilities("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
            .unwrap();
        assert_eq!(docx.unit, PageUnit::ExplicitBreak);
        assert_eq!(docx.page_selection, Selection::None);

        let xlsx = conv
            .capabilities("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
            .unwrap();
        assert_eq!(xlsx.unit, PageUnit::Sheet);

        let pptx = conv
            .capabilities(
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            )
            .unwrap();
        assert_eq!(pptx.unit, PageUnit::Slide);

        assert!(conv.capabilities("application/octet-stream").is_none());
    }

    #[test]
    fn offline_parse_recorded_azure_response_fixture() {
        let raw_json = std::fs::read_to_string(fixture_path("responses/azure-response.json"))
            .expect("azure-response.json fixture should exist");
        let analyze_result: AnalyzeResult =
            serde_json::from_str(&raw_json).expect("azure-response.json should deserialize");

        assert_eq!(analyze_result.model_id.as_deref(), Some("prebuilt-layout"));
        assert_eq!(analyze_result.pages.len(), 2);
        assert_eq!(analyze_result.figures.len(), 1);
        assert_eq!(analyze_result.figures[0].id.as_deref(), Some("1.1"));
        assert_eq!(analyze_result.figures[0].bounding_regions[0].page_number, 1);

        // Parse without images
        let raw_doc = parse_analyze_result(&analyze_result, None, Vec::new());
        assert_eq!(raw_doc.pages.len(), 2);
        assert_eq!(raw_doc.pages[0].number, 1);
        assert_eq!(raw_doc.pages[1].number, 2);
        assert!(raw_doc.pages[0].markdown.contains("# Lorem ipsum"));
        assert!(raw_doc.pages[0].markdown.contains("Vestibulum neque massa"));
        assert!(raw_doc.pages[1].markdown.contains("In non mauris justo"));
        assert!(
            raw_doc.pages[1]
                .markdown
                .contains("Cras fringilla ipsum magna")
        );
        assert!(!raw_doc.pages[0].markdown.contains("PageBreak"));
        assert!(!raw_doc.pages[1].markdown.contains("PageBreak"));

        // Parse with a fetched figure image for page 1
        let figure_img = Image {
            id: "img-0".to_owned(),
            page: Some(1),
            mime_type: "image/png".to_owned(),
            data: Bytes::from_static(b"\x89PNG\r\n\x1a\nfake"),
            description: None,
        };
        let raw_with_img = parse_analyze_result(&analyze_result, None, vec![figure_img]);
        assert_eq!(raw_with_img.images.len(), 1);
        assert!(
            raw_with_img.pages[0]
                .markdown
                .contains("![img-0](img-0.png)")
        );
        assert!(!raw_with_img.pages[0].markdown.contains("<figure>"));
        // The text in the picture is not lost
        assert!(raw_with_img.pages[0].markdown.contains("Column 3"));
    }

    #[test]
    fn figures_keep_their_caption_and_text() {
        let mut markdown = "Before\n\n<figure>\n<figcaption>\n\nFigure 1: Approval\n\n</figcaption>\n\n\
                            Request received\n\n<table>\n<tr><td>a</td></tr>\n</table>\n\n</figure>\n\n\
                            Between\n\n<figure>\n</figure>"
            .to_owned();
        assert!(replace_first_figure_block(&mut markdown, "![a](a.png)"));
        assert!(replace_first_figure_block(&mut markdown, "![b](b.png)"));
        assert!(!replace_first_figure_block(&mut markdown, "![c](c.png)"));
        assert_eq!(
            markdown,
            "Before\n\n![a](a.png)\n\nFigure 1: Approval\n\nRequest received\n\n\
             <table>\n<tr><td>a</td></tr>\n</table>\n\nBetween\n\n![b](b.png)"
        );
    }

    #[test]
    fn page_breaks_after_an_open_comment() {
        for (content, pages) in [
            (
                "a <!-- b\n\n<!-- PageBreak -->\n\nc<!--PageBreak-->d <!--",
                vec!["a <!-- b\n\n", "\n\nc", "d <!--"],
            ),
            (
                "a <!-- PageFooter=\"x\" --> b <!-- PageBreak -->",
                vec!["a <!-- PageFooter=\"x\" --> b ", ""],
            ),
        ] {
            assert_eq!(split_page_breaks(content), pages);
        }
    }

    #[tokio::test]
    async fn wiremock_analyze_poll_figures_and_page_selection() {
        let server = MockServer::start().await;
        let op_path = "/documentintelligence/documentModels/prebuilt-layout/analyzeResults/res-42";
        let op_location = format!(
            "{}{}?api-version={}",
            server.uri(),
            op_path,
            DEFAULT_API_VERSION
        );
        let fake_png: &[u8] = b"\x89PNG\r\n\x1a\nfigure-bytes";

        // 1. POST :analyze -> 202 Accepted with Operation-Location
        Mock::given(method("POST"))
            .and(path(
                "/documentintelligence/documentModels/prebuilt-layout:analyze",
            ))
            .and(query_param("api-version", DEFAULT_API_VERSION))
            .and(query_param("outputContentFormat", "markdown"))
            .and(query_param("output", "figures"))
            .and(query_param("pages", "2-3"))
            .and(header(API_KEY_HEADER, "test-azure-key"))
            .and(header("content-type", "application/pdf"))
            .respond_with(
                ResponseTemplate::new(202)
                    .insert_header("Operation-Location", op_location.as_str()),
            )
            .expect(1)
            .mount(&server)
            .await;

        // 2a. First poll -> running
        Mock::given(method("GET"))
            .and(path(op_path))
            .and(query_param("api-version", DEFAULT_API_VERSION))
            .and(header(API_KEY_HEADER, "test-azure-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "running"
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        // 2b. Second poll -> succeeded with pages 2 and 3 + one figure on page 2
        Mock::given(method("GET"))
            .and(path(op_path))
            .and(query_param("api-version", DEFAULT_API_VERSION))
            .and(header(API_KEY_HEADER, "test-azure-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "succeeded",
                "analyzeResult": {
                    "apiVersion": DEFAULT_API_VERSION,
                    "modelId": "prebuilt-layout",
                    "content": "# Page Two\n\n<figure>Chart</figure>\n\n<!-- PageBreak -->\n\n# Page Three\n\nBody text.",
                    "pages": [
                        { "pageNumber": 2 },
                        { "pageNumber": 3 }
                    ],
                    "figures": [
                        {
                            "id": "2.1",
                            "boundingRegions": [{ "pageNumber": 2 }],
                            "caption": { "content": "Quarterly chart" }
                        }
                    ]
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        // 3. GET figure image -> 200 image/png
        Mock::given(method("GET"))
            .and(path(format!("{op_path}/figures/2.1")))
            .and(query_param("api-version", DEFAULT_API_VERSION))
            .and(header(API_KEY_HEADER, "test-azure-key"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(fake_png, "image/png"))
            .expect(1)
            .mount(&server)
            .await;

        let converter = AzureDocIntelligence::new(server.uri(), "test-azure-key")
            .with_poll(PollConfig {
                initial_interval: Duration::from_millis(5),
                max_interval: Duration::from_millis(10),
                timeout: Duration::from_secs(5),
            })
            .with_retry(RetryConfig {
                max_retries: 1,
                initial_backoff: Duration::from_millis(5),
                max_backoff: Duration::from_millis(10),
            });

        let src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf"))
            .expect("pdf_sample_page_nums.pdf fixture should load");
        let req = Request::pages("2-3").unwrap();

        let doc = crate::convert(&converter, src, &req)
            .await
            .expect("full pipeline conversion should succeed");

        assert_eq!(doc.unit, PageUnit::PdfPage);
        assert_eq!(doc.metadata.converter, "azure");
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].number, 2);
        assert_eq!(doc.pages[1].number, 3);
        assert!(doc.pages[0].markdown.contains("# Page Two"));
        assert!(doc.pages[0].markdown.contains("![img-0](img-0.png)"));
        assert!(!doc.pages[0].markdown.contains("<figure>"));
        assert!(doc.pages[1].markdown.contains("# Page Three"));
        assert!(doc.pages[1].markdown.contains("Body text."));

        assert_eq!(doc.images.len(), 1);
        assert_eq!(doc.images[0].id, "img-0");
        assert_eq!(doc.images[0].page, Some(2));
        assert_eq!(doc.images[0].mime_type, "image/png");
        assert_eq!(doc.images[0].data, Bytes::from_static(fake_png));
        assert_eq!(
            doc.images[0].description.as_deref(),
            Some("Quarterly chart")
        );
    }
}
