#!/usr/bin/env python3
"""Copy the runtime and its files to one directory, for the desktop application and the Docker image.

    python scripts/stage-package.py target/release/pnex-flow ui/engine
"""

import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def main():
    program, out = Path(sys.argv[1]), Path(sys.argv[2])
    ui_static = ROOT / "target" / "ui_static"
    for needed in (program, ui_static / "red/red.min.js", ui_static / "vendor/vendor.js", ui_static / "app/index.html"):
        if not needed.is_file():
            sys.exit(f"Missing file: {needed}")
    shutil.rmtree(out, ignore_errors=True)
    (out / "bin").mkdir(parents=True)
    shutil.copy(program, out / "bin")
    # The runtime finds its web files beside itself.
    shutil.copytree(ui_static, out / "bin" / "ui_static")
    (out / "shared" / "connectors").mkdir(parents=True)
    for manifest in sorted((ROOT / "connectors").glob("*.json")):
        shutil.copy(manifest, out / "shared" / "connectors")
    for name in ("LICENSE", "NOTICE"):
        shutil.copy(ROOT / name, out)


if __name__ == "__main__":
    main()
