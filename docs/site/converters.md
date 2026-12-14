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

The `docling` converter needs ONNX Runtime and its models (about 480 MB), which are downloaded once:

=== "Python"

    ```bash
    pip install "docler-rs[docling]"
    docler-rs models download
    ```

    The extra installs `onnxruntime`, which has no packages yet for CPython 3.15, for Macs with Intel
    processors, and for free-threaded Python on macOS and Windows.

=== "Rust"

    ```bash
    cargo install --git https://github.com/phil65/docler-rs docler-cli --features docling
    docler-rs models download
    ```

    ONNX Runtime is in the binary. As a library, the feature `docling-dynamic` loads it from
    `ORT_DYLIB_PATH` instead. A program of your own has to set `DOCLING_RS_MODELS_DIR`, for example to
    `docler::docling_models_dir()`, before it starts threads.

Then `docler-rs convert scan.pdf -c docling`, or `{"type": "docling"}` as the configuration. Without the models,
PDFs and images are an error; odt, rtf, epub and e-mails need none.

The models go to `docler-rs/docling-models` in your cache folder (`~/.cache` on Linux and macOS). For another
place, set `DOCLING_RS_MODELS_DIR` for the download and for the conversions. They are the models of
[docling.rs](https://github.com/docling-project/docling.rs), checked against fixed checksums; `MODELS_NOTICE.md` next
to them has their licenses.

With Docker, use the image `docler-api:latest-docling`, which has the models (see [HTTP API & Docker](http.md)).

For a PDF with some scanned pages, let `hybrid` send it only those:

```json
{"type": "hybrid", "text": {"type": "unpdf"}, "ocr": {"type": "docling"}}
```

`docler-rs serve` allows it with `DOCLER_API_CONVERTERS=default,docling`.
`DOCLING_RS_OCR_SESSIONS=2` lowers the memory for scans and takes longer.
