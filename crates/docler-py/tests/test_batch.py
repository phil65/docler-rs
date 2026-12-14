"""`Converter.convert_many` and `Converter.convert_dir`."""

import asyncio
from pathlib import Path

import pytest

from docler_rs import Converter, Document, InvalidPageSelectionError, UnsupportedError

FIXTURES = Path(__file__).resolve().parents[3] / "tests" / "fixtures"
PDF = FIXTURES / "pdf_sample_page_nums.pdf"


def test_convert_many_yields_every_result() -> None:
    async def run() -> None:
        sources = [PDF, PDF.read_bytes(), FIXTURES / "missing.pdf", FIXTURES / "sample.txt"]
        results = {
            index: result
            async for index, result in Converter({"type": "unpdf"}).convert_many(
                sources, pages="2-3", concurrency=2
            )
        }
        assert sorted(results) == [0, 1, 2, 3]
        for index in (0, 1):
            assert isinstance(results[index], Document)
            assert [page.number for page in results[index].pages] == [2, 3]
        assert isinstance(results[2], FileNotFoundError)
        assert isinstance(results[3], UnsupportedError)

    asyncio.run(run())


def test_convert_many_checks_its_arguments_first() -> None:
    async def run(**kwargs: object) -> None:
        async for _ in Converter({"type": "unpdf"}).convert_many([PDF, 1], **kwargs):
            pytest.fail("no result expected")

    with pytest.raises(TypeError, match="source must be"):
        asyncio.run(run())
    with pytest.raises((InvalidPageSelectionError, TypeError)):
        asyncio.run(run(pages="x"))


@pytest.mark.parametrize("source", ["report.pdf", b"%PDF-1.7"])
def test_convert_many_does_not_take_a_single_source(source: str | bytes) -> None:
    async def run() -> None:
        async for _ in Converter({"type": "unpdf"}).convert_many(source):
            pytest.fail("no result expected")

    with pytest.raises(TypeError, match="several"):
        asyncio.run(run())


def test_convert_many_without_sources() -> None:
    async def run() -> list[object]:
        return [item async for item in Converter({"type": "text"}).convert_many([])]

    assert asyncio.run(run()) == []


def test_leaving_the_loop_stops_the_conversions() -> None:
    async def run() -> None:
        results = Converter({"type": "unpdf"}).convert_many([PDF] * 200, concurrency=2)
        async for _, result in results:
            assert isinstance(result, Document)
            break
        await results.aclose()

    asyncio.run(asyncio.wait_for(run(), timeout=30))


def test_convert_dir_takes_the_files_it_can_read(tmp_path: Path) -> None:
    (tmp_path / "sub").mkdir()
    (tmp_path / "a.txt").write_text("first")
    (tmp_path / "sub" / "b.md").write_text("# second")
    (tmp_path / "c.pdf").write_bytes(PDF.read_bytes())

    async def run() -> None:
        converter = Converter({"type": "text"})
        results = {path: result async for path, result in converter.convert_dir(tmp_path)}
        assert set(results) == {tmp_path / "a.txt", tmp_path / "sub" / "b.md"}
        assert results[tmp_path / "a.txt"].pages[0].markdown.strip() == "first"

        with pytest.raises(NotADirectoryError):
            async for _ in converter.convert_dir(tmp_path / "missing"):
                pass

    asyncio.run(run())
