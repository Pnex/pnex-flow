"""Ported Node-RED HTTP Request node specs (`test/nodes/core/network/21-httprequest_spec.js`).

The test servers are in `httprequest_servers.py`. Upstream spies on `getProxyForUrl` in a few
tests; here the same intent is checked on the test proxy, which records each request it saw.
A Buffer cannot cross the pytest bridge, so a `function` node builds or reads it inside the flow. The
function sandbox has no Node.js `Buffer`: binary values are `Uint8Array` there (`Variant::Bytes`).
"""

import base64
import os
import re
from urllib.parse import quote

import pytest

from tests import *
from httprequest_servers import DIGEST_PASSWORD, SERVER_CRT, SERVER_KEY, TEST_PFX, Servers, hash_sum

S: Servers = None  # type: ignore[assignment]

_PROXY_VARS = ("http_proxy", "HTTP_PROXY", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY",
               "no_proxy", "NO_PROXY", "npm_config_http_proxy", "npm_config_https_proxy", "npm_config_proxy",
               "NR_PROXY_MODE")


@pytest.fixture(scope="module", autouse=True)
def _servers():
    global S
    S = Servers()
    yield S
    S.close()


@pytest.fixture(autouse=True)
def _proxy_env():
    """Upstream `beforeEach`/`afterEach`: `no_proxy=NO_PROXY=localhost`, restored after the test."""
    saved = {key: os.environ.get(key) for key in _PROXY_VARS}
    for key in _PROXY_VARS:
        os.environ.pop(key, None)
    os.environ["no_proxy"] = "localhost"
    os.environ["NO_PROXY"] = "localhost"
    S.reset()
    take_node_logs()
    yield
    for key, value in saved.items():
        if value is None:
            os.environ.pop(key, None)
        else:
            os.environ[key] = value


def _delete_proxy_setting():
    for key in ("http_proxy", "HTTP_PROXY", "no_proxy", "NO_PROXY"):
        os.environ.pop(key, None)


def _flow(node, *extra, wires_to="2"):
    node = {"id": "1", "z": "0", "type": "http request", "wires": [[wires_to]], **node}
    return [{"id": "0", "type": "tab"}, node, {"id": "2", "z": "0", "type": "test-once"}, *extra]


async def _run(node, msg, *extra, config=None, wires_to="2", inject="1"):
    msgs = await run_flow_with_msgs_ntimes(_flow(node, *extra, wires_to=wires_to), [msg], 1,
                                           injectee_node_id=inject, config=config)
    return msgs[0]


async def _silent(node, msg):
    """Upstream: no message reaches the helper node within 20 ms.

    The sampling window opens on the first message only, so a sentinel, sent on its own path 20 ms
    later, opens it; the messages that came from the HTTP Request node are returned.
    """
    sentinel = _function("5", "return msg;", "2")
    out = await run_flow_for_seconds(_flow(node, sentinel),
                                     [{"nid": "1", "msg": msg}, {"nid": "5", "msg": {"sentinel": True}, "delay_ms": 20}],
                                     0.2)
    assert any(m.get("sentinel") for m in out)
    return [m for m in out if not m.get("sentinel")]


def _function(node_id, func, wires_to):
    return {"id": node_id, "z": "0", "type": "function", "func": func, "outputs": 1, "wires": [[wires_to]]}


# Reads a Buffer payload inside the flow, as `Buffer.isBuffer(msg.payload)` upstream.
_BUFFER_TO_ARRAY = _function("3", "msg.isBuffer = msg.payload instanceof Uint8Array; "
                                  "msg.payload = Array.from(msg.payload); return msg;", "2")


def _http_logs():
    return [event for event in take_node_logs() if event["type"] == "http request"]


def _tls(**config):
    return {"id": "3", "type": "tls-config", **config}


def _proxy_node(**config):
    return {"id": "3", "type": "http proxy", **config}


def _assert_hello(msg):
    assert msg["payload"] == "hello"
    assert msg["statusCode"] == 200
    assert "headers" in msg
    assert msg["headers"]["content-length"] == str(len("hello"))
    assert msg["headers"]["content-type"].startswith("text/html")


