//! What is filled in on a PDF form, by the names of its fields. The text of a page has none of it
//! (`PdfLayout`) or only the values where the form shows them (`Unpdf`), without the names and
//! without what an outdated appearance doesn't show.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object};

use crate::error::Result;
use crate::markdown::escape_internal_images;
use crate::pdf::load_pdf_mem;

/// Levels of a field, at most: the parents of a damaged one can be a circle.
const MAX_LEVELS: usize = 32;

/// Flags of a widget (`F`)
const HIDDEN: i64 = 1 << 1;
const NO_VIEW: i64 = 1 << 5;
/// Flags of a field (`Ff`)
const PASSWORD: i64 = 1 << 13;
const RADIO: i64 = 1 << 15;
const PUSH_BUTTON: i64 = 1 << 16;

/// The filled fields of each page that has some, as a Markdown list. Empty fields, boxes that
/// aren't ticked, signatures and what a viewer doesn't show are left out.
pub(super) fn filled_fields(data: &[u8], password: Option<&str>) -> Result<HashMap<u32, String>> {
    let doc = load_pdf_mem(data, password)?;
    let mut pages = HashMap::new();
    for (number, page) in doc.get_pages() {
        let annotations = doc
            .get_dictionary(page)
            .and_then(|page| page.get_deref(b"Annots", &doc))
            .and_then(Object::as_array);
        let mut lines: Vec<String> = Vec::new();
        let mut known = HashSet::new();
        for annotation in annotations.into_iter().flatten() {
            let widget = doc.dereference(annotation).map(|(_, object)| object);
            if let Ok(Object::Dictionary(widget)) = widget
                && let Some(line) = line(&doc, widget)
                && known.insert(line.clone())
            {
                lines.push(line);
            }
        }
        if !lines.is_empty() {
            pages.insert(number, escape_internal_images(lines.join("\n")));
        }
    }
    Ok(pages)
}

/// Add the list to the Markdown of its page.
pub(super) fn append_fields(markdown: &mut String, fields: &str) {
    if !markdown.is_empty() {
        markdown.push_str("\n\n");
    }
    markdown.push_str("**Form fields**\n\n");
    markdown.push_str(fields);
}

/// `- **name**: value` for a widget with a value.
fn line(doc: &Document, widget: &Dictionary) -> Option<String> {
    if widget.get_deref(b"Subtype", doc).ok()?.as_name().ok()? != b"Widget" {
        return None;
    }
    // The widget may be the field itself, or a kid of it, and a field inherits from its parents.
    let mut levels = vec![widget];
    while levels.len() < MAX_LEVELS
        && let Some(parent) = levels.last()
        && let Ok(Object::Dictionary(parent)) = parent.get_deref(b"Parent", doc)
    {
        levels.push(parent);
    }
    let inherited = |key: &[u8]| levels.iter().find_map(|dict| dict.get_deref(key, doc).ok());
    let flags = |flags: Option<&Object>| flags.and_then(|f| f.as_i64().ok()).unwrap_or(0);
    let widget_flags = flags(widget.get_deref(b"F", doc).ok());
    let field_flags = flags(inherited(b"Ff"));
    if widget_flags & (HIDDEN | NO_VIEW) != 0 {
        return None;
    }

    let value = match inherited(b"FT")?.as_name().ok()? {
        b"Tx" if field_flags & PASSWORD == 0 => text(inherited(b"V")?)?,
        b"Btn" if field_flags & PUSH_BUTTON == 0 => {
            let state = widget
                .get_deref(b"AS", doc)
                .ok()
                .or_else(|| inherited(b"V"));
            let state = state?.as_name().ok().filter(|state| *state != b"Off")?;
            if field_flags & RADIO == 0 {
                "[x]".to_owned()
            } else {
                escape(&String::from_utf8_lossy(state))
            }
        }
        b"Ch" => {
            let options = inherited(b"Opt").and_then(|options| options.as_array().ok());
            let shown = |value: &Object| {
                let value = text(value)?;
                let pairs = options.into_iter().flatten().filter_map(|option| {
                    let (_, option) = doc.dereference(option).ok()?;
                    option.as_array().ok()
                });
                let mut pairs = pairs.filter_map(|pair| Some((text(pair.first()?)?, pair.get(1)?)));
                let label = pairs.find(|(export, _)| *export == value);
                Some(label.and_then(|(_, label)| text(label)).unwrap_or(value))
            };
            match inherited(b"V")? {
                Object::Array(values) => {
                    let values: Vec<String> = values.iter().filter_map(shown).collect();
                    values.join(", ")
                }
                value => shown(value)?,
            }
        }
        _ => return None,
    };
    if value.is_empty() {
        return None;
    }

    // `TU` is the name for people
    let described = inherited(b"TU")
        .and_then(text)
        .filter(|name| !name.is_empty());
    let name = described.unwrap_or_else(|| {
        let parts = levels
            .iter()
            .rev()
            .filter_map(|dict| dict.get_deref(b"T", doc).ok());
        parts.filter_map(text).collect::<Vec<_>>().join(".")
    });
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(format!("- **{name}**: {value}"))
}

