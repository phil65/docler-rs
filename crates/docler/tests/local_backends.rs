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
