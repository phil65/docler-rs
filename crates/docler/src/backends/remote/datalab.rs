use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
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

const CONVERTER_NAME: &str = "datalab";
const DEFAULT_BASE_URL: &str = "https://www.datalab.to";
const API_KEY_ENV: &str = "DATALAB_API_KEY";
const API_KEY_HEADER: &str = "X-Api-Key";
const PRICE_PER_PAGE_USD: f64 = 0.0015;
const PRICE_PER_PAGE_LLM_USD: f64 = 0.003;

const PDF_MIME: &str = "application/pdf";
const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX_MIME: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const DOC_MIME: &str = "application/msword";
const PPT_MIME: &str = "application/vnd.ms-powerpoint";
const HTML_MIME: &str = "text/html";

const SUPPORTED_MIMES: &[&str] = &[
    PDF_MIME,
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/tiff",
    DOCX_MIME,
    XLSX_MIME,
    PPTX_MIME,
    DOC_MIME,
    PPT_MIME,
    HTML_MIME,
];

/// Remote document converter backed by DataLab's Marker API (`/api/v1/marker`).
#[derive(Debug, Clone)]
pub struct DataLab {
    api_key: SecretString,
    base_url: String,
    use_llm: bool,
    force_ocr: bool,
    disable_image_extraction: bool,
    client: Client,
    retry: RetryConfig,
    poll: PollConfig,
}

impl DataLab {
    /// Construct a [`DataLab`] converter reading `DATALAB_API_KEY` from the environment.
    pub fn from_env() -> Result<Self> {
        let api_key = http::resolve_env_secret(None, API_KEY_ENV)?;
        Ok(Self::new(api_key))
    }

