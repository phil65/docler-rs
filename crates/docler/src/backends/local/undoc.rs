use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use serde_json::Value;
use undoc::model::Visibility;
use undoc::render::{
    RenderOptions as UndocRenderOptions, SectionMarkerStyle, render_section_to_string,
};
use undoc::{
    Block, Document as UndocDocument, FormatType, Paragraph, Resource, ResourceRole, Section, Table,
};

use crate::converter::{
    Capabilities, Converter, Numbering, Request, Selection, Source, detect_mime_type,
    strip_mime_params,
};
use crate::error::{Error, Result};
use crate::model::{Image, PageUnit, RawDocument, RawPage};

const CONVERTER_NAME: &str = "undoc";

const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const DOC_MIME: &str = "application/msword";
const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const XLS_MIME: &str = "application/vnd.ms-excel";
const PPTX_MIME: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
const PPT_MIME: &str = "application/vnd.ms-powerpoint";

const SUPPORTED_MIMES: [&str; 6] = [
    DOCX_MIME, DOC_MIME, XLSX_MIME, XLS_MIME, PPTX_MIME, PPT_MIME,
];

/// Local pure-Rust Microsoft Office converter backed by [`undoc`].
///
/// Supports `.docx`, `.doc`, `.xlsx`, `.xls`, `.pptx`, and `.ppt`:
/// - Slides (`.pptx`, `.ppt`) and worksheets (`.xlsx`, `.xls`) map 1-to-1 to `undoc::Document::sections`.
/// - Word documents (`.docx`, `.doc`) split at explicit [`Block::PageBreak`] boundaries.
///
/// Hidden sheets and slides are kept, with `extra.visibility` set to `"hidden"` / `"very_hidden"`.
/// Hidden text is left out. Comments are written after the text, cell or slide they are on.
#[derive(Debug, Clone, Default)]
pub struct Undoc;

impl Undoc {
    /// Create a new [`Undoc`] converter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

fn page_unit_for_mime(mime_type: &str) -> Option<PageUnit> {
    let normalized = strip_mime_params(mime_type).to_ascii_lowercase();
    match normalized.as_str() {
        DOCX_MIME | DOC_MIME => Some(PageUnit::ExplicitBreak),
        XLSX_MIME | XLS_MIME => Some(PageUnit::Sheet),
        PPTX_MIME | PPT_MIME => Some(PageUnit::Slide),
        _ => None,
    }
}

#[async_trait]
impl Converter for Undoc {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed(CONVERTER_NAME)
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        SUPPORTED_MIMES.into_iter().map(Cow::Borrowed).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        let unit = page_unit_for_mime(mime_type)?;
        Some(Capabilities {
            unit,
            page_selection: Selection::None,
            numbering: Numbering::Source,
            password: false,
            images: true,
            remote: false,
            price_per_page_usd: None,
        })
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let data = src.data.clone();
        let include_images = req.images;

        tokio::task::spawn_blocking(move || convert_bytes_sync(&data, include_images))
            .await
            .map_err(|e| Error::Backend {
                converter: CONVERTER_NAME.to_owned(),
                message: format!("undoc conversion task panicked: {e}"),
            })?
    }
}

fn convert_bytes_sync(data: &[u8], include_images: bool) -> Result<RawDocument> {
    let doc = undoc::parse_bytes(data).map_err(|e| Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: e.to_string(),
    })?;
    convert_document(doc, include_images)
}

struct PageSection {
    number: u32,
    label: Option<String>,
    /// How a sheet or slide is hidden, `None` if it is shown.
    hidden: Option<&'static str>,
    section: Section,
}

