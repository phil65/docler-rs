use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use pulldown_cmark::{Event, Parser, Tag};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::model::{Document, DocumentMetadata, Page, PageUnit};

/// Default marker prefix matching Python `docler`.
pub const DEFAULT_PREFIX: &str = "docler";
/// Standard page-break metadata type matching Python `docler`.
pub const PAGE_BREAK_TYPE: &str = "page_break";

/// Custom marker formatter function.
pub type CustomMarkerFn = Arc<dyn Fn(&Page, PageUnit) -> String + Send + Sync>;

/// How page boundaries are rendered in Markdown output.
///
/// A [`PageUnit::Whole`] document has no boundaries, so `Docler` and `Comment` render no marker
/// for it (its one page is not a page of the source); `Custom` is always called.
#[derive(Clone, Default)]
pub enum MarkerStyle {
    /// `<!-- docler:page_break {"next_page":N} -->` before every page (including page 1).
    /// Slides and sheets include `"name"` when [`Page::label`] is present.
    /// Byte-for-byte compatible with Python `docler.markdown.create_page_break`.
    #[default]
    Docler,
    /// No markers between pages.
    None,
    /// Simple HTML comment `<!-- page N -->`.
    Comment,
    /// Caller-provided formatter.
    Custom(CustomMarkerFn),
}

impl std::fmt::Debug for MarkerStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Docler => write!(f, "MarkerStyle::Docler"),
            Self::None => write!(f, "MarkerStyle::None"),
            Self::Comment => write!(f, "MarkerStyle::Comment"),
            Self::Custom(_) => write!(f, "MarkerStyle::Custom(..)"),
        }
    }
}

/// Options for rendering a [`Document`] to Markdown.
#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub markers: MarkerStyle,
    pub separator: String,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            markers: MarkerStyle::Docler,
            separator: "\n\n".to_owned(),
        }
    }
}

/// How image references are written when exporting a document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ImageReferenceFormat {
    /// Keep `![id](id.ext)` and write image files alongside `document.md`.
    #[default]
    FilePaths,
    /// Inline images as `![id](data:<mime>;base64,...)` without writing separate image files.
    InlineBase64,
}

/// Options for [`Document::export_dir`].
#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub render: RenderOptions,
    pub image_format: ImageReferenceFormat,
    /// Filename for the exported Markdown file (default `"document.md"`).
    pub filename: String,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            render: RenderOptions::default(),
            image_format: ImageReferenceFormat::FilePaths,
            filename: "document.md".to_owned(),
        }
    }
}

/// Create a `<!-- docler:page_break {...} -->` comment matching Python
/// `docler.markdown.create_page_break` byte-for-byte (sorted keys, compact JSON,
/// `ensure_ascii`-style `\uXXXX` escaping). Only in names that would end the comment (`-->`)
/// the `>` is escaped, too: the same JSON value, but Python writes it as it is.
#[must_use]
pub fn create_page_break(
    next_page: u32,
    name: Option<&str>,
    extra: Option<&BTreeMap<String, Value>>,
) -> String {
    let mut map: BTreeMap<String, Value> = extra.cloned().unwrap_or_default();
    map.insert("next_page".to_owned(), Value::from(next_page));
    if let Some(n) = name {
        map.insert("name".to_owned(), Value::from(n));
    }
    let raw_json =
        serde_json::to_string(&map).expect("BTreeMap<String, Value> is JSON-serializable");
    // `--!>` ends a comment for browsers. Both can only be in strings, where `>` has an escape
    let ascii_json = escape_non_ascii_json(&raw_json)
        .replace("-->", "--\\u003e")
        .replace("--!>", "--!\\u003e");
    format!("<!-- {DEFAULT_PREFIX}:{PAGE_BREAK_TYPE} {ascii_json} -->")
}

/// Format an internal image reference `![{id}]({id}.{ext})`.
#[must_use]
pub fn create_image_reference(id: &str, filename: &str) -> String {
    format!("![{id}]({filename})")
}

