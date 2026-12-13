# pdf_oxide: wrong rotation sign in y-down content

**Not reported yet** (2026-12-13). For https://github.com/yfedoseev/pdf_oxide/issues: their bug form
requires a report in your own words, not AI-generated, so use the text below as facts and rewrite
it. Check first that it still happens in the newest release.

Our workaround is `Flips` in `crates/docler/src/backends/local/pdf_layout.rs`; it can go once this
is fixed upstream.

## Draft

### Bug Description

`rotation_degrees` (and `matrix`) of characters and spans have the wrong direction when both the CTM and the text matrix mirror, i.e. when the content stream works with a y axis that points down. Text going up the page is reported as −90 instead of 90. Chrome/Skia and cairo write all their PDFs that way, so sideways text in them is affected. The character positions are right.

The text rendering matrix is `Tm × CTM` (ISO 32000-1, 9.4.4). `Matrix::multiply` documents `a.multiply(b)` as "a first, then b" for row vectors, so that is `text_matrix.multiply(&ctm)`, but `src/extractors/text.rs` has `ctm.multiply(&text_matrix)`: in `TjBuffer::new`, for the `TextChar`s, the inserted spaces and the spans. The two products only differ where the matrices don't commute, which is why ordinary text and text rotated by `Tm` alone are fine.

### Steps to Reproduce

Two one-page PDFs (`MediaBox [0 0 200 200]`, Helvetica as `/F`) with these contents. `Tm × CTM` is `[0 1 -1 0 100 50]` in both:

```
BT /F 12 Tf 0 1 -1 0 100 50 Tm (Up) Tj ET
```

```
q 0 1 1 0 0 0 cm BT /F 12 Tf 1 0 0 -1 50 100 Tm (Up) Tj ET Q
```

Call `extract_chars(0)` and `extract_spans(0)` on each.

### Expected Behavior

The same result for both: they render to identical pixels, and `pdftotext -bbox` gives the same word box for both.

### Actual Behavior

```
first:  'U' at (100.0, 50.0) rotation 90   matrix [0, 1, -1, 0, 100, 50]
first:  span "Up" rotation 90
second: 'U' at (100.0, 50.0) rotation -90  matrix [0, -1, 1, 0, 50, 100]
second: span "Up" rotation -90
```

The translation of the second matrix isn't a page position either: 50, 100 instead of 100, 50.

### PDF Information (if applicable)

Minimal reproducer: the two content streams above, written by hand. Any page printed by Chrome with `transform: rotate(-90deg)` text shows it too.

### Environment

- **OS**: Linux (Ubuntu)
- **pdf_oxide**: 0.3.78 and main (a79779d)
- **Language/binding**: Rust

---

Found while building a converter on `extract_chars`. I used Claude Code to track this down and write it up; the output above is from running the two files against main.

## Reproduction

```rust
// The same word, going up the page, written in two ways that paint the same thing.
use pdf_oxide::PdfDocument;

fn pdf(content: &str) -> Vec<u8> {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>".to_string(),
        format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out += &format!("{} 0 obj{object}endobj\n", i + 1);
    }
    let xref = out.len();
    out += "xref\n0 6\n0000000000 65535 f \n";
    for offset in offsets {
        out += &format!("{offset:010} 00000 n \n");
    }
    out += &format!("trailer<</Size 6/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF");
    out.into_bytes()
}

fn main() {
    // Tm x CTM is [0 1 -1 0 100 50] in both
    let plain = "BT /F 12 Tf 0 1 -1 0 100 50 Tm (Up) Tj ET";
    let flipped = "q 0 1 1 0 0 0 cm BT /F 12 Tf 1 0 0 -1 50 100 Tm (Up) Tj ET Q";
    for (name, content) in [("plain", plain), ("flipped", flipped)] {
        let doc = PdfDocument::from_bytes(pdf(content)).unwrap();
        for c in doc.extract_chars(0).unwrap() {
            println!(
                "{name}: {:?} at ({:.1}, {:.1}) rotation {} matrix {:?}",
                c.char, c.origin_x, c.origin_y, c.rotation_degrees, c.matrix
            );
        }
        for s in doc.extract_spans(0).unwrap() {
            println!("{name}: span {:?} rotation {}", s.text, s.rotation_degrees);
        }
    }
}
```
