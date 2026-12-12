import asyncio
import json
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest
from websocket_runtime import READY_TIMEOUT, websocket_runtime

# Each test starts the binary: see `websocket_runtime`.
pytestmark = pytest.mark.timeout(READY_TIMEOUT + 10)


def _http(runtime) -> str:
    return runtime.replace("ws://", "http://")


def _request(url, method="GET", body=None, headers=None):
    """The status, the headers and the body of a request; an HTTP error is an answer too."""
    request = Request(url, data=body, method=method, headers=headers or {})
    try:
        with urlopen(request, timeout=5) as response:
            return response.status, response.headers, response.read()
    except HTTPError as error:
        return error.code, error.headers, error.read()


async def _wait_route(url, **kwargs):
    """The first answer that is not `404`: a node adds its route when its task starts, just after
    the flows log `Started flows`."""
    deadline = time.monotonic() + 3
    while True:
        answer = await asyncio.to_thread(_request, url, **kwargs)
        if answer[0] != 404 or time.monotonic() > deadline:
            return answer
        await asyncio.sleep(.05)


@pytest.mark.asyncio
async def test_http_response_session_survives_function_and_message_id_change():
    flow = [
        {"id":"a", "type":"tab"},
        {"id":"1", "z":"a", "type":"http in", "url":"/reply", "method":"get", "wires":[["2"]]},
        {"id":"2", "z":"a", "type":"function", "func":"msg._msgid = '000000000000ffff'; msg.payload = msg.req.method + ':reply'; msg.statusCode = 201; return msg;", "wires":[["3"]]},
        {"id":"3", "z":"a", "type":"http response"},
    ]
    async with websocket_runtime(flow) as runtime:
        for _ in range(3):
            status, _, body = await _wait_route(_http(runtime) + "/reply")
            assert (status, body) == (201, b"GET:reply")


ECHO = "msg.payload = {payload: msg.payload, params: msg.req.params, query: msg.req.query, url: msg.req.url, baseUrl: msg.req.baseUrl, originalUrl: msg.req.originalUrl}; return msg;"


def _echo_flow(url, method):
    return [
        {"id":"a", "type":"tab"},
        {"id":"1", "z":"a", "type":"http in", "url":url, "method":method, "wires":[["2"]]},
        {"id":"2", "z":"a", "type":"function", "func":ECHO, "wires":[["3"]]},
        {"id":"3", "z":"a", "type":"http response"},
    ]


@pytest.mark.asyncio
async def test_http_in_is_served_by_the_editor_server_under_http_node_root():
    async with websocket_runtime(_echo_flow("/user/:id", "get"), {"httpNodeRoot": "/api"}) as runtime:
        status, headers, body = await _wait_route(_http(runtime) + "/api/user/42?a=1&a=2&b[c]=d")
        assert status == 200, body
        assert headers["Content-Type"] == "application/json; charset=utf-8"
        assert json.loads(body) == {
            "payload": {"a": ["1", "2"], "b": {"c": "d"}}, "params": {"id": "42"},
            "query": {"a": ["1", "2"], "b": {"c": "d"}}, "url": "/user/42?a=1&a=2&b[c]=d",
            "baseUrl": "/api", "originalUrl": "/api/user/42?a=1&a=2&b[c]=d",
        }
        # Outside `httpNodeRoot` there is no node route; the admin API stays at `/`.
        assert (await asyncio.to_thread(_request, _http(runtime) + "/user/42"))[0] == 404
        assert (await asyncio.to_thread(_request, _http(runtime) + "/settings"))[0] == 200


@pytest.mark.asyncio
async def test_http_in_parses_post_bodies_as_upstream():
    async with websocket_runtime(_echo_flow("/data", "post")) as runtime:
        url = _http(runtime) + "/data"
        status, _, body = await _wait_route(url, method="POST", body=b'{"a":1}', headers={"Content-Type": "application/json"})
        assert (status, json.loads(body)["payload"]) == (200, {"a": 1})
        status, _, body = await _wait_route(url, method="POST", body=b'a=1&b=x+y', headers={"Content-Type": "application/x-www-form-urlencoded"})
        assert json.loads(body)["payload"] == {"a": "1", "b": "x y"}
        status, _, body = await _wait_route(url, method="POST", body=b'hello', headers={"Content-Type": "text/plain"})
        assert json.loads(body)["payload"] == "hello"
        status, _, body = await _wait_route(url, method="POST", body=b'\x00\xff', headers={"Content-Type": "application/octet-stream"})
        assert json.loads(body)["payload"] == {"type": "Buffer", "data": [0, 255]}
        # body-parser `strict`: an invalid JSON body is a node warning and `500`.
        status, _, _ = await _wait_route(url, method="POST", body=b'nope', headers={"Content-Type": "application/json"})
        assert status == 500
        # A route answers only its own method.
        assert (await asyncio.to_thread(_request, url))[0] == 404


