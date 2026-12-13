//! Conversion-quality corpus: every document in `tests/corpus/` (plus some fixtures) is
//! converted by each converter that handles it, and the result is compared with the expected
//! files in `tests/corpus/expected/`:
//!
//! - `<file>.<converter>.md`: the rendered Markdown (`Document::markdown` with default options).
//! - `<file>.<converter>.json`: page structure, metadata and images (sizes, not bytes).
//!
//! `DOCLER_BLESS=1 cargo test -p docler --test corpus` rewrites the expected files; review the
//! diff before committing. See `tests/corpus/README.md`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use docler::{Converter, Document, RenderOptions, Request, Source, convert};
use serde_json::{Value, json};
use similar::TextDiff;

/// Documents and the converters that run on each. Paths are relative to `tests/`.
const CASES: &[(&str, &[&str])] = &[
    // PDF
    ("corpus/report.pdf", &["unpdf", "pdf_oxide", "pdf_layout"]),
    ("corpus/columns.pdf", &["unpdf", "pdf_oxide", "pdf_layout"]),
    ("corpus/layout.pdf", &["unpdf", "pdf_oxide", "pdf_layout"]),
    ("corpus/long.pdf", &["unpdf", "pdf_oxide"]),
    ("corpus/slides.pdf", &["unpdf", "pdf_oxide"]),
    ("corpus/letterhead.pdf", &["unpdf", "pdf_oxide"]),
    ("fixtures/pdf_sample.pdf", &["unpdf", "pdf_oxide"]),
    ("fixtures/pdf_sample_page_nums.pdf", &["unpdf", "pdf_oxide"]),
    (
        "fixtures/sample_mixed_scanned.pdf",
        &["unpdf", "pdf_oxide", "pdf_layout"],
    ),
    // Office
    ("corpus/report.docx", &["undoc"]),
    ("corpus/report.doc", &["undoc"]),
    ("corpus/slides.pptx", &["undoc"]),
    ("corpus/slides.ppt", &["undoc"]),
    ("fixtures/sample_page_break.docx", &["undoc"]),
    ("fixtures/sample_3_slides.pptx", &["undoc"]),
    // Spreadsheets
    ("corpus/workbook.xlsx", &["undoc", "calamine"]),
    ("corpus/workbook.xls", &["undoc", "calamine"]),
    ("corpus/workbook.ods", &["calamine"]),
    ("fixtures/sample_2_sheets.xlsx", &["undoc", "calamine"]),
    ("fixtures/sample_rich.xlsx", &["undoc", "calamine"]),
    ("fixtures/sample_rich.ods", &["calamine"]),
    // Web and text
    ("corpus/article.html", &["html"]),
    ("corpus/legacy_cp1252.html", &["html"]),
    ("fixtures/sample.html", &["html"]),
    ("corpus/tabs.tsv", &["csv"]),
    ("corpus/bom.csv", &["csv"]),
    ("fixtures/sample_semicolon.csv", &["csv"]),
    ("corpus/notes_utf16.txt", &["text"]),
    ("fixtures/sample.md", &["text"]),
    ("fixtures/sample.txt", &["text"]),
];

/// Files in `tests/corpus/` that are not documents.
const CORPUS_NON_DOCUMENTS: &[&str] = &["README.md", "build.sh"];

fn tests_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests")
}

fn expected_dir() -> PathBuf {
    tests_dir().join("corpus/expected")
}

