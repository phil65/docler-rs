//! Serde-serializable converter configuration and JSON Schema generation.
//!
//! Enabled via `feature = "config"`.

use std::sync::Arc;

use schemars::{JsonSchema, Schema};
#[cfg(any(
    feature = "datalab",
    feature = "upstage",
    feature = "docling-serve",
    feature = "mistral",
    feature = "azure",
    feature = "llamaparse"
))]
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

use crate::converter::Converter;
use crate::error::Result;

#[cfg(any(
    feature = "upstage",
    feature = "docling",
    feature = "docling-serve",
    feature = "llamaparse"
))]
fn default_true() -> bool {
    true
}

#[cfg(feature = "hybrid")]
fn default_ocr_reasons() -> Vec<String> {
    vec!["scanned".to_owned()]
}

#[cfg(any(
    feature = "datalab",
    feature = "upstage",
    feature = "mistral",
    feature = "llamaparse"
))]
fn guard_custom_base_url_env_key(
    api_key: &Option<SecretString>,
    base_url: &Option<String>,
    env_var: &str,
) -> Result<()> {
    if api_key.is_none()
        && let Some(url) = base_url
    {
        return Err(crate::error::Error::MissingConfig(format!(
            "refusing to send `{env_var}` from environment to custom base_url `{url}`; \
             supply `api_key` explicitly or omit `base_url`"
        )));
    }
    Ok(())
}

/// Configuration for the local [`crate::Unpdf`] PDF converter.
#[cfg(feature = "unpdf")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnpdfConfig {}

/// Configuration for the local [`crate::PdfOxide`] PDF converter.
#[cfg(feature = "pdf-oxide")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PdfOxideConfig {}

/// Configuration for the local [`crate::PdfLayout`] PDF converter.
#[cfg(feature = "pdf-oxide")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PdfLayoutConfig {}

/// Configuration for the local [`crate::Undoc`] Office converter.
#[cfg(feature = "undoc")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UndocConfig {}

/// Configuration for the local [`crate::Html`] HTML converter.
#[cfg(feature = "html")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HtmlConfig {}

/// Configuration for the local [`crate::Text`] plain text / Markdown converter.
#[cfg(feature = "text")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextConfig {}

/// Configuration for the local [`crate::Calamine`] spreadsheet converter.
#[cfg(feature = "calamine")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CalamineConfig {}

/// Configuration for the local [`crate::Csv`] converter.
#[cfg(feature = "csv")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CsvConfig {
    /// Field delimiter (`comma`, `semicolon`, `tab`, `pipe`). Default: tab for TSV, detected for
    /// CSV.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delimiter: Option<crate::CsvDelimiter>,
}

/// Configuration for the local [`crate::Docling`] converter.
#[cfg(feature = "docling")]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DoclingConfig {
    /// Read text in scanned pages and images (default: `true`).
    #[serde(default = "default_true")]
    pub do_ocr: bool,
    /// Recognize rows, columns and merged cells of tables (default: `true`).
    #[serde(default = "default_true")]
    pub do_table_structure: bool,
    /// Read every PDF page with OCR, even if it has a text layer (default: `false`).
    #[serde(default)]
    pub force_ocr: bool,
}

#[cfg(feature = "docling")]
impl Default for DoclingConfig {
    fn default() -> Self {
        Self {
            do_ocr: true,
            do_table_structure: true,
            force_ocr: false,
        }
    }
}

/// Configuration for the remote [`crate::DataLab`] converter.
#[cfg(feature = "datalab")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DataLabConfig {
    /// DataLab API key. If omitted, falls back to the `DATALAB_API_KEY` environment variable.
    #[serde(default, skip_serializing)]
    #[schemars(with = "Option<String>")]
    pub api_key: Option<SecretString>,
    /// Override the DataLab API base URL (default: `"https://www.datalab.to"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Enable DataLab's LLM-enhanced accuracy mode (default: `false`).
    #[serde(default)]
    pub use_llm: bool,
    /// Force OCR on every page (default: `false`).
    #[serde(default)]
    pub force_ocr: bool,
    /// Disable image extraction regardless of request settings (default: `false`).
    #[serde(default)]
    pub disable_image_extraction: bool,
}

