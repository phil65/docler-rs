import asyncio
import json
from pathlib import Path

import pytest

import docler_rs
from docler_rs import (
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
    config_schema,
    convert,
    converters,
    pdf_info,
)

FIXTURES = Path(__file__).resolve().parents[3] / "tests" / "fixtures"


def test_convert_pdf_pages_from_path() -> None:
    async def run() -> None:
        doc = await convert(FIXTURES / "pdf_sample_page_nums.pdf", pages="2-3")
        assert isinstance(doc, Document)
        assert doc.unit == "pdf_page"
        assert len(doc) == 2
        assert [p.number for p in doc.pages] == [2, 3]
        assert all(isinstance(p, Page) for p in doc.pages)
        assert doc.page(2) is not None
        assert doc.page(2).number == 2
        assert doc.page(1) is None
        assert doc.page(-1) is None
        assert doc.metadata["converter"] == "unpdf"
        assert doc.metadata["mime_type"] == "application/pdf"
        assert "Document(" in repr(doc)
        assert "Page(" in repr(doc.pages[0])

        as_dict = doc.to_dict()
        assert as_dict["unit"] == "pdf_page"
        assert [p["number"] for p in as_dict["pages"]] == [2, 3]
        assert as_dict["metadata"]["converter"] == "unpdf"

        # Frozen instances reject attribute mutation
        with pytest.raises(AttributeError):
            doc.unit = "whole"  # type: ignore[misc]
        with pytest.raises(AttributeError):
            doc.pages[0].number = 99  # type: ignore[misc]

    asyncio.run(run())


def test_convert_pdf_pages_from_bytes() -> None:
    async def run() -> None:
        data = (FIXTURES / "pdf_sample_page_nums.pdf").read_bytes()
        doc = await convert(data, pages="2-3", mime_type="application/pdf")
        assert doc.unit == "pdf_page"
        assert [p.number for p in doc.pages] == [2, 3]

        # Also works via magic-byte detection without explicit mime_type
        doc_auto = await convert(data, pages="2-3", filename="sample.pdf")
        assert [p.number for p in doc_auto.pages] == [2, 3]
        assert doc_auto.metadata["source"] == "sample.pdf"

    asyncio.run(run())


def test_converter_reuse_with_asyncio_gather() -> None:
    async def run() -> None:
        conv = Converter({"type": "pdf_oxide"})
        assert conv.name == "pdf_oxide"
        assert "application/pdf" in conv.mime_types
        assert "pdf_oxide" in repr(conv)

        doc1, doc2 = await asyncio.gather(
            conv.convert(FIXTURES / "pdf_sample_page_nums.pdf", pages="1-2"),
            conv.convert(FIXTURES / "pdf_sample.pdf", pages="1"),
        )
        assert doc1.unit == "pdf_page"
        assert [p.number for p in doc1.pages] == [1, 2]
        assert doc2.unit == "pdf_page"
        assert [p.number for p in doc2.pages] == [1]

    asyncio.run(run())


def test_converter_from_json_string_and_secret_redaction() -> None:
    conv = Converter(json.dumps({"type": "unpdf"}))
    assert conv.name == "unpdf"

    # Explicit api_key is accepted and never leaked in repr
    secret = "sk-super-secret-value-12345"
    remote = Converter({"type": "mistral", "api_key": secret})
    assert remote.name == "mistral"
    assert secret not in repr(remote)


def test_markdown_markers() -> None:
    async def run() -> None:
        doc = await convert(FIXTURES / "pdf_sample_page_nums.pdf", pages="1-2")

        md_docler = doc.markdown()
        assert '<!-- docler:page_break {"next_page":1} -->' in md_docler
        assert '<!-- docler:page_break {"next_page":2} -->' in md_docler

        md_comment = doc.markdown("comment")
        assert "<!-- page 2 -->" in md_comment

        md_none = doc.markdown("none")
        assert "<!-- docler:page_break" not in md_none
        assert "<!-- page " not in md_none

        with pytest.raises(ValueError):
            doc.markdown("invalid")  # type: ignore[arg-type]

    asyncio.run(run())


