import asyncio
import importlib.util
import subprocess
import sys
from pathlib import Path
from typing import Any

import pydantic
import pytest

import docler_rs
from docler_rs import Converter, config_schema, convert
from docler_rs.config import (
    AzureConfig,
    CalamineConfig,
    ConverterConfig,
    CsvConfig,
    DataLabConfig,
    DoclingConfig,
    DoclingServeConfig,
    HtmlConfig,
    HybridConfig,
    LlamaParseConfig,
    MistralConfig,
    PdfLayoutConfig,
    PdfOxideConfig,
    RouteConfig,
    RouterConfig,
    TextConfig,
    UndocConfig,
    UnpdfConfig,
    UpstageConfig,
)

CRATE_ROOT = Path(__file__).resolve().parents[1]
FIXTURES = Path(__file__).resolve().parents[3] / "tests" / "fixtures"
GENERATOR_SCRIPT = CRATE_ROOT / "scripts" / "generate_config_models.py"

TAG_TO_MODEL: dict[str, type[pydantic.BaseModel]] = {
    "unpdf": UnpdfConfig,
    "pdf_oxide": PdfOxideConfig,
    "pdf_layout": PdfLayoutConfig,
    "undoc": UndocConfig,
    "html": HtmlConfig,
    "text": TextConfig,
    "calamine": CalamineConfig,
    "csv": CsvConfig,
    "docling": DoclingConfig,
    "datalab": DataLabConfig,
    "upstage": UpstageConfig,
    "docling_serve": DoclingServeConfig,
    "mistral": MistralConfig,
    "azure": AzureConfig,
    "llamaparse": LlamaParseConfig,
    "hybrid": HybridConfig,
    "router": RouterConfig,
}


def test_generator_check_passes_on_committed_file() -> None:
    proc = subprocess.run(
        [sys.executable, str(GENERATOR_SCRIPT), "--check"],
        cwd=CRATE_ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, f"generator --check failed:\n{proc.stdout}\n{proc.stderr}"


def test_generator_fails_loudly_on_unknown_schema_construct() -> None:
    spec = importlib.util.spec_from_file_location("generate_config_models", GENERATOR_SCRIPT)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)

    bad_schema: dict[str, Any] = {
        "title": "ConverterConfig",
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": False,
                "required": ["type"],
                "properties": {
                    "type": {"type": "string", "const": "custom"},
                    "weird": {"type": "number"},
                },
            }
        ],
    }
    with pytest.raises(mod.SchemaError):
        mod.generate_source(bad_schema)


def _load_generator() -> Any:
    spec = importlib.util.spec_from_file_location("generate_config_models", GENERATOR_SCRIPT)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _schema_with(defs: dict[str, Any], prop: dict[str, Any]) -> dict[str, Any]:
    return {
        "title": "ConverterConfig",
        "$defs": defs,
        "oneOf": [
            {
                "type": "object",
                "additionalProperties": False,
                "required": ["type"],
                "properties": {"type": {"type": "string", "const": "custom"}, "field": prop},
            }
        ],
    }


def test_generator_renders_string_enums_and_nullable_refs() -> None:
    mod = _load_generator()
    nullable_ref = {"anyOf": [{"$ref": "#/$defs/Mode"}, {"type": "null"}]}
    described = {
        "description": "A mode.",
        "oneOf": [
            {"type": "string", "const": "fast", "description": "Fast."},
            {"type": "string", "const": "slow"},
        ],
    }
    plain = {"type": "string", "enum": ["fast", "slow"]}
    for mode_schema in (described, plain):
        source = mod.generate_source(_schema_with({"Mode": mode_schema}, nullable_ref))
        assert 'Mode: TypeAlias = Literal["fast", "slow"]' in source
        assert "field: Mode | None = Field(default=None)" in source
        assert "Mode.model_rebuild()" not in source
        # The alias precedes every model, so pydantic resolves it without a rebuild.
        assert source.index("Mode: TypeAlias") < source.index("class CustomConfig")


def test_generator_rejects_unsupported_enum_and_any_of_shapes() -> None:
    mod = _load_generator()
    string = {"type": "string"}
    bad_cases = [
        ({"Mode": {"type": "integer", "enum": [1, 2]}}, {"$ref": "#/$defs/Mode"}),
        ({"Mode": {"type": "string", "enum": ["a", "a"]}}, {"$ref": "#/$defs/Mode"}),
        ({}, {"anyOf": [string, {"type": "boolean"}]}),
        ({}, {"anyOf": [string, {"type": "null"}, {"type": "boolean"}]}),
        ({}, {"anyOf": [{"type": "array", "items": string}, {"type": "null"}]}),
    ]
    for defs, prop in bad_cases:
        with pytest.raises(mod.SchemaError):
            mod.generate_source(_schema_with(defs, prop))


