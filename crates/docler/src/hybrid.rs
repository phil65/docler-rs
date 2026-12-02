use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use pulldown_cmark::{Event, LinkType, Parser, Tag};
use serde_json::{Map, Value, json};

use crate::backends::local::{OcrClassifier, PageClassification};
use crate::converter::{
    Capabilities, Converter, Numbering, PageSelection, Request, Selection, Source,
    strip_mime_params,
};
use crate::error::Result;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const PDF_MIME: &str = "application/pdf";

/// Default `pdf-inspector` OCR reasons routed to the OCR converter.
///
/// `"suspected_garbled_text"` is intentionally excluded by default because `pdf-inspector`
/// sometimes flags clean text pages with it; callers can opt in via [`HybridPdf::with_ocr_reasons`].
pub const DEFAULT_OCR_REASON: &str = "scanned";

/// Hybrid PDF converter that classifies each page with [`OcrClassifier`] (`pdf-inspector`),
/// converts text pages locally, and sends only qualifying scanned pages to an OCR converter
/// (SPEC §5.3).
#[derive(Clone)]
pub struct HybridPdf {
    text: Arc<dyn Converter>,
    ocr: Arc<dyn Converter>,
    ocr_reasons: Vec<String>,
    classifier: OcrClassifier,
}

impl fmt::Debug for HybridPdf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HybridPdf")
            .field("text", &self.text.name())
            .field("ocr", &self.ocr.name())
            .field("ocr_reasons", &self.ocr_reasons)
            .finish()
    }
}

impl HybridPdf {
    /// Create a new [`HybridPdf`] converter with default `ocr_reasons` (`["scanned"]`).
    #[must_use]
    pub fn new(text: Arc<dyn Converter>, ocr: Arc<dyn Converter>) -> Self {
        Self {
            text,
            ocr,
            ocr_reasons: vec![DEFAULT_OCR_REASON.to_owned()],
            classifier: OcrClassifier::new(),
        }
    }

    /// Override the list of [`PageClassification::ocr_reason`] values that trigger OCR routing.
    #[must_use]
    pub fn with_ocr_reasons(mut self, reasons: Vec<String>) -> Self {
        self.ocr_reasons = reasons;
        self
    }

    /// Configured OCR reason strings.
    #[must_use]
    pub fn ocr_reasons(&self) -> &[String] {
        &self.ocr_reasons
    }
}

#[async_trait]
impl Converter for HybridPdf {
    fn name(&self) -> Cow<'_, str> {
        Cow::Owned(format!("hybrid({}+{})", self.text.name(), self.ocr.name()))
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        vec![Cow::Borrowed(PDF_MIME)]
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        if strip_mime_params(mime_type).to_ascii_lowercase() != PDF_MIME {
            return None;
        }
        let text_caps = self.text.capabilities(PDF_MIME)?;
        let ocr_caps = self.ocr.capabilities(PDF_MIME)?;

        Some(Capabilities {
            unit: PageUnit::PdfPage,
            page_selection: Selection::Native,
            numbering: Numbering::Source,
            password: false,
            images: text_caps.images || ocr_caps.images,
            remote: ocr_caps.remote,
            price_per_page_usd: ocr_caps.price_per_page_usd,
        })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let requested_pages = req.resolved_pages().map(<[u32]>::to_vec);
        let classifications = self
            .classifier
            .classify(src.data.clone(), requested_pages)
            .await?;

        let needs_ocr_by_page: HashMap<u32, bool> = classifications
            .iter()
            .map(|c| (c.page, c.needs_ocr))
            .collect();

        let (local_pages, ocr_pages) = partition_pages(&classifications, &self.ocr_reasons);

        tracing::debug!(
            converter = %self.name(),
            local_pages = ?local_pages,
            ocr_pages = ?ocr_pages,
            "partitioned PDF pages for hybrid conversion"
        );

        let local_fut = async {
            if local_pages.is_empty() {
                Result::Ok(None)
            } else {
                let local_req = Request {
                    pages: Some(PageSelection::from_pages(local_pages.iter().copied())?),
                    resolved_pages: None,
                    password: None,
                    languages: req.languages.clone(),
                    images: req.images,
                };
                Result::Ok(Some(
                    crate::convert(self.text.as_ref(), src.clone(), &local_req).await?,
                ))
            }
        };

