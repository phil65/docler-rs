# Rust

```bash
cargo add docler --git https://github.com/phil65/docler-rs
cargo add tokio --features macros,rt-multi-thread
```

The crate is not on crates.io. Each [converter](converters.md) is a Cargo feature, with the local ones for
Office, spreadsheets, HTML, text and (with `unpdf`) PDF on by default. `--features remote,hybrid` adds the OCR
services, `all` everything.

--8<-- "README.md:rust"

## More

| | |
|---|---|
| `convert_many` | several sources at once; yields each result as it is done |
| `convert_dir` | a folder; skips what `.gitignore` names and what the converter cannot read |
| `render_pages` | PDF pages as PNG (feature `render`) |
| `blocking::convert` | without a Tokio runtime |
| `Converter` | implement it to add your own converter; `convert` applies the same checks to it |

The full API reference is [here](https://phil65.github.io/docler-rs/rust/docler/).
