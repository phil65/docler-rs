pub mod http;

#[cfg(feature = "azure")]
pub mod azure;
#[cfg(feature = "datalab")]
pub mod datalab;
#[cfg(feature = "docling-serve")]
pub mod docling_serve;
#[cfg(feature = "llamaparse")]
pub mod llamaparse;
#[cfg(feature = "mistral")]
pub mod mistral;
#[cfg(feature = "upstage")]
pub mod upstage;

#[cfg(feature = "azure")]
pub use azure::AzureDocIntelligence;
#[cfg(feature = "datalab")]
pub use datalab::DataLab;
#[cfg(feature = "docling-serve")]
pub use docling_serve::DoclingServe;
#[cfg(feature = "llamaparse")]
pub use llamaparse::LlamaParse;
#[cfg(feature = "mistral")]
pub use mistral::Mistral;
#[cfg(feature = "upstage")]
pub use upstage::Upstage;
