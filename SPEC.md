# `docler-rs` — Technical Specification

> **Status:** Draft v0.2 (2026-12-02)
> **What it is:** a Rust collection of local and remote document converters that turn documents
> into Markdown **with real page / slide / sheet boundaries**, behind one shared async API.
> **What it is not:** a port of Python `docler`. Ideas and the page-break marker format are
> borrowed where useful; the API is designed fresh.
> **Non-goals for v0.1:** chunkers, LLM annotators, local ML/ONNX backends, HTTP/MCP server.

---

## 1. Goals

1. **Pages are data, not string markers.** A converter returns `Vec<Page>`, each with its real
   1-based number in the source document. Markers are only an output format.
2. **One contract for every backend.** Page selection, passwords, image handling and page
   numbering behave the same whichever converter runs. The core enforces it, the converters don't
   reimplement it.
3. **Honest boundaries.** Each converter declares what its boundaries mean (PDF pages, slides,
   sheets, explicit breaks, or none). Nothing pretends a flat string has pages.
4. **No native deployment friction.** Pure-Rust local parsers; thin `reqwest` clients for remote
   services (no vendor SDKs).
5. **Embeddable.** Usable as a library (e.g. from `agentpool-rs`, which already uses tokio +
   reqwest 0.13) and through a small `docler-rs` CLI.

---

## 2. Toolchain

- Rust edition 2024, MSRV pinned (start at 1.95, like `agentpool-rs`).
- Builds through `mbx` (`mbx …`) for the shared target cache; don't mix plain `cargo` and
  `mbx` in one checkout.
- CI: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, plus a feature-matrix job (each backend feature alone).

---

## 3. Crate Layout

Two crates are enough; features already keep the core light.

```text
docler-rs/
├── Cargo.toml              # workspace
├── crates/
│   ├── docler/             # library: model, trait, core pipeline, all backends behind features
│   └── docler-cli/         # `docler-rs` binary
└── tests/fixtures/         # PDFs, Office files, recorded HTTP responses
```

Inside `docler`: `model`, `converter` (trait + capabilities), `pipeline` (selection, slicing,
renumbering, validation), `pdf` (lopdf helpers), `markdown` (marker render/parse),
`backends/{local,remote}/…`, `route` (MIME router), `hybrid`, `config`.

### Features

| Feature | Backend | Kind | Crate (verified 2026-12-02) |
|---|---|---|---|
| `unpdf` | `Unpdf` | local PDF | `unpdf 0.65` (MIT) — `default-features = false` (defaults pull `ai`/`refine`) |
| `pdf-oxide` | `PdfOxide`, `PdfLayout` | local PDF | `pdf_oxide 0.3.82` (MIT/Apache-2.0) — ~141 crates in its tree, the heaviest local backend |
| `pdf-inspector` | `OcrClassifier` (not a converter) | per-page "needs OCR" classifier for `HybridPdf` and `docler-rs info` | `pdf-inspector 1.27` (MIT) — default features are empty; never enable `ocr` (pulls ort/pdfium) |
| `undoc` | `Undoc` | local Office: docx/xlsx/pptx/doc/xls/ppt | `undoc 0.38` (MIT) — `default-features = false` + the format features |
| `html` | `Html` | local HTML / XHTML | `mkconvert 4.1` (MIT) with only `html` (`htmd`, `mdream`) + `encoding_rs 0.8` |
| `text` | `Text` | local plain text / Markdown (passthrough) | `encoding_rs 0.8` |
| `calamine` | `Calamine` | local spreadsheets: ods/xlsx/xlsm/xlsb/xls | `calamine 0.41` (MIT) — features `dates`, `picture`; +7 crates over the defaults (shares zip/XML with `undoc`) |
| `csv` | `Csv` | local CSV / TSV | `csv 1` (MIT/Unlicense) + `encoding_rs` — +3 crates |
| `docling` | `Docling` | local, with models: PDF, images, odt/rtf/epub/eml/msg. Not in `local` / `all` | `docling 2.117` (MIT) with only `pdf` — ONNX Runtime linked in, +65 MB; `docling-dynamic` (the Python wheels) loads it from `ORT_DYLIB_PATH`, +36 MB. Models: `docler-rs models download`, a fixed snapshot of docling.rs' release |
| `datalab` | `DataLab` | remote | `reqwest` |
| `upstage` | `Upstage` | remote | `reqwest` |
| `docling-serve` | `DoclingServe` | remote (self-hosted `docling-serve` v1) | `reqwest` |
| `mistral` | `Mistral` | remote | `reqwest` |
| `azure` | `AzureDocIntelligence` | remote | `reqwest` |
| `llamaparse` | `LlamaParse` | remote | `reqwest` |
| `hybrid` | `HybridPdf` | classifier + local text converter + remote OCR converter | — |
| `render` | `render_pages` (not a converter) | PDF pages as images | `unpdf 0.65` with `raster`, `standard-fonts` — +21 crates |
| `config` | serde config + JSON schema | — | `serde`, `schemars` |
| `local` / `remote` / `all` | bundles | — | — |

