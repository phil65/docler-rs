"""Async Python bindings for `docler`: documents to Markdown with real page boundaries."""

import os
from typing import TYPE_CHECKING, Any

from ._docler_rs import (
    BackendError,
    ConfigError,
    ContractError,
    ConversionTimeoutError,
    DoclerError,
    Document,
    HttpError,
    Image,
    InvalidPageSelectionError,
    MissingConfigError,
    Page,
    PdfError,
    UnsupportedError,
    WrongPasswordError,
    __version__,
    config_schema,
    converters,
)
from ._docler_rs import Converter as _NativeConverter
from ._docler_rs import convert as _native_convert
from ._docler_rs import pdf_info as _native_pdf_info

if TYPE_CHECKING:
    from . import config as config
    from .config import ConverterConfig

# The native functions start their work on Tokio when *called* and need the running event loop
# for that, so `asyncio.run(native_convert(...))` fails. These wrappers are coroutines: calling
# them only creates the coroutine, the native call happens once it runs inside the loop.

type _Source = str | os.PathLike[str] | bytes


class Converter(_NativeConverter):
    """Reusable async document converter built from a config model, dict, or JSON string."""

    __slots__ = ()

    async def convert(
        self,
        source: _Source,
        *,
        pages: str | None = None,
        password: str | None = None,
        languages: list[str] | None = None,
        images: bool = True,
        mime_type: str | None = None,
        filename: str | None = None,
    ) -> Document:
        """Convert a file path or raw document bytes."""
        return await super().convert(
            source,
            pages=pages,
            password=password,
            languages=languages,
            images=images,
            mime_type=mime_type,
            filename=filename,
        )


async def convert(
    source: _Source,
    converter: ConverterConfig | dict[str, Any] | str | None = None,
    *,
    pages: str | None = None,
    password: str | None = None,
    languages: list[str] | None = None,
    images: bool = True,
    mime_type: str | None = None,
    filename: str | None = None,
) -> Document:
    """Convert a file path or raw bytes with a one-off converter configuration."""
    return await _native_convert(
        source,
        converter,
        pages=pages,
        password=password,
        languages=languages,
        images=images,
        mime_type=mime_type,
        filename=filename,
    )


async def pdf_info(source: _Source, *, password: str | None = None) -> dict[str, Any]:
    """Inspect a PDF file or raw PDF bytes off the event loop."""
    return await _native_pdf_info(source, password=password)


__all__ = [
    "BackendError",
    "ConfigError",
    "ContractError",
    "ConversionTimeoutError",
    "Converter",
    "DoclerError",
    "Document",
    "HttpError",
    "Image",
    "InvalidPageSelectionError",
    "MissingConfigError",
    "Page",
    "PdfError",
    "UnsupportedError",
    "WrongPasswordError",
    "__version__",
    "config",
    "config_schema",
    "convert",
    "converters",
    "pdf_info",
]


def __getattr__(name: str) -> object:
    if name == "config":
        import importlib

        module = importlib.import_module(".config", __name__)
        globals()["config"] = module
        return module
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
