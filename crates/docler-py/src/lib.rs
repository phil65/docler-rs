mod batch;
mod docling;
mod error;
mod json_conv;
mod model;

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use docler::{
    Converter as DoclerConverter, ConverterConfig, PageImageOptions, PageSelection, Region,
    Request, Source, convert as docler_convert, detect_mime_type, pdf,
};
use futures::stream::{self, StreamExt as _};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList};
use secrecy::{ExposeSecret as _, SecretString};

use crate::batch::{Batch, Key, forward};
use crate::error::{ConfigError, DoclerError, docler_err_to_py, docler_err_to_py_detached};
use crate::json_conv::{json_to_py, py_to_json};
use crate::model::{PyDocument, PyImage, PyPage, PyPageImage};

enum InputSource {
    Path(PathBuf),
    Bytes(Bytes),
}

fn extract_source(source: &Bound<'_, PyAny>) -> PyResult<InputSource> {
    // Check `bytes` first so raw file bytes are never misinterpreted as a filesystem path.
    if let Ok(b) = source.cast::<PyBytes>() {
        return Ok(InputSource::Bytes(Bytes::copy_from_slice(b.as_bytes())));
    }
    if let Ok(path) = source.extract::<PathBuf>() {
        return Ok(InputSource::Path(path));
    }
    Err(PyTypeError::new_err(
        "source must be a path (str or os.PathLike) or bytes",
    ))
}

async fn load_source(
    input: InputSource,
    mime_type: Option<String>,
    filename: Option<String>,
) -> docler::Result<Source> {
    match input {
        InputSource::Path(path) => {
            let data = Bytes::from(tokio::fs::read(&path).await?);
            let mime = mime_type.unwrap_or_else(|| detect_mime_type(&data, Some(&path)));
            let name = filename.unwrap_or_else(|| path.display().to_string());
            Ok(Source {
                data,
                mime_type: mime,
                name: Some(name),
            })
        }
        InputSource::Bytes(data) => {
            let mime = mime_type
                .unwrap_or_else(|| detect_mime_type(&data, filename.as_deref().map(Path::new)));
            let mut src = Source::from_bytes(data, mime);
            if let Some(name) = filename {
                src = src.with_name(name);
            }
            Ok(src)
        }
    }
}

async fn load_bytes(input: InputSource) -> docler::Result<Bytes> {
    match input {
        InputSource::Path(path) => Ok(Bytes::from(tokio::fs::read(&path).await?)),
        InputSource::Bytes(data) => Ok(data),
    }
}

enum RawConverterConfig {
    DefaultUnpdf,
    JsonString(String),
    JsonValue(serde_json::Value),
}

fn extract_raw_config(config: &Bound<'_, PyAny>) -> PyResult<RawConverterConfig> {
    if let Ok(s) = config.extract::<String>() {
        return Ok(RawConverterConfig::JsonString(s));
    }
    if config.is_instance_of::<PyDict>() {
        let val = py_to_json(config)?;
        return Ok(RawConverterConfig::JsonValue(val));
    }
    if let Ok(to_dict) = config.getattr("to_config_dict")
        && to_dict.is_callable()
    {
        let dict = to_dict.call0()?;
        if !dict.is_instance_of::<PyDict>() {
            return Err(PyTypeError::new_err("to_config_dict() must return a dict"));
        }
        let val = py_to_json(&dict)?;
        return Ok(RawConverterConfig::JsonValue(val));
    }
    Err(PyTypeError::new_err(
        "converter config must be a config model, dict, or JSON string",
    ))
}

impl RawConverterConfig {
    /// Parse the configuration and, if it has a `docling` converter, let that find its libraries.
    fn parse(self, py: Python<'_>) -> PyResult<ConverterConfig> {
        let config = self.parse_config()?;
        if docling::is_used(&config) {
            docling::prepare(py)?;
        }
        Ok(config)
    }

