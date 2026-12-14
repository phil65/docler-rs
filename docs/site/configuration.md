# Configuration

A configuration is a JSON object with a `type`. It is the same in a file for the command line
(`docler-rs convert scan.pdf -c mistral.json`), in the `converter` field of the [HTTP API](http.md), and as a
dict in [Python](python.md). Unknown fields are an error. `docler-rs schema` prints the JSON Schema.

## One configuration for all files

```json
{
  "type": "router",
  "routes": [
    {"pattern": "*", "converter": {"type": "unpdf"}},
    {"pattern": "*", "converter": {"type": "undoc"}},
    {"pattern": "*", "converter": {"type": "calamine"}},
    {"pattern": "*", "converter": {"type": "html"}},
    {"pattern": "*", "converter": {"type": "csv"}},
    {"pattern": "*", "converter": {"type": "text"}}
  ]
}
```

The first route is used whose pattern fits and whose converter can read the file: here `unpdf` takes PDF,
`undoc` Office files, and `calamine` the spreadsheets that `undoc` cannot read. A pattern such as
`application/pdf` or `image/*` limits a route to some MIME types. These converters are all local and need no API
key.

## OCR only for scanned pages

```json
{
  "type": "hybrid",
  "text": {"type": "unpdf"},
  "ocr": {"type": "mistral"}
}
```

In the router above, this can take the place of `unpdf`. `ocr_reasons` (default `["scanned"]`) says
for which findings of the classifier a page goes to the OCR service; see the note on
[Converters](converters.md).

## API keys

--8<-- "README.md:env"

`docling_serve` takes its address from the configuration (`endpoint`), not from the environment. For
the others, `api_key` in the configuration comes before the variable. The key in the variable is not sent to
another `base_url`: give `api_key` with it. On the HTTP server, clients cannot set `base_url` or `endpoint`.

## Options

`unpdf`, `pdf_oxide`, `pdf_layout`, `undoc`, `html`, `text` and `calamine` have none.

| Type | Option | Default | |
|---|---|---|---|
| `csv` | `delimiter` | detected | `comma`, `semicolon`, `tab`, `pipe` |
| `docling` | `do_ocr`, `do_table_structure` | `true` | |
| | `force_ocr` | `false` | OCR on every PDF page, even with a text layer |
| `mistral` | `model` | `mistral-ocr-latest` | |
| | `image_min_size` | | smallest image to extract, in pixels |
| `datalab` | `use_llm` | `false` | more accurate, at twice the price |
| | `force_ocr` | `false` | OCR on every page |
| | `disable_image_extraction` | `false` | |
| `llamaparse` | `tier` | | `cost_effective`, `agentic`, `agentic_plus` |
| | `parse_mode` | | older setting, used without `tier` |
| | `adaptive_long_table` | `true` | |
| | `continuous_mode` | `true` | merge tables across pages, with a `tier` |
| | `html_tables` | `false` | tables as HTML |
| | `disable_ocr` | `false` | no OCR of images in the document |
| `upstage` | `model` | `document-parse` | |
| | `ocr` | `auto` | or `force` |
| | `chart_recognition` | `true` | |
| `azure` | `endpoint` | from the environment | |
| | `model` | `prebuilt-layout` | |
| | `api_version` | `2024-11-30` | |
| | `features` | `[]` | add-ons such as `formulas`, `barcodes`, `ocrHighResolution` |
| `docling_serve` | `endpoint` | `http://localhost:5001` | |
| | `ocr_engine` | | |
| | `do_ocr`, `do_table_structure` | `true` | |
| | `image_export_mode` | | |

All remote converters take `api_key`; `mistral`, `datalab`, `llamaparse` and `upstage` also take `base_url`.