@pytest.mark.describe('HTTP Request Node')
class TestHttpRequestNode:
    @pytest.mark.describe('request')
    class TestRequest:
        @pytest.mark.asyncio
        @pytest.mark.it('should get plain text content')
        async def test_0001(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/text")}, {"payload": "foo"})
            _assert_hello(msg)
            assert len(msg["redirectList"]) == 0

        @pytest.mark.asyncio
        @pytest.mark.it('should get JSON content')
        async def test_0002(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/json-valid")}, {"payload": "foo"})
            assert msg["payload"] == {"a": 1}
            assert msg["statusCode"] == 200
            assert msg["headers"]["content-type"].startswith("application/json")

        @pytest.mark.asyncio
        @pytest.mark.it('should send the payload as the body of a POST as application/json')
        async def test_0003(self):
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"payload": {"foo": "abcde"}})
            assert msg["payload"]["body"] == '{"foo":"abcde"}'
            assert msg["payload"]["headers"]["content-type"].startswith("application/json")
            assert msg["statusCode"] == 200
            assert msg["headers"]["content-type"].startswith("application/json")

        @pytest.mark.asyncio
        @pytest.mark.it('should send a payload of 0 as the body of a POST as text/plain')
        async def test_0004(self):
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"payload": 0, "headers": {"content-type": "text/plain"}})
            assert msg["payload"]["body"] == "0"
            assert msg["payload"]["headers"]["content-length"] == "1"
            assert msg["payload"]["headers"]["content-type"].startswith("text/plain")
            assert msg["statusCode"] == 200
            assert "headers" in msg

        @pytest.mark.asyncio
        @pytest.mark.it('should send an Object payload as the body of a POST')
        async def test_0005(self):
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"payload": {"foo": "abcde"}, "headers": {"content-type": "text/plain"}})
            assert msg["payload"]["body"] == '{"foo":"abcde"}'
            assert msg["payload"]["headers"]["content-type"].startswith("text/plain")
            assert msg["statusCode"] == 200
            assert msg["headers"]["content-type"].startswith("application/json")

        @pytest.mark.asyncio
        @pytest.mark.it('should send a Buffer as the body of a POST')
        async def test_0006(self):
            make_buffer = _function("4", "msg.payload = new Uint8Array([104, 101, 108, 108, 111]); return msg;", "1")
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"headers": {"content-type": "text/plain"}}, make_buffer, inject="4")
            assert msg["payload"]["body"] == "hello"
            assert msg["payload"]["headers"]["content-type"].startswith("text/plain")
            assert msg["statusCode"] == 200
            assert msg["headers"]["content-type"].startswith("application/json")

        @pytest.mark.asyncio
        @pytest.mark.it('should send form-based request')
        async def test_0007(self):
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"payload": {"foo": "1 2 3", "bar": ""},
                              "headers": {"content-type": "application/x-www-form-urlencoded"}})
            assert msg["statusCode"] == 200
            assert msg["payload"]["body"] == "foo=1%202%203&bar="
            assert msg["payload"]["headers"]["content-type"] == "application/x-www-form-urlencoded"

        @pytest.mark.asyncio
        @pytest.mark.it('should send PUT request')
        async def test_0008(self):
            msg = await _run({"method": "PUT", "ret": "obj", "url": S.url("/putInspect")},
                             {"payload": "foo", "headers": {"content-type": "text/plain"}})
            assert msg["payload"]["body"] == "foo"
            assert msg["payload"]["headers"]["content-type"].startswith("text/plain")
            assert msg["statusCode"] == 200
            assert msg["headers"]["content-type"].startswith("application/json")

        @pytest.mark.asyncio
        @pytest.mark.it('should send DELETE request')
        async def test_0009(self):
            msg = await _run({"method": "DELETE", "ret": "obj", "url": S.url("/deleteInspect")},
                             {"payload": {"foo": "abcde"}})
            assert msg["payload"] == {}
            assert msg["statusCode"] == 204

        @pytest.mark.asyncio
        @pytest.mark.it('should send HEAD request')
        async def test_0010(self):
            msg = await _run({"method": "use", "ret": "txt", "url": S.url("/headInspect")},
                             {"payload": "foo", "method": "head"})
            assert msg["payload"] == ""
            assert msg["statusCode"] == 204

        @pytest.mark.asyncio
        @pytest.mark.it('should send PATCH request')
        async def test_0011(self):
            msg = await _run({"method": "PATCH", "ret": "obj", "url": S.url("/patchInspect")},
                             {"payload": "foo", "headers": {"content-type": "text/plain"}})
            assert msg["payload"]["body"] == "foo"
            assert msg["statusCode"] == 200
            assert "etag" in msg["headers"]

        @pytest.mark.asyncio
        @pytest.mark.it('should send OPTIONS request')
        async def test_0012(self):
            msg = await _run({"method": "use", "ret": "obj", "url": S.url("/*")},
                             {"payload": "foo", "method": "options"})
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should send TRACE request')
        async def test_0013(self):
            msg = await _run({"method": "use", "ret": "obj", "url": S.url("/traceInspect")},
                             {"payload": "foo", "method": "trace", "headers": {"content-type": "text/plain"}})
            assert msg["payload"]["body"] == "foo"

        @pytest.mark.asyncio
        @pytest.mark.it('should get Buffer content')
        async def test_0014(self):
            msg = await _run({"method": "GET", "ret": "bin", "url": S.url("/text")}, {"payload": "foo"},
                             _BUFFER_TO_ARRAY, wires_to="3")
            assert msg["isBuffer"] is True
            assert msg["statusCode"] == 200
            assert "content-type" in msg["headers"]

        @pytest.mark.asyncio
        @pytest.mark.it('should return plain text when JSON fails to parse')
        async def test_0015(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/json-invalid")}, {"payload": "foo"})
            assert msg["payload"] == "{a:1"
            assert msg["statusCode"] == 200
            assert msg["headers"]["content-type"].startswith("application/json")

        @pytest.mark.asyncio
        @pytest.mark.it('should return the status code')
        async def test_0016(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/statusCode204")}, {"payload": "foo"})
            assert msg["payload"] == ""
            assert msg["statusCode"] == 204

        @pytest.mark.asyncio
        @pytest.mark.it('should use msg.url')
        async def test_0017(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/text")}, {"payload": "foo", "url": "/foo"})
            assert msg["payload"] == "hello"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should output an error when URL is not provided')
        async def test_0018(self):
            assert await _silent({"method": "GET", "ret": "obj", "url": ""}, {"payload": "foo"}) == []

        @pytest.mark.asyncio
        @pytest.mark.it('should allow the message to provide the url')
        async def test_0019(self):
            msg = await _run({"method": "GET", "ret": "txt"}, {"payload": "foo", "url": S.url("/text")})
            _assert_hello(msg)

        @pytest.mark.asyncio
        @pytest.mark.it('should allow the url to contain mustache placeholders')
        async def test_0020(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/te{{placeholder}}")},
                             {"payload": "foo", "placeholder": "xt"})
            _assert_hello(msg)

        @pytest.mark.asyncio
        @pytest.mark.it('should allow the url to be missing the http:// prefix')
        async def test_0021(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/text")[len("http://"):]},
                             {"payload": "foo"})
            _assert_hello(msg)

        @pytest.mark.asyncio
        @pytest.mark.it('should reject non http:// schemes - node config')
        async def test_0022(self):
            assert await _silent({"method": "GET", "ret": "txt", "url": "ftp://foo"}, {"payload": "foo"}) == []

        @pytest.mark.asyncio
        @pytest.mark.it('should reject non http:// schemes - msg.url')
        async def test_0023(self):
            assert await _silent({"method": "GET", "ret": "txt"}, {"payload": "foo", "url": "ftp://foo"}) == []

        @pytest.mark.asyncio
        @pytest.mark.it('should use msg.method')
        async def test_0024(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/text")}, {"payload": "foo", "method": "POST"})
            assert msg["payload"] == "hello"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should allow the message to provide the method')
        async def test_0025(self):
            msg = await _run({"method": "use", "ret": "txt", "url": S.url("/text")}, {"payload": "foo", "method": "get"})
            _assert_hello(msg)

        @pytest.mark.asyncio
        @pytest.mark.it('should receive msg.responseUrl')
        async def test_0026(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/text")}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert msg["responseUrl"] == S.url("/text")

        @pytest.mark.asyncio
        @pytest.mark.it('should receive msg.responseUrl when redirected')
        async def test_0027(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/redirectToText")}, {"payload": "foo"})
            assert msg["payload"] == "hello"
            assert msg["statusCode"] == 200
            assert msg["responseUrl"] == S.url("/text")

        @pytest.mark.asyncio
        @pytest.mark.it('should prevent following redirect when msg.followRedirects is false')
        async def test_0028(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/redirectToText")},
                             {"payload": "foo", "followRedirects": False})
            assert msg["statusCode"] == 302
            assert msg["responseUrl"] == S.url("/redirectToText")

        @pytest.mark.asyncio
        @pytest.mark.it('should output an error when request timeout occurred')
        async def test_0029(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/timeout")}, {"payload": "foo"},
                             config={**TEST_PNEX_FLOW_CONFIG, "httpRequestTimeout": 50})
            assert re.search("TIMEDOUT", str(msg["statusCode"]))
            logs = _http_logs()
            assert len(logs) == 1
            assert logs[0]["level"] == "ERROR"
            assert logs[0]["msg"] == "common.notification.errors.no-response"

        @pytest.mark.asyncio
        @pytest.mark.it('should output an error when request timeout occurred when set via msg.requestTimeout')
        async def test_0030(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/timeout")},
                             {"payload": "foo", "requestTimeout": 50})
            assert re.search("TIMEDOUT", str(msg["statusCode"]))
            logs = _http_logs()
            assert len(logs) == 1
            assert logs[0]["level"] == "ERROR"
            assert logs[0]["msg"] == "common.notification.errors.no-response"

        @pytest.mark.asyncio
        @pytest.mark.it('should show a warning if msg.requestTimeout is not a number')
        async def test_0031(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/text")},
                             {"payload": "foo", "requestTimeout": "foo"})
            assert msg["statusCode"] == 200
            logs = _http_logs()
            assert len(logs) == 2
            assert (logs[0]["level"], logs[0]["msg"]) == ("WARN", "httpin.errors.timeout-isnan")

        @pytest.mark.asyncio
        @pytest.mark.it('should show a warning if msg.requestTimeout is negative')
        async def test_0032(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/text")},
                             {"payload": "foo", "requestTimeout": -4})
            assert msg["statusCode"] == 200
            logs = _http_logs()
            assert len(logs) == 2
            assert (logs[0]["level"], logs[0]["msg"]) == ("WARN", "httpin.errors.timeout-isnegative")

        @pytest.mark.asyncio
        @pytest.mark.it('should show a warning if msg.requestTimeout is set to 0')
        async def test_0033(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/text")},
                             {"payload": "foo", "requestTimeout": 0})
            assert msg["statusCode"] == 200
            logs = _http_logs()
            assert len(logs) == 2
            assert (logs[0]["level"], logs[0]["msg"]) == ("WARN", "httpin.errors.timeout-isnegative")

        @pytest.mark.asyncio
        @pytest.mark.it('should pass if response time is faster than timeout set via msg.requestTimeout')
        async def test_0034(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/timeout50ms")},
                             {"payload": "foo", "requestTimeout": 100})
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should append query params to url - obj')
        async def test_0035(self):
            msg = await _run({"method": "GET", "paytoqs": True, "ret": "obj", "url": S.url("/getQueryParams")},
                             {"payload": {"a": 1, "b": 2, "c": 3}})
            assert msg["payload"] == {"query": {"a": "1", "b": "2", "c": "3"}, "url": "/getQueryParams?a=1&b=2&c=3"}
            assert msg["statusCode"] == 200
            assert "headers" in msg

        @pytest.mark.asyncio
        @pytest.mark.it('should send a msg for non-2xx response status - 400')
        async def test_0036(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/returnError/400")}, {})
            assert msg["payload"] == {"gotError": "400"}
            assert msg["statusCode"] == 400

        @pytest.mark.asyncio
        @pytest.mark.it('should send a msg for non-2xx response status - 404')
        async def test_0037(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/returnError/404")}, {})
            assert msg["payload"] == {"gotError": "404"}
            assert msg["statusCode"] == 404

        @pytest.mark.asyncio
        @pytest.mark.it('should send a msg for non-2xx response status - 500')
        async def test_0038(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/returnError/500")}, {})
            assert msg["payload"] == {"gotError": "500"}
            assert msg["statusCode"] == 500

        @pytest.mark.asyncio
        @pytest.mark.it('should encode the url to handle special characters')
        async def test_0039(self):
            msg = await _run({"method": "GET", "ret": "obj"},
                             {"url": S.url("/getQueryParams") + "?a=b&c[0].Text=T24,0°|H80%|W%20S8,3m/s"})
            assert msg["payload"] == {
                "query": {"a": "b", "c": ["T24,0°|H80%|W S8,3m/s"]},
                "url": "/getQueryParams?a=b&c[0].Text=T24,0%C2%B0|H80%25|W%20S8,3m/s",
            }
            assert msg["statusCode"] == 200
            assert "headers" in msg

    @pytest.mark.describe('HTTP header')
    class TestHttpHeader:
        @pytest.mark.asyncio
        @pytest.mark.it('should receive cookie')
        async def test_0040(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/setCookie")}, {"payload": "foo"})
            assert "data" in msg["responseCookies"]
            assert msg["responseCookies"]["data"]["value"] == "hello"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should send cookie with string')
        async def test_0041(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"data": "abc"}})
            assert msg["payload"]["data"] == "abc"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should send multiple cookies with string')
        async def test_0042(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"data": "abc", "foo": "bar"}})
            assert msg["payload"]["data"] == "abc"
            assert msg["payload"]["foo"] == "bar"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should send cookie with object data')
        async def test_0043(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"data": {"value": "abc"}}})
            assert msg["payload"]["data"] == "abc"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should send multiple cookies with object data')
        async def test_0044(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"data": {"value": "abc"}, "foo": {"value": "bar"}}})
            assert msg["payload"]["data"] == "abc"
            assert msg["payload"]["foo"] == "bar"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should encode cookie value')
        async def test_0045(self):
            value = ";,/?:@ &=+$#"
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"data": value}})
            assert msg["payload"]["data"] == quote(value, safe="-_.!~*'()")  # encodeURIComponent
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should encode cookie object')
        async def test_0046(self):
            value = ";,/?:@ &=+$#"
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"data": {"value": value, "encode": True}}})
            assert msg["payload"]["data"] == quote(value, safe="-_.!~*'()")
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should not encode cookie when encode option is false')
        async def test_0047(self):
            value = "!#$%&'()*+-./:<>?@[]^_`{|}~"
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"data": {"value": value, "encode": False}}})
            assert msg["payload"]["data"] == value
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should send cookie by msg.headers')
        async def test_0048(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"boo": "123"}, "headers": {"cookie": "data=abc"}})
            assert msg["payload"]["data"] == "abc"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should send multiple cookies by msg.headers')
        async def test_0049(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/checkCookie")},
                             {"payload": "foo", "cookies": {"boo": "123"}, "headers": {"cookie": "data=abc; foo=bar;"}})
            assert msg["payload"]["data"] == "abc"
            assert msg["payload"]["foo"] == "bar"
            assert msg["statusCode"] == 200

        @pytest.mark.asyncio
        @pytest.mark.it('should convert all HTTP headers into lower case')
        async def test_0050(self):
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"payload": "foo", "headers": {"Content-Type": "text/plain", "Content-Length": "3",
                                                            "If-Modified-Since": "Sun, 01 Jun 2000 00:00:00 GMT"}})
            assert msg["statusCode"] == 200
            headers = msg["payload"]["headers"]
            assert headers["content-type"].startswith("text/plain")
            assert headers["content-length"] == "3"
            assert headers["if-modified-since"] == "Sun, 01 Jun 2000 00:00:00 GMT"

        @pytest.mark.asyncio
        @pytest.mark.it('should keep HTTP header case as provided by the user')
        async def test_0051(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/rawHeaders")},
                             {"payload": "foo", "headers": {"Content-Type": "text/plain", "X-Test-HEAD": "foo"}})
            assert msg["statusCode"] == 200
            headers = msg["payload"]["headers"]
            assert headers["Content-Type"].startswith("text/plain")
            assert headers["X-Test-HEAD"] == "foo"

        @pytest.mark.asyncio
        @pytest.mark.it('should receive HTTP header')
        async def test_0052(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.url("/headersInspect")}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert msg["headers"]["x-test-header"] == "bar"

        @pytest.mark.asyncio
        @pytest.mark.it('should ignore unmodified x-node-red-request-node header')
        async def test_0053(self):
            headers = {"content-type": "text/plain"}
            headers["x-node-red-request-node"] = hash_sum(headers)
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"payload": {"foo": "bar"}, "headers": headers})
            assert msg["payload"]["headers"]["content-type"].startswith("application/json")
            assert "x-node-red-request-node" not in msg["payload"]["headers"]

        @pytest.mark.asyncio
        @pytest.mark.it('should use modified msg.headers property')
        async def test_0054(self):
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")},
                             {"payload": {"foo": "bar"},
                              "headers": {"content-type": "text/plain", "x-node-red-request-node": "INVALID_SUM"}})
            assert msg["payload"]["headers"]["content-type"].startswith("text/plain")
            assert "x-node-red-request-node" not in msg["payload"]["headers"]

        @pytest.mark.asyncio
        @pytest.mark.it('should use ui headers')
        async def test_0055(self):
            node = {"method": "GET", "ret": "obj", "url": S.url("/rawHeaders"), "headers": [
                {"keyType": "Accept", "keyValue": "", "valueType": "application/json", "valueValue": ""},
                {"keyType": "Content-Type", "keyValue": "", "valueType": "application/json", "valueValue": ""},
                {"keyType": "msg", "keyValue": "dynamicHeaderName", "valueType": "msg", "valueValue": "dynamicHeaderValue"},
                {"keyType": "other", "keyValue": "static-header-name", "valueType": "other",
                 "valueValue": "static-header-value"},
                {"keyType": "Location", "keyValue": "", "valueType": "other", "valueValue": ""},
            ]}
            msg = await _run(node, {"payload": {"foo": "bar"}, "dynamicHeaderName": "dyn-header-name",
                                    "dynamicHeaderValue": "dyn-header-value",
                                    "headers": {"content-type": "text/plain", "location": "london"}})
            assert msg["statusCode"] == 200
            headers = msg["payload"]["headers"]
            assert headers["Accept"].startswith("application/json")
            assert headers["Content-Type"].startswith("application/json")
            assert headers["dyn-header-name"].startswith("dyn-header-value")
            assert headers["static-header-name"].startswith("static-header-value")
            assert "location" not in headers
            assert "Location" not in headers

    @pytest.mark.describe('protocol')
    class TestProtocol:
        @pytest.mark.asyncio
        @pytest.mark.it('should use msg.rejectUnauthorized')
        async def test_0056(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.ssl_url("/text")},
                             {"payload": "foo", "rejectUnauthorized": False})
            _assert_hello(msg)
            assert msg["responseUrl"].startswith("https://")

        @pytest.mark.asyncio
        @pytest.mark.it('should use tls-config')
        async def test_0057(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.ssl_url_without_protocol("/text"), "tls": "3"},
                             {"payload": "foo"},
                             _tls(cert=SERVER_CRT, key=SERVER_KEY, ca="", verifyservercert=False))
            _assert_hello(msg)
            assert msg["responseUrl"].startswith("https://")

        @pytest.mark.asyncio
        @pytest.mark.it('should use tls-config and verify serverCert')
        async def test_0058(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.ssl_url("/text"), "tls": "3"},
                             {"payload": "foo"},
                             _tls(cert=SERVER_CRT, key=SERVER_KEY, ca=SERVER_CRT, verifyservercert=True))
            _assert_hello(msg)
            assert msg["responseUrl"].startswith("https://")

        @pytest.mark.asyncio
        @pytest.mark.it('should use tls-config and send client cert')
        async def test_0059(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.ssl_client_url("/getClientCert"), "tls": "3"},
                             {"payload": "foo"},
                             _tls(cert=SERVER_CRT, key=SERVER_KEY, ca=SERVER_CRT, verifyservercert=False))
            _assert_hello(msg)
            assert msg["responseUrl"].startswith("https://")

        @pytest.mark.asyncio
        @pytest.mark.it('should use pfx tls file')
        async def test_0060(self):
            msg = await _run({"method": "GET", "ret": "txt", "url": S.ssl_url_without_protocol("/text"), "tls": "3"},
                             {"payload": "foo"},
                             _tls(p12=TEST_PFX, verifyservercert=False))
            _assert_hello(msg)
            assert msg["responseUrl"].startswith("https://")

        @pytest.mark.asyncio
        @pytest.mark.it('should use env var http_proxy')
        async def test_0061(self):
            url = S.url("/postInspect")
            _delete_proxy_setting()
            os.environ["http_proxy"] = f"http://localhost:{S.proxy_port}"
            msg = await _run({"method": "POST", "ret": "obj", "url": url}, {"payload": "foo"})
            # Upstream: getProxyForUrl(url) returned the proxy URL.
            assert msg["statusCode"] == 200
            assert any(f"localhost:{S.port}" in record["target"] for record in S.proxy.records)

        @pytest.mark.asyncio
        @pytest.mark.it('should use env var https_proxy')
        async def test_0062(self):
            url = S.ssl_url("/postInspect")
            _delete_proxy_setting()
            os.environ["https_proxy"] = f"http://localhost:{S.proxy_port}"
            await _run({"method": "POST", "ret": "obj", "url": url}, {"payload": "foo"})
            # Upstream: getProxyForUrl(url) returned the proxy URL.
            assert any(record["target"] == f"localhost:{S.ssl_port}" for record in S.proxy.records)

        @pytest.mark.asyncio
        @pytest.mark.it('should not use env var http*_proxy when no_proxy is set')
        async def test_0063(self):
            url = S.ssl_url("/postInspect")
            _delete_proxy_setting()
            os.environ["http_proxy"] = f"http://localhost:{S.proxy_port}"
            os.environ["https_proxy"] = f"http://localhost:{S.proxy_port}"
            os.environ["no_proxy"] = "localhost"
            await _run({"method": "POST", "ret": "obj", "url": url}, {"payload": "foo"})
            # Upstream: getProxyForUrl(url) returned ''.
            assert S.proxy.records == []

        @pytest.mark.asyncio
        @pytest.mark.skip(reason="disabled upstream (it.skip): proxyHelper leaves invalid proxy URLs to the user")
        @pytest.mark.it('should use http_proxy when environment variable is invalid')
        async def test_0064(self):
            pass

        @pytest.mark.asyncio
        @pytest.mark.it('should use HTTP_PROXY')
        async def test_0065(self):
            _delete_proxy_setting()
            os.environ["HTTP_PROXY"] = f"http://localhost:{S.proxy_port}"
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert "headers" in msg["payload"]
            assert S.proxy.records

        @pytest.mark.asyncio
        @pytest.mark.it('should use no_proxy')
        async def test_0066(self):
            _delete_proxy_setting()
            os.environ["http_proxy"] = f"http://localhost:{S.proxy_port}"
            os.environ["no_proxy"] = "foo,localhost"
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert msg["payload"]["headers"].get("x-testproxy-header") != "foobar"
            assert S.proxy.records == []

        @pytest.mark.asyncio
        @pytest.mark.it('should use NO_PROXY')
        async def test_0067(self):
            _delete_proxy_setting()
            os.environ["HTTP_PROXY"] = f"http://localhost:{S.proxy_port}"
            os.environ["NO_PROXY"] = "foo,localhost"
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect")}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert msg["payload"]["headers"].get("x-testproxy-header") != "foobar"
            assert S.proxy.records == []

        @pytest.mark.asyncio
        @pytest.mark.it('should use http-proxy-config')
        async def test_0068(self):
            _delete_proxy_setting()
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect"), "proxy": "3"},
                             {"payload": "foo"}, _proxy_node(url=f"http://localhost:{S.proxy_port}"))
            assert msg["statusCode"] == 200
            assert "headers" in msg["payload"]
            assert S.proxy.records

        @pytest.mark.asyncio
        @pytest.mark.skip(reason="disabled upstream (it.skip): proxyHelper leaves invalid proxy URLs to the user")
        @pytest.mark.it('should not use http-proxy-config when invalid url is specified')
        async def test_0069(self):
            pass

        @pytest.mark.asyncio
        @pytest.mark.it('should use http-proxy-config when valid noproxy is specified')
        async def test_0070(self):
            _delete_proxy_setting()
            msg = await _run({"method": "POST", "ret": "obj", "url": S.url("/postInspect"), "proxy": "3"},
                             {"payload": "foo"},
                             _proxy_node(url=f"http://localhost:{S.proxy_port}", noproxy=["foo", "localhost"]))
            assert msg["statusCode"] == 200
            assert msg["payload"]["headers"].get("x-testproxy-header") != "foobar"
            assert S.proxy.records == []

        @pytest.mark.asyncio
        @pytest.mark.it('should use UI proxy for statically configured URL')
        async def test_0071(self):
            url = S.url("/postInspect")
            _delete_proxy_setting()
            msg = await _run({"method": "POST", "ret": "obj", "url": url, "proxy": "3"}, {"payload": "foo"},
                             _proxy_node(url=f"http://localhost:{S.proxy_port}", noproxy=["foo"]))
            # Upstream: getProxyForUrl(url, {env: {no_proxy: "foo", ...}}) returned the proxy URL.
            assert msg["statusCode"] == 200
            assert any(f"localhost:{S.port}" in record["target"] for record in S.proxy.records)

        @pytest.mark.asyncio
        @pytest.mark.it('should use UI proxy for HTTP URL passed in via msg')
        async def test_0072(self):
            url = S.url("/postInspect")
            _delete_proxy_setting()
            await _run({"method": "POST", "ret": "obj", "url": "", "proxy": "3"}, {"url": url},
                       _proxy_node(url=f"http://localhost:{S.proxy_port}", noproxy=["foo,bar"]))
            assert any(f"localhost:{S.port}" in record["target"] for record in S.proxy.records)

        @pytest.mark.asyncio
        @pytest.mark.it('should use UI proxy for HTTPS URL passed in via msg')
        async def test_0073(self):
            url = S.ssl_url("/postInspect")
            _delete_proxy_setting()
            await _run({"method": "POST", "ret": "obj", "url": "", "proxy": "3"}, {"url": url},
                       _proxy_node(url=f"http://localhost:{S.proxy_port}", noproxy=["foo,bar,baz"]))
            assert any(record["target"] == f"localhost:{S.ssl_port}" for record in S.proxy.records)

        @pytest.mark.asyncio
        @pytest.mark.it('should not use UI proxy if noproxy excludes it')
        async def test_0074(self):
            url = S.ssl_url("/postInspect")
            _delete_proxy_setting()
            await _run({"method": "POST", "ret": "obj", "url": "", "proxy": "3"}, {"url": url},
                       _proxy_node(url=f"http://localhost:{S.proxy_port}", noproxy=["foo,localhost,baz"]))
            assert S.proxy.records == []

    @pytest.mark.describe('authentication')
    class TestAuthentication:
        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - basic')
        async def test_0075(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/authenticate"),
                              "credentials": {"user": "userfoo", "password": "passwordfoo"}}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert msg["payload"]["user"] == "userfoo"
            assert msg["payload"]["pass"] == "passwordfoo"

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - basic')
        async def test_0076(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/authenticate"),
                              "credentials": {"user": "foo@example.com", "password": "passwordfoo"}}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert msg["payload"]["user"] == "foo@example.com"
            assert msg["payload"]["pass"] == "passwordfoo"

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - bearer')
        async def test_0077(self):
            msg = await _run({"method": "GET", "ret": "obj", "authType": "bearer", "url": S.url("/authenticate"),
                              "credentials": {"password": "passwordfoo"}}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert msg["payload"]["token"] == "passwordfoo"

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on proxy server')
        async def test_0078(self):
            _delete_proxy_setting()
            os.environ["http_proxy"] = f"http://foouser:barpassword@localhost:{S.proxy_auth_port}"
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/proxyAuthenticate")}, {"payload": "foo"})
            assert msg["statusCode"] == 200
            assert "headers" in msg["payload"]
            assert S.proxy_auth.records

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on proxy server(http-proxy-config)')
        async def test_0079(self):
            _delete_proxy_setting()
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/proxyAuthenticate"), "proxy": "3"},
                             {"payload": "foo"},
                             _proxy_node(url=f"http://localhost:{S.proxy_auth_port}",
                                         credentials={"username": "foouser", "password": "barpassword"}))
            assert msg["statusCode"] == 200
            assert "headers" in msg["payload"]
            assert S.proxy_auth.records

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - digest MD5')
        async def test_0080(self):
            msg = await _run({"method": "GET", "ret": "obj", "authType": "digest", "url": S.url("/authenticate-digest-md5"),
                              "credentials": {"user": "xxxuser", "password": DIGEST_PASSWORD}}, {"payload": "foo"})
            assert msg["statusCode"] == 201

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - digest MD5 sess')
        async def test_0081(self):
            msg = await _run({"method": "GET", "ret": "obj", "authType": "digest",
                              "url": S.url("/authenticate-digest-md5-sess"),
                              "credentials": {"user": "xxxuser", "password": DIGEST_PASSWORD}}, {"payload": "foo"})
            assert msg["statusCode"] == 201

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - digest MD5 qop')
        async def test_0082(self):
            msg = await _run({"method": "GET", "ret": "obj", "authType": "digest",
                              "url": S.url("/authenticate-digest-md5-qop"),
                              "credentials": {"user": "xxxuser", "password": DIGEST_PASSWORD}}, {"payload": "foo"})
            assert msg["statusCode"] == 201

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - digest SHA-256')
        async def test_0083(self):
            msg = await _run({"method": "GET", "ret": "obj", "authType": "digest",
                              "url": S.url("/authenticate-digest-sha-256"),
                              "credentials": {"user": "xxxuser", "password": DIGEST_PASSWORD}}, {"payload": "foo"})
            assert msg["statusCode"] == 201

        @pytest.mark.asyncio
        @pytest.mark.it('should authenticate on server - digest SHA-512-256')
        async def test_0084(self):
            msg = await _run({"method": "GET", "ret": "obj", "authType": "digest",
                              "url": S.url("/authenticate-digest-sha-512-256"),
                              "credentials": {"user": "xxxuser", "password": DIGEST_PASSWORD}}, {"payload": "foo"})
            assert msg["statusCode"] == 201

    @pytest.mark.describe('file-upload')
    class TestFileUpload:
        @pytest.mark.asyncio
        @pytest.mark.it('should upload a file')
        async def test_0085(self):
            make_payload = _function("4", "msg.payload = {file: {value: new Uint8Array([72, 101, 108, 108, 111, 32, 87, 111, 114, 108, 100]), "
                                          "options: {filename: 'file.txt'}}, other: 123}; return msg;", "1")
            node = {"method": "POST", "ret": "obj", "url": S.url("/file-upload"), "headers": [
                {"keyType": "Content-Type", "keyValue": "", "valueType": "multipart/form-data", "valueValue": ""},
            ]}
            msg = await _run(node, {}, make_payload, inject="4")
            assert msg["payload"]["body"] == {"other": "123"}
            files = msg["payload"]["files"]
            assert len(files) == 1
            assert files[0]["fieldname"] == "file"
            assert files[0]["originalname"] == "file.txt"
            assert files[0]["buffer"] == {"type": "Buffer", "data": [72, 101, 108, 108, 111, 32, 87, 111, 114, 108, 100]}

    @pytest.mark.describe('redirect-cookie')
    class TestRedirectCookie:
        @pytest.mark.asyncio
        @pytest.mark.it('should send cookies to the same domain when redirected(no cookies)')
        async def test_0086(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/redirectToSameDomain")}, {})
            received = S.received_cookies()
            cookies1 = received.get(f"localhost:{S.port}/redirectToSameDomain")
            cookies2 = received.get(f"localhost:{S.port}/redirectReturn")
            assert not cookies1
            assert cookies2 == {"redirectToSameDomainCookie": "same1"}
            redirect1 = msg["redirectList"][0]
            assert redirect1["location"] == f"http://localhost:{S.port}/redirectReturn"
            assert redirect1["cookies"]["redirectToSameDomainCookie"]["Path"] == "/"
            assert redirect1["cookies"]["redirectToSameDomainCookie"]["value"] == "same1"

        @pytest.mark.asyncio
        @pytest.mark.it('should not send cookies to the different domain when redirected(no cookies)')
        async def test_0087(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/redirectToDifferentDomain")}, {})
            received = S.received_cookies()
            cookies1 = received.get(f"localhost:{S.port}/redirectToSameDomain")  # sic: upstream checks this path
            cookies2 = received.get(f"127.0.0.1:{S.port}/redirectReturn")
            assert not cookies1
            assert not cookies2
            redirect1 = msg["redirectList"][0]
            assert redirect1["location"] == f"http://127.0.0.1:{S.port}/redirectReturn"
            assert redirect1["cookies"]["redirectToDifferentDomain"]["Path"] == "/"
            assert redirect1["cookies"]["redirectToDifferentDomain"]["value"] == "different1"

        @pytest.mark.asyncio
        @pytest.mark.it('should send cookies to the same domain when redirected(msg.cookies)')
        async def test_0088(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/redirectToSameDomain")},
                             {"cookies": {"requestCookie": "request1"}})
            received = S.received_cookies()
            cookies1 = received.get(f"localhost:{S.port}/redirectToSameDomain")
            cookies2 = received.get(f"localhost:{S.port}/redirectReturn")
            assert cookies1 == {"requestCookie": "request1"}
            assert cookies2 == {"requestCookie": "request1", "redirectToSameDomainCookie": "same1"}
            redirect1 = msg["redirectList"][0]
            assert redirect1["location"] == f"http://localhost:{S.port}/redirectReturn"
            assert redirect1["cookies"]["redirectToSameDomainCookie"]["Path"] == "/"
            assert redirect1["cookies"]["redirectToSameDomainCookie"]["value"] == "same1"

        @pytest.mark.asyncio
        @pytest.mark.it('should not send cookies to the different domain when redirected(msg.cookies)')
        async def test_0089(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/redirectToDifferentDomain")},
                             {"cookies": {"requestCookie": "request1"}})
            received = S.received_cookies()
            cookies1 = received.get(f"localhost:{S.port}/redirectToDifferentDomain")
            cookies2 = received.get(f"127.0.0.1:{S.port}/redirectReturn")
            assert cookies1 == {"requestCookie": "request1"}
            assert not cookies2
            redirect1 = msg["redirectList"][0]
            assert redirect1["location"] == f"http://127.0.0.1:{S.port}/redirectReturn"
            assert redirect1["cookies"]["redirectToDifferentDomain"]["Path"] == "/"
            assert redirect1["cookies"]["redirectToDifferentDomain"]["value"] == "different1"

        @pytest.mark.asyncio
        @pytest.mark.it('should send cookies to the same domain when redirected(msg.headers.cookie)')
        async def test_0090(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/redirectToSameDomain")},
                             {"headers": {"cookie": "requestCookie=request1"}})
            received = S.received_cookies()
            cookies1 = received.get(f"localhost:{S.port}/redirectToSameDomain")
            cookies2 = received.get(f"localhost:{S.port}/redirectReturn")
            assert cookies1 == {"requestCookie": "request1"}
            assert cookies2 == {"requestCookie": "request1", "redirectToSameDomainCookie": "same1"}
            redirect1 = msg["redirectList"][0]
            assert redirect1["location"] == f"http://localhost:{S.port}/redirectReturn"
            assert redirect1["cookies"]["redirectToSameDomainCookie"]["Path"] == "/"
            assert redirect1["cookies"]["redirectToSameDomainCookie"]["value"] == "same1"

        @pytest.mark.asyncio
        @pytest.mark.it('should not send cookies to the different domain when redirected(msg.headers.cookie)')
        async def test_0091(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/redirectToDifferentDomain")},
                             {"headers": {"cookie": "requestCookie=request1"}})
            received = S.received_cookies()
            cookies1 = received.get(f"localhost:{S.port}/redirectToDifferentDomain")
            cookies2 = received.get(f"127.0.0.1:{S.port}/redirectReturn")
            assert cookies1 == {"requestCookie": "request1"}
            assert not cookies2
            redirect1 = msg["redirectList"][0]
            assert redirect1["location"] == f"http://127.0.0.1:{S.port}/redirectReturn"
            assert redirect1["cookies"]["redirectToDifferentDomain"]["Path"] == "/"
            assert redirect1["cookies"]["redirectToDifferentDomain"]["value"] == "different1"

        @pytest.mark.asyncio
        @pytest.mark.it('should return all redirect information when redirected multiple times')
        async def test_0092(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/redirectMultipleTimes")},
                             {"headers": {"cookie": "requestCookie=request1"}})
            redirect1 = msg["redirectList"][0]
            assert redirect1["location"] == f"http://localhost:{S.port}/redirectToDifferentDomain"
            assert redirect1["cookies"]["redirectMultipleTimes"]["Path"] == "/"
            assert redirect1["cookies"]["redirectMultipleTimes"]["value"] == "multiple1"
            redirect2 = msg["redirectList"][1]
            assert redirect2["location"] == f"http://127.0.0.1:{S.port}/redirectReturn"
            assert redirect2["cookies"]["redirectToDifferentDomain"]["Path"] == "/"
            assert redirect2["cookies"]["redirectToDifferentDomain"]["value"] == "different1"

        @pytest.mark.describe('sensitive headers')
        class TestSensitiveHeaders:

            @staticmethod
            async def _redirect(same, msg, **node):
                """The headers that the target of the redirect received."""
                route = "/redirectHeadersToSameDomain" if same else "/redirectHeadersToDifferentDomain"
                await _run({"method": "GET", "ret": "obj", "url": S.url(route), **node}, msg)
                received = S.state["receivedHeaders"]
                assert f"localhost:{S.port}{route}" in received
                return received[f"{'localhost' if same else '127.0.0.1'}:{S.port}/redirectHeadersReturn"]

            @pytest.mark.asyncio
            @pytest.mark.it('should not send basic auth to the different domain when redirected')
            async def test_basic_different_domain(self):
                headers = await self._redirect(False, {}, authType="basic",
                                               credentials={"user": "userfoo", "password": "passwordfoo"})
                assert "authorization" not in headers

            @pytest.mark.asyncio
            @pytest.mark.it('should not send bearer auth to the different domain when redirected')
            async def test_bearer_different_domain(self):
                headers = await self._redirect(False, {}, authType="bearer", credentials={"password": "tokenfoo"})
                assert "authorization" not in headers

            @pytest.mark.asyncio
            @pytest.mark.it('should not send mixed-case Authorization/Cookie/Host headers to the different domain when redirected(msg.headers)')
            async def test_msg_headers_different_domain(self):
                headers = await self._redirect(False, {"headers": {
                    "Authorization": "Bearer msgtoken", "Cookie": "session=secret", "Host": f"localhost:{S.port}",
                    "X-Other": "keep"}})
                assert "authorization" not in headers
                assert "cookie" not in headers
                assert headers["host"] == f"127.0.0.1:{S.port}"
                assert headers["x-other"] == "keep"

            @pytest.mark.asyncio
            @pytest.mark.it('should not send mixed-case Authorization/Cookie headers to the different domain when redirected(node headers)')
            async def test_node_headers_different_domain(self):
                headers = await self._redirect(False, {}, headers=[
                    {"keyType": "other", "keyValue": "Authorization", "valueType": "other", "valueValue": "Bearer nodetoken"},
                    {"keyType": "other", "keyValue": "Cookie", "valueType": "other", "valueValue": "session=secret"}])
                assert "authorization" not in headers
                assert "cookie" not in headers

            @pytest.mark.asyncio
            @pytest.mark.it('should send mixed-case Authorization/Cookie headers to the same domain when redirected')
            async def test_msg_headers_same_domain(self):
                headers = await self._redirect(True, {"headers": {
                    "Authorization": "Bearer msgtoken", "Cookie": "session=secret"}})
                assert headers["authorization"] == "Bearer msgtoken"
                assert headers["cookie"] == "session=secret"

            @pytest.mark.asyncio
            @pytest.mark.it('should send basic auth to the same domain when redirected')
            async def test_basic_same_domain(self):
                headers = await self._redirect(True, {}, authType="basic",
                                               credentials={"user": "userfoo", "password": "passwordfoo"})
                assert headers["authorization"] == "Basic " + base64.b64encode(b"userfoo:passwordfoo").decode()

        @pytest.mark.asyncio
        @pytest.mark.it('should not mix redirect information between concurrent requests')
        async def test_concurrent_redirects(self):
            msgs = await run_flow_with_msgs_ntimes(_flow({"method": "GET", "ret": "obj"}), [
                {"id": "userA", "url": S.url("/redirectDelayed?id=userA&delay=200")},
                {"id": "userB", "url": S.url("/redirectDelayed?id=userB&delay=0")},
            ], 2)
            assert {m["id"]: [r["cookies"]["sess"]["value"] for r in m["redirectList"]] for m in msgs} == {
                "userA": ["userA"], "userB": ["userB"]}

    @pytest.mark.describe('should parse broken headers')
    class TestShouldParseBrokenHeaders:
        @pytest.mark.asyncio
        @pytest.mark.it('should accept broken headers')
        async def test_0093(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": f"http://localhost:{S.broken_port}/",
                              "insecureHTTPParser": True}, {"payload": "foo"})
            assert msg["payload"] == "HelloWorld"

        @pytest.mark.asyncio
        @pytest.mark.it('should reject broken headers')
        async def test_0094(self):
            msg = await _run({"method": "GET", "ret": "obj", "url": f"http://localhost:{S.broken_port}/"},
                             {"payload": "foo"})
            assert re.search(r"RequestError: Parse Error", msg["payload"])


@pytest.mark.asyncio
async def test_default_user_agent_is_the_one_of_got():
    """got, the client of upstream, sends its own `user-agent` unless the message has one."""
    msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/rawHeaders")}, {"payload": "foo"})
    headers = {k.lower(): v for k, v in msg["payload"]["headers"].items()}
    assert headers["user-agent"] == "got (https://github.com/sindresorhus/got)"
    msg = await _run({"method": "GET", "ret": "obj", "url": S.url("/rawHeaders")},
                     {"payload": "foo", "headers": {"User-Agent": "mine"}})
    headers = {k.lower(): v for k, v in msg["payload"]["headers"].items()}
    assert headers["user-agent"] == "mine"
