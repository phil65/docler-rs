#!/usr/bin/env python3
"""Generate typed Pydantic v2 config models from `docler_rs.config_schema()`.

Usage:
    uv run python scripts/generate_config_models.py          # regenerate config.py
    uv run python scripts/generate_config_models.py --check  # exit 1 on drift
"""

from __future__ import annotations

import argparse
import difflib
import json
import re
import sys
from pathlib import Path
from typing import Any

OUTPUT_PATH = Path(__file__).resolve().parents[1] / "python" / "docler_rs" / "config.py"

_TOP_LEVEL_KEYS = frozenset({"$schema", "title", "description", "oneOf", "$defs"})
_OBJECT_KEYS = frozenset({"type", "additionalProperties", "description", "properties", "required"})
_REF_KEYS = frozenset({"$ref", "description", "default"})
_STRING_KEYS = frozenset({"type", "description", "default", "writeOnly"})
_BOOL_KEYS = frozenset({"type", "description", "default"})
_INT_KEYS = frozenset({"type", "format", "minimum", "maximum", "description", "default"})
_ARRAY_KEYS = frozenset({"type", "items", "description", "default"})
_NULLABLE_KEYS = frozenset({"anyOf", "description", "default"})
_ENUM_DEF_KEYS = frozenset({"oneOf", "description"})
_ENUM_LIST_DEF_KEYS = frozenset({"type", "enum", "description"})
_ENUM_MEMBER_KEYS = frozenset({"type", "const", "description"})

# What a `$defs` entry renders as: a model class (may need `model_rebuild()` when it references
# other definitions) or a `Literal[...]` alias of string values (emitted before every model).
_MODEL = "model"
_ENUM = "enum"

_UINT32_MAX = 4_294_967_295
_TAG_PATTERN = re.compile(r"^[a-z][a-z0-9_]*$")
_IDENT_PATTERN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")

_TAG_CLASS_NAME_OVERRIDES: dict[str, str] = {
    "datalab": "DataLabConfig",
    "llamaparse": "LlamaParseConfig",
}


class SchemaError(ValueError):
    """Raised when `docler_rs.config_schema()` contains an unsupported construct."""


def _tag_to_class_name(tag: str) -> str:
    if not _TAG_PATTERN.match(tag):
        raise SchemaError(f"unsupported converter tag {tag!r}")
    if tag in _TAG_CLASS_NAME_OVERRIDES:
        return _TAG_CLASS_NAME_OVERRIDES[tag]
    return "".join(part.capitalize() for part in tag.split("_")) + "Config"


def _check_keys(obj: dict[str, Any], allowed: frozenset[str], context: str) -> None:
    unknown = set(obj) - allowed
    if unknown:
        raise SchemaError(f"{context}: unsupported schema keys {sorted(unknown)}")


def _py_literal(value: Any, context: str) -> str:
    if value is None:
        return "None"
    if isinstance(value, bool):
        return "True" if value else "False"
    if isinstance(value, int):
        return repr(value)
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, list):
        items = ", ".join(_py_literal(item, f"{context}[]") for item in value)
        return f"[{items}]"
    raise SchemaError(f"{context}: unsupported default literal {value!r}")


def _format_docstring(text: str, indent: str = "    ") -> list[str]:
    escaped = text.replace("\\", "\\\\").replace('"""', '\\"\\"\\"')
    if "\n" not in escaped:
        return [f'{indent}"""{escaped}"""']
    lines = escaped.splitlines()
    out = [f'{indent}"""{lines[0]}']
    for line in lines[1:]:
        out.append(f"{indent}{line}" if line else "")
    out.append(f'{indent}"""')
    return out


def _validate_object_schema(schema: Any, context: str) -> dict[str, Any]:
    if not isinstance(schema, dict):
        raise SchemaError(f"{context}: expected object schema dict, got {type(schema).__name__}")
    _check_keys(schema, _OBJECT_KEYS, context)
    if schema.get("type") != "object":
        raise SchemaError(f"{context}: expected type='object', got {schema.get('type')!r}")
    if schema.get("additionalProperties") is not False:
        raise SchemaError(
            f"{context}: expected additionalProperties=false, got {schema.get('additionalProperties')!r}"
        )
    props = schema.get("properties")
    if not isinstance(props, dict):
        raise SchemaError(f"{context}: missing or invalid 'properties'")
    required = schema.get("required", [])
    if not isinstance(required, list) or not all(isinstance(r, str) for r in required):
        raise SchemaError(f"{context}: invalid 'required' list")
    missing = [r for r in required if r not in props]
    if missing:
        raise SchemaError(f"{context}: required properties not in 'properties': {missing}")
    desc = schema.get("description")
    if desc is not None and not isinstance(desc, str):
        raise SchemaError(f"{context}: invalid 'description'")
    return schema


