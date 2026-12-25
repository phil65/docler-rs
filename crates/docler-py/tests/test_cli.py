"""The `docler-rs` console script and `python -m docler_rs` (the compiled-in CLI)."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib.metadata import distribution
import json
import os
from pathlib import Path
import subprocess
import sys
import sysconfig
from threading import Thread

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


def test_render_writes_an_image_per_page(tmp_path: Path) -> None:
    pdf = FIXTURES / "pdf_sample_page_nums.pdf"
    proc = _run("render", pdf, "--pages", "1,3", "--max-size", "200", "-o", tmp_path / "out")
    assert proc.returncode == 0, proc.stderr
    files = sorted((tmp_path / "out").iterdir())
    assert [file.name for file in files] == [f"{pdf.stem}-p1.png", f"{pdf.stem}-p3.png"]
    assert all(file.read_bytes().startswith(b"\x89PNG") for file in files)
    assert proc.stdout.split() == [str(file) for file in files]


@pytest.mark.parametrize("region", ["0,0,1", "0,0.5,1,0.5", "a,0,1,1"])
def test_render_refuses_a_bad_region(region: str) -> None:
    proc = _run("render", FIXTURES / "pdf_sample.pdf", "--pages", "1", "--region", region)
    assert proc.returncode == 2
    assert "--region" in proc.stderr


def test_console_script_is_installed() -> None:
    proc = _run("--version", command=[str(_script("docler-rs"))])
    assert proc.returncode == 0, proc.stderr
    assert proc.stdout.strip() == f"docler-rs {docler_rs.__version__}"
    # `docler` is the command of the Python docler, which may be installed next to this one.
    scripts = {ep.name for ep in distribution("docler-rs").entry_points}
    assert scripts == {"docler-rs"}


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


@pytest.mark.parametrize("output", ["stdout", "json", "export-dir"])
def test_a_failed_file_does_not_cost_the_others(tmp_path: Path, output: str) -> None:
    good, bad, last = (tmp_path / name for name in ("good.csv", "bad.csv", "last.csv"))
    good.write_text("a,b\n1,2\n")
    bad.write_bytes(b"a,b\n\xff,1\n")
    last.write_text("c,d\n3,4\n")
    out = tmp_path / "out"
    options = {"stdout": [], "json": ["--json"], "export-dir": ["--export-dir", out]}[output]
    missing = tmp_path / "missing.csv"
    proc = _run("convert", "-c", "csv", good, bad, missing, last, *options)

    assert proc.returncode == 1
    errors = proc.stderr.splitlines()
    assert errors[0].startswith(f"Error: {bad}: ")
    assert errors[1].startswith(f"Error: {missing}: ")
    assert errors[2] == "Error: 2 of 4 files failed"
    if output == "export-dir":
        assert sorted(path.name for path in out.iterdir()) == ["good", "last"]
        assert "| 3 | 4 |" in (out / "last" / "document.md").read_text(encoding="utf-8")
    elif output == "json":
        assert [doc["metadata"]["source"] for doc in json.loads(proc.stdout)] == [
            str(good),
            str(last),
        ]
    else:
        assert "| 1 | 2 |" in proc.stdout
        assert "| 3 | 4 |" in proc.stdout


def test_a_partial_result_replaces_no_older_one(tmp_path: Path) -> None:
    good, bad = tmp_path / "good.csv", tmp_path / "bad.csv"
    good.write_text("a,b\n1,2\n")
    bad.write_bytes(b"a,b\n\xff,1\n")
    out, partial = tmp_path / "all.md", tmp_path / "all.partial.md"
    out.touch()  # as `mktemp` does
    assert _run("convert", "-c", "csv", good, bad, "-o", out).returncode == 1
    assert "| 1 | 2 |" in out.read_text(encoding="utf-8")

    out.write_text("older")
    proc = _run("convert", "-c", "csv", good, bad, "-o", out)
    assert proc.returncode == 1
    assert f"Warning: {out} is kept, the incomplete result is in {partial}" in proc.stderr
    assert out.read_text(encoding="utf-8") == "older"
    assert "| 1 | 2 |" in partial.read_text(encoding="utf-8")

    assert _run("convert", "-c", "csv", good, good, "-o", out).returncode == 0
    assert "| 1 | 2 |" in out.read_text(encoding="utf-8")


@pytest.mark.parametrize(("status", "requests"), [(401, 2), (403, 2), (500, 4), (None, 0)])
def test_an_error_for_all_files_stops(tmp_path: Path, status: int | None, requests: int) -> None:
    received = []

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self) -> None:
            self.rfile.read(int(self.headers["Content-Length"]))
            received.append(self.path)
            answer = {"status": "success", "document": {"md_content": "text"}}
            self.send_response(200 if len(received) == 1 else status or 0)
            self.end_headers()
            self.wfile.write(json.dumps(answer).encode())

        def log_message(self, format: str, *args: object) -> None: ...

    # Without `status`, nothing listens on the port
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler, bind_and_activate=False)
    with server:
        server.server_bind()
        if status is not None:
            server.server_activate()
            Thread(target=server.serve_forever, daemon=True).start()
        config = tmp_path / "config.json"
        endpoint = f"http://127.0.0.1:{server.server_address[1]}"
        config.write_text(json.dumps({"type": "docling_serve", "endpoint": endpoint}))
        proc = _run("convert", "-c", config, *[FIXTURES / "sample.html"] * 4)
        if status is not None:
            server.shutdown()
    assert proc.returncode == 1
    assert len(received) == requests
    assert ("text" in proc.stdout) == (status is not None)
    failed = {500: "3 of 4 files failed", None: "1 of 4 files failed, 3 not tried"}
    expected = failed.get(status, "1 of 4 files failed, 2 not tried")
    assert proc.stderr.splitlines()[-1] == f"Error: {expected}"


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
