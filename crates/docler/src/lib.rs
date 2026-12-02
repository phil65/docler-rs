//! Unified async Rust interface to local and remote document converters
//! with real page, slide, and sheet boundaries.

pub mod backends;
pub mod blocking;
pub mod converter;
pub mod error;
pub mod markdown;
pub mod model;
pub mod pdf;
pub mod pipeline;
pub mod route;

#[cfg(feature = "pdf-oxide")]
pub use backends::local::PdfOxide;
#[cfg(feature = "undoc")]
pub use backends::local::Undoc;
#[cfg(feature = "unpdf")]
pub use backends::local::Unpdf;
#[cfg(feature = "pdf-inspector")]
pub use backends::local::{OcrClassifier, PageClassification};

pub use converter::{
    Capabilities, Converter, Numbering, PageSelection, Request, Selection, Source,
    detect_mime_from_path, detect_mime_type, format_page_list, strip_mime_params,
};
pub use error::{Error, Result};
pub use markdown::{
    ExportOptions, ImageReferenceFormat, MarkerStyle, RenderOptions, create_image_reference,
    create_page_break,
};
pub use model::{
    Document, DocumentMetadata, Image, Page, PageUnit, RawDocument, RawPage, is_safe_image_id,
};
pub use pdf::PdfInfo;
pub use pipeline::{convert, convert_dir, convert_many};
pub use route::{MimePattern, RouteEntry, Router};
