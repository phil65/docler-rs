#[cfg(feature = "pdf-inspector")]
pub mod ocr_classifier;
#[cfg(feature = "pdf-oxide")]
pub mod pdf_oxide;
#[cfg(feature = "undoc")]
pub mod undoc;
#[cfg(feature = "unpdf")]
pub mod unpdf;

#[cfg(feature = "pdf-inspector")]
pub use ocr_classifier::{OcrClassifier, PageClassification};
#[cfg(feature = "pdf-oxide")]
pub use pdf_oxide::PdfOxide;
#[cfg(feature = "undoc")]
pub use undoc::Undoc;
#[cfg(feature = "unpdf")]
pub use unpdf::Unpdf;
