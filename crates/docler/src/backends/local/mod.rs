#[cfg(feature = "calamine")]
pub mod calamine;
#[cfg(feature = "csv")]
pub mod csv;
#[cfg(feature = "docling")]
pub mod docling;
#[cfg(feature = "docling")]
pub mod docling_models;
#[cfg(any(feature = "html", feature = "text", feature = "docling"))]
mod embedded_images;
#[cfg(any(feature = "unpdf", feature = "pdf-oxide"))]
mod form_fields;
#[cfg(feature = "html")]
pub mod html;
#[cfg(feature = "pdf-inspector")]
pub mod ocr_classifier;
#[cfg(feature = "pdf-oxide")]
mod page_layout;
#[cfg(feature = "pdf-oxide")]
pub mod pdf_layout;
#[cfg(feature = "pdf-oxide")]
pub mod pdf_oxide;
#[cfg(any(feature = "calamine", feature = "csv"))]
mod sheet_table;
#[cfg(feature = "text")]
pub mod text;
#[cfg(any(feature = "html", feature = "text", feature = "csv"))]
mod text_decode;
#[cfg(feature = "undoc")]
pub mod undoc;
#[cfg(feature = "unpdf")]
pub mod unpdf;

#[cfg(feature = "calamine")]
pub use calamine::Calamine;
#[cfg(feature = "csv")]
pub use csv::{Csv, CsvDelimiter};
#[cfg(feature = "docling")]
pub use docling::Docling;
#[cfg(feature = "docling")]
pub use docling_models::{DOCLING_MODELS_ENV, docling_models_dir, download_docling_models};
#[cfg(feature = "html")]
pub use html::Html;
#[cfg(feature = "pdf-inspector")]
pub use ocr_classifier::{OcrClassifier, PageClassification};
#[cfg(feature = "pdf-oxide")]
pub use pdf_layout::PdfLayout;
#[cfg(feature = "pdf-oxide")]
pub use pdf_oxide::PdfOxide;
#[cfg(feature = "text")]
pub use text::Text;
#[cfg(feature = "undoc")]
pub use undoc::Undoc;
#[cfg(feature = "unpdf")]
pub use unpdf::Unpdf;
