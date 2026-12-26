# `docler`

A unified async Rust library and CLI for converting documents (PDF, Office, spreadsheets, CSV,
HTML, Markdown, plain text, and images via OCR) into
Markdown **with real page, slide, and sheet boundaries**.

Documentation: <https://phil65.github.io/docler-rs/> · Rust API: <https://phil65.github.io/docler-rs/rust/docler/>

<!-- --8<-- [start:features] -->

- **Pages are data, not string markers:** converters return `Vec<Page>` with 1-based source page
  numbers and an explicit `PageUnit` (`PdfPage`, `Slide`, `Sheet`, `ExplicitBreak`, `Whole`).
  Markdown page-break markers (`<!-- docler:page_break {"next_page":N} -->`, byte-for-byte
  compatible with Python `docler`) are an output format.
- **One enforced pipeline contract:** MIME validation, PDF decryption, page-selection resolution
  (`"1-5,7,10-"`), PDF slicing, renumbering, safe image IDs, and internal image-reference
  validation happen centrally in `docler::convert`.
- **Zero native/C/ML deployment friction:** pure-Rust local parsers (`unpdf`, `pdf_oxide`,
  `undoc`, `pdf-inspector`) and thin `reqwest` HTTP clients for remote OCR APIs.
- **Hybrid PDF conversion:** `HybridPdf` classifies pages locally with `pdf-inspector` and routes
  only scanned/image-only pages to a paid OCR backend, running local and remote halves concurrently.

<!-- --8<-- [end:features] -->

## Backends

<!-- --8<-- [start:backends] -->

Every backend is gated behind a Cargo feature (`default = ["unpdf", "undoc", "html", "text", "calamine", "csv", "config"]`,
`local`, `remote`, `all`):

| Backend | Feature | Kind | Page Unit | Native Selection | Images | Price / Page |
|---|---|---|---|---|---|---|
| `Unpdf` | `unpdf` | Local | `PdfPage` | Yes | Yes | Free |
| `PdfOxide` | `pdf-oxide` | Local | `PdfPage` | Yes | Yes | Free |
| `PdfLayout` | `pdf-oxide` | Local | `PdfPage` | Yes | No | Free |
| `Undoc` | `undoc` | Local | `ExplicitBreak` / `Slide` / `Sheet` | Pipeline filter | Yes | Free |
| `Html` | `html` | Local | `Whole` | Pipeline filter | `data:` URIs | Free |
| `Text` | `text` | Local | `Whole` | Pipeline filter | `data:` URIs | Free |
| `Calamine` | `calamine` | Local (ods, xlsx, xlsm, xlsb, xls) | `Sheet` | Pipeline filter | Anchored pictures | Free |
| `Csv` | `csv` | Local (csv, tsv) | `Whole` | Pipeline filter | No | Free |
| `Docling` | `docling` (opt-in) | Local | `PdfPage` / `Whole` | Yes | Yes | Free |
| `Mistral` | `mistral` | Remote | `PdfPage` / `Whole` | Yes (0-based) | Yes | \$0.001 |
| `DataLab` | `datalab` | Remote | `PdfPage` / Office / `Whole` | Yes (0-based) | Yes | \$0.0015 |
| `LlamaParse` | `llamaparse` | Remote | `PdfPage` / Office / `Whole` | Yes (0-based) | Yes | \$0.0045 |
| `AzureDocIntelligence` | `azure` | Remote | `PdfPage` / Office / `Whole` | Yes (1-based) | Yes | \$0.00958 |
| `Upstage` | `upstage` | Remote | `PdfPage` / Office / `Whole` | Pipeline slice | Yes | \$0.01 |
| `DoclingServe` | `docling-serve` | Remote | `PdfPage` / Office / `Whole` | Pipeline slice | Yes | Self-hosted |
| `HybridPdf` | `hybrid` | Composite | `PdfPage` | Yes | Yes | OCR pages only |
| `Router` | *(always on)* | Composite | Per route | Per route | Per route | Per route |

*Prices are approximate USD/page estimates as of 2026-12 for rough cost comparison (check each
vendor's current pricing page; e.g. LlamaParse varies by `tier`, DataLab doubles with `use_llm`,
and Azure varies by model/region).*

> **Note on `PdfLayout`:** it doesn't guess structure: each page is one code block of plain text
> with its columns lined up by spaces, like `pdftotext -layout`. Use it for tables, invoices and
> statements, where the Markdown converters lose empty cells and merged headers. On 9 such pages
> (62 questions, three LLMs) answers were right 85 % of the time from its text, 59 % from
> `Unpdf`'s and 53 % from `PdfOxide`'s Markdown. Not for prose in columns, which stay side by
> side, nor for what is drawn (ticked boxes, lines): send those pages as images.

