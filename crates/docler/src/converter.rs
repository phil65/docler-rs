use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use async_trait::async_trait;
use bytes::Bytes;
use secrecy::SecretString;

use crate::error::{Error, Result};
use crate::model::{PageUnit, RawDocument};

/// Input document bytes, MIME type, and optional source name/path.
#[derive(Debug, Clone)]
pub struct Source {
    pub data: Bytes,
    /// MIME type (e.g. `"application/pdf"`). Detected by [`Source::from_path`] via magic bytes
    /// first, then file extension.
    pub mime_type: String,
    /// Original path, filename, or URL, if known.
    pub name: Option<String>,
}

impl Source {
    /// Construct a [`Source`] from raw bytes and an explicit MIME type.
    #[must_use]
    pub fn from_bytes(data: impl Into<Bytes>, mime_type: impl Into<String>) -> Self {
        Self {
            data: data.into(),
            mime_type: mime_type.into(),
            name: None,
        }
    }

    /// Attach a filename or path label to this source.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Read a file from disk and detect its MIME type (magic bytes first, then extension).
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let data = Bytes::from(std::fs::read(path)?);
        let mime_type = detect_mime_type(&data, Some(path));
        Ok(Self {
            data,
            mime_type,
            name: Some(path.display().to_string()),
        })
    }
}

/// Strip optional MIME parameters (e.g. `"application/pdf; charset=binary"` -> `"application/pdf"`)
/// and trim surrounding whitespace.
#[must_use]
pub fn strip_mime_params(mime_type: &str) -> &str {
    mime_type.split(';').next().unwrap_or(mime_type).trim()
}

/// Detect MIME type for a file on disk by reading only its first 16 bytes (magic bytes),
/// falling back to the file extension. Does not load the full file into memory.
pub fn detect_mime_from_path(path: impl AsRef<Path>) -> Result<String> {
    use std::io::Read as _;

    let path = path.as_ref();
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 16];
    let n = file.read(&mut header)?;
    Ok(detect_mime_type(&header[..n], Some(path)))
}

/// Detect MIME type from magic bytes first, falling back to file extension.
#[must_use]
pub fn detect_mime_type(data: &[u8], path: Option<&Path>) -> String {
    // 1. Unambiguous magic bytes
    if data.starts_with(b"%PDF-") {
        return "application/pdf".to_owned();
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png".to_owned();
    }
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg".to_owned();
    }
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        return "image/gif".to_owned();
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return "image/webp".to_owned();
    }
    if data.starts_with(b"II*\x00") || data.starts_with(b"MM\x00*") {
        return "image/tiff".to_owned();
    }

    // 2. Extension-based lookup (critical for OOXML ZIPs and OLE2 legacy Office files)
    if let Some(p) = path
        && let Some(guess) = mime_guess::from_path(p).first()
    {
        return guess.essence_str().to_owned();
    }

    // 3. Generic fallback for ZIP / OLE2 when no path was provided
    if data.starts_with(b"PK\x03\x04") {
        return "application/zip".to_owned();
    }

    "application/octet-stream".to_owned()
}

/// One element of a parsed 1-based [`PageSelection`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum PageSpec {
    Single(u32),
    Range { start: u32, end: u32 },
    OpenEnd { start: u32 },
}

/// A 1-based page selection such as `"1-5,7,10-"` (open end runs to the last page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSelection {
    raw: String,
    specs: Vec<PageSpec>,
}

