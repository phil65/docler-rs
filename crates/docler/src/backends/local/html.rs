use std::borrow::Cow;

use async_trait::async_trait;
use htmd::HtmlToMarkdown;
use htmd::node::Node;
use htmd::options::{NestingDepthLimit, Options};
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

/// Elements whose content is not part of the readable document: `<head>` (title and author
/// become metadata instead), scripts, styles, templates, and `<noscript>` fallbacks.
const SKIPPED_TAGS: [&str; 5] = ["head", "script", "style", "template", "noscript"];

/// The deepest element nesting that is converted; browsers cap it at 512, too. htmd recurses into
/// elements, so nesting without a limit would overflow the stack, which aborts the process.
const MAX_NESTING_DEPTH: usize = 512;

/// Local pure-Rust HTML converter backed by [`htmd`].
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
    let converter = HtmlToMarkdown::builder()
        .options(Options {
            nesting_depth_limit: NestingDepthLimit::Error(MAX_NESTING_DEPTH),
            ..Options::default()
        })
        .skip_tags(SKIPPED_TAGS.to_vec())
        .build();
    let tree = converter.html_to_tree(&decoded.text).map_err(map_error)?;
    let root = tree.root();
    let title = find_title(&root);
    let author = find_meta_author(&root);
    let markdown = converter.convert(&tree).map_err(|err| {
        if err.kind() == std::io::ErrorKind::InvalidData {
            Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!("elements are nested more than {MAX_NESTING_DEPTH} levels deep"),
            }
        } else {
            map_error(err)
        }
    })?;

    let localized = localize_images(&markdown, 1, extract_images);
    let mut extra = Map::new();
    extra.insert("encoding".to_owned(), Value::from(decoded.encoding));
    Ok(RawDocument {
        pages: vec![RawPage::new(1, localized.markdown)],
        images: localized.images,
        title,
        author,
        page_count: Some(1),
        extra,
        ..RawDocument::default()
    })
}

/// The whitespace-collapsed text of the first `<title>` element, if it is not blank.
fn find_title(root: &Node<'_>) -> Option<String> {
    let title = root.find(|n| n.tag_name() == Some("title"))?;
    let mut text = String::new();
    for child in title.children().iter() {
        if let Some(part) = child.text() {
            text.push_str(part.as_ref());
        }
    }
    non_blank(&text)
}

/// The `content` of the first `<meta name="author">`, if it is not blank.
fn find_meta_author(root: &Node<'_>) -> Option<String> {
    let meta = root.find(|n| {
        n.tag_name() == Some("meta")
            && n.attr("name")
                .is_some_and(|name| name.as_ref().trim().eq_ignore_ascii_case("author"))
    })?;
    non_blank(meta.attr("content")?.as_ref())
}

fn non_blank(text: &str) -> Option<String> {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn map_error(err: std::io::Error) -> Error {
    Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: err.to_string(),
    }
}
