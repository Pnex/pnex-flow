"""Ported specs for the editor websocket (`editor/comms.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/comms_spec.js` (v5.0.10).
The upstream spec sends messages with a stubbed `runtime.comms`. Here a websocket client talks to
the real `/comms` of the server, and the runtime publishes real messages: an inject node, started
with `POST /inject/:id`, sends a message to a debug node, and the debug node publishes it on the
`debug` topic.
"""

import json
import socket
import threading
import time

import pytest
from websockets.exceptions import ConnectionClosed
from websockets.sync.client import connect

from tests.editor_api import RedServer, bearer, credentials, sessions_file

pytestmark = pytest.mark.timeout(60)

TOKENS_FUNCTION = ("A token in a header or an auth packet that `adminAuth.tokens` checks: that is a JavaScript "
                   "function that `settings.js` gives to the runtime. The settings of PNeX Flow are TOML, so "
                   "the server refuses it at start (NotSupported)")

FLOWS = [
    {"id": "f1", "type": "tab", "label": "Flow 1"},
    {"id": "i1", "type": "inject", "z": "f1", "props": [{"p": "payload"}], "payload": "foo", "payloadType": "str",
     "repeat": "", "crontab": "", "once": False, "topic": "", "x": 10, "y": 10, "wires": [["d1"]]},
    {"id": "d1", "type": "debug", "z": "f1", "active": True, "tosidebar": True, "console": False,
     "tostatus": False, "complete": "payload", "targetType": "msg", "x": 20, "y": 10, "wires": []},
]


def _inject(server, headers=None):
    assert server.post('/inject/i1', headers=headers).status == 200


def _recv(ws, timeout=3):
    return ws.recv(timeout=timeout)


def _recv_topic(ws, topic, timeout=3):
    """The next message of `topic`, after the ones of other topics (heartbeats, retained)."""
    deadline = time.monotonic() + timeout
    while True:
        text = ws.recv(timeout=max(0.01, deadline - time.monotonic()))
        batch = json.loads(text)
        if isinstance(batch, list) and batch and batch[0]['topic'] == topic:
            return text, batch


def _check_debug(text, batch):
    assert len(batch) == 1
    assert batch[0]['topic'] == 'debug'
    assert batch[0]['data']['msg'] == 'foo'
    assert text.startswith('[{"topic":"debug","data":{')


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('comms'), flows=FLOWS) as srv:
        yield srv


def _still_alive_after(server, *packets, headers=None):
    with connect(server.ws_url(), open_timeout=3) as ws:
        for packet in packets:
            ws.send(packet)
        ws.send('{"subscribe":"debug"}')
        time.sleep(0.1)
        _inject(server, headers)
        _check_debug(*_recv_topic(ws, 'debug'))


def _accepts_connections(tmp_path, root, url_path):
    with RedServer(tmp_path, settings={"httpAdminRoot": root}) as server:
        with connect(server.ws_url(url_path), open_timeout=3) as ws:
            ws.send('{"auth":"x"}')
            assert _recv(ws) == '{"auth":"ok"}'