    fn parse_config(self) -> PyResult<ConverterConfig> {
        let res = match self {
            Self::DefaultUnpdf => return Ok(ConverterConfig::Unpdf(Default::default())),
            Self::JsonString(s) => serde_json::from_str::<ConverterConfig>(&s),
            Self::JsonValue(v) => serde_json::from_value::<ConverterConfig>(v),
        };
        res.map_err(|e| ConfigError::new_err(format!("invalid converter config: {e}")))
    }
}

fn build_request(
    pages: Option<String>,
    password: Option<SecretString>,
    languages: Option<Vec<String>>,
    images: bool,
) -> docler::Result<Request> {
    let mut req = match pages {
        Some(spec) => Request::pages(&spec)?,
        None => Request::default(),
    };
    req.password = password;
    if let Some(langs) = languages {
        req = req.with_languages(langs);
    }
    req = req.with_images(images);
    Ok(req)
}

/// Reusable async document converter built from a config model, dict, or JSON string.
///
/// Its `convert` needs a running event loop when called. The public `docler_rs.Converter`
/// subclasses it with an `async def convert`, so calling and awaiting can happen apart.
#[pyclass(frozen, subclass, name = "Converter", module = "docler_rs._docler_rs")]
pub struct PyConverter {
    inner: Arc<dyn DoclerConverter>,
}

#[pymethods]
impl PyConverter {
    #[new]
    fn new(py: Python<'_>, config: &Bound<'_, PyAny>) -> PyResult<Self> {
        let raw = extract_raw_config(config)?;
        let cfg = raw.parse(py)?;
        let inner = cfg.build().map_err(|e| docler_err_to_py(py, e))?;
        Ok(Self { inner })
    }

    /// Human-readable converter identifier (e.g. `"unpdf"`, `"mistral"`, `"hybrid(unpdf+mistral)"`).
    #[getter]
    fn name(&self) -> String {
        self.inner.name().into_owned()
    }

    /// MIME types supported by this converter.
    #[getter]
    fn mime_types(&self) -> Vec<String> {
        self.inner
            .mime_types()
            .into_iter()
            .map(Cow::into_owned)
            .collect()
    }

    /// Convert a file path or raw document bytes asynchronously.
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (source, *, pages = None, password = None, languages = None, images = true, mime_type = None, filename = None))]
    fn convert<'py>(
        &self,
        py: Python<'py>,
        source: &Bound<'py, PyAny>,
        pages: Option<String>,
        password: Option<String>,
        languages: Option<Vec<String>>,
        images: bool,
        mime_type: Option<String>,
        filename: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let input = extract_source(source)?;
        let password = password.map(SecretString::from);
        let converter = Arc::clone(&self.inner);

        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let req = build_request(pages, password, languages, images)
                .map_err(docler_err_to_py_detached)?;
            let src = load_source(input, mime_type, filename)
                .await
                .map_err(docler_err_to_py_detached)?;
            let doc = docler_convert(converter.as_ref(), src, &req)
                .await
                .map_err(docler_err_to_py_detached)?;
            Ok(PyDocument::new(doc))
        })
    }

    /// Convert several files or raw documents: `(index, document or exception)` as they finish.
    #[pyo3(signature = (sources, *, concurrency, pages = None, languages = None, images = true))]
    fn convert_many(
        &self,
        py: Python<'_>,
        sources: Vec<Bound<'_, PyAny>>,
        concurrency: usize,
        pages: Option<String>,
        languages: Option<Vec<String>>,
        images: bool,
    ) -> PyResult<Batch> {
        let inputs = sources
            .iter()
            .map(extract_source)
            .collect::<PyResult<Vec<_>>>()?;
        let req =
            build_request(pages, None, languages, images).map_err(|e| docler_err_to_py(py, e))?;
        let converter = Arc::clone(&self.inner);
        let concurrency = concurrency.max(1);
        Ok(Batch::spawn(concurrency, |sender| async move {
            // Not docler's `convert_many`: that has every document in memory from the start.
            let (converter, req) = (converter.as_ref(), &req);
            let results = stream::iter(inputs.into_iter().enumerate())
                .map(|(index, input)| async move {
                    let result = match load_source(input, None, None).await {
                        Ok(source) => docler_convert(converter, source, req).await,
                        Err(err) => Err(err),
                    };
                    (Key::Index(index), result)
                })
                .buffer_unordered(concurrency);
            forward(results, sender).await;
        }))
    }

    /// Convert the files of a folder: `(path, document or exception)` as they finish.
    #[pyo3(signature = (path, *, concurrency, pages = None, languages = None, images = true))]
    fn convert_dir(
        &self,
        py: Python<'_>,
        path: PathBuf,
        concurrency: usize,
        pages: Option<String>,
        languages: Option<Vec<String>>,
        images: bool,
    ) -> PyResult<Batch> {
        let req =
            build_request(pages, None, languages, images).map_err(|e| docler_err_to_py(py, e))?;
        let converter = Arc::clone(&self.inner);
        let concurrency = concurrency.max(1);
        Ok(Batch::spawn(concurrency, |sender| async move {
            let results = docler::convert_dir(converter.as_ref(), path, &req, concurrency)
                .map(|(path, result)| (Key::Path(path), result));
            forward(results, sender).await;
        }))
    }

    fn __repr__(&self) -> String {
        format!("Converter({:?})", self.inner.name())
    }
}

