use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;

use crate::converter::{Capabilities, Converter, Request, Source};
use crate::error::{Error, Result};
use crate::model::RawDocument;

/// MIME pattern matched by [`Router`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MimePattern {
    /// Matches any MIME type (`"*"` or `"*/*"`).
    Any,
    /// Matches a top-level type prefix (e.g. `"image/*"` matches `"image/png"`).
    TypeWildcard(String),
    /// Exact MIME type match (e.g. `"application/pdf"`).
    Exact(String),
}

impl MimePattern {
    /// Parse a MIME pattern string (`"application/pdf"`, `"image/*"`, `"*"`, `"*/*"`).
    #[must_use]
    pub fn parse(pattern: &str) -> Self {
        let p = pattern.trim();
        if p == "*" || p == "*/*" {
            Self::Any
        } else if let Some(prefix) = p.strip_suffix("/*") {
            Self::TypeWildcard(prefix.to_ascii_lowercase())
        } else {
            Self::Exact(p.to_ascii_lowercase())
        }
    }

    /// Return `true` if `mime_type` matches this pattern (ignoring parameters like `; charset=...`).
    #[must_use]
    pub fn matches(&self, mime_type: &str) -> bool {
        let mime = crate::converter::strip_mime_params(mime_type).to_ascii_lowercase();
        match self {
            Self::Any => true,
            Self::TypeWildcard(prefix) => {
                mime.split_once('/').is_some_and(|(top, _)| top == prefix)
            }
            Self::Exact(exact) => mime == *exact,
        }
    }
}

/// One entry in a [`Router`].
#[derive(Clone)]
pub struct RouteEntry {
    pub pattern: MimePattern,
    pub converter: Arc<dyn Converter>,
}

/// Ordered `(mime pattern, Arc<dyn Converter>)` router; first match wins.
///
/// Implements [`Converter`] itself and computes per-MIME [`Capabilities`] dynamically from
/// whichever route handles that MIME type.
#[derive(Clone, Default)]
pub struct Router {
    routes: Vec<RouteEntry>,
}

impl Router {
    /// Create an empty router.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a route (evaluated in insertion order; first match whose converter supports the
    /// MIME type wins).
    #[must_use]
    pub fn route(mut self, pattern: impl AsRef<str>, converter: Arc<dyn Converter>) -> Self {
        self.routes.push(RouteEntry {
            pattern: MimePattern::parse(pattern.as_ref()),
            converter,
        });
        self
    }

    /// Push a route in place.
    pub fn push(&mut self, pattern: impl AsRef<str>, converter: Arc<dyn Converter>) {
        self.routes.push(RouteEntry {
            pattern: MimePattern::parse(pattern.as_ref()),
            converter,
        });
    }

    fn resolve(&self, mime_type: &str) -> Option<(&Arc<dyn Converter>, Capabilities)> {
        let normalized = crate::converter::strip_mime_params(mime_type).to_ascii_lowercase();
        for entry in &self.routes {
            if entry.pattern.matches(&normalized)
                && let Some(caps) = entry.converter.capabilities(&normalized)
            {
                return Some((&entry.converter, caps));
            }
        }
        None
    }
}

#[async_trait]
impl Converter for Router {
    fn name(&self) -> Cow<'_, str> {
        Cow::Borrowed("router")
    }

    fn mime_types(&self) -> Vec<Cow<'_, str>> {
        let mut seen = BTreeSet::new();
        for entry in &self.routes {
            for mime in entry.converter.mime_types() {
                if entry.pattern.matches(&mime) {
                    seen.insert(mime.into_owned());
                }
            }
        }
        seen.into_iter().map(Cow::Owned).collect()
    }

    fn capabilities(&self, mime_type: &str) -> Option<Capabilities> {
        self.resolve(mime_type).map(|(_, caps)| caps)
    }

    async fn convert_raw(&self, src: &Source, req: &Request) -> Result<RawDocument> {
        let Some((converter, _)) = self.resolve(&src.mime_type) else {
            return Err(Error::Unsupported {
                mime_type: src.mime_type.clone(),
                converter: "router".to_owned(),
            });
        };
        let mut raw = converter.convert_raw(src, req).await?;
        raw.converter
            .get_or_insert_with(|| converter.name().into_owned());
        Ok(raw)
    }
}
