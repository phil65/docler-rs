//! The `docling` converter. The tests with models are `#[ignore]`d: they need the ones of
//! `docler-rs models download`, with their folder in `DOCLING_RS_MODELS_DIR`.
#![cfg(feature = "docling")]

use std::path::PathBuf;

use docler::{Converter as _, Docling, Document, PageUnit, Request, Source, convert};

fn file(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests")
        .join(rel)
}

async fn run(converter: &Docling, rel: &str, req: &Request) -> docler::Result<Document> {
    convert(converter, Source::from_path(file(rel)).unwrap(), req).await
}

#[tokio::test]
async fn reads_documents_without_models() {
    let docling = Docling::new();
    for name in ["report.odt", "report.rtf", "report.epub"] {
        let doc = run(&docling, &format!("fixtures/{name}"), &Request::default())
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(doc.unit, PageUnit::Whole, "{name}");
        assert_eq!(doc.pages.len(), 1, "{name}");
        let markdown = &doc.pages[0].markdown;
        assert!(
            markdown.contains("Quarterly Field Report"),
            "{name}: {markdown}"
        );
        assert!(markdown.contains("| Beta"), "{name}: {markdown}");
        assert!(!markdown.contains("<!-- image -->"), "{name}: {markdown}");
    }

    let mail = "From: Ann <ann@example.org>\r\nTo: bob@example.org\r\nSubject: Site visit\r\n\
                Content-Type: text/plain; charset=utf-8\r\n\r\nSee you on Monday.\r\n";
    let source = Source::from_bytes(mail, "message/rfc822");
    let doc = convert(&docling, source, &Request::default())
        .await
        .unwrap();
    assert!(doc.pages[0].markdown.contains("See you on Monday."));
}

#[tokio::test]
#[ignore = "needs the docling models (DOCLING_RS_MODELS_DIR)"]
async fn keeps_every_page_of_text_that_runs_across_them() {
    let doc = run(&Docling::new(), "corpus/long.pdf", &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.unit, PageUnit::PdfPage);
    assert_eq!(doc.metadata.page_count, Some(4));
    let numbers: Vec<u32> = doc.pages.iter().map(|p| p.number).collect();
    assert_eq!(numbers, [1, 2, 3, 4]);
    assert!(doc.pages.iter().all(|p| p.markdown.len() > 500));
}

#[cfg(feature = "render")]
#[tokio::test]
#[ignore = "needs the docling models (DOCLING_RS_MODELS_DIR)"]
async fn reads_text_in_images() {
    let pdf = std::fs::read(file("corpus/report.pdf")).unwrap();
    let page = docler::PageSelection::parse("1").unwrap();
    let options = docler::PageImageOptions::default();
    let image = docler::render_pages(&pdf, &page, None, &options).unwrap();
    let source = Source::from_bytes(image[0].data.clone(), "image/png");

    let doc = convert(&Docling::new(), source.clone(), &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.unit, PageUnit::Whole);
    let markdown = &doc.pages[0].markdown;
    assert!(markdown.contains("visited twelve sites"), "{markdown}");
    assert!(markdown.contains("| Beta"), "{markdown}");

    let without_ocr = Docling::new().with_ocr(false);
    let doc = convert(&without_ocr, source, &Request::default())
        .await
        .unwrap();
    assert!(!doc.pages[0].markdown.contains("twelve"));
}

#[tokio::test]
#[ignore = "needs the docling models (DOCLING_RS_MODELS_DIR)"]
async fn reads_tables_and_pictures() {
    let docling = Docling::new();
    // The merged header of the table on page 2 is repeated for each of its columns.
    let request = Request::pages("2").unwrap();
    let doc = run(&docling, "corpus/layout.pdf", &request).await.unwrap();
    assert_eq!(doc.pages.len(), 1);
    assert_eq!(doc.pages[0].number, 2);
    let markdown = &doc.pages[0].markdown;
    assert!(
        markdown.contains("Samples taken - Surface - Spring"),
        "{markdown}"
    );

    // Pictures of several pages get different ids.
    let doc = run(&docling, "corpus/letterhead.pdf", &Request::default())
        .await
        .unwrap();
    let pictures: Vec<_> = doc.images.iter().map(|i| (i.id.as_str(), i.page)).collect();
    assert_eq!(pictures, [("img-0", Some(1)), ("img-1", Some(2))]);
    assert!(doc.pages[1].markdown.contains("![img-1](img-1.png)"));

    let request = Request::default().with_images(false);
    let doc = run(&docling, "corpus/letterhead.pdf", &request)
        .await
        .unwrap();
    assert!(doc.images.is_empty());
    assert!(
        !doc.markdown(&docler::RenderOptions::default())
            .contains("![")
    );
}

/// docling would convert it as the PDF it is: all pages at once, with the models.
#[tokio::test]
async fn refuses_a_pdf_declared_as_another_format() {
    let mut pdf = b" ".to_vec();
    pdf.extend(std::fs::read(file("corpus/report.pdf")).unwrap());
    for mime in ["application/vnd.oasis.opendocument.text", "application/rtf"] {
        let source = Source::from_bytes(pdf.clone(), mime);
        let result = convert(&Docling::new(), source, &Request::default()).await;
        assert!(
            matches!(result, Err(docler::Error::Backend { .. })),
            "{mime}: {result:?}"
        );
    }
}

#[tokio::test]
#[ignore = "needs the docling models (DOCLING_RS_MODELS_DIR)"]
async fn reads_encrypted_pdfs() {
    let name = "fixtures/sample_encrypted.pdf";
    let error = run(&Docling::new(), name, &Request::default()).await;
    assert!(matches!(error, Err(docler::Error::WrongPassword)));
    let request = Request::default().with_password("secret");
    let doc = run(&Docling::new(), name, &request).await.unwrap();
    assert!(!doc.pages[0].markdown.is_empty());
}

#[test]
fn says_which_files_it_reads() {
    let docling = Docling::new();
    assert!(docling.mime_types().iter().any(|m| m == "image/png"));
    assert!(docling.capabilities("application/pdf").is_some());
}