Default features: `unpdf`, `undoc`, `html`, `text`, `calamine`, `csv`, `config` (`local` = those
plus `pdf-oxide` and `pdf-inspector`).

---

## 4. Data Model

```rust
pub struct Document {
    pub pages: Vec<Page>,              // ascending by `number`, unique
    pub images: Vec<Image>,
    pub unit: PageUnit,                // what a `Page` means for this document
    pub metadata: DocumentMetadata,
}

pub enum PageUnit {
    PdfPage,         // physical PDF page
    Slide,           // pptx/ppt slide
    Sheet,           // xlsx/xls worksheet
    ExplicitBreak,   // docx/doc: split at manual page breaks; number = break count + 1, not layout pages
    Whole,           // no boundaries known: exactly one page, number 1
}

pub struct Page {
    pub number: u32,                  // 1-based position in the SOURCE document (not in a slice)
    pub label: Option<String>,        // sheet/slide name, printed page label if known
    pub markdown: String,             // page content; image refs as `![{id}]({id}.{ext})`
    pub needs_ocr: Option<bool>,      // set when the OCR classifier ran (HybridPdf)
    pub extra: serde_json::Map<String, Value>,
}

pub struct Image {
    pub id: String,                   // unique in the document: "img-{n}"
    pub page: Option<u32>,            // page the image belongs to
    pub mime_type: String,
    pub data: bytes::Bytes,           // serialized as base64 in JSON
    pub description: Option<String>,
}

pub struct DocumentMetadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub created: Option<DateTime<Utc>>,
    pub modified: Option<DateTime<Utc>>,
    pub source: Option<String>,       // path or URL the input came from
    pub mime_type: Option<String>,
    pub page_count: Option<u32>,      // total pages in the source, if known (also when a selection was converted)
    pub converter: String,            // backend that produced it (for hybrid: "hybrid(unpdf+mistral)")
    pub extra: serde_json::Map<String, Value>,
}
```

Helpers: `Document::markdown(&RenderOptions) -> String`, `page(n)`, `export_dir(path, &ExportOptions)`
(writes `document.md` + image files), `Document::from_marked_markdown(&str)` (parse markers back).

### 4.1 Markdown rendering

`RenderOptions { markers: MarkerStyle, separator: "\n\n" }` with

- `MarkerStyle::Docler` (default) — before **every** page, including page 1:
  `<!-- docler:page_break {"next_page":N} -->`; slides/sheets add `"name"`. JSON is compact with
  sorted keys and `ensure_ascii`-style `\uXXXX` escaping, so output equals Python
  `docler.markdown.create_page_break` byte-for-byte and Python chunkers can read it.
