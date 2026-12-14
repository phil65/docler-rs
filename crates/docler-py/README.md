# `docler-rs`

Async Python bindings for [`docler`](https://github.com/phil65/docler-rs) — convert PDF, Office,
and image documents to Markdown **with real page, slide, and sheet boundaries**.

All conversions run on Rust's Tokio runtime without blocking the Python `asyncio` event loop or
holding the GIL, so `asyncio.gather(...)` converts documents concurrently. `convert`,
`Converter.convert`, `pdf_info` and `render_pages` are ordinary coroutines: `asyncio.run(convert("a.pdf"))` works.

Documentation: <https://phil65.github.io/docler-rs/>

## Installation

Requires Python 3.14+.

```bash
pip install docler-rs
# or with uv:
uv add docler-rs
```

## Quick Start

<!-- --8<-- [start:quickstart] -->

```python
import asyncio
from docler_rs import Converter, convert, pdf_info, render_pages

async def main() -> None:
    # One-off conversion (defaults to {"type": "unpdf"})
    doc = await convert("report.pdf", pages="1-3")
    print(doc.unit, len(doc))
    print(doc.markdown())  # includes <!-- docler:page_break {"next_page":N} --> markers

    # Reuse a Converter instance across calls (shares HTTP clients for remote backends)
    conv = Converter({"type": "pdf_oxide"})
    doc_a, doc_b = await asyncio.gather(
        conv.convert("a.pdf"),
        conv.convert("b.pdf"),
    )

    # Export document.md + extracted images to a directory
    doc_a.export_dir("./out")

    # Inspect PDF metadata off the event loop
    info = await pdf_info("report.pdf")
    print(info["page_count"], info["is_encrypted"])

    # Look at what text can't carry (ticked boxes, diagrams, scans): the lower half of page 2
    [image] = await render_pages("form.pdf", "2", region=(0, 0.5, 1, 1), max_size=1600)
    print(image.width, image.height, image.mime_type, len(image.data))

asyncio.run(main())
```

`source` accepts a `str`, `os.PathLike` (read asynchronously off the event loop), or raw `bytes`
(with optional `mime_type` and `filename` hints).

<!-- --8<-- [end:quickstart] -->

## Many Files

<!-- --8<-- [start:batch] -->

`convert_many` and `convert_dir` convert several documents at once and yield each as soon as it is
done. A file that fails yields its exception and does not stop the others:

```python
from docler_rs import Converter, Document

converter = Converter({"type": "unpdf"})
async for path, result in converter.convert_dir("reports"):
    if isinstance(result, Document):
        result.export_dir(f"out/{path.stem}")
    else:
        print(f"{path}: {result}")

async for index, result in converter.convert_many(["a.pdf", "b.pdf"], concurrency=2):
    ...
```

<!-- --8<-- [end:batch] -->

## Command Line

The package includes the `docler-rs` command line (the same one as the Rust binary, without
`serve`), also as `python -m docler_rs`. With `uv`, nothing needs
installing first:

```bash
uvx docler-rs info report.pdf                            # pages, encryption, pages needing OCR
uvx docler-rs convert report.pdf --pages 3-5             # Markdown on stdout
uvx docler-rs convert report.pdf --export-dir out        # out/document.md + image files
uvx docler-rs convert deck.pptx -c undoc --markers none
uvx docler-rs convert scan.pdf -c hybrid.json            # a ConverterConfig JSON file
uvx docler-rs render form.pdf --pages 2 -o out           # out/form-p2.png
uvx docler-rs converters                                 # compiled-in converters, prices
uvx "docler-rs[docling]" models download                 # models for local OCR (480 MB)
```

Exit codes: 0 on success, 1 when a command fails, 2 for usage errors.

## Converter Configurations

`Converter(config)` and `convert(source, converter)` accept a typed config model from
`docler_rs.config`, a Python `dict`, or a JSON string matching the `docler-rs` CLI and HTTP API
`ConverterConfig` schema (inspectable at runtime via `docler_rs.config_schema()`). Unknown fields
are rejected with `ConfigError`.

```python
# Local pure-Rust converters
{"type": "unpdf"}
{"type": "pdf_oxide"}
{"type": "pdf_layout"}  # plain text, columns lined up by spaces: tables, invoices
{"type": "undoc"}  # .docx, .xlsx, .pptx, .doc, .xls, .ppt
{"type": "html"}   # .html, .xhtml (one "whole" page; title/author in metadata)
{"type": "text"}   # .txt, .md passed through (raw bytes: mime_type="text/plain; charset=...")
{"type": "calamine"}  # .ods, .xlsx, .xlsm, .xlsb, .xls: one page per sheet
{"type": "csv", "delimiter": "semicolon"}  # .csv, .tsv; delimiter optional (detected)

# Local OCR, layout and tables; needs `docler-rs[docling]` and `docler-rs models download`
{"type": "docling"}  # PDF, images; also .odt, .rtf, .epub, .eml, .msg, which need neither

# Remote OCR converters (read env vars by default, or pass "api_key" explicitly)
{"type": "mistral"}                          # MISTRAL_API_KEY
{"type": "datalab", "use_llm": False}        # DATALAB_API_KEY
{"type": "upstage", "ocr": "auto"}           # UPSTAGE_API_KEY
{"type": "llamaparse", "tier": "agentic"}    # LLAMAPARSE_API_KEY
{"type": "azure"}                            # AZURE_DOC_INTELLIGENCE_ENDPOINT + _KEY
{"type": "docling_serve", "endpoint": "http://localhost:5001"}

# Composite converters
{
    "type": "hybrid",
    "text": {"type": "unpdf"},
    "ocr": {"type": "mistral"},
    "ocr_reasons": ["scanned"],
}
{
    "type": "router",
    "routes": [
        {"pattern": "application/pdf", "converter": {"type": "unpdf"}},
        {"pattern": "application/vnd.oasis.opendocument.spreadsheet", "converter": {"type": "calamine"}},
        {"pattern": "application/*", "converter": {"type": "undoc"}},
        {"pattern": "text/html", "converter": {"type": "html"}},
        {"pattern": "text/csv", "converter": {"type": "csv"}},
        {"pattern": "text/*", "converter": {"type": "text"}},
    ],
}
```

Secrets passed via `api_key` are wrapped in `SecretString` internally and are never included in
`repr()`, error messages, or `Document.to_dict()`.

### Typed configs

<!-- --8<-- [start:typed] -->

`docler_rs.config` provides generated Pydantic v2 models for every converter variant (plus the
discriminated union `ConverterConfig` and `RouteConfig`), keeping Python configs in sync with
Rust's `ConverterConfig` schema:

```python
import pydantic
import docler_rs
from docler_rs.config import ConverterConfig, HybridConfig, MistralConfig, UnpdfConfig

# Build a converter directly from typed models
conv = docler_rs.Converter(HybridConfig(text=UnpdfConfig(), ocr=MistralConfig()))

# Or validate raw dicts loaded from a config file (YAML / TOML / JSON)
cfg = pydantic.TypeAdapter(ConverterConfig).validate_python(
    {"type": "mistral", "model": "mistral-ocr-latest"}
)
conv = docler_rs.Converter(cfg)
```

API keys are typed as `pydantic.SecretStr | None`, so secrets stay redacted in `repr()` and
standard serialization; `to_config_dict()` reveals them only when handing the config to Rust.

<!-- --8<-- [end:typed] -->

Regenerate `python/docler_rs/config.py` from the Rust schema after changing `ConverterConfig`:

```bash
cd crates/docler-py
uv run python scripts/generate_config_models.py
uv run python scripts/generate_config_models.py --check
```

## Error Classes

<!-- --8<-- [start:errors] -->

All docler-specific exceptions inherit from `DoclerError(Exception)`:

| Exception | Cause |
|---|---|
| `DoclerError` | Base class for all docler errors (and unknown future variants) |
| `ConfigError` | Invalid or unknown converter config dict/JSON (including unknown fields) |
| `MissingConfigError` | Missing required config such as an API key or endpoint |
| `UnsupportedError` | Converter does not support the input MIME type |
| `InvalidPageSelectionError` | Malformed page spec or page number exceeding document length |
| `PdfError` | PDF parsing, decryption, or slicing error |
| `WrongPasswordError` | Encrypted PDF with missing or wrong password |
| `BackendError` | Local or remote backend failure |
| `HttpError` | Remote HTTP failure; exposes `.status: int \| None` and `.retryable: bool` |
| `ConversionTimeoutError` | Conversion, or rendering a page, exceeded its timeout |
| `ContractError` | Backend violated the docler pipeline contract |

Filesystem I/O errors raise Python's standard `OSError` (e.g. `FileNotFoundError`).

<!-- --8<-- [end:errors] -->

## Development

```bash
cd crates/docler-py
uv sync                                    # builds the extension (maturin) into .venv
uv run pytest -q
uv sync --reinstall-package docler-rs      # after changing Rust code: plain `uv sync` keeps the old build
```
