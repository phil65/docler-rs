use std::collections::HashSet;

use bytes::Bytes;
use lopdf::encryption::DecryptionError;
use lopdf::{Document as LopdfDocument, LoadOptions, Object};

use crate::converter::PageSelection;
use crate::error::{Error, Result};

/// Basic metadata extracted from a PDF file via `lopdf`.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfInfo {
    pub page_count: u32,
    pub file_size: usize,
    pub is_encrypted: bool,
    pub title: Option<String>,
    pub author: Option<String>,
}

/// Output of a single-parse [`prepare_pdf`] pass (inspect + optional decrypt + resolve selection +
/// optional slice).
#[derive(Debug, Clone)]
pub(crate) struct PreparedPdf {
    pub info: PdfInfo,
    pub resolved_pages: Option<Vec<u32>>,
    pub data: Bytes,
    pub decrypted: bool,
    pub sliced: bool,
}

/// Load a PDF from memory with `lopdf`, attempting decryption with `password` (or `""` when
/// `None`) during load so encrypted object streams are decoded cleanly in one pass.
pub(crate) fn load_pdf_mem(data: &[u8], password: Option<&str>) -> Result<LopdfDocument> {
    let opts = LoadOptions::with_password(password.unwrap_or(""));
    LopdfDocument::load_mem_with_options(data, opts).map_err(|e| match e {
        lopdf::Error::InvalidPassword
        | lopdf::Error::Decryption(DecryptionError::IncorrectPassword) => Error::WrongPassword,
        other => Error::Pdf(other.to_string()),
    })
}

/// Parse a PDF **once** to inspect metadata, decrypt (when `!backend_supports_password`),
/// resolve any [`PageSelection`], and slice (when `should_slice` is true).
///
/// Designed to run inside `tokio::task::spawn_blocking` so PDF work never stalls an async worker.
pub(crate) fn prepare_pdf(
    data: Bytes,
    password: Option<&str>,
    backend_supports_password: bool,
    selection: Option<&PageSelection>,
    should_slice: bool,
) -> Result<PreparedPdf> {
    let mut doc = load_pdf_mem(&data, password)?;
    let was_encrypted = doc.was_encrypted();

    let page_count = u32::try_from(doc.get_pages().len())
        .map_err(|_| Error::Pdf("PDF page count exceeds u32::MAX".to_owned()))?;
    let (title, author) = extract_info_fields(&doc);

    let info = PdfInfo {
        page_count,
        file_size: data.len(),
        is_encrypted: was_encrypted,
        title,
        author,
    };

    let resolved_pages = match selection {
        Some(sel) => Some(sel.resolve(page_count)?),
        None => None,
    };

    let decrypted = was_encrypted && !backend_supports_password;
    let sliced = should_slice && resolved_pages.is_some();

    if sliced {
        let keep: HashSet<u32> = resolved_pages
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .copied()
            .collect();
        let to_delete: Vec<u32> = (1..=page_count).filter(|p| !keep.contains(p)).collect();
        if !to_delete.is_empty() {
            doc.delete_pages(&to_delete);
            doc.prune_objects();
        }
    }

    let out_data = if decrypted || sliced {
        let mut out = Vec::new();
        doc.save_to(&mut out)
            .map_err(|e| Error::Pdf(format!("failed to serialize prepared PDF: {e}")))?;
        Bytes::from(out)
    } else {
        data
    };

    Ok(PreparedPdf {
        info,
        resolved_pages,
        data: out_data,
        decrypted,
        sliced,
    })
}

/// Inspect a PDF in memory (page count, encryption status, title/author).
///
/// If the PDF is encrypted, tries `password` (or empty password `""` when `None`).
pub fn inspect_pdf(data: &[u8], password: Option<&str>) -> Result<PdfInfo> {
    let doc = load_pdf_mem(data, password)?;
    let was_encrypted = doc.was_encrypted();

    let page_count = u32::try_from(doc.get_pages().len())
        .map_err(|_| Error::Pdf("PDF page count exceeds u32::MAX".to_owned()))?;
    let (title, author) = extract_info_fields(&doc);

    Ok(PdfInfo {
        page_count,
        file_size: data.len(),
        is_encrypted: was_encrypted,
        title,
        author,
    })
}