impl PageSelection {
    /// Parse a 1-based page selection string (e.g. `"1-5,7,10-"`).
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidPageSelection {
                requested: input.to_owned(),
                page_count: None,
            });
        }

        let mut specs = Vec::new();
        for part in trimmed.split(',') {
            let part = part.trim();
            if part.is_empty() {
                return Err(Error::InvalidPageSelection {
                    requested: input.to_owned(),
                    page_count: None,
                });
            }
            if let Some((left, right)) = part.split_once('-') {
                let start: u32 = left
                    .trim()
                    .parse()
                    .map_err(|_| Error::InvalidPageSelection {
                        requested: input.to_owned(),
                        page_count: None,
                    })?;
                if start == 0 {
                    return Err(Error::InvalidPageSelection {
                        requested: input.to_owned(),
                        page_count: None,
                    });
                }
                let right = right.trim();
                if right.is_empty() {
                    specs.push(PageSpec::OpenEnd { start });
                } else {
                    let end: u32 = right.parse().map_err(|_| Error::InvalidPageSelection {
                        requested: input.to_owned(),
                        page_count: None,
                    })?;
                    if end == 0 || end < start {
                        return Err(Error::InvalidPageSelection {
                            requested: input.to_owned(),
                            page_count: None,
                        });
                    }
                    specs.push(PageSpec::Range { start, end });
                }
            } else {
                let page: u32 = part.parse().map_err(|_| Error::InvalidPageSelection {
                    requested: input.to_owned(),
                    page_count: None,
                })?;
                if page == 0 {
                    return Err(Error::InvalidPageSelection {
                        requested: input.to_owned(),
                        page_count: None,
                    });
                }
                specs.push(PageSpec::Single(page));
            }
        }

        Ok(Self {
            raw: trimmed.to_owned(),
            specs,
        })
    }

    /// Construct a selection from explicit 1-based page numbers (sorted & deduplicated).
    pub fn from_pages(pages: impl IntoIterator<Item = u32>) -> Result<Self> {
        let input: Vec<u32> = pages.into_iter().collect();
        if input.is_empty() {
            return Err(Error::InvalidPageSelection {
                requested: String::new(),
                page_count: None,
            });
        }
        if input.contains(&0) {
            let requested = input
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",");
            return Err(Error::InvalidPageSelection {
                requested,
                page_count: None,
            });
        }
        let set: BTreeSet<u32> = input.into_iter().collect();
        let specs = set.iter().copied().map(PageSpec::Single).collect();
        let raw = format_page_list(&set.into_iter().collect::<Vec<_>>());
        Ok(Self { raw, specs })
    }

    /// Original selection string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Resolve this selection against a known `page_count` into sorted, deduplicated 1-based page
    /// numbers. Any page above `page_count` (or an empty document) returns
    /// [`Error::InvalidPageSelection`].
    pub fn resolve(&self, page_count: u32) -> Result<Vec<u32>> {
        if page_count == 0 {
            return Err(Error::InvalidPageSelection {
                requested: self.raw.clone(),
                page_count: Some(0),
            });
        }
        let mut out = BTreeSet::new();
        for spec in &self.specs {
            match *spec {
                PageSpec::Single(p) => {
                    if p > page_count {
                        return Err(Error::InvalidPageSelection {
                            requested: self.raw.clone(),
                            page_count: Some(page_count),
                        });
                    }
                    out.insert(p);
                }
                PageSpec::Range { start, end } => {
                    if end > page_count {
                        return Err(Error::InvalidPageSelection {
                            requested: self.raw.clone(),
                            page_count: Some(page_count),
                        });
                    }
                    for p in start..=end {
                        out.insert(p);
                    }
                }
                PageSpec::OpenEnd { start } => {
                    if start > page_count {
                        return Err(Error::InvalidPageSelection {
                            requested: self.raw.clone(),
                            page_count: Some(page_count),
                        });
                    }
                    for p in start..=page_count {
                        out.insert(p);
                    }
                }
            }
        }
        Ok(out.into_iter().collect())
    }
}

impl FromStr for PageSelection {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl fmt::Display for PageSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

/// Format a sorted slice of 1-based page numbers compactly (e.g. `[1,2,3,5]` -> `"1-3,5"`).
#[must_use]
pub fn format_page_list(pages: &[u32]) -> String {
    if pages.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    let mut start = pages[0];
    let mut prev = pages[0];

    for &p in &pages[1..] {
        if p == prev + 1 {
            prev = p;
        } else {
            if start == prev {
                parts.push(start.to_string());
            } else {
                parts.push(format!("{start}-{prev}"));
            }
            start = p;
            prev = p;
        }
    }
    if start == prev {
        parts.push(start.to_string());
    } else {
        parts.push(format!("{start}-{prev}"));
    }
    parts.join(",")
}

/// Conversion request options.
#[derive(Debug, Clone)]
pub struct Request {
    /// 1-based page selection (e.g. `"1-5,7,10-"`).
    pub pages: Option<PageSelection>,
    /// Resolved 1-based page list populated by [`crate::pipeline::convert`] for backends with
    /// [`Selection::Native`]. `None` when no selection was requested or the pipeline sliced the PDF.
    pub(crate) resolved_pages: Option<Vec<u32>>,
    /// Password for encrypted PDFs.
    pub password: Option<SecretString>,
    /// Language hints for OCR backends (ignored by non-OCR backends).
    pub languages: Vec<String>,
    /// Whether to extract images (default `true`).
    pub images: bool,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            pages: None,
            resolved_pages: None,
            password: None,
            languages: Vec::new(),
            images: true,
        }
    }
}

