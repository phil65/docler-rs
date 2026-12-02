use crate::converter::{Converter, Request, Source};
use crate::error::Result;
use crate::model::Document;

/// Synchronous wrapper around [`crate::convert`] for callers without an active Tokio runtime.
///
/// Creates a single-threaded Tokio runtime for the duration of the call. Do not call this from
/// inside an existing Tokio runtime (use [`crate::convert`] directly there).
pub fn convert(converter: &dyn Converter, src: Source, req: &Request) -> Result<Document> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(crate::convert(converter, src, req))
}