- `MarkerStyle::None`, `MarkerStyle::Comment` (`<!-- page N -->`), `MarkerStyle::Custom(fn)`.
- A `PageUnit::Whole` document has no boundaries: `Docler` and `Comment` render no marker for
  it (its markdown is the page's), and parsing marker-free markdown gives a `Whole` document
  back. `Custom` is always called.

Image references are always `![{id}]({id}.{ext})`; `ExportOptions` can switch to inline data URIs.

---

## 5. Converter API

```rust
pub struct Source {
    pub data: bytes::Bytes,
    pub mime_type: String,            // detected by `Source::from_path` (magic bytes, then extension)
    pub name: Option<String>,
}

#[derive(Default)]
pub struct Request {
    pub pages: Option<PageSelection>, // 1-based, e.g. "1-5,7,10-" (open end = to the last page)
    pub password: Option<SecretString>,
    pub languages: Vec<String>,       // hint for OCR backends; ignored by others
    pub images: bool,                 // default true
}

/// What a converter can do for one MIME type. Owned, so composite converters (`Router`,
/// `HybridPdf`) can compute it at runtime from their parts.
#[derive(Clone)]
pub struct Capabilities {
    pub unit: PageUnit,
    pub page_selection: Selection,    // how `Request::pages` reaches the backend, see 5.1
    pub numbering: Numbering,         // what `RawPage::number` means, see 5.1
    pub password: bool,               // false → pipeline decrypts with lopdf first
    pub images: bool,
    pub remote: bool,                 // sends data off the machine
    pub price_per_page_usd: Option<f64>,
}

pub enum Selection { Native, None }   // None → pipeline slices the PDF (or filters pages afterwards)
pub enum Numbering {
    Source,                           // backend reports real page numbers of the input it got
    Sequential,                       // backend numbers the pages it returns 1..=k
}

#[async_trait]
pub trait Converter: Send + Sync {
    fn name(&self) -> Cow<'_, str>;
    /// MIME types for listings (`docler-rs converters`, `convert_dir` filtering).
    fn mime_types(&self) -> Vec<Cow<'_, str>>;
    /// `None` = this MIME type is not supported. `Router` answers with the matching route's
    /// capabilities, `HybridPdf` combines its parts (remote/price from the OCR converter).
    fn capabilities(&self, mime_type: &str) -> Option<Capabilities>;
    /// Backends implement this; callers use `docler::convert`. `req.pages` is already resolved
    /// against the page count (5.1 step 3) and is `None` when the pipeline sliced the input.
    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument>;
}
```

Callers use the pipeline, not `convert_raw` directly:

```rust
let doc = docler::convert(&converter, Source::from_path("a.pdf")?, &Request::pages("3-5")?).await?;
```

### 5.1 Pipeline contract (in `pipeline`, tested once for all backends)

1. `capabilities(mime)`; `Error::Unsupported` if `None`.
2. PDF + `password` + `!caps.password` → decrypt with lopdf.
3. **Resolve the selection.** For PDFs the pipeline reads the page count (lopdf) first. Open ends
   (`10-`) run to the last page. A page above the count is `Error::InvalidPageSelection
   { requested, page_count }`; nothing is clamped silently, so a typo can't turn into a
   successful partial conversion. Every backend sees the same resolved list. For non-PDF inputs
   (slides, sheets) the count is known only after conversion: the pipeline converts everything,
   then filters and applies the same check.
4. PDF + selection + `Selection::None` → slice with lopdf; the backend gets no `pages`.
5. Call `convert_raw`.
6. **Renumber** to source pages, from two independent facts:
   - `Numbering::Sequential` → the i-th returned page is the i-th page that was *sent*: the
     resolved list, whether the backend selected natively or the pipeline sliced, or all pages of
     the PDF. Another number of pages is an `Error::Contract`.
   - `Numbering::Source` → the number is real in the input the backend got: unchanged with native
     selection, mapped through the slice list when the pipeline sliced.

   Python `docler` gets this wrong for Upstage and LlamaParse (it numbers the result from 1).
   Each remote backend's `Numbering` is fixed from its API docs and confirmed by a live test that
   requests a non-initial range (e.g. pages 3-4).
7. **Validate** (`Error::Contract` on failure, never silently patched):
   - page numbers unique and ascending, and with a selection exactly the resolved list;
   - `Image::id` unique;
   - every *internal* image reference resolves: Markdown is parsed (pulldown-cmark), so refs
     inside code blocks and spans are ignored, as are targets with a URL scheme (`http:`,
     `https:`, `data:`, …). An internal ref is `![…](target)` whose target is `{id}.{ext}` of an
     `Image`. Unreferenced images are allowed (e.g. full-page renders).
8. Fill `metadata` (source, mime, converter, page_count).

Local backends are blocking and run in `tokio::task::spawn_blocking`. Remote backends need a tokio
runtime (reqwest). A `docler::blocking::convert` wrapper creates one for sync callers.

### 5.2 Batch and routing

- `convert_many(conv, sources, req, concurrency) -> impl Stream<Item = (usize, Result<Document>)>`.
- `convert_dir(conv, dir, req, concurrency)` walks with `ignore`, skips unsupported MIME types.
- `Router` — ordered `(mime pattern, Arc<dyn Converter>)` list, first match wins; itself a
  `Converter`.

### 5.3 `HybridPdf`

Three parts: an `OcrClassifier` (pdf-inspector), a local text converter (`Unpdf` or `PdfOxide`)
and a remote OCR converter (any `Arc<dyn Converter>`).

1. Classify every requested page with pdf-inspector `extract_pages_markdown_mem(buf, pages)` and
   read `needs_ocr` and `ocr_reason` (`"scanned"`, `"suspected_garbled_text"`, …). Note:
   `PageMarkdown.page` is **0-based** while `pages_needing_ocr` is **1-based**.
2. Pages that don't need OCR: take them from the local text converter, **not** from
   pdf-inspector's own markdown (it is worse; see §6.1).
3. Flagged pages whose reason is in `ocr_reasons` (config; default `["scanned"]`, because
   `suspected_garbled_text` also fires on clean pages): send them as one `Request { pages }` to the
   OCR converter through the pipeline (so renumbering applies). Other flagged pages also come from
   the local text converter.
4. Merge by `number`, remap image ids, set `Page::needs_ocr`; `metadata.extra["ocr_pages"]`
   lists the pages the OCR converter handled.

Password: pdf-inspector's public per-page function takes no password (1.27.1), so the pipeline
decrypts first (step 2).

---

## 6. Backends

### Local (verified against crate source, 2026-12-02)

| Backend | Input | How pages are obtained | Images |
|---|---|---|---|
| `Unpdf` | PDF | `parse_bytes_with_options` → `Document.pages[i].number` (1-based) and `Page.images`; render each page; selection via `RenderOptions::with_page_list`; the pipeline decrypts, as unpdf refuses the owner password of files with RC4 or AES-128. Filled form fields (`form_fields.rs`, with lopdf) are a list at the end of their page: unpdf writes the values where the form shows them, but neither the names of the fields nor a ticked box. `label` is the printed page number; `extra.unseen_text` and `extra.damaged_fonts` pass on what unpdf reports | yes |
| `PdfOxide` | PDF | `PdfDocument::from_bytes`, `to_markdown(page_index, &ConversionOptions)` per page (0-based index), `extract_images(page_index)`, `authenticate(password)` | yes |
| `PdfLayout` | PDF | `pdf_oxide`'s `extract_chars(page_index)`; our own layout (6.2) as one fenced `text` block per page; filled form fields as for `Unpdf` | no |
| `Docling` | PDF, images, odt, rtf, epub, eml, msg | PDF: one conversion per page (`page_range(n, n)`), because docling joins paragraphs across page breaks and its memory grows with the pages read; the rest is `Whole`. Missing models are `MissingConfig` (docling would go on without OCR / with guessed tables) | yes (embedded export, then `localize_images_into`) |
| `Undoc` | docx, xlsx, pptx, doc, xls, ppt | walk `undoc::Document.sections` (one per slide/sheet, with `name`) instead of parsing `<!-- slide N: … -->` comments; for docx/doc split at `Block::PageBreak` (`PageUnit::ExplicitBreak`); hidden sheets and slides kept with `extra.visibility`, hidden text left out; comments at the text, cell or slide they are on | yes (`Document.resources`) |
| `Html` | html, xhtml | none: one `PageUnit::Whole` page. `htmd` (through `mkconvert`) with `head`/`script`/`style`/`template`/`noscript` skipped; `<title>` and `<meta name="author">` become metadata | `data:` URIs |
| `Text` | txt, md | none: one `PageUnit::Whole` page, text passed through | `data:` URIs |
| `Calamine` | ods, xlsx, xlsm, xlsb, xls | `sheets_metadata()` in tab order (VBA modules skipped): one `PageUnit::Sheet` page per sheet, labelled with its name; `## name` + the used range as a table (first non-empty row as header, cached formula values, ISO dates and times (`09:30:00` for a time of day), `[h]:mm:ss` durations, 15 significant digits); hidden sheets kept with `extra.visibility`, chart/dialog/macro sheets as heading-only pages with `extra.sheet_type` | anchored pictures on their sheet; ODS pictures (no anchors in calamine) without a page |
| `Csv` | csv, tsv | none: one `PageUnit::Whole` table. Delimiter: configured, tab for TSV, else detected among `,` `;` tab `|` (consistent field count over the first 20 records, most fields wins); encoding as `Text` | no |

`Undoc` and `Calamine` both read xlsx/xls. Compared on a workbook with dates, formulas, a merged
cell, a hidden sheet and an offset range they give the same values, but since undoc 0.35 `Undoc`
writes numbers as their cells show them (`3,500`, `25%`), `Calamine` the plain ones. `Calamine`
additionally extracts anchored pictures, trims the leading empty columns
of an offset range, and reads ods/xlsb/xlsm. `Undoc` stays the Office default (one converter for
docx/pptx/xlsx); route spreadsheets to `Calamine` where those matter.

`Html` and `Text` share two rules (`backends/local/text_decode.rs`, `embedded_images.rs`):

- **Encoding:** BOM, then the MIME `charset` parameter, then (HTML only) a `<meta>` declaration in
  the first 1024 bytes; otherwise UTF-8. Undeclared non-UTF-8 HTML falls back to `windows-1252`
  (the HTML standard's default), undeclared non-UTF-8 text is an error. Malformed bytes in the
  chosen encoding are an error, never replaced. The encoding used is in `metadata.extra.encoding`.
- **Image references:** the pipeline only accepts scheme-less image targets that name an
  extracted image, and a text source's relative targets (`logo.png`) point at files docler never
  receives. So `data:image/...;base64` URIs become extracted images (their alt text without
  images), scheme-less targets become links (`[logo](<logo.png>)`, alt text inside a link), and
  targets with a URL scheme stay.

### 6.1 Local PDF evaluation (2026-12-02)

12 PDFs: two-column papers, financial tables, slides, a scanned brochure, a 122-page reference
manual, a 95-page photo-heavy build guide. Default options, release build, per-page output.
"Missed words" = words of 4+ letters that at least two of the other three backends found in that
document (link targets ignored).

| | unpdf 0.56 | pdf_oxide 0.3.78 | pdf-inspector 1.27.1 | pdfboss 2.17 |
|---|---|---|---|---|
| Crashes / wrong page count | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| Time, 122-page manual | 276 ms | 323 ms | 189 ms | 50 ms |
| Missed words (all docs) | 355¹ | **51** | 928 | 109 |
| Dependency tree / clean debug build | 65 crates / 16 s / 0.4 GB | 141 / 59 s / 2.7 GB | 87 / 25 s / 0.6 GB | 21 / 11 s / 0.2 GB |
| Main defects | joins some words wrongly (`MITlicensed`), heavy `\[` escaping | bolds every word on some docs; financial page in wrong order | **blanks every page it flags for OCR** (also clean ones: 1,850-word paper page, 10 manual pages); letter-spaced labels (`To t a l`); repeated table rows | keeps hard line wraps; broken diacritics (`Ruschlik¨ on`); merged table rows |
| Strengths | clean structure, links, code indentation, dehyphenation | best text recall | the only one that flags scanned pages (scanned brochure: all 8 pages) | lightest, fastest |

¹ Mostly an artifact: unpdf rejoins hyphenated words (`recognition`), the others keep the
fragments (`recog-`, `nition`), which the metric counts as words unpdf "missed".

Decision: `Unpdf` is the default PDF converter, `PdfOxide` the opt-in one for recall,
pdf-inspector only classifies pages (its public API returns empty markdown for every flagged page
by design). pdfboss stays a later candidate.

The conversion corpus (`tests/corpus/`, Office/LibreOffice-exported PDFs) qualifies the recall
lead: there pdf_oxide finds the same words as unpdf, but scrambles the order around bold text and
links, drops symbols (`≤`, `=`) and joins more words (`handleit`). Treat it as a second opinion
when unpdf misses text, not as the better converter. Re-run with `--features` options tuned (e.g.
pdf_oxide's `ConversionOptions`) before 0.1.

### 6.2 `PdfLayout`: text that keeps the layout (2026-12-13)

What LLMs answer correctly about a page, given in different forms: 9 hard pages (invoice, form,
merged headers, schedule, org chart, Federal Reserve tables, a paper's table), 62 questions, three
models, two runs each.

| Page image | `pdftotext -layout` | `PdfLayout` | Mistral OCR | text lines with coordinates | `Unpdf` | `PdfOxide` |
|---|---|---|---|---|---|---|
| 97 % | 87 % | 85 % | 78 % | 77 % | 59 % | 53 % |

So `PdfLayout` writes text with spaces, and no coordinates (twice the tokens, worse answers). What
only images show (ticked boxes, connecting lines) needs the page as an image.

`backends/local/page_layout.rs` works on characters with positions: baselines → words → lines →
segments (no gap wider than 0.8 em) → text columns. A segment is aligned with the start or end of
the nearest line that has one there, else it goes where it is on the page, right of everything
that is left of it. Lines with a single segment don't push others. Text in other directions
follows after the page's main one, so sideways tables read like upright ones.

Of `pdf_oxide` it uses characters, not words: words of rotated text are wrong in 0.3.78, and
so is the sign of the angle where CTM and text matrix both mirror (Chrome, cairo), which
`pdf_layout.rs` corrects (`Flips`).

### Page images

`render_pages` (feature `render`, `page_image.rs`) renders pages, or a region of them given in
fractions of the page, as PNG. It is not a converter: the caller picks the pages after reading the
text. `PageImage::missing` names what the renderer could not paint. There is no HTTP endpoint.
Each page has a time limit (30 s by default). Up to unpdf 0.57.0 every transparent group was blended
over the whole page, so plots with hundreds of them took 5 to 20 s; 0.57.1 composites a group over
its clip's box only ([unpdf#46](https://github.com/iyulab/unpdf/issues/46)), and a page of 600 such
groups renders in about 0.1 s.

Renderers compared with Poppler on 65 pages (none crashed):

| Renderer | Crates added | Result |
|---|---|---|
| `unpdf` (`raster`) | 21 | every page right, 13 ms per page (median), reports what it left out |
| `hayro` | 34 | fine |
| `pdf_oxide` | 46 | one page garbled, one blank |

### Remote

Endpoints below are what Python `docler` 2.5.2 uses. Each must be re-checked against the vendor's
current docs when it is implemented, and recorded in the `## Specs` table of `AGENTS.md`.

| Backend | Flow | Native page selection | Page numbers from | Images |
|---|---|---|---|---|
| `DataLab` | `POST /api/v1/marker` (`paginate=true`) → poll `request_check_url` | yes, 0-based | `{N}----` separators in output | base64 in response |
| `Upstage` | `POST /v1/document-digitization` | no (pipeline slices) | `elements[].page` | cropped base64 |
| `DoclingServe` | `POST {endpoint}/v1/convert/file` (multipart) | yes, 1-based | page-break placeholder | data URIs |
| `Mistral` | PDF: upload file → signed URL → `POST /v1/ocr` → delete file (always, also on error); image: data URI | yes, 0-based `pages` | `pages[].index` | `pages[].images[]` |
| `AzureDocIntelligence` | `POST …:analyze` → poll `Operation-Location` → fetch figures | yes, 1-based | `<!-- PageBreak -->` in output | per figure |
| `LlamaParse` | upload → poll job → JSON result + image downloads | yes, 0-based `target_pages` | `pages[].page`; `Numbering` to be confirmed by a live test on a non-initial range (Python numbers 1..k) | per job image |

Shared HTTP layer: one `reqwest::Client` per converter, auth helpers, a polling helper (interval,
backoff, overall timeout), retries on 429/5xx with `Retry-After`, error mapping. API keys come from
the config or the usual env vars: `MISTRAL_API_KEY`, `AZURE_DOC_INTELLIGENCE_ENDPOINT` +
`AZURE_DOC_INTELLIGENCE_KEY`, `DATALAB_API_KEY`, `UPSTAGE_API_KEY`, `LLAMAPARSE_API_KEY`.

### Evaluated and left out

Dependency counts are the full normal-dependency tree (`cargo tree -e normal`, unique crates) of
the crate alone. For comparison: `pdfboss-output` 21, `undoc` 43, `unpdf` (no default features)
65, `pdf-inspector` 87, `pdf_oxide` 141.

- **`pdf-markdown` 0.2.0:** an 837-line layer over `pdf_oxide`, with `<!-- page N -->` markers
  and 238 downloads. Use `pdf_oxide` directly.
- **`easypdf-markdown` 0.1.1 / `easypdf-ocr` 0.1.1** (easypdf-rust): a single-author PDF toolkit
  (0 stars, no release since 2026-08) with page markers in its markdown and cloud OCR for GLM,
  HunyuanOCR and Baidu. It is not a converter collection behind a shared API, and it is heavy
  (143 / 221 crates). If those OCR services are wanted, write them as backends here.
- **`anydoc` 0.2.5** (Firecrawl, ~1.4M downloads, MIT, 106 crates incl. `pdf-inspector`):
  doc, docx, odt, rtf, epub, pdf, ppt/pptx, sheets and csv into one GFM string, or into
  `Document { blocks, notes, assets }`. The model has **no page, slide or sheet boundaries**: PDFs
  go through pdf-inspector's whole-document markdown, and any page that needs OCR makes the
  conversion fail (`ConvertError::NeedsOcr`). Not a page-aware backend. It is still the widest
  pure-Rust format coverage, so it is the planned `PageUnit::Whole` fallback for formats nothing
  else covers (odt, rtf, epub, csv).
- **`pdfboss-output` 2.17.0:** per-page `extract_page_markdown(doc, page, order)` with headings
  and tables, and only 21 crates in its tree. No image extraction (it does decrypt: `Document::open_with_password`), and few users
  so far (20 stars). A candidate for a later "fast text-only" backend.

- **`markdownify` 0.3.10** (mcat): no PDF support at all; returns one `String`. Slide boundaries
  are `\n\n---\n\n` (indistinguishable from a horizontal rule), sheets are `## name` headings,
  docx page breaks become plain newlines. Not usable for page-aware output. Its only extra
  coverage over `undoc` is ODF (odt/odp/ods), CSV and archives; ODS/CSV could later be a small
  `calamine`-based sheet backend with real `PageUnit::Sheet` boundaries.

---

## 7. Config (`feature = "config"`)

```rust
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConverterConfig {
    Unpdf(UnpdfConfig), PdfOxide(..), PdfLayout(..), Undoc(..), Html(..), Text(..), Calamine(..),
    Csv { delimiter: Option<CsvDelimiter> }, Docling(..),
    Datalab(..), Upstage(..), DoclingServe(..), Mistral(..), Azure(..), Llamaparse(..),
    Hybrid { text: Box<ConverterConfig>, ocr: Box<ConverterConfig>, ocr_reasons: Vec<String> },
    Router { routes: Vec<Route> },
}
impl ConverterConfig { pub fn build(&self) -> Result<Arc<dyn Converter>>; }
```

Tags are `unpdf`, `pdf_oxide`, `pdf_layout`, `undoc`, `html`, `text`, `calamine`, `csv`, `docling`, `datalab`, `upstage`, `docling_serve`, `mistral`,
`azure`, `llamaparse`, `hybrid`, `router`. Secrets are `SecretString`, never serialized back.
`schemars` gives a JSON schema for the CLI and for embedding apps.

---

## 8. Errors

```rust
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    Unsupported { mime_type: String, converter: String },
    InvalidPageSelection { requested: String, page_count: Option<u32> },  // syntax error: page_count None
    MissingConfig(String),               // e.g. API key not set
    Pdf(String),                          // lopdf: parse, slice, decrypt
    WrongPassword,
    Backend { converter: String, message: String },
    Http { converter: String, status: Option<u16>, message: String, retryable: bool },
    Timeout { converter: String, after: Duration },
    Contract { converter: String, message: String },   // pipeline validation failed
    Io(#[from] std::io::Error),
}
```

---

## 9. CLI

```bash
docler-rs convert <path>... -c <converter|config.json> [--pages 1-5] [-o out.md | --export-dir DIR]
              [--markers docler|comment|none] [--json]
docler-rs info <path>          # MIME, page count, encryption, per-page needs_ocr (pdf-inspector)
docler-rs render <path> --pages 2 [--region l,t,r,b] [--dpi 150] [--max-size N] [-o DIR]   # PNG per page
docler-rs converters           # compiled-in converters, MIME types, capabilities
docler-rs schema               # JSON schema of ConverterConfig
```
