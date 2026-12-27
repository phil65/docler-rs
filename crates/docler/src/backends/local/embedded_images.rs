//! Image references in Markdown that came from a text-based source (HTML, Markdown, plain text).
//!
//! The pipeline accepts an image reference without a URL scheme only if it names an extracted
//! [`Image`]. Text-based sources point at files docler never receives (`logo.png`,
//! `/img/a.png`), so [`localize_images`] rewrites every image reference:
//!
//! - `data:image/...;base64,...` URIs become extracted images (`img-N.ext`), or, when images are
//!   not wanted, their alt text.
//! - References without a scheme become links (`[logo](<logo.png>)`): the target stays visible
//!   and the contract holds. Inside a link they become their alt text, since the link already
//!   has a target.
//! - References with any other scheme (`https:`, a non-base64 `data:` URI) stay as they are.

use std::ops::Range;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::model::Image;

/// Markdown whose image references all satisfy the pipeline contract, plus the images it
/// extracted from `data:` URIs.
#[cfg(any(feature = "html", feature = "text", test))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Localized {
    pub markdown: String,
    pub images: Vec<Image>,
}

/// One image reference found in the Markdown source.
struct ImageRef {
    span: Range<usize>,
    dest: String,
    title: String,
    alt: String,
    in_link: bool,
    in_image: bool,
    children: Vec<ImageRef>,
}

/// Rewrite the image references of `markdown` (see the module docs). Extracted images belong to
/// `page` and are numbered `img-0`, `img-1`, ... in document order.
#[cfg(any(feature = "html", feature = "text", test))]
pub(crate) fn localize_images(markdown: &str, page: u32, extract: bool) -> Localized {
    let mut images = Vec::new();
    Localized {
        markdown: localize_images_into(markdown, page, extract, &mut images),
        images,
    }
}

/// [`localize_images`] for one page of several: the extracted images are added to `images`, and
/// numbered after the ones it has.
pub(crate) fn localize_images_into(
    markdown: &str,
    page: u32,
    extract: bool,
    images: &mut Vec<Image>,
) -> String {
    let refs = find_image_refs(markdown);
    let mut edits = Vec::new();
    collect_edits(&refs, page, extract, images, &mut edits);
    if edits.is_empty() {
        return markdown.to_owned();
    }

    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0;
    for (span, replacement) in edits {
        out.push_str(&markdown[cursor..span.start]);
        if replacement.starts_with('[') && ends_with_bang(&out) {
            // Together they would be an image again
            out.insert(out.len() - 1, '\\');
        }
        out.push_str(&replacement);
        cursor = span.end;
    }
    out.push_str(&markdown[cursor..]);
    out
}

/// Collect non-overlapping replacement edits in source order. When an outer image is kept (e.g. an
/// `https:` URL), still inspect its nested images so no relative image reference survives in its
/// alt text.
fn collect_edits(
    refs: &[ImageRef],
    page: u32,
    extract: bool,
    images: &mut Vec<Image>,
    edits: &mut Vec<(Range<usize>, String)>,
) {
    for image_ref in refs {
        if let Some(replacement) = replacement_for(image_ref, page, extract, images) {
            edits.push((image_ref.span.clone(), replacement));
        } else {
            collect_edits(&image_ref.children, page, extract, images, edits);
        }
    }
}

/// Whether `markdown` ends with a `!` that is not escaped.
fn ends_with_bang(markdown: &str) -> bool {
    markdown.strip_suffix('!').is_some_and(|before| {
        let backslashes = before.len() - before.trim_end_matches('\\').len();
        backslashes.is_multiple_of(2)
    })
}

