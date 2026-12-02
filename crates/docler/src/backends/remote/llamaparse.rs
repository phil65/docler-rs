use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use async_trait::async_trait;
use bytes::Bytes;
use pulldown_cmark::{Event, Parser, Tag};
use reqwest::{Client, multipart};
use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;

use crate::backends::remote::http::{self, PollConfig, PollStatus, RetryConfig};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, detect_mime_type,
    format_page_list, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::create_image_reference;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "llamaparse";
const DEFAULT_BASE_URL: &str = "https://api.cloud.llamaindex.ai";
const API_KEY_ENV: &str = "LLAMAPARSE_API_KEY";
const PDF_MIME: &str = "application/pdf";
const PRICE_PER_PAGE_USD: f64 = 0.0045;

const SUPPORTED_MIMES: &[&str] = &[
    // PDF
    PDF_MIME,
    // Office documents
    "application/msword",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.ms-word.document.macroenabled.12",
    "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.ms-powerpoint.presentation.macroenabled.12",
    "application/vnd.ms-excel",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.ms-excel.sheet.macroenabled.12",
    "application/vnd.ms-excel.sheet.binary.macroenabled.12",
    // OpenDocument
    "application/vnd.oasis.opendocument.text",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation",
    // Text / web / ebook
    "text/html",
    "text/markdown",
    "text/plain",
    "text/rtf",
    "text/csv",
    "text/tab-separated-values",
    "application/xml",
    "application/epub+zip",
    // Images
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/svg+xml",
    "image/tiff",
];

/// Remote document converter backed by LlamaCloud's LlamaParse REST API (`/api/v1/parsing`).
#[derive(Debug, Clone)]
pub struct LlamaParse {
    api_key: SecretString,
    base_url: String,
    tier: Option<String>,
    parse_mode: Option<String>,
    adaptive_long_table: bool,
    disable_ocr: bool,
    continuous_mode: bool,
    html_tables: bool,
    client: Client,
    retry: RetryConfig,
    poll: PollConfig,
}

impl LlamaParse {
    /// Construct a [`LlamaParse`] converter reading `LLAMAPARSE_API_KEY` from the environment.
    pub fn from_env() -> Result<Self> {
        let api_key = http::resolve_env_secret(None, API_KEY_ENV)?;
        Ok(Self::new(api_key))
    }

