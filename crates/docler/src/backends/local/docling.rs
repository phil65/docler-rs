use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use docling::{
    ConversionError, DoclingDocument, DocumentConverter, EncryptionError, ImageMode, InputFormat,
    MarkdownExportOptions, OcrStatus, SourceDocument,
};
use tokio::sync::Semaphore;

use crate::backends::local::embedded_images::localize_images_into;
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::model::{Image, PageUnit, RawDocument, RawPage};
use crate::pdf;

const CONVERTER_NAME: &str = "docling";
const PDF_MIME: &str = "application/pdf";
const MODELS_HINT: &str = "download them with `docler-rs models download`, or set \
     `DOCLING_RS_MODELS_DIR` to the folder they are in";
const RUNTIME_HINT: &str = "the docling converter needs the ONNX Runtime library: install \
     `docler-rs[docling]` in Python, or set `ORT_DYLIB_PATH` to the library";

/// One conversion with models at a time in this process: it uses all cores and gigabytes of
/// memory, whichever [`Docling`] it belongs to.
static MODELS_IN_USE: Semaphore = Semaphore::const_new(1);

/// Supported MIME types with docling's format and a file name of that format. PDF comes first:
/// listings describe a converter by its first type.
const FORMATS: [(&str, InputFormat, &str); 15] = [
    (PDF_MIME, InputFormat::Pdf, "document.pdf"),
    ("image/png", InputFormat::Image, "image.png"),
    ("image/jpeg", InputFormat::Image, "image.jpg"),
    ("image/jpg", InputFormat::Image, "image.jpg"),
    ("image/tiff", InputFormat::Image, "image.tiff"),
    ("image/bmp", InputFormat::Image, "image.bmp"),
    ("image/webp", InputFormat::Image, "image.webp"),
    ("image/gif", InputFormat::Image, "image.gif"),
    (
        "application/vnd.oasis.opendocument.text",
        InputFormat::Odt,
        "document.odt",
    ),
    ("application/rtf", InputFormat::Rtf, "document.rtf"),
    ("text/rtf", InputFormat::Rtf, "document.rtf"),
    ("application/epub+zip", InputFormat::Epub, "book.epub"),
    ("message/rfc822", InputFormat::Email, "message.eml"),
    (
        "application/vnd.ms-outlook",
        InputFormat::Email,
        "message.msg",
    ),
    ("application/x-msg", InputFormat::Email, "message.msg"),
];

fn format_of(mime_type: &str) -> Option<(InputFormat, &'static str)> {
    let wanted = strip_mime_params(mime_type);
    FORMATS
        .into_iter()
        .find(|(mime, ..)| mime.eq_ignore_ascii_case(wanted))
        .map(|(_, format, name)| (format, name))
}

fn uses_models(format: InputFormat) -> bool {
    matches!(format, InputFormat::Pdf | InputFormat::Image)
}

/// Local converter backed by [`docling`] (docling.rs): layout analysis, table structure and OCR
/// with ONNX models, for PDFs and images. It also reads `.odt`, `.rtf`, `.epub`, `.eml` and
/// `.msg`, which need no models.
///
/// PDF pages are converted one at a time. docling joins a paragraph that runs across a page
/// break, which would move its text to the other page, and reading many scanned pages at once
/// takes several gigabytes of memory.
///
/// The models are not part of the crate, see the README. A missing one is an error: docling
/// itself would go on without OCR or with guessed tables. They are in memory during a conversion
/// only, and conversions that need them run one after the other.
#[derive(Debug, Clone)]
pub struct Docling {
    ocr: bool,
    table_structure: bool,
    force_ocr: bool,
}

impl Default for Docling {
    fn default() -> Self {
        Self::new()
    }
}

impl Docling {
    /// A converter with OCR (where a page has no text) and table structure recognition.
    #[must_use]
    pub fn new() -> Self {
        Self {
            ocr: true,
            table_structure: true,
            force_ocr: false,
        }
    }

    /// Read text in scanned pages and images (default: `true`).
    #[must_use]
    pub fn with_ocr(mut self, enabled: bool) -> Self {
        self.ocr = enabled;
        self
    }