        let ocr_fut = async {
            if ocr_pages.is_empty() {
                Result::Ok(None)
            } else {
                let ocr_req = Request {
                    pages: Some(PageSelection::from_pages(ocr_pages.iter().copied())?),
                    resolved_pages: None,
                    password: None,
                    languages: req.languages.clone(),
                    images: req.images,
                };
                Result::Ok(Some(
                    crate::convert(self.ocr.as_ref(), src.clone(), &ocr_req).await?,
                ))
            }
        };

        let (local_doc, ocr_doc) = tokio::try_join!(local_fut, ocr_fut)?;

        let title = local_doc
            .as_ref()
            .and_then(|d| d.metadata.title.clone())
            .or_else(|| ocr_doc.as_ref().and_then(|d| d.metadata.title.clone()));
        let author = local_doc
            .as_ref()
            .and_then(|d| d.metadata.author.clone())
            .or_else(|| ocr_doc.as_ref().and_then(|d| d.metadata.author.clone()));
        let created = local_doc
            .as_ref()
            .and_then(|d| d.metadata.created)
            .or_else(|| ocr_doc.as_ref().and_then(|d| d.metadata.created));
        let modified = local_doc
            .as_ref()
            .and_then(|d| d.metadata.modified)
            .or_else(|| ocr_doc.as_ref().and_then(|d| d.metadata.modified));
        let page_count = local_doc
            .as_ref()
            .and_then(|d| d.metadata.page_count)
            .or_else(|| ocr_doc.as_ref().and_then(|d| d.metadata.page_count));

        let mut merged_pages: Vec<RawPage> = Vec::new();
        let mut merged_images: Vec<Image> = Vec::new();

        for doc in [local_doc, ocr_doc].into_iter().flatten() {
            let mut remap: HashMap<String, String> = HashMap::with_capacity(doc.images.len());
            for mut img in doc.images {
                let old_filename = img.filename();
                img.id = format!("img-{}", merged_images.len());
                let new_filename = img.filename();
                remap.insert(old_filename, new_filename);
                merged_images.push(img);
            }

            for page in doc.pages {
                let markdown = if remap.is_empty() {
                    page.markdown
                } else {
                    rewrite_internal_image_targets(&page.markdown, &remap)
                };
                let needs_ocr = needs_ocr_by_page.get(&page.number).copied();
                merged_pages.push(RawPage {
                    number: page.number,
                    label: page.label,
                    markdown,
                    needs_ocr,
                    extra: page.extra,
                });
            }
        }

        merged_pages.sort_by_key(|p| p.number);

        let mut extra: Map<String, Value> = Map::new();
        extra.insert("ocr_pages".to_owned(), json!(ocr_pages));

        Ok(RawDocument {
            pages: merged_pages,
            images: merged_images,
            title,
            author,
            created,
            modified,
            page_count,
            converter: None,
            extra,
        })
    }
}

/// Partition classified pages into `(local_pages, ocr_pages)`, both sorted ascending and unique.
///
/// A page goes to `ocr_pages` when `needs_ocr` is `true` and either:
/// - its `ocr_reason` is listed in `ocr_reasons`, or
/// - `ocr_reason` is `None` (which `pdf-inspector` emits for image-only/empty-text pages) and
///   `"scanned"` is in `ocr_reasons`.
///
/// All other pages stay in `local_pages`.
#[must_use]
pub(crate) fn partition_pages(
    classifications: &[PageClassification],
    ocr_reasons: &[String],
) -> (Vec<u32>, Vec<u32>) {
    let mut local_pages = Vec::new();
    let mut ocr_pages = Vec::new();

    for c in classifications {
        let route_to_ocr = c.needs_ocr
            && match c.ocr_reason.as_deref() {
                Some(r) => ocr_reasons.iter().any(|allowed| allowed == r),
                None => ocr_reasons.iter().any(|allowed| allowed == "scanned"),
            };
        if route_to_ocr {
            ocr_pages.push(c.page);
        } else {
            local_pages.push(c.page);
        }
    }

    local_pages.sort_unstable();
    local_pages.dedup();
    ocr_pages.sort_unstable();
    ocr_pages.dedup();

    (local_pages, ocr_pages)
}