impl Request {
    /// Create a request with a parsed 1-based page selection.
    pub fn pages(spec: &str) -> Result<Self> {
        Ok(Self {
            pages: Some(PageSelection::parse(spec)?),
            ..Self::default()
        })
    }

    /// Resolved 1-based page numbers populated by the pipeline for [`Selection::Native`] backends.
    #[must_use]
    pub fn resolved_pages(&self) -> Option<&[u32]> {
        self.resolved_pages.as_deref()
    }

    /// Set the PDF password on this request.
    #[must_use]
    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(SecretString::from(password.into()));
        self
    }

    /// Set language hints on this request.
    #[must_use]
    pub fn with_languages(mut self, languages: Vec<String>) -> Self {
        self.languages = languages;
        self
    }

    /// Control image extraction.
    #[must_use]
    pub fn with_images(mut self, images: bool) -> Self {
        self.images = images;
        self
    }
}

/// How [`Request::pages`] reaches a backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// Backend accepts [`Request::resolved_pages`] natively.
    Native,
    /// Pipeline slices PDFs before calling the backend (or filters non-PDF pages afterward).
    None,
}

/// What [`crate::model::RawPage::number`] means when returned by [`Converter::convert_raw`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbering {
    /// Backend reports the real 1-based page numbers of the input it received.
    Source,
    /// Backend numbers the pages it returns sequentially `1..=k`.
    Sequential,
}

/// What a converter can do for a specific MIME type.
///
/// Owned so composite converters (`Router`, `HybridPdf`) can compute it dynamically at runtime.
#[derive(Debug, Clone, PartialEq)]
pub struct Capabilities {
    pub unit: PageUnit,
    pub page_selection: Selection,
    pub numbering: Numbering,
    pub password: bool,
    pub images: bool,
    pub remote: bool,
    pub price_per_page_usd: Option<f64>,
}

/// Shared async trait implemented by all local, remote, and composite document converters.
///
/// Callers should invoke [`crate::convert`] (the pipeline) rather than [`Converter::convert_raw`]
/// directly so that MIME validation, decryption, page slicing, renumbering, and contract checks
/// are always enforced.
#[async_trait]
pub trait Converter: Send + Sync {
    /// Human-readable converter identifier (e.g. `"unpdf"`, `"mistral"`, `"hybrid(unpdf+mistral)"`).
    fn name(&self) -> Cow<'_, str>;

    /// MIME types supported by this converter (for listings and directory filtering).
    fn mime_types(&self) -> Vec<Cow<'_, str>>;

    /// Return capabilities for `mime_type`, or `None` if unsupported.
    fn capabilities(&self, mime_type: &str) -> Option<Capabilities>;

    /// Backend implementation. Receives only inputs matching [`Self::capabilities`], with
    /// `req.resolved_pages` already validated against the document page count (or `None` when
    /// the pipeline sliced the PDF).
    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_selection_parse_and_resolve() {
        let sel = PageSelection::parse("1-3, 5, 8-").unwrap();
        assert_eq!(sel.resolve(10).unwrap(), vec![1, 2, 3, 5, 8, 9, 10]);

        // Deduplicates and sorts
        let sel2 = PageSelection::parse("5, 2-4, 3").unwrap();
        assert_eq!(sel2.resolve(6).unwrap(), vec![2, 3, 4, 5]);

        // Out of range fails instead of clamping
        let err = PageSelection::parse("1-50")
            .unwrap()
            .resolve(10)
            .unwrap_err();
        assert!(matches!(
            err,
            Error::InvalidPageSelection {
                page_count: Some(10),
                ..
            }
        ));

        // Open-ended start beyond page_count fails
        let err = PageSelection::parse("11-")
            .unwrap()
            .resolve(10)
            .unwrap_err();
        assert!(matches!(
            err,
            Error::InvalidPageSelection {
                page_count: Some(10),
                ..
            }
        ));

        // Invalid syntax / 0 / reversed range
        assert!(PageSelection::parse("").is_err());
        assert!(PageSelection::parse("0").is_err());
        assert!(PageSelection::parse("5-2").is_err());
        assert!(PageSelection::parse("abc").is_err());
    }

    #[test]
    fn format_page_list_compacts_runs() {
        assert_eq!(format_page_list(&[1, 2, 3, 5, 7, 8]), "1-3,5,7-8");
        assert_eq!(format_page_list(&[4]), "4");
        assert_eq!(format_page_list(&[]), "");
    }
}
