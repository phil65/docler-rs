"""The `docler-rs` / `docler` commands: the `docler` command line, compiled into the package."""

import signal
import sys

from ._docler_rs import cli_main


def main() -> None:
    """Run the command line with `sys.argv` and exit with its exit code."""
    # The conversion runs in Rust without the GIL, so Python's own Ctrl-C handler would only run
    # once it is done: let Ctrl-C end the process right away, as it does for the binary.
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    sys.exit(cli_main(sys.argv))
