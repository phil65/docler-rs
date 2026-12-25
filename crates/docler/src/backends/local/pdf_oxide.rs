use std::borrow::Cow;

use async_trait::async_trait;
use bytes::Bytes;
use pdf_oxide::PdfDocument;
use pdf_oxide::converters::ConversionOptions;
use pdf_oxide::extractors::{ImageData, PdfImage};
use pulldown_cmark::{Event, Parser, Tag};
use secrecy::ExposeSecret as _;

use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::create_image_reference;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "pdf_oxide";
const PDF_MIME: &str = "application/pdf";

/// Local PDF converter backed by `pdf_oxide`.
#[derive(Debug, Clone, Default)]
pub struct PdfOxide;

impl PdfOxide {
    /// Create a new [`PdfOxide`] converter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Converter for PdfOxide {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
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
                password: true,
                images: true,
                remote: false,
                price_per_page_usd: None,
            })
        } else {
            None
        }
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let data = src.data.to_vec();
        let password = req.password.as_ref().map(|s| s.expose_secret().to_owned());
        let requested_pages = req.resolved_pages().map(<[u32]>::to_vec);
        let extract_images = req.images;

        tokio::task::spawn_blocking(move || {
            convert_blocking(data, password.as_deref(), requested_pages, extract_images)
        })
        .await
        .map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("pdf_oxide task panicked: {e}"),
        })?
    }
}

fn convert_blocking(
    data: Vec<u8>,
    password: Option<&str>,
    requested_pages: Option<Vec<u32>>,
    extract_images: bool,
) -> Result<RawDocument> {
    let (doc, page_count) = open(data, password, CONVERTER_NAME)?;
    let page_numbers = page_indices(requested_pages, page_count)?;

    // Disable pdf_oxide's own Markdown image embedding so `to_markdown` never emits
    // base64 data URIs or file paths that could diverge from docler's image IDs.
    let options = ConversionOptions {
        include_images: false,
        ..ConversionOptions::default()
    };

    let mut pages = Vec::with_capacity(page_numbers.len());
    let mut images: Vec<Image> = Vec::new();
    let mut seen_images: std::collections::HashMap<(&'static str, Bytes), usize> =
        std::collections::HashMap::new();
    let mut next_image_idx: usize = 0;

    for (page_num, page_index) in page_numbers {
        let markdown = doc
            .to_markdown(page_index, &options)
            .map_err(map_pdf_oxide_error)?;
        let mut markdown = escape_images(&markdown);

        if extract_images {
            match doc.extract_images(page_index) {
                Ok(page_images) => {
                    let mut refs = Vec::new();
                    for pdf_img in page_images {
                        if let Some((mime_type, img_data)) = encode_pdf_image(&pdf_img) {
                            let key = (mime_type, img_data.clone());
                            let img_idx = if let Some(&existing_idx) = seen_images.get(&key) {
                                // Image repeats across pages (e.g. header/footer logo): mark
                                // page-agnostic so page selection doesn't drop a shared ref.
                                if images[existing_idx].page != Some(page_num) {
                                    images[existing_idx].page = None;
                                }
                                existing_idx
                            } else {
                                let id = format!("img-{next_image_idx}");
                                next_image_idx += 1;
                                let idx = images.len();
                                images.push(Image {
                                    id,
                                    page: Some(page_num),
                                    mime_type: mime_type.to_owned(),
                                    data: img_data,
                                    description: None,
                                });
                                seen_images.insert(key, idx);
                                idx
                            };
                            let image = &images[img_idx];
                            refs.push(create_image_reference(&image.id, &image.filename()));
                        }
                    }

                    if !refs.is_empty() {
                        let trimmed = markdown.trim_end();
                        if trimmed.is_empty() {
                            markdown = refs.join("\n\n");
                        } else {
                            let mut combined = String::with_capacity(
                                trimmed.len() + 2 + refs.len().saturating_mul(24),
                            );
                            combined.push_str(trimmed);
                            combined.push_str("\n\n");
                            combined.push_str(&refs.join("\n\n"));
                            markdown = combined;
                        }
                    }
                }
                Err(pdf_oxide::Error::EncryptedPdf) => return Err(Error::WrongPassword),
                Err(err) => {
                    tracing::warn!(
                        page = page_num,
                        error = %err,
                        "pdf_oxide failed to extract images from page"
                    );
                }
            }
        }

        pages.push(RawPage::new(page_num, markdown));
    }

    Ok(RawDocument {
        pages,
        images,
        page_count: Some(page_count),
        ..RawDocument::default()
    })
}

/// Escape what reads as an image in Markdown made from text alone, such as a page about Markdown.
fn escape_images(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0;
    for (event, range) in Parser::new(markdown).into_offset_iter() {
        if matches!(event, Event::Start(Tag::Image { .. })) {
            out.push_str(&markdown[cursor..range.start]);
            out.push('\\');
            cursor = range.start;
        }
    }
    out.push_str(&markdown[cursor..]);
    out
}

fn encode_pdf_image(img: &PdfImage) -> Option<(&'static str, Bytes)> {
    if img.data().is_empty() {
        return None;
    }

    match img.data() {
        // Non-CMYK JPEGs can be passed through directly without lossy re-encoding.
        // 4-component (CMYK) JPEGs go through `to_png_bytes()` so pdf_oxide applies
        // Adobe APP14 / ICC CMYK->RGB conversion.
        ImageData::Jpeg(bytes) if img.color_space().components() != 4 => {
            Some(("image/jpeg", Bytes::copy_from_slice(bytes)))
        }
        ImageData::Jpeg(_) | ImageData::Raw { .. } => match img.to_png_bytes() {
            Ok(png) if !png.is_empty() => Some(("image/png", Bytes::from(png))),
            Ok(_) => None,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "pdf_oxide failed to encode extracted image as PNG"
                );
                None
            }
        },
    }
}

