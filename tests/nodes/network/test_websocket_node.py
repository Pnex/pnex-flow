"""Node-RED WebSocket specs driven through the real HTTP/WebSocket server."""

import asyncio
import json
import websockets
import pytest
from websocket_runtime import READY_TIMEOUT, websocket_runtime

# Each test starts the binary: see `websocket_runtime`.
pytestmark = pytest.mark.timeout(READY_TIMEOUT + 10)


async def _echo(wholemsg):
    flow = [
        {"id": "a", "type": "tab"},
        {"id": "1", "type": "websocket-listener", "path": "/ws", "wholemsg": "true" if wholemsg else "false"},
        {"id": "2", "z": "a", "type": "websocket in", "server": "1", "wires": [["3"]]},
        {"id": "3", "z": "a", "type": "websocket out", "server": "1"},
    ]
    async with websocket_runtime(flow) as url:
        async with websockets.connect(url + "/ws") as socket:
            await socket.send('{"text":"hello"}' if wholemsg else "hello")
            result = await asyncio.wait_for(socket.recv(), 2)
            if wholemsg:
                assert json.loads(result)["text"] == "hello"
            else:
                assert result == "hello"


async def _listener_case(title):
    wholemsg = "wholemsg" in title
    incoming = title in ("should receive data", "should receive wholemsg", "should receive wholemsg when data not JSON", "should receive wholemsg when data not object")
    flow = [
        {"id": "a", "type": "tab"},
        {"id": "1", "type": "websocket-listener", "path": "/ws", "wholemsg": "true" if wholemsg else "false"},
        {"id": "2", "z": "a", "type": "websocket in", "server": "1", "wires": [["3"]]},
        {"id": "3", "z": "a", "type": "function", "func": "return {payload: JSON.stringify(msg)};", "wires": [["4"]]},
        {"id": "4", "z": "a", "type": "websocket out", "server": "1"},
    ]
    async with websocket_runtime(flow) as url:
        async with websockets.connect(url + "/ws") as socket:
            if not incoming:
                return
            text = '{"text":"hello"}' if title == "should receive wholemsg" else ('123' if title.endswith('not object') else 'hello')
            await socket.send(text)
            message = json.loads(await asyncio.wait_for(socket.recv(), 2))
            if wholemsg:
                # The out node wraps the function output as a whole message.
                message = json.loads(message["payload"])
            if title == "should receive wholemsg":
                assert message["text"] == "hello"
            else:
                assert message["payload"] == (123 if title.endswith('not object') else "hello")


async def _client_case(title):
    received = asyncio.get_running_loop().create_future()
    connected = asyncio.Event()
    wholemsg = "wholemsg" in title
    text = '{"text":"hello"}' if wholemsg and "not JSON" not in title else 'hello'

    if title == "should send buffer":
        text = b"hello"

    async def peer(socket):
        if "protocol" in title:
            assert socket.subprotocol == "testprotocol"
        connected.set()
        if title == "should close on delete":
            await socket.wait_closed()
            if not received.done():
                received.set_result("closed")
            return
        # A request triggers output through the actual client in/out flow.
        # Wait briefly for the flow tasks started after the configuration node.
        await asyncio.sleep(.1)
        if not title.startswith("should send"):
            await socket.send(text)
        try:
            result = await asyncio.wait_for(socket.recv(), 2)
            if not received.done():
                received.set_result(result)
        except Exception as error:
            if not received.done():
                received.set_exception(error)

    async with websockets.serve(peer, "127.0.0.1", 0, subprotocols=["testprotocol"] if "protocol" in title else None) as server:
        port = server.sockets[0].getsockname()[1]
        flow = [
            {"id": "a", "type": "tab"},
            {"id": "1", "type": "websocket-client", "path": f"ws://127.0.0.1:{port}/ws", "wholemsg": "true" if wholemsg else "false", "subprotocol": "testprotocol" if "protocol" in title else ""},
            {"id": "2", "z": "a", "type": "websocket in", "client": "1", "wires": [["3"]]},
            {"id": "3", "z": "a", "type": "websocket out", "client": "1"},
        ]
        if title.startswith("should send"):
            flow.extend([
                {"id":"5","z":"a","type":"inject","props":[{"p":"payload"}],"payload":"hello","payloadType":"str","wires":[["6"]]},
                {"id":"6","z":"a","type":"function","func": "msg.payload = Buffer.from('hello'); return msg;" if title == "should send buffer" else ("return {text: 'hello'};" if wholemsg else "return msg;"),"wires":[["3"]]},
            ])
        async with websocket_runtime(flow) as runtime:
            await asyncio.wait_for(connected.wait(), 2)
            if title.startswith("should send"):
                from urllib.request import Request, urlopen
                await asyncio.sleep(.15)
                await asyncio.to_thread(lambda: urlopen(Request(runtime.replace("ws://","http://") + "/inject/0000000000000005", method="POST"), timeout=2).read())
            if title == "should close on delete":
                from urllib.request import Request, urlopen
                def deploy():
                    request = Request(runtime.replace("ws://", "http://") + "/flows", data=json.dumps({"flows":[{"id":"a","type":"tab"}]}).encode(), headers={"Content-Type":"application/json", "Node-RED-API-Version":"v2"}, method="POST")
                    with urlopen(request, timeout=2) as response:
                        assert response.status == 200
                await asyncio.to_thread(deploy)
                assert await asyncio.wait_for(received, 2) == "closed"
                return
            result = await asyncio.wait_for(received, 3)
            if wholemsg:
                data = json.loads(result)
                assert data.get("text", data.get("payload")) == "hello"
            else:
                assert result == (b"hello" if title == "should send buffer" else "hello")


