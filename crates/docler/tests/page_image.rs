//! Rendering PDF pages as images (feature `render`).
#![cfg(feature = "render")]

use std::path::PathBuf;
use std::time::Duration;

use docler::{Error, PageImage, PageImageOptions, PageSelection, Region, render_pages};

fn read(path: &str) -> Vec<u8> {
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests");
    std::fs::read(tests.join(path)).unwrap()
}

fn render(path: &str, pages: &str, options: &PageImageOptions) -> Vec<PageImage> {
    render_pages(
        &read(path),
        &PageSelection::parse(pages).unwrap(),
        None,
        options,
    )
    .unwrap()
}

/// Width and height of a PNG, from its header.
fn png_size(data: &[u8]) -> (u32, u32) {
    assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n");
    let number = |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

#[test]
fn pages_have_the_size_of_the_resolution() {
    // A4: 594.96 x 841.92 points
    let images = render("corpus/layout.pdf", "1,3", &PageImageOptions::default());
    assert_eq!(images.iter().map(|i| i.page).collect::<Vec<_>>(), [1, 3]);
    for image in &images {
        assert_eq!((image.width, image.height), (1239, 1754));
        assert_eq!(png_size(&image.data), (1239, 1754));
        assert!(image.missing.is_empty(), "{:?}", image.missing);
    }
    assert_ne!(images[0].data, images[1].data);
}

#[test]
fn a_region_is_cut_out_of_the_page() {
    let region = Region::new(0.0, 0.5, 1.0, 1.0).unwrap();
    let options = PageImageOptions {
        region,
        ..PageImageOptions::default()
    };
    let lower_half = &render("corpus/layout.pdf", "2", &options)[0];
    assert_eq!((lower_half.width, lower_half.height), (1239, 877));
    assert_eq!(png_size(&lower_half.data), (1239, 877));
    // The table is in the upper half: nothing is left but white
    let upper_half = Region::new(0.0, 0.0, 1.0, 0.5).unwrap();
    let options = PageImageOptions {
        region: upper_half,
        ..options
    };
    let upper_half = &render("corpus/layout.pdf", "2", &options)[0];
    assert!(upper_half.data.len() > 4 * lower_half.data.len());
}

#[test]
fn the_longer_side_is_limited() {
    let options = PageImageOptions {
        max_size: Some(500),
        ..PageImageOptions::default()
    };
    let image = &render("corpus/layout.pdf", "1", &options)[0];
    assert_eq!((image.width, image.height), (353, 500));
    // Of a region, its own longer side: it keeps more detail than the page would
    let options = PageImageOptions {
        region: Region::new(0.0, 0.0, 0.5, 0.1).unwrap(),
        ..options
    };
    let image = &render("corpus/layout.pdf", "1", &options)[0];
    assert_eq!(image.width, 500);
    assert!((140..=143).contains(&image.height), "{}", image.height);
    // Never enlarged
    let options = PageImageOptions {
        max_size: Some(5000),
        ..PageImageOptions::default()
    };
    assert_eq!(render("corpus/layout.pdf", "1", &options)[0].height, 1754);
}

#[test]
fn mistakes_are_errors() {
    let data = read("corpus/layout.pdf");
    let page = PageSelection::parse("1").unwrap();
    for options in [
        PageImageOptions {
            dpi: 0.0,
            ..PageImageOptions::default()
        },
        PageImageOptions {
            dpi: f32::NAN,
            ..PageImageOptions::default()
        },
        PageImageOptions {
            max_size: Some(0),
            ..PageImageOptions::default()
        },
    ] {
        let error = render_pages(&data, &page, None, &options).unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)), "{error}");
    }
    let options = PageImageOptions::default();
    let beyond = PageSelection::parse("4").unwrap();
    assert!(matches!(
        render_pages(&data, &beyond, None, &options),
        Err(Error::InvalidPageSelection { .. })
    ));
    assert!(matches!(
        render_pages(b"not a PDF", &page, None, &options),
        Err(Error::Pdf(_))
    ));
}

#[test]
fn encrypted_pdfs_need_their_password() {
    let data = read("fixtures/sample_encrypted.pdf");
    let page = PageSelection::parse("1").unwrap();
    let options = PageImageOptions::default();
    for wrong in [None, Some("wrong")] {
        assert!(matches!(
            render_pages(&data, &page, wrong, &options),
            Err(Error::WrongPassword)
        ));
    }
    let images = render_pages(&data, &page, Some("secret"), &options).unwrap();
    assert_eq!(images.len(), 1);
}

#[test]
fn a_page_that_takes_too_long_is_an_error() {
    let options = PageImageOptions {
        timeout: Duration::ZERO,
        ..PageImageOptions::default()
    };
    let pages = PageSelection::parse("2-3").unwrap();
    let error = render_pages(&read("corpus/layout.pdf"), &pages, None, &options).unwrap_err();
    assert!(
        matches!(error, Error::RenderTimeout { page: 2, .. }),
        "{error}"
    );
    assert_eq!(error.to_string(), "rendering page 2 took longer than 0ns");
}