fn convert_document(doc: UndocDocument, include_images: bool) -> Result<RawDocument> {
    let format = doc.format;
    let metadata = doc.metadata;
    let mut resources = doc.resources;

    // Hidden text and pictures are taken out before anything is derived from the content: pages,
    // the page of a note, the page of an image.
    let mut referenced = HashMap::new();
    let mut shown = Vec::with_capacity(doc.sections.len());
    for mut section in doc.sections {
        let visibility = std::mem::take(&mut section.visibility);
        collect_section_image_refs(&section, 0, &mut referenced);
        shown.push((visibility, section.as_rendered(false).into_owned()));
    }

    let mut page_sections = match format {
        FormatType::Pptx | FormatType::Ppt | FormatType::Xlsx | FormatType::Xls => {
            sections_as_pages(shown)?
        }
        FormatType::Docx | FormatType::Doc => {
            split_word_sections(shown.into_iter().map(|(_, section)| section).collect())?
        }
    };

    // Map each undoc resource ID to the 1-based page numbers where it is referenced.
    let mut resource_pages: HashMap<String, Vec<u32>> = HashMap::new();
    for ps in &page_sections {
        collect_section_image_refs(&ps.section, ps.number, &mut resource_pages);
    }
    // A picture that only hidden content shows is hidden with it.
    resources.retain(|id, _| !referenced.contains_key(id) || resource_pages.contains_key(id));

    let mut images = Vec::new();
    let mut resource_map: HashMap<String, String> = HashMap::new();

    if include_images {
        for (res_id, resource) in resources {
            let is_referenced = resource_pages.contains_key(&res_id);
            let should_extract =
                (resource.is_image() && resource.role == ResourceRole::Primary) || is_referenced;
            if !should_extract {
                continue;
            }

            let id = format!("img-{}", images.len());
            let mime_type = resolve_resource_mime(&resource);
            // Set `page` only when every reference to this resource lives on the same page;
            // a resource shared across multiple slides/pages must remain page-agnostic so
            // page-selection filtering never drops an image still referenced by a kept page.
            let page = resource_pages.get(&res_id).and_then(|pages| {
                let first = *pages.first()?;
                pages.iter().all(|&p| p == first).then_some(first)
            });
            let description = non_empty(resource.alt_text);

            let img = Image {
                id,
                page,
                mime_type,
                data: Bytes::from(resource.data),
                description,
            };
            resource_map.insert(res_id, img.filename());
            images.push(img);
        }
    }

    let render_opts = UndocRenderOptions::default()
        .with_images(include_images)
        .with_section_markers(SectionMarkerStyle::None);

    let mut pages = Vec::with_capacity(page_sections.len());
    for ps in &mut page_sections {
        if include_images {
            // Never leave dangling internal image refs if the document references a missing
            // resource ID that was absent from `doc.resources`.
            strip_unresolved_images(&mut ps.section, &resource_map);
        }

        // Each page stands alone: `follows = false` leaves out the `---` before a slide or sheet.
        let markdown =
            render_section_to_string(&ps.section, 0, false, format, &render_opts, &resource_map)
                .trim()
                .to_owned();

        let mut page = RawPage::new(ps.number, markdown);
        page.label = ps.label.take();
        if let Some(hidden) = ps.hidden {
            page.extra
                .insert("visibility".to_owned(), Value::from(hidden));
        }
        pages.push(page);
    }

    let page_count = u32::try_from(pages.len()).ok();
    Ok(RawDocument {
        pages,
        images,
        title: non_empty(metadata.title),
        author: non_empty(metadata.author),
        created: parse_rfc3339(metadata.created.as_deref()),
        modified: parse_rfc3339(metadata.modified.as_deref()),
        page_count,
        ..RawDocument::default()
    })
}

fn sections_as_pages(sections: Vec<(Visibility, Section)>) -> Result<Vec<PageSection>> {
    let mut out = Vec::with_capacity(sections.len());
    for (idx, (visibility, section)) in sections.into_iter().enumerate() {
        let number = u32::try_from(idx + 1).map_err(|_| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: "section count overflow".to_owned(),
        })?;
        let label = non_empty(section.name.clone());
        // undoc renders nothing for a hidden sheet or slide. Its page is kept and marked, as
        // `Calamine` does; hidden text on it is left out like anywhere else.
        let hidden = match visibility {
            Visibility::Visible => None,
            Visibility::Hidden => Some("hidden"),
            Visibility::VeryHidden => Some("very_hidden"),
        };
        out.push(PageSection {
            number,
            label,
            hidden,
            section,
        });
    }
    Ok(out)
}

fn flush_word_page(out: &mut Vec<PageSection>, current_blocks: &mut Vec<Block>) -> Result<()> {
    let number = u32::try_from(out.len() + 1).map_err(|_| Error::Backend {
        converter: CONVERTER_NAME.to_owned(),
        message: "page count overflow".to_owned(),
    })?;
    out.push(PageSection {
        number,
        label: None,
        hidden: None,
        section: Section {
            content: std::mem::take(current_blocks),
            ..Section::new(0)
        },
    });
    Ok(())
}

