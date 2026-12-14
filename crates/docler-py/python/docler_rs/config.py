# Generated from `docler_rs.config_schema()` — DO NOT EDIT BY HAND.
# Regenerate from `crates/docler-py` with:
#     uv run python scripts/generate_config_models.py

from __future__ import annotations

from typing import Annotated, Any, Literal, TypeAlias

from pydantic import BaseModel, ConfigDict, Field, SecretStr


def _to_config_value(value: Any) -> Any:
    if isinstance(value, SecretStr):
        return value.get_secret_value()
    if isinstance(value, _ConfigBase):
        return value.to_config_dict()
    if isinstance(value, list):
        return [_to_config_value(item) for item in value]
    if isinstance(value, dict):
        return {k: _to_config_value(v) for k, v in value.items() if v is not None}
    return value


class _ConfigBase(BaseModel):
    model_config = ConfigDict(extra="forbid")

    def to_config_dict(self) -> dict[str, Any]:
        """Return the JSON-compatible dict expected by Rust, revealing secrets."""
        out: dict[str, Any] = {}
        for name in self.__class__.model_fields:
            value = getattr(self, name)
            if value is None:
                continue
            out[name] = _to_config_value(value)
        return out


# Field delimiter of a [`Csv`] source.
CsvDelimiter: TypeAlias = Literal["comma", "semicolon", "tab", "pipe"]


class RouteConfig(_ConfigBase):
    """One route entry in a [`ConverterConfig::Router`] configuration."""

    converter: ConverterConfig = Field(description="Converter used when this pattern matches.")
    pattern: str = Field(description="MIME pattern (e.g. `\"application/pdf\"`, `\"image/*\"`, `\"*\"`).")


class UnpdfConfig(_ConfigBase):
    """Local pure-Rust PDF converter backed by `unpdf`."""

    type: Literal["unpdf"] = "unpdf"


class PdfOxideConfig(_ConfigBase):
    """Local PDF converter backed by `pdf_oxide`."""

    type: Literal["pdf_oxide"] = "pdf_oxide"


class PdfLayoutConfig(_ConfigBase):
    """Local PDF converter that keeps the layout of pages: plain text with columns lined up by
    spaces, for tables and invoices.
    """

    type: Literal["pdf_layout"] = "pdf_layout"


class UndocConfig(_ConfigBase):
    """Local pure-Rust Microsoft Office converter backed by `undoc`."""

    type: Literal["undoc"] = "undoc"


class HtmlConfig(_ConfigBase):
    """Local pure-Rust HTML converter backed by `htmd`."""

    type: Literal["html"] = "html"


class TextConfig(_ConfigBase):
    """Local plain text and Markdown converter (passes the text through)."""

    type: Literal["text"] = "text"


class CalamineConfig(_ConfigBase):
    """Local pure-Rust spreadsheet converter (ods, xlsx, xlsm, xlsb, xls) backed by `calamine`."""

    type: Literal["calamine"] = "calamine"


class CsvConfig(_ConfigBase):
    """Local CSV / TSV converter (one Markdown table)."""

    type: Literal["csv"] = "csv"
    delimiter: CsvDelimiter | None = Field(default=None, description="Field delimiter (`comma`, `semicolon`, `tab`, `pipe`). Default: tab for TSV, detected for\nCSV.")


class DoclingConfig(_ConfigBase):
    """Local converter with layout, table and OCR models, backed by docling.rs (PDF, images, odt,
    rtf, epub, e-mail).
    """

    type: Literal["docling"] = "docling"
    do_ocr: bool = Field(default=True, description="Read text in scanned pages and images (default: `true`).")
    do_table_structure: bool = Field(default=True, description="Recognize rows, columns and merged cells of tables (default: `true`).")
    force_ocr: bool = Field(default=False, description="Read every PDF page with OCR, even if it has a text layer (default: `false`).")


class DataLabConfig(_ConfigBase):
    """Remote DataLab Marker API converter."""

    type: Literal["datalab"] = "datalab"
    api_key: SecretStr | None = Field(default=None, description="DataLab API key. If omitted, falls back to the `DATALAB_API_KEY` environment variable.")
    base_url: str | None = Field(default=None, description="Override the DataLab API base URL (default: `\"https://www.datalab.to\"`).")
    disable_image_extraction: bool = Field(default=False, description="Disable image extraction regardless of request settings (default: `false`).")
    force_ocr: bool = Field(default=False, description="Force OCR on every page (default: `false`).")
    use_llm: bool = Field(default=False, description="Enable DataLab's LLM-enhanced accuracy mode (default: `false`).")


class UpstageConfig(_ConfigBase):
    """Remote Upstage Document Digitization API converter."""

    type: Literal["upstage"] = "upstage"
    api_key: SecretStr | None = Field(default=None, description="Upstage API key. If omitted, falls back to the `UPSTAGE_API_KEY` environment variable.")
    base_url: str | None = Field(default=None, description="Override the Upstage API base URL (default: `\"https://api.upstage.ai\"`).")
    chart_recognition: bool = Field(default=True, description="Enable chart recognition (default: `true`).")
    model: str | None = Field(default=None, description="Override the model name (default: `\"document-parse\"`).")
    ocr: str | None = Field(default=None, description="Override the OCR mode (e.g. `\"auto\"` or `\"force\"`, default: `\"auto\"`).")


