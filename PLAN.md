# `docler-rs` — Implementation Plan

Milestones for v0.1 (see `SPEC.md`). Each ends green on `mbx fmt --all --check`,
`mbx clippy --workspace --all-targets -- -D warnings` and `mbx test --workspace`.

Order: core contract first, then local backends (no network, real PDFs), then remote backends
one by one. The pipeline contract (SPEC §5.1) is the part every backend leans on, so it gets
tested with a mock converter before any real backend exists.

---

## Phase 0: Bootstrap

- [x] Workspace (`edition = "2024"`, `resolver = "3"`), crates `docler` and `docler-cli`.
- [x] Fixtures: copy `../docler/tests/resources/{pdf_sample,pdf_sample_page_nums}.pdf` and
      `../docler/tests/responses/{azure,datalab,llamaparse,upstage}-response.json` (all four are
      full-document responses for the 4-page / 2-page samples).
      Add small Office files (docx with a manual page break, 3-slide pptx, 2-sheet xlsx with a
      non-ASCII sheet name), an encrypted PDF and a PDF with one scanned page (for hybrid).
- [x] LICENSE (MIT), CI workflow modeled on `../agentpool-rs/.github/workflows/`, incl. a
      feature-matrix job.
- [x] `AGENTS.md` with the `## Specs` table (one row per remote API, filled when implemented).

**Exit:** empty workspace builds; CI green.

## Phase 1: Model, pipeline, markers

- [x] `Document`, `Page`, `PageUnit`, `Image`, `DocumentMetadata`, `Error`, `Source`, `Request`,
      `PageSelection`, `Capabilities`, `Converter`.
- [x] Marker renderer/parser. Golden tests: generate expected strings with Python
      `docler.markdown.create_page_break` (incl. a `name` with umlauts) and compare bytes.
- [x] `pdf` helpers (lopdf): page count, metadata, slice to a page list, decrypt.
- [x] Pipeline §5.1 steps 1–7, tested with a mock converter that: lacks native selection
      (→ slicing + renumbering), numbers `Sequential` with native selection (→ mapped through the
      resolved list), numbers wrongly (→ `Error::Contract`), returns a dangling image ref
      (→ `Error::Contract`) or an `https:` image / an image ref inside a code block (→ accepted).
      Out-of-range (`1-50` on 10 pages → `InvalidPageSelection`) and open-ended (`8-`) selections,
      for PDF (before conversion) and pptx (after).
- [x] `Router` and `HybridPdf`-shaped mocks report per-MIME `capabilities` computed at runtime.
- [x] `convert_many`, `convert_dir`, `Router` (mock-tested), `blocking::convert`.

**Exit:** contract tests pass without any real backend.

## Phase 2: Local backends

- [x] `Unpdf`: per-page render, images per page, native selection + password.
- [x] `PdfOxide`: per-page `to_markdown`, per-page images, `authenticate` for passwords.
- [~] ~~`examples/compare_pdf.rs`~~ dropped (2026-12-03): the comparison's results are recorded in
      SPEC §6.1; its corpus were private files, so a re-runnable example would need a new one.
- [x] `OcrClassifier` (pdf-inspector): per-page `needs_ocr` + reason; 0-based → 1-based at the
      boundary. Not a converter.
- [x] `Undoc`: walk `sections`; slides/sheets with names; docx split at `Block::PageBreak` and
      run-level `<w:br w:type="page"/>`.
- [x] `docler-rs info` + `docler-rs convert` in the CLI (enough to eyeball real output early).

**Exit:** `pdf_sample_page_nums.pdf` converted by both PDF backends gives the right page count,
and each page's content contains its printed page number; `--pages 2-3` yields pages 2 and 3.
The classifier flags every page of the scanned fixture and no page of `pdf_sample_page_nums.pdf`.
Office fixtures give the expected units, numbers and names.

## Phase 3: Remote backends, batch 1

- [x] Shared HTTP layer: client, auth, polling (interval, backoff, overall timeout), retries on
      429/5xx honouring `Retry-After` (idempotent GET/DELETE vs conservative POST), error mapping.
      Tested with `wiremock`.
- [x] `Mistral` (incl. RAII cancel guard + guaranteed file deletion on OCR error, tested),
      `AzureDocIntelligence` (parser tested against `azure-response.json`), `DoclingServe` (mock
      server).
- [x] Fill `## Specs` rows in `AGENTS.md`.

**Exit:** wiremock tests for each, incl. a page selection and the image path.

## Phase 4: Remote backends, batch 2

