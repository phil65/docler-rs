# Python

```bash
pip install docler-rs   # or: uv add docler-rs
```

CPython 3.14 or newer. The package also has the [command line](cli.md). For OCR on your machine, install
`docler-rs[docling]`, see [Local OCR with docling](converters.md#local-ocr-with-docling).

--8<-- "crates/docler-py/README.md:quickstart"

## Arguments

`convert(source, converter=None)` uses `unpdf` if no converter is given, which only reads PDF.
[Configuration](configuration.md) has the others, and one configuration for all files. `convert` and
`Converter.convert` take the same arguments:

| Argument | |
|---|---|
| `pages` | `"1-5,7,10-"` |
| `password` | of an encrypted PDF |
| `languages` | list of languages for the OCR, where the service takes them |
| `images` | `False`: don't extract images |
| `mime_type`, `filename` | what `bytes` are, when the content does not show it |

`render_pages` takes `region` (`left, top, right, bottom` as fractions of the page), `dpi` (default 150),
`max_size` (pixels of the longer side), `timeout` (seconds for each page, default 30) and `password`. `converters()` lists the converters, and
`config_schema()` is the JSON Schema of their configuration.

The result is described in [Pages and images](pages.md).

## Many files

--8<-- "crates/docler-py/README.md:batch"

Both take `concurrency` (default 4), `pages`, `languages` and `images`. `convert_dir` leaves out hidden files and,
in a git repository, ignored ones.

## Typed configuration

--8<-- "crates/docler-py/README.md:typed"

## Errors

--8<-- "crates/docler-py/README.md:errors"