    /// Construct a [`LlamaParse`] converter with an explicit API key.
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            tier: None,
            parse_mode: None,
            adaptive_long_table: true,
            disable_ocr: false,
            continuous_mode: true,
            html_tables: false,
            client: http::default_client(),
            retry: RetryConfig::default(),
            poll: PollConfig::default(),
        }
    }

    /// Override the LlamaParse API base URL (defaults to `"https://api.cloud.llamaindex.ai"`).
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_owned();
        self
    }

    /// Set the parsing tier (e.g. `"cost_effective"`, `"agentic"`, `"agentic_plus"`).
    /// Takes precedence over `parse_mode`.
    #[must_use]
    pub fn with_tier(mut self, tier: impl Into<String>) -> Self {
        self.tier = Some(tier.into());
        self
    }

    /// Set the legacy parse mode (e.g. `"parse_page_with_llm"`), used when `tier` is not set.
    #[must_use]
    pub fn with_parse_mode(mut self, parse_mode: impl Into<String>) -> Self {
        self.parse_mode = Some(parse_mode.into());
        self
    }

    /// Enable or disable adaptive long-table parsing (default `true`).
    #[must_use]
    pub fn with_adaptive_long_table(mut self, adaptive_long_table: bool) -> Self {
        self.adaptive_long_table = adaptive_long_table;
        self
    }

    /// Disable OCR for images embedded in documents (default `false`).
    #[must_use]
    pub fn with_disable_ocr(mut self, disable_ocr: bool) -> Self {
        self.disable_ocr = disable_ocr;
        self
    }

    /// Merge tables across pages when using a tier (default `true`).
    #[must_use]
    pub fn with_continuous_mode(mut self, continuous_mode: bool) -> Self {
        self.continuous_mode = continuous_mode;
        self
    }

    /// Output tables as HTML instead of Markdown (default `false`).
    #[must_use]
    pub fn with_html_tables(mut self, html_tables: bool) -> Self {
        self.html_tables = html_tables;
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

    /// Override the async job polling policy.
    #[must_use]
    pub fn with_poll(mut self, poll: PollConfig) -> Self {
        self.poll = poll;
        self
    }

    async fn upload_job(&self, src: &Source, mime: &str, req: &Request) -> Result<String> {
        let url = format!("{}/api/v1/parsing/upload", self.base_url);
        let filename = derive_filename(src, mime);
        let language = req.languages.first().cloned();
        let target_pages = req.resolved_pages().map(format_target_pages);

        let resp = http::send_post_with_retry(CONVERTER_NAME, &self.retry, || {
            let file_part = multipart::Part::bytes(src.data.to_vec())
                .file_name(filename.clone())
                .mime_str(mime)
                .unwrap_or_else(|_| {
                    multipart::Part::bytes(src.data.to_vec()).file_name(filename.clone())
                });

            let mut form = multipart::Form::new()
                .part("file", file_part)
                .text("adaptive_long_table", self.adaptive_long_table.to_string())
                .text("disable_ocr", self.disable_ocr.to_string())
                .text("output_tables_as_HTML", self.html_tables.to_string());

            if let Some(ref lang) = language {
                form = form.text("language", lang.clone());
            }
            if let Some(ref pages) = target_pages {
                form = form.text("target_pages", pages.clone());
            }
            if let Some(ref tier) = self.tier {
                form = form
                    .text("tier", tier.clone())
                    .text("version", "latest")
                    .text(
                        "merge_tables_across_pages_in_markdown",
                        self.continuous_mode.to_string(),
                    );
            } else if let Some(ref parse_mode) = self.parse_mode {
                form = form.text("parse_mode", parse_mode.clone());
            }

            self.client
                .post(&url)
                .bearer_auth(self.api_key.expose_secret())
                .multipart(form)
        })
        .await?;

        let uploaded: UploadResponse = resp.json().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to parse upload response: {e}"),
        })?;
        Ok(uploaded.id)
    }

    async fn wait_for_job(&self, job_id: &str) -> Result<()> {
        let url = format!("{}/api/v1/parsing/job/{job_id}", self.base_url);

        http::poll_until(CONVERTER_NAME, &self.poll, || async {
            let resp = http::send_with_retry(CONVERTER_NAME, &self.retry, || {
                self.client
                    .get(&url)
                    .bearer_auth(self.api_key.expose_secret())
            })
            .await?;

            let status_resp: JobStatusResponse = resp.json().await.map_err(|e| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!("failed to parse job status response: {e}"),
            })?;

            match status_resp.status.to_ascii_uppercase().as_str() {
                "SUCCESS" => Ok(PollStatus::Ready(())),
                "PENDING" | "RUNNING" | "QUEUED" => Ok(PollStatus::Pending),
                "ERROR" | "CANCELED" | "CANCELLED" => {
                    let detail = status_resp
                        .error_message
                        .or(status_resp.error)
                        .unwrap_or_else(|| format!("job ended with status {}", status_resp.status));
                    Err(Error::Backend {
                        converter: CONVERTER_NAME.to_owned(),
                        message: detail,
                    })
                }
                other => Err(Error::Backend {
                    converter: CONVERTER_NAME.to_owned(),
                    message: format!("unexpected job status `{other}`"),
                }),
            }
        })
        .await
    }

    async fn fetch_json_result(&self, job_id: &str) -> Result<JobResultResponse> {
        let url = format!("{}/api/v1/parsing/job/{job_id}/result/json", self.base_url);
        let resp = http::send_with_retry(CONVERTER_NAME, &self.retry, || {
            self.client
                .get(&url)
                .bearer_auth(self.api_key.expose_secret())
        })
        .await?;

        let body = resp.text().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to read JSON result body: {e}"),
        })?;
        parse_result_json(&body)
    }

    async fn download_image(&self, job_id: &str, name: &str) -> Result<(String, Bytes)> {
        let url = format!(
            "{}/api/v1/parsing/job/{job_id}/result/image/{name}",
            self.base_url
        );
        let resp = http::send_with_retry(CONVERTER_NAME, &self.retry, || {
            self.client
                .get(&url)
                .bearer_auth(self.api_key.expose_secret())
        })
        .await?;

        let header_mime = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| strip_mime_params(s).to_ascii_lowercase())
            .filter(|m| m.starts_with("image/"));

        let data = resp.bytes().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to read image `{name}` bytes: {e}"),
        })?;

        let mime_type = header_mime.unwrap_or_else(|| {
            let detected = detect_mime_type(&data, Some(Path::new(name)));
            if detected.starts_with("image/") {
                detected
            } else {
                "image/png".to_owned()
            }
        });

        Ok((mime_type, data))
    }
}