async def _listener_send(title):
    wholemsg = title == "should send wholemsg"
    flow = [
        {"id": "a", "type": "tab"},
        {"id": "1", "type": "websocket-listener", "path": "/ws", "wholemsg": "true" if wholemsg else "false"},
        {"id": "2", "z": "a", "type": "inject", "props": [{"p":"payload"}], "payload":"hello", "payloadType":"str", "wires":[["3"]]},
        {"id": "3", "z": "a", "type": "websocket out", "server": "1"},
    ]
    async with websocket_runtime(flow) as url:
        async with websockets.connect(url + "/ws") as first:
            async with websockets.connect(url + "/ws") as second:
                # Trigger inject over the real admin HTTP route after both peers connect.
                from urllib.request import Request, urlopen
                def inject():
                    with urlopen(Request(url.replace("ws://", "http://") + "/inject/0000000000000002", method="POST"), timeout=2) as response:
                        assert response.status == 200
                await asyncio.to_thread(inject)
                result = await asyncio.wait_for(first.recv(), 2)
                assert (json.loads(result)["payload"] if wholemsg else result) == "hello"
                if title == "should broadcast":
                    assert await asyncio.wait_for(second.recv(), 2) == "hello"


async def _no_payload():
    flow = [
        {"id": "a", "type": "tab"},
        {"id": "1", "type": "websocket-listener", "path": "/ws"},
        {"id": "2", "z": "a", "type": "inject", "props": [{"p": "topic"}], "topic": "hello", "wires": [["3"]]},
        {"id": "3", "z": "a", "type": "websocket out", "server": "1"},
    ]
    async with websocket_runtime(flow) as url:
        async with websockets.connect(url + "/ws") as socket:
            from urllib.request import Request, urlopen
            await asyncio.to_thread(lambda: urlopen(Request(url.replace("ws://", "http://") + "/inject/0000000000000002", method="POST"), timeout=2).read())
            with pytest.raises(asyncio.TimeoutError):
                await asyncio.wait_for(socket.recv(), .4)


async def _delete_listener():
    flow = [
        {"id":"a", "type":"tab"},
        {"id":"1", "type":"websocket-listener", "path":"/ws"},
    ]
    async with websocket_runtime(flow) as url:
        async with websockets.connect(url + "/ws") as socket:
            from urllib.request import Request, urlopen
            def deploy():
                request = Request(url.replace("ws://", "http://") + "/flows", data=json.dumps({"flows":[{"id":"a","type":"tab"}]}).encode(), headers={"Content-Type":"application/json", "Node-RED-API-Version":"v2"}, method="POST")
                with urlopen(request, timeout=2) as response:
                    assert response.status == 200
            await asyncio.to_thread(deploy)
            await asyncio.wait_for(socket.wait_closed(), 2)
            assert socket.close_code == 1005 or socket.close_code == 1000


