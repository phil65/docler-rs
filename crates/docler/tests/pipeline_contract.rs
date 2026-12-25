use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use docler::{
    Capabilities, Converter, Error, Image, Numbering, PageUnit, RawDocument, RawPage, Request,
    Router, Selection, Source, convert, convert_dir, convert_many, pdf,
};
use futures::StreamExt as _;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

/// Configurable mock converter for testing every branch of the pipeline contract.
struct MockConverter {
    name: &'static str,
    mime: &'static str,
    caps: Capabilities,
    mode: MockMode,
}

enum MockMode {
    /// Inspect PDF via lopdf and emit one page per page in the input it received.
    /// When `Selection::Native` with `resolved_pages`, emits pages for those numbers.
    PdfNormal,
    /// Return pages with deliberately broken numbers (e.g. duplicate or out of order).
    BrokenNumbers(Vec<u32>),
    /// Return a single page with custom markdown and optional images.
    Custom {
        markdown: String,
        images: Vec<Image>,
    },
    /// Return N fixed slides/sheets (for non-PDF selection tests).
    FixedPages(u32),
}

#[async_trait]
impl Converter for MockConverter {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.name)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        vec![Cow::Borrowed(self.mime)]
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        (mime_type == self.mime).then(|| self.caps.clone())
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> docler::Result<RawDocument> {
        match &self.mode {
            MockMode::PdfNormal => {
                let info = pdf::inspect_pdf(&src.data, None)?;
                let pages = if let Some(resolved) = req.resolved_pages() {
                    match self.caps.numbering {
                        Numbering::Source => resolved
                            .iter()
                            .map(|&n| RawPage::new(n, format!("Native page {n}")))
                            .collect(),
                        Numbering::Sequential => resolved
                            .iter()
                            .enumerate()
                            .map(|(i, &real)| {
                                RawPage::new((i + 1) as u32, format!("Sequential for {real}"))
                            })
                            .collect(),
                    }
                } else {
                    (1..=info.page_count)
                        .map(|n| RawPage::new(n, format!("Slice page {n}")))
                        .collect()
                };
                Ok(RawDocument {
                    pages,
                    ..RawDocument::default()
                })
            }
            MockMode::BrokenNumbers(nums) => Ok(RawDocument {
                pages: nums
                    .iter()
                    .map(|&n| RawPage::new(n, format!("Broken {n}")))
                    .collect(),
                ..RawDocument::default()
            }),
            MockMode::Custom { markdown, images } => Ok(RawDocument {
                pages: vec![RawPage::new(1, markdown.clone())],
                images: images.clone(),
                ..RawDocument::default()
            }),
            MockMode::FixedPages(n) => Ok(RawDocument {
                pages: (1..=*n)
                    .map(|i| RawPage {
                        number: i,
                        label: Some(format!("Slide {i}")),
                        markdown: format!("# Slide {i}"),
                        needs_ocr: None,
                        extra: serde_json::Map::new(),
                    })
                    .collect(),
                page_count: Some(*n),
                ..RawDocument::default()
            }),
        }
    }
}

fn base_pdf_caps(selection: Selection, numbering: Numbering) -> Capabilities {
    Capabilities {
        unit: PageUnit::PdfPage,
        page_selection: selection,
        numbering,
        password: false,
        images: true,
        remote: false,
        price_per_page_usd: None,
    }
}

#[tokio::test]
async fn pipeline_slices_and_renumbers_for_selection_none() {
    let conv = MockConverter {
        name: "mock-slice",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::None, Numbering::Source),
        mode: MockMode::PdfNormal,
    };

    let src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    let total = pdf::inspect_pdf(&src.data, None).unwrap().page_count;
    let req = Request::pages("2-3").unwrap();
    let doc = convert(&conv, src, &req).await.unwrap();

    assert_eq!(doc.pages.len(), 2);
    assert_eq!(doc.pages[0].number, 2);
    assert_eq!(doc.pages[1].number, 3);
    assert_eq!(doc.metadata.page_count, Some(total));
    assert_eq!(doc.metadata.converter, "mock-slice");
}

