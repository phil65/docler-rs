use std::path::PathBuf;

use docler::{ExportOptions, ImageReferenceFormat, MarkerStyle, PageUnit, RenderOptions};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBytes, PyDict, PyTuple};

use crate::error::docler_err_to_py;
use crate::json_conv::{json_map_to_py_dict, json_to_py};

fn page_unit_str(unit: PageUnit) -> &'static str {
    match unit {
        PageUnit::PdfPage => "pdf_page",
        PageUnit::Slide => "slide",
        PageUnit::Sheet => "sheet",
        PageUnit::ExplicitBreak => "explicit_break",
        PageUnit::Whole => "whole",
    }
}

fn format_opt_str(opt: Option<&str>) -> String {
    match opt {
        Some(s) => format!("{s:?}"),
        None => "None".to_owned(),
    }
}

fn format_opt_u32(opt: Option<u32>) -> String {
    match opt {
        Some(n) => n.to_string(),
        None => "None".to_owned(),
    }
}

/// One page, slide, sheet, or section of a converted document.
#[pyclass(frozen, name = "Page", module = "docler_rs")]
#[derive(Clone)]
pub struct PyPage {
    pub(crate) inner: docler::Page,
}

#[pymethods]
impl PyPage {
    /// 1-based position in the source document.
    #[getter]
    fn number(&self) -> u32 {
        self.inner.number
    }

    /// Optional label (sheet/slide name, printed page label).
    #[getter]
    fn label(&self) -> Option<&str> {
        self.inner.label.as_deref()
    }

    /// Markdown content of this page.
    #[getter]
    fn markdown(&self) -> &str {
        &self.inner.markdown
    }

    /// Whether the OCR classifier flagged this page, if it ran.
    #[getter]
    fn needs_ocr(&self) -> Option<bool> {
        self.inner.needs_ocr
    }

    /// Backend-specific per-page metadata.
    #[getter]
    fn extra<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        json_map_to_py_dict(py, &self.inner.extra)
    }

    fn __repr__(&self) -> String {
        format!(
            "Page(number={}, label={}, chars={})",
            self.inner.number,
            format_opt_str(self.inner.label.as_deref()),
            self.inner.markdown.chars().count(),
        )
    }
}

/// An image extracted from a converted document.
#[pyclass(frozen, name = "Image", module = "docler_rs")]
#[derive(Clone)]
pub struct PyImage {
    pub(crate) inner: docler::Image,
}

#[pymethods]
impl PyImage {
    /// Unique identifier within the document (e.g. `"img-0"`).
    #[getter]
    fn id(&self) -> &str {
        &self.inner.id
    }

    /// 1-based source page number the image belongs to, if known.
    #[getter]
    fn page(&self) -> Option<u32> {
        self.inner.page
    }

    /// Image MIME type (e.g. `"image/png"`).
    #[getter]
    fn mime_type(&self) -> &str {
        &self.inner.mime_type
    }

    /// Raw image bytes.
    #[getter]
    fn data<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.inner.data)
    }

    /// Optional alt text / description.
    #[getter]
    fn description(&self) -> Option<&str> {
        self.inner.description.as_deref()
    }

    /// Canonical filename `{id}.{ext}` used in Markdown image references.
    #[getter]
    fn filename(&self) -> String {
        self.inner.filename()
    }

    fn __repr__(&self) -> String {
        format!(
            "Image(id={:?}, page={}, mime_type={:?}, size={})",
            self.inner.id,
            format_opt_u32(self.inner.page),
            self.inner.mime_type,
            self.inner.data.len(),
        )
    }
}

/// A page of a PDF, or a region of it, rendered as an image.
#[pyclass(frozen, name = "PageImage", module = "docler_rs")]
pub struct PyPageImage {
    pub(crate) inner: docler::PageImage,
}

#[pymethods]
impl PyPageImage {
    /// 1-based source page number.
    #[getter]
    fn page(&self) -> u32 {
        self.inner.page
    }

    /// Width in pixels.
    #[getter]
    fn width(&self) -> u32 {
        self.inner.width
    }

    /// Height in pixels.
    #[getter]
    fn height(&self) -> u32 {
        self.inner.height
    }

    /// Image MIME type (`"image/png"`).
    #[getter]
    fn mime_type(&self) -> &'static str {
        docler::PageImage::MIME_TYPE
    }

    /// Image bytes.
    #[getter]
    fn data<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.inner.data)
    }

    /// What the page has and the renderer could not paint (e.g. `["3 images"]`).
    #[getter]
    fn missing(&self) -> Vec<String> {
        self.inner.missing.clone()
    }

    fn __repr__(&self) -> String {
        format!(
            "PageImage(page={}, width={}, height={}, size={}, missing={:?})",
            self.inner.page,
            self.inner.width,
            self.inner.height,
            self.inner.data.len(),
            self.inner.missing,
        )
    }
}

