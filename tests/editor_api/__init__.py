"""Harness of the editor API specs: a `pnex-flow` process with its own user directory.

The upstream specs of `@node-red/editor-api` mount one router on an express app with stubbed
runtime APIs. Here each test talks HTTP or websocket to the real server: the `pnex-flow` binary,
started with `pnex-flow.toml` (the `[web]` table holds the Node-RED settings), `flows.json` and the
other files of a temporary user directory.
"""

import http.client
import json
import os
import platform
import socket
import subprocess
import time
from pathlib import Path
from urllib.parse import urlencode

import tomlkit

REPO_ROOT = Path(__file__).resolve().parents[2]


def _binary() -> Path:
    target = os.getenv('PNEX_FLOW_BUILD_TARGET', '')
    profile = os.getenv('PNEX_FLOW_BUILD_PROFILE', 'debug')
    name = 'pnex-flow.exe' if platform.system() == 'Windows' else 'pnex-flow'
    return REPO_ROOT / 'target' / target / profile / name


def _overlay_static(root: Path, files: dict[str, str]) -> Path:
    """A working directory whose `target/ui_static` is the built one plus `files`.

    Each directory on the way to a new file is a real directory of links to the built entries, so
    the built directory never changes.
    """
    static = root / 'target' / 'ui_static'
    static.parent.mkdir(parents=True, exist_ok=True)
    static.symlink_to(REPO_ROOT / 'target' / 'ui_static', target_is_directory=True)
    for rel, content in files.items():
        current = static
        for part in Path(rel).parts[:-1]:
            if current.is_symlink():
                real = current.resolve()
                current.unlink()
                current.mkdir()
                for child in real.iterdir():
                    (current / child.name).symlink_to(child, target_is_directory=child.is_dir())
            current = current / part
            if not current.exists():
                current.mkdir()
        if current.is_symlink():
            real = current.resolve()
            current.unlink()
            current.mkdir()
            for child in real.iterdir():
                (current / child.name).symlink_to(child, target_is_directory=child.is_dir())
        target = current / Path(rel).name
        # A write goes through a link to the built file.
        target.unlink(missing_ok=True)
        target.write_text(content)
    return root


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


class Response:
    def __init__(self, status: int, headers: dict[str, str], body: bytes):
        self.status = status
        self.headers = headers
        self.body = body

    @property
    def text(self) -> str:
        return self.body.decode('utf-8')

    def json(self):
        return json.loads(self.body)


class RedServer:
    """A running `pnex-flow` with the Node-RED `settings` of its `[web]` table."""

    def __init__(self, user_dir: Path, settings: dict | None = None, flows: list | None = None,
                 config: dict | None = None, files: dict[str, str] | None = None, env: dict | None = None,
                 static_files: dict[str, str] | None = None, verbose: int = 1):
        self.user_dir = Path(user_dir)
        self.user_dir.mkdir(parents=True, exist_ok=True)
        doc = dict(config or {})
        doc['web'] = settings or {}
        (self.user_dir / 'pnex-flow.toml').write_text(tomlkit.dumps(doc))
        (self.user_dir / 'flows.json').write_text(json.dumps(flows or []))
        for name, content in (files or {}).items():
            path = self.user_dir / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        self.port = _free_port()
        self.verbose = verbose
        self.log_path = self.user_dir / 'pnex-flow.log'
        self.process = None
        self.env = {**os.environ, **(env or {})}
        self.cwd = _overlay_static(self.user_dir / '.cwd', static_files) if static_files else REPO_ROOT

    def start(self) -> 'RedServer':
        log = open(self.log_path, 'wb')
        self.process = subprocess.Popen(
            [str(_binary()), 'run', '--bind', f'127.0.0.1:{self.port}', '-u', str(self.user_dir), '-v',
             str(self.verbose)],
            cwd=self.cwd, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, env=self.env)
        log.close()
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                raise RuntimeError(f'pnex-flow exited: {self.log()}')
            try:
                with socket.create_connection(('127.0.0.1', self.port), timeout=0.2):
                    return self
            except OSError:
                time.sleep(0.05)
        self.stop()
        raise RuntimeError(f'pnex-flow did not listen: {self.log()}')

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()

    def log(self) -> str:
        return self.log_path.read_text(errors='replace') if self.log_path.exists() else ''

    def request(self, method: str, path: str, body=None, headers: dict | None = None) -> Response:
        headers = dict(headers or {})
        if body is not None and not isinstance(body, (bytes, str)):
            body = json.dumps(body)
            headers.setdefault('Content-Type', 'application/json')
        conn = http.client.HTTPConnection('127.0.0.1', self.port, timeout=10)
        try:
            conn.request(method, path, body=body, headers=headers)
            res = conn.getresponse()
            return Response(res.status, {k.lower(): v for k, v in res.getheaders()}, res.read())
        finally:
            conn.close()

    def get(self, path: str, headers: dict | None = None) -> Response:
        return self.request('GET', path, headers=headers)

    def post(self, path: str, body=None, headers: dict | None = None) -> Response:
        return self.request('POST', path, body, headers)

    def put(self, path: str, body=None, headers: dict | None = None) -> Response:
        return self.request('PUT', path, body, headers)

    def delete(self, path: str, headers: dict | None = None) -> Response:
        return self.request('DELETE', path, headers=headers)

    def ws_url(self, path: str = '/comms') -> str:
        return f'ws://127.0.0.1:{self.port}{path}'

    def __enter__(self):
        return self.start()

    def __exit__(self, *exc):
        self.stop()


