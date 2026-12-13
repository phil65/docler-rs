# Converters

| You have | Use |
|---|---|
| a PDF with text | `unpdf` |
| tables, invoices, statements as PDF | `pdf_layout` |
| a PDF with some scanned pages | `hybrid`: only those go to an OCR service |
| scans and images | one of the remote converters |
| Word, PowerPoint, Excel | `undoc` |
| spreadsheets, also ods, xlsb, xlsm | `calamine` |
| CSV, HTML, text | `csv`, `html`, `text` |
| all of these | a `router`, see [Configuration](configuration.md#one-configuration-for-all-files) |

`docler info file.pdf` tells which pages of a PDF need OCR, and `docler converters` lists the file types of
each converter. In a configuration and on the command line, the names are the ones in this table; below, they are those of
the Rust types.

--8<-- "README.md:backends"