def _translate_type(
    prop_schema: Any,
    known_defs: dict[str, str],
    context: str,
) -> tuple[str, dict[str, str], bool, bool, bool]:
    """Translate a JSON schema property/item into Python typing info.

    Returns `(type_expr, constraints, is_nullable, is_array, has_ref)`.
    """
    if not isinstance(prop_schema, dict):
        raise SchemaError(f"{context}: expected schema dict, got {type(prop_schema).__name__}")

    if "description" in prop_schema and not isinstance(prop_schema["description"], str):
        raise SchemaError(f"{context}: description must be a string")

    if "$ref" in prop_schema:
        _check_keys(prop_schema, _REF_KEYS, context)
        ref = prop_schema["$ref"]
        if not isinstance(ref, str):
            raise SchemaError(f"{context}: $ref must be a string")
        if ref == "#":
            return "ConverterConfig", {}, False, False, True
        prefix = "#/$defs/"
        if ref.startswith(prefix):
            def_name = ref.removeprefix(prefix)
            if def_name not in known_defs:
                raise SchemaError(f"{context}: unknown $defs target {ref!r}")
            return def_name, {}, False, False, known_defs[def_name] == _MODEL
        raise SchemaError(f"{context}: unsupported $ref {ref!r}")

    if "anyOf" in prop_schema:
        return _translate_nullable(prop_schema, known_defs, context)

    if "type" not in prop_schema:
        raise SchemaError(f"{context}: schema has neither 'type' nor '$ref': {prop_schema!r}")

    raw_type = prop_schema["type"]
    if isinstance(raw_type, str):
        base_type = raw_type
        nullable = False
    elif isinstance(raw_type, list) and len(raw_type) == 2 and "null" in raw_type:
        non_null = [t for t in raw_type if t != "null"]
        if len(non_null) != 1 or not isinstance(non_null[0], str):
            raise SchemaError(f"{context}: unsupported nullable type {raw_type!r}")
        base_type = non_null[0]
        nullable = True
    else:
        raise SchemaError(f"{context}: unsupported type declaration {raw_type!r}")

    if base_type == "string":
        _check_keys(prop_schema, _STRING_KEYS, context)
        write_only = prop_schema.get("writeOnly", False)
        if not isinstance(write_only, bool):
            raise SchemaError(f"{context}: writeOnly must be a bool")
        py_type = "SecretStr" if write_only else "str"
        if nullable:
            py_type = f"{py_type} | None"
        return py_type, {}, nullable, False, False

    if base_type == "boolean":
        _check_keys(prop_schema, _BOOL_KEYS, context)
        py_type = "bool | None" if nullable else "bool"
        return py_type, {}, nullable, False, False

    if base_type == "integer":
        _check_keys(prop_schema, _INT_KEYS, context)
        fmt = prop_schema.get("format")
        if fmt != "uint32":
            raise SchemaError(f"{context}: unsupported integer format {fmt!r}")
        if prop_schema.get("minimum") != 0:
            raise SchemaError(
                f"{context}: expected minimum=0 for uint32, got {prop_schema.get('minimum')!r}"
            )
        if "maximum" in prop_schema and prop_schema["maximum"] != _UINT32_MAX:
            raise SchemaError(
                f"{context}: unexpected maximum for uint32: {prop_schema['maximum']!r}"
            )
        py_type = "int | None" if nullable else "int"
        return py_type, {"ge": "0", "le": str(_UINT32_MAX)}, nullable, False, False

    if base_type == "array":
        _check_keys(prop_schema, _ARRAY_KEYS, context)
        if "items" not in prop_schema:
            raise SchemaError(f"{context}: array schema missing 'items'")
        item_type, item_constraints, _, _, item_has_ref = _translate_type(
            prop_schema["items"], known_defs, f"{context}.items"
        )
        if item_constraints:
            raise SchemaError(
                f"{context}: constraints on array items are not supported: {item_constraints}"
            )
        py_type = f"list[{item_type}]"
        if nullable:
            py_type = f"{py_type} | None"
        return py_type, {}, nullable, True, item_has_ref

    raise SchemaError(f"{context}: unsupported JSON schema type {base_type!r}")