/// The text of a string, or of a stream for long ones, as Markdown in a list item.
fn text(object: &Object) -> Option<String> {
    let decoded = match object {
        Object::Stream(stream) => {
            let bytes = stream.get_plain_content().ok()?;
            lopdf::decode_text_string(&Object::string_literal(bytes)).ok()?
        }
        Object::String(bytes, _) => lopdf::decode_text_string(object)
            .unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned()),
        _ => return None,
    };
    let lines = decoded.split(['\r', '\n']).map(str::trim);
    let lines: Vec<String> = lines.filter(|line| !line.is_empty()).map(escape).collect();
    Some(lines.join("\n  "))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '`' | '<') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use lopdf::{EncryptionState, EncryptionVersion, Permissions, Stream, dictionary};

    use super::*;
    use crate::{Request, Source, convert};

    const PDF_MIME: &str = "application/pdf";

    fn string(text: &str) -> Object {
        Object::string_literal(text)
    }

    /// Two pages with a label; the second one has all kinds of fields.
    fn form() -> Document {
        let mut pdf = Document::with_version("1.5");
        let tree = pdf.new_object_id();
        let mut field = |dict: Dictionary| -> Object { pdf.add_object(dict).into() };
        let widget = || dictionary! { "Type" => "Annot", "Subtype" => "Widget" };
        let with = |mut dict: Dictionary, more: Dictionary| {
            dict.extend(&more);
            dict
        };

        let person = field(dictionary! { "T" => string("person") });
        let color = field(dictionary! {
            "FT" => "Btn", "Ff" => RADIO, "T" => string("color"), "V" => "Red",
        });
        let circle = field(dictionary! { "FT" => "Tx", "V" => string("x") });
        let plan = vec![
            Object::Array(vec![string("g"), string("Gold")]),
            Object::Array(vec![string("s"), string("Silver")]),
        ];
        let options = vec![string("a"), string("b"), string("c")];
        let mut annots = Vec::new();
        for more in [
            dictionary! {
                "FT" => "Tx", "T" => string("name"), "Parent" => person,
                "V" => Object::string_literal(b"\xFE\xFF\x00J\x00\xFC\x00r\x00g".to_vec()),
            },
            dictionary! {
                "FT" => "Tx", "T" => string("f1"), "TU" => string("Home  address"),
                "V" => string("*Main St* 1\r\nBerlin ![x](y.png)"),
            },
            dictionary! { "FT" => "Tx", "T" => string("empty"), "V" => string("") },
            dictionary! { "FT" => "Tx", "T" => string("unset") },
            dictionary! {
                "FT" => "Tx", "T" => string("pin"), "Ff" => PASSWORD, "V" => string("1234"),
            },
            dictionary! {
                "FT" => "Tx", "T" => string("internal"), "F" => HIDDEN, "V" => string("7"),
            },
            dictionary! { "FT" => "Btn", "T" => string("agree"), "V" => "Yes", "AS" => "Yes" },
            dictionary! { "FT" => "Btn", "T" => string("news"), "V" => "Off", "AS" => "Off" },
            dictionary! { "Parent" => color.clone(), "AS" => "Off" },
            dictionary! { "Parent" => color, "AS" => "Red" },
            dictionary! {
                "FT" => "Btn", "T" => string("send"), "Ff" => PUSH_BUTTON, "V" => "Yes",
            },
            dictionary! { "FT" => "Ch", "T" => string("plan"), "V" => string("g"), "Opt" => plan },
            dictionary! {
                "FT" => "Ch", "T" => string("several"), "Opt" => options,
                "V" => vec![string("a"), string("c")],
            },
            dictionary! { "T" => string("circle"), "Parent" => circle.clone() },
        ] {
            annots.push(field(with(widget(), more)));
        }
        let circle = circle.as_reference().unwrap();
        pdf.get_dictionary_mut(circle)
            .unwrap()
            .set("Parent", circle);

        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        };
        let mut kids: Vec<Object> = Vec::new();
        for annots in [Vec::new(), annots.clone()] {
            let text = b"BT /F1 12 Tf 72 700 Td (Label) Tj ET".to_vec();
            let content = pdf.add_object(Stream::new(dictionary! {}, text));
            let page = dictionary! {
                "Type" => "Page",
                "Parent" => tree,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font.clone() } },
                "Contents" => content,
                "Annots" => annots,
            };
            kids.push(pdf.add_object(page).into());
        }
        let pages = dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 };
        pdf.objects.insert(tree, pages.into());
        let catalog = pdf.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => tree,
            "AcroForm" => dictionary! { "Fields" => annots },
        });
        pdf.trailer.set("Root", catalog);
        pdf
    }

    fn saved(mut pdf: Document) -> Vec<u8> {
        let mut data = Vec::new();
        pdf.save_to(&mut data).unwrap();
        data
    }

    const FIELDS: &str = r"- **person.name**: Jürg