    /// Recognize rows, columns and merged cells of tables (default: `true`).
    #[must_use]
    pub fn with_table_structure(mut self, enabled: bool) -> Self {
        self.table_structure = enabled;
        self
    }

    /// Read every PDF page with OCR, even if it has a text layer (default: `false`).
    #[must_use]
    pub fn with_force_ocr(mut self, enabled: bool) -> Self {
        self.force_ocr = enabled;
        self
    }

    /// Only for `format`: given any, docling converts content that isn't what it was declared as
    /// in the format it finds. A PDF sent as `.odt` would then run the models on all its pages at
    /// once, past [`MODELS_IN_USE`] and the check for missing models.
    fn converter(&self, format: InputFormat) -> DocumentConverter {
        DocumentConverter::with_allowed_formats([format])
            .no_ocr(!self.ocr)
            .no_table_former(!self.table_structure)
            .force_full_page_ocr(self.force_ocr)
    }

    /// Fail if ONNX Runtime (which can be missing in a `docling-dynamic` build) or a model this
    /// converter needs is not there.
    fn require_models(&self) -> Result<()> {
        if docling::onnx_runtime_version().is_none() {
            return Err(Error::MissingConfig(RUNTIME_HINT.to_owned()));
        }
        let missing: Vec<String> = docling::model_inventory()
            .into_iter()
            .filter(|model| !model.found && self.needs(model.stage))
            .map(|model| format!("{} ({})", model.stage, model.path))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        Err(Error::MissingConfig(format!(
            "docling models not found: {}; {MODELS_HINT}",
            missing.join(", ")
        )))
    }

    fn needs(&self, stage: &str) -> bool {
        match stage {
            "layout" => true,
            "ocr.rec" | "ocr.dict" => self.ocr,
            _ => self.table_structure && stage.starts_with("tableformer."),
        }
    }

    fn convert_blocking(
        &self,
        data: &Bytes,
        mime_type: &str,
        requested_pages: Option<Vec<u32>>,
        extract_images: bool,
        cancelled: &AtomicBool,
    ) -> Result<RawDocument> {
        let Some((format, name)) = format_of(mime_type) else {
            return Err(Error::Unsupported {
                mime_type: mime_type.to_owned(),
                converter: CONVERTER_NAME.to_owned(),
            });
        };
        if uses_models(format) {
            self.require_models()?;
        }
        check_cancelled(cancelled)?;
        let source = SourceDocument::from_bytes(name, format, data.to_vec());

        let mut images = Vec::new();
        if format != InputFormat::Pdf {
            let document = self.run(&self.converter(format), source)?;
            let markdown = to_markdown(&document, 1, extract_images, &mut images);
            return Ok(RawDocument {
                pages: vec![RawPage::new(1, markdown)],
                images,
                ..RawDocument::default()
            });
        }

        let page_count = pdf::inspect_pdf(data, None)?.page_count;
        let numbers = requested_pages.unwrap_or_else(|| (1..=page_count).collect());
        let mut pages = Vec::with_capacity(numbers.len());
        for number in numbers {
            check_cancelled(cancelled)?;
            let index = number as usize;
            // This loads the models for each page. Kept loaded, their memory grows with every
            // scanned page (3 GB for one, 6 GB after nine), and it saves little: 5 % of the time
            // for scans, 20 % for pages with text.
            let converter = self.converter(format).page_range(index, index);
            let document = self.run(&converter, source.clone())?;
            let markdown = to_markdown(&document, number, extract_images, &mut images);
            pages.push(RawPage::new(number, markdown));
        }
        Ok(RawDocument {
            pages,
            images,
            page_count: Some(page_count),
            ..RawDocument::default()
        })
    }

    fn run(
        &self,
        converter: &DocumentConverter,
        source: SourceDocument,
    ) -> Result<DoclingDocument> {
        let result = converter.convert(source).map_err(map_error)?;
        // The files are there (`require_models`), but could not be loaded.
        if self.ocr
            && let Some(OcrStatus::Unavailable { reason }) = &result.ocr_status
        {
            return Err(backend_error(format!("OCR is not available: {reason}")));
        }
        if let Some(error) = result.errors.first() {
            return Err(backend_error(&error.error_message));
        }
        Ok(result.document)
    }
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(backend_error("cancelled"));
    }
    Ok(())
}