> **Note on `Docling`:** [docling.rs](https://github.com/docling-project/docling.rs) recognizes
> layout, tables (merged headers, empty cells) and scanned text with local models, where the other
> local converters guess or find nothing. It reads PDF, images, odt, rtf, epub, eml and msg. Bold,
> italics and links of a PDF are lost. It costs about 65 MB in the binary, 480 MB of models, up to
> 3 GB of memory and roughly 0.5 to 1 second per page with text and 4 per scanned page. So it
> is in neither `local` nor `all`, and in Python its runtime is an extra (`docler-rs[docling]`): see
> [Local OCR with docling](https://phil65.github.io/docler-rs/converters/#local-ocr-with-docling).
> Conversions with models run one at a time.

> **Note on `HybridPdf`:** `pdf-inspector` flags pure image-only and blank/empty-text pages with
> `needs_ocr = true` and `ocr_reason = None`. Under the default `ocr_reasons = ["scanned"]`, both
> `"scanned"` and unlabelled empty-text pages route to the OCR backend, while heuristic warnings
> like `"suspected_garbled_text"` stay on the local text converter unless explicitly opted in.

> **Note on `Html` and `Text`:** HTML has no pages, so both return one `Whole` page. The
> encoding comes from a BOM, the MIME `charset` parameter (`text/plain; charset=latin1`) or, for
> HTML, a `<meta charset>`; otherwise the input must be UTF-8 (HTML falls back to
> `windows-1252`). Bytes that don't decode are an error, never silently replaced. `data:` URI
> images become extracted images; relative image references (`logo.png`) point at files that
> are not part of the input, so they become links (`[logo](<logo.png>)`).

> **Note on `Calamine` and `Csv`:** each sheet is a page named after it (`## name` + a table of
> the used range, first non-empty row as header, cached formula values, ISO dates). Hidden sheets
> are kept and flagged in `page.extra.visibility`. `Undoc` also reads xlsx/xls and flags hidden
> sheets and slides the same way; it writes numbers as their cells show them (`3,500`, `25%`), where
> `Calamine` gives the plain value. `Calamine` adds ods/xlsb/xlsm and pictures. CSV becomes one table; the delimiter is
> detected (`,` `;` tab `|`) unless configured (`{"type": "csv", "delimiter": "semicolon"}`).

<!-- --8<-- [end:backends] -->

## Quick Start (Library)

<!-- --8<-- [start:rust] -->

```rust
use docler::{RenderOptions, Request, Source, Unpdf, convert};

#[tokio::main]
async fn main() -> docler::Result<()> {
    let src = Source::from_path("document.pdf")?;
    let req = Request::pages("1-3")?;
    let doc = convert(&Unpdf, src, &req).await?;

    for page in &doc.pages {
        println!("=== Page {} ===", page.number);
        println!("{}", page.markdown);
    }

    // Render with Python-docler-compatible page-break markers:
    let md = doc.markdown(&RenderOptions::default());
    println!("{md}");
    Ok(())
}
```

### Routing & Hybrid PDF

```rust
use std::sync::Arc;
use docler::{Calamine, Converter, Csv, HybridPdf, Html, Mistral, Router, Text, Undoc, Unpdf};

let pdf: Arc<dyn Converter> = Arc::new(HybridPdf::new(
    Arc::new(Unpdf),
    Arc::new(Mistral::from_env()?),
));
let office: Arc<dyn Converter> = Arc::new(Undoc);

let router = Router::new()
    .route("application/pdf", pdf)
    .route("application/xhtml+xml", Arc::new(Html))
    .route("application/vnd.oasis.opendocument.spreadsheet", Arc::new(Calamine))
    .route("application/*", office)
    .route("text/html", Arc::new(Html))
    .route("text/csv", Arc::new(Csv::new()))
    .route("text/tab-separated-values", Arc::new(Csv::new()))
    .route("text/*", Arc::new(Text));
```

### Serializable Config (`feature = "config"`)

```rust
use docler::ConverterConfig;

let cfg: ConverterConfig = serde_json::from_str(r#"{"type": "unpdf"}"#)?;
let converter = cfg.build()?;
let schema = ConverterConfig::json_schema();
```

Unknown fields are rejected (`deny_unknown_fields`), API keys are stored as `SecretString` and
never serialized back out, and environment-variable API keys are refused when a config overrides
`base_url` without an explicit `api_key`.

<!-- --8<-- [end:rust] -->

## CLI (`docler-cli`)

<!-- --8<-- [start:cli] -->

The same CLI ships in the Python package (without `serve`): `uvx docler-rs convert report.pdf`
runs it without installing anything (see the [Python page](https://phil65.github.io/docler-rs/python/)).

```bash
# Inspect MIME type, page count, encryption, and per-page OCR status
docler-rs info document.pdf

# Convert with a built-in converter or JSON config file
docler-rs convert document.pdf -c unpdf --pages 1-3 --markers docler
docler-rs convert deck.pptx -c undoc --export-dir ./out
docler-rs convert page.html -c html
docler-rs convert budget.ods -c calamine --pages 2
docler-rs convert export.csv -c csv
docler-rs convert scan.pdf -c config.json --json

# Render pages, or a region of them, as PNG images (forms, diagrams, scans)
docler-rs render form.pdf --pages 2 --region 0,0.5,1,1 -o ./out

# List compiled-in converters and print ConverterConfig JSON Schema
docler-rs converters
docler-rs schema

# Run the HTTP API server (set DOCLER_API_TOKEN when binding non-loopback)
docler-rs serve --host 127.0.0.1 --port 8000
```

<!-- --8<-- [end:cli] -->

## HTTP API & Docker

<!-- --8<-- [start:http] -->

`docler-rs serve` (implemented in `crates/docler-server`) exposes:

- `GET /health`, `GET /ready` (open)
- `POST /v1/convert` (`multipart/form-data`: `file`, `converter` JSON, optional `pages`, `pdf_password`, `languages`, `images=inline|none`, `markers=docler|comment|none`)
- `POST /v1/pdf/metadata` (`multipart/form-data`: `file`, optional `pdf_password`)
- `GET /v1/converters`
- `GET /v1/schema`

Security defaults:

- Binding on a non-loopback host (`0.0.0.0`, etc.) requires `DOCLER_API_TOKEN` (`Authorization: Bearer <token>`, verified in constant time before parsing request bodies).
- Clients cannot set `base_url` or `endpoint` in `/v1/convert` converter configs (`400 Bad Request`).
- Clients may only use the converters in `DOCLER_API_CONVERTERS` (comma-separated config types,
  `*` for all, `default` for the default ones; checked inside `hybrid` and `router` too, `403` otherwise). The default is
  `unpdf,pdf_oxide,pdf_layout,undoc,html,text,calamine,csv,hybrid,router`: remote converters run on the server's API keys, and `docling` needs
  gigabytes of memory, so they are opt-in. `GET /v1/converters` reports an `allowed` flag per converter.
- At most `DOCLER_API_MAX_CONCURRENT` conversions run at once (default: number of CPUs); further
  requests wait. Waiting, upload and conversion share `DOCLER_API_TIMEOUT_SECS` (default `600`,
  `504` afterwards).
- `DOCLER_API_MAX_UPLOAD_MB` (default `100`) and `DOCLER_API_CORS_ORIGINS` (comma-separated, off by default).
- Ctrl-C / SIGTERM (`docker stop`) stops accepting requests and lets running ones finish.

Docker image (`linux/amd64` + `linux/arm64`), published on each release:

```bash
docker run -p 8000:8000 -e DOCLER_API_TOKEN=change-me ghcr.io/phil65/docler-rs/docler-api:latest
```

Allow a paid backend by passing its key and adding it to the list, e.g.
`-e MISTRAL_API_KEY=... -e DOCLER_API_CONVERTERS=default,mistral`.

For OCR on the server itself, each tag is also there with `-docling`, such as `latest-docling`. This image has
the [`docling` converter](https://phil65.github.io/docler-rs/converters/#local-ocr-with-docling), its models, and allows it by default. It is about 550 MB
larger, and scans take up to 3 GB of memory.

The [Dockerfile](https://github.com/phil65/docler-rs/blob/main/Dockerfile), [compose.yml](https://github.com/phil65/docler-rs/blob/main/compose.yml) (reads `.env`) and
[publish workflow](https://github.com/phil65/docler-rs/blob/main/.github/workflows/publish_docker.yml) are in the repo.

<!-- --8<-- [end:http] -->

## Environment Variables

<!-- --8<-- [start:env] -->

| Backend | Environment Variable(s) |
|---|---|
| `Mistral` | `MISTRAL_API_KEY` |
| `AzureDocIntelligence` | `AZURE_DOC_INTELLIGENCE_ENDPOINT`, `AZURE_DOC_INTELLIGENCE_KEY` |
| `DataLab` | `DATALAB_API_KEY` |
| `Upstage` | `UPSTAGE_API_KEY` |
| `LlamaParse` | `LLAMAPARSE_API_KEY` |
| `Docling` | `DOCLING_RS_MODELS_DIR`: the folder with the models (default: where `docler-rs models download` puts them); `ORT_DYLIB_PATH`: the ONNX Runtime library, if it is not in the binary (default in Python: the one of the `onnxruntime` package) |
| `DoclingServe` | `DOCLING_SERVE_ENDPOINT` (optional in live tests; defaults to `http://localhost:5001`) |

<!-- --8<-- [end:env] -->

## Development & Live Tests

```bash
mbx fmt --all --check
mbx clippy --workspace --all-targets --all-features -- -D warnings
mbx test --workspace --all-features

# Run live remote API tests (requires the corresponding API key env vars):
mbx test --all-features --test live_remote -- --ignored --nocapture
```

## License

MIT — see [LICENSE](LICENSE).