fn split_word_sections(sections: Vec<Section>) -> Result<Vec<PageSection>> {
    let had_sections = !sections.is_empty();
    let mut out = Vec::new();
    let mut current_blocks: Vec<Block> = Vec::new();
    let mut current_notes: Vec<Paragraph> = Vec::new();

    for (sec_idx, section) in sections.into_iter().enumerate() {
        if sec_idx > 0 && !current_blocks.is_empty() {
            flush_word_page(&mut out, &mut current_blocks)?;
        }

        for block in section.content {
            match block {
                Block::PageBreak => {
                    flush_word_page(&mut out, &mut current_blocks)?;
                }
                Block::Paragraph(mut para) if para.runs.iter().any(|r| r.page_break) => {
                    let runs = std::mem::take(&mut para.runs);
                    let mut images = Some(std::mem::take(&mut para.images));
                    let mut chunk_runs = Vec::new();
                    for mut run in runs {
                        let breaks = std::mem::take(&mut run.page_break);
                        // A reference to a footnote has no text
                        if !run.text.is_empty() || run.note.is_some() {
                            chunk_runs.push(run);
                        }
                        if breaks {
                            if !chunk_runs.is_empty()
                                || images.as_ref().is_some_and(|i| !i.is_empty())
                            {
                                let mut part = para.clone();
                                part.runs = std::mem::take(&mut chunk_runs);
                                part.images = images.take().unwrap_or_default();
                                current_blocks.push(Block::Paragraph(part));
                            }
                            flush_word_page(&mut out, &mut current_blocks)?;
                        }
                    }
                    if !chunk_runs.is_empty() || images.as_ref().is_some_and(|i| !i.is_empty()) {
                        para.runs = chunk_runs;
                        para.images = images.take().unwrap_or_default();
                        current_blocks.push(Block::Paragraph(para));
                    }
                }
                other => {
                    current_blocks.push(other);
                }
            }
        }

        if let Some(notes) = section.notes {
            current_notes.extend(notes);
        }
    }

    if had_sections || !out.is_empty() || !current_blocks.is_empty() || !current_notes.is_empty() {
        let number = u32::try_from(out.len() + 1).map_err(|_| Error::Backend {
            converter: CONVERTER_NAME.to_owned(),
            message: "page count overflow".to_owned(),
        })?;
        out.push(PageSection {
            number,
            label: None,
            hidden: None,
            section: Section {
                content: current_blocks,
                notes: (!current_notes.is_empty()).then_some(current_notes),
                ..Section::new(0)
            },
        });
    }

    place_footnotes(&mut out);
    Ok(out)
}

/// Word prints a footnote at the bottom of the page that refers to it, while undoc collects all
/// notes at the end of their section. Move each footnote, and each comment (labels `c1`, `c2`, …),
/// to the first page whose text refers to it. Endnotes (labels `e1`, `e2`, …) belong at the end and
/// stay put, as do notes nothing refers to.
fn place_footnotes(pages: &mut [PageSection]) {
    let mut footnotes: Vec<(usize, Block)> = Vec::new();
    for (idx, page) in pages.iter_mut().enumerate() {
        let content = std::mem::take(&mut page.section.content);
        for block in content {
            match &block {
                Block::Note { label, .. } if !label.starts_with('e') => {
                    footnotes.push((idx, block))
                }
                _ => page.section.content.push(block),
            }
        }
    }
    for (origin, note) in footnotes {
        let Block::Note { label, .. } = &note else {
            continue;
        };
        let target = pages
            .iter()
            .position(|p| {
                p.section
                    .content
                    .iter()
                    .any(|b| block_refers_to_note(b, label))
            })
            .unwrap_or(origin);
        pages[target].section.content.push(note);
    }
}

fn block_refers_to_note(block: &Block, label: &str) -> bool {
    match block {
        Block::Paragraph(para) => paragraph_refers_to_note(para, label),
        Block::Table(table) => table_refers_to_note(table, label),
        Block::Note { .. } | Block::Image { .. } | Block::PageBreak | Block::SectionBreak => false,
    }
}

fn paragraph_refers_to_note(para: &Paragraph, label: &str) -> bool {
    para.runs
        .iter()
        .any(|run| run.note.as_deref() == Some(label))
}

