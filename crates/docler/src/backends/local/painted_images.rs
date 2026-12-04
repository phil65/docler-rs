//! Which image XObjects each PDF page paints.
//!
//! `unpdf` reports the images in a page's resource dictionary, not the ones the page paints with
//! `Do`. PDF writers often share one resource dictionary between pages (LibreOffice does), so
//! every page would claim every image of the document. [`PaintedImages`] reads the content
//! streams, and the Form XObjects they paint, with `lopdf` to tell which images a page paints.

use std::collections::{HashMap, HashSet};

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

/// Nesting limit for Form XObjects (the one `unpdf` uses).
const MAX_FORM_DEPTH: usize = 32;
/// Decompression limit for one content stream.
const MAX_CONTENT_BYTES: usize = 64 * 1024 * 1024;

/// The images listed for and painted on each page of a PDF.
pub(crate) struct PaintedImages {
    doc: Document,
    /// Per page: `unpdf`'s label for an image (`Im5`, `Fm1_Im5` inside form `Fm1`) and its object.
    listed: HashMap<u32, HashMap<String, ObjectId>>,
    /// Per page: the image objects painted; missing when the content could not be read.
    painted: HashMap<u32, HashSet<ObjectId>>,
}

impl PaintedImages {
    /// Read `pages` of the PDF in `data`; `None` when the PDF cannot be loaded.
    pub(crate) fn load(data: &[u8], password: Option<&str>, pages: &[u32]) -> Option<Self> {
        let doc = crate::pdf::load_pdf_mem(data, password).ok()?;
        let page_ids = doc.get_pages();
        let mut listed = HashMap::new();
        let mut painted = HashMap::new();
        for &number in pages {
            let Some(&page_id) = page_ids.get(&number) else {
                continue;
            };
            let Some(chain) = page_resources(&doc, page_id) else {
                continue;
            };
            let mut labels = HashMap::new();
            if let Some(innermost) = chain.first() {
                list_images(&doc, innermost, "", 0, &mut HashSet::new(), &mut labels);
            }
            listed.insert(number, labels);

            let Ok(content) = doc.get_page_content_with_limit(page_id, MAX_CONTENT_BYTES) else {
                continue;
            };
            let mut walk = PaintWalk::default();
            if walk.paint(&doc, &content, &chain, 0) {
                painted.insert(number, walk.images);
            }
        }
        Some(Self {
            doc,
            listed,
            painted,
        })
    }

    /// Whether page `page` paints the image `unpdf` calls `resource_id`
    /// (`page{N}_{label}.{ext}`, possibly another page's id for identical bytes); `None` when
    /// that cannot be told.
    pub(crate) fn paints(&self, page: u32, resource_id: &str) -> Option<bool> {
        let (source_page, label) = parse_resource_id(resource_id)?;
        let image = *self.listed.get(&source_page)?.get(label)?;
        let painted = self.painted.get(&page)?;
        if painted.contains(&image) {
            return Some(true);
        }
        // `unpdf` merges images with identical bytes under the first one's id, so the page may
        // paint a different object with the same content.
        let content = stream(&self.doc, image).map(|s| &s.content)?;
        Some(
            painted
                .iter()
                .any(|&id| stream(&self.doc, id).is_some_and(|s| &s.content == content)),
        )
    }
}

/// Split `page{N}_{label}.{ext}` into `N` and `label`.
fn parse_resource_id(resource_id: &str) -> Option<(u32, &str)> {
    let rest = resource_id.strip_prefix("page")?;
    let (number, rest) = rest.split_once('_')?;
    let label = rest.rsplit_once('.').map_or(rest, |(label, _)| label);
    Some((number.parse().ok()?, label))
}

fn stream(doc: &Document, id: ObjectId) -> Option<&Stream> {
    doc.get_object(id).ok()?.as_stream().ok()
}

fn resolve<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Object> {
    doc.dereference(object).ok().map(|(_, object)| object)
}

fn resolve_dict<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    resolve(doc, object)?.as_dict().ok()
}

/// A page's resource dictionaries, innermost (the page's own, else the nearest inherited) first.
fn page_resources(doc: &Document, page_id: ObjectId) -> Option<Vec<&Dictionary>> {
    let (inline, ids) = doc.get_page_resources(page_id).ok()?;
    let mut chain: Vec<&Dictionary> = inline.into_iter().collect();
    chain.extend(ids.into_iter().filter_map(|id| doc.get_dictionary(id).ok()));
    Some(chain)
}