/// A converted document with structured pages, images, and metadata.
#[pyclass(frozen, name = "Document", module = "docler_rs")]
pub struct PyDocument {
    pub(crate) inner: docler::Document,
    /// `Page` / `Image` objects, built on first access and reused: building them copies every
    /// page's Markdown and every image's bytes, so it must not happen on each `doc.pages[i]`.
    pages_cache: PyOnceLock<Py<PyTuple>>,
    images_cache: PyOnceLock<Py<PyTuple>>,
}

impl PyDocument {
    pub(crate) fn new(inner: docler::Document) -> Self {
        Self {
            inner,
            pages_cache: PyOnceLock::new(),
            images_cache: PyOnceLock::new(),
        }
    }
}

#[pymethods]
impl PyDocument {
    /// Pages in ascending order by `number` (built once, then cached).
    #[getter]
    fn pages<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        let pages = self
            .pages_cache
            .get_or_try_init(py, || -> PyResult<Py<PyTuple>> {
                let items = self
                    .inner
                    .pages
                    .iter()
                    .cloned()
                    .map(|inner| Py::new(py, PyPage { inner }))
                    .collect::<PyResult<Vec<_>>>()?;
                Ok(PyTuple::new(py, items)?.unbind())
            })?;
        Ok(pages.bind(py).clone())
    }

    /// Extracted images referenced by pages, or full-page renders (built once, then cached).
    #[getter]
    fn images<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        let images = self
            .images_cache
            .get_or_try_init(py, || -> PyResult<Py<PyTuple>> {
                let items = self
                    .inner
                    .images
                    .iter()
                    .cloned()
                    .map(|inner| Py::new(py, PyImage { inner }))
                    .collect::<PyResult<Vec<_>>>()?;
                Ok(PyTuple::new(py, items)?.unbind())
            })?;
        Ok(images.bind(py).clone())
    }

    /// Semantic meaning of each page (`"pdf_page"`, `"slide"`, `"sheet"`, `"explicit_break"`, or `"whole"`).
    #[getter]
    fn unit(&self) -> &'static str {
        page_unit_str(self.inner.unit)
    }

    /// Document-level metadata as a dictionary.
    #[getter]
    fn metadata<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let val = serde_json::to_value(&self.inner.metadata)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        json_to_py(py, &val)
    }

    /// Look up a page by its 1-based source number.
    fn page(&self, number: i64) -> Option<PyPage> {
        u32::try_from(number)
            .ok()
            .and_then(|n| self.inner.page(n))
            .cloned()
            .map(|inner| PyPage { inner })
    }

    /// Render the document as a single Markdown string.
    ///
    /// `markers` must be `"docler"`, `"comment"`, or `"none"`.
    #[pyo3(signature = (markers = "docler"))]
    fn markdown(&self, markers: &str) -> PyResult<String> {
        let style = match markers {
            "docler" => MarkerStyle::Docler,
            "comment" => MarkerStyle::Comment,
            "none" => MarkerStyle::None,
            other => {
                return Err(PyValueError::new_err(format!(
                    "invalid markers `{other}` (expected 'docler', 'comment', or 'none')"
                )));
            }
        };
        let opts = RenderOptions {
            markers: style,
            ..RenderOptions::default()
        };
        Ok(self.inner.markdown(&opts))
    }

    /// Serialize the document to a dict matching `docler::Document` JSON (images as base64).
    fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let val =
            serde_json::to_value(&self.inner).map_err(|e| PyValueError::new_err(e.to_string()))?;
        json_to_py(py, &val)
    }

    /// Export `document.md` and extracted images to `path`.
    #[pyo3(signature = (path, *, inline_images = false))]
    fn export_dir(&self, py: Python<'_>, path: PathBuf, inline_images: bool) -> PyResult<()> {
        let opts = ExportOptions {
            image_format: if inline_images {
                ImageReferenceFormat::InlineBase64
            } else {
                ImageReferenceFormat::FilePaths
            },
            ..ExportOptions::default()
        };
        let res = py.detach(|| self.inner.export_dir(&path, &opts));
        res.map_err(|e| docler_err_to_py(py, e))
    }

    fn __len__(&self) -> usize {
        self.inner.pages.len()
    }

    fn __repr__(&self) -> String {
        format!(
            "Document(pages={}, images={}, unit={:?}, converter={:?})",
            self.inner.pages.len(),
            self.inner.images.len(),
            page_unit_str(self.inner.unit),
            self.inner.metadata.converter,
        )
    }
}