@pytest.mark.describe('api/editor/comms')
class TestEditorComms:

    @pytest.mark.describe('with default keepalive')
    class TestDefaultKeepalive:

        @pytest.mark.it('accepts connection')
        def test_accepts_connection(self, server):
            with connect(server.ws_url(), open_timeout=3) as ws:
                # No message comes before the client asks for one.
                with pytest.raises(TimeoutError):
                    ws.recv(timeout=0.3)

        @pytest.mark.it('publishes message after subscription')
        def test_publishes_message_after_subscription(self, server):
            with connect(server.ws_url(), open_timeout=3) as ws:
                ws.send('{"subscribe":"debug"}')
                time.sleep(0.1)
                _inject(server)
                _check_debug(*_recv_topic(ws, 'debug'))

        @pytest.mark.it('malformed messages are ignored')
        def test_malformed_messages_are_ignored(self, server):
            with connect(server.ws_url(), open_timeout=3) as ws:
                ws.send('not json')
                ws.send('[]')
                # Valid JSON that is not an object.
                for text in ['null', '42', 'true', '"a string"']:
                    ws.send(text)
                ws.send('{"subscribe":"debug"}')
                time.sleep(0.1)
                _inject(server)
                _check_debug(*_recv_topic(ws, 'debug'))

        @pytest.mark.it('handles runtime rejecting a subscribe request')
        def test_handles_runtime_rejecting_a_subscribe_request(self, server):
            _still_alive_after(server, '{"subscribe":"a{2,1}"}', '{"subscribe":1}')

        @pytest.mark.it('handles runtime rejecting a received message')
        def test_handles_runtime_rejecting_a_received_message(self, server):
            _still_alive_after(server, '{"topic":"foo","data":"bar"}')

        @pytest.mark.it('closes the socket for an upgrade request with a malformed url')
        def test_closes_the_socket_for_a_malformed_url(self, server):
            host, port = server.ws_url('').removeprefix('ws://').split(':')
            with socket.create_connection((host, int(port)), timeout=3) as client:
                client.sendall(b'GET http://[::1/comms HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\n'
                               b'Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n'
                               b'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n')
                received = b''
                while chunk := client.recv(1024):
                    received += chunk
            assert b' 101 ' not in received
            # The server is still accepting connections
            connect(server.ws_url(), open_timeout=3).close()

        @pytest.mark.it('acknowledges an auth packet when adminAuth is not set')
        def test_acknowledges_an_auth_packet(self, server):
            # The editor can still hold a token from when adminAuth was enabled
            with connect(server.ws_url(), open_timeout=3) as ws:
                ws.send('{"auth":"x"}')
                assert _recv(ws) == '{"auth":"ok"}'
                ws.send('{"subscribe":"debug"}')
                time.sleep(0.1)
                _inject(server)
                _check_debug(*_recv_topic(ws, 'debug'))

    @pytest.mark.describe('disabled editor')
    class TestDisabledEditor:

        @pytest.mark.it('rejects websocket connections')
        def test_rejects_websocket_connections(self, tmp_path):
            with RedServer(tmp_path, settings={"disableEditor": True}) as server:
                with pytest.raises(Exception):
                    connect(server.ws_url(), open_timeout=3).close()

    @pytest.mark.describe('non-default httpAdminRoot set: /adminPath')
    class TestAdminPath:

        @pytest.mark.it('accepts connections')
        def test_accepts_connections(self, tmp_path):
            _accepts_connections(tmp_path, '/adminPath', '/adminPath/comms')

    @pytest.mark.describe('non-default httpAdminRoot set: /adminPath/')
    class TestAdminPathSlash:

        @pytest.mark.it('accepts connections')
        def test_accepts_connections(self, tmp_path):
            _accepts_connections(tmp_path, '/adminPath/', '/adminPath/comms')

    @pytest.mark.describe('non-default httpAdminRoot set: adminPath')
    class TestAdminPathNoSlash:

        @pytest.mark.it('accepts connections')
        def test_accepts_connections(self, tmp_path):
            _accepts_connections(tmp_path, 'adminPath', '/adminPath/comms')

    @pytest.mark.describe('keep alives')
    class TestKeepAlives:

        @pytest.fixture(scope='class')
        def keepalive(self, tmp_path_factory):
            with RedServer(tmp_path_factory.mktemp('keepalive'), settings={"webSocketKeepAliveTime": 100},
                           flows=FLOWS) as srv:
                yield srv

        @pytest.mark.it('are sent')
        def test_are_sent(self, keepalive):
            with connect(keepalive.ws_url(), open_timeout=3) as ws:
                for _ in range(3):
                    msg = json.loads(_recv(ws))[0]
                    assert msg['topic'] == 'hb'
                    assert isinstance(msg['data'], (int, float))

        @pytest.mark.it('are not sent if other messages are sent')
        def test_are_not_sent_if_other_messages_are_sent(self, keepalive):
            with connect(keepalive.ws_url(), open_timeout=3) as ws:
                ws.send('{"subscribe":"debug"}')
                stop = threading.Event()

                def inject_every_50ms():
                    while not stop.wait(0.05):
                        _inject(keepalive)

                thread = threading.Thread(target=inject_every_50ms)
                thread.start()
                try:
                    count = 0
                    heartbeats = 0
                    while count < 5:
                        msg = json.loads(_recv(ws))[0]
                        # It is possible a heartbeat message may arrive - so ignore them
                        if msg['topic'] == 'hb':
                            heartbeats += 1
                            continue
                        assert msg['topic'] == 'debug'
                        assert msg['data']['msg'] == 'foo'
                        count += 1
                    assert heartbeats <= 1
                finally:
                    stop.set()
                    thread.join()


def _closed_after_fail(ws):
    """The server sends `{"auth":"fail"}` and closes the connection."""
    assert _recv(ws) == '{"auth":"fail"}'
    with pytest.raises(ConnectionClosed):
        _recv(ws)