fn map_pdf_oxide_error(err: pdf_oxide::Error) -> Error {
    map_error(err, CONVERTER_NAME)
}

/// Open a PDF for `converter`: the document and its number of pages.
pub(super) fn open(
    data: Vec<u8>,
    password: Option<&str>,
    converter: &str,
) -> Result<(PdfDocument, u32)> {
    let error = |err| map_error(err, converter);
    let doc = PdfDocument::from_bytes(data).map_err(error)?;
    if let Some(pw) = password {
        if !doc.authenticate(pw.as_bytes()).map_err(error)? {
            return Err(Error::WrongPassword);
        }
    } else if doc.is_encrypted() && !doc.is_authenticated() {
        return Err(Error::WrongPassword);
    }
    let page_count = u32::try_from(doc.page_count().map_err(error)?);
    let page_count = page_count.map_err(|_| Error::Backend {
        converter: converter.to_owned(),
        message: "PDF page count exceeds u32::MAX".to_owned(),
    })?;
    Ok((doc, page_count))
}

/// Number and index (from 0) of the pages to convert: the requested ones, or all.
pub(super) fn page_indices(
    requested: Option<Vec<u32>>,
    page_count: u32,
) -> Result<Vec<(u32, usize)>> {
    requested
        .unwrap_or_else(|| (1..=page_count).collect())
        .into_iter()
        .map(|number| {
            (1..=page_count)
                .contains(&number)
                .then(|| usize::try_from(number - 1).ok())
                .flatten()
                .map(|index| (number, index))
                .ok_or_else(|| Error::InvalidPageSelection {
                    requested: number.to_string(),
                    page_count: Some(page_count),
                })
        })
        .collect()
}

pub(super) fn map_error(err: pdf_oxide::Error, converter: &str) -> Error {
    match err {
        pdf_oxide::Error::EncryptedPdf => Error::WrongPassword,
        other => Error::Backend {
            converter: converter.to_owned(),
            message: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use lopdf::{Stream, dictionary};

    use super::*;
    use crate::convert;
    use crate::markdown::extract_internal_image_targets;

    #[tokio::test]
    async fn a_page_about_markdown_converts() {
        let mut pdf = lopdf::Document::with_version("1.5");
        let text = br"BT /F1 12 Tf 72 700 Td (see ![shot]\(shot.png\) here) Tj ET";
        let content = pdf.add_object(Stream::new(dictionary! {}, text.to_vec()));
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        };
        let pages = pdf.new_object_id();
        let page = pdf.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            "Contents" => content,
        });
        let tree = dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 };
        pdf.objects.insert(pages, tree.into());
        let catalog = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        pdf.trailer.set("Root", catalog);
        let mut data = Vec::new();
        pdf.save_to(&mut data).unwrap();

        let src = Source::from_bytes(data, PDF_MIME);
        let doc = convert(&PdfOxide, src, &Request::default()).await.unwrap();
        assert_eq!(
            doc.pages[0].markdown.trim_end(),
            r"see \![shot](shot.png) here"
        );
    }

    #[test]
    fn image_syntax_in_text_is_no_image() {
        for (text, expected) in [
            ("see ![shot](shot.png) here", r"see \![shot](shot.png) here"),
            ("![a ![b](b.png)](c.png)", r"\![a \![b](b.png)](c.png)"),
            ("![a][ref]\n\n[ref]: a.png", "\\![a][ref]\n\n[ref]: a.png"),
            ("`![a](a.png)` wow! [b](c)", "`![a](a.png)` wow! [b](c)"),
        ] {
            let escaped = escape_images(text);
            assert_eq!(escaped, expected);
            assert!(extract_internal_image_targets(&escaped).is_empty());
        }
    }
}