- **Home address**: \*Main St\* 1
  Berlin \![x](y.png)
- **agree**: [x]
- **color**: Red
- **plan**: Gold
- **several**: a, c
- **circle**: x";

    #[test]
    fn only_what_is_filled_in() {
        let fields = filled_fields(&saved(form()), None).unwrap();
        assert_eq!(fields.len(), 1);
        assert!(fields[&2].starts_with(FIELDS), "{}", fields[&2]);
    }

    #[cfg(feature = "unpdf")]
    #[tokio::test]
    async fn unpdf_puts_them_on_their_page() {
        let src = Source::from_bytes(saved(form()), PDF_MIME);
        let all = Request::default();
        let doc = convert(&crate::Unpdf, src.clone(), &all).await.unwrap();
        assert_eq!(doc.pages[0].markdown, "Label");
        let expected = format!("Label\n\n**Form fields**\n\n{FIELDS}");
        assert_eq!(doc.pages[1].markdown, expected);
        let first = Request::pages("1").unwrap();
        let doc = convert(&crate::Unpdf, src, &first).await.unwrap();
        assert_eq!(doc.pages.len(), 1);
        assert_eq!(doc.pages[0].markdown, "Label");
    }

    #[cfg(feature = "pdf-oxide")]
    #[tokio::test]
    async fn pdf_layout_puts_them_after_the_text() {
        let mut pdf = form();
        pdf.trailer.set("ID", vec![string("0123"), string("0123")]);
        let version = EncryptionVersion::V2 {
            document: &pdf,
            owner_password: "owner",
            user_password: "user",
            key_length: 128,
            permissions: Permissions::all(),
        };
        let state = EncryptionState::try_from(version).unwrap();
        pdf.encrypt(&state).unwrap();
        let src = Source::from_bytes(saved(pdf), PDF_MIME);
        for password in ["user", "owner"] {
            let req = Request::default().with_password(password);
            let doc = convert(&crate::PdfLayout, src.clone(), &req).await.unwrap();
            assert_eq!(doc.pages[0].markdown, "```text\nLabel\n```");
            let expected = format!("```text\nLabel\n```\n\n**Form fields**\n\n{FIELDS}");
            assert_eq!(doc.pages[1].markdown, expected);
        }
    }
}