@pytest.mark.asyncio
async def test_http_response_headers_cookies_and_status_as_express():
    flow = [
        {"id":"a", "type":"tab"},
        {"id":"1", "z":"a", "type":"http in", "url":"/c", "method":"get", "wires":[["2"]]},
        {"id":"2", "z":"a", "type":"function", "func":"msg.payload = 'hi'; msg.statusCode = 404; msg.headers = {'x-a': 'msg', 'x-b': 'msg'}; msg.cookies = {one: 'v 1', two: {value: 'v2', httpOnly: true}, gone: null}; return msg;", "wires":[["3"]]},
        {"id":"3", "z":"a", "type":"http response", "statusCode":"202", "headers":{"x-a":"node"}},
    ]
    async with websocket_runtime(flow) as runtime:
        status, headers, body = await _wait_route(_http(runtime) + "/c")
        assert (status, body) == (202, b"hi")
        assert headers["x-a"] == "node" and headers["x-b"] == "msg"
        assert headers["Content-Type"] == "text/html; charset=utf-8"
        assert headers["ETag"].startswith('W/"2-')
        request = Request(_http(runtime) + "/c")
        with urlopen(request, timeout=5) as response:
            cookies = response.headers.get_all("Set-Cookie")
        assert cookies == ["one=v%201; Path=/", "two=v2; Path=/; HttpOnly",
                           "gone=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT"]


@pytest.mark.asyncio
async def test_http_node_auth_and_cors_apply_to_node_routes():
    settings = {"httpNodeAuth": {"user": "fred", "pass": "5f4dcc3b5aa765d61d8327deb882cf99"},
                "httpNodeCors": {"origin": "*", "methods": "GET,PUT"}}
    async with websocket_runtime(_echo_flow("/x", "get"), settings) as runtime:
        url = _http(runtime) + "/x"
        status, headers, _ = await asyncio.to_thread(_request, url)
        assert status == 401 and headers["WWW-Authenticate"] == 'Basic realm="Authorization Required"'
        auth = {"Authorization": "Basic ZnJlZDpwYXNzd29yZA=="}  # fred:password
        status, headers, _ = await _wait_route(url, headers=auth)
        assert status == 200 and headers["Access-Control-Allow-Origin"] == "*"
        status, headers, _ = await asyncio.to_thread(_request, url, method="OPTIONS")
        assert status == 204 and headers["Access-Control-Allow-Methods"] == "GET,PUT"


@pytest.mark.asyncio
async def test_http_node_root_false_creates_no_route():
    async with websocket_runtime(_echo_flow("/x", "get"), {"httpNodeRoot": False}) as runtime:
        await asyncio.sleep(.2)
        assert (await asyncio.to_thread(_request, _http(runtime) + "/x"))[0] == 404
        assert any("Cannot create http-in node when httpNodeRoot set to false" in line for line in runtime.logs)


@pytest.mark.asyncio
async def test_websocket_listener_path_is_under_http_node_root():
    import websockets
    flow = [
        {"id":"a", "type":"tab"},
        {"id":"1", "type":"websocket-listener", "path":"/ws", "wholemsg":"false"},
        {"id":"2", "z":"a", "type":"websocket in", "server":"1", "wires":[["3"]]},
        {"id":"3", "z":"a", "type":"websocket out", "server":"1"},
    ]
    async with websocket_runtime(flow, {"httpNodeRoot": "/nodes"}) as runtime:
        async with websockets.connect(runtime + "/nodes/ws") as socket:
            await socket.send("hello")
            assert await asyncio.wait_for(socket.recv(), 5) == "hello"


@pytest.mark.asyncio
async def test_headless_run_serves_node_routes_without_admin_api():
    async with websocket_runtime(_echo_flow("/x", "get"), args=("--headless",)) as runtime:
        status, _, body = await _wait_route(_http(runtime) + "/x?q=1")
        assert status == 200 and json.loads(body)["query"] == {"q": "1"}
        assert (await asyncio.to_thread(_request, _http(runtime) + "/settings"))[0] == 404