#[tokio::test]
async fn pipeline_maps_sequential_numbering_with_native_selection() {
    let conv = MockConverter {
        name: "mock-seq",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Sequential),
        mode: MockMode::PdfNormal,
    };

    let src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    let req = Request::pages("1,3").unwrap();
    let doc = convert(&conv, src, &req).await.unwrap();

    assert_eq!(doc.pages.len(), 2);
    assert_eq!(doc.pages[0].number, 1);
    assert_eq!(doc.pages[0].markdown, "Sequential for 1");
    assert_eq!(doc.pages[1].number, 3);
    assert_eq!(doc.pages[1].markdown, "Sequential for 3");
}

#[tokio::test]
async fn pipeline_rejects_wrong_page_numbers_as_contract_error() {
    let conv = MockConverter {
        name: "mock-broken",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::BrokenNumbers(vec![2, 1]),
    };
    let src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    let err = convert(&conv, src, &Request::default()).await.unwrap_err();
    assert!(matches!(err, Error::Contract { .. }));
}

#[tokio::test]
async fn pipeline_rejects_a_missing_page_of_a_sequential_backend() {
    let src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    for (numbers, complete) in [
        (vec![1, 2], false),
        (vec![1, 2, 3], true),
        (vec![1, 2, 3, 4], false),
    ] {
        let conv = MockConverter {
            name: "mock-seq",
            mime: "application/pdf",
            caps: base_pdf_caps(Selection::Native, Numbering::Sequential),
            mode: MockMode::BrokenNumbers(numbers),
        };
        match convert(&conv, src.clone(), &Request::default()).await {
            Ok(doc) => assert!(complete && doc.pages.len() == 3),
            Err(err) => assert!(!complete && matches!(err, Error::Contract { .. }), "{err}"),
        }
    }
}

#[tokio::test]
async fn pipeline_validates_internal_image_refs_and_ignores_code_and_urls() {
    let valid_img = Image {
        id: "img-0".to_owned(),
        page: Some(1),
        mime_type: "image/png".to_owned(),
        data: Bytes::from_static(b"pngbytes"),
        description: None,
    };

    // Valid internal ref + external URL + code block ref -> accepted
    let ok_conv = MockConverter {
        name: "mock-img-ok",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::Custom {
            markdown: "![img-0](img-0.png)\n\n![ext](https://example.com/a.png)\n\n`![c](nope.png)`\n\n```\n![f](nope2.png)\n```".to_owned(),
            images: vec![valid_img],
        },
    };
    let src = Source::from_path(fixture_path("pdf_sample.pdf")).unwrap();
    let doc = convert(&ok_conv, src.clone(), &Request::default())
        .await
        .unwrap();
    assert_eq!(doc.images.len(), 1);

    // Dangling internal ref -> Error::Contract
    let bad_conv = MockConverter {
        name: "mock-img-bad",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::Custom {
            markdown: "Missing: ![img-9](img-9.png)".to_owned(),
            images: Vec::new(),
        },
    };
    let err = convert(&bad_conv, src, &Request::default())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Contract { .. }));
}

#[tokio::test]
async fn pipeline_handles_out_of_range_and_open_ended_for_pdf_and_pptx() {
    let pdf_conv = MockConverter {
        name: "mock-pdf",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::PdfNormal,
    };
    let pdf_src = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();
    let total = pdf::inspect_pdf(&pdf_src.data, None).unwrap().page_count;

    // Out-of-range PDF -> InvalidPageSelection
    let err = convert(&pdf_conv, pdf_src.clone(), &Request::pages("1-50").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        Error::InvalidPageSelection {
            page_count: Some(c),
            ..
        } if c == total
    ));

    // Open-ended PDF ("3-") -> 3..=total
    let doc = convert(&pdf_conv, pdf_src, &Request::pages("3-").unwrap())
        .await
        .unwrap();
    let nums: Vec<u32> = doc.pages.iter().map(|p| p.number).collect();
    assert_eq!(nums, (3..=total).collect::<Vec<_>>());

    // Non-PDF (pptx): selection resolved after conversion
    let pptx_mime = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
    let pptx_conv = MockConverter {
        name: "mock-pptx",
        mime: pptx_mime,
        caps: Capabilities {
            unit: PageUnit::Slide,
            page_selection: Selection::None,
            numbering: Numbering::Source,
            password: false,
            images: false,
            remote: false,
            price_per_page_usd: None,
        },
        mode: MockMode::FixedPages(3),
    };
    let pptx_src = Source::from_path(fixture_path("sample_3_slides.pptx")).unwrap();
    assert_eq!(pptx_src.mime_type, pptx_mime);

    let slide_doc = convert(&pptx_conv, pptx_src.clone(), &Request::pages("2-").unwrap())
        .await
        .unwrap();
    assert_eq!(
        slide_doc.pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(slide_doc.metadata.page_count, Some(3));

    // Out-of-range pptx -> InvalidPageSelection
    let err = convert(&pptx_conv, pptx_src, &Request::pages("1-5").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        Error::InvalidPageSelection {
            page_count: Some(3),
            ..
        }
    ));
}

