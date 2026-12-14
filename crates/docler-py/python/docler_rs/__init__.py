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
    PageImage,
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
from ._docler_rs import render_pages as _native_render_pages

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


async def render_pages(
    source: _Source,
    pages: str,
    *,
    region: tuple[float, float, float, float] | None = None,
    dpi: float = 150,
    max_size: int | None = None,
    timeout: float = 30,
    password: str | None = None,
) -> list[PageImage]:
    """Render pages of a PDF as PNG images: for forms, diagrams and scans.

    Args:
        source: Path or raw bytes of a PDF
        pages: 1-based page selection, e.g. ``"4"`` or ``"1-3,5"``
        region: Part of each page as ``(left, top, right, bottom)``, in fractions of its size
            from the top left: ``(0, 0.5, 1, 1)`` is the lower half
        dpi: Resolution (10 to 1200)
        max_size: Most pixels of the longer side; lowers the resolution where needed
        timeout: Most seconds for each page; ``ConversionTimeoutError`` beyond that
        password: PDF password
    """
    return await _native_render_pages(
        source,
        pages,
        region=region,
        dpi=dpi,
        max_size=max_size,
        timeout=timeout,
        password=password,
    )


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
    "PageImage",
    "PdfError",
    "UnsupportedError",
    "WrongPasswordError",
    "__version__",
    "config",
    "config_schema",
    "convert",
    "converters",
    "pdf_info",
    "render_pages",
]


def __getattr__(name: str) -> object:
    if name == "config":
        import importlib

        module = importlib.import_module(".config", __name__)
        globals()["config"] = module
        return module
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
