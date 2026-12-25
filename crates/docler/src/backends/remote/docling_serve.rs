use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use async_trait::async_trait;
use reqwest::Client;
use reqwest::multipart::{Form, Part};
use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Map, Value};

use crate::backends::remote::http::{
    RetryConfig, decode_data_uri, default_client, send_post_with_retry,
};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::create_image_reference;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "docling_serve";
const DEFAULT_ENDPOINT: &str = "http://localhost:5001";
const CONVERT_FILE_PATH: &str = "/v1/convert/file";
const PAGE_BREAK_PLACEHOLDER: &str = "<!-- docler_split -->";

const PDF_MIME: &str = "application/pdf";
const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX_MIME: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const HTML_MIME: &str = "text/html";
const PNG_MIME: &str = "image/png";
const JPEG_MIME: &str = "image/jpeg";
const TIFF_MIME: &str = "image/tiff";
const BMP_MIME: &str = "image/bmp";
const WEBP_MIME: &str = "image/webp";

const SUPPORTED_MIMES: &[&str] = &[
    PDF_MIME, DOCX_MIME, XLSX_MIME, PPTX_MIME, HTML_MIME, PNG_MIME, JPEG_MIME, TIFF_MIME, BMP_MIME,
    WEBP_MIME,
];

/// Remote document converter backed by a `docling-serve` v1 HTTP service
/// (`POST /v1/convert/file`).
///
/// Uses [`Selection::None`] and [`Numbering::Sequential`] for PDFs so the `docler` pipeline
/// slices arbitrary (including disjoint, e.g. `"1,3,5"`) page selections locally with `lopdf`
/// before uploading; `docling-serve`'s native `page_range` only supports a single contiguous span.
///
/// Asks for docling's JSON besides the Markdown: page breaks are only between pages with content,
/// and the JSON tells which pages those are.
///
/// A page that docling failed on is an error. What docling reports about pages it has text of is
/// in [`DocumentMetadata::extra`](crate::DocumentMetadata::extra) as `errors`, where `page_no`
/// counts the pages that were sent.
#[derive(Debug, Clone)]
pub struct DoclingServe {
    endpoint: String,
    api_key: Option<SecretString>,
    ocr_engine: Option<String>,
    do_ocr: bool,
    do_table_structure: bool,
    image_export_mode: Option<String>,
    client: Client,
    retry: RetryConfig,
}

impl Default for DoclingServe {
    fn default() -> Self {
        Self::new(DEFAULT_ENDPOINT)
    }
}

impl DoclingServe {
    /// Create a [`DoclingServe`] converter targeting `endpoint` (e.g. `"http://localhost:5001"`).
    #[must_use]
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into().trim_end_matches('/').to_owned(),
            api_key: None,
            ocr_engine: None,
            do_ocr: true,
            do_table_structure: true,
            image_export_mode: None,
            client: default_client(),
            retry: RetryConfig::default(),
        }
    }

    /// Set an optional API key sent in the `X-Api-Key` header.
    #[must_use]
    pub fn with_api_key(mut self, api_key: impl Into<SecretString>) -> Self {
        self.api_key = Some(api_key.into());
        self
    }

    /// Set the OCR engine / preset name sent in the `ocr_engine` form field.
    #[must_use]
    pub fn with_ocr_engine(mut self, ocr_engine: impl Into<String>) -> Self {
        self.ocr_engine = Some(ocr_engine.into());
        self
    }

    /// Enable or disable OCR (`do_ocr`, default `true`).
    #[must_use]
    pub fn with_do_ocr(mut self, do_ocr: bool) -> Self {
        self.do_ocr = do_ocr;
        self
    }

    /// Enable or disable table structure extraction (`do_table_structure`, default `true`).
    #[must_use]
    pub fn with_do_table_structure(mut self, do_table_structure: bool) -> Self {
        self.do_table_structure = do_table_structure;
        self
    }

    /// Override the `image_export_mode` form field. When unset, defaults to `"embedded"` when
    /// `Request::images` is `true` and `"placeholder"` otherwise.
    #[must_use]
    pub fn with_image_export_mode(mut self, mode: impl Into<String>) -> Self {
        self.image_export_mode = Some(mode.into());
        self
    }

    /// Use a custom [`reqwest::Client`].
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
impl Converter for DoclingServe {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.iter().copied().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let unit = match mime_type {
            PDF_MIME => PageUnit::PdfPage,
            PPTX_MIME => PageUnit::Slide,
            XLSX_MIME => PageUnit::Sheet,
            DOCX_MIME => PageUnit::ExplicitBreak,
            HTML_MIME | PNG_MIME | JPEG_MIME | TIFF_MIME | BMP_MIME | WEBP_MIME => PageUnit::Whole,
            _ => return None,
        };

