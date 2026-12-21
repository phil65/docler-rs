use std::borrow::Cow;

use async_trait::async_trait;
use mkconvert::{
    HrStyle, HtmdOptions, HtmlEngine, HtmlToMarkdownOptions, ListMarker, convert_page,
};
use serde_json::{Map, Value};

use crate::backends::local::embedded_images::localize_images;
use crate::backends::local::text_decode::{TextKind, decode};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::model::{PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "html";
const HTML_MIME: &str = "text/html";
const XHTML_MIME: &str = "application/xhtml+xml";
const SUPPORTED_MIMES: [&str; 2] = [HTML_MIME, XHTML_MIME];

/// Local pure-Rust HTML converter backed by `htmd`, through [`mkconvert`].
///
/// HTML has no pages, so the result is one [`PageUnit::Whole`] page. The `<title>` and
/// `<meta name="author">` become document metadata; `data:` URI images become extracted images
/// and other relative image references become links (the referenced files are not part of the
/// input). The encoding comes from a BOM, the MIME `charset` parameter or a `<meta>` declaration.
/// Elements nested more than 512 levels deep are an error.
#[derive(Debug, Clone, Default)]
pub struct Html;

impl Html {
    /// Create a new [`Html`] converter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Converter for Html {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.into_iter().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let normalized = strip_mime_params(mime_type).to_ascii_lowercase();
        SUPPORTED_MIMES
            .contains(&normalized.as_str())
            .then_some(Capabilities {
                unit: PageUnit::Whole,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images: true,
                remote: false,
                price_per_page_usd: None,
            })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let data = src.data.clone();
        let mime_type = src.mime_type.clone();
        let extract_images = req.images;
        tokio::task::spawn_blocking(move || convert_blocking(&data, &mime_type, extract_images))
            .await
            .map_err(|e| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!("html conversion task panicked: {e}"),
            })?
    }
}

fn convert_blocking(data: &[u8], mime_type: &str, extract_images: bool) -> Result<RawDocument> {
    let decoded = decode(CONVERTER_NAME, data, mime_type, TextKind::Html)?;
    let page = convert_page(&decoded.text, HtmlEngine::Htmd, &options()).map_err(|err| {
        Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: err.to_string(),
        }
    })?;
    let author = page.meta("author").map(str::to_owned);

    let localized = localize_images(page.markdown.trim_end_matches('\n'), 1, extract_images);
    let mut extra = Map::new();
    extra.insert("encoding".to_owned(), Value::from(decoded.encoding));
    Ok(RawDocument {
        pages: vec![RawPage::new(1, localized.markdown)],
        images: localized.images,
        title: page.title,
        author,
        page_count: Some(1),
        extra,
        ..RawDocument::default()
    })
}

/// htmd's own Markdown style: `*   item`, `1.  item`, `* * *`.
fn options() -> HtmlToMarkdownOptions {
    HtmlToMarkdownOptions {
        bullet_marker: ListMarker::Star,
        htmd: HtmdOptions {
            hr_style: HrStyle::Asterisks,
            ul_bullet_spacing: 3,
            ol_number_spacing: 2,
            ..HtmdOptions::default()
        },
        ..HtmlToMarkdownOptions::default()
    }
}
