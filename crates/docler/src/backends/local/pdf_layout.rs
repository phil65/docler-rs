use std::borrow::Cow;
use std::collections::HashMap;

use async_trait::async_trait;
use pdf_oxide::PdfDocument;
use pdf_oxide::layout::TextChar;
use secrecy::ExposeSecret as _;

use super::form_fields::{append_fields, filled_fields};
use super::page_layout::{Glyph, layout_text};
use super::pdf_oxide::{map_error, open, page_indices};
use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, strip_mime_params,
};
use crate::error::{Error, Result};
use crate::model::{PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "pdf_layout";
const PDF_MIME: &str = "application/pdf";

/// Local PDF converter that keeps the layout of pages instead of guessing their structure:
/// each page is one code block of plain text, with columns lined up by spaces.
///
/// Meant for tables, invoices and other pages whose meaning is in where things stand:
/// Markdown converters lose empty cells and merged headers there. Columns of prose stay side
/// by side, and drawn things (ticked boxes, lines) are not in it. The filled fields of a PDF
/// form are a list after the code block. A page without text (a scan) is empty.
#[derive(Debug, Clone, Default)]
pub struct PdfLayout;

impl PdfLayout {
    /// Create a new [`PdfLayout`] converter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Converter for PdfLayout {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        vec![Cow::Borrowed(PDF_MIME)]
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        if strip_mime_params(mime_type).eq_ignore_ascii_case(PDF_MIME) {
            Some(Capabilities {
                unit: PageUnit::PdfPage,
                page_selection: Selection::Native,
                numbering: Numbering::Source,
                password: true,
                images: false,
                remote: false,
                price_per_page_usd: None,
            })
        } else {
            None
        }
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let data = src.data.clone();
        let password = req.password.as_ref().map(|s| s.expose_secret().to_owned());
        let requested_pages = req.resolved_pages().map(<[u32]>::to_vec);

        tokio::task::spawn_blocking(move || {
            convert_blocking(&data, password.as_deref(), requested_pages)
        })
        .await
        .map_err(|e| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: format!("pdf_layout task panicked: {e}"),
        })?
    }
}