- [x] `DataLab`, `Upstage` (pipeline slicing + renumbering on a real sliced PDF), `LlamaParse`.
- [x] Parsers tested against the recorded `datalab-`, `upstage-` and `llamaparse-response.json`.
- [ ] Run live `#[ignore]` page-range tests (`crates/docler/tests/live_remote.rs`) with real API
      keys to confirm each vendor's live endpoint and numbering.

**Exit:** all six remote backends build alone (`--no-default-features --features X`) and pass
mock tests.

## Phase 5: Hybrid, config, CLI

- [x] `HybridPdf` (classifier + `Unpdf` + mock OCR converter) on the scanned-page fixture: only
      that page goes to the OCR converter, numbers and image ids merge correctly; a page flagged
      `suspected_garbled_text` stays local with the default `ocr_reasons`.
- [x] `ConverterConfig` + `build()` + `schemars` + `deny_unknown_fields`; round-trip tests;
      secrets never serialized; env keys refused for custom `base_url`.
- [x] CLI: `converters`, `schema`, `-c config.json`, `--markers`, `--json`, `--export-dir`.

**Exit:** CLI smoke tests on local fixtures; hybrid test passes.

## Phase 6: Polish

- [x] README with a backend table (unit, selection, images, remote, price).
- [x] Live tests (`#[ignore]`, keyed on env vars) for each remote backend, verifying page content
      against `Unpdf` ground truth.
- [ ] Try embedding in `agentpool-rs` (attachment → markdown) to validate the API from a real
      caller before publishing 0.1.

---

## Phase 7: Text formats (v0.3)

- [x] `Html` (`htmd`): one `Whole` page, title/author metadata, scripts/styles/head skipped.
- [x] `Text`: plain text and Markdown passthrough as one `Whole` page.
- [x] Shared: charset detection (BOM, MIME `charset`, HTML `<meta>`; never lossy) and image
      references kept within the pipeline contract (`data:` URIs extracted, relative targets as
      links).
- [x] Both in the default features, the CLI, the server's default allow-list and the Python
      config models.

## Phase 8: Spreadsheets (v0.4)

- [x] `Calamine`: ods/xlsx/xlsm/xlsb/xls, one `Sheet` page per sheet with names, hidden-sheet and
      sheet-type flags, anchored pictures.
- [x] `Csv`: CSV/TSV into one `Whole` table, delimiter configurable or detected.
- [x] Python config generator: string enums (`Literal` aliases) and nullable `$ref` fields.

## Phase 9: Layout text (v0.6)

- [x] `PdfLayout`: plain text with columns lined up by spaces, also for sideways pages.
- [x] `render_pages` / `docler-rs render`: a page or a region of it as an image, for forms and
  diagrams.
- [ ] Blocks with bounding boxes, only to know which region to render.
- [x] unpdf upgrade once [unpdf#46](https://github.com/iyulab/unpdf/issues/46) (slow transparent
  groups) is released (0.57.1). 0.57 fixed unpdf#45: `painted_images.rs` is gone.
- [ ] Report pdf_oxide's wrong rotation sign
  ([draft](docs/upstream/pdf_oxide-rotation-sign.md)), then drop our workaround.

## Phase 10: Local OCR

- [x] `Docling` (docling.rs), opt-in: layout, tables and OCR with local models; odt, rtf, epub, e-mail.
- [x] The command is `docler-rs` everywhere; `docler` is the Python docler's.
- [x] In the Python wheels, with ONNX Runtime from the extra `docling`; `docler-rs models download`.
- [x] Python `Converter.convert_many` / `convert_dir`.
- [x] A Docker image with the models (`-docling` tags), for OCR on a server.
- [ ] Route more of docling's formats. Its readers are not behind cargo features: with only `pdf`
  they are all compiled in, as plain parsers (models are only for PDF and images). Add to
  `FORMATS` in `docling.rs` what no other converter reads: odp/odg, LaTeX, AsciiDoc, MHTML,
  Visio, SVG, VTT, JATS/USPTO/XBRL XML. Not docx/pptx/xlsx/html/csv (undoc, calamine, html).
  Check where docling gives slide/page boundaries (odp/odg) instead of `PageUnit::Whole`.
- [ ] Measure docling without `pdf` (`default-features = false`, no ONNX Runtime): if it
  builds and its tree is acceptable, a light feature in the default build for those formats,
  so they need neither the `docling` feature nor the docling image.
- Not planned: docling's `asr` (audio/video, no pages), `vlm` (network; the remote backends
  cover it), `ner` (analysis, not conversion); `heif` only on demand.

## Later (v0.2+)

- `pdfboss-output` as a light text-only PDF backend (21 crates; no images).
- HTTP/MCP server.
- Remote input (`opendal`: s3, gs, http).
