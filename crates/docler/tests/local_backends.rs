use std::path::PathBuf;

use docler::{Error, PageUnit, RenderOptions, Request, Source, convert};

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

#[cfg(feature = "unpdf")]
#[tokio::test]
async fn unpdf_converts_pages_selection_and_encrypted_pdf() {
    let conv = docler::Unpdf;

    // Full document
    let src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    let doc = convert(&conv, src.clone(), &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.unit, PageUnit::PdfPage);
    assert_eq!(doc.pages.len(), 3);
    assert_eq!(doc.metadata.page_count, Some(3));
    assert_eq!(doc.metadata.converter, "unpdf");
    for (idx, page) in doc.pages.iter().enumerate() {
        let expected_num = (idx + 1) as u32;
        assert_eq!(page.number, expected_num);
        assert!(
            page.markdown.contains(&expected_num.to_string()),
            "page {expected_num} markdown did not contain printed page number: {:?}",
            page.markdown
        );
    }

    // Page selection 2-3
    let sel_doc = convert(&conv, src, &Request::pages("2-3").unwrap())
        .await
        .unwrap();
    assert_eq!(
        sel_doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(sel_doc.metadata.page_count, Some(3));

    // Encrypted PDF
    let enc_src = Source::from_path(fixture_path("sample_encrypted.pdf")).unwrap();
    assert!(matches!(
        convert(&conv, enc_src.clone(), &Request::default()).await,
        Err(Error::WrongPassword)
    ));
    let enc_doc = convert(&conv, enc_src, &Request::default().with_password("secret"))
        .await
        .unwrap();
    assert_eq!(enc_doc.pages.len(), 3);
}

#[cfg(feature = "pdf-oxide")]
#[tokio::test]
async fn pdf_oxide_converts_pages_selection_and_encrypted_pdf() {
    let conv = docler::PdfOxide;

    // Full document
    let src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    let doc = convert(&conv, src.clone(), &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.unit, PageUnit::PdfPage);
    assert_eq!(doc.pages.len(), 3);
    assert_eq!(doc.metadata.page_count, Some(3));
    assert_eq!(doc.metadata.converter, "pdf_oxide");
    for (idx, page) in doc.pages.iter().enumerate() {
        let expected_num = (idx + 1) as u32;
        assert_eq!(page.number, expected_num);
        assert!(
            page.markdown.contains(&expected_num.to_string()),
            "page {expected_num} markdown did not contain printed page number: {:?}",
            page.markdown
        );
    }

    // Page selection 2-3
    let sel_doc = convert(&conv, src, &Request::pages("2-3").unwrap())
        .await
        .unwrap();
    assert_eq!(
        sel_doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(sel_doc.metadata.page_count, Some(3));

    // Encrypted PDF
    let enc_src = Source::from_path(fixture_path("sample_encrypted.pdf")).unwrap();
    assert!(matches!(
        convert(&conv, enc_src.clone(), &Request::default()).await,
        Err(Error::WrongPassword)
    ));
    let enc_doc = convert(&conv, enc_src, &Request::default().with_password("secret"))
        .await
        .unwrap();
    assert_eq!(enc_doc.pages.len(), 3);
}

#[cfg(feature = "pdf-oxide")]
#[tokio::test]
async fn pdf_layout_keeps_tables_lined_up_and_reads_sideways_pages() {
    let conv = docler::PdfLayout;
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/layout.pdf");
    let src = Source::from_path(path).unwrap();
    let doc = convert(&conv, src.clone(), &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.unit, PageUnit::PdfPage);
    assert_eq!(doc.metadata.converter, "pdf_layout");
    let pages: Vec<&str> = doc.pages.iter().map(|p| p.markdown.as_str()).collect();
    assert_eq!(pages.len(), 3);
    assert!(pages[0].starts_with("```text\n") && pages[0].ends_with("\n```"));
    assert_eq!(
        pages[1], pages[2],
        "the sideways table reads like the upright one"
    );

    // Empty cells stay empty: each number ends where its column's other numbers do
    let end_of = |row: &str, number: &str| {
        let line = pages[1].lines().find(|line| line.contains(row)).unwrap();
        line.find(number).unwrap() + number.len()
    };
    assert_eq!(end_of("Arnes", "412"), end_of("Elmet", "77"));
    assert_eq!(end_of("Bodin", "96"), end_of("Dalby", "340"));
    assert_eq!(end_of("Arnes", "388"), end_of("Farum", "128"));
    assert!(end_of("Bodin", "96") > end_of("Arnes", "412"));

    let selected = convert(&conv, src, &Request::pages("3").unwrap())
        .await
        .unwrap();
    assert_eq!(selected.pages.len(), 1);
    assert_eq!(selected.pages[0].number, 3);
    assert_eq!(selected.pages[0].markdown, pages[2]);

    let enc_src = Source::from_path(fixture_path("sample_encrypted.pdf")).unwrap();
    assert!(matches!(
        convert(&conv, enc_src.clone(), &Request::default()).await,
        Err(Error::WrongPassword)
    ));
    let enc_doc = convert(&conv, enc_src, &Request::default().with_password("secret"))
        .await
        .unwrap();
    assert_eq!(enc_doc.pages.len(), 3);
}

#[cfg(feature = "pdf-inspector")]
#[tokio::test]
async fn ocr_classifier_flags_scanned_page_only() {
    let classifier = docler::OcrClassifier::new();

    // Clean text PDF -> no pages need OCR
    let clean = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    let clean_pages = classifier.classify(clean.data, None).await.unwrap();
    assert_eq!(clean_pages.len(), 3);
    assert_eq!(
        clean_pages.iter().map(|p| p.page).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(
        clean_pages.iter().all(|p| !p.needs_ocr),
        "expected no OCR on clean PDF, got {clean_pages:?}"
    );

    // Mixed PDF (page 1 text, page 2 pure raster image) -> page 2 flagged
    let mixed = Source::from_path(fixture_path("sample_mixed_scanned.pdf")).unwrap();
    let mixed_pages = classifier.classify(mixed.data, None).await.unwrap();
    assert_eq!(mixed_pages.len(), 2);
    assert!(!mixed_pages[0].needs_ocr, "page 1 should be clean text");
    assert!(
        mixed_pages[1].needs_ocr,
        "page 2 should need OCR, got {:?}",
        mixed_pages[1]
    );
}

#[cfg(feature = "undoc")]
#[tokio::test]
async fn undoc_converts_docx_pptx_and_xlsx_with_real_boundaries() {
    let conv = docler::Undoc;

    // 1. DOCX with manual page break -> ExplicitBreak, 2 pages
    let docx_src = Source::from_path(fixture_path("sample_page_break.docx")).unwrap();
    let docx_doc = convert(&conv, docx_src, &Request::default()).await.unwrap();
    assert_eq!(docx_doc.unit, PageUnit::ExplicitBreak);
    assert_eq!(docx_doc.pages.len(), 2);
    assert!(docx_doc.pages[0].markdown.contains("First section"));
    assert!(docx_doc.pages[1].markdown.contains("Second section"));

    // 2. 3-slide PPTX -> Slide, 3 slides + page selection 2-3
    let pptx_src = Source::from_path(fixture_path("sample_3_slides.pptx")).unwrap();
    let pptx_doc = convert(&conv, pptx_src.clone(), &Request::default())
        .await
        .unwrap();
    assert_eq!(pptx_doc.unit, PageUnit::Slide);
    assert_eq!(pptx_doc.pages.len(), 3);
    assert!(pptx_doc.pages[0].markdown.contains("Slide One"));
    assert!(pptx_doc.pages[2].markdown.contains("Slide Three"));

    let pptx_sel = convert(&conv, pptx_src, &Request::pages("2-3").unwrap())
        .await
        .unwrap();
    assert_eq!(
        pptx_sel.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(pptx_sel.metadata.page_count, Some(3));

    // 3. 2-sheet XLSX with non-ASCII sheet name ("Übersicht", "Daten") -> Sheet
    let xlsx_src = Source::from_path(fixture_path("sample_2_sheets.xlsx")).unwrap();
    let xlsx_doc = convert(&conv, xlsx_src, &Request::default()).await.unwrap();
    assert_eq!(xlsx_doc.unit, PageUnit::Sheet);
    assert_eq!(xlsx_doc.pages.len(), 2);
    assert_eq!(xlsx_doc.pages[0].label.as_deref(), Some("Übersicht"));
    assert_eq!(xlsx_doc.pages[1].label.as_deref(), Some("Daten"));

    let md = xlsx_doc.markdown(&RenderOptions::default());
    assert!(
        md.contains(r#"<!-- docler:page_break {"name":"\u00dcbersicht","next_page":1} -->"#),
        "expected Python-compatible escaped sheet marker, got:\n{md}"
    );
}

#[cfg(feature = "html")]
#[tokio::test]
async fn html_converts_to_one_whole_page_with_metadata_and_images() {
    let conv = docler::Html;
    let src = Source::from_path(fixture_path("sample.html")).unwrap();
    assert_eq!(src.mime_type, "text/html");

    let doc = convert(&conv, src.clone(), &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.unit, PageUnit::Whole);
    assert_eq!(doc.pages.len(), 1);
    assert_eq!(doc.pages[0].number, 1);
    assert_eq!(doc.metadata.converter, "html");
    assert_eq!(doc.metadata.page_count, Some(1));
    assert_eq!(doc.metadata.title.as_deref(), Some("Sample Report"));
    assert_eq!(doc.metadata.author.as_deref(), Some("Ada Lovelace"));
    assert_eq!(doc.metadata.extra["encoding"], "UTF-8");

    let md = &doc.pages[0].markdown;
    assert!(md.contains("# Quarterly Report"), "{md}");
    assert!(md.contains("**12%**"), "{md}");
    assert!(
        md.contains("[details](https://example.org/details)"),
        "{md}"
    );
    assert!(md.contains("Grüße 1"), "{md}");
    for leaked in [
        "color: red",
        "do-not-render",
        "enable JavaScript",
        "Sample   Report",
    ] {
        assert!(!md.contains(leaked), "`{leaked}` leaked into {md}");
    }

    // The data URI became an extracted image, the relative reference a link.
    assert_eq!(doc.images.len(), 1);
    assert_eq!(doc.images[0].mime_type, "image/png");
    assert_eq!(doc.images[0].page, Some(1));
    assert!(md.contains("![Growth chart](img-0.png)"), "{md}");
    assert!(md.contains("[Company logo](<images/logo.png>)"), "{md}");

    // Without images, the data URI becomes its alt text.
    let no_images = convert(&conv, src.clone(), &Request::default().with_images(false))
        .await
        .unwrap();
    assert!(no_images.images.is_empty());
    assert!(!no_images.pages[0].markdown.contains("img-0"));
    assert!(no_images.pages[0].markdown.contains("Growth chart"));

    // A whole document has exactly page 1.
    let first = convert(&conv, src.clone(), &Request::pages("1").unwrap())
        .await
        .unwrap();
    assert_eq!(first.pages.len(), 1);
    let err = convert(&conv, src, &Request::pages("2").unwrap())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            Error::InvalidPageSelection {
                page_count: Some(1),
                ..
            }
        ),
        "{err:?}"
    );
}

#[cfg(feature = "html")]
#[tokio::test]
async fn html_honors_declared_legacy_charsets_and_xhtml() {
    let conv = docler::Html;

    // `<meta charset>` declaration.
    let src = Source::from_bytes(
        b"<html><head><meta charset=windows-1251></head><body><p>\xCF\xF0\xE8\xE2\xE5\xF2</p></body></html>"
            .to_vec(),
        "text/html",
    );
    let doc = convert(&conv, src, &Request::default()).await.unwrap();
    assert_eq!(doc.pages[0].markdown, "Привет");
    assert_eq!(doc.metadata.extra["encoding"], "windows-1251");

    // MIME `charset` parameter (capabilities ignore parameters).
    let src = Source::from_bytes(
        b"<p>Gr\xFC\xDFe</p>".to_vec(),
        "Text/HTML; charset=ISO-8859-1",
    );
    let doc = convert(&conv, src, &Request::default()).await.unwrap();
    assert_eq!(doc.pages[0].markdown, "Grüße");

    let src = Source::from_bytes(
        br#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><h2>X</h2></body></html>"#
            .to_vec(),
        "application/xhtml+xml",
    );
    let doc = convert(&conv, src, &Request::default()).await.unwrap();
    assert!(
        doc.pages[0].markdown.contains("## X"),
        "{:?}",
        doc.pages[0].markdown
    );

    let pdf = Source::from_bytes(b"%PDF-1.7".to_vec(), "application/pdf");
    let err = convert(&conv, pdf, &Request::default()).await.unwrap_err();
    assert!(matches!(err, Error::Unsupported { .. }), "{err:?}");
}

/// Icons have a `<title>`, too.
#[cfg(feature = "html")]
#[tokio::test]
async fn html_title_is_not_that_of_an_icon() {
    let src = Source::from_bytes(
        b"<body><svg><title>Menu</title></svg><h1>Hi</h1><ul><li>a</li></ul><hr></body>".to_vec(),
        "text/html",
    );
    let doc = convert(&docler::Html, src, &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.metadata.title, None);
    let md = &doc.pages[0].markdown;
    assert!(md.ends_with("# Hi\n\n*   a\n\n* * *"), "{md:?}");
}

#[cfg(feature = "text")]
#[tokio::test]
async fn text_passes_markdown_and_plain_text_through() {
    let conv = docler::Text;

    let src = Source::from_path(fixture_path("sample.md")).unwrap();
    assert_eq!(src.mime_type, "text/markdown");
    let doc = convert(&conv, src, &Request::default()).await.unwrap();
    assert_eq!(doc.unit, PageUnit::Whole);
    assert_eq!(doc.metadata.converter, "text");
    assert!(doc.images.is_empty());
    let md = &doc.pages[0].markdown;
    let original = std::fs::read_to_string(fixture_path("sample.md")).unwrap();
    // Only the relative image reference changes (into a link); the badge has a URL and the
    // images in code are not images, so both stay literal.
    let expected = original.replace("![Logo](assets/logo.png)", "[Logo](<assets/logo.png>)");
    assert_eq!(md, &expected);

    let src = Source::from_path(fixture_path("sample.txt")).unwrap();
    assert_eq!(src.mime_type, "text/plain");
    let doc = convert(&conv, src, &Request::default()).await.unwrap();
    assert_eq!(
        doc.pages[0].markdown,
        "Plain text with a tab\tand Umlaut: ä\n"
    );
    assert_eq!(doc.metadata.extra["encoding"], "UTF-8");

    // Undeclared non-UTF-8 is refused, a declared charset is honored.
    let latin1 = b"Gr\xFC\xDFe".to_vec();
    let err = convert(
        &conv,
        Source::from_bytes(latin1.clone(), "text/plain"),
        &Request::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::Backend { .. }), "{err:?}");
    let doc = convert(
        &conv,
        Source::from_bytes(latin1, "text/plain; charset=latin1"),
        &Request::default(),
    )
    .await
    .unwrap();
    assert_eq!(doc.pages[0].markdown, "Grüße");
}

/// htmd converts recursively: without a depth limit, a few thousand nested elements overflow the
/// stack, which aborts the whole process.
#[cfg(feature = "html")]
#[tokio::test]
async fn html_nested_too_deeply_is_an_error_not_a_crash() {
    let nested = |open: &str, close: &str, depth: usize| {
        let html = format!("{}deep text{}", open.repeat(depth), close.repeat(depth));
        Source::from_bytes(html.into_bytes(), "text/html")
    };

    for (open, close) in [
        ("<div>", "</div>"),
        ("<ul><li>", "</li></ul>"),
        ("<blockquote>", "</blockquote>"),
        ("<table><tr><td>", "</td></tr></table>"),
    ] {
        let elements = open.matches('<').count();
        let doc = convert(
            &docler::Html,
            nested(open, close, 300 / elements),
            &Request::default(),
        )
        .await
        .unwrap();
        assert!(doc.pages[0].markdown.contains("deep text"), "{open}");

        let err = convert(
            &docler::Html,
            nested(open, close, 5_000 / elements),
            &Request::default(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Error::Backend { .. }), "{open}: {err}");
        assert!(err.to_string().contains("nested"), "{open}: {err}");
    }
}

#[cfg(all(feature = "html", feature = "text", feature = "unpdf"))]
#[tokio::test]
async fn router_dispatches_html_text_and_pdf() {
    use std::sync::Arc;

    let router = docler::Router::new()
        .route("application/pdf", Arc::new(docler::Unpdf))
        .route("text/html", Arc::new(docler::Html))
        .route("text/*", Arc::new(docler::Text));
    for (name, converter) in [
        ("sample.html", "html"),
        ("sample.md", "text"),
        ("sample.txt", "text"),
        ("pdf_sample.pdf", "unpdf"),
    ] {
        let src = Source::from_path(fixture_path(name)).unwrap();
        let doc = convert(&router, src, &Request::default()).await.unwrap();
        assert_eq!(doc.metadata.converter, converter, "{name}");
    }
}

#[cfg(feature = "calamine")]
#[tokio::test]
async fn calamine_converts_ods_and_xlsx_sheets() {
    let conv = docler::Calamine;

    for name in ["sample_rich.ods", "sample_rich.xlsx"] {
        let src = Source::from_path(fixture_path(name)).unwrap();
        let doc = convert(&conv, src.clone(), &Request::default())
            .await
            .unwrap();
        assert_eq!(doc.unit, PageUnit::Sheet, "{name}");
        assert_eq!(doc.metadata.converter, "calamine");
        assert_eq!(doc.metadata.page_count, Some(4), "{name}");
        let labels: Vec<_> = doc.pages.iter().map(|p| p.label.as_deref()).collect();
        assert_eq!(
            labels,
            [Some("Sales"), Some("Hidden"), Some("Offset"), Some("Empty")],
            "{name}"
        );

        let sales = &doc.pages[0].markdown;
        assert!(
            sales.starts_with(
                "## Sales\n\n| Date | Region | Units | Price | Total | Paid |\n\
                 | --- | --- | --- | --- | --- | --- |\n\
                 | 2026-01-15 | Nord | 3 | 9.99 | 29.97 | TRUE |\n\
                 | 2026-02-01T13:30:00 | Süd \\| West | 10 | 0.5 | 5 | FALSE |\n\
                 |  | Pipe\\|and*star |  |  |  |  |\n\
                 | Merged note |  |  |  |  |  |"
            ),
            "{name}: {sales}"
        );
        assert_eq!(doc.pages[1].extra["visibility"], "hidden", "{name}");
        assert!(doc.pages[0].extra.get("visibility").is_none());
        // The used range starts at C4: no padding columns.
        assert_eq!(
            doc.pages[2].markdown,
            "## Offset\n\n| starts at C4 |  |\n| --- | --- |\n|  | 1.5 |"
        );
        assert_eq!(doc.pages[3].markdown, "## Empty");

        // One picture: anchored on Sales in xlsx, tied to no sheet in ods.
        assert_eq!(doc.images.len(), 1, "{name}");
        assert_eq!(doc.images[0].mime_type, "image/png");
        let expected_page = if name.ends_with(".xlsx") {
            Some(1)
        } else {
            None
        };
        assert_eq!(doc.images[0].page, expected_page, "{name}");
        assert_eq!(
            sales.contains("](img-0.png)"),
            expected_page.is_some(),
            "{name}: {sales}"
        );

        // Sheet selection filters pages and their images.
        let sel = convert(&conv, src.clone(), &Request::pages("2-3").unwrap())
            .await
            .unwrap();
        assert_eq!(
            sel.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(
            sel.images.len(),
            usize::from(expected_page.is_none()),
            "{name}"
        );

        let no_images = convert(&conv, src, &Request::default().with_images(false))
            .await
            .unwrap();
        assert!(no_images.images.is_empty());
        assert!(!no_images.pages[0].markdown.contains("img-0"));
    }

    let md = convert(
        &conv,
        Source::from_path(fixture_path("sample_2_sheets.xlsx")).unwrap(),
        &Request::default(),
    )
    .await
    .unwrap()
    .markdown(&RenderOptions::default());
    assert!(
        md.contains(r#"<!-- docler:page_break {"name":"\u00dcbersicht","next_page":1} -->"#),
        "{md}"
    );
}

#[cfg(feature = "csv")]
#[tokio::test]
async fn csv_converts_to_one_table() {
    let conv = docler::Csv::new();

    let src = Source::from_path(fixture_path("sample_semicolon.csv")).unwrap();
    assert_eq!(src.mime_type, "text/csv");
    let doc = convert(&conv, src, &Request::default()).await.unwrap();
    assert_eq!(doc.unit, PageUnit::Whole);
    assert_eq!(doc.metadata.converter, "csv");
    assert_eq!(doc.metadata.extra["delimiter"], "semicolon");
    assert_eq!(
        doc.pages[0].markdown,
        "| Artikel | Preis | Notiz |\n| --- | --- | --- |\n| Apfel | 1,50 | rot; süß |\n| Birne | 2,00 | mehr-<br>zeilig |"
    );

    let tsv = Source::from_bytes(b"a\tb\n1\t2\n".to_vec(), "text/tab-separated-values");
    let doc = convert(&conv, tsv, &Request::default()).await.unwrap();
    assert_eq!(doc.pages[0].markdown, "| a | b |\n| --- | --- |\n| 1 | 2 |");
}

#[cfg(all(feature = "calamine", feature = "csv"))]
#[tokio::test]
async fn only_images_that_are_missing_are_escaped_in_cells() {
    let csv = "see ![shot](shot.png)\n![logo](https://example.com/logo.png)\n\"vec![1, 2]\"\n";
    let csv = Source::from_bytes(csv.as_bytes().to_vec(), "text/csv");
    let xlsx = Source::from_path(fixture_path("sample_image_syntax.xlsx")).unwrap();
    let table = r"| see \![shot](shot.png) |
| --- |
| ![logo](https://example.com/logo.png) |
| vec![1, 2] |";
    let req = Request::default();
    let doc = convert(&docler::Csv::new(), csv, &req).await.unwrap();
    assert_eq!(doc.pages[0].markdown, table);
    let doc = convert(&docler::Calamine, xlsx, &req).await.unwrap();
    assert_eq!(doc.pages[0].markdown, format!("## Notes\n\n{table}"));
}