        // `docling-serve` only supports a single contiguous `page_range` `(start, end)`, not
        // arbitrary disjoint sets like `"1,3,5"`. Declaring `Selection::None` lets the pipeline
        // slice PDFs cleanly with `lopdf` for every selection, and `Numbering::Sequential`
        // renumbers the 1..=k split pages back to their true source page numbers.
        Some(Capabilities {
            unit,
            page_selection: Selection::None,
            numbering: Numbering::Sequential,
            password: false,
            images: true,
            remote: true,
            price_per_page_usd: None,
        })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let mime = strip_mime_params(&src.mime_type).to_ascii_lowercase();
        let filename = upload_filename(src.name.as_deref(), &mime);
        let url = format!("{}{}", self.endpoint, CONVERT_FILE_PATH);
        let image_export_mode = self.image_export_mode.as_deref().unwrap_or(if req.images {
            "embedded"
        } else {
            "placeholder"
        });

        let resp = send_post_with_retry(CONVERTER_NAME, &self.retry, || {
            let file_part = Part::bytes(src.data.to_vec())
                .file_name(filename.clone())
                .mime_str(&mime)
                .expect("normalized supported MIME type is valid");

            let mut form = Form::new()
                .part("files", file_part)
                .text("to_formats", "md")
                .text("to_formats", "json")
                .text("do_ocr", self.do_ocr.to_string())
                .text("do_table_structure", self.do_table_structure.to_string())
                .text("image_export_mode", image_export_mode.to_owned())
                .text("md_page_break_placeholder", PAGE_BREAK_PLACEHOLDER);

            if let Some(ref engine) = self.ocr_engine {
                form = form.text("ocr_engine", engine.clone());
            }
            for lang in &req.languages {
                form = form.text("ocr_lang", lang.clone());
            }

            let mut builder = self.client.post(&url).multipart(form);
            if let Some(ref key) = self.api_key {
                builder = builder.header("X-Api-Key", key.expose_secret());
            }
            builder
        })
        .await?;

        let parsed: ConvertResponse = resp.json().await.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("failed to parse docling-serve JSON response: {e}"),
        })?;

        if !matches!(parsed.status.as_str(), "success" | "partial_success") {
            let detail = format_errors(&parsed.errors);
            let message = if detail.is_empty() {
                format!("conversion failed with status `{}`", parsed.status)
            } else {
                format!(
                    "conversion failed with status `{}`: {detail}",
                    parsed.status
                )
            };
            return Err(Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message,
            });
        }

        let document = parsed.document.unwrap_or_default();
        let md_content = document.md_content.ok_or_else(|| {
            let detail = format_errors(&parsed.errors);
            let message = if detail.is_empty() {
                "response missing `document.md_content`".to_owned()
            } else {
                format!("response missing `document.md_content`: {detail}")
            };
            Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message,
            }
        })?;

        let chunks: Vec<&str> = md_content.split(PAGE_BREAK_PLACEHOLDER).collect();
        let (numbers, page_count) = number_chunks(chunks.len(), document.json_content.as_ref())?;
        let mut images = Vec::new();
        let mut pages: Vec<RawPage> = (1..=page_count).map(|n| RawPage::new(n, "")).collect();
        for (chunk, number) in chunks.into_iter().zip(numbers) {
            let trimmed = chunk.trim();
            pages[number as usize - 1].markdown = if req.images {
                extract_data_uri_images(trimmed, number, &mut images)
            } else {
                trimmed.to_owned()
            };
        }

        let failed = failed_pages(&pages, &parsed.errors);
        if !failed.is_empty() {
            return Err(Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!(
                    "only a part was converted, no text on page {} of those sent: {}",
                    failed.join(", "),
                    format_errors(&parsed.errors)
                ),
            });
        }

        let mut extra = Map::new();
        if !parsed.errors.is_empty() {
            tracing::warn!(
                converter = CONVERTER_NAME,
                errors = format_errors(&parsed.errors),
                "docling reports errors"
            );
            extra.insert("errors".to_owned(), Value::Array(parsed.errors));
        }
        if let Some(timings) = parsed.timings
            && !timings.is_empty()
        {
            extra.insert("timings".to_owned(), Value::Object(timings));
        }
        if let Some(processing_time) = parsed.processing_time {
            extra.insert("processing_time".to_owned(), Value::from(processing_time));
        }

        Ok(RawDocument {
            pages,
            images,
            page_count: Some(page_count),
            extra,
            ..RawDocument::default()
        })
    }
}

