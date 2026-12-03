use std::borrow::Cow;

use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::backends::local::embedded_images::localize_images;
use crate::backends::local::text_decode::{TextKind, decode};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::model::{PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "text";
const SUPPORTED_MIMES: [&str; 3] = ["text/plain", "text/markdown", "text/x-markdown"];

/// Local converter for plain text and Markdown, which are already Markdown-compatible.
///
/// The text is passed through as one [`PageUnit::Whole`] page, with one exception required by
/// the pipeline contract: image references are localized like in [`crate::Html`] (`data:` URIs
/// become extracted images, references to files that are not part of the input become links).
/// The input must be UTF-8 unless a BOM or the MIME `charset` parameter says otherwise.
#[derive(Debug, Clone, Default)]
pub struct Text;

impl Text {
    /// Create a new [`Text`] converter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Converter for Text {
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
                message: format!("text conversion task panicked: {e}"),
            })?
    }
}

fn convert_blocking(data: &[u8], mime_type: &str, extract_images: bool) -> Result<RawDocument> {
    let decoded = decode(CONVERTER_NAME, data, mime_type, TextKind::Plain)?;
    let localized = localize_images(&decoded.text, 1, extract_images);
    let mut extra = Map::new();
    extra.insert("encoding".to_owned(), Value::from(decoded.encoding));
    Ok(RawDocument {
        pages: vec![RawPage::new(1, localized.markdown)],
        images: localized.images,
        page_count: Some(1),
        extra,
        ..RawDocument::default()
    })
}