fn table_refers_to_note(table: &Table, label: &str) -> bool {
    table.rows.iter().flat_map(|row| &row.cells).any(|cell| {
        cell.content
            .iter()
            .any(|p| paragraph_refers_to_note(p, label))
            || cell
                .nested_tables
                .iter()
                .any(|t| table_refers_to_note(t, label))
    })
}

fn collect_section_image_refs(
    section: &Section,
    page_number: u32,
    out: &mut HashMap<String, Vec<u32>>,
) {
    for block in &section.content {
        match block {
            Block::Image { resource_id, .. } => {
                out.entry(resource_id.clone())
                    .or_default()
                    .push(page_number);
            }
            Block::Paragraph(para) => collect_paragraph_image_refs(para, page_number, out),
            Block::Table(table) => collect_table_image_refs(table, page_number, out),
            Block::Note { content, .. } => {
                for para in content {
                    collect_paragraph_image_refs(para, page_number, out);
                }
            }
            Block::PageBreak | Block::SectionBreak => {}
        }
    }
    if let Some(notes) = &section.notes {
        for para in notes {
            collect_paragraph_image_refs(para, page_number, out);
        }
    }
}

fn collect_paragraph_image_refs(
    para: &Paragraph,
    page_number: u32,
    out: &mut HashMap<String, Vec<u32>>,
) {
    for img in &para.images {
        out.entry(img.resource_id.clone())
            .or_default()
            .push(page_number);
    }
}

fn collect_table_image_refs(table: &Table, page_number: u32, out: &mut HashMap<String, Vec<u32>>) {
    for row in &table.rows {
        for cell in &row.cells {
            for para in &cell.content {
                collect_paragraph_image_refs(para, page_number, out);
            }
            for nested in &cell.nested_tables {
                collect_table_image_refs(nested, page_number, out);
            }
        }
    }
}

fn strip_unresolved_images(section: &mut Section, resource_map: &HashMap<String, String>) {
    section.content.retain_mut(|block| match block {
        Block::Image { resource_id, .. } => resource_map.contains_key(resource_id),
        Block::Paragraph(para) => {
            para.images
                .retain(|img| resource_map.contains_key(&img.resource_id));
            true
        }
        Block::Table(table) => {
            strip_table_unresolved_images(table, resource_map);
            true
        }
        Block::Note { content, .. } => {
            for para in content {
                para.images
                    .retain(|img| resource_map.contains_key(&img.resource_id));
            }
            true
        }
        Block::PageBreak | Block::SectionBreak => true,
    });
    if let Some(notes) = &mut section.notes {
        for para in notes {
            para.images
                .retain(|img| resource_map.contains_key(&img.resource_id));
        }
    }
}

fn strip_table_unresolved_images(table: &mut Table, resource_map: &HashMap<String, String>) {
    for row in &mut table.rows {
        for cell in &mut row.cells {
            for para in &mut cell.content {
                para.images
                    .retain(|img| resource_map.contains_key(&img.resource_id));
            }
            for nested in &mut cell.nested_tables {
                strip_table_unresolved_images(nested, resource_map);
            }
        }
    }
}

