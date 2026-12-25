use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use bytes::Bytes;
use futures::stream::{self, Stream, StreamExt as _};
use ignore::WalkBuilder;
use secrecy::ExposeSecret as _;

use crate::converter::{
    Converter, Numbering, Request, Selection, Source, detect_mime_from_path, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::extract_internal_image_targets;
use crate::model::{Document, DocumentMetadata, Page, is_safe_image_id};
use crate::pdf;

const PDF_MIME: &str = "application/pdf";

/// Convert a single [`Source`] through the enforced `docler` pipeline (SPEC §5.1).
///
/// Steps enforced centrally for every backend:
/// 1. Check MIME type against [`Converter::capabilities`].
/// 2. Decrypt PDF if encrypted and backend cannot decrypt natively (in `spawn_blocking`, single parse).
/// 3. Resolve page selection against page count (before conversion for PDFs, after for others).
/// 4. Slice PDF if selection is present and `page_selection == Selection::None` (same `spawn_blocking`).
/// 5. Call [`Converter::convert_raw`].
/// 6. Renumber returned pages and image page references to 1-based source page numbers.
/// 7. Validate page ordering/completeness, safe & unique image IDs, valid image page numbers,
///    and internal image references.
/// 8. Populate [`DocumentMetadata`].
pub async fn convert(converter: &dyn Converter, src: Source, req: &Request) -> Result<Document> {
    let conv_name = converter.name().into_owned();
    let normalized_mime = strip_mime_params(&src.mime_type).to_ascii_lowercase();

    // Step 1: MIME capability check
    let Some(caps) = converter.capabilities(&normalized_mime) else {
        return Err(Error::Unsupported {
            mime_type: src.mime_type,
            converter: conv_name,
        });
    };

    let is_pdf = normalized_mime == PDF_MIME;

    // Steps 2-4: For PDFs, inspect + optional decrypt + resolve selection + optional slice
    // in a single `spawn_blocking` call (one lopdf parse, never stalls a Tokio worker).
    let mut working_src = src.clone();
    let mut backend_req = req.clone();
    let mut pdf_info = None;
    let mut resolved_pdf_pages: Option<Vec<u32>> = None;
    let mut sliced = false;

    if is_pdf {
        let data = working_src.data.clone();
        let password = req.password.as_ref().map(|s| s.expose_secret().to_owned());
        let selection = req.pages.clone();
        let backend_supports_password = caps.password;
        let should_slice = caps.page_selection == Selection::None;

        let prepared = tokio::task::spawn_blocking(move || {
            pdf::prepare_pdf(
                data,
                password.as_deref(),
                backend_supports_password,
                selection.as_ref(),
                should_slice,
            )
        })
        .await
        .map_err(|e| Error::Pdf(format!("PDF preparation task panicked: {e}")))??;

        pdf_info = Some(prepared.info);
        resolved_pdf_pages = prepared.resolved_pages;
        sliced = prepared.sliced;
        working_src.data = prepared.data;

        if prepared.decrypted {
            backend_req.password = None;
        }
        if sliced {
            backend_req.pages = None;
            backend_req.resolved_pages = None;
        } else {
            backend_req.resolved_pages = resolved_pdf_pages.clone();
        }
    } else {
        // Non-PDF: convert everything, then resolve & filter in steps 6-7
        backend_req.pages = None;
        backend_req.resolved_pages = None;
    }

    // Step 5: Invoke backend
    tracing::debug!(
        converter = %conv_name,
        mime_type = %working_src.mime_type,
        sliced,
        "invoking backend convert_raw"
    );
    let raw = converter.convert_raw(&working_src, &backend_req).await?;
    let effective_converter = raw.converter.unwrap_or(conv_name);

    // Determine total source page count
    let total_page_count = pdf_info
        .as_ref()
        .map(|i| i.page_count)
        .or(raw.page_count)
        .or_else(|| u32::try_from(raw.pages.len()).ok());

    // Step 6: Renumber pages (and images) to 1-based source page numbers
    let mut pages: Vec<Page> = Vec::with_capacity(raw.pages.len());
    let mut page_remap: HashMap<u32, u32> = HashMap::new();

    if is_pdf {
        match (caps.numbering, sliced, resolved_pdf_pages.as_deref()) {
            (Numbering::Sequential, _, Some(resolved)) => {
                if raw.pages.len() != resolved.len() {
                    return Err(Error::Contract {
                        converter: effective_converter,
                        message: format!(
                            "expected {} pages for selection, backend returned {}",
                            resolved.len(),
                            raw.pages.len()
                        ),
                    });
                }
                for (raw_page, &real_num) in raw.pages.into_iter().zip(resolved) {
                    page_remap.insert(raw_page.number, real_num);
                    pages.push(Page {
                        number: real_num,
                        label: raw_page.label,
                        markdown: raw_page.markdown,
                        needs_ocr: raw_page.needs_ocr,
                        extra: raw_page.extra,
                    });
                }
            }
            (Numbering::Source, true, Some(resolved)) => {
                for raw_page in raw.pages {
                    let idx = usize::try_from(raw_page.number.saturating_sub(1)).ok();
                    let Some(&real_num) = idx.and_then(|i| resolved.get(i)) else {
                        return Err(Error::Contract {
                            converter: effective_converter,
                            message: format!(
                                "sliced page number {} out of bounds for {} selected pages",
                                raw_page.number,
                                resolved.len()
                            ),
                        });
                    };
                    page_remap.insert(raw_page.number, real_num);
                    pages.push(Page {
                        number: real_num,
                        label: raw_page.label,
                        markdown: raw_page.markdown,
                        needs_ocr: raw_page.needs_ocr,
                        extra: raw_page.extra,
                    });
                }
            }
            (Numbering::Sequential, false, None) => {
                if let Some(count) = total_page_count
                    && u32::try_from(raw.pages.len()) != Ok(count)
                {
                    return Err(Error::Contract {
                        converter: effective_converter,
                        message: format!(
                            "the PDF has {count} pages, backend returned {}",
                            raw.pages.len()
                        ),
                    });
                }
                for (i, raw_page) in raw.pages.into_iter().enumerate() {
                    let real_num = u32::try_from(i + 1).map_err(|_| Error::Contract {
                        converter: effective_converter.clone(),
                        message: "page index overflow".to_owned(),
                    })?;
                    page_remap.insert(raw_page.number, real_num);
                    pages.push(Page {
                        number: real_num,
                        label: raw_page.label,
                        markdown: raw_page.markdown,
                        needs_ocr: raw_page.needs_ocr,
                        extra: raw_page.extra,
                    });
                }
            }
            (Numbering::Source, false, _) => {
                for raw_page in raw.pages {
                    page_remap.insert(raw_page.number, raw_page.number);
                    pages.push(Page {
                        number: raw_page.number,
                        label: raw_page.label,
                        markdown: raw_page.markdown,
                        needs_ocr: raw_page.needs_ocr,
                        extra: raw_page.extra,
                    });
                }
            }
            (_, true, None) => unreachable!("sliced implies resolved_pdf_pages"),
        }
    } else {
        // Non-PDF: map numbers sequentially if Sequential, else keep Source
        for (i, raw_page) in raw.pages.into_iter().enumerate() {
            let num = match caps.numbering {
                Numbering::Sequential => u32::try_from(i + 1).map_err(|_| Error::Contract {
                    converter: effective_converter.clone(),
                    message: "page index overflow".to_owned(),
                })?,
                Numbering::Source => raw_page.number,
            };
            page_remap.insert(raw_page.number, num);
            pages.push(Page {
                number: num,
                label: raw_page.label,
                markdown: raw_page.markdown,
                needs_ocr: raw_page.needs_ocr,
                extra: raw_page.extra,
            });
        }
    }

    // Remap image page numbers; any image pointing to a page the backend didn't return is a
    // contract violation.
    let mut images = raw.images;
    for img in &mut images {
        if let Some(raw_page_num) = img.page {
            let Some(&mapped) = page_remap.get(&raw_page_num) else {
                return Err(Error::Contract {
                    converter: effective_converter,
                    message: format!(
                        "image `{}` references page {raw_page_num}, which was not returned",
                        img.id
                    ),
                });
            };
            img.page = Some(mapped);
        }
    }

    // For non-PDF inputs with a page selection, resolve & filter now that total count is known
    let resolved_selection: Option<Vec<u32>> = if is_pdf {
        resolved_pdf_pages
    } else if let Some(sel) = &req.pages {
        let count = total_page_count.unwrap_or(0);
        let wanted = sel.resolve(count)?;
        let wanted_set: HashSet<u32> = wanted.iter().copied().collect();
        pages.retain(|p| wanted_set.contains(&p.number));
        images.retain(|img| img.page.is_none_or(|p| wanted_set.contains(&p)));
        Some(wanted)
    } else {
        None
    };

    // Step 7: Contract validation (never silently patched)
    validate_contract(
        &effective_converter,
        &pages,
        &images,
        resolved_selection.as_deref(),
    )?;

    // Step 8: Populate metadata
    let metadata = DocumentMetadata {
        title: raw
            .title
            .or_else(|| pdf_info.as_ref().and_then(|i| i.title.clone())),
        author: raw
            .author
            .or_else(|| pdf_info.as_ref().and_then(|i| i.author.clone())),
        created: raw.created,
        modified: raw.modified,
        source: src.name,
        mime_type: Some(src.mime_type),
        page_count: total_page_count,
        converter: effective_converter,
        extra: raw.extra,
    };

    Ok(Document {
        pages,
        images,
        unit: caps.unit,
        metadata,
    })
}

fn validate_contract(
    converter: &str,
    pages: &[Page],
    images: &[crate::model::Image],
    expected_selection: Option<&[u32]>,
) -> Result<()> {
    // 1. Page numbers unique and strictly ascending (and >= 1)
    let mut prev: Option<u32> = None;
    let mut returned_pages = HashSet::with_capacity(pages.len());
    for page in pages {
        if page.number == 0 {
            return Err(Error::Contract {
                converter: converter.to_owned(),
                message: "page number must be 1-based, got 0".to_owned(),
            });
        }
        if let Some(p) = prev
            && page.number <= p
        {
            return Err(Error::Contract {
                converter: converter.to_owned(),
                message: format!(
                    "page numbers must be unique and strictly ascending, got {} after {}",
                    page.number, p
                ),
            });
        }
        prev = Some(page.number);
        returned_pages.insert(page.number);
    }

    // 2. When a selection was requested, returned numbers must equal the resolved list
    if let Some(expected) = expected_selection {
        let actual: Vec<u32> = pages.iter().map(|p| p.number).collect();
        if actual != expected {
            return Err(Error::Contract {
                converter: converter.to_owned(),
                message: format!(
                    "returned pages {actual:?} do not match requested selection {expected:?}"
                ),
            });
        }
    }

    // 3. Safe & unique image IDs, valid page references, and build target lookup (`{id}.{ext}`)
    let mut seen_ids = HashSet::with_capacity(images.len());
    let mut valid_targets = HashSet::with_capacity(images.len());
    for img in images {
        if !is_safe_image_id(&img.id) {
            return Err(Error::Contract {
                converter: converter.to_owned(),
                message: format!("unsafe image id `{}`", img.id),
            });
        }
        if !seen_ids.insert(img.id.as_str()) {
            return Err(Error::Contract {
                converter: converter.to_owned(),
                message: format!("duplicate image id `{}`", img.id),
            });
        }
        if let Some(p) = img.page
            && !returned_pages.contains(&p)
        {
            return Err(Error::Contract {
                converter: converter.to_owned(),
                message: format!(
                    "image `{}` references page {p}, which is not in returned pages",
                    img.id
                ),
            });
        }
        valid_targets.insert(img.filename());
    }

    // 4. Every internal image reference (outside code blocks/spans, non-URL) must resolve
    for page in pages {
        for target in extract_internal_image_targets(&page.markdown) {
            if !valid_targets.contains(&target) {
                return Err(Error::Contract {
                    converter: converter.to_owned(),
                    message: format!(
                        "page {} has dangling internal image reference `{target}`",
                        page.number
                    ),
                });
            }
        }
    }

    Ok(())
}

/// Convert multiple [`Source`]s concurrently, yielding `(index, Result<Document>)` as they finish.
pub fn convert_many<'a, I>(
    converter: &'a dyn Converter,
    sources: I,
    req: &'a Request,
    concurrency: usize,
) -> impl Stream<Item = (usize, Result<Document>)> + 'a
where
    I: IntoIterator<Item = Source> + 'a,
{
    let concurrency = concurrency.max(1);
    stream::iter(sources.into_iter().enumerate())
        .map(move |(idx, src)| async move { (idx, convert(converter, src, req).await) })
        .buffer_unordered(concurrency)
}