/// Rewrite inline Markdown image destinations according to `remap` (`old_filename -> new_filename`)
/// in a single pass using `pulldown-cmark`, ignoring code blocks and inline code spans.
fn rewrite_internal_image_targets(markdown: &str, remap: &HashMap<String, String>) -> String {
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();

    for (event, range) in Parser::new(markdown).into_offset_iter() {
        if let Event::Start(Tag::Image {
            link_type: LinkType::Inline,
            dest_url,
            ..
        }) = event
            && let Some(new_target) = remap.get(dest_url.as_ref())
            && let Some((rel_start, rel_end)) =
                find_inline_image_dest_range(&markdown[range.start..range.end])
            && &markdown[range.start + rel_start..range.start + rel_end] == dest_url.as_ref()
        {
            edits.push((
                range.start + rel_start,
                range.start + rel_end,
                new_target.as_str(),
            ));
        }
    }

    if edits.is_empty() {
        return markdown.to_owned();
    }

    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0;
    for (start, end, replacement) in edits {
        if start < cursor {
            continue;
        }
        out.push_str(&markdown[cursor..start]);
        out.push_str(replacement);
        cursor = end;
    }
    out.push_str(&markdown[cursor..]);
    out
}

/// Locate the byte range `(start, end)` of the destination URL inside a CommonMark inline image
/// slice `![alt](dest ...)` or `![alt](<dest> ...)`.
fn find_inline_image_dest_range(slice: &str) -> Option<(usize, usize)> {
    let bytes = slice.as_bytes();
    if !slice.starts_with("![") {
        return None;
    }

    let mut i = 2;
    let mut depth: usize = 0;
    let close_bracket = loop {
        if i >= bytes.len() {
            return None;
        }
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i < bytes.len() {
                    let ch_len = slice[i..].chars().next().map_or(1, char::len_utf8);
                    i += ch_len;
                }
            }
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                if depth == 0 {
                    break i;
                }
                depth -= 1;
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    };

    let open_paren = close_bracket + 1;
    if bytes.get(open_paren) != Some(&b'(') {
        return None;
    }

    let mut pos = open_paren + 1;
    while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if pos >= bytes.len() {
        return None;
    }

    if bytes[pos] == b'<' {
        let start = pos + 1;
        let mut cur = start;
        while cur < bytes.len() {
            match bytes[cur] {
                b'\\' => {
                    cur += 1;
                    if cur < bytes.len() {
                        let ch_len = slice[cur..].chars().next().map_or(1, char::len_utf8);
                        cur += ch_len;
                    }
                }
                b'>' => return Some((start, cur)),
                _ => cur += 1,
            }
        }
        None
    } else {
        let start = pos;
        let mut cur = start;
        let mut paren_depth: usize = 0;
        while cur < bytes.len() {
            match bytes[cur] {
                b'\\' => {
                    cur += 1;
                    if cur < bytes.len() {
                        let ch_len = slice[cur..].chars().next().map_or(1, char::len_utf8);
                        cur += ch_len;
                    }
                }
                b'(' => {
                    paren_depth += 1;
                    cur += 1;
                }
                b')' => {
                    if paren_depth == 0 {
                        break;
                    }
                    paren_depth -= 1;
                    cur += 1;
                }
                b if b.is_ascii_whitespace() => break,
                _ => cur += 1,
            }
        }
        Some((start, cur))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use bytes::Bytes;

    use super::*;

    fn fixture_path(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(name)
    }

    struct MockConverter {
        name: &'static str,
        remote: bool,
        price: Option<f64>,
        recorded_pages: Arc<Mutex<Vec<Vec<u32>>>>,
        images_per_page: usize,
    }

    impl MockConverter {
        fn new(
            name: &'static str,
            remote: bool,
            price: Option<f64>,
            images_per_page: usize,
        ) -> (Self, Arc<Mutex<Vec<Vec<u32>>>>) {
            let recorded = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    name,
                    remote,
                    price,
                    recorded_pages: Arc::clone(&recorded),
                    images_per_page,
                },
                recorded,
            )
        }
    }

    #[async_trait]
    impl Converter for MockConverter {
        fn name(&self) -> Cow<'_, str> {
            Cow::Borrowed(self.name)
        }

        fn mime_types(&self) -> Vec<Cow<'_, str>> {
            vec![Cow::Borrowed(PDF_MIME)]
        }

        fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
            if strip_mime_params(mime_type).eq_ignore_ascii_case(PDF_MIME) {
                Some(Capabilities {
                    unit: PageUnit::PdfPage,
                    page_selection: Selection::Native,
                    numbering: Numbering::Source,
                    password: false,
                    images: self.images_per_page > 0,
                    remote: self.remote,
                    price_per_page_usd: self.price,
                })
            } else {
                None
            }
        }

        async fn convert_raw(&self, _src: &Source, req: &Request) -> Result<RawDocument> {
            let pages_requested = req.resolved_pages().unwrap_or(&[]).to_vec();
            self.recorded_pages
                .lock()
                .expect("mutex poisoned")
                .push(pages_requested.clone());

            let mut pages = Vec::new();
            let mut images = Vec::new();
            for page_num in pages_requested {
                let mut md = format!("{} content for page {page_num}", self.name);
                for _ in 0..self.images_per_page {
                    let id = format!("img-{}", images.len());
                    let img = Image {
                        id: id.clone(),
                        page: Some(page_num),
                        mime_type: "image/png".to_owned(),
                        data: Bytes::from_static(b"fake-png"),
                        description: None,
                    };
                    let filename = img.filename();
                    md.push_str(&format!("\n\n![{id}]({filename})"));
                    images.push(img);
                }
                pages.push(RawPage::new(page_num, md));
            }

            Ok(RawDocument {
                pages,
                images,
                ..RawDocument::default()
            })
        }
    }

    #[test]
    fn partition_pages_respects_ocr_reasons() {
        let classifications = vec![
            PageClassification {
                page: 1,
                needs_ocr: false,
                ocr_reason: None,
            },
            PageClassification {
                page: 2,
                needs_ocr: true,
                ocr_reason: Some("scanned".to_owned()),
            },
            PageClassification {
                page: 3,
                needs_ocr: true,
                ocr_reason: Some("suspected_garbled_text".to_owned()),
            },
        ];

        // Default ocr_reasons = ["scanned"]: suspected_garbled_text stays local
        let default_reasons = vec!["scanned".to_owned()];
        let (local, ocr) = partition_pages(&classifications, &default_reasons);
        assert_eq!(local, vec![1, 3]);
        assert_eq!(ocr, vec![2]);

        // Adding "suspected_garbled_text" moves page 3 to OCR
        let expanded_reasons = vec!["scanned".to_owned(), "suspected_garbled_text".to_owned()];
        let (local2, ocr2) = partition_pages(&classifications, &expanded_reasons);
        assert_eq!(local2, vec![1]);
        assert_eq!(ocr2, vec![2, 3]);
    }

    #[test]
    fn rewrite_internal_image_targets_avoids_clobbering_and_ignores_code() {
        let mut remap = HashMap::new();
        remap.insert("img-0.png".to_owned(), "img-1.png".to_owned());
        remap.insert("img-1.png".to_owned(), "img-2.png".to_owned());

        let md = concat!(
            "First: ![alt 0](img-0.png)\n",
            "Second: ![alt 1](img-1.png \"title\")\n",
            "Inline code: `![code](img-0.png)`\n",
            "```md\n",
            "![fenced](img-0.png)\n",
            "```\n",
        );

        let rewritten = rewrite_internal_image_targets(md, &remap);
        let expected = concat!(
            "First: ![alt 0](img-1.png)\n",
            "Second: ![alt 1](img-2.png \"title\")\n",
            "Inline code: `![code](img-0.png)`\n",
            "```md\n",
            "![fenced](img-0.png)\n",
            "```\n",
        );
        assert_eq!(rewritten, expected);
    }

    #[tokio::test]
    async fn hybrid_pdf_remaps_colliding_images_across_local_and_ocr() {
        let (mock_text, text_calls) = MockConverter::new("mock_text", false, None, 1);
        let (mock_ocr, ocr_calls) = MockConverter::new("mock_ocr", true, Some(0.002), 2);

        let hybrid = HybridPdf::new(Arc::new(mock_text), Arc::new(mock_ocr));
        let caps = hybrid
            .capabilities("application/pdf")
            .expect("PDF should be supported");
        assert_eq!(caps.unit, PageUnit::PdfPage);
        assert_eq!(caps.page_selection, Selection::Native);
        assert_eq!(caps.numbering, Numbering::Source);
        assert!(!caps.password);
        assert!(caps.images);
        assert!(caps.remote);
        assert_eq!(caps.price_per_page_usd, Some(0.002));
        assert!(hybrid.capabilities("text/plain").is_none());

        let src = Source::from_path(fixture_path("sample_mixed_scanned.pdf")).unwrap();
        let doc = crate::convert(&hybrid, src, &Request::default())
            .await
            .unwrap();

        assert_eq!(doc.metadata.converter, "hybrid(mock_text+mock_ocr)");
        assert_eq!(doc.metadata.page_count, Some(2));
        assert_eq!(doc.metadata.extra.get("ocr_pages"), Some(&json!([2])));
        assert_eq!(
            doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(doc.pages[0].needs_ocr, Some(false));
        assert_eq!(doc.pages[1].needs_ocr, Some(true));

        assert_eq!(*text_calls.lock().unwrap(), vec![vec![1]]);
        assert_eq!(*ocr_calls.lock().unwrap(), vec![vec![2]]);

        // Both converters emitted `img-0.png`; merged IDs must be unique `img-0`, `img-1`, `img-2`.
        let img_ids: Vec<&str> = doc.images.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(img_ids, vec!["img-0", "img-1", "img-2"]);
        let img_pages: Vec<Option<u32>> = doc.images.iter().map(|i| i.page).collect();
        assert_eq!(img_pages, vec![Some(1), Some(2), Some(2)]);

        assert!(doc.pages[0].markdown.contains("(img-0.png)"));
        assert!(doc.pages[1].markdown.contains("(img-1.png)"));
        assert!(doc.pages[1].markdown.contains("(img-2.png)"));
    }

    #[cfg(feature = "unpdf")]
    #[tokio::test]
    async fn hybrid_pdf_with_unpdf_routes_only_scanned_page_to_ocr() {
        let (mock_ocr, ocr_calls) = MockConverter::new("mock_ocr", true, Some(0.001), 1);
        let hybrid = HybridPdf::new(Arc::new(crate::Unpdf::new()), Arc::new(mock_ocr));

        let src = Source::from_path(fixture_path("sample_mixed_scanned.pdf")).unwrap();
        let doc = crate::convert(&hybrid, src, &Request::default())
            .await
            .unwrap();

        assert_eq!(doc.metadata.converter, "hybrid(unpdf+mock_ocr)");
        assert_eq!(doc.metadata.page_count, Some(2));
        assert_eq!(doc.metadata.extra.get("ocr_pages"), Some(&json!([2])));

        // Only page 2 (the scanned page) was sent to the OCR converter
        assert_eq!(*ocr_calls.lock().unwrap(), vec![vec![2]]);

        // Pages merged in ascending order [1, 2]
        assert_eq!(
            doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(doc.pages[0].needs_ocr, Some(false));
        assert_eq!(doc.pages[1].needs_ocr, Some(true));
        assert!(
            doc.pages[1]
                .markdown
                .contains("mock_ocr content for page 2")
        );

        // All image IDs are sequential and unique with no collisions
        let expected_ids: Vec<String> = (0..doc.images.len()).map(|i| format!("img-{i}")).collect();
        let actual_ids: Vec<String> = doc.images.iter().map(|i| i.id.clone()).collect();
        assert_eq!(actual_ids, expected_ids);
        assert!(
            doc.images.iter().any(|i| i.page == Some(2)),
            "expected OCR image on page 2"
        );
    }
}