@pytest.mark.describe('api/editor/comms')
class TestEditorCommsAuth:

    @pytest.mark.describe('authentication required, no anonymous')
    class TestNoAnonymous:

        @pytest.fixture(scope='class')
        def secured(self, tmp_path_factory):
            # `fred` exists, `barney` does not: the session 5678 has no user.
            sessions = {"1234": {"user": "fred", "scope": ["*"]}, "5678": {"user": "barney", "scope": ["*"]}}
            with RedServer(tmp_path_factory.mktemp('comms-auth'), settings={"adminAuth": credentials(("fred", "read"))},
                           flows=FLOWS, files=sessions_file(sessions)) as srv:
                yield srv

        @pytest.mark.it('prevents connections that do not authenticate')
        def test_prevents_connections_that_do_not_authenticate(self, secured):
            with connect(secured.ws_url(), open_timeout=3) as ws:
                ws.send('{"subscribe":"foo"}')
                _closed_after_fail(ws)

        @pytest.mark.it('allows connections that do authenticate')
        def test_allows_connections_that_do_authenticate(self, secured):
            with connect(secured.ws_url(), open_timeout=3) as ws:
                ws.send('{"auth":"1234"}')
                assert _recv(ws) == '{"auth":"ok"}'
                ws.send('{"subscribe":"debug"}')
                time.sleep(0.1)
                _inject(secured, bearer('1234'))
                _check_debug(*_recv_topic(ws, 'debug'))

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('allows connections that do authenticate - header-provided-token')
        def test_allows_connections_header_provided_token(self):
            pass

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('allows connections that do authenticate - header-provided-token with read permission')
        def test_allows_header_provided_token_read(self):
            pass

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('rejects connections without status.read permission - header-provided-token')
        def test_rejects_header_provided_token_without_status_read(self):
            pass

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('allows connections that do authenticate - user-provided-token')
        def test_allows_connections_user_provided_token(self):
            pass

        @pytest.mark.it('rejects connections for non-existant token')
        def test_rejects_connections_for_non_existant_token(self, secured):
            with connect(secured.ws_url(), open_timeout=3) as ws:
                ws.send('{"auth":"2345"}')
                _closed_after_fail(ws)

        @pytest.mark.it('rejects connections for invalid token')
        def test_rejects_connections_for_invalid_token(self, secured):
            with connect(secured.ws_url(), open_timeout=3) as ws:
                ws.send('{"auth":"5678"}')
                _closed_after_fail(ws)

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('rejects connections for invalid token - header-provided-token')
        def test_rejects_connections_invalid_header_provided_token(self):
            pass

        @pytest.mark.it("expires websocket sessions")
        def test_expires_websocket_sessions(self, tmp_path):
            # A short session: the server expires it 5 seconds after `expires`, as upstream. The margin
            # covers the start of the server on a loaded machine.
            expires = int(time.time() * 1000) + 10000
            files = sessions_file({"1234": {"user": "fred", "scope": ["*"], "expires": expires}})
            with RedServer(tmp_path, settings={"adminAuth": credentials(("fred", "*"))}, flows=FLOWS,
                           files=files) as server:
                with connect(server.ws_url(), open_timeout=3) as ws:
                    ws.send('{"auth":"1234"}')
                    assert _recv(ws) == '{"auth":"ok"}'
                    ws.send('{"subscribe":"debug"}')
                    time.sleep(0.1)
                    _inject(server, bearer('1234'))
                    _check_debug(*_recv_topic(ws, 'debug'))
                    assert ws.recv(timeout=30) == '{"auth":"fail"}'
                    with pytest.raises(ConnectionClosed):
                        _recv(ws)

    @pytest.mark.describe('authentication required, anonymous enabled')
    class TestAnonymous:

        @pytest.mark.it('allows anonymous connections that do not authenticate')
        def test_allows_anonymous_connections(self, tmp_path):
            admin_auth = credentials(("fred", "*"), default={"permissions": "read"})
            with RedServer(tmp_path, settings={"adminAuth": admin_auth}, flows=FLOWS,
                           files=sessions_file({"1234": {"user": "fred", "scope": "*"}})) as server:
                with connect(server.ws_url(), open_timeout=3) as ws:
                    ws.send('{"subscribe":"debug"}')
                    time.sleep(0.2)
                    # The anonymous user can read, not inject: the inject uses a token.
                    assert server.post('/inject/i1').status == 401
                    _inject(server, bearer('1234'))
                    _check_debug(*_recv_topic(ws, 'debug'))

        @pytest.mark.it('handles runtime rejecting an anonymous subscribe request')
        def test_handles_runtime_rejecting_an_anonymous_subscribe_request(self, tmp_path):
            admin_auth = credentials(("fred", "*"), default={"permissions": "read"})
            with RedServer(tmp_path, settings={"adminAuth": admin_auth}, flows=FLOWS,
                           files=sessions_file({"1234": {"user": "fred", "scope": "*"}})) as server:
                _still_alive_after(server, '{"subscribe":"a{2,1}"}', headers=bearer('1234'))