def test_every_schema_variant_matches_model_fields_and_required() -> None:
    schema = config_schema()
    one_of = schema["oneOf"]
    schema_tags = [variant["properties"]["type"]["const"] for variant in one_of]
    assert set(schema_tags) == set(TAG_TO_MODEL)

    for variant in one_of:
        props = variant["properties"]
        tag = props["type"]["const"]
        model_cls = TAG_TO_MODEL[tag]

        assert set(model_cls.model_fields) == set(props)
        # `type` has a default literal on the concrete class, while all other required
        # schema properties must be required Pydantic fields.
        expected_required = set(variant.get("required", [])) - {"type"}
        actual_required = {
            name for name, info in model_cls.model_fields.items() if info.is_required()
        }
        assert actual_required == expected_required

    route_schema = schema["$defs"]["RouteConfig"]
    assert set(RouteConfig.model_fields) == set(route_schema["properties"])
    assert {
        name for name, info in RouteConfig.model_fields.items() if info.is_required()
    } == set(route_schema["required"])


def test_type_adapter_validation_and_rejection() -> None:
    adapter = pydantic.TypeAdapter(ConverterConfig)

    parsed = adapter.validate_python({"type": "mistral", "model": "x"})
    assert isinstance(parsed, MistralConfig)
    assert parsed.model == "x"
    assert parsed.type == "mistral"

    with pytest.raises(pydantic.ValidationError):
        adapter.validate_python({"type": "mistral", "unknown_field": 123})

    with pytest.raises(pydantic.ValidationError):
        adapter.validate_python({"type": "nonexistent_backend"})

    # uint32 bounds on image_min_size
    assert MistralConfig(image_min_size=0).image_min_size == 0
    assert MistralConfig(image_min_size=4_294_967_295).image_min_size == 4_294_967_295
    with pytest.raises(pydantic.ValidationError):
        MistralConfig(image_min_size=-1)
    with pytest.raises(pydantic.ValidationError):
        MistralConfig(image_min_size=4_294_967_296)


def test_typed_configs_convert_pdf() -> None:
    async def run() -> None:
        pdf_path = FIXTURES / "pdf_sample_page_nums.pdf"

        conv = Converter(UnpdfConfig())
        doc = await conv.convert(pdf_path, pages="2-3")
        assert [p.number for p in doc.pages] == [2, 3]

        doc_oxide = await convert(pdf_path, PdfOxideConfig(), pages="1-2")
        assert [p.number for p in doc_oxide.pages] == [1, 2]
        assert doc_oxide.metadata["converter"] == "pdf_oxide"

    asyncio.run(run())


def test_secret_redaction_and_to_config_dict() -> None:
    secret = "sk-test-secret"
    cfg = MistralConfig(api_key=pydantic.SecretStr(secret))
    assert secret not in repr(cfg)

    # Also accepts plain str at runtime
    cfg_from_str = MistralConfig(api_key=secret)  # type: ignore[arg-type]
    assert secret not in repr(cfg_from_str)

    conv = Converter(cfg_from_str)
    assert conv.name == "mistral"
    assert secret not in repr(conv)

    config_dict = cfg_from_str.to_config_dict()
    assert config_dict == {"type": "mistral", "api_key": secret}


def test_composite_hybrid_and_router_configs() -> None:
    hybrid_cfg = HybridConfig(text=UnpdfConfig(), ocr=MistralConfig(api_key=pydantic.SecretStr("k")))
    hybrid = Converter(hybrid_cfg)
    assert hybrid.name == "hybrid(unpdf+mistral)"
    assert hybrid_cfg.to_config_dict() == {
        "type": "hybrid",
        "ocr": {"type": "mistral", "api_key": "k"},
        "ocr_reasons": ["scanned"],
        "text": {"type": "unpdf"},
    }

    router_cfg = RouterConfig(
        routes=[
            RouteConfig(pattern="application/pdf", converter=UnpdfConfig()),
            RouteConfig(pattern="application/*", converter=UndocConfig()),
        ]
    )
    router = Converter(router_cfg)
    assert router.name == "router"


def test_schema_array_defaults() -> None:
    schema = config_schema()
    by_tag = {v["properties"]["type"]["const"]: v for v in schema["oneOf"]}

    hybrid_default = by_tag["hybrid"]["properties"]["ocr_reasons"]["default"]
    h1 = HybridConfig(text=UnpdfConfig(), ocr=UnpdfConfig())
    h2 = HybridConfig(text=UnpdfConfig(), ocr=UnpdfConfig())
    assert h1.ocr_reasons == hybrid_default == ["scanned"]
    h1.ocr_reasons.append("low_density")
    assert h2.ocr_reasons == ["scanned"]

    a1 = AzureConfig()
    a2 = AzureConfig()
    assert a1.features == []
    a1.features.append("formulas")
    assert a2.features == []


def test_lazy_config_import_and_invalid_to_config_dict() -> None:
    proc = subprocess.run(
        [
            sys.executable,
            "-c",
            "import sys, docler_rs; assert 'pydantic' not in sys.modules; "
            "_ = docler_rs.config.UnpdfConfig(); assert 'pydantic' in sys.modules",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, f"lazy import check failed:\n{proc.stdout}\n{proc.stderr}"

    class BadReturn:
        def to_config_dict(self) -> list[str]:
            return ["not", "a", "dict"]

    with pytest.raises(TypeError):
        Converter(BadReturn())  # type: ignore[arg-type]

    class NotCallable:
        to_config_dict = 123

    with pytest.raises(TypeError):
        Converter(NotCallable())  # type: ignore[arg-type]

    assert docler_rs.config.UnpdfConfig is UnpdfConfig