def wait_for(predicate, timeout: float = 3.0, interval: float = 0.05):
    """Poll `predicate` until it returns a true value."""
    deadline = time.monotonic() + timeout
    while True:
        value = predicate()
        if value or time.monotonic() > deadline:
            return value
        time.sleep(interval)


# 'password' -> require('bcryptjs').hashSync('password', 8), as the upstream auth specs.
PASSWORD_HASH = '$2a$08$LpYMefvGZ3MjAfZGzcoyR.1BcfHh4wy4NpbN.cEny5aHnWOqjKOXK'


CORS_FUNCTION = ("`httpAdminCors.origin` as a JavaScript function or RegExp comes from `settings.js`: the settings of "
                 "PNeX Flow are TOML, which has neither, so an origin is a string, a boolean or a list")


def credentials(*users, **extra) -> dict:
    """An `adminAuth` setting of type `credentials`: each user is `(username, permissions)` or a
    dict, with the password `password`."""
    listed = [u if isinstance(u, dict) else {"username": u[0], "password": PASSWORD_HASH, "permissions": u[1]}
              for u in users]
    return {"type": "credentials", "users": listed, **extra}


def sessions_file(sessions: dict) -> dict:
    """The `files` of a user directory with these sessions in `.sessions.json` (upstream
    `storage.getSessions`). A session without `expires` gets one in an hour."""
    now = int(time.time() * 1000)
    full = {token: {"expires": now + 3600000, **session} for token, session in sessions.items()}
    return {'.sessions.json': json.dumps(full)}


def login(server, username='fred', password='password', scope='*', **fields) -> Response:
    """`POST /auth/token` with the OAuth2 password grant, as the editor sends it (form encoded)."""
    body = {"client_id": "node-red-editor", "grant_type": "password", "scope": scope,
            "username": username, "password": password, **fields}
    body = {k: v for k, v in body.items() if v is not None}
    return server.post('/auth/token', urlencode(body), {'Content-Type': 'application/x-www-form-urlencoded'})


def bearer(token: str) -> dict:
    return {'Authorization': f'Bearer {token}'}


class DebugSocket:
    """A `/comms` websocket client that keeps what the `debug` nodes publish (Node-RED's sidebar)."""

    def __init__(self, server: RedServer):
        from websockets.sync.client import connect
        self.ws = connect(server.ws_url(), open_timeout=3)
        self.ws.send(json.dumps({"subscribe": "debug"}))

    def messages(self, count: int, timeout: float = 3.0) -> list[dict]:
        """Wait for `count` debug records `{id, name, msg, format, property, path}`."""
        found = []
        deadline = time.monotonic() + timeout
        while len(found) < count and time.monotonic() < deadline:
            try:
                batch = json.loads(self.ws.recv(timeout=0.05))
            except TimeoutError:
                continue
            found.extend(m['data'] for m in (batch if isinstance(batch, list) else [batch])
                         if m.get('topic') == 'debug')
        assert len(found) >= count, f'{len(found)} debug messages, {count} expected'
        return found

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.ws.close()
