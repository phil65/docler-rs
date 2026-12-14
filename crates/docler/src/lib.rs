//! Unified async Rust interface to local and remote document converters
//! with real page, slide, and sheet boundaries.

pub mod backends;
pub mod blocking;
pub mod catalog;
#[cfg(feature = "config")]
pub mod config;
pub mod converter;
pub mod error;
#[cfg(feature = "hybrid")]
pub mod hybrid;
pub mod markdown;
pub mod model;
#[cfg(feature = "render")]
pub mod page_image;
pub mod pdf;
pub mod pipeline;
pub mod route;

#[cfg(feature = "calamine")]
pub use backends::local::Calamine;
#[cfg(feature = "html")]
pub use backends::local::Html;
#[cfg(feature = "text")]
pub use backends::local::Text;
#[cfg(feature = "undoc")]
pub use backends::local::Undoc;
#[cfg(feature = "unpdf")]
pub use backends::local::Unpdf;
#[cfg(feature = "csv")]
pub use backends::local::{Csv, CsvDelimiter};
#[cfg(feature = "docling")]
pub use backends::local::{
    DOCLING_MODELS_ENV, Docling, docling_models_dir, download_docling_models,
};
#[cfg(feature = "pdf-inspector")]
pub use backends::local::{OcrClassifier, PageClassification};
#[cfg(feature = "pdf-oxide")]
pub use backends::local::{PdfLayout, PdfOxide};
#[cfg(feature = "azure")]
pub use backends::remote::AzureDocIntelligence;
#[cfg(feature = "datalab")]
pub use backends::remote::DataLab;
#[cfg(feature = "docling-serve")]
pub use backends::remote::DoclingServe;
#[cfg(feature = "llamaparse")]
pub use backends::remote::LlamaParse;
#[cfg(feature = "mistral")]
pub use backends::remote::Mistral;
#[cfg(feature = "upstage")]
pub use backends::remote::Upstage;
#[cfg(feature = "config")]
pub use config::ConverterConfig;
#[cfg(feature = "hybrid")]
pub use hybrid::HybridPdf;

pub use catalog::{ConverterInfo, builtin_converters};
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
#[cfg(feature = "render")]
pub use page_image::{PageImage, PageImageOptions, Region, render_pages};
pub use pdf::PdfInfo;
pub use pipeline::{convert, convert_dir, convert_many};
pub use route::{MimePattern, RouteEntry, Router};
