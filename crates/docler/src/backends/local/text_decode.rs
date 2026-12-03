//! Byte-to-`String` decoding for text-based inputs (HTML, plain text, Markdown).
//!
//! The encoding is taken from, in order: a byte-order mark, the `charset` parameter of the
//! source MIME type, and (HTML only) a `<meta charset>` / `<meta http-equiv>` declaration in the
//! first 1024 bytes. Without any declaration the bytes must be UTF-8; HTML then falls back to
//! `windows-1252`, the HTML standard's default for undeclared legacy documents. Malformed byte
//! sequences are an error, never silently replaced.

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

use crate::error::{Error, Result};

/// How many leading bytes the HTML `<meta>` prescan looks at (as in the HTML standard).
const META_PRESCAN_BYTES: usize = 1024;

/// Which declarations [`decode`] may consult beyond the BOM and MIME `charset` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextKind {
    /// HTML: also scans `<meta>` declarations; falls back to `windows-1252`.
    Html,
    /// Plain text / Markdown: undeclared input must be UTF-8.
    #[cfg_attr(not(any(feature = "text", feature = "csv")), allow(dead_code))]
    Plain,
}

/// A decoded document and the encoding it was read with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decoded {
    pub text: String,
    /// WHATWG name of the encoding that was used (e.g. `"UTF-8"`, `"windows-1252"`).
    pub encoding: &'static str,
}

/// Decode `data` (see the module docs for how the encoding is chosen).
pub(crate) fn decode(
    converter: &str,
    data: &[u8],
    mime_type: &str,
    kind: TextKind,
) -> Result<Decoded> {
    if let Some((encoding, bom_len)) = Encoding::for_bom(data) {
        return decode_strict(converter, encoding, &data[bom_len..]);
    }
    if let Some(encoding) = charset_from_mime(mime_type) {
        return decode_strict(converter, encoding, data);
    }
    if kind == TextKind::Html
        && let Some(encoding) = charset_from_meta(data)
    {
        return decode_strict(converter, encoding, data);
    }
    match std::str::from_utf8(data) {
        Ok(text) => Ok(Decoded {
            text: text.to_owned(),
            encoding: UTF_8.name(),
        }),
        Err(err) => match kind {
            TextKind::Html => decode_strict(converter, WINDOWS_1252, data),
            TextKind::Plain => Err(Error::Backend {
                converter: converter.to_owned(),
                message: format!(
                    "input is not valid UTF-8 ({err}) and declares no charset; pass the MIME \
                     type with a `charset` parameter (e.g. `text/plain; charset=windows-1252`)"
                ),
            }),
        },
    }
}

fn decode_strict(converter: &str, encoding: &'static Encoding, data: &[u8]) -> Result<Decoded> {
    let text = encoding
        .decode_without_bom_handling_and_without_replacement(data)
        .ok_or_else(|| Error::Backend {
            converter: converter.to_owned(),
            message: format!(
                "input contains byte sequences that are malformed in {}",
                encoding.name()
            ),
        })?;
    Ok(Decoded {
        text: text.into_owned(),
        encoding: encoding.name(),
    })
}

/// The encoding named by a `charset` parameter of `mime_type` (`text/html; charset=utf-8`).
/// Unknown labels are ignored (with a warning), like browsers do.
fn charset_from_mime(mime_type: &str) -> Option<&'static Encoding> {
    mime_type.split(';').skip(1).find_map(|param| {
        let (name, value) = param.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("charset") {
            return None;
        }
        let label = value.trim().trim_matches(|c| c == '"' || c == '\'');
        let encoding = Encoding::for_label(label.as_bytes());
        if encoding.is_none() {
            tracing::warn!(charset = label, "ignoring unknown charset in MIME type");
        }
        encoding
    })
}

/// The encoding declared by the first `<meta charset=...>` or
/// `<meta http-equiv="Content-Type" content="...; charset=...">` in the first 1024 bytes.
///
/// UTF-16 declarations mean UTF-8 here and `x-user-defined` means `windows-1252`, as in the HTML
/// standard's prescan (a document that can be scanned as ASCII cannot be UTF-16).
fn charset_from_meta(data: &[u8]) -> Option<&'static Encoding> {
    let head = &data[..data.len().min(META_PRESCAN_BYTES)];
    let lower = head.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(offset) = find(&lower[pos..], b"<meta") {
        let start = pos + offset + b"<meta".len();
        let end = find(&lower[start..], b">").map_or(lower.len(), |e| start + e);
        let tag = &lower[start..end];
        if let Some(encoding) = charset_label_in(tag).and_then(Encoding::for_label) {
            return Some(
                if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE {
                    UTF_8
                } else if encoding == encoding_rs::X_USER_DEFINED {
                    WINDOWS_1252
                } else {
                    encoding
                },
            );
        }
        pos = end;
    }
    None
}