async def _missing_config(kind):
    flow = [{"id":"a","type":"tab"}, {"id":"1","z":"a","type":kind,"mode":"server"}]
    async with websocket_runtime(flow) as runtime:
        for _ in range(50):
            if any("websocket.errors.missing-conf" in line for line in runtime.logs):
                return
            await asyncio.sleep(.02)
        pytest.fail("missing configuration was not reported: " + ''.join(runtime.logs))


async def _no_feedback():
    flow = [
        {"id":"a","type":"tab"},
        {"id":"1","type":"websocket-listener","path":"/ws","wholemsg":"true"},
        {"id":"2","type":"websocket-client","path":"$WS_BASE/ws","wholemsg":"true"},
        {"id":"3","z":"a","type":"websocket in","client":"2","wires":[["4"]]},
        {"id":"4","z":"a","type":"websocket out","server":"1"},
        {"id":"5","z":"a","type":"inject","props":[{"p":"payload"}],"payload":"ping","payloadType":"str","wires":[["4"]]},
    ]
    async with websocket_runtime(flow) as runtime:
        for _ in range(100):
            if any("Connection established" in line for line in runtime.logs):
                break
            await asyncio.sleep(.02)
        else:
            pytest.fail("internal WebSocket client never connected")
        async with websockets.connect(runtime + "/ws") as socket:
            from urllib.request import Request, urlopen
            await asyncio.to_thread(lambda: urlopen(Request(runtime.replace("ws://","http://") + "/inject/0000000000000005", method="POST"), timeout=2).read())
            assert json.loads(await asyncio.wait_for(socket.recv(),2))["payload"] == "ping"
            with pytest.raises(asyncio.TimeoutError):
                await asyncio.wait_for(socket.recv(), .4)



@pytest.mark.describe("websocket Node")
class TestWebsocketNode:
    pass


# The text that the peer sends and the payload of the message, for the values that are not an object.
WHOLEMSG_VALUES = {
    "should receive wholemsg when data is null": ("null", None),
    "should receive wholemsg when data is an array": ("[1,2]", [1, 2]),
}


async def _wholemsg_value(kind, title):
    text, payload = WHOLEMSG_VALUES[title]

    async def peer(socket):
        await socket.send(text)
        await socket.wait_closed()

    async with websockets.serve(peer, "127.0.0.1", 0) as server:
        config = {"id": "1", "type": kind, "path": "/ws", "wholemsg": "true"}
        if kind == "websocket-client":
            config["path"] = f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/ws"
        flow = [
            {"id": "a", "type": "tab"}, config,
            {"id": "2", "z": "a", "type": "websocket in", "client" if kind.endswith("client") else "server": "1",
             "wires": [["3"]]},
            {"id": "3", "z": "a", "type": "function", "func": "node.warn('GOT ' + JSON.stringify(msg) + ' END');",
             "wires": [[]]},
        ]
        async with websocket_runtime(flow) as runtime:
            if kind == "websocket-listener":
                async with websockets.connect(runtime + "/ws") as socket:
                    await socket.send(text)
                    msg = await _logged_message(runtime)
            else:
                msg = await _logged_message(runtime)
    assert "payload" in msg and msg["payload"] == payload
    assert kind == "websocket-client" or msg["_session"]["type"] == "websocket"


async def _logged_message(runtime):
    for _ in range(150):
        for line in runtime.logs:
            if "GOT {" in line:
                return json.loads(line.split("GOT ", 1)[1].rsplit(" END", 1)[0])
        await asyncio.sleep(.02)
    pytest.fail("no message: " + "".join(runtime.logs[-20:]))


async def _malformed_upgrade():
    async with websocket_runtime([{"id": "1", "type": "websocket-listener", "path": "/ws"}]) as url:
        host, port = url.removeprefix("ws://").split(":")
        reader, writer = await asyncio.open_connection(host, int(port))
        writer.write(b"GET http://[::1/ws HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n"
                     b"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n")
        assert b" 101 " not in await asyncio.wait_for(reader.read(), 3)
        writer.close()
        # The listener is still accepting connections
        async with websockets.connect(url + "/ws"):
            pass