/// Render a [`Document`] into a single Markdown string.
#[must_use]
pub fn render_document(doc: &Document, opts: &RenderOptions) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(doc.pages.len() * 2);

    let has_boundaries = doc.unit != PageUnit::Whole;
    for page in &doc.pages {
        let marker = match &opts.markers {
            MarkerStyle::Docler | MarkerStyle::Comment if !has_boundaries => None,
            MarkerStyle::Docler => {
                let name = match doc.unit {
                    PageUnit::Slide | PageUnit::Sheet => page.label.as_deref(),
                    PageUnit::PdfPage | PageUnit::ExplicitBreak | PageUnit::Whole => None,
                };
                Some(create_page_break(page.number, name, None))
            }
            MarkerStyle::None => None,
            MarkerStyle::Comment => Some(format!("<!-- page {} -->", page.number)),
            MarkerStyle::Custom(f) => {
                let s = f(page, doc.unit);
                if s.is_empty() { None } else { Some(s) }
            }
        };

        if let Some(m) = marker {
            parts.push(m);
        }
        parts.push(page.markdown.clone());
    }

    parts.join(&opts.separator)
}

/// Export a [`Document`] to a directory (`document.md` + optional image files).
pub fn export_document_dir(doc: &Document, dir: &Path, opts: &ExportOptions) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut md = render_document(doc, &opts.render);

    match opts.image_format {
        ImageReferenceFormat::FilePaths => {
            for img in &doc.images {
                if !crate::model::is_safe_image_id(&img.id) {
                    return Err(Error::Contract {
                        converter: doc.metadata.converter.clone(),
                        message: format!("unsafe image id `{}` for export", img.id),
                    });
                }
                std::fs::write(dir.join(img.filename()), &img.data)?;
            }
        }
        ImageReferenceFormat::InlineBase64 => {
            for img in &doc.images {
                let needle = format!("({})", img.filename());
                let replacement = format!("({})", img.to_data_uri());
                md = md.replace(&needle, &replacement);
            }
        }
    }

    std::fs::write(dir.join(&opts.filename), md)?;
    Ok(())
}

struct ParsedMarker {
    start: usize,
    end: usize,
    number: u32,
    label: Option<String>,
    extra: Map<String, Value>,
}

/// Parse a Markdown string containing `<!-- docler:page_break {...} -->` markers into a [`Document`].
pub fn parse_marked_markdown(input: &str) -> Result<Document> {
    let prefix = format!("<!-- {DEFAULT_PREFIX}:{PAGE_BREAK_TYPE} ");
    let mut markers: Vec<ParsedMarker> = Vec::new();

    let mut search_from = 0;
    while let Some(rel_start) = input[search_from..].find(&prefix) {
        let start = search_from + rel_start;
        let payload_start = start + prefix.len();
        let Some(rel_end) = input[payload_start..].find("-->") else {
            break;
        };
        let end = payload_start + rel_end + 3;
        let payload = input[payload_start..payload_start + rel_end].trim();

        let mut obj: Map<String, Value> =
            serde_json::from_str(payload).map_err(|e| Error::Contract {
                converter: "markdown_parser".to_owned(),
                message: format!("invalid page_break JSON `{payload}`: {e}"),
            })?;

        let next_page = obj
            .remove("next_page")
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| Error::Contract {
                converter: "markdown_parser".to_owned(),
                message: format!("page_break marker missing integer `next_page`: `{payload}`"),
            })?;

        let label = obj
            .remove("name")
            .and_then(|v| v.as_str().map(ToOwned::to_owned));

        markers.push(ParsedMarker {
            start,
            end,
            number: next_page,
            label,
            extra: obj,
        });
        search_from = end;
    }

    if markers.is_empty() {
        return Ok(Document {
            pages: vec![Page {
                number: 1,
                label: None,
                markdown: input.to_owned(),
                needs_ocr: None,
                extra: Map::new(),
            }],
            images: Vec::new(),
            unit: PageUnit::Whole,
            metadata: DocumentMetadata {
                page_count: Some(1),
                converter: "markdown_parser".to_owned(),
                ..DocumentMetadata::default()
            },
        });
    }

    let mut pages = Vec::with_capacity(markers.len() + 1);
    let leading = input[..markers[0].start].trim();
    if !leading.is_empty() {
        if markers[0].number >= 2 {
            pages.push(Page {
                number: markers[0].number - 1,
                label: None,
                markdown: leading.to_owned(),
                needs_ocr: None,
                extra: Map::new(),
            });
        } else {
            return Err(Error::Contract {
                converter: "markdown_parser".to_owned(),
                message: format!(
                    "unexpected content before first page_break marker with next_page={}",
                    markers[0].number
                ),
            });
        }
    }

    for (idx, marker) in markers.iter().enumerate() {
        let content_end = markers.get(idx + 1).map_or(input.len(), |next| next.start);
        let body = input[marker.end..content_end].trim().to_owned();
        pages.push(Page {
            number: marker.number,
            label: marker.label.clone(),
            markdown: body,
            needs_ocr: None,
            extra: marker.extra.clone(),
        });
    }

    let page_count = u32::try_from(pages.len()).ok();
    Ok(Document {
        pages,
        images: Vec::new(),
        unit: PageUnit::PdfPage,
        metadata: DocumentMetadata {
            page_count,
            converter: "markdown_parser".to_owned(),
            ..DocumentMetadata::default()
        },
    })
}