/// Configuration for the remote [`crate::Upstage`] converter.
#[cfg(feature = "upstage")]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpstageConfig {
    /// Upstage API key. If omitted, falls back to the `UPSTAGE_API_KEY` environment variable.
    #[serde(default, skip_serializing)]
    #[schemars(with = "Option<String>")]
    pub api_key: Option<SecretString>,
    /// Override the Upstage API base URL (default: `"https://api.upstage.ai"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Override the model name (default: `"document-parse"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Override the OCR mode (e.g. `"auto"` or `"force"`, default: `"auto"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr: Option<String>,
    /// Enable chart recognition (default: `true`).
    #[serde(default = "default_true")]
    pub chart_recognition: bool,
}

#[cfg(feature = "upstage")]
impl Default for UpstageConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            base_url: None,
            model: None,
            ocr: None,
            chart_recognition: true,
        }
    }
}

/// Configuration for the remote [`crate::DoclingServe`] converter.
#[cfg(feature = "docling-serve")]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DoclingServeConfig {
    /// `docling-serve` base URL (default: `"http://localhost:5001"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Optional API key sent in the `X-Api-Key` header.
    #[serde(default, skip_serializing)]
    #[schemars(with = "Option<String>")]
    pub api_key: Option<SecretString>,
    /// OCR engine / preset name sent in the `ocr_engine` form field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_engine: Option<String>,
    /// Enable OCR (`do_ocr`, default: `true`).
    #[serde(default = "default_true")]
    pub do_ocr: bool,
    /// Enable table structure extraction (`do_table_structure`, default: `true`).
    #[serde(default = "default_true")]
    pub do_table_structure: bool,
    /// Override the `image_export_mode` form field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_export_mode: Option<String>,
}

#[cfg(feature = "docling-serve")]
impl Default for DoclingServeConfig {
    fn default() -> Self {
        Self {
            endpoint: None,
            api_key: None,
            ocr_engine: None,
            do_ocr: true,
            do_table_structure: true,
            image_export_mode: None,
        }
    }
}

/// Configuration for the remote [`crate::Mistral`] OCR converter.
#[cfg(feature = "mistral")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MistralConfig {
    /// Mistral API key. If omitted, falls back to the `MISTRAL_API_KEY` environment variable.
    #[serde(default, skip_serializing)]
    #[schemars(with = "Option<String>")]
    pub api_key: Option<SecretString>,
    /// Override the Mistral API base URL (default: `"https://api.mistral.ai"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Override the OCR model name (default: `"mistral-ocr-latest"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Minimum image size (in pixels) for image extraction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_min_size: Option<u32>,
}

/// Configuration for the remote [`crate::AzureDocIntelligence`] converter.
#[cfg(feature = "azure")]
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AzureConfig {
    /// Azure Document Intelligence endpoint URL. If omitted, falls back to
    /// `AZURE_DOC_INTELLIGENCE_ENDPOINT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Azure Document Intelligence subscription key. If omitted, falls back to
    /// `AZURE_DOC_INTELLIGENCE_KEY`.
    #[serde(default, skip_serializing)]
    #[schemars(with = "Option<String>")]
    pub api_key: Option<SecretString>,
    /// Override the model ID (default: `"prebuilt-layout"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Override the REST API version (default: `"2024-11-30"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    /// Optional add-on analysis features (e.g. `"barcodes"`, `"formulas"`, `"ocrHighResolution"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

/// Configuration for the remote [`crate::LlamaParse`] converter.
#[cfg(feature = "llamaparse")]
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LlamaParseConfig {
    /// LlamaCloud API key. If omitted, falls back to the `LLAMAPARSE_API_KEY` environment
    /// variable.
    #[serde(default, skip_serializing)]
    #[schemars(with = "Option<String>")]
    pub api_key: Option<SecretString>,
    /// Override the LlamaParse API base URL (default: `"https://api.cloud.llamaindex.ai"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Parsing tier (e.g. `"cost_effective"`, `"agentic"`, `"agentic_plus"`). Takes precedence
    /// over `parse_mode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// Legacy parse mode (e.g. `"parse_page_with_llm"`), used when `tier` is not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_mode: Option<String>,
    /// Enable adaptive long-table parsing (default: `true`).
    #[serde(default = "default_true")]
    pub adaptive_long_table: bool,
    /// Disable OCR for images embedded in documents (default: `false`).
    #[serde(default)]
    pub disable_ocr: bool,
    /// Merge tables across pages when using a tier (default: `true`).
    #[serde(default = "default_true")]
    pub continuous_mode: bool,
    /// Output tables as HTML instead of Markdown (default: `false`).
    #[serde(default)]
    pub html_tables: bool,
}

#[cfg(feature = "llamaparse")]
impl Default for LlamaParseConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            base_url: None,
            tier: None,
            parse_mode: None,
            adaptive_long_table: true,
            disable_ocr: false,
            continuous_mode: true,
            html_tables: false,
        }
    }
}

