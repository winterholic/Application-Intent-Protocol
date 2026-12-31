"""Compatibility entrypoint for the original post-order evidence lane."""

import subprocess
import sys
from pathlib import Path

# Preserve historical script invocation and module test imports until all
# downstream references migrate; the actual recorder is independently owned.
sys.path.insert(0, str(Path(__file__).resolve().parents[3]))
from tools.record_command import main as _record_main


def main():
    return _record_main(namespace="flaskbb-post-order-evidence")


if __name__ == "__main__":
    raise SystemExit(main())
