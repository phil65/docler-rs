# Conversion corpus

Documents whose converted output is checked in CI (`crates/docler/tests/corpus.rs`). Each
document runs through every converter that handles it; the result must match the files in
`expected/`:

- `<file>.<converter>.md`: the Markdown as `Document::markdown` renders it by default (page
  markers included).
- `<file>.<converter>.json`: unit, metadata, per-page number/label/`needs_ocr`/extra and length,
  and the extracted images (id, page, MIME type, size).

The expected files record what the converters do today, mistakes included: they catch changes,
they don't claim the output is right. A fix shows up as a diff in them.

## After a change in the output

```bash
DOCLER_BLESS=1 cargo test -p docler --all-features --test corpus
git diff tests/corpus/expected
```

Review the diff, then commit it with the change that caused it. Blessing also deletes expected
files that no case produces anymore.

## Adding a document

1. Add the document here (small, and ours to publish: write it, don't download it) or reuse one
   from `tests/fixtures/`.
2. Add it to `CASES` in `crates/docler/tests/corpus.rs` with the converters that should run.
3. Bless, review the new expected files, commit.

The test fails for a corpus document without a case, and for an expected file without one.

## Sources

The binary documents are built from `sources/` with pandoc, LibreOffice and Chrome (`./build.sh`):

| Document | From |
|---|---|
| `report.docx`, `report.doc`, `report.pdf` | `sources/report.md` (headings, nested lists, table, footnote, link, image, code, quote, special characters) |
| `slides.pptx`, `slides.ppt`, `slides.pdf` | `sources/slides.md` (title slide, list, table, image, speaker notes) |
| `long.pdf` | `sources/long.md` (4 pages, text running across page breaks) |
| `columns.pdf` | `sources/columns.fodt` (two columns, running header and page-number footer) |
| `layout.pdf` | `sources/layout.html` (an invoice with blocks side by side; a table with merged headers and empty cells, upright and printed sideways) |
| `letterhead.pdf` | `sources/letterhead.fodt` (2 pages, one logo painted in the header of each) |
| `workbook.xlsx`, `workbook.xls`, `workbook.ods` | `sources/workbook.fods` (merged title, numbers, dates, formulas, percentages, Unicode, hidden sheet) |

`article.html`, `legacy_cp1252.html` (windows-1252), `tabs.tsv`, `bom.csv` (UTF-8 BOM) and
`notes_utf16.txt` (UTF-16 LE with BOM) are written directly. LibreOffice embeds dates and ids,
so a rebuild changes every binary document: rebuild only to add or change one.