#[async_trait]
impl Converter for LlamaParse {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.iter().copied().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let mime = strip_mime_params(mime_type).to_ascii_lowercase();
        let (unit, page_selection) = match mime.as_str() {
            PDF_MIME => (PageUnit::PdfPage, Selection::Native),
            "application/vnd.ms-powerpoint"
            | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            | "application/vnd.ms-powerpoint.presentation.macroenabled.12"
            | "application/vnd.oasis.opendocument.presentation" => {
                (PageUnit::Slide, Selection::None)
            }
            "application/vnd.ms-excel"
            | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            | "application/vnd.ms-excel.sheet.macroenabled.12"
            | "application/vnd.ms-excel.sheet.binary.macroenabled.12"
            | "application/vnd.oasis.opendocument.spreadsheet" => {
                (PageUnit::Sheet, Selection::None)
            }
            "application/msword"
            | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            | "application/vnd.ms-word.document.macroenabled.12"
            | "application/vnd.oasis.opendocument.text" => {
                (PageUnit::ExplicitBreak, Selection::None)
            }
            "text/html"
            | "text/markdown"
            | "text/plain"
            | "text/rtf"
            | "application/rtf"
            | "text/csv"
            | "text/tab-separated-values"
            | "application/xml"
            | "application/epub+zip"
            | "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/svg+xml"
            | "image/tiff" => (PageUnit::Whole, Selection::None),
            _ => return None,
        };