#[tokio::test]
async fn pipeline_decrypts_pdf_when_backend_cannot() {
    let conv = MockConverter {
        name: "mock-no-pw",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::PdfNormal,
    };
    let src = Source::from_path(fixture_path("sample_encrypted.pdf")).unwrap();

    // Missing password -> WrongPassword
    assert!(matches!(
        convert(&conv, src.clone(), &Request::default()).await,
        Err(Error::WrongPassword)
    ));

    // Correct password -> pipeline decrypts and backend succeeds
    let req = Request::default().with_password("secret");
    let doc = convert(&conv, src, &req).await.unwrap();
    assert!(doc.pages.len() >= 3);
}

#[tokio::test]
async fn router_computes_capabilities_dynamically_and_routes() {
    let pdf_conv: Arc<dyn Converter> = Arc::new(MockConverter {
        name: "pdf-backend",
        mime: "application/pdf",
        caps: Capabilities {
            unit: PageUnit::PdfPage,
            page_selection: Selection::Native,
            numbering: Numbering::Source,
            password: false,
            images: true,
            remote: true,
            price_per_page_usd: Some(0.005),
        },
        mode: MockMode::PdfNormal,
    });
    let pptx_mime = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
    let pptx_conv: Arc<dyn Converter> = Arc::new(MockConverter {
        name: "pptx-backend",
        mime: pptx_mime,
        caps: Capabilities {
            unit: PageUnit::Slide,
            page_selection: Selection::None,
            numbering: Numbering::Source,
            password: false,
            images: false,
            remote: false,
            price_per_page_usd: None,
        },
        mode: MockMode::FixedPages(3),
    });

    let router = Router::new()
        .route("application/pdf", pdf_conv)
        .route("application/*", pptx_conv);

    let pdf_caps = router.capabilities("application/pdf").unwrap();
    assert_eq!(pdf_caps.unit, PageUnit::PdfPage);
    assert!(pdf_caps.remote);
    assert_eq!(pdf_caps.price_per_page_usd, Some(0.005));

    let pptx_caps = router.capabilities(pptx_mime).unwrap();
    assert_eq!(pptx_caps.unit, PageUnit::Slide);
    assert!(!pptx_caps.remote);

    assert!(router.capabilities("text/plain").is_none());

    let doc = convert(
        &router,
        Source::from_path(fixture_path("sample_3_slides.pptx")).unwrap(),
        &Request::default(),
    )
    .await
    .unwrap();
    assert_eq!(doc.unit, PageUnit::Slide);
    assert_eq!(doc.pages.len(), 3);
    assert_eq!(doc.metadata.converter, "pptx-backend");

    // MIME parameters (e.g. `; charset=binary`) still match routes
    assert!(
        router
            .capabilities("application/pdf; charset=binary")
            .is_some()
    );
}