/// Walk `dir` (respecting `.gitignore` via `ignore`), inspect only file headers/extensions to skip
/// unsupported MIME types, and lazily read & convert matching files concurrently.
///
/// Individual unreadable entries yield `(path, Err(..))` rather than aborting the entire walk.
pub fn convert_dir<'a>(
    converter: &'a dyn Converter,
    dir: impl AsRef<Path>,
    req: &'a Request,
    concurrency: usize,
) -> impl Stream<Item = (PathBuf, Result<Document>)> + 'a {
    let root = dir.as_ref().to_path_buf();
    let files = async move {
        tokio::task::spawn_blocking({
            let root = root.clone();
            move || files_in(&root)
        })
        .await
        .unwrap_or_else(|err| vec![(root, Err(Error::Io(std::io::Error::other(err))))])
    };
    stream::once(files)
        .flat_map(stream::iter)
        .filter(move |(_, mime_type)| {
            let wanted = mime_type
                .as_ref()
                .map_or(true, |mime| converter.capabilities(mime).is_some());
            std::future::ready(wanted)
        })
        .map(move |(path, mime_type)| async move {
            let result = async {
                let src = Source {
                    mime_type: mime_type?,
                    data: Bytes::from(tokio::fs::read(&path).await?),
                    name: Some(path.display().to_string()),
                };
                convert(converter, src, req).await
            }
            .await;
            (path, result)
        })
        .buffer_unordered(concurrency.max(1))
}

/// The files in `root` and its subfolders with their MIME types. Blocks: it opens each file.
fn files_in(root: &Path) -> Vec<(PathBuf, Result<String>)> {
    let mut files = Vec::new();
    for entry in WalkBuilder::new(root).build() {
        match entry {
            Ok(entry) if entry.file_type().is_some_and(|ft| ft.is_file()) => {
                let path = entry.into_path();
                let mime_type = detect_mime_from_path(&path);
                files.push((path, mime_type));
            }
            Ok(_) => {}
            Err(err) => files.push((root.to_owned(), Err(Error::Io(std::io::Error::other(err))))),
        }
    }
    files
}