/// One route entry in a [`ConverterConfig::Router`] configuration.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RouteConfig {
    /// MIME pattern (e.g. `"application/pdf"`, `"image/*"`, `"*"`).
    pub pattern: String,
    /// Converter used when this pattern matches.
    pub converter: Box<ConverterConfig>,
}

/// Serializable configuration for any compiled-in [`Converter`].
///
/// Tagged internally with `"type"` in `snake_case` (e.g. `{"type": "unpdf"}`).
/// API keys are stored as `SecretString` and are never serialized back out.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConverterConfig {
    /// Local pure-Rust PDF converter backed by `unpdf`.
    #[cfg(feature = "unpdf")]
    Unpdf(UnpdfConfig),
    /// Local PDF converter backed by `pdf_oxide`.
    #[cfg(feature = "pdf-oxide")]
    PdfOxide(PdfOxideConfig),
    /// Local PDF converter that keeps the layout of pages: plain text with columns lined up by
    /// spaces, for tables and invoices.
    #[cfg(feature = "pdf-oxide")]
    PdfLayout(PdfLayoutConfig),
    /// Local pure-Rust Microsoft Office converter backed by `undoc`.
    #[cfg(feature = "undoc")]
    Undoc(UndocConfig),
    /// Local pure-Rust HTML converter backed by `htmd`.
    #[cfg(feature = "html")]
    Html(HtmlConfig),
    /// Local plain text and Markdown converter (passes the text through).
    #[cfg(feature = "text")]
    Text(TextConfig),
    /// Local pure-Rust spreadsheet converter (ods, xlsx, xlsm, xlsb, xls) backed by `calamine`.
    #[cfg(feature = "calamine")]
    Calamine(CalamineConfig),
    /// Local CSV / TSV converter (one Markdown table).
    #[cfg(feature = "csv")]
    Csv(CsvConfig),
    /// Local converter with layout, table and OCR models, backed by docling.rs (PDF, images, odt,
    /// rtf, epub, e-mail).
    #[cfg(feature = "docling")]
    Docling(DoclingConfig),
    /// Remote DataLab Marker API converter.
    #[cfg(feature = "datalab")]
    Datalab(DataLabConfig),
    /// Remote Upstage Document Digitization API converter.
    #[cfg(feature = "upstage")]
    Upstage(UpstageConfig),
    /// Remote self-hosted `docling-serve` v1 converter.
    #[cfg(feature = "docling-serve")]
    DoclingServe(DoclingServeConfig),
    /// Remote Mistral OCR API converter.
    #[cfg(feature = "mistral")]
    Mistral(MistralConfig),
    /// Remote Azure AI Document Intelligence converter.
    #[cfg(feature = "azure")]
    Azure(AzureConfig),
    /// Remote LlamaCloud LlamaParse converter.
    #[cfg(feature = "llamaparse")]
    Llamaparse(LlamaParseConfig),
    /// Hybrid PDF converter combining per-page OCR classification with local text and remote OCR
    /// converters.
    #[cfg(feature = "hybrid")]
    Hybrid {
        /// Local text converter used for digital pages.
        text: Box<ConverterConfig>,
        /// OCR converter used for pages flagged by the classifier.
        ocr: Box<ConverterConfig>,
        /// Classifier reasons that trigger the OCR converter (default: `["scanned"]`).
        #[serde(default = "default_ocr_reasons")]
        ocr_reasons: Vec<String>,
    },
    /// Ordered MIME-type router; first matching route whose converter supports the MIME type wins.
    Router {
        /// Ordered list of `(pattern, converter)` routes.
        routes: Vec<RouteConfig>,
    },
}