#[tokio::test]
async fn convert_many_and_convert_dir_work() {
    let conv = MockConverter {
        name: "mock-batch",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::PdfNormal,
    };

    let s1 = Source::from_path(fixture_path("pdf_sample.pdf")).unwrap();
    let s2 = Source::from_path(fixture_path("pdf_sample_page_nums.pdf")).unwrap();

    let results: Vec<_> = convert_many(&conv, vec![s1, s2], &Request::default(), 2)
        .collect()
        .await;
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|(_, r)| r.is_ok()));

    // Directory conversion skips non-PDF files cleanly
    let tmp = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_path("pdf_sample.pdf"), tmp.path().join("doc.pdf")).unwrap();
    std::fs::write(tmp.path().join("notes.txt"), "ignored").unwrap();

    let dir_results: Vec<_> = convert_dir(&conv, tmp.path(), &Request::default(), 2)
        .collect()
        .await;
    assert_eq!(dir_results.len(), 1);
    assert!(dir_results[0].1.is_ok());
}

#[tokio::test]
async fn pipeline_rejects_unsafe_image_ids_and_unmapped_image_pages() {
    let src = Source::from_path(fixture_path("pdf_sample.pdf")).unwrap();

    // Path traversal image id -> Contract error
    let traversal_conv = MockConverter {
        name: "mock-traversal",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::Custom {
            markdown: "hello".to_owned(),
            images: vec![Image {
                id: "../../escape".to_owned(),
                page: Some(1),
                mime_type: "image/png".to_owned(),
                data: Bytes::from_static(b"png"),
                description: None,
            }],
        },
    };
    assert!(matches!(
        convert(&traversal_conv, src.clone(), &Request::default()).await,
        Err(Error::Contract { .. })
    ));

    // Leading dot image id -> Contract error
    let dot_conv = MockConverter {
        name: "mock-dot",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::Custom {
            markdown: "hello".to_owned(),
            images: vec![Image {
                id: ".hidden".to_owned(),
                page: Some(1),
                mime_type: "image/png".to_owned(),
                data: Bytes::from_static(b"png"),
                description: None,
            }],
        },
    };
    assert!(matches!(
        convert(&dot_conv, src.clone(), &Request::default()).await,
        Err(Error::Contract { .. })
    ));

    // Image referencing a page not returned by the backend -> Contract error
    let bad_page_conv = MockConverter {
        name: "mock-bad-img-page",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::Custom {
            markdown: "hello".to_owned(),
            images: vec![Image {
                id: "img-0".to_owned(),
                page: Some(99),
                mime_type: "image/png".to_owned(),
                data: Bytes::from_static(b"png"),
                description: None,
            }],
        },
    };
    assert!(matches!(
        convert(&bad_page_conv, src, &Request::default()).await,
        Err(Error::Contract { .. })
    ));
}

#[test]
fn marked_markdown_preserves_leading_page_or_errors_on_conflict() {
    // Text before next_page:2 becomes page 1
    let md = "Page one text\n\n<!-- docler:page_break {\"next_page\":2} -->\n\nPage two text";
    let doc = docler::Document::from_marked_markdown(md).unwrap();
    assert_eq!(doc.pages.len(), 2);
    assert_eq!(doc.pages[0].number, 1);
    assert_eq!(doc.pages[0].markdown, "Page one text");
    assert_eq!(doc.pages[1].number, 2);
    assert_eq!(doc.pages[1].markdown, "Page two text");

    // Text before next_page:1 is a Contract error
    let bad = "Stray text\n\n<!-- docler:page_break {\"next_page\":1} -->\n\nPage one";
    assert!(matches!(
        docler::Document::from_marked_markdown(bad),
        Err(Error::Contract { .. })
    ));
}

#[test]
fn from_pages_reports_full_input_on_zero() {
    let err = docler::PageSelection::from_pages([1, 0, 3]).unwrap_err();
    assert!(matches!(
        err,
        Error::InvalidPageSelection { requested, page_count: None } if requested == "1,0,3"
    ));
}

#[test]
fn blocking_convert_works_without_runtime() {
    let conv = MockConverter {
        name: "mock-sync",
        mime: "application/pdf",
        caps: base_pdf_caps(Selection::Native, Numbering::Source),
        mode: MockMode::PdfNormal,
    };
    let src = Source::from_path(fixture_path("pdf_sample.pdf")).unwrap();
    let doc = docler::blocking::convert(&conv, src, &Request::default()).unwrap();
    assert!(!doc.pages.is_empty());
}
