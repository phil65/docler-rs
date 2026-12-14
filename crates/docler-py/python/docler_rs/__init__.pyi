from __future__ import annotations

from collections.abc import AsyncGenerator, Iterable
import os
from pathlib import Path
from typing import Any, Literal, TypedDict

from . import config as config
from .config import ConverterConfig as ConverterConfigModel

__version__: str

type SourceInput = str | os.PathLike[str] | bytes
type ConverterConfigInput = ConverterConfigModel | dict[str, Any] | str
type PageUnit = Literal["pdf_page", "slide", "sheet", "explicit_break", "whole"]
type MarkerStyle = Literal["docler", "comment", "none"]

class PdfInfoDict(TypedDict):
    page_count: int
    file_size: int
    is_encrypted: bool
    title: str | None
    author: str | None

class ConverterInfoDict(TypedDict):
    name: str
    mime_types: list[str]
    remote: bool
    images: bool
    price_per_page_usd: float | None

class DoclerError(Exception): ...
class UnsupportedError(DoclerError): ...
class InvalidPageSelectionError(DoclerError): ...
class MissingConfigError(DoclerError): ...
class PdfError(DoclerError): ...
class WrongPasswordError(DoclerError): ...
class BackendError(DoclerError): ...

class HttpError(DoclerError):
    status: int | None
    retryable: bool

class ConversionTimeoutError(DoclerError): ...
class ContractError(DoclerError): ...
class ConfigError(DoclerError): ...

class Page:
    @property
    def number(self) -> int: ...
    @property
    def label(self) -> str | None: ...
    @property
    def markdown(self) -> str: ...
    @property
    def needs_ocr(self) -> bool | None: ...
    @property
    def extra(self) -> dict[str, Any]: ...
    def __repr__(self) -> str: ...

class Image:
    @property
    def id(self) -> str: ...
    @property
    def page(self) -> int | None: ...
    @property
    def mime_type(self) -> str: ...
    @property
    def data(self) -> bytes: ...
    @property
    def description(self) -> str | None: ...
    @property
    def filename(self) -> str: ...
    def __repr__(self) -> str: ...

class PageImage:
    @property
    def page(self) -> int: ...
    @property
    def width(self) -> int: ...
    @property
    def height(self) -> int: ...
    @property
    def mime_type(self) -> str: ...
    @property
    def data(self) -> bytes: ...
    @property
    def missing(self) -> list[str]: ...
    def __repr__(self) -> str: ...

class Document:
    @property
    def pages(self) -> tuple[Page, ...]: ...
    @property
    def images(self) -> tuple[Image, ...]: ...
    @property
    def unit(self) -> PageUnit: ...
    @property
    def metadata(self) -> dict[str, Any]: ...
    def page(self, number: int) -> Page | None: ...
    def markdown(self, markers: MarkerStyle = "docler") -> str: ...
    def to_dict(self) -> dict[str, Any]: ...
    def export_dir(
        self,
        path: str | os.PathLike[str],
        *,
        inline_images: bool = False,
    ) -> None: ...
    def __len__(self) -> int: ...
    def __repr__(self) -> str: ...

class Converter:
    def __init__(self, config: ConverterConfigInput) -> None: ...
    @property
    def name(self) -> str: ...
    @property
    def mime_types(self) -> list[str]: ...
    async def convert(
        self,
        source: SourceInput,
        *,
        pages: str | None = None,
        password: str | None = None,
        languages: list[str] | None = None,
        images: bool = True,
        mime_type: str | None = None,
        filename: str | None = None,
    ) -> Document: ...
    def convert_many(
        self,
        sources: Iterable[SourceInput],
        *,
        concurrency: int = 4,
        pages: str | None = None,
        languages: list[str] | None = None,
        images: bool = True,
    ) -> AsyncGenerator[tuple[int, Document | Exception]]: ...
    def convert_dir(
        self,
        path: str | os.PathLike[str],
        *,
        concurrency: int = 4,
        pages: str | None = None,
        languages: list[str] | None = None,
        images: bool = True,
    ) -> AsyncGenerator[tuple[Path, Document | Exception]]: ...
    def __repr__(self) -> str: ...

async def convert(
    source: SourceInput,
    converter: ConverterConfigInput | None = None,
    *,
    pages: str | None = None,
    password: str | None = None,
    languages: list[str] | None = None,
    images: bool = True,
    mime_type: str | None = None,
    filename: str | None = None,
) -> Document: ...

async def pdf_info(
    source: SourceInput,
    *,
    password: str | None = None,
) -> PdfInfoDict: ...

async def render_pages(
    source: SourceInput,
    pages: str,
    *,
    region: tuple[float, float, float, float] | None = None,
    dpi: float = 150,
    max_size: int | None = None,
    timeout: float = 30,
    password: str | None = None,
) -> list[PageImage]: ...

def converters() -> list[ConverterInfoDict]: ...
def config_schema() -> dict[str, Any]: ...