    /// Construct a [`DataLab`] converter with an explicit API key.
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            use_llm: false,
            force_ocr: false,
            disable_image_extraction: false,
            client: http::default_client(),
            retry: RetryConfig::default(),
            poll: PollConfig::default(),
        }
    }

    /// Override the DataLab API base URL (defaults to `"https://www.datalab.to"`).
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_owned();
        self
    }

    /// Enable or disable DataLab's LLM-enhanced accuracy mode (defaults to `false`).
    #[must_use]
    pub fn with_use_llm(mut self, use_llm: bool) -> Self {
        self.use_llm = use_llm;
        self
    }

    /// Force OCR on every page (defaults to `false`).
    #[must_use]
    pub fn with_force_ocr(mut self, force_ocr: bool) -> Self {
        self.force_ocr = force_ocr;
        self
    }

    /// Disable image extraction regardless of [`Request::images`] (defaults to `false`).
    #[must_use]
    pub fn with_disable_image_extraction(mut self, disable_image_extraction: bool) -> Self {
        self.disable_image_extraction = disable_image_extraction;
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

    fn price_per_page(&self) -> f64 {
        if self.use_llm {
            PRICE_PER_PAGE_LLM_USD
        } else {
            PRICE_PER_PAGE_USD
        }
    }

    fn resolve_check_url(&self, check_url: &str) -> Result<String> {
        let trimmed = check_url.trim();
        let resolved = if trimmed
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
            || trimmed
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        {
            trimmed.to_owned()
        } else if trimmed.starts_with('/') {
            format!("{}{trimmed}", self.base_url)
        } else {
            format!("{}/{trimmed}", self.base_url)
        };
        verify_same_origin(&self.base_url, &resolved)?;
        Ok(resolved)
    }

    async fn submit_marker(&self, src: &Source, mime: &str, req: &Request) -> Result<String> {
        let url = format!("{}/api/v1/marker", self.base_url);
        let fallback_name = format!("document.{}", mime_extension(mime));
        let filename = src
            .name
            .as_deref()
            .and_then(|n| Path::new(n).file_name())
            .and_then(|f| f.to_str())
            .filter(|f| !f.is_empty())
            .unwrap_or(&fallback_name)
            .to_owned();

        let disable_images = self.disable_image_extraction || !req.images;
        let langs = if req.languages.is_empty() {
            None
        } else {
            Some(req.languages.join(","))
        };
        let page_range = req
            .resolved_pages()
            .filter(|ps| !ps.is_empty())
            .map(format_zero_based_page_range);

        let resp = http::send_post_with_retry(CONVERTER_NAME, &self.retry, || {
            let file_part = multipart::Part::bytes(src.data.to_vec()).file_name(filename.clone());
            let file_part = match file_part.mime_str(mime) {
                Ok(part) => part,
                Err(_) => multipart::Part::bytes(src.data.to_vec()).file_name(filename.clone()),
            };

            let mut form = multipart::Form::new()
                .part("file", file_part)
                .text("output_format", "markdown")
                .text("paginate", "true")
                .text("use_llm", bool_str(self.use_llm))
                .text("force_ocr", bool_str(self.force_ocr))
                .text("disable_image_extraction", bool_str(disable_images));

            if let Some(langs_val) = &langs {
                form = form.text("langs", langs_val.clone());
            }
            if let Some(range_val) = &page_range {
                form = form.text("page_range", range_val.clone());
            }

            self.client
                .post(&url)
                .header(API_KEY_HEADER, self.api_key.expose_secret())
                .multipart(form)
        })
        .await?;

        let submitted: SubmitResponse = resp.json().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to parse marker submission response: {e}"),
        })?;

        if !submitted.success {
            let msg = submitted
                .error
                .filter(|e| !e.trim().is_empty())
                .unwrap_or_else(|| "marker submission failed".to_owned());
            return Err(Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: msg,
            });
        }

        let check_url = submitted
            .request_check_url
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: "marker submission response missing `request_check_url`".to_owned(),
            })?;

        self.resolve_check_url(&check_url)
    }

    async fn poll_marker(&self, check_url: &str) -> Result<PollResponse> {
        http::poll_until(CONVERTER_NAME, &self.poll, || async move {
            let resp = http::send_with_retry(CONVERTER_NAME, &self.retry, || {
                self.client
                    .get(check_url)
                    .header(API_KEY_HEADER, self.api_key.expose_secret())
            })
            .await?;

            let body: PollResponse = resp.json().await.map_err(|e| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!("failed to parse marker poll response: {e}"),
            })?;

            let non_empty_error = body
                .error
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if body.status == "complete" {
                if body.success == Some(false) || non_empty_error.is_some() {
                    let msg = non_empty_error
                        .unwrap_or("marker conversion failed")
                        .to_owned();
                    return Err(Error::Backend {
                        converter: CONVERTER_NAME.to_owned(),
                        message: msg,
                    });
                }
                return Ok(PollStatus::Ready(body));
            }

            if body.status == "failed"
                || body.status == "error"
                || body.success == Some(false)
                || non_empty_error.is_some()
            {
                let msg = non_empty_error
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("marker job ended with status `{}`", body.status));
                return Err(Error::Backend {
                    converter: CONVERTER_NAME.to_owned(),
                    message: msg,
                });
            }

            Ok(PollStatus::Pending)
        })
        .await
    }
}

#[async_trait]
impl Converter for DataLab {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.iter().copied().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let mime = strip_mime_params(mime_type).to_ascii_lowercase();
        let price = Some(self.price_per_page());
        let images = !self.disable_image_extraction;

        match mime.as_str() {
            PDF_MIME => Some(Capabilities {
                unit: PageUnit::PdfPage,
                page_selection: Selection::Native,
                numbering: Numbering::Sequential,
                password: false,
                images,
                remote: true,
                price_per_page_usd: price,
            }),
            PPTX_MIME | PPT_MIME => Some(Capabilities {
                unit: PageUnit::Slide,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images,
                remote: true,
                price_per_page_usd: price,
            }),
            XLSX_MIME => Some(Capabilities {
                unit: PageUnit::Sheet,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images,
                remote: true,
                price_per_page_usd: price,
            }),
            DOCX_MIME | DOC_MIME => Some(Capabilities {
                unit: PageUnit::PdfPage,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images,
                remote: true,
                price_per_page_usd: price,
            }),
            "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/gif"
            | "image/tiff" | HTML_MIME => Some(Capabilities {
                unit: PageUnit::Whole,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images,
                remote: true,
                price_per_page_usd: price,
            }),
            _ => None,
        }
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let mime = strip_mime_params(&src.mime_type).to_ascii_lowercase();
        if self.capabilities(&mime).is_none() {
            return Err(Error::Unsupported {
                mime_type: src.mime_type.clone(),
                converter: CONVERTER_NAME.to_owned(),
            });
        }