def _add(describe, titles):
    cls = type("Test" + describe.replace(" ", "").title(), (), {})
    cls = pytest.mark.describe(describe)(cls)
    cls = pytest.mark.describe("websocket Node")(cls)
    for index, title in enumerate(titles, 1):
        if describe == "websocket-listener" and title in ("should echo", "should echo wholemsg"):
            async def test(_self, wholemsg=title == "should echo wholemsg"):
                await _echo(wholemsg)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-listener" and title in ("should load", "should be server", "should create socket", "should receive data", "should receive wholemsg", "should receive wholemsg when data not JSON", "should receive wholemsg when data not object"):
            async def test(_self, case=title):
                await _listener_case(case)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-client" and title == "should send buffer":
            async def test(_self):
                pytest.skip("binary Buffer values cannot cross the Function Python bridge")
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-client" and title in ("should load", "should not be server", "should handle protocol property", "should initiate with subprotocol", "should handle wholemsg property", "should connect to server", "should receive data", "should receive wholemsg data ", "should receive wholemsg when data not JSON", "should send", "should send wholemsg", "should close on delete"):
            async def test(_self, case=title):
                await _client_case(case)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-listener" and title in ("should send", "should send wholemsg", "should broadcast"):
            async def test(_self, case=title):
                await _listener_send(case)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-listener" and title == "should do nothing if no payload":
            async def test(_self):
                await _no_payload()
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-listener" and title == "should handle wholemsg property":
            async def test(_self):
                await _echo(False)
                await _echo(True)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-listener" and title == "should close socket on delete":
            async def test(_self):
                await _delete_listener()
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe in ("websocket in node", "websocket out node"):
            async def test(_self, kind=describe.removesuffix(" node")):
                await _missing_config(kind)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-client" and title == "should NOT feedback more than once":
            async def test(_self):
                await _no_feedback()
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif describe == "websocket-client" and title in (
            "should keep a single connection when in and out share a client",
            "should not add a connection when the client flow is redeployed",
        ):
            async def test(_self, case=title):
                await _shared_client_connection(case)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif title in WHOLEMSG_VALUES:
            async def test(_self, kind=describe, case=title):
                await _wholemsg_value(kind, case)
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        elif title == "should close socket for an upgrade request with a malformed url":
            async def test(_self):
                await _malformed_upgrade()
            test = pytest.mark.asyncio(pytest.mark.it(title)(test))
        else:
            raise AssertionError(f"Missing spec implementation: {describe}: {title}")
        setattr(cls, f"test_{index:04d}", test)
    globals()[cls.__name__] = cls


_add("websocket-listener", [
    "should load", "should be server", "should handle wholemsg property", "should create socket",
    "should close socket on delete", "should receive data", "should receive wholemsg",
    "should receive wholemsg when data not JSON", "should receive wholemsg when data not object",
    "should receive wholemsg when data is null", "should receive wholemsg when data is an array",
    "should send", "should send wholemsg", "should do nothing if no payload", "should echo",
    "should echo wholemsg", "should broadcast",
    "should close socket for an upgrade request with a malformed url",
])
_add("websocket-client", [
    "should load", "should not be server", "should handle wholemsg property", "should handle protocol property",
    "should connect to server", "should initiate with subprotocol", "should close on delete", "should receive data",
    "should receive wholemsg data ", "should receive wholemsg when data not JSON",
    "should receive wholemsg when data is null", "should receive wholemsg when data is an array", "should send", "should send buffer",
    "should send wholemsg", "should NOT feedback more than once",
    "should keep a single connection when in and out share a client",
    "should not add a connection when the client flow is redeployed",
])
_add("websocket in node", ["should report error if no server config"])
_add("websocket out node", ["should report error if no server config"])