class DoclingServeConfig(_ConfigBase):
    """Remote self-hosted `docling-serve` v1 converter."""

    type: Literal["docling_serve"] = "docling_serve"
    api_key: SecretStr | None = Field(default=None, description="Optional API key sent in the `X-Api-Key` header.")
    do_ocr: bool = Field(default=True, description="Enable OCR (`do_ocr`, default: `true`).")
    do_table_structure: bool = Field(default=True, description="Enable table structure extraction (`do_table_structure`, default: `true`).")
    endpoint: str | None = Field(default=None, description="`docling-serve` base URL (default: `\"http://localhost:5001\"`).")
    image_export_mode: str | None = Field(default=None, description="Override the `image_export_mode` form field.")
    ocr_engine: str | None = Field(default=None, description="OCR engine / preset name sent in the `ocr_engine` form field.")


class MistralConfig(_ConfigBase):
    """Remote Mistral OCR API converter."""

    type: Literal["mistral"] = "mistral"
    api_key: SecretStr | None = Field(default=None, description="Mistral API key. If omitted, falls back to the `MISTRAL_API_KEY` environment variable.")
    base_url: str | None = Field(default=None, description="Override the Mistral API base URL (default: `\"https://api.mistral.ai\"`).")
    image_min_size: int | None = Field(default=None, ge=0, le=4294967295, description="Minimum image size (in pixels) for image extraction.")
    model: str | None = Field(default=None, description="Override the OCR model name (default: `\"mistral-ocr-latest\"`).")


class AzureConfig(_ConfigBase):
    """Remote Azure AI Document Intelligence converter."""

    type: Literal["azure"] = "azure"
    api_key: SecretStr | None = Field(default=None, description="Azure Document Intelligence subscription key. If omitted, falls back to\n`AZURE_DOC_INTELLIGENCE_KEY`.")
    api_version: str | None = Field(default=None, description="Override the REST API version (default: `\"2024-11-30\"`).")
    endpoint: str | None = Field(default=None, description="Azure Document Intelligence endpoint URL. If omitted, falls back to\n`AZURE_DOC_INTELLIGENCE_ENDPOINT`.")
    features: list[str] = Field(default_factory=list, description="Optional add-on analysis features (e.g. `\"barcodes\"`, `\"formulas\"`, `\"ocrHighResolution\"`).")
    model: str | None = Field(default=None, description="Override the model ID (default: `\"prebuilt-layout\"`).")


class LlamaParseConfig(_ConfigBase):
    """Remote LlamaCloud LlamaParse converter."""

    type: Literal["llamaparse"] = "llamaparse"
    adaptive_long_table: bool = Field(default=True, description="Enable adaptive long-table parsing (default: `true`).")
    api_key: SecretStr | None = Field(default=None, description="LlamaCloud API key. If omitted, falls back to the `LLAMAPARSE_API_KEY` environment\nvariable.")
    base_url: str | None = Field(default=None, description="Override the LlamaParse API base URL (default: `\"https://api.cloud.llamaindex.ai\"`).")
    continuous_mode: bool = Field(default=True, description="Merge tables across pages when using a tier (default: `true`).")
    disable_ocr: bool = Field(default=False, description="Disable OCR for images embedded in documents (default: `false`).")
    html_tables: bool = Field(default=False, description="Output tables as HTML instead of Markdown (default: `false`).")
    parse_mode: str | None = Field(default=None, description="Legacy parse mode (e.g. `\"parse_page_with_llm\"`), used when `tier` is not set.")
    tier: str | None = Field(default=None, description="Parsing tier (e.g. `\"cost_effective\"`, `\"agentic\"`, `\"agentic_plus\"`). Takes precedence\nover `parse_mode`.")


class HybridConfig(_ConfigBase):
    """Hybrid PDF converter combining per-page OCR classification with local text and remote OCR
    converters.
    """

    type: Literal["hybrid"] = "hybrid"
    ocr: ConverterConfig = Field(description="OCR converter used for pages flagged by the classifier.")
    ocr_reasons: list[str] = Field(default_factory=lambda: ["scanned"], description="Classifier reasons that trigger the OCR converter (default: `[\"scanned\"]`).")
    text: ConverterConfig = Field(description="Local text converter used for digital pages.")


class RouterConfig(_ConfigBase):
    """Ordered MIME-type router; first matching route whose converter supports the MIME type wins."""

    type: Literal["router"] = "router"
    routes: list[RouteConfig] = Field(description="Ordered list of `(pattern, converter)` routes.")


ConverterConfig: TypeAlias = Annotated[
    UnpdfConfig
    | PdfOxideConfig
    | PdfLayoutConfig
    | UndocConfig
    | HtmlConfig
    | TextConfig
    | CalamineConfig
    | CsvConfig
    | DoclingConfig
    | DataLabConfig
    | UpstageConfig
    | DoclingServeConfig
    | MistralConfig
    | AzureConfig
    | LlamaParseConfig
    | HybridConfig
    | RouterConfig,
    Field(discriminator="type"),
]

RouteConfig.model_rebuild()
HybridConfig.model_rebuild()
RouterConfig.model_rebuild()

__all__ = [
    "AzureConfig",
    "CalamineConfig",
    "ConverterConfig",
    "CsvConfig",
    "CsvDelimiter",
    "DataLabConfig",
    "DoclingConfig",
    "DoclingServeConfig",
    "HtmlConfig",
    "HybridConfig",
    "LlamaParseConfig",
    "MistralConfig",
    "PdfLayoutConfig",
    "PdfOxideConfig",
    "RouteConfig",
    "RouterConfig",
    "TextConfig",
    "UndocConfig",
    "UnpdfConfig",
    "UpstageConfig",
]
