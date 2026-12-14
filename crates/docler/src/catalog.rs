//! The compiled-in converters, for listings (`docler-rs converters`, `GET /v1/converters`, the
//! Python `converters()`).

use std::borrow::Cow;

use serde::Serialize;

use crate::converter::Converter;

/// Description of one compiled-in converter.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConverterInfo {
    /// Converter name; also its `ConverterConfig` `type` tag (e.g. `"pdf_oxide"`).
    pub name: String,
    /// Supported MIME types.
    pub mime_types: Vec<String>,
    /// Sends documents off the machine.
    pub remote: bool,
    /// Extracts images.
    pub images: bool,
    /// Approximate price per page in USD (remote converters).
    pub price_per_page_usd: Option<f64>,
}

impl ConverterInfo {
    /// Describe `converter`, taking capabilities from its first MIME type.
    #[must_use]
    pub fn of(converter: &dyn Converter) -> Self {
        let mime_types: Vec<String> = converter
            .mime_types()
            .into_iter()
            .map(Cow::into_owned)
            .collect();
        let caps = mime_types.first().and_then(|m| converter.capabilities(m));
        Self {
            name: converter.name().into_owned(),
            mime_types,
            remote: caps.as_ref().is_some_and(|c| c.remote),
            images: caps.as_ref().is_some_and(|c| c.images),
            price_per_page_usd: caps.and_then(|c| c.price_per_page_usd),
        }
    }
}

/// The leaf converters compiled into this build (local first, then remote), without the
/// composites (`hybrid`, `router`), which are built from other converters.
///
/// Remote converters are described with placeholder credentials: this never reads API keys
/// from the environment and never contacts a service.
// Every push is behind its own feature gate, so `vec![...]` cannot replace them.
#[allow(clippy::vec_init_then_push)]
#[must_use]
pub fn builtin_converters() -> Vec<ConverterInfo> {
    #[allow(unused_mut)]
    let mut list: Vec<Box<dyn Converter>> = Vec::new();
    #[cfg(feature = "unpdf")]
    list.push(Box::new(crate::Unpdf));
    #[cfg(feature = "pdf-oxide")]
    list.push(Box::new(crate::PdfOxide));
    #[cfg(feature = "pdf-oxide")]
    list.push(Box::new(crate::PdfLayout));
    #[cfg(feature = "undoc")]
    list.push(Box::new(crate::Undoc));
    #[cfg(feature = "html")]
    list.push(Box::new(crate::Html));
    #[cfg(feature = "text")]
    list.push(Box::new(crate::Text));
    #[cfg(feature = "calamine")]
    list.push(Box::new(crate::Calamine));
    #[cfg(feature = "csv")]
    list.push(Box::new(crate::Csv::new()));
    #[cfg(feature = "docling")]
    list.push(Box::new(crate::Docling::new()));
    #[cfg(any(
        feature = "datalab",
        feature = "upstage",
        feature = "mistral",
        feature = "azure",
        feature = "llamaparse"
    ))]
    let key = "placeholder";
    #[cfg(feature = "mistral")]
    list.push(Box::new(crate::Mistral::new(key)));
    #[cfg(feature = "azure")]
    list.push(Box::new(crate::AzureDocIntelligence::new(
        "https://placeholder.invalid",
        key,
    )));
    #[cfg(feature = "docling-serve")]
    list.push(Box::new(crate::DoclingServe::default()));
    #[cfg(feature = "datalab")]
    list.push(Box::new(crate::DataLab::new(key)));
    #[cfg(feature = "upstage")]
    list.push(Box::new(crate::Upstage::new(key)));
    #[cfg(feature = "llamaparse")]
    list.push(Box::new(crate::LlamaParse::new(key)));

    list.iter().map(|c| ConverterInfo::of(c.as_ref())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_described() {
        let list = builtin_converters();
        let mut names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), list.len(), "duplicate converter names");
        for info in &list {
            assert!(
                !info.mime_types.is_empty(),
                "{} has no MIME types",
                info.name
            );
            if !info.remote {
                assert_eq!(info.price_per_page_usd, None, "{} is local", info.name);
            }
        }
    }

    /// The names double as `ConverterConfig` tags (the HTTP allow-list and `{"type": ...}`
    /// configs rely on that), so each must parse as a config.
    #[cfg(feature = "config")]
    #[test]
    fn names_are_config_tags() {
        for info in builtin_converters() {
            let json = serde_json::json!({ "type": info.name });
            let parsed: std::result::Result<crate::ConverterConfig, _> =
                serde_json::from_value(json);
            assert!(
                parsed.is_ok(),
                "`{}` is not a ConverterConfig tag",
                info.name
            );
        }
    }

    #[cfg(all(feature = "unpdf", feature = "mistral"))]
    #[test]
    fn local_and_remote_flags() {
        let list = builtin_converters();
        let get = |n: &str| list.iter().find(|c| c.name == n).unwrap();
        assert!(!get("unpdf").remote);
        assert!(get("mistral").remote);
        assert!(get("mistral").price_per_page_usd.is_some());
    }
}
