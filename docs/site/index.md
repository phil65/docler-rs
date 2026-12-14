# docler-rs

Converts PDF, Office documents, spreadsheets, CSV, HTML, text and images to Markdown, with the pages,
slides and sheets of the source as separate pieces. Files that contain text are converted on your machine, scans by
an OCR service of your choice or, opt-in, by [docling](converters.md#local-ocr-with-docling). Written in Rust; there is a Python package, a command line tool and an HTTP
server.

=== "Python"

    ```bash
    pip install docler-rs   # CPython 3.14+
    ```

=== "Command line"

    ```bash
    uvx docler-rs convert report.pdf
    ```

    This runs the Python package without installing it. `pip install docler-rs` (or `uv tool install`) puts
    the command `docler-rs` on your `PATH`.

=== "HTTP API"

    ```bash
    docker run -p 8000:8000 -e DOCLER_API_TOKEN=change-me ghcr.io/phil65/docler-rs/docler-api:latest
    ```

=== "Rust"

    ```bash
    cargo add docler --git https://github.com/phil65/docler-rs
    ```

| Page | |
|---|---|
| [Python](python.md), [Command line](cli.md), [HTTP API](http.md), [Rust](rust-library.md) | how to call it |
| [Converters](converters.md) | which one for which file, what the remote ones cost |
| [Configuration](configuration.md) | every option, API keys, one configuration for all file types |
| [Pages and images](pages.md) | what you get back, and page markers in Markdown |

## How it works

--8<-- "README.md:features"