#[derive(Debug, Deserialize)]
struct ConvertResponse {
    #[serde(default)]
    status: String,
    #[serde(default)]
    document: Option<ConvertDocument>,
    #[serde(default)]
    errors: Vec<Value>,
    #[serde(default)]
    processing_time: Option<f64>,
    #[serde(default)]
    timings: Option<Map<String, Value>>,
}

#[derive(Debug, Default, Deserialize)]
struct ConvertDocument {
    #[serde(default)]
    md_content: Option<String>,
    #[serde(default, deserialize_with = "docling_document")]
    json_content: Option<DoclingDocument>,
}

/// `None` if the JSON has another shape: that is no reason to lose the Markdown. The pages are
/// only counted then, and for a PDF the pipeline refuses another number than it has.
fn docling_document<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<DoclingDocument>, D::Error> {
    let document = Option::<Value>::deserialize(deserializer)?.map(serde_json::from_value);
    Ok(document.and_then(|document| {
        document
            .inspect_err(|error| tracing::warn!(%error, "unknown shape of docling's JSON"))
            .ok()
    }))
}

/// What the page numbers need of docling's JSON: all of it is 20 times the Markdown.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DoclingDocument {
    body: Item,
    groups: Vec<Item>,
    texts: Vec<Item>,
    pictures: Vec<Item>,
    tables: Vec<Item>,
    key_value_items: Vec<Item>,
    form_items: Vec<Item>,
    field_regions: Vec<Item>,
    field_items: Vec<Item>,
    pages: BTreeMap<u32, IgnoredAny>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Item {
    content_layer: Option<String>,
    prov: Vec<Provenance>,
    children: Vec<Reference>,
    captions: Vec<Reference>,
}

#[derive(Debug, Deserialize)]
struct Provenance {
    page_no: u32,
}

#[derive(Debug, Deserialize)]
struct Reference {
    #[serde(rename = "$ref")]
    target: String,
}

impl DoclingDocument {
    /// The item at a reference like `#/texts/0`.
    fn item(&self, reference: &str) -> Option<&Item> {
        let path = reference.strip_prefix("#/")?;
        let Some((list, index)) = path.split_once('/') else {
            return (path == "body").then_some(&self.body);
        };
        let list = match list {
            "groups" => &self.groups,
            "texts" => &self.texts,
            "pictures" => &self.pictures,
            "tables" => &self.tables,
            "key_value_items" => &self.key_value_items,
            "form_items" => &self.form_items,
            "field_regions" => &self.field_regions,
            "field_items" => &self.field_items,
            _ => return None,
        };
        list.get(index.parse::<usize>().ok()?)
    }

    /// The pages that start with a page break in the Markdown, and the first one with content.
    ///
    /// docling goes through the items in reading order and writes a break before an item that is
    /// on a later page than all before it. So pages without items have no break.
    fn pages_with_breaks(&self) -> Vec<u32> {
        let mut pages: Vec<u32> = Vec::new();
        let mut seen = HashSet::new();
        let mut references = vec!["#/body"];
        while let Some(reference) = references.pop() {
            let item = self.item(reference);
            let Some(item) = item.filter(|_| seen.insert(reference)) else {
                continue;
            };

            // Page headers and footers are in another layer, which is not in the Markdown
            let in_body = item.content_layer.as_ref().is_none_or(|l| l == "body");
            if let Some(&Provenance { page_no }) = item.prov.first()
                && in_body
                && page_no > pages.last().copied().unwrap_or(0)
            {
                pages.push(page_no);
            }

            // Nor is the text in pictures, except for their captions
            let is_picture = reference.starts_with("#/pictures/");
            let children = item.children.iter().map(|child| child.target.as_str());
            let children = children.filter(|child| {
                !is_picture || item.captions.iter().any(|caption| caption.target == *child)
            });
            references.extend(children.rev());
        }
        pages
    }
}

