from typing import TYPE_CHECKING

from ._docler_rs import (
    BackendError,
    ConfigError,
    ContractError,
    ConversionTimeoutError,
    Converter,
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
    convert,
    converters,
    pdf_info,
)

if TYPE_CHECKING:
    from . import config as config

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