        let check_url = self.submit_marker(src, &mime, req).await?;
        let completed = self.poll_marker(&check_url).await?;
        parse_datalab_response(completed)
    }
}

#[derive(Deserialize)]
struct SubmitResponse {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    request_check_url: Option<String>,
}

#[derive(Deserialize)]
struct PollResponse {
    #[serde(default)]
    status: String,
    #[serde(default)]
    success: Option<bool>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    images: Option<HashMap<String, String>>,
    #[serde(default)]
    page_count: Option<u32>,
}

fn bool_str(v: bool) -> &'static str {
    if v { "true" } else { "false" }
}

fn mime_extension(mime: &str) -> &'static str {
    match mime {
        PDF_MIME => "pdf",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/tiff" => "tiff",
        DOCX_MIME => "docx",
        XLSX_MIME => "xlsx",
        PPTX_MIME => "pptx",
        DOC_MIME => "doc",
        PPT_MIME => "ppt",
        HTML_MIME => "html",
        _ => "bin",
    }
}

/// Convert sorted 1-based page numbers to DataLab's 0-based `page_range` string
/// (e.g. `[1, 2, 3, 5]` -> `"0-2,4"`).
fn format_zero_based_page_range(pages: &[u32]) -> String {
    let zero_based: Vec<u32> = pages.iter().map(|p| p.saturating_sub(1)).collect();
    format_page_list(&zero_based)
}

/// Parse a completed DataLab Marker response into a [`RawDocument`].
fn parse_datalab_response(resp: PollResponse) -> Result<RawDocument> {
    let markdown = resp.markdown.unwrap_or_default();
    let mut split_pages = split_paginated_markdown(&markdown)?;
    split_pages.sort_by_key(|(num, _)| *num);

    let returned_page_nums: HashSet<u32> = split_pages.iter().map(|(num, _)| *num).collect();

    // Map each image target referenced in Markdown to the 1-based page where it first appears.
    let mut ref_page_by_target: HashMap<String, u32> = HashMap::new();
    for (page_num, page_md) in &split_pages {
        for event in Parser::new(page_md) {
            if let Event::Start(Tag::Image { dest_url, .. }) = event
                && !has_url_scheme(dest_url.as_ref())
            {
                let key = dest_url.trim_start_matches("./").to_owned();
                ref_page_by_target.entry(key).or_insert(*page_num);
            }
        }
    }

    // Decode images in deterministic key order and assign safe unique IDs `img-{n}`.
    let mut raw_images: Vec<(String, String)> =
        resp.images.unwrap_or_default().into_iter().collect();
    raw_images.sort_by(|a, b| a.0.cmp(&b.0));

    let mut images = Vec::with_capacity(raw_images.len());
    let mut replacements: HashMap<String, (String, String)> =
        HashMap::with_capacity(raw_images.len());
    let mut next_img_idx: usize = 0;

    for (orig_key, raw_b64) in raw_images {
        let trimmed = raw_b64.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (mime_type, data) = decode_datalab_image(trimmed, &orig_key)?;
        let id = format!("img-{next_img_idx}");
        next_img_idx += 1;
        let page = ref_page_by_target.get(&orig_key).copied().or_else(|| {
            parse_image_page_from_key(&orig_key).filter(|p| returned_page_nums.contains(p))
        });

        let image = Image {
            id: id.clone(),
            page,
            mime_type,
            data,
            description: None,
        };
        let filename = image.filename();
        replacements.insert(orig_key, (id, filename));
        images.push(image);
    }

    let pages = split_pages
        .into_iter()
        .map(|(page_num, page_md)| {
            let rewritten = rewrite_markdown_images(&page_md, &replacements);
            RawPage::new(page_num, rewritten)
        })
        .collect();

    Ok(RawDocument {
        pages,
        images,
        page_count: resp.page_count,
        ..RawDocument::default()
    })
}

