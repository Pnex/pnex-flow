"""Ported specs for the editor websocket (`editor/comms.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/editor/comms_spec.js` (v5.0.12).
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
from websockets.exceptions import ConnectionClosed, InvalidStatus
from websockets.sync.client import connect

from tests.editor_api import CORS_FUNCTION, RedServer, bearer, credentials, sessions_file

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


def test_a_status_has_the_node_id_of_the_flows_file(tmp_path):
    """Node-RED 1.2 and earlier made ids such as `abcdef12.345678`: the editor knows only this form."""
    flows = [
        {"id": "f1", "type": "tab"},
        {"id": "i1", "type": "inject", "z": "f1", "props": [], "x": 10, "y": 10, "wires": [["abcdef12.345678"]]},
        {"id": "abcdef12.345678", "type": "function", "z": "f1", "func": "node.status({text: 'ready'});",
         "outputs": 0, "x": 20, "y": 10, "wires": []},
    ]
    with RedServer(tmp_path, flows=flows) as server, connect(server.ws_url(), open_timeout=3) as ws:
        ws.send('{"subscribe":"status/#"}')
        time.sleep(0.1)
        _inject(server)
        _, batch = _recv_topic(ws, 'status/abcdef12.345678')
        assert batch[0]['data'] == {'text': 'ready'}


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

        @pytest.mark.it('rejects connections for non-string token')
        def test_rejects_connections_for_non_string_token(self, secured):
            with connect(secured.ws_url(), open_timeout=3) as ws:
                ws.send('{"auth":1234}')
                _closed_after_fail(ws)

        @pytest.mark.skip(reason=TOKENS_FUNCTION)
        @pytest.mark.it('rejects connections when user-provided-token handler throws')
        def test_rejects_connections_when_the_handler_throws(self):
            pass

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


def _accepts(server, origin=None, **headers):
    """Whether the server accepts the websocket (upstream `tryConnect`)."""
    try:
        with connect(server.ws_url(), open_timeout=3, origin=origin, additional_headers=headers):
            return True
    except InvalidStatus as e:
        assert e.response.status_code == 403
        return False


@pytest.mark.describe('api/editor/comms')
class TestEditorCommsOrigin:

    @pytest.mark.describe('origin check')
    class TestOriginCheck:

        @pytest.fixture
        def cors(self, tmp_path):
            """Whether a server with this `httpAdminCors` accepts each origin."""
            def check(cors, *origins):
                with RedServer(tmp_path, settings={"httpAdminCors": cors}) as srv:
                    return [_accepts(srv, origin) for origin in origins]
            return check

        @pytest.mark.it('accepts connections with no Origin header')
        def test_no_origin(self, server):
            assert _accepts(server)

        @pytest.mark.it('accepts same-origin connections')
        def test_same_origin(self, server):
            assert _accepts(server, f'http://127.0.0.1:{server.port}')

        @pytest.mark.it('rejects cross-origin connections')
        def test_cross_origin(self, server):
            assert not _accepts(server, 'http://evil.example')

        @pytest.mark.it('rejects same host on a different port')
        def test_other_port(self, server):
            assert not _accepts(server, f'http://127.0.0.1:{server.port + 1}')

        @pytest.mark.it('rejects opaque "null" origin')
        def test_null(self, server):
            assert not _accepts(server, 'null')

        @pytest.mark.describe('X-Forwarded-Host')
        class TestXForwardedHost:

            @pytest.mark.it('accepts origin matching X-Forwarded-Host')
            def test_match(self, server):
                assert _accepts(server, 'https://public.example:8443', **{'X-Forwarded-Host': 'public.example:8443'})

            @pytest.mark.it('accepts origin matching any entry in a list')
            def test_list(self, server):
                assert _accepts(server, 'https://public.example',
                                **{'X-Forwarded-Host': 'internal.example, public.example'})

            @pytest.mark.it('rejects origin not matching X-Forwarded-Host')
            def test_no_match(self, server):
                assert not _accepts(server, 'https://evil.example', **{'X-Forwarded-Host': 'public.example'})

        @pytest.mark.describe('Forwarded')
        class TestForwarded:

            @pytest.mark.it('accepts origin matching unquoted host=')
            def test_unquoted(self, server):
                assert _accepts(server, 'https://public.example:8443',
                                Forwarded='for=192.0.2.60;proto=https;host=public.example:8443')

            @pytest.mark.it('accepts origin matching quoted host= in a later element')
            def test_quoted(self, server):
                assert _accepts(server, 'https://public.example:8443',
                                Forwarded='for=10.0.0.1, for=192.0.2.60;host="public.example:8443"')

            @pytest.mark.it('matches the host key case-insensitively')
            def test_key_case(self, server):
                assert _accepts(server, 'https://public.example', Forwarded='Host=public.example;proto=https')

            @pytest.mark.it('rejects origin not matching host=')
            def test_no_match(self, server):
                assert not _accepts(server, 'https://evil.example', Forwarded='for=192.0.2.60;host=public.example')

        @pytest.mark.describe('httpAdminCors')
        class TestHttpAdminCors:

            @pytest.mark.it('accepts any origin when httpAdminCors has no origin set')
            def test_no_origin(self, cors):
                assert cors({}, 'http://other.example') == [True]

            @pytest.mark.it('accepts any origin when origin is "*"')
            def test_any(self, cors):
                assert cors({"origin": "*"}, 'http://other.example') == [True]

            @pytest.mark.it('accepts any origin when origin is true')
            def test_true(self, cors):
                assert cors({"origin": True}, 'http://other.example') == [True]

            @pytest.mark.it('rejects all cross origins when origin is false')
            def test_false(self, cors):
                assert cors({"origin": False}, 'http://other.example') == [False]

            @pytest.mark.it('accepts matching string origin')
            def test_string(self, cors):
                assert cors({"origin": "http://other.example"}, 'http://other.example', 'http://evil.example') == [
                    True, False]

            @pytest.mark.it('accepts origin matching an entry in an array')
            def test_array(self, cors):
                # The second entry of upstream is a RegExp.
                assert cors({"origin": ["http://a.example", "http://sub.other.example"]}, 'http://a.example',
                            'http://sub.other.example', 'http://evil.example') == [True, True, False]

            @pytest.mark.skip(reason=CORS_FUNCTION)
            @pytest.mark.it('accepts origin matching a RegExp')
            def test_regexp(self):
                pass

            @pytest.mark.skip(reason=CORS_FUNCTION)
            @pytest.mark.it('uses the result of an origin function')
            def test_function(self):
                pass

            @pytest.mark.skip(reason=CORS_FUNCTION)
            @pytest.mark.it('rejects if the origin function returns an error')
            def test_function_error(self):
                pass

            @pytest.mark.it('accepts "null" origin only when explicitly permitted')
            def test_null(self, cors):
                assert cors({"origin": "null"}, 'null') == [True]