def _translate_nullable(
    prop_schema: dict[str, Any],
    known_defs: dict[str, str],
    context: str,
) -> tuple[str, dict[str, str], bool, bool, bool]:
    """Translate `{"anyOf": [<schema>, {"type": "null"}]}` into `<type> | None`."""
    _check_keys(prop_schema, _NULLABLE_KEYS, context)
    options = prop_schema["anyOf"]
    if not isinstance(options, list) or len(options) != 2 or {"type": "null"} not in options:
        raise SchemaError(f"{context}: anyOf must be exactly one schema plus {{'type': 'null'}}")
    inner = next(option for option in options if option != {"type": "null"})
    py_type, constraints, nullable, is_array, has_ref = _translate_type(
        inner, known_defs, f"{context}.anyOf"
    )
    if nullable or is_array:
        raise SchemaError(f"{context}: anyOf may only make a non-null, non-array schema nullable")
    return f"{py_type} | None", constraints, True, False, has_ref


def _enum_values(schema: Any, context: str) -> list[str] | None:
    """The string values of a string-enum `$defs` entry, or `None` if it is not one.

    Two shapes: `{"type": "string", "enum": [...]}`, and (when the Rust variants have doc
    comments) `{"oneOf": [{"type": "string", "const": ..., "description": ...}, ...]}`.
    """
    if not isinstance(schema, dict):
        return None
    if "enum" in schema:
        _check_keys(schema, _ENUM_LIST_DEF_KEYS, context)
        values = schema["enum"]
        if schema.get("type") != "string" or not isinstance(values, list):
            raise SchemaError(f"{context}: only string enums are supported")
    elif "oneOf" in schema and "type" not in schema:
        _check_keys(schema, _ENUM_DEF_KEYS, context)
        members = schema["oneOf"]
        if not isinstance(members, list):
            raise SchemaError(f"{context}: oneOf must be a list")
        values = []
        for idx, member in enumerate(members):
            if not isinstance(member, dict):
                raise SchemaError(f"{context}.oneOf[{idx}]: expected a dict")
            _check_keys(member, _ENUM_MEMBER_KEYS, f"{context}.oneOf[{idx}]")
            if member.get("type") != "string" or "const" not in member:
                raise SchemaError(f"{context}.oneOf[{idx}]: only string consts are supported")
            values.append(member["const"])
    else:
        return None
    if not values or not all(isinstance(v, str) for v in values) or len(set(values)) != len(values):
        raise SchemaError(f"{context}: enum values must be unique strings")
    return values


def _render_enum_alias(name: str, schema: dict[str, Any], values: list[str]) -> list[str]:
    lines: list[str] = []
    desc = schema.get("description")
    if desc is not None:
        if not isinstance(desc, str):
            raise SchemaError(f"$defs.{name}: invalid 'description'")
        lines.extend(f"# {line}".rstrip() for line in desc.splitlines())
    literals = ", ".join(_py_literal(v, f"$defs.{name}") for v in values)
    lines.append(f"{name}: TypeAlias = Literal[{literals}]")
    return lines


def _render_field(
    name: str,
    prop_schema: dict[str, Any],
    *,
    is_required: bool,
    known_defs: dict[str, str],
    context: str,
) -> tuple[str, bool]:
    if not _IDENT_PATTERN.match(name):
        raise SchemaError(f"{context}: invalid Python identifier {name!r}")

    py_type, constraints, nullable, is_array, has_ref = _translate_type(
        prop_schema, known_defs, context
    )
    field_args: list[str] = []

    has_default = "default" in prop_schema
    if is_required:
        if has_default:
            raise SchemaError(f"{context}: required property must not also specify a default")
    elif has_default:
        default_val = prop_schema["default"]
        if is_array:
            if not isinstance(default_val, list):
                raise SchemaError(
                    f"{context}: array default must be a list, got {default_val!r}"
                )
            if not default_val:
                field_args.append("default_factory=list")
            else:
                lit = _py_literal(default_val, f"{context}.default")
                field_args.append(f"default_factory=lambda: {lit}")
        else:
            lit = _py_literal(default_val, f"{context}.default")
            field_args.append(f"default={lit}")
    elif nullable:
        field_args.append("default=None")
    elif is_array:
        field_args.append("default_factory=list")
    else:
        raise SchemaError(
            f"{context}: optional property without default is neither nullable nor an array"
        )

    for k, v in constraints.items():
        field_args.append(f"{k}={v}")

    if "description" in prop_schema:
        desc_lit = _py_literal(prop_schema["description"], f"{context}.description")
        field_args.append(f"description={desc_lit}")

    if field_args:
        args_str = ", ".join(field_args)
        return f"    {name}: {py_type} = Field({args_str})", has_ref
    return f"    {name}: {py_type}", has_ref


