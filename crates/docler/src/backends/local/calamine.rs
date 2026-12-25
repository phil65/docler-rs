use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Cursor;

use async_trait::async_trait;
use bytes::Bytes;
use calamine::{
    Data, ExcelDateTime, Reader as _, SheetType, SheetVisible, open_workbook_auto_from_rs,
};
use chrono::{NaiveDateTime, NaiveTime, TimeDelta, Timelike as _};
use serde_json::Value;

use crate::backends::local::sheet_table::{format_number, render_table};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::markdown::escape_internal_images;
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "calamine";

const ODS_MIME: &str = "application/vnd.oasis.opendocument.spreadsheet";
const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const XLSM_MIME: &str = "application/vnd.ms-excel.sheet.macroenabled.12";
const XLSB_MIME: &str = "application/vnd.ms-excel.sheet.binary.macroenabled.12";
const XLS_MIME: &str = "application/vnd.ms-excel";
const SUPPORTED_MIMES: [&str; 5] = [ODS_MIME, XLSX_MIME, XLSM_MIME, XLSB_MIME, XLS_MIME];

/// Local pure-Rust spreadsheet converter backed by [`calamine`]: OpenDocument (`.ods`) and Excel
/// (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`).
///
/// Each sheet is one [`PageUnit::Sheet`] page, numbered by its position in the workbook and
/// labelled with its name: a `## name` heading followed by the used cell range as a Markdown
/// table (first non-empty row as header, cached formula results, ISO dates). Hidden sheets are
/// kept, with `extra.visibility` set to `"hidden"` / `"very_hidden"`; chart, dialog and macro
/// sheets become pages with only their heading and `extra.sheet_type`. Pictures anchored on a
/// sheet are extracted and referenced below its table; pictures calamine cannot tie to a sheet
/// (all pictures of an ODS file) are extracted without a page and not referenced.
#[derive(Debug, Clone, Default)]
pub struct Calamine;

impl Calamine {
    /// Create a new [`Calamine`] converter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Converter for Calamine {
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
                unit: PageUnit::Sheet,
                page_selection: Selection::None,
                numbering: Numbering::Source,
                password: false,
                images: true,
                remote: false,
                price_per_page_usd: None,
            })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let data = src.data.clone();
        let extract_images = req.images;
        tokio::task::spawn_blocking(move || convert_blocking(data, extract_images))
            .await
            .map_err(|e| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!("calamine conversion task panicked: {e}"),
            })?
    }
}

fn convert_blocking(data: Bytes, extract_images: bool) -> Result<RawDocument> {
    let mut workbook = open_workbook_auto_from_rs(Cursor::new(data)).map_err(map_error)?;

    // Sheets in tab order; VBA modules are not sheets.
    let sheets: Vec<calamine::Sheet> = workbook
        .sheets_metadata()
        .iter()
        .filter(|sheet| sheet.typ != SheetType::Vba)
        .cloned()
        .collect();

    let mut images = Vec::new();
    let mut sheet_images: HashMap<String, Vec<String>> = HashMap::new();
    if extract_images {
        let page_of: HashMap<&str, u32> = sheets
            .iter()
            .zip(1u32..)
            .map(|(sheet, number)| (sheet.name.as_str(), number))
            .collect();
        let mut pictures = workbook.pictures_with_metadata();
        if pictures.is_empty() {
            // Formats without picture anchors (ODS): the pictures, but tied to no sheet.
            pictures = workbook
                .pictures()
                .unwrap_or_default()
                .into_iter()
                .map(|(extension, data)| calamine::Picture {
                    row: 0,
                    col: 0,
                    sheet_name: String::new(),
                    extension,
                    data,
                    name: String::new(),
                })
                .collect();
        }
        pictures.sort_by(|a, b| {
            (page_of.get(a.sheet_name.as_str()), a.row, a.col).cmp(&(
                page_of.get(b.sheet_name.as_str()),
                b.row,
                b.col,
            ))
        });
        for picture in pictures {
            if picture.data.is_empty() {
                continue;
            }
            let page = page_of.get(picture.sheet_name.as_str()).copied();
            let image = Image {
                id: format!("img-{}", images.len()),
                page,
                mime_type: picture_mime_type(&picture.extension),
                data: Bytes::from(picture.data),
                description: (!picture.name.trim().is_empty()).then(|| picture.name.clone()),
            };
            if page.is_some() {
                let alt = image
                    .description
                    .clone()
                    .unwrap_or_else(|| image.id.clone());
                sheet_images
                    .entry(picture.sheet_name)
                    .or_default()
                    .push(format!("![{}]({})", escape_inline(&alt), image.filename()));
            }
            images.push(image);
        }
    }

    let mut pages = Vec::with_capacity(sheets.len());
    for (sheet, number) in sheets.iter().zip(1u32..) {
        let mut markdown = format!("## {}", escape_inline(&sheet.name));
        let mut page_extra = serde_json::Map::new();
        if sheet.typ == SheetType::WorkSheet {
            let range = workbook.worksheet_range(&sheet.name).map_err(map_error)?;
            let rows: Vec<Vec<String>> = range
                .rows()
                .map(|row| row.iter().map(format_cell).collect())
                .collect();
            let table = render_table(&rows);
            if !table.is_empty() {
                markdown.push_str("\n\n");
                markdown.push_str(&escape_internal_images(table));
            }
        } else {
            page_extra.insert(
                "sheet_type".to_owned(),
                Value::from(sheet_type_name(sheet.typ)),
            );
        }
        if let Some(refs) = sheet_images.get(&sheet.name) {
            markdown.push_str("\n\n");
            markdown.push_str(&refs.join("\n\n"));
        }
        match sheet.visible {
            SheetVisible::Visible => {}
            SheetVisible::Hidden => {
                page_extra.insert("visibility".to_owned(), Value::from("hidden"));
            }
            SheetVisible::VeryHidden => {
                page_extra.insert("visibility".to_owned(), Value::from("very_hidden"));
            }
        }
        let mut page = RawPage::new(number, markdown);
        page.label = Some(sheet.name.clone());
        page.extra = page_extra;
        pages.push(page);
    }

    Ok(RawDocument {
        page_count: u32::try_from(pages.len()).ok(),
        pages,
        images,
        ..RawDocument::default()
    })
}

