# Pages and images

A converted document has `pages`, `images`, `unit` and `metadata`. The names are the same in Python, Rust and
JSON.

## Pages

| Field | |
|---|---|
| `number` | position in the source, from 1; with `pages="5-7"`, the first page has number 5 |
| `label` | name of the sheet or slide, or the printed page number, if there is one |
| `markdown` | the content |
| `needs_ocr` | whether the page is a scan; only set by `hybrid` |
| `extra` | more from the converter, such as `visibility` for hidden sheets and slides, or `unseen_text` for text of a PDF page that a viewer doesn't show (`unpdf`) |

`unit` says what a page is:

| `unit` | |
|---|---|
| `pdf_page` | a page of a PDF |
| `slide` | a slide |
| `sheet` | a sheet of a spreadsheet |
| `explicit_break` | the text between two manual page breaks of a Word document. Word files don't store where the other pages end. |
| `whole` | the document has no pages (HTML, text, CSV): one page with everything |

## Images

Extracted images have `id`, `page`, `mime_type`, `data`, `description` and (in Python and over HTTP)
`filename`. The Markdown refers to them by file name, `![img-0](img-0.png)`, and an export to a folder writes
these files next to `document.md`.

## Markers in Markdown

When all pages go into one Markdown text, a marker stands before each page:

| `markers` | |
|---|---|
| `docler` (default) | `<!-- docler:page_break {"next_page":2} -->`; slides and sheets have their `name` in it, too |
| `comment` | `<!-- page 2 -->` |
| `none` | nothing |

A document without pages gets no marker. In Rust, a marker can also be a function of your own
(`MarkerStyle::Custom`), and `markdown::parse_marked_markdown` reads text with `docler` markers back into pages.
