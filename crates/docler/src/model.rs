use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::error::Result;
use crate::markdown::{ExportOptions, RenderOptions, parse_marked_markdown, render_document};

/// A converted document with structured pages, images, and metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    /// Pages in ascending order by [`Page::number`], unique.
    pub pages: Vec<Page>,
    /// Extracted images referenced by pages (or full-page renders).
    #[serde(default)]
    pub images: Vec<Image>,
    /// Semantic meaning of each [`Page`] in this document.
    pub unit: PageUnit,
    /// Document-level metadata.
    pub metadata: DocumentMetadata,
}

impl Document {
    /// Look up a page by its 1-based source number.
    #[must_use]
    pub fn page(&self, number: u32) -> Option<&Page> {
        self.pages.iter().find(|p| p.number == number)
    }

    /// Render the document as a single Markdown string using `opts`.
    #[must_use]
    pub fn markdown(&self, opts: &RenderOptions) -> String {
        render_document(self, opts)
    }

    /// Export `document.md` (or configured filename) and extracted image files to `dir`.
    pub fn export_dir(&self, dir: impl AsRef<Path>, opts: &ExportOptions) -> Result<()> {
        crate::markdown::export_document_dir(self, dir.as_ref(), opts)
    }

    /// Parse a Markdown string containing `<!-- docler:page_break {...} -->` markers back into a
    /// [`Document`].
    pub fn from_marked_markdown(input: &str) -> Result<Self> {
        parse_marked_markdown(input)
    }
}

/// What a [`Page`] boundary represents for a given document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageUnit {
    /// Physical PDF page.
    PdfPage,
    /// Presentation slide (`.pptx`, `.ppt`).
    Slide,
    /// Spreadsheet worksheet (`.xlsx`, `.xls`).
    Sheet,
    /// Split at explicit/manual page breaks (`.docx`, `.doc`); `number = break_count + 1`.
    ExplicitBreak,
    /// No boundaries known: exactly one page with `number == 1`.
    Whole,
}

/// One page, slide, sheet, or section of a converted document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// 1-based position in the **source** document (never re-indexed to a slice).
    pub number: u32,
    /// Optional label (sheet/slide name, printed page label).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Markdown content of this page; internal image refs use `![{id}]({id}.{ext})`.
    pub markdown: String,
    /// Set when the OCR classifier ran (e.g. `HybridPdf`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_ocr: Option<bool>,
    /// Backend-specific per-page metadata.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

/// An image extracted from a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// Unique identifier within the document, e.g. `"img-0"`.
    pub id: String,
    /// 1-based source page number the image belongs to, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Image MIME type (e.g. `"image/png"`).
    pub mime_type: String,
    /// Raw image bytes (serialized as base64 in JSON).
    #[serde(with = "base64_bytes")]
    pub data: Bytes,
    /// Optional alt text / description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl Image {
    /// Preferred file extension derived from [`Self::mime_type`].
    #[must_use]
    pub fn extension(&self) -> &str {
        match self.mime_type.as_str() {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/tiff" => "tiff",
            "image/bmp" => "bmp",
            "image/svg+xml" => "svg",
            "image/emf" | "image/x-emf" => "emf",
            "image/wmf" | "image/x-wmf" => "wmf",
            _ => "bin",
        }
    }

    /// Canonical filename `{id}.{ext}` used in internal Markdown image references.
    #[must_use]
    pub fn filename(&self) -> String {
        format!("{}.{}", self.id, self.extension())
    }

    /// Encode image bytes as a `data:<mime>;base64,...` URI.
    #[must_use]
    pub fn to_data_uri(&self) -> String {
        format!(
            "data:{};base64,{}",
            self.mime_type,
            BASE64.encode(&self.data)
        )
    }
}

/// Return `true` if `id` is a safe single-segment image identifier (`[A-Za-z0-9._-]+`,
/// not starting with `.`, and containing no `..`).
#[must_use]
pub fn is_safe_image_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Document-level metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DocumentMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<DateTime<Utc>>,
    /// Path or URL the input came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Total pages in the source document, if known (also when a subset was converted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_count: Option<u32>,
    /// Backend that produced this document (e.g. `"unpdf"` or `"hybrid(unpdf+mistral)"`).
    pub converter: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

/// Intermediate page returned by a backend's [`crate::Converter::convert_raw`].
#[derive(Debug, Clone, PartialEq)]
pub struct RawPage {
    /// 1-based page number according to the backend's [`crate::Numbering`] mode.
    pub number: u32,
    pub label: Option<String>,
    pub markdown: String,
    pub needs_ocr: Option<bool>,
    pub extra: Map<String, Value>,
}

impl RawPage {
    #[must_use]
    pub fn new(number: u32, markdown: impl Into<String>) -> Self {
        Self {
            number,
            label: None,
            markdown: markdown.into(),
            needs_ocr: None,
            extra: Map::new(),
        }
    }
}

/// Intermediate result returned by [`crate::Converter::convert_raw`] before pipeline
/// renumbering, validation, and metadata completion.
#[derive(Debug, Clone, Default)]
pub struct RawDocument {
    pub pages: Vec<RawPage>,
    pub images: Vec<Image>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub created: Option<DateTime<Utc>>,
    pub modified: Option<DateTime<Utc>>,
    /// Total pages in the source document if the backend knows it (e.g. slide/sheet count).
    pub page_count: Option<u32>,
    /// Optional override for `DocumentMetadata::converter` (used by composite converters like
    /// [`crate::Router`] to report the backend that actually ran).
    pub converter: Option<String>,
    pub extra: Map<String, Value>,
}

mod base64_bytes {
    use super::*;

    pub fn serialize<S: Serializer>(
        data: &Bytes,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64.encode(data))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Bytes, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        let decoded = BASE64
            .decode(encoded.as_bytes())
            .map_err(serde::de::Error::custom)?;
        Ok(Bytes::from(decoded))
    }
}