/// Convert a file path or raw bytes asynchronously with a one-off converter configuration.
#[allow(clippy::too_many_arguments)]
#[pyfunction]
#[pyo3(signature = (source, converter = None, *, pages = None, password = None, languages = None, images = true, mime_type = None, filename = None))]
fn convert<'py>(
    py: Python<'py>,
    source: &Bound<'py, PyAny>,
    converter: Option<&Bound<'py, PyAny>>,
    pages: Option<String>,
    password: Option<String>,
    languages: Option<Vec<String>>,
    images: bool,
    mime_type: Option<String>,
    filename: Option<String>,
) -> PyResult<Bound<'py, PyAny>> {
    let input = extract_source(source)?;
    let raw_cfg = match converter {
        Some(cfg) => extract_raw_config(cfg)?,
        None => RawConverterConfig::DefaultUnpdf,
    };
    let password = password.map(SecretString::from);
    let cfg = raw_cfg.parse(py)?;

    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let conv = cfg.build().map_err(docler_err_to_py_detached)?;
        let req =
            build_request(pages, password, languages, images).map_err(docler_err_to_py_detached)?;
        let src = load_source(input, mime_type, filename)
            .await
            .map_err(docler_err_to_py_detached)?;
        let doc = docler_convert(conv.as_ref(), src, &req)
            .await
            .map_err(docler_err_to_py_detached)?;
        Ok(PyDocument::new(doc))
    })
}

/// Inspect a PDF file or raw PDF bytes off the event loop.
#[pyfunction]
#[pyo3(signature = (source, *, password = None))]
fn pdf_info<'py>(
    py: Python<'py>,
    source: &Bound<'py, PyAny>,
    password: Option<String>,
) -> PyResult<Bound<'py, PyAny>> {
    let input = extract_source(source)?;
    let password = password.map(SecretString::from);

    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let data = load_bytes(input).await.map_err(docler_err_to_py_detached)?;
        let info = tokio::task::spawn_blocking(move || {
            pdf::inspect_pdf(&data, password.as_ref().map(SecretString::expose_secret))
        })
        .await
        .map_err(|e| DoclerError::new_err(format!("PDF inspection task failed: {e}")))?
        .map_err(docler_err_to_py_detached)?;

        Python::attach(|py| {
            let dict = PyDict::new(py);
            dict.set_item("page_count", info.page_count)?;
            dict.set_item("file_size", info.file_size)?;
            dict.set_item("is_encrypted", info.is_encrypted)?;
            dict.set_item("title", info.title)?;
            dict.set_item("author", info.author)?;
            Ok(dict.unbind())
        })
    })
}