/// Page of each of the `count` parts of the Markdown, and the number of pages.
fn number_chunks(count: usize, document: Option<&DoclingDocument>) -> Result<(Vec<u32>, u32)> {
    let error = |message: String| Error::Contract {
        converter: CONVERTER_NAME.to_owned(),
        message,
    };
    let default = DoclingDocument::default();
    let document = document.unwrap_or(&default);
    let mut numbers = document.pages_with_breaks();
    if numbers.len() != count {
        // The count is enough without pages (HTML, docx) or content, or with a part for each page
        if document.pages.is_empty() || (numbers.is_empty() && count == 1) {
            let count = u32::try_from(count).map_err(|e| error(e.to_string()))?;
            numbers = (1..=count).collect();
        } else if document.pages.len() == count && !document.pages.contains_key(&0) {
            numbers = document.pages.keys().copied().collect();
        } else {
            return Err(error(format!(
                "the Markdown has {count} parts, but content starts on the pages {numbers:?}"
            )));
        }
    }
    let last_listed = document.pages.keys().last().copied();
    let page_count = numbers.last().copied().max(last_listed).unwrap_or(1);
    Ok((numbers, page_count))
}

/// Pages without text that docling may have failed on: they are named in `errors`, or one of these
/// names no page. Without errors, a page is only blank.
fn failed_pages(pages: &[RawPage], errors: &[Value]) -> Vec<String> {
    let failed = |page: &&RawPage| {
        page.markdown.is_empty()
            && errors.iter().any(|error| {
                let number = error.get("page_no").and_then(Value::as_u64);
                number.is_none_or(|number| number == u64::from(page.number))
            })
    };
    let failed = pages.iter().filter(failed);
    failed.map(|page| page.number.to_string()).collect()
}

fn upload_filename(source_name: Option<&str>, mime_type: &str) -> String {
    if let Some(name) = source_name
        && let Some(file_name) = Path::new(name).file_name().and_then(|n| n.to_str())
        && !file_name.is_empty()
    {
        return file_name.to_owned();
    }
    let ext = match mime_type {
        PDF_MIME => "pdf",
        DOCX_MIME => "docx",
        XLSX_MIME => "xlsx",
        PPTX_MIME => "pptx",
        HTML_MIME => "html",
        PNG_MIME => "png",
        JPEG_MIME => "jpg",
        TIFF_MIME => "tiff",
        BMP_MIME => "bmp",
        WEBP_MIME => "webp",
        _ => "bin",
    };
    format!("document.{ext}")
}