def test_undoc_pptx_slides() -> None:
    async def run() -> None:
        doc = await convert(FIXTURES / "sample_3_slides.pptx", {"type": "undoc"})
        assert doc.unit == "slide"
        assert len(doc) == 3
        assert [p.number for p in doc.pages] == [1, 2, 3]

    asyncio.run(run())


def test_html_and_text_converters() -> None:
    async def run() -> None:
        doc = await convert(FIXTURES / "sample.html", {"type": "html"})
        assert doc.unit == "whole"
        assert [p.number for p in doc.pages] == [1]
        assert doc.metadata["title"] == "Sample Report"
        assert doc.metadata["author"] == "Ada Lovelace"
        assert "# Quarterly Report" in doc.pages[0].markdown
        assert "do-not-render" not in doc.pages[0].markdown
        assert [img.filename for img in doc.images] == ["img-0.png"]
        assert doc.images[0].data.startswith(b"\x89PNG")

        md = await convert(FIXTURES / "sample.md", {"type": "text"})
        assert md.unit == "whole"
        assert "[Logo](<assets/logo.png>)" in md.pages[0].markdown

        # Raw bytes need a MIME type; its charset parameter is honored.
        latin1 = await convert(
            "Grüße".encode("latin-1"),
            {"type": "text"},
            mime_type="text/plain; charset=iso-8859-1",
        )
        assert latin1.pages[0].markdown == "Grüße"

        with pytest.raises(BackendError):
            await convert("Grüße".encode("latin-1"), {"type": "text"}, mime_type="text/plain")

    asyncio.run(run())


def test_calamine_and_csv_converters() -> None:
    async def run() -> None:
        doc = await convert(FIXTURES / "sample_rich.ods", {"type": "calamine"}, pages="1,2")
        assert doc.unit == "sheet"
        assert [(p.number, p.label) for p in doc.pages] == [(1, "Sales"), (2, "Hidden")]
        assert doc.pages[1].extra["visibility"] == "hidden"
        assert "| 2026-01-15 | Nord | 3 | 9.99 | 29.97 | TRUE |" in doc.pages[0].markdown

        csv_doc = await convert(FIXTURES / "sample_semicolon.csv", {"type": "csv"})
        assert csv_doc.unit == "whole"
        assert csv_doc.metadata["extra"]["delimiter"] == "semicolon"
        assert "| Apfel | 1,50 | rot; süß |" in csv_doc.pages[0].markdown

        forced = await convert(
            b"a;b\n1;2\n", {"type": "csv", "delimiter": "comma"}, mime_type="text/csv"
        )
        assert forced.pages[0].markdown.startswith("| a;b |")

        with pytest.raises(ConfigError):
            Converter({"type": "csv", "delimiter": ","})

    asyncio.run(run())


def test_calls_are_coroutines_usable_with_asyncio_run() -> None:
    import inspect

    pdf = FIXTURES / "pdf_sample_page_nums.pdf"
    # Calling does no work and needs no event loop: the result is a plain coroutine.
    coro = convert(pdf, pages="1")
    assert inspect.iscoroutine(coro)
    doc = asyncio.run(coro)
    assert [p.number for p in doc.pages] == [1]

    conv = Converter({"type": "unpdf"})
    assert isinstance(conv, Converter)
    assert "unpdf" in repr(conv)
    assert len(asyncio.run(conv.convert(pdf))) == 3
    assert asyncio.run(pdf_info(pdf))["page_count"] == 3

    # Errors surface when awaited, like any coroutine.
    with pytest.raises(UnsupportedError):
        asyncio.run(convert(b"plain", mime_type="text/x-unknown"))


def test_invalid_page_selection_raises() -> None:
    async def run() -> None:
        with pytest.raises(InvalidPageSelectionError):
            await convert(FIXTURES / "pdf_sample_page_nums.pdf", pages="1-50")

        with pytest.raises(InvalidPageSelectionError):
            await convert(FIXTURES / "pdf_sample_page_nums.pdf", pages="not-a-range")

    asyncio.run(run())


