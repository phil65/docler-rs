# Converters

| You have | Use |
|---|---|
| a PDF with text | `unpdf` |
| tables, invoices, statements as PDF | `pdf_layout` |
| a PDF with some scanned pages | `hybrid`: only those go to an OCR service |
| scans and images | one of the remote converters, or [`docling`](#local-ocr-with-docling) on your machine |
| odt, rtf, epub, eml, msg | [`docling`](#local-ocr-with-docling) |
| Word, PowerPoint, Excel | `undoc` |
| spreadsheets, also ods, xlsb, xlsm | `calamine` |
| CSV, HTML, text | `csv`, `html`, `text` |
| all of these | a `router`, see [Configuration](configuration.md#one-configuration-for-all-files) |

`docler-rs info file.pdf` tells which pages of a PDF need OCR, and `docler-rs converters` lists the file types of
each converter. In a configuration and on the command line, the names are the ones in this table; below, they are those of
the Rust types.

--8<-- "README.md:backends"

## Local OCR with docling

The `docling` converter is not in the Python package or the Docker image. Build the command line with it,
and download the models (about 700 MB) once:

```bash
cargo install --git https://github.com/phil65/docler-rs docler-cli --features docling

mkdir -p ~/.local/share/docling && cd ~/.local/share/docling
curl -fsSL https://raw.githubusercontent.com/docling-project/docling.rs/master/scripts/install/download_dependencies.sh | sh
export DOCLING_RS_MODELS_DIR=~/.local/share/docling/.models

docler-rs convert scan.pdf -c docling
```

Without the models, PDFs and images are an error; odt, rtf, epub and e-mails need none.

For a PDF with some scanned pages, let `hybrid` send it only those:

```json
{"type": "hybrid", "text": {"type": "unpdf"}, "ocr": {"type": "docling"}}
```

`docler-rs serve` allows it with `DOCLER_API_CONVERTERS=unpdf,undoc,html,text,hybrid,docling`.
`DOCLING_RS_OCR_SESSIONS=2` lowers the memory for scans and takes longer.
