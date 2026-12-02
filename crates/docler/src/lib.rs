//! Unified async Rust interface to local and remote document converters
//! with real page, slide, and sheet boundaries.

pub mod blocking;
pub mod converter;
pub mod error;
pub mod markdown;
pub mod model;
pub mod pdf;
pub mod pipeline;
pub mod route;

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