/// One cell as text: cached formula results, integers without `.0`, ISO dates and times,
/// `TRUE`/`FALSE`, and error values as spreadsheets show them (`#DIV/0!`).
fn format_cell(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) | Data::DateTimeIso(s) => s.clone(),
        // ODS has them for times of day, too
        Data::DurationIso(s) => parse_iso_duration(s).map_or_else(|| s.clone(), format_duration),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => format_number(*f),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Data::DateTime(dt) => format_excel_datetime(dt),
        Data::Error(e) => e.to_string(),
    }
}

fn format_excel_datetime(value: &ExcelDateTime) -> String {
    if value.is_duration() {
        return value
            .as_duration()
            .map_or_else(|| format_number(value.as_f64()), format_duration);
    }
    let Some(datetime) = value.as_datetime() else {
        return format_number(value.as_f64());
    };
    let datetime = round_to_second(datetime);
    // Less than a day is a time without a date
    if (0.0..1.0).contains(&value.as_f64()) {
        return datetime.format("%H:%M:%S").to_string();
    }
    if datetime.time() == NaiveTime::MIN {
        datetime.format("%Y-%m-%d").to_string()
    } else {
        datetime.format("%Y-%m-%dT%H:%M:%S").to_string()
    }
}

/// Serial dates are floating-point days, so times come back a few nanoseconds off.
fn round_to_second(datetime: NaiveDateTime) -> NaiveDateTime {
    let truncated = datetime.with_nanosecond(0).unwrap_or(datetime);
    if datetime.nanosecond() >= 500_000_000 {
        truncated + TimeDelta::seconds(1)
    } else {
        truncated
    }
}

/// `[h]:mm:ss`, like a spreadsheet's elapsed-time format.
fn format_duration(duration: TimeDelta) -> String {
    let millis = duration.num_milliseconds();
    let sign = if millis < 0 { "-" } else { "" };
    let total = (millis.unsigned_abs() + 500) / 1000;
    format!(
        "{sign}{}:{:02}:{:02}",
        total / 3600,
        (total / 60) % 60,
        total % 60
    )
}