/// Decrypt an encrypted PDF in memory and return decrypted PDF bytes.
///
/// If the PDF is not encrypted, returns a clone of `data` unchanged.
/// If encrypted and `password` is `None`, tries the empty password `""` first.
pub fn decrypt_pdf(data: &Bytes, password: Option<&str>) -> Result<Bytes> {
    let mut doc = load_pdf_mem(data, password)?;
    if !doc.was_encrypted() {
        return Ok(data.clone());
    }

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| Error::Pdf(format!("failed to serialize decrypted PDF: {e}")))?;
    Ok(Bytes::from(out))
}

/// Slice a PDF to keep only the specified 1-based page numbers (assumed sorted & unique).
pub fn slice_pdf(data: &[u8], keep_pages_one_based: &[u32]) -> Result<Bytes> {
    let mut doc = LopdfDocument::load_mem(data).map_err(|e| Error::Pdf(e.to_string()))?;
    let total = u32::try_from(doc.get_pages().len())
        .map_err(|_| Error::Pdf("PDF page count exceeds u32::MAX".to_owned()))?;

    let keep: HashSet<u32> = keep_pages_one_based.iter().copied().collect();
    let to_delete: Vec<u32> = (1..=total).filter(|p| !keep.contains(p)).collect();

    if !to_delete.is_empty() {
        doc.delete_pages(&to_delete);
        doc.prune_objects();
    }

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| Error::Pdf(format!("failed to serialize sliced PDF: {e}")))?;
    Ok(Bytes::from(out))
}

fn extract_info_fields(doc: &LopdfDocument) -> (Option<String>, Option<String>) {
    let Ok(info_ref) = doc.trailer.get(b"Info") else {
        return (None, None);
    };
    let Ok(info_id) = info_ref.as_reference() else {
        return (None, None);
    };
    let Ok(Object::Dictionary(dict)) = doc.get_object(info_id) else {
        return (None, None);
    };

    let get_str = |key: &[u8]| -> Option<String> {
        let obj = dict.get(key).ok()?;
        match obj {
            Object::String(bytes, _) => {
                let s = lopdf::decode_text_string(obj)
                    .unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned());
                let trimmed = s.trim().to_owned();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            }
            _ => None,
        }
    };

    (get_str(b"Title"), get_str(b"Author"))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
    }

    #[test]
    fn inspect_and_slice_pdf() {
        let data = fixture("pdf_sample_page_nums.pdf");
        let info = inspect_pdf(&data, None).unwrap();
        assert!(!info.is_encrypted);
        assert!(
            info.page_count >= 3,
            "expected at least 3 pages, got {}",
            info.page_count
        );

        let sliced = slice_pdf(&data, &[2, 3]).unwrap();
        let sliced_info = inspect_pdf(&sliced, None).unwrap();
        assert_eq!(sliced_info.page_count, 2);
    }

    #[test]
    fn decrypt_encrypted_pdf() {
        let data = Bytes::from(fixture("sample_encrypted.pdf"));

        // Wrong / missing password fails with WrongPassword
        assert!(matches!(
            inspect_pdf(&data, None),
            Err(Error::WrongPassword)
        ));
        assert!(matches!(
            inspect_pdf(&data, Some("wrong")),
            Err(Error::WrongPassword)
        ));

        // Correct password succeeds
        let info = inspect_pdf(&data, Some("secret")).unwrap();
        assert!(info.is_encrypted);
        assert!(info.page_count >= 3);

        // Decrypted bytes are no longer encrypted
        let decrypted = decrypt_pdf(&data, Some("secret")).unwrap();
        let dec_info = inspect_pdf(&decrypted, None).unwrap();
        assert!(!dec_info.is_encrypted);
        assert_eq!(dec_info.page_count, info.page_count);
    }
}