fn format_errors(errors: &[Value]) -> String {
    errors
        .iter()
        .map(|err| {
            err.get("error_message")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| err.as_str().map(ToOwned::to_owned))
                .unwrap_or_else(|| err.to_string())
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Extract embedded `![alt](data:image/...;base64,...)` references from `markdown`, appending
/// decoded [`Image`]s with canonical `img-{n}` IDs and rewriting links to `![{id}]({id}.{ext})`.
fn extract_data_uri_images(markdown: &str, page_num: u32, images: &mut Vec<Image>) -> String {
    if !markdown.contains("![") {
        return markdown.to_owned();
    }

    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;

    while let Some(bang_pos) = rest.find("![") {
        out.push_str(&rest[..bang_pos]);
        let after_bang = &rest[bang_pos + 2..];

        let Some(close_bracket) = after_bang.find(']') else {
            out.push_str(&rest[bang_pos..]);
            return out;
        };
        let alt = &after_bang[..close_bracket];
        let after_bracket = &after_bang[close_bracket + 1..];

        if !after_bracket.starts_with('(') {
            out.push_str(&rest[bang_pos..bang_pos + 2 + close_bracket + 1]);
            rest = after_bracket;
            continue;
        }

        let after_paren = &after_bracket[1..];
        let Some(close_paren) = after_paren.find(')') else {
            out.push_str(&rest[bang_pos..]);
            return out;
        };

        let target = after_paren[..close_paren].trim();
        let consumed_len = 2 + close_bracket + 1 + 1 + close_paren + 1;

        if let Some((mime_type, data)) = decode_data_uri(target)
            && mime_type.starts_with("image/")
        {
            let id = format!("img-{}", images.len());
            let description = if alt.trim().is_empty() {
                None
            } else {
                Some(alt.trim().to_owned())
            };
            let img = Image {
                id: id.clone(),
                page: Some(page_num),
                mime_type,
                data,
                description,
            };
            let filename = img.filename();
            images.push(img);
            out.push_str(&create_image_reference(&id, &filename));
        } else {
            out.push_str(&rest[bang_pos..bang_pos + consumed_len]);
        }

        rest = &rest[bang_pos + consumed_len..];
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use bytes::Bytes;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::convert;

    fn fixture(name: &str) -> Vec<u8> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
    }

    fn no_retry() -> RetryConfig {
        RetryConfig {
            max_retries: 0,
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(5),
        }
    }

    #[tokio::test]
    async fn converts_pdf_with_page_breaks_and_embedded_images() {
        let server = MockServer::start().await;
        let png_bytes = b"\x89PNG\r\n\x1a\nfake";
        let png_b64 = BASE64.encode(png_bytes);
        let md = format!(
            "# Page One\n\n![Figure](data:image/png;base64,{png_b64})\n\n{PAGE_BREAK_PLACEHOLDER}\n\n# Page Two\n\nBody text\n\n{PAGE_BREAK_PLACEHOLDER}\n\n# Page Three"
        );

        Mock::given(method("POST"))
            .and(path(CONVERT_FILE_PATH))
            .and(header("X-Api-Key", "test-secret"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "document": {
                    "filename": "sample.pdf",
                    "md_content": md,
                },
                "errors": [],
                "processing_time": 0.25,
                "timings": {"convert": 0.25},
            })))
            .expect(1)
            .mount(&server)
            .await;

        let conv = DoclingServe::new(server.uri())
            .with_api_key("test-secret")
            .with_ocr_engine("rapidocr")
            .with_retry(no_retry());

        let src = Source::from_bytes(fixture("pdf_sample_page_nums.pdf"), PDF_MIME)
            .with_name("sample.pdf");
        let doc = convert(&conv, src, &Request::default()).await.unwrap();

        assert_eq!(doc.metadata.converter, "docling_serve");
        assert_eq!(doc.unit, PageUnit::PdfPage);
        assert_eq!(doc.pages.len(), 3);
        assert_eq!(doc.pages[0].number, 1);
        assert_eq!(doc.pages[0].markdown, "# Page One\n\n![img-0](img-0.png)");
        assert_eq!(doc.pages[1].number, 2);
        assert_eq!(doc.pages[1].markdown, "# Page Two\n\nBody text");

        assert_eq!(doc.images.len(), 1);
        assert_eq!(doc.images[0].id, "img-0");
        assert_eq!(doc.images[0].page, Some(1));
        assert_eq!(doc.images[0].mime_type, "image/png");
        assert_eq!(doc.images[0].data, Bytes::from_static(png_bytes));
        assert_eq!(doc.images[0].description.as_deref(), Some("Figure"));
    }

    #[tokio::test]
    async fn page_selection_slices_and_renumbers_to_source_pages() {
        let server = MockServer::start().await;
        let png_bytes = b"\x89PNG\r\n\x1a\npage3";
        let png_b64 = BASE64.encode(png_bytes);
        let md = format!(
            "Second page text\n\n{PAGE_BREAK_PLACEHOLDER}\n\nThird page text ![Chart](data:image/png;base64,{png_b64})"
        );

        Mock::given(method("POST"))
            .and(path(CONVERT_FILE_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "success",
                "document": {
                    "md_content": md,
                },
                "errors": [],
            })))
            .expect(1)
            .mount(&server)
            .await;

        let conv = DoclingServe::new(server.uri()).with_retry(no_retry());
        let src = Source::from_bytes(fixture("pdf_sample_page_nums.pdf"), PDF_MIME);
        let req = Request::pages("2-3").unwrap();

        let doc = convert(&conv, src, &req).await.unwrap();

        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].number, 2);
        assert_eq!(doc.pages[0].markdown, "Second page text");
        assert_eq!(doc.pages[1].number, 3);
        assert_eq!(doc.pages[1].markdown, "Third page text ![img-0](img-0.png)");
        assert_eq!(doc.images.len(), 1);
        assert_eq!(doc.images[0].page, Some(3));
    }

    /// A `DoclingDocument` with one text on each of `pages`, of `page_count` in the file.
    fn docling_document(pages: &[u32], page_count: u32) -> Value {
        let texts: Vec<Value> = pages
            .iter()
            .map(|page| json!({"content_layer": "body", "prov": [{"page_no": page}]}))
            .collect();
        let children: Vec<Value> = (0..texts.len())
            .map(|index| json!({"$ref": format!("#/texts/{index}")}))
            .collect();
        let listed = (1..=page_count).map(|n| (n.to_string(), json!({"page_no": n})));
        json!({
            "body": {"children": children},
            "texts": texts,
            "pages": listed.collect::<Map<_, _>>(),
        })
    }

    #[tokio::test]
    async fn blank_pages_keep_their_number() {
        for (with_text, expected) in [
            (vec![1, 3], ["A", "", "B"]),
            (vec![2, 3], ["", "A", "B"]),
            (vec![1, 2], ["A", "B", ""]),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path(CONVERT_FILE_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "status": "success",
                    "document": {
                        "md_content": format!("A\n\n{PAGE_BREAK_PLACEHOLDER}\n\nB"),
                        "json_content": docling_document(&with_text, 3),
                    },
                })))
                .mount(&server)
                .await;
            let conv = DoclingServe::new(server.uri()).with_retry(no_retry());
            let src = Source::from_bytes(fixture("pdf_sample_page_nums.pdf"), PDF_MIME);
            for req in [Request::default(), Request::pages("1-3").unwrap()] {
                let doc = convert(&conv, src.clone(), &req).await.unwrap();
                let pages: Vec<&str> = doc.pages.iter().map(|p| p.markdown.as_str()).collect();
                assert_eq!(pages, expected);
                assert_eq!(doc.pages[2].number, 3);
            }
            let requests = server.received_requests().await.unwrap();
            let body = String::from_utf8_lossy(&requests[0].body);
            for format in ["md", "json"] {
                assert!(body.contains(&format!("name=\"to_formats\"\r\n\r\n{format}\r\n")));
            }
        }
    }

    #[test]
    fn page_breaks_follow_docling() {
        // A header on page 1, a list from page 2 to 4 after a picture with a caption, and text
        // inside a picture. An item that goes back to an earlier page has no break
        let on = |page: u32| json!([{"page_no": page}]);
        let document = json!({
            "body": {"content_layer": "body", "children": [
                {"$ref": "#/texts/0"}, {"$ref": "#/pictures/0"}, {"$ref": "#/groups/0"},
                {"$ref": "#/texts/5"}, {"$ref": "#/texts/6"},
            ]},
            "texts": [
                {"content_layer": "furniture", "prov": on(1)},
                {"content_layer": "body", "prov": on(2)},
                {"content_layer": "body", "prov": on(7)},
                {"content_layer": "body", "prov": on(2)},
                {"content_layer": "body", "prov": on(4)},
                {"content_layer": "body", "prov": on(3)},
                {"content_layer": "body", "prov": on(6)},
            ],
            "pictures": [{
                "content_layer": "body", "prov": on(2),
                "captions": [{"$ref": "#/texts/1"}],
                "children": [{"$ref": "#/texts/1"}, {"$ref": "#/texts/2"}],
            }],
            "groups": [{
                "content_layer": "body",
                "children": [{"$ref": "#/texts/3"}, {"$ref": "#/texts/4"}],
            }],
            "pages": {"1": {}, "2": {}, "3": {}, "4": {}, "5": {}, "6": {}, "7": {}, "10": {}},
        });
        let parse = |document| serde_json::from_value::<DoclingDocument>(document).unwrap();
        let document = parse(document);
        assert_eq!(document.pages_with_breaks(), [2, 4, 6]);
        assert_eq!(
            number_chunks(3, Some(&document)).unwrap(),
            (vec![2, 4, 6], 10)
        );
        assert!(matches!(
            number_chunks(2, Some(&document)),
            Err(Error::Contract { .. })
        ));

        // Another count, but there is only one way: a part for each page, no pages, no content
        let document = parse(docling_document(&[1, 2], 3));
        assert_eq!(
            number_chunks(3, Some(&document)).unwrap(),
            (vec![1, 2, 3], 3)
        );
        for empty in [
            json!({}),
            json!({"body": {"children": []}, "pages": {}}),
            json!({"texts": []}),
        ] {
            let empty = parse(empty);
            assert_eq!(number_chunks(1, Some(&empty)).unwrap(), (vec![1], 1));
            assert_eq!(number_chunks(2, Some(&empty)).unwrap(), (vec![1, 2], 2));
        }
        let blank = parse(docling_document(&[], 3));
        assert_eq!(number_chunks(1, Some(&blank)).unwrap(), (vec![1], 3));
        assert_eq!(number_chunks(2, None).unwrap(), (vec![1, 2], 2));
    }

    #[test]
    fn another_shape_of_the_json_keeps_the_markdown() {
        let good = docling_document(&[1, 2], 2);
        let mut bad = vec![json!("text"), json!({"pages": {"a": {}}})];
        for change in [
            json!({"groups": null}),
            json!({"texts": [{"prov": null}, {"prov": [{"bbox": {}}]}]}),
            json!({"body": {"children": [{"cref": "#/texts/0"}]}}),
        ] {
            let mut document = good.clone();
            for (key, value) in change.as_object().unwrap() {
                document[key] = value.clone();
            }
            bad.push(document);
        }
        for json in bad {
            let json = json!({"md_content": "A", "json_content": json});
            let document: ConvertDocument = serde_json::from_str(&json.to_string()).unwrap();
            assert_eq!(document.md_content.as_deref(), Some("A"));
            assert!(document.json_content.is_none(), "{json}");
        }
        let zero = json!({"pages": {"0": {}, "1": {}}});
        let zero = serde_json::from_value(zero).unwrap();
        assert!(number_chunks(2, Some(&zero)).is_err());
    }

    #[tokio::test]
    async fn a_page_that_docling_failed_on_is_no_blank_page() {
        let on_page =
            |page: Option<u32>| json!({"error_message": "out of memory", "page_no": page});
        for (errors, failed) in [
            (json!([on_page(Some(2))]), true),
            // Older versions don't tell the page
            (json!([{"error_message": "Page 2: out of memory"}]), true),
            (json!([on_page(Some(1)), on_page(None)]), true),
            (json!([on_page(Some(1))]), false),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path(CONVERT_FILE_PATH))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "status": "partial_success",
                    "document": {
                        "md_content": format!("A\n\n{PAGE_BREAK_PLACEHOLDER}\n\nB"),
                        "json_content": docling_document(&[1, 3], 3),
                    },
                    "errors": errors,
                })))
                .mount(&server)
                .await;
            let conv = DoclingServe::new(server.uri()).with_retry(no_retry());
            let src = Source::from_bytes(fixture("pdf_sample_page_nums.pdf"), PDF_MIME);
            for req in [Request::default(), Request::pages("1-3").unwrap()] {
                match convert(&conv, src.clone(), &req).await {
                    Ok(doc) => {
                        assert!(!failed);
                        assert_eq!(doc.pages.len(), 3);
                        assert_eq!(doc.metadata.extra["errors"], errors);
                    }
                    Err(error) => {
                        assert!(failed, "{error}");
                        let error = error.to_string();
                        assert!(
                            error.contains("no text on page 2 of those sent: "),
                            "{error}"
                        );
                        assert!(error.contains("out of memory"), "{error}");
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn handles_failed_status_and_http_server_errors() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path(CONVERT_FILE_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "failure",
                "document": {
                    "md_content": null,
                },
                "errors": [
                    {
                        "component_type": "pipeline",
                        "module_name": "converter",
                        "error_message": "boom",
                    }
                ],
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path(CONVERT_FILE_PATH))
            .respond_with(ResponseTemplate::new(500).set_body_string("internal error"))
            .mount(&server)
            .await;

        let conv = DoclingServe::new(server.uri()).with_retry(no_retry());
        let pdf = fixture("pdf_sample_page_nums.pdf");

        let err = convert(
            &conv,
            Source::from_bytes(pdf.clone(), PDF_MIME),
            &Request::default(),
        )
        .await
        .unwrap_err();
        match err {
            Error::Backend { converter, message } => {
                assert_eq!(converter, "docling_serve");
                assert!(message.contains("failure"), "unexpected message: {message}");
                assert!(message.contains("boom"), "unexpected message: {message}");
            }
            other => panic!("expected Error::Backend, got {other:?}"),
        }

        let err = convert(
            &conv,
            Source::from_bytes(pdf, PDF_MIME),
            &Request::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            Error::Http {
                status: Some(500),
                retryable: false,
                ..
            }
        ));
    }
}