/// Extract all *internal* image reference targets from Markdown using `pulldown-cmark`.
///
/// References inside fenced/indented code blocks or inline code spans are ignored by the parser.
/// Targets with a URL scheme (e.g. `http:`, `https:`, `data:`, `mailto:`) are also skipped.
#[must_use]
pub fn extract_internal_image_targets(markdown: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let parser = Parser::new(markdown);

    for event in parser {
        if let Event::Start(Tag::Image { dest_url, .. }) = event {
            let dest = dest_url.as_ref();
            if !has_url_scheme(dest) {
                targets.push(dest.to_owned());
            }
        }
    }

    targets
}

/// Escape what [`extract_internal_image_targets`] finds in Markdown made from text alone: a file
/// about Markdown, for example. It has no pictures of these names. Images with a URL stay.
#[cfg(any(
    feature = "calamine",
    feature = "csv",
    feature = "pdf-oxide",
    feature = "unpdf"
))]
pub(crate) fn escape_internal_images(markdown: String) -> String {
    if !markdown.contains("![") {
        return markdown;
    }
    let mut out = String::with_capacity(markdown.len() + 1);
    let mut cursor = 0;
    for (event, range) in Parser::new(&markdown).into_offset_iter() {
        if let Event::Start(Tag::Image { dest_url, .. }) = event
            && !has_url_scheme(&dest_url)
        {
            out.push_str(&markdown[cursor..range.start]);
            out.push('\\');
            cursor = range.start;
        }
    }
    out.push_str(&markdown[cursor..]);
    out
}

