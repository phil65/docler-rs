"""The `docler-rs` / `docler` console scripts and `python -m docler_rs` (the compiled-in CLI)."""

import os
from pathlib import Path
import subprocess
import sys
import sysconfig

import pytest

import docler_rs

FIXTURES = Path(__file__).resolve().parents[3] / "tests" / "fixtures"


def _script(name: str) -> Path:
    suffix = ".exe" if os.name == "nt" else ""
    return Path(sysconfig.get_path("scripts")) / f"{name}{suffix}"


def _run(*args: str | Path, command: list[str] | None = None) -> subprocess.CompletedProcess[str]:
    base = command if command is not None else [sys.executable, "-m", "docler_rs"]
    return subprocess.run(
        [*base, *map(str, args)],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )


@pytest.mark.parametrize("name", ["docler-rs", "docler"])
def test_console_scripts_are_installed(name: str) -> None:
    script = _script(name)
    assert script.exists(), f"{script} missing"
    proc = _run("--version", command=[str(script)])
    assert proc.returncode == 0, proc.stderr
    assert docler_rs.__version__ in proc.stdout


def test_convert_pages_to_stdout() -> None:
    proc = _run("convert", FIXTURES / "pdf_sample_page_nums.pdf", "--pages", "2-3")
    assert proc.returncode == 0, proc.stderr
    assert '<!-- docler:page_break {"next_page":2} -->' in proc.stdout
    assert '{"next_page":1}' not in proc.stdout


def test_export_dir_writes_markdown_and_images(tmp_path: Path) -> None:
    proc = _run("convert", FIXTURES / "sample.html", "-c", "html", "--export-dir", tmp_path)
    assert proc.returncode == 0, proc.stderr
    markdown = (tmp_path / "document.md").read_text(encoding="utf-8")
    assert "# Quarterly Report" in markdown
    assert "![Growth chart](img-0.png)" in markdown
    assert (tmp_path / "img-0.png").read_bytes().startswith(b"\x89PNG")


def test_info_lists_pages_that_need_ocr() -> None:
    proc = _run("info", FIXTURES / "sample_mixed_scanned.pdf")
    assert proc.returncode == 0, proc.stderr
    assert "Pages: 2" in proc.stdout
    assert "Needs OCR: 2" in proc.stdout


def test_exit_codes() -> None:
    failed = _run("convert", FIXTURES / "does-not-exist.pdf")
    assert failed.returncode == 1
    assert failed.stderr.startswith("Error:")
    usage = _run("no-such-command")
    assert usage.returncode == 2
    # The HTTP server is not part of the Python package's CLI.
    assert _run("serve").returncode == 2