/// The converter called `name`, or `None` when its feature is off.
fn converter(name: &str) -> Option<Box<dyn Converter>> {
    match name {
        #[cfg(feature = "unpdf")]
        "unpdf" => Some(Box::new(docler::Unpdf)),
        #[cfg(feature = "pdf-oxide")]
        "pdf_oxide" => Some(Box::new(docler::PdfOxide)),
        #[cfg(feature = "pdf-oxide")]
        "pdf_layout" => Some(Box::new(docler::PdfLayout)),
        #[cfg(feature = "undoc")]
        "undoc" => Some(Box::new(docler::Undoc)),
        #[cfg(feature = "calamine")]
        "calamine" => Some(Box::new(docler::Calamine)),
        #[cfg(feature = "html")]
        "html" => Some(Box::new(docler::Html)),
        #[cfg(feature = "csv")]
        "csv" => Some(Box::new(docler::Csv::default())),
        #[cfg(feature = "text")]
        "text" => Some(Box::new(docler::Text)),
        _ => None,
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Page structure, metadata and image summary; `source` is reduced to the file name so the
/// output does not depend on the checkout location.
fn structure(doc: &Document, file: &str) -> Value {
    let mut metadata = serde_json::to_value(&doc.metadata).expect("metadata serializes");
    if let Some(source) = metadata.get_mut("source") {
        *source = Value::String(file.to_owned());
    }
    let pages: Vec<Value> = doc
        .pages
        .iter()
        .map(|page| {
            json!({
                "number": page.number,
                "label": page.label,
                "needs_ocr": page.needs_ocr,
                "chars": page.markdown.chars().count(),
                "extra": page.extra,
            })
        })
        .collect();
    let images: Vec<Value> = doc
        .images
        .iter()
        .map(|image| {
            json!({
                "id": image.id,
                "page": image.page,
                "mime_type": image.mime_type,
                "bytes": image.data.len(),
                "description": image.description,
            })
        })
        .collect();
    json!({ "unit": doc.unit, "metadata": metadata, "pages": pages, "images": images })
}

/// Compare `actual` with the file at `path` (or write it when blessing); returns a report of the
/// difference, if any.
fn check(path: &Path, actual: &str, bless: bool) -> Option<String> {
    let expected = std::fs::read_to_string(path).ok();
    if expected.as_deref() == Some(actual) {
        return None;
    }
    if bless {
        std::fs::write(path, actual).expect("write expected file");
        return None;
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let Some(expected) = expected else {
        return Some(format!("missing expected file {name}\n"));
    };
    let diff = TextDiff::from_lines(expected.as_str(), actual)
        .unified_diff()
        .context_radius(2)
        .header(&format!("expected/{name}"), "actual")
        .to_string();
    Some(diff)
}

#[tokio::test]
async fn corpus_matches_expected_output() {
    let bless = std::env::var_os("DOCLER_BLESS").is_some_and(|v| v != "0");
    let dir = expected_dir();
    std::fs::create_dir_all(&dir).expect("create expected dir");

    let mut failures = String::new();
    let mut skipped = Vec::new();
    let mut produced = BTreeSet::new();
    for (path, converters) in CASES {
        let file = file_name(path);
        for name in *converters {
            let Some(conv) = converter(name) else {
                skipped.push(format!("{file} ({name})"));
                continue;
            };
            let stem = format!("{file}.{name}");
            produced.insert(format!("{stem}.md"));
            produced.insert(format!("{stem}.json"));
            let src = Source::from_path(tests_dir().join(path)).expect("corpus file exists");
            let doc = match convert(conv.as_ref(), src, &Request::default()).await {
                Ok(doc) => doc,
                Err(err) => {
                    let _ = writeln!(failures, "{stem}: conversion failed: {err}\n");
                    continue;
                }
            };
            let markdown = format!("{}\n", doc.markdown(&RenderOptions::default()));
            let json = format!(
                "{}\n",
                serde_json::to_string_pretty(&structure(&doc, file)).expect("json")
            );
            for (ext, actual) in [("md", &markdown), ("json", &json)] {
                if let Some(report) = check(&dir.join(format!("{stem}.{ext}")), actual, bless) {
                    failures.push_str(&report);
                    failures.push('\n');
                }
            }
        }
    }

    // With every converter available, every expected file must belong to a case and every
    // corpus document must have one.
    if skipped.is_empty() {
        for entry in std::fs::read_dir(&dir).expect("read expected dir") {
            let name = entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned();
            if !produced.contains(&name) {
                if bless {
                    std::fs::remove_file(dir.join(&name)).expect("remove stale expected file");
                } else {
                    let _ = writeln!(failures, "stale expected file {name} (no case produces it)");
                }
            }
        }
        let listed: BTreeSet<&str> = CASES.iter().map(|(path, _)| *path).collect();
        for entry in std::fs::read_dir(tests_dir().join("corpus")).expect("read corpus dir") {
            let entry = entry.expect("dir entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_file = entry.file_type().expect("file type").is_file();
            if is_file
                && !CORPUS_NON_DOCUMENTS.contains(&name.as_str())
                && !listed.contains(format!("corpus/{name}").as_str())
            {
                let _ = writeln!(failures, "corpus document {name} has no case in CASES");
            }
        }
    } else {
        eprintln!(
            "corpus: converters disabled, skipped: {}",
            skipped.join(", ")
        );
    }

    assert!(
        failures.is_empty(),
        "corpus output differs (rerun with DOCLER_BLESS=1 to accept):\n\n{failures}"
    );
}
