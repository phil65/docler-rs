# AGENTS.md (`docler-rs`)

## Overview

`docler-rs` is a Rust workspace of local and remote document converters that turn documents into
Markdown **with real page / slide / sheet boundaries** (`Vec<Page>` + `PageUnit`), behind one
shared async `Converter` API and enforced core `pipeline`. See [SPEC.md](SPEC.md) and
[PLAN.md](PLAN.md) for the full design and roadmap.

The docs site (`docs/site/`, `zensical.toml`, published by `docs.yml` to <https://phil65.github.io/docler-rs/>)
includes sections of the README and of `crates/docler-py/README.md` (`<!-- --8<-- [start:name] -->` markers):
edit the text there. Preview with `uvx zensical serve`. Links between README sections use the site's URL.
`docs.yml` adds the rustdoc of `docler` under `/rust/`. The rest of `docs/` is not published.

## Layout

- `crates/docler/` — library crate (`model`, `error`, `converter`, `pipeline`, `pdf`, `markdown`,
  `route`, `blocking`, plus feature-gated `backends/{local,remote}`, `hybrid`, `config`).
- `crates/docler-cli/` — the `docler-rs` CLI: a library (`main_from_args`) and a thin binary;
  `serve` is a default feature. The Python package runs the same CLI (`docler_rs._cli`,
  console script `docler-rs`) without `serve`. Not named `docler`: that is the Python docler's command.
- `tests/fixtures/` — sample PDFs, Office files, and recorded HTTP responses.
- `tests/corpus/` — conversion-quality corpus: documents plus expected Markdown/JSON per
  converter (`crates/docler/tests/corpus.rs`; `DOCLER_BLESS=1` rewrites them, see its README).

## Commands

Always build through `mbx` (`mr_boxington`) for the shared target cache — never mix plain `cargo`
and `mbx` in the same checkout:

```bash
mbx fmt --all --check
mbx clippy --workspace --all-targets -- -D warnings
mbx test --workspace
```

mbx takes the Cargo subcommand directly: `mbx test`, not `mbx cargo test` (that fails with
`no such command: cargo`). On the owner's machine `mbx setup` shims plain `cargo` through mbx, so
`cargo test` there is equivalent.

## Python bindings (`crates/docler-py`)

PyO3 + maturin, PyPI `docler-rs`, import `docler_rs`, async only (`pyo3-async-runtimes`, tokio),
abi3 wheels for Python >= 3.14. Building the workspace needs a Python >= 3.14 interpreter on PATH.

```bash
cd crates/docler-py && uv sync && uv run pytest -q
uv sync --reinstall-package docler-rs   # after Rust changes: `uv sync` alone keeps the stale build
```

## The `docling` feature

Opt-in (ONNX Runtime, separate models). `docling` links ONNX Runtime in; `docling-dynamic` loads its library
from `ORT_DYLIB_PATH` and is what the Python package has, so a `--workspace` build has it, too. Build the CLI
with `-p docler-cli`, or it gets the Python package's features. Set it up once with `docler-rs models download`.

```bash
mbx clippy -p docler --features all,docling --all-targets -- -D warnings
mbx test -p docler --features all,docling --test docling                        # without models
DOCLING_RS_MODELS_DIR=... mbx test -p docler --features all,docling --test docling -- --include-ignored
```

## Conventions

- Rust edition 2024, MSRV 1.95.
- Pages are first-class data (`Vec<Page>` with 1-based source `number`), never parsed from string
  markers internally.
- Backends implement `Converter::convert_raw`; callers always go through `docler::convert`
  (the `pipeline` enforces MIME checks, decryption, page-selection resolution, slicing,
  renumbering, and contract validation).
- Violations of the pipeline contract return `Error::Contract`, never silently patched.
- Secrets use `secrecy::SecretString` and are never serialized.

## Specs

Remote document-conversion APIs (rows populated as each backend is implemented):

| Spec | URL | Targets | Code | Update check |
|---|---|---|---|---|
| Azure AI Document Intelligence | https://learn.microsoft.com/en-us/azure/ai-services/document-intelligence/prebuilt/layout | REST API (`DEFAULT_API_VERSION` in `azure.rs`), `POST /documentintelligence/documentModels/{model}:analyze` (`prebuilt-layout`), poll `Operation-Location`, `GET .../figures/{id}` | `crates/docler/src/backends/remote/azure.rs` | same URL |
| Datalab Marker API | https://www.datalab.to/app/reference | API v1, `POST /api/v1/marker` (`paginate=true`, 0-based `page_range`) → poll `request_check_url` | `crates/docler/src/backends/remote/datalab.rs` | https://www.datalab.to/openapi.json |
| docling.rs (crate `docling`) | https://github.com/docling-project/docling.rs | `Cargo.lock`, feature `pdf`; models: the snapshot in `docling_models.rs` (`RELEASE` and `SUMS_SHA256`, to update with the crate) | `crates/docler/src/backends/local/docling.rs`, `docling_models.rs` | https://github.com/docling-project/docling.rs/releases |
| docling-serve | https://github.com/docling-project/docling-serve/blob/main/docs/usage.md | v1 API, `POST /v1/convert/file` (multipart form fields + `md_page_break_placeholder`; page numbers from the `DoclingDocument` in `json_content`) | `crates/docler/src/backends/remote/docling_serve.rs` | https://github.com/docling-project/docling-serve/releases |
| LlamaParse | https://developers.llamaindex.ai/llamaparse/parse/ | REST API v1, `POST /api/v1/parsing/upload` (0-based `target_pages`) → poll `/job/{id}` → `GET /result/json` + `/result/image/{name}` | `crates/docler/src/backends/remote/llamaparse.rs` | same URL |
| Mistral OCR | https://docs.mistral.ai/api/endpoint/ocr | `POST /v1/files` + `GET /v1/files/{id}/url` + `POST /v1/ocr` (`mistral-ocr-latest`) + guaranteed `DELETE /v1/files/{id}` | `crates/docler/src/backends/remote/mistral.rs` | same URL |
| Upstage Document Parse | https://console.upstage.ai/api/document-digitization/document-parsing | API v1, `POST /v1/document-digitization` (`document-parse`, pipeline PDF slicing, `elements[].page`) | `crates/docler/src/backends/remote/upstage.rs` | same URL |