        Some(Capabilities {
            unit,
            page_selection,
            numbering: Numbering::Sequential,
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

        let job_id = self.upload_job(src, &mime, req).await?;
        self.wait_for_job(&job_id).await?;
        let mut parsed = self.fetch_json_result(&job_id).await?;
        parsed.pages.sort_by_key(|p| p.page);

        let mut pages = Vec::with_capacity(parsed.pages.len());
        let mut images = Vec::new();
        let mut next_img_idx: usize = 0;

        for (idx, lp_page) in parsed.pages.into_iter().enumerate() {
            let page_num = if lp_page.page > 0 {
                lp_page.page
            } else {
                u32::try_from(idx + 1).map_err(|_| Error::Backend {
                    converter: CONVERTER_NAME.to_owned(),
                    message: "LlamaParse page index overflow".to_owned(),
                })?
            };

            let raw_md = lp_page.md.or(lp_page.text).unwrap_or_default();

            let markdown = if req.images && !lp_page.images.is_empty() {
                let mut replacements: HashMap<String, Option<(String, String)>> =
                    HashMap::with_capacity(lp_page.images.len());
                let mut ordered_page_images: Vec<(String, String, String)> =
                    Vec::with_capacity(lp_page.images.len());

                for lp_img in lp_page.images {
                    let (img_mime, img_bytes) = self.download_image(&job_id, &lp_img.name).await?;
                    let id = format!("img-{next_img_idx}");
                    next_img_idx += 1;

                    let image = Image {
                        id: id.clone(),
                        page: Some(page_num),
                        mime_type: img_mime,
                        data: img_bytes,
                        description: None,
                    };
                    let filename = image.filename();
                    replacements.insert(lp_img.name.clone(), Some((id.clone(), filename.clone())));
                    ordered_page_images.push((lp_img.name, id, filename));
                    images.push(image);
                }

                let (mut rewritten, matched) = rewrite_markdown_images(&raw_md, &replacements);
                let mut appended = Vec::new();
                for (orig_name, id, filename) in ordered_page_images {
                    if !matched.contains(&orig_name) {
                        appended.push(create_image_reference(&id, &filename));
                    }
                }
                if !appended.is_empty() {
                    let trimmed = rewritten.trim_end();
                    if trimmed.is_empty() {
                        rewritten = appended.join("\n\n");
                    } else {
                        rewritten = format!("{trimmed}\n\n{}", appended.join("\n\n"));
                    }
                }
                rewritten
            } else if !lp_page.images.is_empty() {
                // `req.images == false`: strip any internal refs to skipped images so validation passes.
                let removals: HashMap<String, Option<(String, String)>> = lp_page
                    .images
                    .into_iter()
                    .map(|img| (img.name, None))
                    .collect();
                rewrite_markdown_images(&raw_md, &removals).0
            } else {
                raw_md
            };

            pages.push(RawPage::new(page_num, markdown));
        }

        let page_count = parsed.job_metadata.and_then(|m| m.job_pages);

        Ok(RawDocument {
            pages,
            images,
            page_count,
            ..RawDocument::default()
        })
    }
}

#[derive(Deserialize)]
struct UploadResponse {
    id: String,
}

#[derive(Deserialize)]
struct JobStatusResponse {
    status: String,
    #[serde(default)]
    error_message: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct JobResultResponse {
    #[serde(default)]
    pages: Vec<LlamaParsePage>,
    #[serde(default)]
    job_metadata: Option<JobMetadata>,
    #[cfg_attr(not(test), allow(dead_code))]
    #[serde(default)]
    job_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct JobMetadata {
    #[serde(default)]
    job_pages: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
struct LlamaParsePage {
    page: u32,
    #[serde(default)]
    md: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    images: Vec<LlamaParseImage>,
}

#[derive(Debug, Clone, Deserialize)]
struct LlamaParseImage {
    name: String,
    #[cfg_attr(not(test), allow(dead_code))]
    #[serde(default)]
    width: Option<f64>,
    #[cfg_attr(not(test), allow(dead_code))]
    #[serde(default)]
    height: Option<f64>,
    #[cfg_attr(not(test), allow(dead_code))]
    #[serde(default, rename = "type")]
    image_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ResultEnvelope {
    Single(JobResultResponse),
    Batch(Vec<JobResultResponse>),
}

/// Parse a LlamaParse JSON result payload.
///
/// Accepts both the single-object response returned by `GET /api/v1/parsing/job/{id}/result/json`
/// and the single-element array format saved by the Python `llama_parse` SDK.
fn parse_result_json(input: &str) -> Result<JobResultResponse> {
    let envelope: ResultEnvelope = serde_json::from_str(input).map_err(|e| Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: format!("failed to parse LlamaParse JSON result: {e}"),
    })?;
    match envelope {
        ResultEnvelope::Single(res) => Ok(res),
        ResultEnvelope::Batch(mut list) => {
            if list.is_empty() {
                Err(Error::Backend {
                    converter: CONVERTER_NAME.to_owned(),
                    message: "LlamaParse returned an empty result array".to_owned(),
                })
            } else {
                Ok(list.remove(0))
            }
        }
    }
}

/// Format 1-based resolved pages into LlamaParse's 0-based `target_pages` syntax (e.g. `[2, 3]` -> `"1-2"`).
fn format_target_pages(resolved_pages: &[u32]) -> String {
    let zero_based: Vec<u32> = resolved_pages.iter().map(|p| p.saturating_sub(1)).collect();
    format_page_list(&zero_based)
}

fn derive_filename(src: &Source, mime: &str) -> String {
    if let Some(name) = src
        .name
        .as_deref()
        .and_then(|n| Path::new(n).file_name())
        .and_then(|f| f.to_str())
        .filter(|f| !f.is_empty())
    {
        return name.to_owned();
    }

    let ext = match mime {
        PDF_MIME => "pdf",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/msword" => "doc",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.ms-powerpoint" => "ppt",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-excel" => "xls",
        "text/html" => "html",
        "application/epub+zip" => "epub",
        "text/rtf" | "application/rtf" => "rtf",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "bin",
    };
    format!("document.{ext}")
}

/// Rewrite or remove Markdown image references whose target matches a key in `replacements`.
///
/// Returns `(rewritten_markdown, matched_targets)` so callers know which images were already
/// referenced in the page Markdown and which still need to be appended.
fn rewrite_markdown_images(
    markdown: &str,
    replacements: &HashMap<String, Option<(String, String)>>,
) -> (String, HashSet<String>) {
    if replacements.is_empty() {
        return (markdown.to_owned(), HashSet::new());
    }

    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut matched = HashSet::new();

    for (event, range) in Parser::new(markdown).into_offset_iter() {
        if let Event::Start(Tag::Image { dest_url, .. }) = event
            && let Some(target_replacement) = replacements.get(dest_url.as_ref())
        {
            matched.insert(dest_url.to_string());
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
        return (markdown.to_owned(), matched);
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
    (out, matched)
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

    fn fast_poll() -> PollConfig {
        PollConfig {
            initial_interval: Duration::from_millis(5),
            max_interval: Duration::from_millis(10),
            timeout: Duration::from_secs(2),
        }
    }

    fn pdf_fixture() -> Bytes {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/pdf_sample_page_nums.pdf");
        Bytes::from(
            std::fs::read(&p).unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display())),
        )
    }

    #[test]
    fn offline_parser_handles_recorded_fixture() {
        let fixture_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/responses/llamaparse-response.json");
        let raw = std::fs::read_to_string(&fixture_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", fixture_path.display()));

        let parsed = parse_result_json(&raw).unwrap();
        assert_eq!(
            parsed.job_id.as_deref(),
            Some("c6b78ea8-2d20-4359-987c-2fcda8f897fc")
        );
        assert_eq!(
            parsed.job_metadata.as_ref().and_then(|m| m.job_pages),
            Some(4)
        );
        assert_eq!(parsed.pages.len(), 4);

        let page_nums: Vec<u32> = parsed.pages.iter().map(|p| p.page).collect();
        assert_eq!(page_nums, vec![1, 2, 3, 4]);

        let p1_md = parsed.pages[0].md.as_deref().unwrap();
        assert!(p1_md.contains("Lorem ipsum dolor sit amet"));
        assert!(p1_md.contains("|Column 1|Column 2|Column 3|"));
        assert!(parsed.pages[0].images.is_empty());

        let p2_md = parsed.pages[1].md.as_deref().unwrap();
        assert!(p2_md.contains("In non mauris justo."));
        assert!(p2_md.contains("|Lorem ipsum|Lorem ipsum|Lorem ipsum|"));
        assert!(parsed.pages[1].images.is_empty());

        let p3_md = parsed.pages[2].md.as_deref().unwrap();
        assert!(p3_md.contains("Lorem ipsum dolor sit amet, consectetur adipiscing elit."));
        assert!(parsed.pages[2].images.is_empty());

        let p4 = &parsed.pages[3];
        assert_eq!(p4.md.as_deref(), Some("NO_CONTENT_HERE"));
        assert_eq!(p4.images.len(), 2);
        assert_eq!(p4.images[0].name, "img_p3_1.png");
        assert_eq!(p4.images[0].width, Some(600.0));
        assert_eq!(p4.images[0].height, Some(401.0));
        assert_eq!(p4.images[0].image_type, None);

        assert_eq!(p4.images[1].name, "page_4.jpg");
        assert_eq!(p4.images[1].width, Some(595.0));
        assert_eq!(p4.images[1].height, Some(842.0));
        assert_eq!(
            p4.images[1].image_type.as_deref(),
            Some("full_page_screenshot")
        );
    }

    #[tokio::test]
    async fn pdf_rest_flow_polls_downloads_images_and_renumbers_pages() {
        let server = MockServer::start().await;

        let png_bytes = b"\x89PNG\r\n\x1a\nfakepng";
        let jpeg_bytes = b"\xFF\xD8\xFF\xE0fakejpeg";

        Mock::given(method("POST"))
            .and(path("/api/v1/parsing/upload"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "job-42"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/parsing/job/job-42"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "PENDING"
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/parsing/job/job-42"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "SUCCESS"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/parsing/job/job-42/result/json"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "pages": [
                    {
                        "page": 1,
                        "md": "# Second page\n\n![fig](img_p1_1.png)",
                        "images": [
                            {
                                "name": "img_p1_1.png",
                                "width": 200,
                                "height": 100
                            }
                        ]
                    },
                    {
                        "page": 2,
                        "md": "# Third page",
                        "images": [
                            {
                                "name": "page_2.jpg",
                                "width": 595,
                                "height": 842,
                                "type": "full_page_screenshot"
                            }
                        ]
                    }
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/parsing/job/job-42/result/image/img_p1_1.png"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(png_bytes.as_slice()),
            )
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/parsing/job/job-42/result/image/page_2.jpg"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg")
                    .set_body_bytes(jpeg_bytes.as_slice()),
            )
            .expect(1)
            .mount(&server)
            .await;

        let converter = LlamaParse::new("test-key")
            .with_base_url(server.uri())
            .with_tier("agentic")
            .with_retry(fast_retry())
            .with_poll(fast_poll());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME).with_name("sample.pdf");
        let req = Request::pages("2-3").unwrap();
        let doc = convert(&converter, src, &req).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let upload_body = String::from_utf8_lossy(&requests[0].body);
        assert!(upload_body.contains("name=\"target_pages\"\r\n\r\n1-2"));
        assert!(upload_body.contains("name=\"tier\"\r\n\r\nagentic"));
        assert!(upload_body.contains("name=\"version\"\r\n\r\nlatest"));

        assert_eq!(doc.unit, PageUnit::PdfPage);
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].number, 2);
        assert_eq!(doc.pages[0].markdown, "# Second page\n\n![fig](img-0.png)");
        assert_eq!(doc.pages[1].number, 3);
        assert_eq!(doc.pages[1].markdown, "# Third page\n\n![img-1](img-1.jpg)");

        assert_eq!(doc.images.len(), 2);
        assert_eq!(doc.images[0].id, "img-0");
        assert_eq!(doc.images[0].page, Some(2));
        assert_eq!(doc.images[0].mime_type, "image/png");
        assert_eq!(doc.images[0].data, Bytes::from_static(png_bytes));

        assert_eq!(doc.images[1].id, "img-1");
        assert_eq!(doc.images[1].page, Some(3));
        assert_eq!(doc.images[1].mime_type, "image/jpeg");
        assert_eq!(doc.images[1].data, Bytes::from_static(jpeg_bytes));
    }

    #[tokio::test]
    async fn job_error_status_returns_backend_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/api/v1/parsing/upload"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "job-fail"
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/parsing/job/job-fail"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ERROR",
                "error_message": "corrupted document"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let converter = LlamaParse::new("test-key")
            .with_base_url(server.uri())
            .with_retry(fast_retry())
            .with_poll(fast_poll());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME);
        let err = convert(&converter, src, &Request::default())
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            Error::Backend { ref message, .. } if message.contains("corrupted document")
        ));
    }
}
