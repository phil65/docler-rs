//! PDF pages, or regions of them, as images: for what Markdown and text can't carry, like
//! ticked boxes, diagrams and scans.

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use bytes::Bytes;
use unpdf::parser::raster::{PageRegion, RasterGaps, RasterOptions, RasteredPage};
use unpdf::{ParseOptions, PdfParser};

use crate::converter::PageSelection;
use crate::error::{Error, Result};

/// Part of a page as displayed, in fractions of its width and height from the top left:
/// `0.0, 0.5, 1.0, 1.0` is the lower half.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Region {
    /// The whole page.
    pub const PAGE: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
    };

    /// A region with its edges in `0.0..=1.0` and some area.
    pub fn new(left: f32, top: f32, right: f32, bottom: f32) -> Result<Self> {
        let inside = |from: f32, to: f32| 0.0 <= from && from < to && to <= 1.0;
        if !inside(left, right) || !inside(top, bottom) {
            return Err(Error::InvalidArgument(format!(
                "region {left},{top},{right},{bottom} is not left < right and top < bottom, \
                 as fractions (0 to 1) of the page"
            )));
        }
        Ok(Self {
            left,
            top,
            right,
            bottom,
        })
    }
}

/// How [`render_pages`] renders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageImageOptions {
    /// Part of each page to render.
    pub region: Region,
    /// Resolution in dots per inch, 10 to 1200.
    pub dpi: f32,
    /// Most pixels of the longer side: the resolution is lowered where it needs to be.
    pub max_size: Option<u32>,
    /// Longest time for each page: some take seconds, broken or hostile ones far longer. A page
    /// that needs more is an [`Error::RenderTimeout`].
    pub timeout: Duration,
}

impl Default for PageImageOptions {
    fn default() -> Self {
        Self {
            region: Region::PAGE,
            dpi: 150.0,
            max_size: None,
            timeout: Duration::from_secs(30),
        }
    }
}

/// A rendered page, or the region of it that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageImage {
    /// 1-based source page number.
    pub page: u32,
    /// Size in pixels.
    pub width: u32,
    pub height: u32,
    /// The image as PNG.
    pub data: Bytes,
    /// What the page has and the renderer could not paint, e.g. `"3 images"`.
    pub missing: Vec<String>,
}

impl PageImage {
    /// MIME type of [`Self::data`].
    pub const MIME_TYPE: &'static str = "image/png";
}

/// Render the `pages` of a PDF as images.
///
/// Blocks while it works (some 10 ms for most pages, seconds for those with hundreds of
/// transparent shapes): call it in `spawn_blocking` from async code.
pub fn render_pages(
    data: &[u8],
    pages: &PageSelection,
    password: Option<&str>,
    options: &PageImageOptions,
) -> Result<Vec<PageImage>> {
    if !(10.0..=1200.0).contains(&options.dpi) {
        let message = format!("dpi {} is not between 10 and 1200", options.dpi);
        return Err(Error::InvalidArgument(message));
    }
    if options.max_size == Some(0) {
        return Err(Error::InvalidArgument("max_size is 0".to_owned()));
    }
    let mut parse_options = ParseOptions::new();
    if let Some(password) = password {
        parse_options = parse_options.with_password(password);
    }
    let parser = PdfParser::from_bytes_with_options(data, parse_options).map_err(map_error)?;
    pages
        .resolve(parser.page_count())?
        .into_iter()
        .map(|page| render_page(&parser, page, options))
        .collect()
}