/// `PT30H15M00S`; `None` with years or months, which have no fixed length.
fn parse_iso_duration(text: &str) -> Option<TimeDelta> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (days, time) = match text.strip_prefix('P')?.split_once('T') {
        Some((days, time)) => (days, time),
        None => (text.strip_prefix('P')?, ""),
    };
    let mut seconds = 0.0;
    for (mut rest, units) in [
        (days, &[('D', 86_400.0)][..]),
        (time, &[('H', 3600.0), ('M', 60.0), ('S', 1.0)]),
    ] {
        for (unit, length) in units {
            if let Some((number, after)) = rest.split_once(*unit) {
                let valid = |c: char| c.is_ascii_digit() || c == '.';
                let number = number.chars().all(valid).then_some(number)?;
                seconds += number.parse::<f64>().ok()? * length;
                rest = after;
            }
        }
        if !rest.is_empty() {
            return None;
        }
    }
    let duration = std::time::Duration::try_from_secs_f64(seconds).ok()?;
    let duration = TimeDelta::from_std(duration).ok()?;
    Some(if negative { -duration } else { duration })
}

fn sheet_type_name(typ: SheetType) -> &'static str {
    match typ {
        SheetType::WorkSheet => "worksheet",
        SheetType::DialogSheet => "dialog_sheet",
        SheetType::MacroSheet => "macro_sheet",
        SheetType::ChartSheet => "chart_sheet",
        SheetType::Vba => "vba",
    }
}

fn picture_mime_type(extension: &str) -> String {
    match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "emf" => "image/emf",
        "wmf" => "image/wmf",
        _ => "application/octet-stream",
    }
    .to_owned()
}

/// Escape plain text (sheet names, picture names) for a heading or image alt text.
fn escape_inline(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(
            c,
            '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' | '!' | '|'
        ) {
            out.push('\\');
        }
        out.push(if c == '\n' || c == '\r' { ' ' } else { c });
    }
    out
}

fn map_error(err: calamine::Error) -> Error {
    Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_cells() {
        assert_eq!(format_cell(&Data::Empty), "");
        assert_eq!(format_cell(&Data::Int(7)), "7");
        assert_eq!(format_cell(&Data::Float(29.97)), "29.97");
        assert_eq!(format_cell(&Data::Float(10.0)), "10");
        assert_eq!(format_cell(&Data::Bool(true)), "TRUE");
        assert_eq!(
            format_cell(&Data::Error(calamine::CellErrorType::Div0)),
            "#DIV/0!"
        );
        assert_eq!(
            format_cell(&Data::DateTimeIso("2026-01-15".to_owned())),
            "2026-01-15"
        );
    }

    #[test]
    fn formats_durations() {
        assert_eq!(
            format_duration(TimeDelta::seconds(3 * 3600 + 5 * 60 + 9)),
            "3:05:09"
        );
        assert_eq!(format_duration(TimeDelta::hours(30)), "30:00:00");
        assert_eq!(format_duration(TimeDelta::milliseconds(-1500)), "-0:00:02");
    }

    #[test]
    fn formats_times_of_day() {
        use calamine::ExcelDateTimeType::DateTime;
        for is_1904 in [false, true] {
            for (serial, expected) in [
                (0.0, "00:00:00"),
                (9.5 / 24.0, "09:30:00"),
                (0.999_988_425_925_925_9, "23:59:59"),
            ] {
                let cell = Data::DateTime(ExcelDateTime::new(serial, DateTime, is_1904));
                assert_eq!(format_cell(&cell), expected);
            }
        }
        let date = Data::DateTime(ExcelDateTime::new(46_037.5, DateTime, false));
        assert_eq!(format_cell(&date), "2026-01-15T12:00:00");
        for (iso, expected) in [
            ("PT09H30M00S", "9:30:00"),
            ("PT30H15M00S", "30:15:00"),
            ("PT0H0M0S", "0:00:00"),
            ("-PT1H", "-1:00:00"),
            ("P1DT2H", "26:00:00"),
            ("P2D", "48:00:00"),
            ("PT00H00M01.6S", "0:00:02"),
            ("P1M", "P1M"),
            ("PT1H-5M", "PT1H-5M"),
            ("PT1e3S", "PT1e3S"),
            ("later", "later"),
        ] {
            assert_eq!(format_cell(&Data::DurationIso(iso.to_owned())), expected);
        }
    }

    #[test]
    fn rounds_floating_point_times() {
        let almost =
            NaiveDateTime::parse_from_str("2026-02-01 13:29:59.9999", "%Y-%m-%d %H:%M:%S%.f")
                .unwrap();
        assert_eq!(
            round_to_second(almost).format("%H:%M:%S").to_string(),
            "13:30:00"
        );
    }

    #[test]
    fn escapes_sheet_names() {
        assert_eq!(escape_inline("Q1 *final* #2"), r"Q1 \*final\* \#2");
    }
}