impl ConverterConfig {
    /// Build a ready-to-use [`Converter`] from this configuration.
    ///
    /// Remote backends read their credentials from standard environment variables whenever
    /// `api_key` (or `endpoint` for Azure) is omitted.
    pub fn build(&self) -> Result<Arc<dyn Converter>> {
        match self {
            #[cfg(feature = "unpdf")]
            Self::Unpdf(_) => Ok(Arc::new(crate::Unpdf::new())),

            #[cfg(feature = "pdf-oxide")]
            Self::PdfOxide(_) => Ok(Arc::new(crate::PdfOxide::new())),

            #[cfg(feature = "pdf-oxide")]
            Self::PdfLayout(_) => Ok(Arc::new(crate::PdfLayout::new())),

            #[cfg(feature = "undoc")]
            Self::Undoc(_) => Ok(Arc::new(crate::Undoc::new())),

            #[cfg(feature = "html")]
            Self::Html(_) => Ok(Arc::new(crate::Html::new())),

            #[cfg(feature = "text")]
            Self::Text(_) => Ok(Arc::new(crate::Text::new())),

            #[cfg(feature = "calamine")]
            Self::Calamine(_) => Ok(Arc::new(crate::Calamine::new())),

            #[cfg(feature = "csv")]
            Self::Csv(cfg) => {
                let mut conv = crate::Csv::new();
                if let Some(delimiter) = cfg.delimiter {
                    conv = conv.with_delimiter(delimiter);
                }
                Ok(Arc::new(conv))
            }

            #[cfg(feature = "docling")]
            Self::Docling(cfg) => Ok(Arc::new(
                crate::Docling::new()
                    .with_ocr(cfg.do_ocr)
                    .with_table_structure(cfg.do_table_structure)
                    .with_force_ocr(cfg.force_ocr),
            )),

            #[cfg(feature = "datalab")]
            Self::Datalab(cfg) => {
                guard_custom_base_url_env_key(&cfg.api_key, &cfg.base_url, "DATALAB_API_KEY")?;
                let mut conv = match &cfg.api_key {
                    Some(key) => crate::DataLab::new(key.clone()),
                    None => crate::DataLab::from_env()?,
                };
                if let Some(base_url) = &cfg.base_url {
                    conv = conv.with_base_url(base_url.clone());
                }
                conv = conv
                    .with_use_llm(cfg.use_llm)
                    .with_force_ocr(cfg.force_ocr)
                    .with_disable_image_extraction(cfg.disable_image_extraction);
                Ok(Arc::new(conv))
            }

            #[cfg(feature = "upstage")]
            Self::Upstage(cfg) => {
                guard_custom_base_url_env_key(&cfg.api_key, &cfg.base_url, "UPSTAGE_API_KEY")?;
                let mut conv = match &cfg.api_key {
                    Some(key) => crate::Upstage::new(key.clone()),
                    None => crate::Upstage::from_env()?,
                };
                if let Some(base_url) = &cfg.base_url {
                    conv = conv.with_base_url(base_url.clone());
                }
                if let Some(model) = &cfg.model {
                    conv = conv.with_model(model.clone());
                }
                if let Some(ocr) = &cfg.ocr {
                    conv = conv.with_ocr(ocr.clone());
                }
                conv = conv.with_chart_recognition(cfg.chart_recognition);
                Ok(Arc::new(conv))
            }

            #[cfg(feature = "docling-serve")]
            Self::DoclingServe(cfg) => {
                let mut conv = match &cfg.endpoint {
                    Some(endpoint) => crate::DoclingServe::new(endpoint.clone()),
                    None => crate::DoclingServe::default(),
                };
                if let Some(key) = &cfg.api_key {
                    conv = conv.with_api_key(key.clone());
                }
                if let Some(ocr_engine) = &cfg.ocr_engine {
                    conv = conv.with_ocr_engine(ocr_engine.clone());
                }
                if let Some(mode) = &cfg.image_export_mode {
                    conv = conv.with_image_export_mode(mode.clone());
                }
                conv = conv
                    .with_do_ocr(cfg.do_ocr)
                    .with_do_table_structure(cfg.do_table_structure);
                Ok(Arc::new(conv))
            }

            #[cfg(feature = "mistral")]
            Self::Mistral(cfg) => {
                guard_custom_base_url_env_key(&cfg.api_key, &cfg.base_url, "MISTRAL_API_KEY")?;
                let mut conv = match &cfg.api_key {
                    Some(key) => crate::Mistral::new(key.clone()),
                    None => crate::Mistral::from_env()?,
                };
                if let Some(base_url) = &cfg.base_url {
                    conv = conv.with_base_url(base_url.clone());
                }
                if let Some(model) = &cfg.model {
                    conv = conv.with_model(model.clone());
                }
                if let Some(min_size) = cfg.image_min_size {
                    conv = conv.with_image_min_size(min_size);
                }
                Ok(Arc::new(conv))
            }

            #[cfg(feature = "azure")]
            Self::Azure(cfg) => {
                if cfg.api_key.is_none() && cfg.endpoint.is_some() {
                    tracing::warn!(
                        endpoint = cfg.endpoint.as_deref().unwrap_or(""),
                        "using AZURE_DOC_INTELLIGENCE_KEY from environment with endpoint from config"
                    );
                }
                let endpoint = crate::backends::remote::http::resolve_env_string(
                    cfg.endpoint.clone(),
                    crate::backends::remote::azure::ENV_ENDPOINT,
                )?;
                let api_key = crate::backends::remote::http::resolve_env_secret(
                    cfg.api_key.clone(),
                    crate::backends::remote::azure::ENV_API_KEY,
                )?;
                let mut conv = crate::AzureDocIntelligence::new(endpoint, api_key);
                if let Some(model) = &cfg.model {
                    conv = conv.with_model(model.clone());
                }
                if let Some(api_version) = &cfg.api_version {
                    conv = conv.with_api_version(api_version.clone());
                }
                if !cfg.features.is_empty() {
                    conv = conv.with_features(cfg.features.clone());
                }
                Ok(Arc::new(conv))
            }

            #[cfg(feature = "llamaparse")]
            Self::Llamaparse(cfg) => {
                guard_custom_base_url_env_key(&cfg.api_key, &cfg.base_url, "LLAMAPARSE_API_KEY")?;
                let mut conv = match &cfg.api_key {
                    Some(key) => crate::LlamaParse::new(key.clone()),
                    None => crate::LlamaParse::from_env()?,
                };
                if let Some(base_url) = &cfg.base_url {
                    conv = conv.with_base_url(base_url.clone());
                }
                if let Some(tier) = &cfg.tier {
                    conv = conv.with_tier(tier.clone());
                }
                if let Some(parse_mode) = &cfg.parse_mode {
                    conv = conv.with_parse_mode(parse_mode.clone());
                }
                conv = conv
                    .with_adaptive_long_table(cfg.adaptive_long_table)
                    .with_disable_ocr(cfg.disable_ocr)
                    .with_continuous_mode(cfg.continuous_mode)
                    .with_html_tables(cfg.html_tables);
                Ok(Arc::new(conv))
            }

            #[cfg(feature = "hybrid")]
            Self::Hybrid {
                text,
                ocr,
                ocr_reasons,
            } => {
                let text_conv = text.build()?;
                let ocr_conv = ocr.build()?;
                let hybrid = crate::HybridPdf::new(text_conv, ocr_conv)
                    .with_ocr_reasons(ocr_reasons.clone());
                Ok(Arc::new(hybrid))
            }

            Self::Router { routes } => {
                let mut router = crate::Router::new();
                for route in routes {
                    router.push(&route.pattern, route.converter.build()?);
                }
                Ok(Arc::new(router))
            }
        }
    }

