use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use bytes::Bytes;
use secrecy::ExposeSecret as _;
use unpdf::render::{BlockRenderer, CleanupPipeline};
use unpdf::{Block, CleanupPreset, PageSelection, ParseOptions, RenderOptions, Resource};

use super::form_fields::{append_fields, filled_fields};
use crate::converter::{Capabilities, Converter, Numbering, Request, Selection, Source};
use crate::error::{Error, Result};
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "unpdf";
const PDF_MIME: &str = "application/pdf";

/// Local pure-Rust PDF converter backed by [`unpdf`].
#[derive(Debug, Clone, Default)]
pub struct Unpdf;

impl Unpdf {
    /// Create a new [`Unpdf`] converter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Converter for Unpdf {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        vec![Cow::Borrowed(PDF_MIME)]
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        if mime_type == PDF_MIME {
            Some(Capabilities {
                unit: PageUnit::PdfPage,
                page_selection: Selection::Native,
                numbering: Numbering::Source,
                // unpdf only takes the user password of files with RC4 or AES-128
                password: false,
                images: true,
                remote: false,
                price_per_page_usd: None,
            })
        } else {
            None
        }
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let data = src.data.clone();
        let password = req.password.as_ref().map(|s| s.expose_secret().to_owned());
        let resolved_pages = req.resolved_pages().map(ToOwned::to_owned);
        let extract_images = req.images;

        tokio::task::spawn_blocking(move || {
            convert_blocking(&data, password.as_deref(), resolved_pages, extract_images)
        })
        .await
        .map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("unpdf worker task panicked: {e}"),
        })?
    }
}

fn convert_blocking(
    data: &[u8],
    password: Option<&str>,
    resolved_pages: Option<Vec<u32>>,
    extract_images: bool,
) -> Result<RawDocument> {
    let mut parse_opts = ParseOptions::new().with_resources(extract_images);
    if let Some(pw) = password {
        parse_opts = parse_opts.with_password(pw);
    }
    if let Some(ref pages) = resolved_pages {
        parse_opts = parse_opts.with_pages(PageSelection::Pages(pages.clone()));
    }

    let mut doc = unpdf::parse_bytes_with_options(data, parse_opts).map_err(map_error)?;

    if let Some(ref wanted) = resolved_pages {
        let wanted_set: HashSet<u32> = wanted.iter().copied().collect();
        doc.pages.retain(|p| wanted_set.contains(&p.number));
    }
    doc.pages.sort_by_key(|p| p.number);

    // Map unpdf's resource ids (deduplicated across pages by `unpdf`) to docler's canonical
    // `img-{n}` ids and `{id}.{ext}` filenames, numbered and paged by first reference.
    let mut resources: HashMap<String, Resource> = HashMap::new();
    for page in &mut doc.pages {
        resources.extend(std::mem::take(&mut page.images));
    }
    let mut images = Vec::new();
    let mut resource_map: HashMap<String, (String, String)> = HashMap::new();

    // Rewrite `Block::Image` references to match `img.filename()` and drop any unmapped image
    // blocks so no dangling internal image reference can ever be emitted.
    for page in &mut doc.pages {
        let number = page.number;
        page.elements.retain_mut(|block| match block {
            Block::Image {
                resource_id,
                alt_text,
                ..
            } => {
                if extract_images
                    && !resource_map.contains_key(resource_id.as_str())
                    && let Some(resource) = resources
                        .get(resource_id.as_str())
                        .filter(|r| r.is_image() && !r.data.is_empty())
                {
                    let id = format!("img-{}", images.len());
                    let mime_type = if resource.mime_type.is_empty() {
                        Resource::detect_mime_type(&resource.data)
                            .unwrap_or("application/octet-stream")
                            .to_owned()
                    } else {
                        resource.mime_type.clone()
                    };
                    let img = Image {
                        id: id.clone(),
                        page: Some(number),
                        mime_type,
                        data: Bytes::from(resource.data.clone()),
                        description: None,
                    };
                    resource_map.insert(resource_id.clone(), (id, img.filename()));
                    images.push(img);
                }
                let Some((docler_id, filename)) = resource_map.get(resource_id.as_str()) else {
                    return false;
                };
                *resource_id = filename.clone();
                if alt_text.as_deref().is_none_or(str::is_empty) {
                    *alt_text = Some(docler_id.clone());
                }
                true
            }
            _ => true,
        });
    }

    // unpdf doesn't know which page a form field is on
    let mut fields = if doc.form_fields.is_empty() {
        HashMap::new()
    } else {
        filled_fields(data, password)?
    };

    // Render each page individually using `BlockRenderer` + `CleanupPipeline` so rendering stays
    // O(pages).
    let mut block_renderer = BlockRenderer::new(RenderOptions::default());
    let cleanup = CleanupPipeline::from_preset(CleanupPreset::Standard);

    let pages = doc
        .pages
        .iter()
        .map(|page| {
            let mut markdown = render_page_markdown(page, &mut block_renderer, &cleanup);
            if let Some(fields) = fields.remove(&page.number) {
                append_fields(&mut markdown, &fields);
            }
            RawPage::new(page.number, markdown)
        })
        .collect();

    let title = doc.metadata.title.filter(|s| !s.trim().is_empty());
    let author = doc.metadata.author.filter(|s| !s.trim().is_empty());

    Ok(RawDocument {
        pages,
        images,
        title,
        author,
        page_count: Some(doc.metadata.page_count),
        ..RawDocument::default()
    })
}

fn render_page_markdown(
    page: &unpdf::Page,
    block_renderer: &mut BlockRenderer,
    cleanup: &CleanupPipeline,
) -> String {
    let mut raw = String::new();
    let mut previous: Option<&Block> = None;
    for block in &page.elements {
        let rendered = block_renderer.render_block_after(previous, block);
        raw.push_str(&rendered);
        previous = Some(block);
    }
    cleanup.process(&raw).trim().to_owned()
}

fn map_error(err: unpdf::Error) -> Error {
    match err {
        unpdf::Error::InvalidPassword | unpdf::Error::Encrypted => Error::WrongPassword,
        other => Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use lopdf::{EncryptionState, EncryptionVersion, Object, Permissions};

    use super::*;
    use crate::convert;

    #[tokio::test]
    async fn both_passwords_open_a_pdf() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/pdf_sample_page_nums.pdf"
        );
        let mut pdf = lopdf::Document::load(path).unwrap();
        let id = Object::string_literal("0123456789abcdef");
        pdf.trailer.set("ID", vec![id.clone(), id]);
        let version = EncryptionVersion::V2 {
            document: &pdf,
            owner_password: "owner",
            user_password: "user",
            key_length: 128,
            permissions: Permissions::all(),
        };
        let state = EncryptionState::try_from(version).unwrap();
        pdf.encrypt(&state).unwrap();
        let mut data = Vec::new();
        pdf.save_to(&mut data).unwrap();
        let src = Source::from_bytes(data, PDF_MIME);

        let convert_with = |password: &str| {
            let request = Request::default().with_password(password);
            let src = src.clone();
            async move { convert(&Unpdf, src, &request).await }
        };
        let by_user = convert_with("user").await.unwrap();
        assert_eq!(by_user.pages.len(), 3);
        let by_owner = convert_with("owner").await.unwrap();
        assert_eq!(by_owner.pages, by_user.pages);
        let wrong = convert_with("other").await;
        assert!(matches!(wrong, Err(Error::WrongPassword)), "{wrong:?}");
    }
}
