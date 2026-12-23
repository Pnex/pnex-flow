#!/usr/bin/env python3
"""Start the desktop application, wait for its runtime, stop it, and check that no process stays.

    python scripts/smoke-desktop.py /usr/bin/pnex-flow-ui

It needs a display (Xvfb on Linux). It uses a new user directory and port 21888.
"""

import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

PORT = 21888
URL = f"http://127.0.0.1:{PORT}"


def listens():
    with socket.socket() as s:
        s.settimeout(1)
        return s.connect_ex(("127.0.0.1", PORT)) == 0


def wait(what, check, seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if check():
            return
        time.sleep(0.2)
    raise AssertionError(f"not in {seconds} s: {what}")


def close(app):
    """As a user that closes the window. Windows has no signal for it."""
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(app.pid)], check=True)
    else:
        app.terminate()


def run(program, home, stop):
    log = home / "desktop" / "engine.log"
    app = subprocess.Popen([program], env={**os.environ, "PNEX_FLOW_HOME": str(home)})
    try:
        wait("the runtime listens", listens, 90)
        with urllib.request.urlopen(f"{URL}/api/health", timeout=10) as answer:
            assert json.load(answer)["status"] == "healthy"
        for page in ("/app/", "/?editor"):
            with urllib.request.urlopen(URL + page, timeout=10) as answer:
                assert b"<html" in answer.read().lower(), page
        time.sleep(5)
        assert app.poll() is None, f"the application ended with {app.returncode}"
        stop(app)
        app.wait(30)
        wait("the runtime stops", lambda: not listens(), 15)
        wait("the flows stop", lambda: "Bye!" in log.read_text(encoding="utf-8", errors="replace"), 15)
    except BaseException:
        app.kill()
        print(log.read_text(encoding="utf-8", errors="replace") if log.exists() else "no log", file=sys.stderr)
        raise


def main():
    assert not listens(), f"port {PORT} is in use"
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as directory:
        home = Path(directory)
        (home / "pnex-flow.toml").write_text(f'[ui-host]\nhost = "127.0.0.1"\nport = {PORT}\n', encoding="utf-8")
        run(sys.argv[1], home, close)
        print("ok: start and close")
        run(sys.argv[1], home, lambda app: app.kill())
        print("ok: the runtime stops when the application is killed")


if __name__ == "__main__":
    main()