/// The XObject named `name` in the first dictionary of `chain` that has one.
fn named_xobject(doc: &Document, chain: &[&Dictionary], name: &[u8]) -> Option<ObjectId> {
    chain.iter().find_map(|res| {
        let xobjects = resolve_dict(doc, res.get(b"XObject").ok()?)?;
        xobjects.get(name).ok()?.as_reference().ok()
    })
}

fn subtype(stream: &Stream) -> Option<&[u8]> {
    stream.dict.get(b"Subtype").ok()?.as_name().ok()
}

/// The images in `res` and in the forms it holds, labelled as `unpdf` labels them.
fn list_images(
    doc: &Document,
    res: &Dictionary,
    prefix: &str,
    depth: usize,
    forms: &mut HashSet<ObjectId>,
    out: &mut HashMap<String, ObjectId>,
) {
    let Some(xobjects) = res.get(b"XObject").ok().and_then(|x| resolve_dict(doc, x)) else {
        return;
    };
    for (name, object) in xobjects {
        let Ok(id) = object.as_reference() else {
            continue;
        };
        let Some(stream) = stream(doc, id) else {
            continue;
        };
        let label = format!("{prefix}{}", String::from_utf8_lossy(name));
        match subtype(stream) {
            Some(b"Form") if depth < MAX_FORM_DEPTH && forms.insert(id) => {
                if let Some(inner) = stream
                    .dict
                    .get(b"Resources")
                    .ok()
                    .and_then(|r| resolve_dict(doc, r))
                {
                    list_images(doc, inner, &format!("{label}_"), depth + 1, forms, out);
                }
            }
            Some(b"Image") => {
                out.entry(label).or_insert(id);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct PaintWalk {
    images: HashSet<ObjectId>,
    /// Forms being painted (cycle guard).
    active: HashSet<ObjectId>,
    /// Forms already painted once on this page: painting them again adds nothing.
    done: HashSet<ObjectId>,
}

impl PaintWalk {
    /// Record the images painted by `content` with resources `chain`; `false` when a content
    /// stream could not be read (the result is then incomplete).
    fn paint(
        &mut self,
        doc: &Document,
        content: &[u8],
        chain: &[&Dictionary],
        depth: usize,
    ) -> bool {
        let Ok(content) = Content::decode(content) else {
            return false;
        };
        for op in &content.operations {
            if op.operator != "Do" {
                continue;
            }
            let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else {
                continue;
            };
            let Some(id) = named_xobject(doc, chain, name) else {
                continue;
            };
            let Some(xobject) = stream(doc, id) else {
                continue;
            };
            match subtype(xobject) {
                Some(b"Image") => {
                    self.images.insert(id);
                }
                Some(b"Form")
                    if depth < MAX_FORM_DEPTH
                        && !self.done.contains(&id)
                        && self.active.insert(id) =>
                {
                    let Ok(form_content) = xobject.get_plain_content_with_limit(MAX_CONTENT_BYTES)
                    else {
                        return false;
                    };
                    let own = xobject
                        .dict
                        .get(b"Resources")
                        .ok()
                        .and_then(|r| resolve_dict(doc, r));
                    let form_chain: Vec<&Dictionary> =
                        own.into_iter().chain(chain.iter().copied()).collect();
                    let complete = self.paint(doc, &form_content, &form_chain, depth + 1);
                    self.active.remove(&id);
                    self.done.insert(id);
                    if !complete {
                        return false;
                    }
                }
                _ => {}
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::parse_resource_id;

    #[test]
    fn resource_ids_split_into_page_and_label() {
        assert_eq!(parse_resource_id("page1_Im95.png"), Some((1, "Im95")));
        assert_eq!(
            parse_resource_id("page12_Fm1_Im3.jpg"),
            Some((12, "Fm1_Im3"))
        );
        assert_eq!(parse_resource_id("page3_X"), Some((3, "X")));
        assert_eq!(parse_resource_id("logo.png"), None);
        assert_eq!(parse_resource_id("pageX_Im1.png"), None);
    }
}
