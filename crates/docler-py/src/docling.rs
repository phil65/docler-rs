//! Where docling.rs finds its models and ONNX Runtime: it only reads environment variables.

use std::ffi::OsStr;
use std::path::PathBuf;

use docler::{ConverterConfig, DOCLING_MODELS_ENV, docling_models_dir};
use pyo3::prelude::*;

const LIBRARY_ENV: &str = "ORT_DYLIB_PATH";

/// Set the variables the user has not set. They count until docling's first conversion of a PDF
/// or an image, so this runs whenever a converter with `docling` is made.
///
/// Nothing is an error here: e-mails, odt, rtf and epub need neither of the two, and the
/// conversion of a PDF or an image says what is missing.
pub fn prepare(py: Python<'_>) -> PyResult<()> {
    if is_unset(DOCLING_MODELS_ENV) {
        set(DOCLING_MODELS_ENV, docling_models_dir().as_ref());
    }
    if is_unset(LIBRARY_ENV) {
        let library = py
            .import("docler_rs._docling")?
            .call_method0("onnxruntime_library")?
            .extract::<Option<PathBuf>>()?;
        if let Some(library) = library {
            set(LIBRARY_ENV, library.as_ref());
        }
    }
    Ok(())
}

/// docling.rs takes an empty variable for a missing one, too.
fn is_unset(name: &str) -> bool {
    std::env::var_os(name).is_none_or(|value| value.is_empty())
}

fn set(name: &str, value: &OsStr) {
    // SAFETY: other threads may run, such as those of another conversion. The Rust code in this
    // library reads variables through `std::env`, whose lock this takes, too; that is why it is
    // not done with Python's `os.environ`, which does not. C code that reads one at this moment
    // (the name resolution of an old glibc) is as exposed as to any change of `os.environ`. It
    // happens at most once for each variable.
    unsafe { std::env::set_var(name, value) };
}

/// Whether a converter of this configuration can be `docling`.
pub fn is_used(config: &ConverterConfig) -> bool {
    match config {
        ConverterConfig::Docling(_) => true,
        ConverterConfig::Hybrid { text, ocr, .. } => is_used(text) || is_used(ocr),
        ConverterConfig::Router { routes } => routes.iter().any(|route| is_used(&route.converter)),
        _ => false,
    }
}