def _render_model(
    class_name: str,
    obj_schema: dict[str, Any],
    *,
    tag: str | None,
    known_defs: dict[str, str],
    context: str,
) -> tuple[list[str], bool]:
    lines: list[str] = [f"class {class_name}(_ConfigBase):"]
    desc = obj_schema.get("description")
    if desc:
        lines.extend(_format_docstring(desc))
        lines.append("")

    props: dict[str, Any] = obj_schema["properties"]
    required_set = set(obj_schema.get("required", []))
    has_any_ref = False

    ordered_names: list[str] = []
    if tag is not None:
        ordered_names.append("type")
    for prop_name in props:
        if tag is not None and prop_name == "type":
            continue
        ordered_names.append(prop_name)

    for prop_name in ordered_names:
        if tag is not None and prop_name == "type":
            tag_lit = _py_literal(tag, f"{context}.properties.type")
            lines.append(f"    type: Literal[{tag_lit}] = {tag_lit}")
            continue
        field_line, has_ref = _render_field(
            prop_name,
            props[prop_name],
            is_required=prop_name in required_set,
            known_defs=known_defs,
            context=f"{context}.properties.{prop_name}",
        )
        has_any_ref = has_any_ref or has_ref
        lines.append(field_line)

    if len(lines) == 1:
        lines.append("    pass")

    return lines, has_any_ref


