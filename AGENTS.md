# AGENTS.md (`docler-rs`)

## Overview

`docler-rs` is a Rust workspace of local and remote document converters that turn documents into
Markdown **with real page / slide / sheet boundaries** (`Vec<Page>` + `PageUnit`), behind one
shared async `Converter` API and enforced core `pipeline`. See [SPEC.md](SPEC.md) and
[PLAN.md](PLAN.md) for the full design and roadmap.

## Layout

- `crates/docler/` — library crate (`model`, `error`, `converter`, `pipeline`, `pdf`, `markdown`,
  `route`, `blocking`, plus feature-gated `backends/{local,remote}`, `hybrid`, `config`).
- `crates/docler-cli/` — thin `docler` CLI binary.
- `tests/fixtures/` — sample PDFs, Office files, and recorded HTTP responses.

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
| Azure AI Document Intelligence | https://learn.microsoft.com/en-us/azure/ai-services/document-intelligence/prebuilt/layout | TBD (Phase 3) | `crates/docler/src/backends/remote/azure.rs` | same URL |
| Datalab Marker API | https://www.datalab.to/app/reference | TBD (Phase 4) | `crates/docler/src/backends/remote/datalab.rs` | https://www.datalab.to/openapi.json |
| docling-serve | https://github.com/docling-project/docling-serve/blob/main/docs/usage.md | TBD (Phase 3) | `crates/docler/src/backends/remote/docling_serve.rs` | https://github.com/docling-project/docling-serve/releases |
| LlamaParse | https://developers.llamaindex.ai/llamaparse/parse/ | TBD (Phase 4) | `crates/docler/src/backends/remote/llamaparse.rs` | same URL |
| Mistral OCR | https://docs.mistral.ai/api/endpoint/ocr | TBD (Phase 3) | `crates/docler/src/backends/remote/mistral.rs` | same URL |
| Upstage Document Parse | https://console.upstage.ai/api/document-digitization/document-parsing | TBD (Phase 4) | `crates/docler/src/backends/remote/upstage.rs` | same URL |