def test_encrypted_pdf_password() -> None:
    async def run() -> None:
        encrypted_path = FIXTURES / "sample_encrypted.pdf"

        with pytest.raises(WrongPasswordError):
            await convert(encrypted_path)

        doc = await convert(encrypted_path, password="secret")
        assert doc.unit == "pdf_page"
        assert len(doc) >= 1

    asyncio.run(run())


def test_unsupported_mime_type_raises() -> None:
    async def run() -> None:
        with pytest.raises(UnsupportedError):
            await convert(FIXTURES / "sample_3_slides.pptx", {"type": "unpdf"})

    asyncio.run(run())


def test_missing_file_raises_os_error(tmp_path: Path) -> None:
    async def run() -> None:
        with pytest.raises(OSError):
            await convert(tmp_path / "does-not-exist.pdf")

    asyncio.run(run())


def test_invalid_config_raises_config_error() -> None:
    with pytest.raises(ConfigError):
        Converter({"type": "unpdf", "bogus": 1})

    with pytest.raises(ConfigError):
        Converter("{not valid json")

    async def run() -> None:
        with pytest.raises(ConfigError):
            await convert(FIXTURES / "pdf_sample.pdf", {"type": "unpdf", "bogus": 1})

    asyncio.run(run())


def test_missing_api_key_raises_missing_config_error(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("MISTRAL_API_KEY", raising=False)
    with pytest.raises(MissingConfigError):
        Converter({"type": "mistral"})

    async def run() -> None:
        with pytest.raises(MissingConfigError):
            await convert(FIXTURES / "pdf_sample.pdf", {"type": "mistral"})

    asyncio.run(run())


def test_pdf_info() -> None:
    async def run() -> None:
        path = FIXTURES / "pdf_sample_page_nums.pdf"
        info = await pdf_info(path)
        assert info["page_count"] >= 3
        assert info["file_size"] == path.stat().st_size
        assert info["is_encrypted"] is False
        assert "title" in info
        assert "author" in info

        # Also works from raw bytes
        info_bytes = await pdf_info(path.read_bytes())
        assert info_bytes["page_count"] == info["page_count"]

        # Encrypted PDF requires password
        enc = FIXTURES / "sample_encrypted.pdf"
        with pytest.raises(WrongPasswordError):
            await pdf_info(enc)
        enc_info = await pdf_info(enc, password="secret")
        assert enc_info["is_encrypted"] is True
        assert enc_info["page_count"] >= 1

    asyncio.run(run())


def test_converters_listing(monkeypatch: pytest.MonkeyPatch) -> None:
    # Must never require or read env API keys
    for var in (
        "MISTRAL_API_KEY",
        "DATALAB_API_KEY",
        "UPSTAGE_API_KEY",
        "LLAMAPARSE_API_KEY",
        "AZURE_DOC_INTELLIGENCE_ENDPOINT",
        "AZURE_DOC_INTELLIGENCE_KEY",
    ):
        monkeypatch.delenv(var, raising=False)

    items = converters()
    assert isinstance(items, list)
    names = {item["name"] for item in items}
    assert "unpdf" in names
    assert "pdf_oxide" in names
    assert "undoc" in names
    assert "html" in names
    assert "text" in names
    assert "calamine" in names
    assert "csv" in names
    assert "mistral" in names

    for item in items:
        assert isinstance(item["name"], str)
        assert isinstance(item["mime_types"], list)
        assert isinstance(item["remote"], bool)
        assert isinstance(item["images"], bool)
        assert item["price_per_page_usd"] is None or isinstance(item["price_per_page_usd"], float)


def test_config_schema() -> None:
    schema = config_schema()
    assert isinstance(schema, dict)
    assert len(schema) > 0


def test_export_dir(tmp_path: Path) -> None:
    async def run() -> None:
        doc = await convert(FIXTURES / "pdf_sample_page_nums.pdf", pages="1-2")
        out_dir = tmp_path / "export"
        doc.export_dir(out_dir)

        md_file = out_dir / "document.md"
        assert md_file.is_file()
        content = md_file.read_text(encoding="utf-8")
        assert '<!-- docler:page_break {"next_page":1} -->' in content

        for img in doc.images:
            assert isinstance(img, Image)
            assert isinstance(img.data, bytes)
            assert img.filename.startswith(img.id)
            assert repr(img.data) not in repr(img)

        inline_dir = tmp_path / "export_inline"
        doc.export_dir(inline_dir, inline_images=True)
        assert (inline_dir / "document.md").is_file()

    asyncio.run(run())


def test_http_error_attributes() -> None:
    async def run() -> None:
        async def handle(
            reader: asyncio.StreamReader, writer: asyncio.StreamWriter
        ) -> None:
            await reader.read(4096)
            writer.write(
                b"HTTP/1.1 400 Bad Request\r\n"
                b"Content-Type: application/json\r\n"
                b"Content-Length: 15\r\n"
                b"Connection: close\r\n\r\n"
                b'{"error":"bad"}'
            )
            await writer.drain()
            writer.close()
            await writer.wait_closed()

        server = await asyncio.start_server(handle, "127.0.0.1", 0)
        port = server.sockets[0].getsockname()[1]
        async with server:
            conv = Converter(
                {
                    "type": "mistral",
                    "api_key": "test-key",
                    "base_url": f"http://127.0.0.1:{port}",
                }
            )
            with pytest.raises(HttpError) as exc_info:
                await conv.convert(FIXTURES / "pdf_sample.pdf", pages="1")
            assert exc_info.value.status == 400
            assert exc_info.value.retryable is False

    asyncio.run(run())


def test_exception_hierarchy() -> None:
    assert issubclass(DoclerError, Exception)
    subclasses = [
        UnsupportedError,
        InvalidPageSelectionError,
        MissingConfigError,
        PdfError,
        WrongPasswordError,
        BackendError,
        HttpError,
        ConversionTimeoutError,
        ContractError,
        ConfigError,
    ]
    for cls in subclasses:
        assert issubclass(cls, DoclerError)
        assert issubclass(cls, Exception)

    assert hasattr(docler_rs, "__version__")


def test_document_pages_and_images_are_built_once() -> None:
    async def run() -> None:
        doc = await docler_rs.convert(FIXTURES / "pdf_sample_page_nums.pdf")
        assert doc.pages is doc.pages
        assert doc.images is doc.images
        assert isinstance(doc.pages, tuple)
        assert [p.number for p in doc.pages] == list(range(1, len(doc) + 1))

    asyncio.run(run())


def test_render_pages() -> None:
    async def render() -> None:
        pdf = FIXTURES / "pdf_sample_page_nums.pdf"
        images = await docler_rs.render_pages(pdf, "2-3", max_size=300)
        assert [image.page for image in images] == [2, 3]
        for image in images:
            assert max(image.width, image.height) == 300
            assert image.mime_type == "image/png"
            assert image.data.startswith(b"\x89PNG")
            assert image.missing == []
        [half] = await docler_rs.render_pages(pdf.read_bytes(), "2", region=(0, 0.5, 1, 1))
        [whole] = await docler_rs.render_pages(pdf, "2")
        assert half.width == whole.width
        assert abs(whole.height - 2 * half.height) <= 1
        with pytest.raises(ValueError, match="region"):
            await docler_rs.render_pages(pdf, "1", region=(0.5, 0, 0.5, 1))
        with pytest.raises(docler_rs.ConversionTimeoutError, match="page 2"):
            await docler_rs.render_pages(pdf, "2", timeout=0)
        with pytest.raises(ValueError, match="timeout -1"):
            await docler_rs.render_pages(pdf, "2", timeout=-1)
        with pytest.raises(docler_rs.InvalidPageSelectionError):
            await docler_rs.render_pages(pdf, "99")
        with pytest.raises(docler_rs.WrongPasswordError):
            await docler_rs.render_pages(FIXTURES / "sample_encrypted.pdf", "1")

    asyncio.run(render())
