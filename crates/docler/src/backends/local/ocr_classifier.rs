use bytes::Bytes;

use crate::error::{Error, Result};

/// Per-page OCR classification result (1-based page number).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageClassification {
    /// 1-based page number in the source PDF.
    pub page: u32,
    /// `true` if `pdf-inspector` flagged this page as needing OCR.
    pub needs_ocr: bool,
    /// Machine-readable reason when flagged (e.g. `"scanned"`, `"suspected_garbled_text"`).
    pub ocr_reason: Option<String>,
}

/// Per-page OCR classifier backed by `pdf-inspector`.
///
/// Intentionally **not** a [`crate::Converter`]: `pdf-inspector` blanks markdown on every page it
/// flags for OCR (including clean pages with false-positive `suspected_garbled_text`). Used by
/// `HybridPdf` and `docler-rs info` to decide which pages need OCR.
#[derive(Debug, Clone, Default)]
pub struct OcrClassifier;

impl OcrClassifier {
    /// Create a new classifier.
    #[must_use]
    pub fn new() -> Self {
        Self
    }

    /// Classify pages of a decrypted PDF in memory (blocking; use [`Self::classify`] in async
    /// code).
    ///
    /// `pages_one_based`: `None` classifies all pages; `Some(&[1, 3])` classifies only those
    /// 1-based pages. Returned [`PageClassification::page`] values are always **1-based**.
    pub fn classify_blocking(
        &self,
        data: &[u8],
        pages_one_based: Option<&[u32]>,
    ) -> Result<Vec<PageClassification>> {
        let zero_based: Option<Vec<u32>> =
            pages_one_based.map(|ps| ps.iter().filter_map(|&p| p.checked_sub(1)).collect());

        let result = pdf_inspector::extract_pages_markdown_mem(data, zero_based.as_deref())
            .map_err(|e| Error::Backend {
                converter: "pdf-inspector".to_owned(),
                message: e.to_string(),
            })?;

        Ok(result
            .pages
            .into_iter()
            .map(|p| PageClassification {
                page: p.page + 1,
                needs_ocr: p.needs_ocr,
                ocr_reason: p.ocr_reason,
            })
            .collect())
    }

    /// Async wrapper running [`Self::classify_blocking`] on a blocking Tokio worker.
    pub async fn classify(
        &self,
        data: Bytes,
        pages_one_based: Option<Vec<u32>>,
    ) -> Result<Vec<PageClassification>> {
        let classifier = self.clone();
        tokio::task::spawn_blocking(move || {
            classifier.classify_blocking(&data, pages_one_based.as_deref())
        })
        .await
        .map_err(|e| Error::Backend {
            converter: "pdf-inspector".to_owned(),
            message: format!("classifier task panicked: {e}"),
        })?
    }
}