fn resolve_resource_mime(resource: &Resource) -> String {
    if let Some(mime) = resource.mime_type.as_deref() {
        let normalized = strip_mime_params(mime).to_ascii_lowercase();
        if !normalized.is_empty() {
            return normalized;
        }
    }
    if let Some(filename) = resource.filename.as_deref()
        && let Some(mime) = Resource::mime_from_filename(filename)
    {
        return mime.to_ascii_lowercase();
    }
    detect_mime_type(&resource.data, resource.filename.as_deref().map(Path::new))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

fn parse_rfc3339(value: Option<&str>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value?)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::extract_internal_image_targets;
    use undoc::model::InlineImage;

    #[test]
    fn capabilities_cover_all_office_mime_types() {
        let conv = Undoc::new();
        assert_eq!(conv.name(), "undoc");
        assert_eq!(conv.mime_types().len(), 6);

        let expected = [
            (DOCX_MIME, PageUnit::ExplicitBreak),
            (DOC_MIME, PageUnit::ExplicitBreak),
            (XLSX_MIME, PageUnit::Sheet),
            (XLS_MIME, PageUnit::Sheet),
            (PPTX_MIME, PageUnit::Slide),
            (PPT_MIME, PageUnit::Slide),
        ];

        for (mime, unit) in expected {
            let caps = conv.capabilities(mime).expect("supported MIME type");
            assert_eq!(caps.unit, unit);
            assert_eq!(caps.page_selection, Selection::None);
            assert_eq!(caps.numbering, Numbering::Source);
            assert!(!caps.password);
            assert!(caps.images);
            assert!(!caps.remote);
            assert_eq!(caps.price_per_page_usd, None);
        }

        assert!(conv.capabilities("application/pdf").is_none());
    }

    #[test]
    fn docx_footnotes_move_to_the_page_that_refers_to_them() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Docx;

        let mut first = Paragraph::with_text("Page one text");
        first.add_run(undoc::TextRun::note_reference("1"));
        let mut second = Paragraph::with_text("Page two text");
        second.add_run(undoc::TextRun::note_reference("2"));
        second.add_run(undoc::TextRun::note_reference("e1"));

        let mut sec = Section::new(0);
        sec.add_paragraph(first);
        sec.add_block(Block::PageBreak);
        sec.add_paragraph(second);
        sec.add_block(Block::PageBreak);
        sec.add_paragraph(Paragraph::with_text("Page three text"));
        // undoc collects the notes at the end of the section
        for (label, text) in [
            ("1", "First footnote"),
            ("2", "Second footnote"),
            ("e1", "An endnote"),
        ] {
            sec.add_block(Block::Note {
                label: label.to_owned(),
                content: vec![Paragraph::with_text(text)],
                comment: None,
            });
        }
        doc.add_section(sec);

        let raw = convert_document(doc, true).unwrap();
        assert_eq!(raw.pages.len(), 3);
        assert!(
            raw.pages[0].markdown.contains("First footnote"),
            "{:?}",
            raw.pages[0].markdown
        );
        assert!(
            raw.pages[1].markdown.contains("Second footnote"),
            "{:?}",
            raw.pages[1].markdown
        );
        assert!(
            !raw.pages[2].markdown.contains("footnote"),
            "{:?}",
            raw.pages[2].markdown
        );
        // Endnotes stay at the end of the document.
        assert!(
            raw.pages[2].markdown.contains("An endnote"),
            "{:?}",
            raw.pages[2].markdown
        );
        assert!(!raw.pages[1].markdown.contains("An endnote"));
    }

    #[test]
    fn hidden_sheets_are_kept_and_marked_without_hidden_text() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Pptx;
        for (idx, visibility) in [
            Visibility::Visible,
            Visibility::Hidden,
            Visibility::VeryHidden,
        ]
        .into_iter()
        .enumerate()
        {
            let mut para = Paragraph::with_text("Shown text");
            let mut run = undoc::TextRun::plain("secret");
            run.style.hidden = true;
            para.add_run(run);
            let mut sec = Section::with_name(idx, format!("Slide {idx}"));
            sec.visibility = visibility;
            sec.add_paragraph(para);
            doc.add_section(sec);
        }

        let raw = convert_document(doc, true).unwrap();
        let marks: Vec<_> = raw
            .pages
            .iter()
            .map(|page| page.extra.get("visibility").and_then(Value::as_str))
            .collect();
        assert_eq!(marks, [None, Some("hidden"), Some("very_hidden")]);
        for page in &raw.pages {
            assert!(page.markdown.contains("Shown text"), "{page:?}");
            assert!(!page.markdown.contains("secret"), "{page:?}");
        }
    }

    /// A run marked hidden in Word.
    fn hidden_run(mut run: undoc::TextRun) -> undoc::TextRun {
        run.style.hidden = true;
        run
    }

    fn note(label: &str, text: &str) -> Block {
        Block::Note {
            label: label.to_owned(),
            content: vec![Paragraph::with_text(text)],
            comment: None,
        }
    }

    #[test]
    fn docx_hidden_text_decides_neither_pages_nor_the_place_of_notes() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Docx;
        let mut first = Paragraph::with_text("Page one text");
        first.add_run(hidden_run(undoc::TextRun::note_reference("1")));
        first.add_run(hidden_run(undoc::TextRun::note_reference("e1")));
        let mut hidden_break = undoc::TextRun::plain("secret");
        hidden_break.page_break = true;
        first.add_run(hidden_run(hidden_break));
        let mut second = Paragraph::with_text("Page two text");
        second.add_run(undoc::TextRun::note_reference("1"));
        let mut sec = Section::new(0);
        sec.add_paragraph(first);
        sec.add_block(Block::PageBreak);
        sec.add_paragraph(second);
        sec.add_block(note("1", "Shared footnote"));
        sec.add_block(note("e1", "Hidden endnote"));
        doc.add_section(sec);

        let raw = convert_document(doc, true).unwrap();
        let pages: Vec<&str> = raw.pages.iter().map(|p| p.markdown.as_str()).collect();
        assert_eq!(
            pages,
            [
                "Page one text",
                "Page two text[^1]\n\n[^1]: Shared footnote",
            ]
        );
    }

    #[test]
    fn hidden_pictures_are_left_out_and_do_not_count_as_references() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Pptx;
        for id in ["both", "hidden"] {
            doc.resources.insert(
                id.to_owned(),
                Resource::new(undoc::ResourceType::Image, vec![0x89, b'P', b'N', b'G']),
            );
        }
        for (idx, pictures) in [
            vec![("both", false)],
            vec![("both", true), ("hidden", true)],
        ]
        .into_iter()
        .enumerate()
        {
            let mut para = Paragraph::with_text("Slide text");
            for (id, hidden) in pictures {
                para.images.push(undoc::model::InlineImage {
                    hidden,
                    resource_id: id.to_owned(),
                    alt_text: None,
                    width: None,
                    height: None,
                });
            }
            let mut sec = Section::new(idx);
            sec.add_paragraph(para);
            doc.add_section(sec);
        }

        let raw = convert_document(doc, true).unwrap();
        let pages: Vec<_> = raw.images.iter().map(|image| image.page).collect();
        assert_eq!(pages, [Some(1)]);
        assert!(!raw.pages[1].markdown.contains("!["), "{:?}", raw.pages[1]);
    }

    #[test]
    fn docx_comments_move_to_the_page_that_refers_to_them() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Docx;
        let mut first = Paragraph::with_text("Due Friday");
        first.add_run(undoc::TextRun::note_reference("c1"));
        let mut sec = Section::new(0);
        sec.add_paragraph(first);
        sec.add_block(Block::PageBreak);
        sec.add_paragraph(Paragraph::with_text("Page two text"));
        sec.add_block(Block::Note {
            label: "c1".to_owned(),
            content: vec![Paragraph::with_text("Which Friday?")],
            comment: Some(undoc::model::Comment::default()),
        });
        doc.add_section(sec);

        let raw = convert_document(doc, true).unwrap();
        assert!(raw.pages[0].markdown.contains("Which Friday?"));
        assert!(!raw.pages[1].markdown.contains("Which Friday?"));
    }

    #[test]
    fn docx_footnote_references_stay_in_paragraphs_with_page_breaks() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Docx;
        // Word puts the page break of Ctrl+Enter into the paragraph, after the reference
        let mut first = Paragraph::with_text("Page one text");
        let mut reference = undoc::TextRun::note_reference("1");
        reference.page_break = true;
        first.add_run(reference);
        first.add_run(undoc::TextRun::plain("Page two text"));
        first.add_run(undoc::TextRun::note_reference("2"));
        let mut sec = Section::new(0);
        sec.add_paragraph(first);
        for (label, text) in [("1", "First footnote"), ("2", "Second footnote")] {
            sec.add_block(Block::Note {
                label: label.to_owned(),
                content: vec![Paragraph::with_text(text)],
                comment: None,
            });
        }
        doc.add_section(sec);

        let raw = convert_document(doc, true).unwrap();
        let pages: Vec<&str> = raw.pages.iter().map(|p| p.markdown.as_str()).collect();
        assert_eq!(
            pages,
            [
                "Page one text[^1]\n\n[^1]: First footnote",
                "Page two text[^2]\n\n[^2]: Second footnote",
            ]
        );
    }

    #[test]
    fn docx_splits_at_explicit_page_breaks() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Docx;
        doc.metadata.title = Some("Spec".to_owned());
        doc.metadata.author = Some("Alice".to_owned());

        let mut sec = Section::new(0);
        sec.add_paragraph(Paragraph::with_text("Page one"));
        sec.add_block(Block::PageBreak);
        sec.add_paragraph(Paragraph::with_text("Page two"));
        sec.add_block(Block::PageBreak);
        sec.add_paragraph(Paragraph::with_text("Page three"));
        doc.add_section(sec);

        let raw = convert_document(doc, true).unwrap();
        assert_eq!(raw.page_count, Some(3));
        assert_eq!(raw.title.as_deref(), Some("Spec"));
        assert_eq!(raw.author.as_deref(), Some("Alice"));
        assert_eq!(raw.pages.len(), 3);
        assert_eq!(raw.pages[0].number, 1);
        assert_eq!(raw.pages[0].markdown, "Page one");
        assert_eq!(raw.pages[1].number, 2);
        assert_eq!(raw.pages[1].markdown, "Page two");
        assert_eq!(raw.pages[2].number, 3);
        assert_eq!(raw.pages[2].markdown, "Page three");
    }

    #[test]
    fn slides_preserve_section_labels_and_rewrite_image_refs() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Pptx;
        doc.add_resource(
            "rId1",
            Resource::image(vec![0x89, b'P', b'N', b'G'], Some("chart.png".to_owned())),
        );
        doc.add_resource(
            "rId2",
            Resource::image(vec![0xFF, 0xD8, 0xFF], Some("logo.jpg".to_owned())),
        );

        let mut s1 = Section::with_name(0, "Intro");
        s1.add_block(Block::Image {
            resource_id: "rId1".to_owned(),
            alt_text: Some("Chart".to_owned()),
            width: None,
            height: None,
        });
        let mut p1 = Paragraph::with_text("Welcome");
        p1.images.push(InlineImage {
            hidden: false,
            resource_id: "rId2".to_owned(),
            alt_text: Some("Logo".to_owned()),
            width: None,
            height: None,
        });
        s1.add_paragraph(p1);
        doc.add_section(s1);

        let mut s2 = Section::with_name(1, "Summary");
        let mut p2 = Paragraph::with_text("Done");
        p2.images.push(InlineImage {
            hidden: false,
            resource_id: "rId2".to_owned(),
            alt_text: Some("Logo".to_owned()),
            width: None,
            height: None,
        });
        // Missing resource ID must be stripped rather than leaving a dangling reference
        p2.images.push(InlineImage {
            hidden: false,
            resource_id: "rIdMissing".to_owned(),
            alt_text: Some("Broken".to_owned()),
            width: None,
            height: None,
        });
        s2.add_paragraph(p2);
        doc.add_section(s2);

        let raw = convert_document(doc, true).unwrap();
        assert_eq!(raw.page_count, Some(2));
        assert_eq!(raw.pages.len(), 2);
        assert_eq!(raw.pages[0].number, 1);
        assert_eq!(raw.pages[0].label.as_deref(), Some("Intro"));
        assert_eq!(raw.pages[1].number, 2);
        assert_eq!(raw.pages[1].label.as_deref(), Some("Summary"));
        assert!(!raw.pages[1].markdown.starts_with("---"));

        assert_eq!(raw.images.len(), 2);
        assert_eq!(raw.images[0].id, "img-0");
        assert_eq!(raw.images[0].filename(), "img-0.png");
        assert_eq!(raw.images[0].page, Some(1));
        assert_eq!(raw.images[1].id, "img-1");
        assert_eq!(raw.images[1].filename(), "img-1.jpg");
        // Shared across slides 1 and 2 -> page-agnostic
        assert_eq!(raw.images[1].page, None);

        assert_eq!(
            extract_internal_image_targets(&raw.pages[0].markdown),
            vec!["img-0.png", "img-1.jpg"]
        );
        assert_eq!(
            extract_internal_image_targets(&raw.pages[1].markdown),
            vec!["img-1.jpg"]
        );
    }

    #[test]
    fn images_disabled_omits_images_and_markdown_refs() {
        let mut doc = UndocDocument::new();
        doc.format = FormatType::Docx;
        doc.add_resource(
            "rId1",
            Resource::image(vec![1, 2, 3], Some("pic.png".to_owned())),
        );
        let mut sec = Section::new(0);
        sec.add_paragraph(Paragraph::with_text("Body"));
        sec.add_block(Block::Image {
            resource_id: "rId1".to_owned(),
            alt_text: Some("Pic".to_owned()),
            width: None,
            height: None,
        });
        doc.add_section(sec);

        let raw = convert_document(doc, false).unwrap();
        assert!(raw.images.is_empty());
        assert!(extract_internal_image_targets(&raw.pages[0].markdown).is_empty());
        assert_eq!(raw.pages[0].markdown, "Body");
    }
}
