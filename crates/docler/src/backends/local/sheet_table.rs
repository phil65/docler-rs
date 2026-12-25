//! Markdown tables for spreadsheet-like sources ([`crate::Calamine`], [`crate::Csv`]).

/// Render `rows` as a GitHub-flavored Markdown table, the first non-empty row as the header.
///
/// Rows whose cells are all blank are dropped, shorter rows are padded to the widest one, and
/// cell text is escaped so it cannot break the table (`|`, `\`, line breaks). Returns an empty
/// string when no row has content.
pub(crate) fn render_table(rows: &[Vec<String>]) -> String {
    let rows: Vec<&Vec<String>> = rows
        .iter()
        .filter(|row| row.iter().any(|cell| !cell.trim().is_empty()))
        .collect();
    let width = rows.iter().map(|row| row.len()).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }

    let mut out = String::new();
    for (i, row) in rows.iter().enumerate() {
        out.push('|');
        for col in 0..width {
            out.push(' ');
            out.push_str(&escape_cell(row.get(col).map_or("", String::as_str)));
            out.push_str(" |");
        }
        out.push('\n');
        if i == 0 {
            out.push('|');
            for _ in 0..width {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Escape one cell for a Markdown table row.
fn escape_cell(cell: &str) -> String {
    let cell = cell.trim();
    let mut out = String::with_capacity(cell.len());
    let mut chars = cell.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            // Not an image: the file has none under this name
            '!' if chars.peek() == Some(&'[') => out.push_str("\\!"),
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push_str("<br>");
                }
            }
            '\n' => out.push_str("<br>"),
            _ => out.push(c),
        }
    }
    out
}

/// Format a number like a spreadsheet's "General" format: at most 15 significant digits, no
/// trailing zeros, integers without a decimal point, and scientific notation for very large or
/// very small magnitudes.
#[cfg_attr(not(feature = "calamine"), allow(dead_code))]
pub(crate) fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let magnitude = value.abs();
    if !(1e-9..1e15).contains(&magnitude) {
        let formatted = format!("{value:.14e}");
        let (mantissa, exponent) = formatted
            .split_once('e')
            .unwrap_or((formatted.as_str(), "0"));
        return format!("{}E{exponent}", trim_fraction(mantissa));
    }
    // Digits after the decimal point that keep 15 significant digits.
    #[allow(clippy::cast_possible_truncation)]
    let int_digits = magnitude.log10().floor() as i32 + 1;
    let decimals = usize::try_from((15 - int_digits).max(0)).unwrap_or(0);
    trim_fraction(&format!("{value:.decimals$}")).to_owned()
}

fn trim_fraction(number: &str) -> &str {
    if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(data: &[&[&str]]) -> Vec<Vec<String>> {
        data.iter()
            .map(|row| row.iter().map(|&c| c.to_owned()).collect())
            .collect()
    }

    #[test]
    fn renders_header_separator_and_padded_rows() {
        let table = render_table(&rows(&[
            &["A", "B", "C"],
            &["1"],
            &["", "", ""],
            &["x", "y"],
        ]));
        assert_eq!(
            table,
            "| A | B | C |\n| --- | --- | --- |\n| 1 |  |  |\n| x | y |  |"
        );
    }

    #[test]
    fn leading_blank_rows_do_not_become_the_header() {
        let table = render_table(&rows(&[&["", " "], &["Name", "Value"], &["a", "1"]]));
        assert!(
            table.starts_with("| Name | Value |\n| --- | --- |"),
            "{table}"
        );
    }

    #[test]
    fn escapes_cells() {
        let table = render_table(&rows(&[&["a|b", "C:\\dir", "line1\r\nline2\nline3"]]));
        assert_eq!(
            table,
            "| a\\|b | C:\\\\dir | line1<br>line2<br>line3 |\n| --- | --- | --- |"
        );
        let table = render_table(&rows(&[&[
            "see ![shot](shot.png)!",
            "[a](b.html) \\![c](d)",
        ]]));
        assert!(
            table.starts_with(r"| see \![shot](shot.png)! | [a](b.html) \\\![c](d) |"),
            "{table}"
        );
    }

    #[test]
    fn empty_input_renders_nothing() {
        assert_eq!(render_table(&[]), "");
        assert_eq!(render_table(&rows(&[&["", ""]])), "");
    }

    #[test]
    fn numbers_like_general_format() {
        assert_eq!(format_number(3.0), "3");
        assert_eq!(format_number(-42.0), "-42");
        assert_eq!(format_number(9.99), "9.99");
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(1.0 / 3.0), "0.333333333333333");
        assert_eq!(format_number(123_456.789), "123456.789");
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(1e20), "1E20");
        assert_eq!(format_number(1.5e-12), "1.5E-12");
        assert_eq!(format_number(999_999_999_999_999.0), "999999999999999");
    }
}
