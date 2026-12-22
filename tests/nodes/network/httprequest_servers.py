"""Test servers of Node-RED's `21-httprequest_spec.js`, in Python.

Upstream runs an express app on HTTP, HTTPS and HTTPS-with-client-cert, two `proxy` servers (one
with Basic auth) and a raw socket that answers broken headers. This module starts the same set on
127.0.0.1, in daemon threads, and mirrors the express behaviour the specs assert on: `res.send`
and `res.json` content types and ETag, `cookie-parser` with `decode: String`, `bodyParser.raw`,
`req.query` (qs), `req.rawHeaders`, multer's file objects, express `res.redirect`.
"""

import base64
import hashlib
import json
import os
import re
import selectors
import socket
import socketserver
import ssl
import threading
import time
import urllib.parse
from email import message_from_bytes
from email.policy import default as email_policy
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SSL_DIR = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", "..", "3rd-party", "node-red",
                                       "test", "resources", "ssl"))
SERVER_CRT = os.path.join(SSL_DIR, "server.crt")
SERVER_KEY = os.path.join(SSL_DIR, "server.key")
TEST_PFX = os.path.join(SSL_DIR, "test.pfx")

DIGEST_PASSWORD = "digest-test-password"


def _to_int32(x: int) -> int:
    x &= 0xFFFFFFFF
    return x - (1 << 32) if x >= (1 << 31) else x


def _fold(h: int, text: str) -> int:
    if not text:
        return h
    for unit in memoryview(text.encode("utf-16-le")).cast("H"):  # JS charCodeAt: UTF-16 code units
        h = _to_int32(_to_int32(_to_int32(h) << 5) - h + unit)
    return h * -2 if h < 0 else h


def _fold_value(h: int, value, key: str) -> int:
    type_tag = {str: "[object String]", dict: "[object Object]", type(None): "[object Null]"}[type(value)]
    js_type = {str: "string", dict: "object", type(None): "object"}[type(value)]
    h = _fold(_fold(_fold(h, key), type_tag), js_type)
    if value is None:
        return _fold(h, "null")
    if isinstance(value, dict):
        for k in sorted(value):
            h = _fold_value(h, value[k], k)
        return _fold(h, "[object Object]")
    return _fold(h, value)


def hash_sum(value) -> str:
    """npm `hash-sum` 2.0 for objects of strings: the `x-node-red-request-node` header value."""
    return format(_fold_value(0, value, ""), "x").rjust(8, "0")


assert hash_sum({"content-type": "text/plain"}) == "44c4f7bf"  # node -e 'require("hash-sum")(...)'
assert hash_sum({}) == "59322f29"


def parse_cookies(header: str) -> dict:
    """`cookie.parse(header, {decode: String})`: first occurrence wins, quotes stripped, no decoding."""
    cookies = {}
    for pair in header.split(";"):
        if "=" not in pair:
            continue
        key, value = pair.split("=", 1)
        key, value = key.strip(), value.strip()
        if len(value) >= 2 and value[0] == '"' and value[-1] == '"':
            value = value[1:-1]
        cookies.setdefault(key, value)
    return cookies


def parse_query(query: str) -> dict:
    """The part of express' `qs` the specs use: `a=1` and `c[0]...=v` (an array)."""
    result = {}
    for key, value in urllib.parse.parse_qsl(query, keep_blank_values=True):
        m = re.match(r"^([^\[]+)\[(\d+)\]", key)
        if m:
            result.setdefault(m.group(1), []).append(value)
        else:
            result[key] = value
    return result


def _etag(body: bytes) -> str:
    digest = base64.b64encode(hashlib.sha1(body).digest()).decode()[:27]
    return f'W/"{len(body):x}-{digest}"'