def generate_source(schema: dict[str, Any]) -> str:
    """Render the complete `docler_rs/config.py` module source from a JSON schema dict."""
    if not isinstance(schema, dict):
        raise SchemaError(f"top-level schema must be a dict, got {type(schema).__name__}")
    _check_keys(schema, _TOP_LEVEL_KEYS, "root")

    if schema.get("title") != "ConverterConfig":
        raise SchemaError(f"unexpected root title: {schema.get('title')!r}")

    one_of = schema.get("oneOf")
    if not isinstance(one_of, list) or not one_of:
        raise SchemaError("root schema must contain a non-empty 'oneOf' list")

    raw_defs = schema.get("$defs", {})
    if not isinstance(raw_defs, dict):
        raise SchemaError("'$defs' must be a dict")

    enum_defs: dict[str, list[str]] = {}
    for def_name, def_schema in raw_defs.items():
        if not _IDENT_PATTERN.match(def_name):
            raise SchemaError(f"invalid $defs identifier {def_name!r}")
        values = _enum_values(def_schema, f"$defs.{def_name}")
        if values is not None:
            enum_defs[def_name] = values
    known_defs = {name: _ENUM if name in enum_defs else _MODEL for name in raw_defs}

    seen_names: set[str] = {"_ConfigBase", "ConverterConfig"}
    seen_tags: set[str] = set()
    rebuild_models: list[str] = []
    def_blocks: list[list[str]] = []
    enum_blocks: list[list[str]] = []
    variant_blocks: list[list[str]] = []
    variant_names: list[str] = []
    def_names: list[str] = []

    for def_name, def_schema in raw_defs.items():
        if def_name in seen_names:
            raise SchemaError(f"duplicate class name {def_name!r}")
        seen_names.add(def_name)
        def_names.append(def_name)
        if def_name in enum_defs:
            enum_blocks.append(_render_enum_alias(def_name, def_schema, enum_defs[def_name]))
            continue
        validated = _validate_object_schema(def_schema, f"$defs.{def_name}")
        block, has_ref = _render_model(
            def_name,
            validated,
            tag=None,
            known_defs=known_defs,
            context=f"$defs.{def_name}",
        )
        def_blocks.append(block)
        if has_ref:
            rebuild_models.append(def_name)

    for idx, variant in enumerate(one_of):
        ctx = f"oneOf[{idx}]"
        validated = _validate_object_schema(variant, ctx)
        props = validated["properties"]
        required_set = set(validated.get("required", []))
        if "type" not in props or "type" not in required_set:
            raise SchemaError(f"{ctx}: variant must require a 'type' discriminator property")
        type_prop = props["type"]
        if (
            not isinstance(type_prop, dict)
            or set(type_prop) != {"type", "const"}
            or type_prop.get("type") != "string"
            or not isinstance(type_prop.get("const"), str)
        ):
            raise SchemaError(f"{ctx}: unsupported discriminator schema {type_prop!r}")

        tag = type_prop["const"]
        if tag in seen_tags:
            raise SchemaError(f"{ctx}: duplicate converter tag {tag!r}")
        seen_tags.add(tag)

        class_name = _tag_to_class_name(tag)
        if class_name in seen_names:
            raise SchemaError(f"{ctx}: duplicate class name {class_name!r}")
        seen_names.add(class_name)
        variant_names.append(class_name)

        block, has_ref = _render_model(
            class_name,
            validated,
            tag=tag,
            known_defs=known_defs,
            context=f"{ctx}({tag})",
        )
        variant_blocks.append(block)
        if has_ref:
            rebuild_models.append(class_name)

    lines: list[str] = [
        "# Generated from `docler_rs.config_schema()` — DO NOT EDIT BY HAND.",
        "# Regenerate from `crates/docler-py` with:",
        "#     uv run python scripts/generate_config_models.py",
        "",
        "from __future__ import annotations",
        "",
        "from typing import Annotated, Any, Literal, TypeAlias",
        "",
        "from pydantic import BaseModel, ConfigDict, Field, SecretStr",
        "",
        "",
        "def _to_config_value(value: Any) -> Any:",
        "    if isinstance(value, SecretStr):",
        "        return value.get_secret_value()",
        "    if isinstance(value, _ConfigBase):",
        "        return value.to_config_dict()",
        "    if isinstance(value, list):",
        "        return [_to_config_value(item) for item in value]",
        "    if isinstance(value, dict):",
        "        return {k: _to_config_value(v) for k, v in value.items() if v is not None}",
        "    return value",
        "",
        "",
        "class _ConfigBase(BaseModel):",
        '    model_config = ConfigDict(extra="forbid")',
        "",
        "    def to_config_dict(self) -> dict[str, Any]:",
        '        """Return the JSON-compatible dict expected by Rust, revealing secrets."""',
        "        out: dict[str, Any] = {}",
        "        for name in self.__class__.model_fields:",
        "            value = getattr(self, name)",
        "            if value is None:",
        "                continue",
        "            out[name] = _to_config_value(value)",
        "        return out",
    ]

    for block in enum_blocks:
        lines.extend(["", ""])
        lines.extend(block)

    for block in def_blocks:
        lines.extend(["", ""])
        lines.extend(block)

    for block in variant_blocks:
        lines.extend(["", ""])
        lines.extend(block)

    union_expr = "\n    | ".join(variant_names)
    lines.extend(
        [
            "",
            "",
            "ConverterConfig: TypeAlias = Annotated[",
            f"    {union_expr},",
            '    Field(discriminator="type"),',
            "]",
        ]
    )

    if rebuild_models:
        lines.append("")
        for model_name in rebuild_models:
            lines.append(f"{model_name}.model_rebuild()")

    all_exports = sorted(["ConverterConfig", *def_names, *variant_names])
    lines.extend(["", "__all__ = ["])
    for export_name in all_exports:
        lines.append(f'    "{export_name}",')
    lines.append("]")
    lines.append("")

    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Generate Pydantic config models from docler_rs.config_schema()."
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="Check that the committed config.py matches the generated output.",
    )
    args = parser.parse_args(argv)

    import docler_rs

    expected = generate_source(docler_rs.config_schema())

    if args.check:
        if not OUTPUT_PATH.is_file():
            print(f"{OUTPUT_PATH} does not exist. Run without --check to generate it.", file=sys.stderr)
            return 1
        actual = OUTPUT_PATH.read_text(encoding="utf-8")
        if actual != expected:
            diff = difflib.unified_diff(
                actual.splitlines(keepends=True),
                expected.splitlines(keepends=True),
                fromfile=str(OUTPUT_PATH),
                tofile="generated",
            )
            sys.stderr.writelines(diff)
            return 1
        return 0

    OUTPUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT_PATH.write_text(expected, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