fn convert_blocking(
    data: &[u8],
    password: Option<&str>,
    requested_pages: Option<Vec<u32>>,
) -> Result<RawDocument> {
    let (doc, page_count) = open(data.to_vec(), password, CONVERTER_NAME)?;
    let mut fields = if has_form(&doc) {
        filled_fields(data, password)?
    } else {
        HashMap::new()
    };
    let pages = page_indices(requested_pages, page_count)?
        .into_iter()
        .map(|(number, index)| {
            let mut markdown = page_markdown(&doc, index)?;
            if let Some(fields) = fields.remove(&number) {
                append_fields(&mut markdown, &fields);
            }
            Ok(RawPage::new(number, markdown))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RawDocument {
        pages,
        page_count: Some(page_count),
        ..RawDocument::default()
    })
}

fn has_form(doc: &PdfDocument) -> bool {
    let catalog = doc.catalog().ok();
    let catalog = catalog.as_ref().and_then(|catalog| catalog.as_dict());
    catalog.is_some_and(|catalog| catalog.contains_key("AcroForm"))
}

fn page_markdown(doc: &PdfDocument, page_index: usize) -> Result<String> {
    let error = |err| map_error(err, CONVERTER_NAME);
    // The part of the page that a viewer shows: without crop marks and the like around it
    let (x0, y0, x1, y1) = doc.get_page_visible_box(page_index).map_err(error)?;
    let on_page = |c: &TextChar| (x0..=x1).contains(&c.origin_x) && (y0..=y1).contains(&c.origin_y);
    let chars = doc.extract_chars(page_index).map_err(error)?;
    let chars: Vec<&TextChar> = chars.iter().filter(|c| on_page(c)).collect();
    let flips = Flips::of(&chars);
    let mut fonts: HashMap<&str, u32> = HashMap::new();
    let glyphs: Vec<Glyph> = chars
        .iter()
        .map(|c| {
            let next = u32::try_from(fonts.len()).unwrap_or(u32::MAX);
            glyph(c, *fonts.entry(&c.font_name).or_insert(next), &flips)
        })
        .collect();
    Ok(code_block(&layout_text(&glyphs)))
}

fn glyph(c: &TextChar, font: u32, flips: &Flips) -> Glyph {
    // pdf_oxide's widths are only the horizontal part: none for vertical text
    let cos = c.rotation_degrees.to_radians().cos().abs();
    let along = |width: f32| (cos > 0.2 && width > 0.0).then_some(width / cos);
    Glyph {
        ch: c.char,
        x: c.origin_x,
        y: c.origin_y,
        width: along(c.advance_width),
        advance: along(c.rendered_advance),
        size: c.font_size,
        font,
        angle: flips.angle(c),
    }
}

/// Whether the page's transformation (CTM) of rotated text mirrors it.
///
/// `pdf_oxide` (0.3.78) composes text matrix and CTM in the wrong order. Where both mirror,
/// as in every PDF of Chrome or cairo (their y axis points down), angles have the wrong sign:
/// text going up is said to go down. Positions are right.
struct Flips {
    by_angle: HashMap<i32, bool>,
    page: bool,
}

impl Flips {
    fn of(chars: &[&TextChar]) -> Self {
        let mut by_angle: HashMap<i32, Vec<&TextChar>> = HashMap::new();
        for c in chars {
            by_angle.entry(angle_key(c)).or_default().push(c);
        }
        let votes: HashMap<i32, i32> = by_angle
            .into_iter()
            .map(|(angle, chars)| {
                let votes = chars.windows(3).filter_map(|c| mirrors(c[0], c[1], c[2]));
                (
                    angle,
                    votes.map(|mirrors| if mirrors { 1 } else { -1 }).sum(),
                )
            })
            .collect();
        Self {
            page: votes.values().sum::<i32>() > 0,
            by_angle: votes
                .into_iter()
                .filter(|&(_, votes)| votes != 0) // E.g. a single line: as the rest of the page
                .map(|(angle, votes)| (angle, votes > 0))
                .collect(),
        }
    }

    fn angle(&self, c: &TextChar) -> f32 {
        let mirrors = self.by_angle.get(&angle_key(c)).unwrap_or(&self.page);
        if *mirrors {
            -c.rotation_degrees
        } else {
            c.rotation_degrees
        }
    }
}

#[allow(clippy::cast_possible_truncation)]
fn angle_key(c: &TextChar) -> i32 {
    c.rotation_degrees.round() as i32
}

/// Whether the CTM of three characters mirrors, if they tell: it maps the distances between
/// their origins in the text matrix to those on the page.
fn mirrors(a: &TextChar, b: &TextChar, c: &TextChar) -> Option<bool> {
    let [a_matrix, b_matrix, c_matrix] = [a.matrix?, b.matrix?, c.matrix?];
    if a_matrix[..4] != b_matrix[..4] || a_matrix[..4] != c_matrix[..4] {
        return None;
    }
    let text = |to: [f32; 6]| (to[4] - a_matrix[4], to[5] - a_matrix[5]);
    let page = |to: &TextChar| (to.origin_x - a.origin_x, to.origin_y - a.origin_y);
    let ((ux, uy), (vx, vy)) = (text(b_matrix), text(c_matrix));
    let ((px, py), (qx, qy)) = (page(b), page(c));
    let cross = ux * vy - uy * vx;
    if cross.abs() < 1.0 {
        return None; // On one line
    }
    let x_axis = ((vy * px - uy * qx) / cross, (vy * py - uy * qy) / cross);
    let y_axis = ((ux * qx - vx * px) / cross, (ux * qy - vx * py) / cross);
    let (x_length, y_length) = (x_axis.0.hypot(x_axis.1), y_axis.0.hypot(y_axis.1));
    let dot = x_axis.0 * y_axis.0 + x_axis.1 * y_axis.1;
    // Else the characters have different CTMs
    let keeps_shapes = x_length > 0.0
        && (x_length / y_length - 1.0).abs() < 0.05
        && dot.abs() < 0.05 * x_length * y_length;
    keeps_shapes.then_some(x_axis.0 * y_axis.1 - x_axis.1 * y_axis.0 < 0.0)
}

/// `text` as a fenced code block, so that Markdown keeps its spaces and line ends.
fn code_block(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let longest_run = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest_run.max(2) + 1);
    format!("{fence}text\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    use lopdf::{Object, Stream, dictionary};

    use super::*;
    use crate::convert;

    #[tokio::test]
    async fn text_outside_of_the_crop_box_is_left_out() {
        let page_with = async |crop_box: Option<[i64; 4]>| {
            let mut pdf = lopdf::Document::with_version("1.5");
            let text = b"BT /F1 12 Tf 72 700 Td (shown) Tj 0 80 Td (crop mark) Tj ET";
            let content = pdf.add_object(Stream::new(dictionary! {}, text.to_vec()));
            let font = dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            };
            let pages = pdf.new_object_id();
            let page = pdf.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages,
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
                "Contents" => content,
            });
            let array = |values: [i64; 4]| values.map(Object::from).to_vec();
            // Pages inherit both boxes
            let mut tree = dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page.into()],
                "Count" => 1,
                "MediaBox" => array([0, 0, 612, 792]),
            };
            if let Some(crop_box) = crop_box {
                tree.set("CropBox", array(crop_box));
            }
            pdf.objects.insert(pages, tree.into());
            let catalog = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
            pdf.trailer.set("Root", catalog);
            let mut data = Vec::new();
            pdf.save_to(&mut data).unwrap();
            let src = Source::from_bytes(data, PDF_MIME);
            let doc = convert(&PdfLayout, src, &Request::default()).await.unwrap();
            doc.pages[0].markdown.clone()
        };
        assert_eq!(page_with(None).await, "```text\ncrop mark\nshown\n```");
        for cropped in [[20, 20, 592, 772], [592, 772, 20, 20]] {
            assert_eq!(page_with(Some(cropped)).await, "```text\nshown\n```");
        }
    }

    #[test]
    fn a_code_block_is_not_closed_by_its_text() {
        assert_eq!(code_block(""), "");
        assert_eq!(code_block("a  b"), "```text\na  b\n```");
        assert_eq!(code_block("x ``` y"), "````text\nx ``` y\n````");
    }
}