class _AppHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _read_body(self) -> bytes | None:
        if "chunked" in self.headers.get("Transfer-Encoding", "").lower():
            body = b""
            while True:
                size = int(self.rfile.readline().split(b";")[0].strip(), 16)
                if size == 0:
                    self.rfile.readline()
                    return body
                body += self.rfile.read(size)
                self.rfile.readline()
        length = self.headers.get("Content-Length")
        if length is None:
            return None
        return self.rfile.read(int(length))

    def _send(self, status, body=b"", content_type=None, headers=(), etag=True):
        self.send_response_only(status)
        self.send_header("X-Powered-By", "Express")
        for key, value in headers:
            self.send_header(key, value)
        if status not in (204, 304):
            if content_type:
                self.send_header("Content-Type", content_type)
            if etag and body:
                self.send_header("ETag", _etag(body))
            self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD" and status not in (204, 304):
            self.wfile.write(body)

    def _send_text(self, status, text, headers=()):  # express res.send(string)
        self._send(status, text.encode(), "text/html; charset=utf-8", headers)

    def _send_json(self, status, obj, headers=()):  # express res.json(obj)
        self._send(status, json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode(),
                   "application/json; charset=utf-8", headers)

    def _redirect(self, url, headers=()):  # express res.redirect(url)
        self._send(302, f"Found. Redirecting to {url}".encode(), "text/plain; charset=utf-8",
                   [*headers, ("Location", url)])

    def _lower_headers(self) -> dict:
        result = {}
        for key, value in self.headers.items():
            key = key.lower()
            result[key] = f"{result[key]}, {value}" if key in result else value
        return result

    def _dispatch(self):
        state = self.server.state
        path, _, query = self.path.partition("?")
        body = self._read_body()
        headers = self._lower_headers()
        method = self.command
        cookies = parse_cookies(headers.get("cookie", ""))
        # bodyParser.raw({type: "*/*"}): no body (or no content type) leaves `req.body = {}`.
        body_text = body.decode("utf-8", "replace") if body is not None and "content-type" in headers \
            else "[object Object]"

        if method == "OPTIONS":
            return self._send(200)
        if method == "POST" and path == "/file-upload":
            return self._send_json(200, self._multipart(body or b""))
        if method in ("POST", "PUT", "PATCH", "TRACE") and path in (
                "/postInspect", "/putInspect", "/patchInspect", "/traceInspect"):
            return self._send_json(200, {"body": body_text, "headers": headers})
        if method == "DELETE" and path == "/deleteInspect":
            return self._send(204)
        if method == "HEAD" and path == "/headInspect":
            return self._send(204)
        if method != "GET":
            return self._send(404, f"Cannot {method} {path}".encode(), "text/html; charset=utf-8")

        if path == "/statusCode204":
            return self._send(204)
        if path == "/text":
            return self._send_text(200, "hello")
        if path == "/redirectToText":
            return self._send(302, headers=[("Location", state["base"] + "/text")])
        if path == "/json-valid":
            return self._send_json(200, {"a": 1})
        if path == "/json-invalid":
            return self._send(200, b"{a:1", "application/json; charset=utf-8")
        if path == "/headersInspect":
            return self._send_text(200, "a", [("x-test-header", "bar")])
        if path == "/timeout":
            time.sleep(10)
            return self._send_text(200, "hello")
        if path == "/timeout50ms":
            time.sleep(0.05)
            return self._send_text(200, "hello")
        if path == "/checkCookie":
            return self._send_json(200, cookies)
        if path == "/setCookie":
            return self._send_text(200, "", [("Set-Cookie", "data=hello; Path=/")])
        if path == "/authenticate":
            auth = headers.get("authorization", "")
            if auth.startswith("Basic"):
                name, _, password = base64.b64decode(auth.split(" ", 1)[1]).decode().partition(":")
                return self._send_json(200, {"name": name, "pass": password, "user": name})
            if auth.startswith("Bearer"):
                return self._send_json(200, {"token": auth[7:]})
            return self._send(200, b"", "application/json; charset=utf-8")
        digest_routes = {
            "/authenticate-digest-md5": ("MD5", False, None),
            "/authenticate-digest-md5-sess": ("MD5", True, "auth"),
            "/authenticate-digest-md5-qop": ("MD5", False, "auth"),
            "/authenticate-digest-sha-256": ("SHA-256", False, "auth"),
            "/authenticate-digest-sha-512-256": ("SHA-512-256", False, "auth"),
        }
        if path in digest_routes:
            return self._digest(path, headers, *digest_routes[path])
        if path == "/proxyAuthenticate":
            return self._send_json(200, {"headers": headers})
        if path.startswith("/redirectHeaders"):
            state["receivedHeaders"][headers.get("host", "") + self.path] = headers
            if path == "/redirectHeadersReturn":
                return self._send(200)
            base = state["base" if path == "/redirectHeadersToSameDomain" else "different_base"]
            return self._redirect(base + "/redirectHeadersReturn")
        if path == "/redirectDelayed":
            params = parse_query(query)
            time.sleep(int(params["delay"]) / 1000)
            return self._redirect(state["base"] + "/redirectReturn",
                                  [("Set-Cookie", f"sess={params['id']}; Path=/")])
        if path in ("/redirectToSameDomain", "/redirectToDifferentDomain", "/redirectMultipleTimes",
                    "/redirectReturn"):
            state["receivedCookies"][headers.get("host", "") + self.path] = cookies
            if path == "/redirectToSameDomain":
                return self._redirect(state["base"] + "/redirectReturn",
                                      [("Set-Cookie", "redirectToSameDomainCookie=same1; Path=/")])
            if path == "/redirectToDifferentDomain":
                return self._redirect(state["different_base"] + "/redirectReturn",
                                      [("Set-Cookie", "redirectToDifferentDomain=different1; Path=/")])
            if path == "/redirectMultipleTimes":
                return self._redirect(state["base"] + "/redirectToDifferentDomain",
                                      [("Set-Cookie", "redirectMultipleTimes=multiple1; Path=/")])
            return self._send(200, headers=[("Set-Cookie", "redirectReturn=return1; Path=/")])
        if path == "/getQueryParams":
            return self._send_json(200, {"query": parse_query(query), "url": self.path})
        m = re.match(r"^/returnError/([^/]+)$", path)
        if m:
            return self._send_json(int(m.group(1)), {"gotError": m.group(1)})
        if path == "/rawHeaders":
            return self._send_json(200, {"headers": dict(self.headers.items())})
        if path == "/getClientCert":
            authorized = bool(getattr(self.connection, "getpeercert", lambda: None)())
            return self._send_text(200, "hello") if authorized else self._send(401)
        return self._send(404, f"Cannot GET {path}".encode(), "text/html; charset=utf-8")

    def _digest(self, path, headers, algorithm, sess, qop):
        """Upstream `handleDigestResponse`."""
        realm, nonce, nc = "node-red", "123456", "00000001"
        algorithm_value = f"{algorithm}-sess" if sess else algorithm
        auth = headers.get("authorization")
        if not auth:
            qop_field = f'qop="{qop}", ' if qop else ""
            return self._send(401, headers=[(
                "WWW-Authenticate", f'Digest {qop_field}realm="{realm}", nonce="{nonce}", algorithm="{algorithm_value}"')])
        fields = {m.group(1): m.group(2) or m.group(3)
                  for m in re.finditer(r'([a-z0-9_-]+)=(?:"([^"]+)"|([a-z0-9_-]+))', auth, re.I)}
        if qop and fields.get("qop") != qop:
            return self._send(401)
        if (not fields.get("username") or not fields.get("response") or fields.get("realm") != realm
                or fields.get("nonce") != nonce or fields.get("algorithm") != algorithm_value):
            return self._send(401)

        def digest(value):
            if algorithm == "SHA-256":
                return hashlib.sha256(value.encode()).hexdigest()
            if algorithm == "SHA-512-256":
                return hashlib.sha512(value.encode()).hexdigest()[:64]
            return hashlib.md5(value.encode()).hexdigest()

        cnonce = fields.get("cnonce", "")
        ha1 = digest(f"{fields['username']}:{realm}:{DIGEST_PASSWORD}")
        if sess:
            ha1 = digest(f"{ha1}:{nonce}:{cnonce}")
        ha2 = digest(f"{self.command}:{path}")
        expected = digest(f"{ha1}:{nonce}:{nc}:{cnonce}:{qop}:{ha2}") if qop else digest(f"{ha1}:{nonce}:{ha2}")
        if expected.lower() != fields["response"].lower():
            return self._send(401)
        return self._send(201)

    def _multipart(self, body: bytes) -> dict:
        """multer `.any()` with memory storage, then `res.json({body, files})`."""
        raw = f"Content-Type: {self.headers.get('Content-Type')}\r\n\r\n".encode() + body
        fields, files = {}, []
        for part in message_from_bytes(raw, policy=email_policy).iter_parts():
            name = part.get_param("name", header="content-disposition")
            data = part.get_payload(decode=True) or b""
            filename = part.get_filename()
            if filename is None:
                fields[name] = data.decode()
            else:
                files.append({"fieldname": name, "originalname": filename, "encoding": "7bit",
                              "mimetype": part.get_content_type(),
                              "buffer": {"type": "Buffer", "data": list(data)}, "size": len(data)})
        return {"body": fields, "files": files}

    do_GET = do_POST = do_PUT = do_DELETE = do_HEAD = do_PATCH = do_OPTIONS = do_TRACE = _dispatch