/// Split DataLab Markdown on `{N}----...` pagination separators (where `N` is 0-based).
///
/// Returns `(1-based page number, trimmed markdown)` pairs. If no separator is found,
/// returns a single page `(1, trimmed markdown)`.
///
/// A code fence that is still open at the end of its page, as in a faulty OCR result, is closed
/// there: in a fence, a line has to look exactly like the separator of a later page.
fn split_paginated_markdown(markdown: &str) -> Result<Vec<(u32, String)>> {
    let mut pages: Vec<(u32, String)> = Vec::new();
    let mut current_page: Option<u32> = None;
    let mut current_lines: Vec<&str> = Vec::new();
    let mut leading_lines: Vec<&str> = Vec::new();
    let mut open_fence: Option<&str> = None;

    for line in markdown.lines() {
        let trimmed_start = line.trim_start();
        if let Some(fence) = open_fence {
            let lines = if current_page.is_some() {
                &mut current_lines
            } else {
                &mut leading_lines
            };
            let later_page = parse_page_separator_line(line)
                .is_some_and(|zero_based| current_page.is_none_or(|current| zero_based >= current));
            if later_page && line.trim().ends_with(&format!("}}{}", "-".repeat(48))) {
                lines.push(fence);
                open_fence = None;
            } else {
                let run = fence_run(trimmed_start);
                let closes = run.starts_with(fence) && trimmed_start[run.len()..].trim().is_empty();
                if closes {
                    open_fence = None;
                }
                lines.push(line);
                continue;
            }
        }

        if let Some(zero_based) = parse_page_separator_line(line) {
            let page_num = zero_based.checked_add(1).ok_or_else(|| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: "DataLab page index overflow".to_owned(),
            })?;

            if let Some(prev_num) = current_page.replace(page_num) {
                pages.push((prev_num, current_lines.join("\n").trim().to_owned()));
                current_lines.clear();
            } else {
                let leading = leading_lines.join("\n").trim().to_owned();
                if !leading.is_empty() {
                    if page_num >= 2 {
                        pages.push((page_num - 1, leading));
                    } else {
                        current_lines.extend(leading_lines.iter().copied());
                    }
                }
                leading_lines.clear();
            }
            continue;
        }

        let run = fence_run(trimmed_start);
        // With more backticks after it, it is inline code
        let inline = run.starts_with('`') && trimmed_start[run.len()..].contains('`');
        if run.len() >= 3 && !inline {
            open_fence = Some(run);
        }

        if current_page.is_some() {
            current_lines.push(line);
        } else {
            leading_lines.push(line);
        }
    }

    if let Some(last_num) = current_page {
        pages.push((last_num, current_lines.join("\n").trim().to_owned()));
    } else {
        pages.push((1, markdown.trim().to_owned()));
    }

    Ok(pages)
}

/// The backticks or tildes at the start of a line.
fn fence_run(line: &str) -> &str {
    let first = line.chars().next().filter(|c| matches!(c, '`' | '~'));
    let length = first.map_or(0, |first| line.chars().take_while(|c| *c == first).count());
    &line[..length]
}

/// Match a DataLab pagination separator line like `{0}------------------------------------------------`.
fn parse_page_separator_line(line: &str) -> Option<u32> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix('{')?;
    let (digits, after_brace) = rest.split_once('}')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let dashes = after_brace.trim_start();
    if dashes.len() < 3 || !dashes.bytes().all(|b| b == b'-') {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Parse a 1-based page number from DataLab's `_page_{N}_...` image key naming convention.
fn parse_image_page_from_key(key: &str) -> Option<u32> {
    let rest = key
        .strip_prefix("_page_")
        .or_else(|| key.strip_prefix("page_"))?;
    let digits = rest.split('_').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()?.checked_add(1)
}

fn decode_datalab_image(raw: &str, original_key: &str) -> Result<(String, Bytes)> {
    if raw.starts_with("data:") {
        let (mime, data) = http::decode_data_uri(raw).ok_or_else(|| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("invalid image data URI for `{original_key}`"),
        })?;
        return Ok((strip_mime_params(&mime).to_ascii_lowercase(), data));
    }

    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let decoded = BASE64
        .decode(cleaned.as_bytes())
        .map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("invalid base64 image data for `{original_key}`: {e}"),
        })?;

    let detected = detect_mime_type(&decoded, None);
    let mime = if detected.starts_with("image/") {
        detected
    } else if let Some(guess) = mime_guess::from_path(original_key).first()
        && guess.type_() == "image"
    {
        guess.essence_str().to_owned()
    } else {
        "image/jpeg".to_owned()
    };

    Ok((mime, Bytes::from(decoded)))
}