/// The text replacing `image_ref`, or `None` to keep it unchanged.
fn replacement_for(
    image_ref: &ImageRef,
    page: u32,
    extract: bool,
    images: &mut Vec<Image>,
) -> Option<String> {
    if let Some((mime_type, data)) = parse_base64_image_uri(&image_ref.dest) {
        if !extract || image_ref.in_link || image_ref.in_image {
            return Some(escape_text(&image_ref.alt));
        }
        let id = format!("img-{}", images.len());
        let alt = if image_ref.alt.trim().is_empty() {
            id.clone()
        } else {
            image_ref.alt.clone()
        };
        let image = Image {
            id,
            page: Some(page),
            mime_type,
            data,
            description: None,
        };
        let replacement = format!("![{}]({})", escape_text(&alt), image.filename());
        images.push(image);
        return Some(replacement);
    }
    if has_url_scheme(&image_ref.dest) {
        return None;
    }
    if image_ref.in_link || image_ref.in_image {
        return Some(escape_text(&image_ref.alt));
    }
    let text = if image_ref.alt.trim().is_empty() {
        image_ref.dest.as_str()
    } else {
        image_ref.alt.as_str()
    };
    let title = if image_ref.title.is_empty() {
        String::new()
    } else {
        format!(" \"{}\"", escape_title(&image_ref.title))
    };
    Some(format!(
        "[{}](<{}>{title})",
        escape_text(text),
        escape_angle_destination(&image_ref.dest)
    ))
}

/// The image references of `markdown` as a forest in source order, with nested images attached as
/// `children` of their enclosing image. Uses the same parser options as the pipeline's contract
/// check, so both see the same images.
fn find_image_refs(markdown: &str) -> Vec<ImageRef> {
    let mut roots: Vec<ImageRef> = Vec::new();
    let mut stack: Vec<ImageRef> = Vec::new();
    let mut link_depth = 0usize;
    for (event, range) in Parser::new(markdown).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. }) => link_depth += 1,
            Event::End(TagEnd::Link) => link_depth = link_depth.saturating_sub(1),
            Event::Start(Tag::Image {
                dest_url, title, ..
            }) => {
                stack.push(ImageRef {
                    span: range,
                    dest: dest_url.into_string(),
                    title: title.into_string(),
                    alt: String::new(),
                    in_link: link_depth > 0,
                    in_image: !stack.is_empty(),
                    children: Vec::new(),
                });
            }
            Event::End(TagEnd::Image) => {
                if let Some(finished) = stack.pop() {
                    if let Some(parent) = stack.last_mut() {
                        parent.alt.push_str(&finished.alt);
                        parent.children.push(finished);
                    } else {
                        roots.push(finished);
                    }
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some(current) = stack.last_mut() {
                    current.alt.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(current) = stack.last_mut() {
                    current.alt.push(' ');
                }
            }
            _ => {}
        }
    }
    while let Some(finished) = stack.pop() {
        if let Some(parent) = stack.last_mut() {
            parent.alt.push_str(&finished.alt);
            parent.children.push(finished);
        } else {
            roots.push(finished);
        }
    }
    roots
}

/// `(mime_type, bytes)` of a `data:image/<subtype>[;params];base64,<data>` URI.
fn parse_base64_image_uri(dest: &str) -> Option<(String, Bytes)> {
    let (scheme, rest) = dest.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("data") {
        return None;
    }
    let (header, payload) = rest.split_once(',')?;
    let mut params = header.split(';');
    let mime_type = params.next()?.trim().to_ascii_lowercase();
    if !mime_type.starts_with("image/") || mime_type.len() == "image/".len() {
        return None;
    }
    if !params.any(|p| p.trim().eq_ignore_ascii_case("base64")) {
        return None;
    }
    let compact: String = payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    match BASE64.decode(compact.as_bytes()) {
        Ok(data) if !data.is_empty() => Some((mime_type, Bytes::from(data))),
        Ok(_) => None,
        Err(err) => {
            tracing::debug!(%err, "keeping data URI image whose base64 payload does not decode");
            None
        }
    }
}