    /// Generate the JSON Schema for [`ConverterConfig`].
    #[must_use]
    pub fn json_schema() -> Schema {
        schemars::schema_for!(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_serde_roundtrip_and_build() {
        let cfg = ConverterConfig::Router {
            routes: vec![RouteConfig {
                pattern: "application/pdf".to_owned(),
                converter: Box::new(ConverterConfig::Router { routes: Vec::new() }),
            }],
        };

        let json = serde_json::to_string(&cfg).expect("serialize router config");
        assert!(json.contains("\"type\":\"router\""));

        let parsed: ConverterConfig =
            serde_json::from_str(&json).expect("deserialize router config");
        match &parsed {
            ConverterConfig::Router { routes } => {
                assert_eq!(routes.len(), 1);
                assert_eq!(routes[0].pattern, "application/pdf");
            }
            #[allow(unreachable_patterns)]
            other => panic!("expected Router, got {other:?}"),
        }

        let conv = parsed.build().expect("build router");
        assert_eq!(conv.name(), "router");
    }

    #[cfg(feature = "unpdf")]
    #[test]
    fn unpdf_serde_roundtrip_and_build() {
        let parsed: ConverterConfig =
            serde_json::from_str(r#"{"type":"unpdf"}"#).expect("deserialize unpdf");
        let serialized = serde_json::to_string(&parsed).expect("serialize unpdf");
        assert_eq!(serialized, r#"{"type":"unpdf"}"#);

        let conv = parsed.build().expect("build unpdf");
        assert_eq!(conv.name(), "unpdf");
    }

    #[cfg(feature = "mistral")]
    #[test]
    fn mistral_serde_roundtrip_and_secret_redaction() {
        let raw = r#"{"type":"mistral","api_key":"super-secret","model":"mistral-ocr-2505","image_min_size":64}"#;
        let parsed: ConverterConfig = serde_json::from_str(raw).expect("deserialize mistral");

        let serialized = serde_json::to_string(&parsed).expect("serialize mistral");
        assert!(
            !serialized.contains("super-secret"),
            "serialized config leaked secret: {serialized}"
        );
        assert!(
            !serialized.contains("api_key"),
            "serialized config included api_key field: {serialized}"
        );
        assert!(serialized.contains("\"type\":\"mistral\""));
        assert!(serialized.contains("\"model\":\"mistral-ocr-2505\""));
        assert!(serialized.contains("\"image_min_size\":64"));

        // Building with an explicit api_key succeeds without touching MISTRAL_API_KEY.
        let conv = parsed.build().expect("build mistral");
        assert_eq!(conv.name(), "mistral");
    }

    #[test]
    fn json_schema_generation() {
        let schema = ConverterConfig::json_schema();
        let value = serde_json::to_value(schema).expect("serialize json schema");
        assert!(value.is_object());

        let text = value.to_string();
        assert!(
            text.contains("\"router\""),
            "schema should contain router variant tag: {text}"
        );
        assert!(
            text.contains("RouteConfig"),
            "schema should reference RouteConfig: {text}"
        );
    }

    #[test]
    fn rejects_unknown_fields_in_config() {
        assert!(
            serde_json::from_str::<ConverterConfig>(r#"{"type":"router","routes":[],"bogus":1}"#)
                .is_err()
        );

        #[cfg(feature = "unpdf")]
        assert!(serde_json::from_str::<ConverterConfig>(r#"{"type":"unpdf","bogus":1}"#).is_err());

        #[cfg(feature = "llamaparse")]
        assert!(
            serde_json::from_str::<ConverterConfig>(r#"{"type":"llamaparse","teir":"agentic"}"#)
                .is_err()
        );
    }

    #[cfg(feature = "mistral")]
    #[test]
    fn refuses_env_api_key_for_custom_base_url() {
        let cfg: ConverterConfig =
            serde_json::from_str(r#"{"type":"mistral","base_url":"https://example.org"}"#)
                .expect("deserialize mistral with custom base_url");
        let err = cfg
            .build()
            .err()
            .expect("must refuse env key for custom base_url");
        assert!(matches!(err, crate::error::Error::MissingConfig(_)));

        // Explicit api_key with custom base_url is allowed.
        let explicit: ConverterConfig = serde_json::from_str(
            r#"{"type":"mistral","api_key":"k","base_url":"https://example.org"}"#,
        )
        .expect("deserialize mistral with explicit key");
        assert!(explicit.build().is_ok());
    }
}