fn render_page(parser: &PdfParser, page: u32, options: &PageImageOptions) -> Result<PageImage> {
    let size = parser
        .page_size(page, PageRegion::Crop)
        .map_err(map_error)?;
    let region = &options.region;
    let longest = (size.width * (region.right - region.left))
        .max(size.height * (region.bottom - region.top))
        * options.dpi
        / 72.0;
    #[allow(clippy::cast_precision_loss)]
    let shrink = options
        .max_size
        .map_or(1.0, |max_size| (max_size as f32 / longest).min(1.0));
    let raster_options = RasterOptions {
        dpi: options.dpi * shrink,
        region: PageRegion::Crop,
        ..RasterOptions::default()
    };
    let start = Instant::now();
    // Called before each step of the painting
    let mut budget = |_| {
        if start.elapsed() > options.timeout {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let rendered = parser
        .render_page_with(page, &raster_options, &mut budget)
        .map_err(|err| match err {
            unpdf::Error::RasterStopped => Error::RenderTimeout {
                page,
                after: options.timeout,
            },
            other => map_error(other),
        })?;
    let missing = missing(&rendered.gaps);
    let image = crop(rendered, region, options.max_size.unwrap_or(u32::MAX));
    Ok(PageImage {
        page,
        width: image.width,
        height: image.height,
        data: Bytes::from(image.to_png()),
        missing,
    })
}

/// The `region` of a page, at most `max_size` pixels wide and high (rounding can give one more).
fn crop(mut page: RasteredPage, region: &Region, max_size: u32) -> RasteredPage {
    let (x, width) = pixels(region.left, region.right, page.width, max_size);
    let (y, height) = pixels(region.top, region.bottom, page.height, max_size);
    if (width, height) == (page.width, page.height) {
        return page;
    }
    let row_length = page.width as usize * 4;
    page.rgba = page
        .rgba
        .chunks_exact(row_length)
        .skip(y as usize)
        .take(height as usize)
        .flat_map(|row| &row[x as usize * 4..(x + width) as usize * 4])
        .copied()
        .collect();
    (page.width, page.height) = (width, height);
    page
}

/// First pixel and number of pixels between two fractions of `size` pixels.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
fn pixels(from: f32, to: f32, size: u32, max_size: u32) -> (u32, u32) {
    let first = ((from * size as f32).round() as u32).min(size - 1);
    let end = ((to * size as f32).round() as u32).clamp(first + 1, size);
    (first, (end - first).min(max_size))
}

fn map_error(err: unpdf::Error) -> Error {
    match err {
        unpdf::Error::InvalidPassword | unpdf::Error::Encrypted => Error::WrongPassword,
        other => Error::Pdf(other.to_string()),
    }
}

fn missing(gaps: &RasterGaps) -> Vec<String> {
    [
        (gaps.text_runs, "text runs"),
        (gaps.images + gaps.inline_images, "images"),
        (gaps.shadings, "shadings"),
        (gaps.soft_masks, "soft masks"),
        (gaps.undecodable_content_streams, "content streams"),
        (gaps.colors, "colors"),
        (gaps.annotations, "annotations"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, what)| format!("{count} {what}"))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_need_an_area_on_the_page() {
        assert!(Region::new(0.0, 0.5, 1.0, 1.0).is_ok());
        for (left, top, right, bottom) in [
            (0.5, 0.0, 0.5, 1.0),
            (0.0, 0.6, 1.0, 0.5),
            (-0.1, 0.0, 1.0, 1.0),
            (0.0, 0.0, 1.1, 1.0),
            (f32::NAN, 0.0, 1.0, 1.0),
        ] {
            let error = Region::new(left, top, right, bottom).unwrap_err();
            assert!(matches!(error, Error::InvalidArgument(_)), "{error}");
        }
    }

    #[test]
    fn a_region_has_at_least_a_pixel_and_at_most_the_page() {
        assert_eq!(pixels(0.0, 1.0, 100, u32::MAX), (0, 100));
        assert_eq!(pixels(0.25, 0.5, 100, u32::MAX), (25, 25));
        assert_eq!(pixels(0.999, 1.0, 100, u32::MAX), (99, 1));
        assert_eq!(pixels(0.5, 0.5001, 100, u32::MAX), (50, 1));
        assert_eq!(pixels(0.0, 1.0, 101, 100), (0, 100));
    }
}