/// Sets the flag when dropped: a caller that gave up (a timeout) stops the conversion after the
/// page at hand, since a blocking task can't be aborted.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[async_trait]
impl Converter for Docling {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        FORMATS
            .into_iter()
            .map(|(mime, ..)| Cow::Borrowed(mime))
            .collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let (format, _) = format_of(mime_type)?;
        let is_pdf = format == InputFormat::Pdf;
        Some(Capabilities {
            unit: if is_pdf {
                PageUnit::PdfPage
            } else {
                PageUnit::Whole
            },
            page_selection: if is_pdf {
                Selection::Native
            } else {
                Selection::None
            },
            numbering: Numbering::Source,
            // The pipeline hands over decrypted PDFs.
            password: false,
            images: true,
            remote: false,
            price_per_page_usd: None,
        })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let this = self.clone();
        let data = src.data.clone();
        let mime_type = src.mime_type.clone();
        let requested_pages = req.resolved_pages().map(<[u32]>::to_vec);
        let extract_images = req.images;
        let cancelled = Arc::new(AtomicBool::new(false));
        let _guard = CancelOnDrop(Arc::clone(&cancelled));
        let permit = match format_of(&mime_type) {
            Some((format, _)) if uses_models(format) => MODELS_IN_USE.acquire().await.ok(),
            _ => None,
        };

        tokio::task::spawn_blocking(move || {
            // Until the work is done, not just until the caller is gone.
            let _permit = permit;
            this.convert_blocking(
                &data,
                &mime_type,
                requested_pages,
                extract_images,
                &cancelled,
            )
        })
        .await
        .map_err(|e| backend_error(format!("docling task panicked: {e}")))?
    }
}

/// Markdown of a converted page; its pictures go to `images`.
fn to_markdown(
    document: &DoclingDocument,
    page: u32,
    extract_images: bool,
    images: &mut Vec<Image>,
) -> String {
    let (markdown, _) = document.export_to_markdown_with_options(&MarkdownExportOptions {
        image_mode: if extract_images {
            ImageMode::Embedded
        } else {
            ImageMode::Placeholder
        },
        // Nothing for a picture without data, instead of `<!-- image -->`.
        image_placeholder: String::new(),
        ..MarkdownExportOptions::default()
    });
    // Every picture has the alt text "Image"; without one it gets its id, as elsewhere.
    let markdown = markdown.replace("![Image](data:", "![](data:");
    localize_images_into(&markdown, page, extract_images, images)
}

fn backend_error(message: impl Into<String>) -> Error {
    Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: message.into(),
    }
}

fn map_error(err: ConversionError) -> Error {
    // Not for every encrypted file: docling can't open some with any password (odt).
    if err
        .encryption()
        .is_some_and(EncryptionError::needs_password)
    {
        return Error::WrongPassword;
    }
    backend_error(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_has_pages_and_the_rest_is_whole() {
        let converter = Docling::new();
        let pdf = converter.capabilities("application/PDF; q=1").unwrap();
        assert_eq!(pdf.unit, PageUnit::PdfPage);
        assert_eq!(pdf.page_selection, Selection::Native);
        for (mime, format, _) in FORMATS {
            let caps = converter.capabilities(mime).unwrap();
            assert_eq!(caps.unit == PageUnit::Whole, format != InputFormat::Pdf);
        }
        assert!(converter.capabilities("text/html").is_none());
    }

    #[test]
    fn needs_only_the_models_it_uses() {
        let all = Docling::new();
        for stage in ["layout", "tableformer.encoder", "ocr.rec", "ocr.dict"] {
            assert!(all.needs(stage), "{stage}");
        }
        // Optional extras docling lists, too.
        assert!(!all.needs("ocr.textline_ori"));
        assert!(!all.needs("pdfium"));

        let text_only = Docling::new().with_ocr(false).with_table_structure(false);
        assert!(text_only.needs("layout"));
        assert!(!text_only.needs("ocr.rec"));
        assert!(!text_only.needs("tableformer.encoder"));
    }
}
