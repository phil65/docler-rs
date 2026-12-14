"""The `docling` converter: without its extras, and with them where they are installed."""

import asyncio
from importlib.util import find_spec
import os
from pathlib import Path
import subprocess
import sys

import pytest

from docler_rs import BackendError, Converter, convert, render_pages
from docler_rs._docler_rs import docling_models_dir
from docler_rs._docling import onnxruntime_library

TESTS = Path(__file__).resolve().parents[3] / "tests"
REPORT = TESTS / "corpus" / "report.pdf"

needs_models = pytest.mark.skipif(
    find_spec("onnxruntime") is None or not (docling_models_dir() / "layout_heron.onnx").exists(),
    reason="needs the `docling` extra and `docler-rs models download`",
)


def _python(code: str, **env: str) -> subprocess.CompletedProcess[str]:
    """Run `code` in a process of its own: docling.rs looks for its library only once."""
    return subprocess.run(
        [sys.executable, "-c", code],
        env={k: v for k, v in os.environ.items() if not k.startswith(("ORT_", "DOCLING_"))} | env,
        capture_output=True,
        text=True,
        check=False,
    )


CONVERT_PDF = f"""
import asyncio, docler_rs
try:
    asyncio.run(docler_rs.convert({str(REPORT)!r}, {{"type": "docling"}}))
except docler_rs.MissingConfigError as e:
    print(e)
"""


def test_says_how_to_get_onnxruntime(tmp_path: Path) -> None:
    proc = _python(CONVERT_PDF, ORT_DYLIB_PATH=str(tmp_path / "missing"))
    assert "docler-rs[docling]" in proc.stdout, proc.stderr


@pytest.mark.skipif(find_spec("onnxruntime") is None, reason="needs the `docling` extra")
def test_says_how_to_get_the_models(tmp_path: Path) -> None:
    proc = _python(CONVERT_PDF, DOCLING_RS_MODELS_DIR=str(tmp_path))
    assert "docler-rs models download" in proc.stdout, proc.stderr


@pytest.mark.skipif(find_spec("onnxruntime") is None, reason="needs the `docling` extra")
def test_finds_the_library_of_the_onnxruntime_package() -> None:
    library = onnxruntime_library()
    assert library is not None
    assert library.stat().st_size > 5_000_000


@pytest.mark.parametrize(
    "config",
    [
        '{"type": "docling"}',
        {"type": "hybrid", "text": {"type": "unpdf"}, "ocr": {"type": "docling"}},
        {"type": "router", "routes": [{"pattern": "*", "converter": {"type": "docling"}}]},
    ],
)
@pytest.mark.parametrize("before", [{}, {"DOCLING_RS_MODELS_DIR": ""}])
def test_every_config_with_docling_prepares_it(config: object, before: dict[str, str]) -> None:
    # A child process shows the variables: `os.environ` does not have those set by Rust.
    code = f"""
import subprocess, sys, docler_rs
def models_dir():
    code = "import os; print(os.environ.get('DOCLING_RS_MODELS_DIR', ''))"
    return subprocess.check_output([sys.executable, "-c", code], text=True).strip()
docler_rs.Converter({{"type": "unpdf"}})
assert not models_dir()
docler_rs.Converter({config!r})
assert models_dir().endswith("docling-models"), models_dir()
"""
    proc = _python(code, **before)
    assert proc.returncode == 0, proc.stderr


def test_a_folder_of_the_user_stays(tmp_path: Path) -> None:
    code = """
import subprocess, sys, docler_rs
docler_rs.Converter({"type": "docling"})
code = "import os; print(os.environ['DOCLING_RS_MODELS_DIR'])"
print(subprocess.check_output([sys.executable, "-c", code], text=True).strip())
"""
    proc = _python(code, DOCLING_RS_MODELS_DIR=str(tmp_path))
    assert proc.stdout.strip() == str(tmp_path), proc.stderr


def test_reads_documents_without_models() -> None:
    async def run() -> None:
        for name in ("report.odt", "report.rtf", "report.epub"):
            doc = await convert(TESTS / "fixtures" / name, {"type": "docling"})
            assert "Quarterly Field Report" in doc.pages[0].markdown

    asyncio.run(run())


@needs_models
def test_reads_text_in_an_image() -> None:
    async def run() -> None:
        [page] = await render_pages(REPORT, "1")
        doc = await convert(page.data, {"type": "docling"}, mime_type="image/png")
        assert "visited twelve sites" in doc.pages[0].markdown
        assert "| Beta" in doc.pages[0].markdown

    asyncio.run(run())


@needs_models
def test_converts_a_folder_with_bad_files(tmp_path: Path) -> None:
    (tmp_path / "good.pdf").write_bytes(REPORT.read_bytes())
    (tmp_path / "bad.png").write_bytes(b"\x89PNG\r\n\x1a\n")

    async def run() -> None:
        converter = Converter({"type": "docling"})
        results = {path.name: result async for path, result in converter.convert_dir(tmp_path)}
        assert len(results["good.pdf"]) == 2
        assert isinstance(results["bad.png"], BackendError)

    asyncio.run(run())