/// The value following the first `charset` keyword of a lower-cased `<meta ...>` tag body: either
/// the `charset` attribute or the `charset=` inside an `http-equiv` `content` attribute.
fn charset_label_in(tag: &[u8]) -> Option<&[u8]> {
    let offset = find(tag, b"charset")?;
    let mut rest = &tag[offset + b"charset".len()..];
    rest = trim_start_ascii(rest);
    rest = rest.strip_prefix(b"=")?;
    rest = trim_start_ascii(rest);
    let rest = rest
        .strip_prefix(b"\"")
        .or_else(|| rest.strip_prefix(b"'"))
        .unwrap_or(rest);
    let len = rest
        .iter()
        .position(|&b| matches!(b, b'"' | b'\'' | b';' | b'/' | b'>') || b.is_ascii_whitespace())
        .unwrap_or(rest.len());
    (len > 0).then(|| &rest[..len])
}

fn trim_start_ascii(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    &bytes[start..]
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(data: &[u8], mime: &str) -> Result<Decoded> {
        decode("test", data, mime, TextKind::Html)
    }

    fn plain(data: &[u8], mime: &str) -> Result<Decoded> {
        decode("test", data, mime, TextKind::Plain)
    }

    #[test]
    fn utf8_without_declaration() {
        let d = plain("Grüße".as_bytes(), "text/plain").unwrap();
        assert_eq!(d.text, "Grüße");
        assert_eq!(d.encoding, "UTF-8");
    }

    #[test]
    fn bom_wins_and_is_stripped() {
        let mut data = vec![0xEF, 0xBB, 0xBF];
        data.extend_from_slice("ä".as_bytes());
        // The BOM beats a conflicting MIME charset.
        let d = plain(&data, "text/plain; charset=iso-8859-1").unwrap();
        assert_eq!(d.text, "ä");
        assert_eq!(d.encoding, "UTF-8");

        let utf16le = [0xFF, 0xFE, b'h', 0, b'i', 0];
        let d = plain(&utf16le, "text/plain").unwrap();
        assert_eq!(d.text, "hi");
        assert_eq!(d.encoding, "UTF-16LE");
    }

    #[test]
    fn mime_charset_parameter() {
        // 0xE4 is "ä" in latin-1 / windows-1252.
        let d = plain(b"\xE4", "text/plain; charset=\"ISO-8859-1\"").unwrap();
        assert_eq!(d.text, "ä");
        assert_eq!(d.encoding, "windows-1252");
    }

    #[test]
    fn unknown_mime_charset_is_ignored() {
        let d = plain(b"abc", "text/plain; charset=bogus-charset").unwrap();
        assert_eq!(d.encoding, "UTF-8");
    }

    #[test]
    fn undeclared_non_utf8_plain_text_is_an_error() {
        let err = plain(b"\xE4", "text/plain").unwrap_err();
        assert!(matches!(err, Error::Backend { .. }), "{err:?}");
    }

    #[test]
    fn malformed_bytes_in_declared_encoding_are_an_error() {
        let err = plain(b"\xFF\xFE\xFD", "text/plain; charset=utf-8").unwrap_err();
        assert!(matches!(err, Error::Backend { .. }), "{err:?}");
    }

    #[test]
    fn html_meta_charset() {
        let doc = b"<html><head><meta charset=\"windows-1251\"></head><body>\xC0</body></html>";
        let d = html(doc, "text/html").unwrap();
        assert!(d.text.contains('А'), "{}", d.text); // Cyrillic A
        assert_eq!(d.encoding, "windows-1251");
    }

    #[test]
    fn html_meta_http_equiv() {
        let doc = b"<META HTTP-EQUIV='Content-Type' CONTENT='text/html; Charset=ISO-8859-1'>\xE4";
        let d = html(doc, "text/html").unwrap();
        assert!(d.text.ends_with('ä'));
        assert_eq!(d.encoding, "windows-1252");
    }

    #[test]
    fn html_meta_utf16_means_utf8() {
        let doc = "<meta charset=utf-16>ü".as_bytes();
        let d = html(doc, "text/html").unwrap();
        assert_eq!(d.encoding, "UTF-8");
        assert!(d.text.ends_with('ü'));
    }

    #[test]
    fn mime_charset_beats_meta() {
        let doc = "<meta charset=windows-1251>ü".as_bytes();
        let d = html(doc, "text/html; charset=utf-8").unwrap();
        assert_eq!(d.encoding, "UTF-8");
    }

    #[test]
    fn undeclared_non_utf8_html_falls_back_to_windows_1252() {
        let d = html(b"<p>\xE4</p>", "text/html").unwrap();
        assert_eq!(d.text, "<p>ä</p>");
        assert_eq!(d.encoding, "windows-1252");
    }

    #[test]
    fn meta_after_prescan_window_is_ignored() {
        let mut doc = vec![b' '; META_PRESCAN_BYTES];
        doc.extend_from_slice(b"<meta charset=windows-1251>");
        let d = html(&doc, "text/html").unwrap();
        assert_eq!(d.encoding, "UTF-8");
    }
}