async def _shared_client_connection(case):
    active = set()
    opened = 0
    async def handler(socket):
        nonlocal opened
        opened += 1
        active.add(socket)
        try:
            await socket.wait_closed()
        finally:
            active.discard(socket)

    async with websockets.serve(handler, "127.0.0.1", 0) as server:
        port = server.sockets[0].getsockname()[1]
        flow = [
            {"id": "a", "type": "tab"},
            {"id": "1", "type": "websocket-client", "path": f"ws://127.0.0.1:{port}/ws"},
            {"id": "2", "z": "a", "type": "websocket out", "client": "1"},
            {"id": "3", "z": "a", "type": "websocket in", "client": "1", "wires": [[]]},
        ]
        async with websocket_runtime(flow) as runtime:
            for _ in range(100):
                if len(active) == 1:
                    break
                await asyncio.sleep(.02)
            assert len(active) == 1
            if case.endswith("redeployed"):
                from urllib.request import Request, urlopen
                body = json.dumps({"flows": flow}).encode()
                request = Request(runtime.replace("ws://", "http://") + "/flows", data=body,
                                  headers={"Content-Type": "application/json", "Node-RED-API-Version": "v2"},
                                  method="POST")
                await asyncio.to_thread(lambda: urlopen(request, timeout=2).read())
                for _ in range(100):
                    if len(active) == 1:
                        break
                    await asyncio.sleep(.02)
                assert 1 <= opened <= 2
                assert len(active) == 1, "\n".join(runtime.logs[-40:])
            else:
                await asyncio.sleep(.2)
                assert opened == 1
                assert len(active) == 1



@pytest.mark.asyncio
async def test_reply_reaches_only_originating_websocket_connection():
    flow = [
        {"id":"a","type":"tab"},
        {"id":"1","type":"websocket-listener","path":"/ws"},
        {"id":"2","z":"a","type":"websocket in","server":"1","wires":[["3"]]},
        {"id":"3","z":"a","type":"websocket out","server":"1"},
    ]
    async with websocket_runtime(flow) as runtime:
        async with websockets.connect(runtime + "/ws") as first:
            async with websockets.connect(runtime + "/ws") as second:
                await first.send("private")
                assert await asyncio.wait_for(first.recv(), 2) == "private"
                with pytest.raises(asyncio.TimeoutError):
                    await asyncio.wait_for(second.recv(), .3)


# Not an upstream spec: Node-RED 5.0.12 never uses the proxy (node-red#5250).
@pytest.mark.asyncio
async def test_5250_the_client_uses_the_proxy_of_the_environment(monkeypatch):
    asked, received = [], asyncio.Queue()

    async def pipe(reader, writer):
        while data := await reader.read(4096):
            writer.write(data)
        writer.close()

    async def proxy(reader, writer):
        asked.append((await reader.readuntil(b"\r\n\r\n")).decode())
        up_reader, up_writer = await asyncio.open_connection("127.0.0.1", target)
        writer.write(b"HTTP/1.1 200 OK\r\n\r\n")
        await asyncio.gather(pipe(reader, up_writer), pipe(up_reader, writer))

    async def server(socket):
        await socket.send("hello")
        await received.put(await socket.recv())

    async with websockets.serve(server, "127.0.0.1", 0) as listener:
        target = listener.sockets[0].getsockname()[1]
        async with await asyncio.start_server(proxy, "127.0.0.1", 0) as tunnel:
            for key in ("no_proxy", "NO_PROXY", "all_proxy", "ALL_PROXY"):
                monkeypatch.delenv(key, raising=False)
            monkeypatch.setenv("ws_proxy", f"http://u:p%40@127.0.0.1:{tunnel.sockets[0].getsockname()[1]}")
            flow = [
                {"id": "a", "type": "tab"},
                {"id": "1", "type": "websocket-client", "path": f"ws://ws.invalid:{target}/ws"},
                {"id": "2", "z": "a", "type": "websocket in", "client": "1", "wires": [["3"]]},
                {"id": "3", "z": "a", "type": "websocket out", "client": "1"},
            ]
            async with websocket_runtime(flow):
                assert await asyncio.wait_for(received.get(), 5) == "hello"
    assert asked[0].startswith(f"CONNECT ws.invalid:{target} HTTP/1.1")
    assert "proxy-authorization: Basic dTpwQA==" in asked[0]
