//! Live integration tests for remote backends (`#[ignore]` by default).
//!
//! Run with:
//! ```bash
//! mbx test --all-features --test live_remote -- --ignored --nocapture
//! ```
//! Each test skips cleanly if its required environment variable is not set, and converts
//! non-initial pages (`2-3`) of `tests/fixtures/pdf_sample_page_nums.pdf` to verify real
//! vendor endpoints and source-page renumbering.

#![cfg(any(
    feature = "mistral",
    feature = "azure",
    feature = "docling-serve",
    feature = "datalab",
    feature = "upstage",
    feature = "llamaparse"
))]

use std::path::PathBuf;

use docler::{Converter, PageUnit, Request, Source, convert};

fn sample_pdf() -> Source {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/pdf_sample_page_nums.pdf");
    Source::from_path(path).expect("read pdf_sample_page_nums.pdf")
}

async fn assert_live_pages_2_3(conv: &dyn Converter) {
    let doc = convert(conv, sample_pdf(), &Request::pages("2-3").unwrap())
        .await
        .expect("live remote conversion should succeed");
    assert_eq!(doc.unit, PageUnit::PdfPage);
    assert_eq!(
        doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert!(
        doc.pages[0].markdown.contains('2'),
        "page 2 should contain printed page number 2: {:?}",
        doc.pages[0].markdown
    );
    assert!(
        doc.pages[1].markdown.contains('3'),
        "page 3 should contain printed page number 3: {:?}",
        doc.pages[1].markdown
    );
}

#[cfg(feature = "mistral")]
#[tokio::test]
#[ignore = "live API test (requires MISTRAL_API_KEY)"]
async fn live_mistral_pages_2_3() {
    let Ok(conv) = docler::Mistral::from_env() else {
        eprintln!("skipping live_mistral_pages_2_3: MISTRAL_API_KEY not set");
        return;
    };
    assert_live_pages_2_3(&conv).await;
}

#[cfg(feature = "azure")]
#[tokio::test]
#[ignore = "live API test (requires AZURE_DOC_INTELLIGENCE_ENDPOINT and AZURE_DOC_INTELLIGENCE_KEY)"]
async fn live_azure_pages_2_3() {
    let Ok(conv) = docler::AzureDocIntelligence::from_env() else {
        eprintln!("skipping live_azure_pages_2_3: Azure env vars not set");
        return;
    };
    assert_live_pages_2_3(&conv).await;
}

#[cfg(feature = "docling-serve")]
#[tokio::test]
#[ignore = "live API test (requires running docling-serve, optional DOCLING_SERVE_ENDPOINT)"]
async fn live_docling_serve_pages_2_3() {
    let endpoint = std::env::var("DOCLING_SERVE_ENDPOINT")
        .unwrap_or_else(|_| "http://localhost:5001".to_owned());
    let conv = docler::DoclingServe::new(endpoint);
    assert_live_pages_2_3(&conv).await;
}

#[cfg(feature = "datalab")]
#[tokio::test]
#[ignore = "live API test (requires DATALAB_API_KEY)"]
async fn live_datalab_pages_2_3() {
    let Ok(conv) = docler::DataLab::from_env() else {
        eprintln!("skipping live_datalab_pages_2_3: DATALAB_API_KEY not set");
        return;
    };
    assert_live_pages_2_3(&conv).await;
}

#[cfg(feature = "upstage")]
#[tokio::test]
#[ignore = "live API test (requires UPSTAGE_API_KEY)"]
async fn live_upstage_pages_2_3() {
    let Ok(conv) = docler::Upstage::from_env() else {
        eprintln!("skipping live_upstage_pages_2_3: UPSTAGE_API_KEY not set");
        return;
    };
    assert_live_pages_2_3(&conv).await;
}

#[cfg(feature = "llamaparse")]
#[tokio::test]
#[ignore = "live API test (requires LLAMAPARSE_API_KEY)"]
async fn live_llamaparse_pages_2_3() {
    let Ok(conv) = docler::LlamaParse::from_env() else {
        eprintln!("skipping live_llamaparse_pages_2_3: LLAMAPARSE_API_KEY not set");
        return;
    };
    assert_live_pages_2_3(&conv).await;
}