/// RFC 3986 scheme check (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":"`), the same rule the
/// pipeline uses to tell internal image references from URLs.
fn has_url_scheme(s: &str) -> bool {
    let Some((scheme, _)) = s.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Escape text so it reads back literally as Markdown inline content (link text or plain text).
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>' | '!' | '&' => {
                out.push('\\');
                out.push(c);
            }
            '\n' | '\r' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

/// Escape a link destination for the `<...>` form (no line breaks, `<`/`>`/`\` escaped).
fn escape_angle_destination(dest: &str) -> String {
    let mut out = String::with_capacity(dest.len());
    for c in dest.chars() {
        match c {
            '\\' | '<' | '>' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape a link title for the `"..."` form.
fn escape_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    for c in title.chars() {
        if matches!(c, '\\' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::extract_internal_image_targets;

    /// A 1x1 transparent PNG.
    const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    fn assert_contract_holds(localized: &Localized) {
        let names: Vec<String> = localized.images.iter().map(Image::filename).collect();
        for target in extract_internal_image_targets(&localized.markdown) {
            assert!(
                names.contains(&target),
                "dangling `{target}` in {:?}",
                localized.markdown
            );
        }
    }

    #[test]
    fn markdown_without_images_is_unchanged() {
        let md = "# Title\n\nSome *text* and a [link](page.html).";
        let out = localize_images(md, 1, true);
        assert_eq!(out.markdown, md);
        assert!(out.images.is_empty());
    }

    #[test]
    fn data_uri_becomes_extracted_image() {
        let md = format!("Before ![dot](data:image/png;base64,{PNG_B64}) after");
        let out = localize_images(&md, 1, true);
        assert_eq!(out.markdown, "Before ![dot](img-0.png) after");
        assert_eq!(out.images.len(), 1);
        let image = &out.images[0];
        assert_eq!(image.id, "img-0");
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.page, Some(1));
        assert!(image.data.starts_with(b"\x89PNG"));
        assert_contract_holds(&out);
    }

    #[test]
    fn data_uri_without_alt_uses_the_image_id() {
        let md =
            format!("![](data:image/png;base64,{PNG_B64})![](DATA:Image/PNG;base64,{PNG_B64})");
        let out = localize_images(&md, 1, true);
        assert_eq!(out.markdown, "![img-0](img-0.png)![img-1](img-1.png)");
        assert_eq!(out.images.len(), 2);
        assert_contract_holds(&out);
    }

    #[test]
    fn data_uri_without_extraction_becomes_alt_text() {
        let md = format!("A ![a [dot]](data:image/png;base64,{PNG_B64}) B");
        let out = localize_images(&md, 1, false);
        assert_eq!(out.markdown, r"A a \[dot\] B");
        assert!(out.images.is_empty());
    }

    #[test]
    fn relative_references_become_links() {
        let md = "![Logo](logo.png) ![](</img/a b.png> \"Title \\\"q\\\"\") ![x][ref]\n\n[ref]: ../x.png";
        let out = localize_images(md, 1, true);
        assert_eq!(
            out.markdown,
            "[Logo](<logo.png>) [/img/a b.png](</img/a b.png> \"Title \\\"q\\\"\") [x](<../x.png>)\n\n[ref]: ../x.png"
        );
        assert!(out.images.is_empty());
        assert_contract_holds(&out);
    }

    #[test]
    fn a_link_after_an_exclamation_mark_is_no_image() {
        for (md, expected) in [
            ("Wow!![logo](logo.png)", r"Wow\![logo](<logo.png>)"),
            ("Wow! ![logo](logo.png)", "Wow! [logo](<logo.png>)"),
            (r"Wow\!![logo](logo.png)", r"Wow\![logo](<logo.png>)"),
            (r"Wow\\!![logo](logo.png)", r"Wow\\\![logo](<logo.png>)"),
            ("!![a](a.png)!![b](b.png)", r"\![a](<a.png>)\![b](<b.png>)"),
        ] {
            let out = localize_images(md, 1, true);
            assert_eq!(out.markdown, expected);
            assert_contract_holds(&out);
        }
    }

    #[test]
    fn images_inside_links_become_alt_text() {
        let md = "[![build status](badge.svg)](https://ci.example.org)";
        let out = localize_images(md, 1, true);
        assert_eq!(out.markdown, "[build status](https://ci.example.org)");
        assert_contract_holds(&out);
    }

    #[test]
    fn urls_and_non_base64_data_uris_are_kept() {
        let md = "![a](https://example.org/a.png) ![b](data:image/svg+xml,%3Csvg%3E) ![c](data:image/png;base64,***)";
        let out = localize_images(md, 1, true);
        assert_eq!(out.markdown, md);
        assert!(out.images.is_empty());
        assert_contract_holds(&out);
    }

    #[test]
    fn images_in_code_are_not_touched() {
        let md = "`![a](a.png)`\n\n```\n![b](b.png)\n```\n";
        let out = localize_images(md, 1, true);
        assert_eq!(out.markdown, md);
    }

    #[test]
    fn whitespace_in_base64_payload_is_ignored() {
        let (first, second) = PNG_B64.split_at(20);
        // Only the `<...>` destination form may contain spaces.
        let md = format!("![](<data:image/png;base64,{first} {second}>)");
        let out = localize_images(&md, 1, true);
        assert_eq!(out.markdown, "![img-0](img-0.png)");
        assert_eq!(out.images.len(), 1);
    }

    #[test]
    fn relative_image_nested_inside_url_image_is_localized() {
        for (md, expected) in [
            (
                "![![inner](bad.png)](https://example.com/outer.png)",
                "![inner](https://example.com/outer.png)",
            ),
            (
                "![![![deep](bad.png)](https://example.com/mid.png)](https://example.com/outer.png)",
                "![![deep](https://example.com/mid.png)](https://example.com/outer.png)",
            ),
            (
                "[![![inner](bad.png)](https://example.com/outer.png)](https://example.com/page)",
                "[![inner](https://example.com/outer.png)](https://example.com/page)",
            ),
            (
                "![![inner][r]](https://example.com/outer.png)\n\n[r]: bad.png",
                "![inner](https://example.com/outer.png)\n\n[r]: bad.png",
            ),
            (
                "![![x](bad.png)][outer]\n\n[outer]: https://example.com/outer.png",
                "![x][outer]\n\n[outer]: https://example.com/outer.png",
            ),
            // Nested URL-scheme image inside URL-scheme image stays untouched.
            (
                "![![a](https://example.com/a.png)](https://example.com/b.png)",
                "![![a](https://example.com/a.png)](https://example.com/b.png)",
            ),
        ] {
            let out = localize_images(md, 1, true);
            assert_eq!(out.markdown, expected, "input: {md:?}");
            assert!(out.images.is_empty());
            assert_contract_holds(&out);
        }

        // Nested base64 data URI inside a URL-scheme image becomes alt text without extracting.
        let nested_data =
            format!("![![dot](data:image/png;base64,{PNG_B64})](https://example.com/outer.png)");
        let out = localize_images(&nested_data, 1, true);
        assert_eq!(out.markdown, "![dot](https://example.com/outer.png)");
        assert!(out.images.is_empty());
        assert_contract_holds(&out);
    }

    #[cfg(feature = "text")]
    #[tokio::test]
    async fn text_converter_handles_relative_image_nested_in_url_image() {
        let src = crate::Source::from_bytes(
            b"![![inner](bad.png)](https://example.com/outer.png)".to_vec(),
            "text/markdown",
        );
        let doc = crate::convert(&crate::Text, src, &crate::Request::default())
            .await
            .unwrap();
        assert_eq!(doc.pages.len(), 1);
        assert_eq!(
            doc.pages[0].markdown,
            "![inner](https://example.com/outer.png)"
        );
        assert!(doc.images.is_empty());
    }
}