class _AppServer(ThreadingHTTPServer):
    daemon_threads = True
    block_on_close = False

    def __init__(self, state, tls_context=None):
        super().__init__(("127.0.0.1", 0), _AppHandler)
        self.state = state
        self.tls_context = tls_context

    def finish_request(self, request, client_address):
        if self.tls_context is not None:
            # The handshake runs in the handler thread: a refused client cannot stall the accept loop.
            request = self.tls_context.wrap_socket(request, server_side=True)
        super().finish_request(request, client_address)

    def handle_error(self, request, client_address):
        pass


class _ProxyHandler(socketserver.StreamRequestHandler):
    """The `proxy` npm module: absolute-form requests and CONNECT tunnels."""

    def handle(self):
        request_line = self.rfile.readline().decode("iso-8859-1").strip()
        if not request_line:
            return
        method, target, _ = request_line.split(" ", 2)
        raw_headers = []
        while True:
            line = self.rfile.readline().decode("iso-8859-1")
            if line in ("\r\n", "\n", ""):
                break
            key, _, value = line.partition(":")
            raw_headers.append((key.strip(), value.strip()))
        lower = {k.lower(): v for k, v in raw_headers}
        self.server.records.append({"method": method, "target": target, "headers": lower})
        if self.server.require_auth:
            auth = lower.get("proxy-authorization", "")
            ok = False
            if auth.lower().startswith("basic "):
                ok = base64.b64decode(auth.split(" ", 1)[1]).decode(errors="replace") == "foouser:barpassword"
            if not ok:
                self.wfile.write(b'HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: BASIC realm="proxy"'
                                 b"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                return
        if method == "CONNECT":
            host, port = target.rsplit(":", 1)
            upstream = socket.create_connection((host, int(port)))
            self.wfile.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            self.wfile.flush()
            self._tunnel(upstream)
            return
        url = urllib.parse.urlsplit(target)
        body = self.rfile.read(int(lower["content-length"])) if "content-length" in lower else b""
        upstream = socket.create_connection((url.hostname, url.port or 80))
        path = url.path + (f"?{url.query}" if url.query else "")
        head = [f"{method} {path} HTTP/1.1"]
        head += [f"{k}: {v}" for k, v in raw_headers
                 if k.lower() not in ("proxy-authorization", "proxy-connection", "connection")]
        head.append("Connection: close")
        upstream.sendall(("\r\n".join(head) + "\r\n\r\n").encode("iso-8859-1") + body)
        response = b""
        while chunk := upstream.recv(65536):
            response += chunk
        upstream.close()
        status_end = response.find(b"\r\n")
        self.wfile.write(response[:status_end + 2] + b"x-testproxy-header: foobar\r\n" + response[status_end + 2:])

    def _tunnel(self, upstream):
        sel = selectors.DefaultSelector()
        sel.register(self.connection, selectors.EVENT_READ, upstream)
        sel.register(upstream, selectors.EVENT_READ, self.connection)
        try:
            while True:
                for key, _ in sel.select(timeout=15):
                    data = key.fileobj.recv(65536)
                    if not data:
                        return
                    key.data.sendall(data)
        except OSError:
            pass
        finally:
            upstream.close()


class _ProxyServer(socketserver.ThreadingTCPServer):
    daemon_threads = True
    block_on_close = False
    allow_reuse_address = True

    def __init__(self, require_auth):
        super().__init__(("127.0.0.1", 0), _ProxyHandler)
        self.require_auth = require_auth
        self.records = []

    def handle_error(self, request, client_address):
        pass


class _BrokenHeadersHandler(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(2)
        data = b""
        with_timeout = time.monotonic() + 2
        while b"\r\n\r\n" not in data and time.monotonic() < with_timeout:
            chunk = self.request.recv(4096)
            if not chunk:
                break
            data += chunk
        self.request.sendall(b"HTTP/1.0 200\nContent-Type: text/plain\n\nHelloWorld")
        self.request.shutdown(socket.SHUT_WR)


class _BrokenHeadersServer(socketserver.ThreadingTCPServer):
    daemon_threads = True
    block_on_close = False

    def __init__(self):
        super().__init__(("127.0.0.1", 0), _BrokenHeadersHandler)


class Servers:
    """Every server of the spec, with the URL helpers upstream defines."""

    def __init__(self):
        self.state = {"receivedCookies": {}, "receivedHeaders": {}}
        self.http = _AppServer(self.state)
        ssl_ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ssl_ctx.load_cert_chain(SERVER_CRT, SERVER_KEY)
        self.https = _AppServer(self.state, ssl_ctx)
        client_ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        client_ctx.load_cert_chain(SERVER_CRT, SERVER_KEY)
        client_ctx.load_verify_locations(SERVER_CRT)
        client_ctx.verify_mode = ssl.CERT_OPTIONAL  # upstream `requestCert: true`
        self.https_client = _AppServer(self.state, client_ctx)
        self.proxy = _ProxyServer(require_auth=False)
        self.proxy_auth = _ProxyServer(require_auth=True)
        self.broken = _BrokenHeadersServer()
        self._all = [self.http, self.https, self.https_client, self.proxy, self.proxy_auth, self.broken]
        self.port = self.http.server_address[1]
        self.ssl_port = self.https.server_address[1]
        self.ssl_client_port = self.https_client.server_address[1]
        self.proxy_port = self.proxy.server_address[1]
        self.proxy_auth_port = self.proxy_auth.server_address[1]
        self.broken_port = self.broken.server_address[1]
        self.state["base"] = f"http://localhost:{self.port}"
        self.state["different_base"] = f"http://127.0.0.1:{self.port}"
        for server in self._all:
            threading.Thread(target=server.serve_forever, daemon=True).start()

    def url(self, path):  # getTestURL
        return f"http://localhost:{self.port}{path}"

    def ssl_url(self, path):  # getSslTestURL
        return f"https://localhost:{self.ssl_port}{path}"

    def ssl_client_url(self, path):  # getSslClientTestURL
        return f"https://localhost:{self.ssl_client_port}{path}"

    def different_url(self, path):  # getDifferentTestURL
        return f"http://127.0.0.1:{self.port}{path}"

    def ssl_url_without_protocol(self, path):  # getSslTestURLWithoutProtocol
        return f"localhost:{self.ssl_port}{path}"

    def received_cookies(self):
        return self.state["receivedCookies"]

    def reset(self):
        self.state["receivedCookies"].clear()
        self.state["receivedHeaders"].clear()
        self.proxy.records.clear()
        self.proxy_auth.records.clear()

    def close(self):
        for server in self._all:
            server.shutdown()
            server.server_close()