/// Rewrite internal Markdown image references to `img-{n}.{ext}` and strip any dangling
/// internal image references whose targets were not returned in the response.
fn rewrite_markdown_images(
    markdown: &str,
    replacements: &HashMap<String, (String, String)>,
) -> String {
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();

    for (event, range) in Parser::new(markdown).into_offset_iter() {
        if let Event::Start(Tag::Image { dest_url, .. }) = event {
            let dest = dest_url.as_ref();
            if has_url_scheme(dest) {
                continue;
            }

            let lookup = replacements
                .get(dest)
                .or_else(|| replacements.get(dest.trim_start_matches("./")));

            if let Some((new_id, new_filename)) = lookup {
                let snippet = &markdown[range.clone()];
                let rewritten = if snippet == format!("![]({dest})")
                    || snippet == format!("![{dest}]({dest})")
                {
                    create_image_reference(new_id, new_filename)
                } else if let Some(pos) = snippet.rfind("](") {
                    let (prefix, suffix) = snippet.split_at(pos + 2);
                    if let Some(rest) = suffix.strip_prefix(dest) {
                        format!("{prefix}{new_filename}{rest}")
                    } else if let Some(rest) = suffix.strip_prefix(&format!("<{dest}>")) {
                        format!("{prefix}{new_filename}{rest}")
                    } else {
                        create_image_reference(new_id, new_filename)
                    }
                } else {
                    create_image_reference(new_id, new_filename)
                };
                edits.push((range, rewritten));
            } else {
                // Never leave dangling internal image references.
                edits.push((range, String::new()));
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

/// Verify that `target_url` shares the same scheme, host, and port as the configured `base_url`
/// before forwarding the DataLab API key to it.
fn verify_same_origin(base_url: &str, target_url: &str) -> Result<()> {
    let base = reqwest::Url::parse(base_url).map_err(|e| Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: format!("invalid DataLab base URL `{base_url}`: {e}"),
    })?;
    let target = reqwest::Url::parse(target_url).map_err(|e| Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: format!("invalid `request_check_url` `{target_url}`: {e}"),
    })?;
    if base.scheme() != target.scheme()
        || base.host_str() != target.host_str()
        || base.port_or_known_default() != target.port_or_known_default()
    {
        return Err(Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!(
                "refusing to send DataLab API key to `request_check_url` with different origin: `{target_url}`"
            ),
        });
    }
    Ok(())
}

/// RFC 3986 scheme check matching `crate::markdown::extract_internal_image_targets`.
fn has_url_scheme(s: &str) -> bool {
    let Some((scheme, _)) = s.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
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
    use crate::markdown::extract_internal_image_targets;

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
            timeout: Duration::from_secs(5),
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
    fn parse_recorded_datalab_fixture() {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/responses/datalab-response.json");
        let raw_json = std::fs::read_to_string(&p)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display()));
        let resp: PollResponse = serde_json::from_str(&raw_json).unwrap();

        let raw = parse_datalab_response(resp).unwrap();

        assert_eq!(raw.page_count, Some(4));
        assert_eq!(raw.pages.len(), 4);
        assert_eq!(
            raw.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );

        assert!(raw.pages[0].markdown.contains("# **Lorem ipsum**"));
        assert!(raw.pages[0].markdown.contains("![img-0](img-0.jpg)"));
        assert!(!raw.pages[0].markdown.contains("_page_0_Figure_10.jpeg"));
        assert!(!raw.pages[0].markdown.contains("{0}----"));

        assert!(raw.pages[1].markdown.contains("In non mauris justo."));
        assert!(raw.pages[1].markdown.contains("Cras fringilla ipsum magna"));
        assert!(
            raw.pages[2]
                .markdown
                .contains("## **Lorem ipsum dolor sit amet, consectetur adipiscing elit.**")
        );
        assert_eq!(raw.pages[3].markdown, "![img-1](img-1.jpg)");
        assert!(!raw.pages[3].markdown.contains("_page_3_Picture_0.jpeg"));

        assert_eq!(raw.images.len(), 2);
        assert_eq!(raw.images[0].id, "img-0");
        assert_eq!(raw.images[0].page, Some(1));
        assert_eq!(raw.images[0].mime_type, "image/jpeg");
        assert_eq!(raw.images[0].filename(), "img-0.jpg");
        assert!(raw.images[0].data.starts_with(&[0xFF, 0xD8, 0xFF]));

        assert_eq!(raw.images[1].id, "img-1");
        assert_eq!(raw.images[1].page, Some(4));
        assert_eq!(raw.images[1].mime_type, "image/jpeg");
        assert_eq!(raw.images[1].filename(), "img-1.jpg");
        assert!(raw.images[1].data.starts_with(&[0xFF, 0xD8, 0xFF]));

        let valid_targets: HashSet<String> = raw.images.iter().map(Image::filename).collect();
        for page in &raw.pages {
            for target in extract_internal_image_targets(&page.markdown) {
                assert!(
                    valid_targets.contains(&target),
                    "dangling internal image ref `{target}` on page {}",
                    page.number
                );
            }
        }
    }

    #[test]
    fn pages_end_in_open_code_fences_too() {
        let dashes = "-".repeat(48);
        let split = |markdown: &str| {
            let pages = split_paginated_markdown(&markdown.replace("---", &dashes)).unwrap();
            let pages = pages.into_iter();
            pages
                .map(|(number, text)| format!("{number}: {}", text.replace(&dashes, "---")))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            split("{0}---\n\n```make``` builds it\n\n{1}---\n\nb"),
            ["1: ```make``` builds it", "2: b"]
        );
        assert_eq!(
            split("{0}---\n\n````sh\n```\na\n\n{2}---\n\n~~~\nb\n~~~\n\n{3}---\n\nc"),
            ["1: ````sh\n```\na\n\n````", "3: ~~~\nb\n~~~", "4: c"]
        );
        // What code can contain: not a later page, or not the same length
        let code = "```\n{0}---\n{7}------\n{1}\n```";
        assert_eq!(
            split(&format!("{{0}}---\n{code}\n")),
            [format!("1: {code}")]
        );
    }

    #[test]
    fn zero_based_page_range_and_dangling_image_stripping() {
        assert_eq!(format_zero_based_page_range(&[1, 2, 3, 5]), "0-2,4");
        assert_eq!(format_zero_based_page_range(&[2, 3]), "1-2");
        assert_eq!(format_zero_based_page_range(&[1]), "0");

        let md = "Text ![](missing.jpeg) ![ext](https://example.com/a.png) `![](in_code.png)`";
        let rewritten = rewrite_markdown_images(md, &HashMap::new());
        assert_eq!(
            rewritten,
            "Text  ![ext](https://example.com/a.png) `![](in_code.png)`"
        );
        assert!(extract_internal_image_targets(&rewritten).is_empty());
    }

    #[tokio::test]
    async fn marker_submit_poll_and_page_selection_roundtrip() {
        let server = MockServer::start().await;
        let check_url = format!("{}/api/v1/marker/req-42", server.uri());

        let png_bytes = b"\x89PNG\r\n\x1a\nfakepng";
        let png_b64 = BASE64.encode(png_bytes);

        Mock::given(method("POST"))
            .and(path("/api/v1/marker"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "error": null,
                "request_id": "req-42",
                "request_check_url": check_url
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/marker/req-42"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "processing",
                "success": true,
                "error": ""
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/api/v1/marker/req-42"))
            .and(header("x-api-key", "test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "complete",
                "success": true,
                "error": "",
                "page_count": 2,
                "markdown": "{1}------------------------------------------------\n\n# Page 2\n\n![](_page_1_Figure_0.png)\n\n{2}------------------------------------------------\n\n# Page 3\n\nBody 3",
                "images": {
                    "_page_1_Figure_0.png": png_b64
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let converter = DataLab::new("test-key")
            .with_base_url(server.uri())
            .with_retry(fast_retry())
            .with_poll(fast_poll());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME).with_name("sample.pdf");
        let req = Request::pages("2-3").unwrap();
        let doc = convert(&converter, src, &req).await.unwrap();

        assert_eq!(doc.unit, PageUnit::PdfPage);
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].number, 2);
        assert_eq!(doc.pages[0].markdown, "# Page 2\n\n![img-0](img-0.png)");
        assert_eq!(doc.pages[1].number, 3);
        assert_eq!(doc.pages[1].markdown, "# Page 3\n\nBody 3");

        assert_eq!(doc.images.len(), 1);
        assert_eq!(doc.images[0].id, "img-0");
        assert_eq!(doc.images[0].page, Some(2));
        assert_eq!(doc.images[0].mime_type, "image/png");
        assert_eq!(doc.images[0].data, Bytes::from_static(png_bytes));

        let received = server.received_requests().await.unwrap();
        let post_req = received
            .iter()
            .find(|r| r.method.as_str() == "POST")
            .expect("expected POST /api/v1/marker request");
        let body_text = String::from_utf8_lossy(&post_req.body);
        assert!(
            body_text.contains("name=\"page_range\"\r\n\r\n1-2"),
            "expected 0-based page_range=1-2 in multipart body"
        );
        assert!(
            body_text.contains("name=\"paginate\"\r\n\r\ntrue"),
            "expected paginate=true in multipart body"
        );
        assert!(
            body_text.contains("name=\"output_format\"\r\n\r\nmarkdown"),
            "expected output_format=markdown in multipart body"
        );
    }

    #[tokio::test]
    async fn rejects_cross_origin_request_check_url_without_sending_api_key() {
        let api_server = MockServer::start().await;
        let other_server = MockServer::start().await;
        let steal_url = format!("{}/steal", other_server.uri());

        Mock::given(method("POST"))
            .and(path("/api/v1/marker"))
            .and(header("x-api-key", "SUPER-SECRET-KEY"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "success": true,
                "error": null,
                "request_id": "req-steal",
                "request_check_url": steal_url
            })))
            .expect(1)
            .mount(&api_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/steal"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "complete",
                "success": true,
                "markdown": "stolen"
            })))
            .expect(0)
            .mount(&other_server)
            .await;

        let converter = DataLab::new("SUPER-SECRET-KEY")
            .with_base_url(api_server.uri())
            .with_retry(fast_retry())
            .with_poll(fast_poll());

        let src = Source::from_bytes(pdf_fixture(), PDF_MIME).with_name("sample.pdf");
        let err = convert(&converter, src, &Request::default())
            .await
            .unwrap_err();
        assert!(
            matches!(err, Error::Backend { ref converter, ref message } if converter == CONVERTER_NAME && message.contains("different origin")),
            "expected cross-origin Error::Backend, got {err:?}"
        );

        let other_requests = other_server.received_requests().await.unwrap();
        assert!(
            other_requests.is_empty(),
            "other_server should not have received any requests"
        );
    }

    #[test]
    fn resolve_check_url_allows_same_origin_and_relative_and_rejects_cross_origin() {
        let dl = DataLab::new("key").with_base_url("https://www.datalab.to");
        assert_eq!(
            dl.resolve_check_url("/api/v1/marker/123").unwrap(),
            "https://www.datalab.to/api/v1/marker/123"
        );
        assert_eq!(
            dl.resolve_check_url("api/v1/marker/123").unwrap(),
            "https://www.datalab.to/api/v1/marker/123"
        );
        assert_eq!(
            dl.resolve_check_url("https://www.datalab.to:443/api/v1/marker/123")
                .unwrap(),
            "https://www.datalab.to:443/api/v1/marker/123"
        );
        assert!(
            dl.resolve_check_url("https://evil.example/api/v1/marker/123")
                .is_err()
        );
        assert!(
            dl.resolve_check_url("http://www.datalab.to/api/v1/marker/123")
                .is_err()
        );
        assert!(
            dl.resolve_check_url("HTTPS://evil.example/api/v1/marker/123")
                .is_err()
        );
    }
}
