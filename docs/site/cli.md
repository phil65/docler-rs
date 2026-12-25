# Command line

`uvx docler-rs` runs the command line without installing it. `pip install docler-rs` installs it as
`docler-rs`. The Rust build also has `serve`, the [HTTP server](http.md):

```bash
cargo install --git https://github.com/phil65/docler-rs docler-cli
```

--8<-- "README.md:cli"

## Options

`docler-rs convert FILE...`

| Option | |
|---|---|
| `-c`, `--converter` | name of a [converter](converters.md), or a JSON file with a [configuration](configuration.md). The default is `unpdf`, which only reads PDF. |
| `--pages` | `1-3,5,8-` |
| `--password` | of an encrypted PDF |
| `--no-images` | don't extract images |
| `-o`, `--output FILE` | instead of stdout |
| `--export-dir DIR` | write `document.md` and the images; with several files, one folder for each |
| `--markers` | [page markers](pages.md#markers-in-markdown): `docler` (default), `comment` or `none` |
| `--json` | the pages, images and metadata as JSON instead of Markdown |

If one of several files fails, the others are converted and written all the same. The error is on stderr and the
exit code is 1. With `-o all.md`, an `all.md` that is there already is kept then, and the result is in
`all.partial.md`. After a wrong API key, or if the server can't be reached, the remaining files are not tried.

`docler-rs render FILE`

| Option | |
|---|---|
| `--pages` | required |
| `--region` | `left,top,right,bottom` as fractions of the page; `0,0.5,1,1` is the lower half |
| `--dpi` | default 150 |
| `--max-size` | most pixels of the longer side |
| `--timeout` | most seconds for each page, default 30 |
| `--password` | of an encrypted PDF |
| `-o`, `--output-dir DIR` | default: the current folder; the files are named `<file>-p<page>.png` |

`docler-rs models download` gets the models of the [`docling`](converters.md#local-ocr-with-docling) converter;
`--dir` sets the folder.

The exit code is 0 on success, 1 when a command fails, and 2 for wrong arguments.
