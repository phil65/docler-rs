//! Live integration tests for remote backends (`#[ignore]` by default).
//!
//! Run with:
//! ```bash
//! mbx test --all-features --test live_remote -- --ignored --nocapture
//! ```
//! Each test skips cleanly if its required environment variable (or local `docling-serve`
//! instance) is unavailable, and converts non-initial pages (`2-3`) of
//! `tests/fixtures/pdf_sample_page_nums.pdf`. To confirm that page selection and renumbering
//! actually returned pages 2 and 3 (and not shifted pages 1 and 2), each returned page's words
//! are matched against all pages converted locally with `Unpdf`.

#![cfg(all(
    feature = "unpdf",
    any(
        feature = "mistral",
        feature = "azure",
        feature = "docling-serve",
        feature = "datalab",
        feature = "upstage",
        feature = "llamaparse"
    )
))]

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use docler::{Converter, PageUnit, Request, Source, Unpdf, convert};

fn sample_pdf() -> Source {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/pdf_sample_page_nums.pdf");
    Source::from_path(path).expect("read pdf_sample_page_nums.pdf")
}

/// Extract normalized lowercase words (length >= 4, ASCII alphanumeric) for robust cross-backend
/// page matching that ignores formatting differences and short digits/footers.
fn word_set(markdown: &str) -> HashSet<String> {
    markdown
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.len() >= 4)
        .collect()
}

fn overlap_score(a: &HashSet<String>, b: &HashSet<String>) -> usize {
    a.intersection(b).count()
}

async fn assert_live_pages_2_3(conv: &dyn Converter) {
    let src = sample_pdf();

    // Reference: convert all pages locally with Unpdf so we know each page's ground-truth text.
    let reference = convert(&Unpdf, src.clone(), &Request::default())
        .await
        .expect("local Unpdf reference conversion should succeed");
    let ref_words: Vec<(u32, HashSet<String>)> = reference
        .pages
        .iter()
        .map(|p| (p.number, word_set(&p.markdown)))
        .collect();

    let doc = convert(conv, src, &Request::pages("2-3").unwrap())
        .await
        .expect("live remote conversion should succeed");
    assert_eq!(doc.unit, PageUnit::PdfPage);
    assert_eq!(
        doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![2, 3]
    );

    for page in &doc.pages {
        let remote_words = word_set(&page.markdown);
        assert!(
            !remote_words.is_empty(),
            "remote page {} returned no extractable words",
            page.number
        );

        let scores: Vec<(u32, usize)> = ref_words
            .iter()
            .map(|(ref_num, rw)| (*ref_num, overlap_score(&remote_words, rw)))
            .collect();
        let &(best_ref_page, best_score) = scores
            .iter()
            .max_by_key(|(_, score)| *score)
            .expect("reference has pages");

        assert_eq!(
            best_ref_page, page.number,
            "remote page {} matched local page {best_ref_page} better than itself (scores: {scores:?})",
            page.number
        );
        assert!(
            best_score >= 5,
            "remote page {} had unexpectedly low word overlap ({best_score}) with local page {}",
            page.number,
            page.number
        );
    }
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

    // Skip cleanly if no docling-serve instance is reachable.
    let probe_url = format!("{}/health", endpoint.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .expect("probe client");
    if client.get(&probe_url).send().await.is_err() {
        eprintln!("skipping live_docling_serve_pages_2_3: {probe_url} not reachable");
        return;
    }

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
