# `docler-rs` — Implementation Plan

Milestones for v0.1 (see `SPEC.md`). Each ends green on `mbx fmt --all --check`,
`mbx clippy --workspace --all-targets -- -D warnings` and `mbx test --workspace`.

Order: core contract first, then local backends (no network, real PDFs), then remote backends
one by one. The pipeline contract (SPEC §5.1) is the part every backend leans on, so it gets
tested with a mock converter before any real backend exists.

---

## Phase 0: Bootstrap

- [ ] Workspace (`edition = "2024"`, `resolver = "3"`), crates `docler` and `docler-cli`.
- [ ] Fixtures: copy `../docler/tests/resources/{pdf_sample,pdf_sample_page_nums}.pdf` and
      `../docler/tests/responses/{azure,datalab,llamaparse,upstage}-response.json` (all four are
      full-document responses for the 4-page / 2-page samples).
      Add small Office files (docx with a manual page break, 3-slide pptx, 2-sheet xlsx with a
      non-ASCII sheet name), an encrypted PDF and a PDF with one scanned page (for hybrid).
- [ ] LICENSE (MIT), CI workflow modeled on `../agentpool-rs/.github/workflows/`, incl. a
      feature-matrix job.
- [ ] `AGENTS.md` with the `## Specs` table (one row per remote API, filled when implemented).

**Exit:** empty workspace builds; CI green.

## Phase 1: Model, pipeline, markers

- [ ] `Document`, `Page`, `PageUnit`, `Image`, `DocumentMetadata`, `Error`, `Source`, `Request`,
      `PageSelection`, `Capabilities`, `Converter`.
- [ ] Marker renderer/parser. Golden tests: generate expected strings with Python
      `docler.markdown.create_page_break` (incl. a `name` with umlauts) and compare bytes.
- [ ] `pdf` helpers (lopdf): page count, metadata, slice to a page list, decrypt.
- [ ] Pipeline §5.1 steps 1–7, tested with a mock converter that: lacks native selection
      (→ slicing + renumbering), numbers `Sequential` with native selection (→ mapped through the
      resolved list), numbers wrongly (→ `Error::Contract`), returns a dangling image ref
      (→ `Error::Contract`) or an `https:` image / an image ref inside a code block (→ accepted).
      Out-of-range (`1-50` on 10 pages → `InvalidPageSelection`) and open-ended (`8-`) selections,
      for PDF (before conversion) and pptx (after).
- [ ] `Router` and `HybridPdf`-shaped mocks report per-MIME `capabilities` computed at runtime.
- [ ] `convert_many`, `convert_dir`, `Router` (mock-tested), `blocking::convert`.

**Exit:** contract tests pass without any real backend.

## Phase 2: Local backends

- [ ] `Unpdf`: per-page render, images per page, native selection + password.
- [ ] `PdfOxide`: per-page `to_markdown`, per-page images, `authenticate` for passwords.
- [ ] Turn the throwaway comparison (SPEC §6.1) into `examples/compare_pdf.rs` and re-run it
      with tuned options.
- [ ] `OcrClassifier` (pdf-inspector): per-page `needs_ocr` + reason; 0-based → 1-based at the
      boundary. Not a converter.
- [ ] `Undoc`: walk `sections`; slides/sheets with names; docx split at `Block::PageBreak`.
- [ ] `docler info` + `docler convert` in the CLI (enough to eyeball real output early).

**Exit:** `pdf_sample_page_nums.pdf` converted by both PDF backends gives the right page count,
and each page's content contains its printed page number; `--pages 2-3` yields pages 2 and 3.
The classifier flags every page of the scanned fixture and no page of `pdf_sample_page_nums.pdf`.
Office fixtures give the expected units, numbers and names.

## Phase 3: Remote backends, batch 1

- [ ] Shared HTTP layer: client, auth, polling (interval, backoff, overall timeout), retries on
      429/5xx honouring `Retry-After`, error mapping. Tested with `wiremock`.
- [ ] `Mistral` (incl. guaranteed file deletion on OCR error, tested), `AzureDocIntelligence`
      (parser tested against `azure-response.json`), `DoclingServe` (mock server).
- [ ] Before each: check the vendor's current API docs, fill its `## Specs` row.

**Exit:** wiremock tests for each, incl. a page selection and the image path.

## Phase 4: Remote backends, batch 2

- [ ] `DataLab`, `Upstage` (pipeline slicing + renumbering on a real sliced PDF), `LlamaParse`.
- [ ] Parsers tested against the recorded `datalab-`, `upstage-` and `llamaparse-response.json`.
      They cover full documents only: record one page-range response per backend with a real
      key (`#[ignore]` live test that writes the fixture) to fix its `Numbering`.

**Exit:** all six remote backends build alone (`--no-default-features --features X`) and pass
mock tests.

## Phase 5: Hybrid, config, CLI

- [ ] `HybridPdf` (classifier + `Unpdf` + mock OCR converter) on the scanned-page fixture: only
      that page goes to the OCR converter, numbers and image ids merge correctly; a page flagged
      `suspected_garbled_text` stays local with the default `ocr_reasons`.
- [ ] `ConverterConfig` + `build()` + `schemars`; round-trip tests; secrets never serialized.
- [ ] CLI: `converters`, `schema`, `-c config.json`, `--markers`, `--json`, `--export-dir`.

**Exit:** CLI smoke tests on local fixtures; hybrid test passes.

## Phase 6: Polish

- [ ] README with a backend table (unit, selection, images, remote, price).
- [ ] Live tests (`#[ignore]`, keyed on env vars) for each remote backend.
- [ ] Try embedding in `agentpool-rs` (attachment → markdown) to validate the API from a real
      caller before publishing 0.1.

---

## Later (v0.2+)

- `pdfboss-output` as a light text-only PDF backend (21 crates; no images).
- `anydoc` as a `PageUnit::Whole` backend for odt / rtf / epub / csv (no boundaries available).
- ODS/CSV sheet backend via `calamine` (real sheet boundaries; covers what markdownify adds).
- Chunkers that split on `Page` boundaries.
- HTTP/MCP server.
- Remote input (`opendal`: s3, gs, http).
- Local OCR (pdf-inspector `ocr` feature or kreuzberg) behind an explicit opt-in feature.