/// RFC 3986 scheme check: `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":"`.
fn has_url_scheme(s: &str) -> bool {
    let Some((scheme, _)) = s.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Convert non-ASCII characters in a JSON string to `\uXXXX` escapes (with UTF-16 surrogate pairs
/// for supplementary plane characters), matching Python's `json.dumps(..., ensure_ascii=True)`.
fn escape_non_ascii_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_break_matches_python_docler_bytes() {
        // Golden values verified against Python `docler.markdown.create_page_break`:
        // create_page_break(1) -> '<!-- docler:page_break {"next_page":1} -->'
        assert_eq!(
            create_page_break(1, None, None),
            r#"<!-- docler:page_break {"next_page":1} -->"#
        );
        // create_page_break(2, metadata={"name": "Übersicht"}) ->
        // '<!-- docler:page_break {"name":"\u00dcbersicht","next_page":2} -->'
        assert_eq!(
            create_page_break(2, Some("Übersicht"), None),
            r#"<!-- docler:page_break {"name":"\u00dcbersicht","next_page":2} -->"#
        );
        // Supplementary plane emoji (surrogate pair) matches Python ensure_ascii=True
        assert_eq!(
            create_page_break(3, Some("📄"), None),
            r#"<!-- docler:page_break {"name":"\ud83d\udcc4","next_page":3} -->"#
        );
    }

    #[test]
    fn names_do_not_end_the_marker() {
        let name = "in --> out --!> a > b";
        let marker = create_page_break(1, Some(name), None);
        assert_eq!(
            marker,
            r#"<!-- docler:page_break {"name":"in --\u003e out --!\u003e a > b","next_page":1} -->"#
        );
        let parsed = Document::from_marked_markdown(&format!("{marker}\n\nText")).unwrap();
        assert_eq!(parsed.pages[0].label.as_deref(), Some(name));
        assert_eq!(parsed.pages[0].markdown, "Text");
    }

    #[test]
    fn render_and_parse_round_trip() {
        let doc = Document {
            pages: vec![
                Page {
                    number: 1,
                    label: Some("Übersicht".to_owned()),
                    markdown: "# Sheet 1\n\nHello".to_owned(),
                    needs_ocr: None,
                    extra: Map::new(),
                },
                Page {
                    number: 2,
                    label: Some("Daten".to_owned()),
                    markdown: "# Sheet 2\n\nWorld".to_owned(),
                    needs_ocr: None,
                    extra: Map::new(),
                },
            ],
            images: Vec::new(),
            unit: PageUnit::Sheet,
            metadata: DocumentMetadata {
                converter: "test".to_owned(),
                ..DocumentMetadata::default()
            },
        };

        let rendered = doc.markdown(&RenderOptions::default());
        let expected = concat!(
            "<!-- docler:page_break {\"name\":\"\\u00dcbersicht\",\"next_page\":1} -->\n\n",
            "# Sheet 1\n\nHello\n\n",
            "<!-- docler:page_break {\"name\":\"Daten\",\"next_page\":2} -->\n\n",
            "# Sheet 2\n\nWorld"
        );
        assert_eq!(rendered, expected);

        let parsed = Document::from_marked_markdown(&rendered).unwrap();
        assert_eq!(parsed.pages.len(), 2);
        assert_eq!(parsed.pages[0].number, 1);
        assert_eq!(parsed.pages[0].label.as_deref(), Some("Übersicht"));
        assert_eq!(parsed.pages[0].markdown, "# Sheet 1\n\nHello");
        assert_eq!(parsed.pages[1].number, 2);
        assert_eq!(parsed.pages[1].label.as_deref(), Some("Daten"));
        assert_eq!(parsed.pages[1].markdown, "# Sheet 2\n\nWorld");
    }

    #[test]
    fn whole_documents_render_without_markers_and_round_trip() {
        let doc = Document {
            pages: vec![Page {
                number: 1,
                label: None,
                markdown: "# Title\n\nBody".to_owned(),
                needs_ocr: None,
                extra: Map::new(),
            }],
            images: Vec::new(),
            unit: PageUnit::Whole,
            metadata: DocumentMetadata {
                converter: "test".to_owned(),
                ..DocumentMetadata::default()
            },
        };
        for markers in [MarkerStyle::Docler, MarkerStyle::Comment, MarkerStyle::None] {
            let opts = RenderOptions {
                markers,
                ..RenderOptions::default()
            };
            assert_eq!(doc.markdown(&opts), "# Title\n\nBody");
        }
        let custom = RenderOptions {
            markers: MarkerStyle::Custom(Arc::new(|page, unit| {
                format!("[{unit:?} {}]", page.number)
            })),
            ..RenderOptions::default()
        };
        assert_eq!(doc.markdown(&custom), "[Whole 1]\n\n# Title\n\nBody");

        let parsed =
            Document::from_marked_markdown(&doc.markdown(&RenderOptions::default())).unwrap();
        assert_eq!(parsed.unit, PageUnit::Whole);
        assert_eq!(parsed.pages, doc.pages);
    }

    #[test]
    fn internal_image_targets_ignore_code_and_urls() {
        let md = r#"
Here is an internal image: ![img-0](img-0.png)

External URL: ![logo](https://example.com/logo.png)
Data URI: ![dot](data:image/png;base64,AAAA)

Inline code: `![not-an-image](missing.png)`

```markdown
![also-not-an-image](missing2.png)
```

Second internal: ![img-1](img-1.jpg)
"#;
        let targets = extract_internal_image_targets(md);
        assert_eq!(targets, vec!["img-0.png", "img-1.jpg"]);
    }

    #[cfg(any(feature = "calamine", feature = "csv", feature = "pdf-oxide"))]
    #[test]
    fn internal_images_become_text() {
        for (text, expected) in [
            ("see ![shot](shot.png) here", r"see \![shot](shot.png) here"),
            (r"\\![shot](shot.png)", r"\\\![shot](shot.png)"),
            ("![a ![b](b.png)](c.png)", r"\![a \![b](b.png)](c.png)"),
            ("![a][ref]\n\n[ref]: a.png", "\\![a][ref]\n\n[ref]: a.png"),
            ("![]()", r"\![]()"),
            // A URL inside, and a link that is one only without the image around it
            (
                "![a ![b](https://b.png)](c.png)",
                r"\![a ![b](https://b.png)](c.png)",
            ),
            ("![a [b](c)](d.png)", r"\![a [b](c)](d.png)"),
        ] {
            let escaped = escape_internal_images(text.to_owned());
            assert_eq!(escaped, expected);
            assert!(extract_internal_image_targets(&escaped).is_empty());
        }
        for text in [
            "![logo](https://example.com/logo.png)",
            "![dot](data:image/png;base64,AAAA)",
            "| vec![1, 2] | wow![1] | [a](b.html)! | \\![a](a.png) |",
            "`![a](a.png)`",
        ] {
            assert_eq!(escape_internal_images(text.to_owned()), text);
        }
    }
}
