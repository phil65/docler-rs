use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyValueError};
use pyo3::prelude::*;

create_exception!(
    docler_rs,
    DoclerError,
    PyException,
    "Base exception for all docler-rs errors."
);
create_exception!(
    docler_rs,
    UnsupportedError,
    DoclerError,
    "Raised when a converter does not support the input MIME type."
);
create_exception!(
    docler_rs,
    InvalidPageSelectionError,
    DoclerError,
    "Raised when a page selection string is invalid or exceeds the document page count."
);
create_exception!(
    docler_rs,
    MissingConfigError,
    DoclerError,
    "Raised when required configuration (such as an API key or endpoint) is missing."
);
create_exception!(
    docler_rs,
    PdfError,
    DoclerError,
    "Raised when reading, parsing, decrypting, or slicing a PDF fails."
);
create_exception!(
    docler_rs,
    WrongPasswordError,
    DoclerError,
    "Raised when a PDF is encrypted and the password is missing or incorrect."
);
create_exception!(
    docler_rs,
    BackendError,
    DoclerError,
    "Raised when a local or remote converter backend fails."
);
create_exception!(
    docler_rs,
    HttpError,
    DoclerError,
    "Raised when an HTTP request to a remote converter fails. Has `status` and `retryable` attributes."
);
create_exception!(
    docler_rs,
    ConversionTimeoutError,
    DoclerError,
    "Raised when a conversion times out."
);
create_exception!(
    docler_rs,
    ContractError,
    DoclerError,
    "Raised when a backend violates the docler pipeline contract."
);
create_exception!(
    docler_rs,
    ConfigError,
    DoclerError,
    "Raised when a converter configuration dict or JSON string is invalid or has unknown fields."
);

/// Register all exception types on the Python module.
pub fn register_exceptions(py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    let http_type = py.get_type::<HttpError>();
    http_type.setattr("status", py.None())?;
    http_type.setattr("retryable", false)?;

    m.add("DoclerError", py.get_type::<DoclerError>())?;
    m.add("UnsupportedError", py.get_type::<UnsupportedError>())?;
    m.add(
        "InvalidPageSelectionError",
        py.get_type::<InvalidPageSelectionError>(),
    )?;
    m.add("MissingConfigError", py.get_type::<MissingConfigError>())?;
    m.add("PdfError", py.get_type::<PdfError>())?;
    m.add("WrongPasswordError", py.get_type::<WrongPasswordError>())?;
    m.add("BackendError", py.get_type::<BackendError>())?;
    m.add("HttpError", http_type)?;
    m.add(
        "ConversionTimeoutError",
        py.get_type::<ConversionTimeoutError>(),
    )?;
    m.add("ContractError", py.get_type::<ContractError>())?;
    m.add("ConfigError", py.get_type::<ConfigError>())?;
    Ok(())
}

/// Convert a [`docler::Error`] into the matching Python exception.
pub fn docler_err_to_py(py: Python<'_>, err: docler::Error) -> PyErr {
    match err {
        docler::Error::Unsupported { .. } => UnsupportedError::new_err(err.to_string()),
        docler::Error::InvalidPageSelection { .. } => {
            InvalidPageSelectionError::new_err(err.to_string())
        }
        docler::Error::InvalidArgument(message) => PyValueError::new_err(message),
        docler::Error::MissingConfig(_) => MissingConfigError::new_err(err.to_string()),
        docler::Error::Pdf(_) => PdfError::new_err(err.to_string()),
        docler::Error::WrongPassword => WrongPasswordError::new_err(err.to_string()),
        docler::Error::Backend { .. } => BackendError::new_err(err.to_string()),
        docler::Error::Http {
            status, retryable, ..
        } => {
            let py_err = HttpError::new_err(err.to_string());
            let val = py_err.value(py);
            let _ = val.setattr("status", status);
            let _ = val.setattr("retryable", retryable);
            py_err
        }
        docler::Error::Timeout { .. } | docler::Error::RenderTimeout { .. } => {
            ConversionTimeoutError::new_err(err.to_string())
        }
        docler::Error::Contract { .. } => ContractError::new_err(err.to_string()),
        docler::Error::Io(io_err) => PyErr::from(io_err),
        other => DoclerError::new_err(other.to_string()),
    }
}

/// Convert a [`docler::Error`] into a Python exception from a context without a `Python` token.
pub fn docler_err_to_py_detached(err: docler::Error) -> PyErr {
    Python::attach(|py| docler_err_to_py(py, err))
}
