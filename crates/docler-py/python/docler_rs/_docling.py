"""Where the `docling` converter finds ONNX Runtime; called by the Rust code."""

import importlib.util
from pathlib import Path
import sys

# The library in the `onnxruntime` package; on Linux and macOS its name has the version.
_LIBRARY = {"win32": "onnxruntime.dll", "darwin": "libonnxruntime.*dylib"}.get(
    sys.platform, "libonnxruntime.so*"
)


def onnxruntime_library() -> Path | None:
    """The library of the installed `onnxruntime` package, which is not imported for it."""
    spec = importlib.util.find_spec("onnxruntime")
    for location in (spec and spec.submodule_search_locations) or ():
        if libraries := sorted((Path(location) / "capi").glob(_LIBRARY)):
            return libraries[-1]
    return None