/// Render pages of a PDF, or a region of them, as PNG images off the event loop.
#[pyfunction]
#[pyo3(signature = (source, pages, *, region = None, dpi = 150.0, max_size = None, timeout = 30.0, password = None))]
#[allow(clippy::too_many_arguments)]
fn render_pages<'py>(
    py: Python<'py>,
    source: &Bound<'py, PyAny>,
    pages: &str,
    region: Option<(f32, f32, f32, f32)>,
    dpi: f32,
    max_size: Option<u32>,
    timeout: f64,
    password: Option<String>,
) -> PyResult<Bound<'py, PyAny>> {
    let input = extract_source(source)?;
    let pages = PageSelection::parse(pages).map_err(|e| docler_err_to_py(py, e))?;
    let region = match region {
        Some((left, top, right, bottom)) => {
            Region::new(left, top, right, bottom).map_err(|e| docler_err_to_py(py, e))?
        }
        None => Region::PAGE,
    };
    let options = PageImageOptions {
        region,
        dpi,
        max_size,
        timeout: Duration::try_from_secs_f64(timeout)
            .map_err(|e| PyValueError::new_err(format!("timeout {timeout}: {e}")))?,
    };
    let password = password.map(SecretString::from);

    pyo3_async_runtimes::tokio::future_into_py(py, async move {
        let data = load_bytes(input).await.map_err(docler_err_to_py_detached)?;
        let images = tokio::task::spawn_blocking(move || {
            let password = password.as_ref().map(SecretString::expose_secret);
            docler::render_pages(&data, &pages, password, &options)
        })
        .await
        .map_err(|e| DoclerError::new_err(format!("PDF rendering task failed: {e}")))?
        .map_err(docler_err_to_py_detached)?;
        let images = images.into_iter().map(|inner| PyPageImage { inner });
        Ok(images.collect::<Vec<_>>())
    })
}

/// List all compiled-in converters and their capabilities without reading environment API keys.
#[pyfunction]
fn converters<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
    let out = PyList::empty(py);
    for info in docler::builtin_converters() {
        let entry = PyDict::new(py);
        entry.set_item("name", info.name)?;
        entry.set_item("mime_types", info.mime_types)?;
        entry.set_item("remote", info.remote)?;
        entry.set_item("images", info.images)?;
        entry.set_item("price_per_page_usd", info.price_per_page_usd)?;
        out.append(entry)?;
    }

    Ok(out)
}

/// Return the JSON Schema for `ConverterConfig` as a Python dict.
#[pyfunction]
fn config_schema<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
    let value = serde_json::to_value(ConverterConfig::json_schema())
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    json_to_py(py, &value)
}

/// The folder for the docling models: `DOCLING_RS_MODELS_DIR`, else one in the user's cache.
#[pyfunction]
fn docling_models_dir() -> PathBuf {
    docler::docling_models_dir()
}

/// Run the `docler-rs` command line with `argv` (program name first) and return its exit code.
///
/// Used by the `docler-rs` console script; runs without holding the GIL.
#[pyfunction]
fn cli_main(py: Python<'_>, argv: Vec<String>) -> PyResult<i32> {
    docling::prepare(py)?;
    Ok(py.detach(|| docler_cli::main_from_args(argv)))
}

#[pymodule]
fn _docler_rs(py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add_class::<PyConverter>()?;
    m.add_class::<PyDocument>()?;
    m.add_class::<PyPage>()?;
    m.add_class::<PyImage>()?;
    m.add_class::<PyPageImage>()?;
    m.add_function(wrap_pyfunction!(convert, m)?)?;
    m.add_function(wrap_pyfunction!(pdf_info, m)?)?;
    m.add_function(wrap_pyfunction!(render_pages, m)?)?;
    m.add_function(wrap_pyfunction!(converters, m)?)?;
    m.add_function(wrap_pyfunction!(config_schema, m)?)?;
    m.add_function(wrap_pyfunction!(docling_models_dir, m)?)?;
    m.add_function(wrap_pyfunction!(cli_main, m)?)?;
    error::register_exceptions(py, m)?;
    Ok(())
}
