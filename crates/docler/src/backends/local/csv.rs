use std::borrow::Cow;

use async_trait::async_trait;
use serde_json::{Map, Value};

use crate::backends::local::sheet_table::render_table;
use crate::backends::local::text_decode::{TextKind, decode};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::escape_internal_images;
use crate::model::{PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "csv";
const CSV_MIME: &str = "text/csv";
const TSV_MIME: &str = "text/tab-separated-values";
const SUPPORTED_MIMES: [&str; 2] = [CSV_MIME, TSV_MIME];

/// How many records [`sniff_delimiter`] looks at.
const SNIFF_RECORDS: usize = 20;

/// Field delimiter of a [`Csv`] source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "config",
    derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)
)]
#[cfg_attr(feature = "config", serde(rename_all = "snake_case"))]
pub enum CsvDelimiter {
    /// `,`
    Comma,
    /// `;` (common in locales that use `,` as the decimal separator)
    Semicolon,
    /// Tab
    Tab,
    /// `|`
    Pipe,
}

impl CsvDelimiter {
    const ALL: [Self; 4] = [Self::Comma, Self::Semicolon, Self::Tab, Self::Pipe];

    /// The delimiter byte.
    #[must_use]
    pub fn byte(self) -> u8 {
        match self {
            Self::Comma => b',',
            Self::Semicolon => b';',
            Self::Tab => b'\t',
            Self::Pipe => b'|',
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Comma => "comma",
            Self::Semicolon => "semicolon",
            Self::Tab => "tab",
            Self::Pipe => "pipe",
        }
    }
}

/// Local converter for delimited text (`.csv`, `.tsv`) into one Markdown table.
///
/// A CSV file is a single table without boundaries, so the result is one [`PageUnit::Whole`]
/// page; the first non-empty record is the header. TSV is tab-separated; for CSV the delimiter is
/// taken from [`Csv::with_delimiter`] or else detected among `,` `;` tab `|` (the one that splits
/// the first records into the same number of fields, most fields winning). The encoding follows
/// the same rules as [`crate::Text`]: UTF-8 unless a BOM or the MIME `charset` says otherwise. The
/// delimiter used is in `metadata.extra.delimiter`.
#[derive(Debug, Clone, Default)]
pub struct Csv {
    delimiter: Option<CsvDelimiter>,
}

impl Csv {
    /// Create a [`Csv`] converter that detects the delimiter of `.csv` input.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Always use `delimiter` (also for `.tsv` input).
    #[must_use]
    pub fn with_delimiter(mut self, delimiter: CsvDelimiter) -> Self {
        self.delimiter = Some(delimiter);
        self
    }
}

#[async_trait]
impl Converter for Csv {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.into_iter().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let normalized = strip_mime_params(mime_type).to_ascii_lowercase();
        SUPPORTED_MIMES
            .contains(&normalized.as_str())
            .then_some(Capabilities {
                unit: PageUnit::Whole,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images: false,
                remote: false,
                price_per_page_usd: None,
            })
    }

    async fn convert_raw(&self, src: &Source, _req: &Request) -> Result<RawDocument> {
        let data = src.data.clone();
        let mime_type = src.mime_type.clone();
        let configured = self.delimiter;
        tokio::task::spawn_blocking(move || convert_blocking(&data, &mime_type, configured))
            .await
            .map_err(|e| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!("csv conversion task panicked: {e}"),
            })?
    }
}

fn convert_blocking(
    data: &[u8],
    mime_type: &str,
    configured: Option<CsvDelimiter>,
) -> Result<RawDocument> {
    let decoded = decode(CONVERTER_NAME, data, mime_type, TextKind::Plain)?;
    let is_tsv = strip_mime_params(mime_type).eq_ignore_ascii_case(TSV_MIME);
    let delimiter = configured.unwrap_or_else(|| {
        if is_tsv {
            CsvDelimiter::Tab
        } else {
            sniff_delimiter(&decoded.text)
        }
    });
    let rows = parse_records(&decoded.text, delimiter, None)?;

    let mut extra = Map::new();
    extra.insert("encoding".to_owned(), Value::from(decoded.encoding));
    extra.insert("delimiter".to_owned(), Value::from(delimiter.name()));
    Ok(RawDocument {
        pages: vec![RawPage::new(1, escape_internal_images(render_table(&rows)))],
        page_count: Some(1),
        extra,
        ..RawDocument::default()
    })
}

/// Parse up to `limit` records (all when `None`); records may have different lengths.
fn parse_records(
    text: &str,
    delimiter: CsvDelimiter,
    limit: Option<usize>,
) -> Result<Vec<Vec<String>>> {
    let mut reader = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter.byte())
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        if limit.is_some_and(|limit| rows.len() >= limit) {
            break;
        }
        let record = record.map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("invalid CSV: {e}"),
        })?;
        rows.push(record.iter().map(str::to_owned).collect());
    }
    Ok(rows)
}

/// The delimiter that splits the first non-empty records into the same number (> 1) of fields,
/// preferring more fields; `,` when none does.
fn sniff_delimiter(text: &str) -> CsvDelimiter {
    let mut best = (CsvDelimiter::Comma, 1usize);
    for candidate in CsvDelimiter::ALL {
        let Ok(records) = parse_records(text, candidate, Some(SNIFF_RECORDS)) else {
            continue;
        };
        let counts: Vec<usize> = records
            .iter()
            .filter(|r| r.iter().any(|f| !f.trim().is_empty()))
            .map(Vec::len)
            .collect();
        let Some(&first) = counts.first() else {
            continue;
        };
        if first > best.1 && counts.iter().all(|&c| c == first) {
            best = (candidate, first);
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_delimiters() {
        assert_eq!(sniff_delimiter("a,b,c\n1,2,3\n"), CsvDelimiter::Comma);
        assert_eq!(
            sniff_delimiter("Name;Preis\nApfel;1,50\nBirne;2,00\n"),
            CsvDelimiter::Semicolon
        );
        assert_eq!(sniff_delimiter("a\tb\n1\t2\n"), CsvDelimiter::Tab);
        assert_eq!(sniff_delimiter("a|b|c\n1|2|3\n"), CsvDelimiter::Pipe);
        // Quoted commas do not count as separators.
        assert_eq!(
            sniff_delimiter("\"x, y\";z\n\"1, 2\";3\n"),
            CsvDelimiter::Semicolon
        );
        // A single column, or nothing consistent: comma.
        assert_eq!(sniff_delimiter("just\none\ncolumn\n"), CsvDelimiter::Comma);
        assert_eq!(sniff_delimiter(""), CsvDelimiter::Comma);
    }

    #[test]
    fn quoted_fields_with_newlines_become_one_cell() {
        let doc = convert_blocking(
            b"Name,Note\nA,\"line 1\nline 2\"\nB,\"say \"\"hi\"\"\"\n",
            "text/csv",
            None,
        )
        .unwrap();
        assert_eq!(
            doc.pages[0].markdown,
            "| Name | Note |\n| --- | --- |\n| A | line 1<br>line 2 |\n| B | say \"hi\" |"
        );
        assert_eq!(doc.extra["delimiter"], "comma");
    }

    #[test]
    fn configured_delimiter_wins() {
        let doc = convert_blocking(b"a;b\n1;2\n", "text/csv", Some(CsvDelimiter::Comma)).unwrap();
        assert_eq!(doc.pages[0].markdown, "| a;b |\n| --- |\n| 1;2 |");
    }
}
