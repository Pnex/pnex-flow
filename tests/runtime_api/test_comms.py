"""Ported specs for the comms part of the runtime API (`api/comms.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/comms_spec.js` (v5.0.12).
The upstream spec calls the event handlers of `comms` with made-up events and counts what stub
connections get. Here the events are real, and the connections are websocket clients of the
server's `/comms`:
- a runtime event: the `runtime-deploy` event of a deploy, on `notification/runtime-deploy`;
- a status event: a function node calls `node.status(...)` (in its `initialize` code, or for a
  message that an inject node sends with `POST /inject/:id`);
- a comms event: a debug node publishes a message on `debug`.
"""

import json
import time

import pytest
from websockets.sync.client import connect

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

V2 = {'Node-RED-API-Version': 'v2'}

# 16 hex digits: the status topics give the ids in this form.
HELLO = "1111111111111111"      # status `hello` at start, blank status for each message
BLANK = "2222222222222222"      # blank status at start
FILTERED = "3333333333333333"   # a status with an extra property for each message


def _inject(id, target):
    return {"id": id, "type": "inject", "z": "f1", "props": [{"p": "payload"}], "payload": "foo",
            "payloadType": "str", "repeat": "", "crontab": "", "once": False, "topic": "", "x": 10, "y": 10,
            "wires": [[target]]}


def _function(id, init, func):
    return {"id": id, "type": "function", "z": "f1", "func": func, "initialize": init, "outputs": 1,
            "x": 10, "y": 10, "wires": [[]]}


FLOWS = [
    {"id": "f1", "type": "tab", "label": "Flow 1"},
    _inject("i1", "d1"),
    {"id": "d1", "type": "debug", "z": "f1", "active": True, "tosidebar": True, "console": False,
     "tostatus": False, "complete": "payload", "targetType": "msg", "x": 20, "y": 10, "wires": []},
    _function(HELLO, "node.status({text: 'hello'});", "node.status({}); return null;"),
    _inject("i2", HELLO),
    _function(BLANK, "node.status({});", "node.status({}); return null;"),
    _inject("i3", BLANK),
    _function(FILTERED, "", "node.status({text: 'my-status', badProperty: 'should be filtered'}); return null;"),
    _inject("i4", FILTERED),
]


@pytest.fixture
def server(tmp_path):
    with RedServer(tmp_path, flows=FLOWS) as srv:
        yield srv


class Client:
    """A websocket client of `/comms` that keeps the messages it gets."""

    def __init__(self, server, *topics):
        self.ws = connect(server.ws_url(), open_timeout=3)
        self.messages = []
        for topic in topics:
            self.subscribe(topic)

    def subscribe(self, topic):
        self.ws.send(json.dumps({"subscribe": topic}))

    def read(self, wait=0.5):
        """Keep the messages that come in `wait` seconds; return all the messages so far."""
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            try:
                text = self.ws.recv(timeout=0.05)
            except TimeoutError:
                continue
            batch = json.loads(text)
            if isinstance(batch, list):
                self.messages.extend(m for m in batch if m.get('topic') != 'hb')
        return self.messages

    def topics(self, prefix=''):
        return [m['topic'] for m in self.messages if m['topic'].startswith(prefix)]

    def close(self):
        self.ws.close()


def _clients(server, *topics, count=1):
    return [Client(server, *topics) for _ in range(count)]


@pytest.mark.describe('runtime-api/comms')
class TestRuntimeApiComms:

    @pytest.mark.describe('listens for events')
    class TestListensForEvents:

        @pytest.mark.it('runtime events')
        def test_runtime_events(self, server):
            client = Client(server, 'notification/#')
            client.read()
            client.messages.clear()
            res = server.post('/flows', {"flows": FLOWS}, V2)
            assert res.status == 200
            messages = [m for m in client.read() if m['topic'] == 'notification/runtime-deploy']
            assert len(messages) == 1
            assert messages[0]['data'] == {"revision": res.json()['rev']}
            client.close()

        @pytest.mark.it('status events')
        def test_status_events(self, server):
            client = Client(server, 'status/#')
            client.read()
            client.messages.clear()
            assert server.post('/inject/i4').status == 200
            messages = client.read()
            assert len(messages) == 1
            assert messages[0]['topic'] == f'status/{FILTERED}'
            assert messages[0]['data'] == {"text": "my-status"}
            client.close()

        @pytest.mark.it('comms events')
        def test_comms_events(self, server):
            client = Client(server, 'debug')
            assert server.post('/inject/i1').status == 200
            messages = client.read()
            assert len(messages) == 1
            assert messages[0]['topic'] == 'debug'
            assert messages[0]['data']['msg'] == 'foo'
            client.close()

    @pytest.mark.describe('manages connections')
    class TestManagesConnections:

        @pytest.mark.it('adds new connections')
        def test_adds_new_connections(self, server):
            first = Client(server, 'debug')
            assert server.post('/inject/i1').status == 200
            assert len(first.read()) == 1
            second = Client(server, 'debug')
            assert server.post('/inject/i1').status == 200
            assert len(first.read()) + len(second.read()) == 3
            first.close()
            second.close()

        @pytest.mark.it('removes connections')
        def test_removes_connections(self, server):
            first, second = _clients(server, 'debug', count=2)
            assert server.post('/inject/i1').status == 200
            assert len(first.read()) + len(second.read(0.1)) == 2
            first.close()
            assert server.post('/inject/i1').status == 200
            assert len(second.read()) == 2
            second.close()

    @pytest.mark.describe('subscriptions')
    class TestSubscriptions:

        @pytest.mark.it('subscribe triggers retained messages')
        def test_subscribe_triggers_retained_messages(self, server):
            rev = server.post('/flows', {"flows": FLOWS}, V2).json()['rev']
            client = Client(server, 'notification/runtime-deploy')
            messages = client.read()
            assert messages == [{"topic": "notification/runtime-deploy", "data": {"revision": rev}}]
            client.close()

        @pytest.mark.it('retains non-blank status message')
        def test_retains_non_blank_status_message(self, server):
            client = Client(server, 'status/#')
            assert [m for m in client.read() if m['topic'] == f'status/{HELLO}'] == [
                {"topic": f"status/{HELLO}", "data": {"text": "hello"}}]
            client.close()

        @pytest.mark.it('does not retain blank status message')
        def test_does_not_retain_blank_status_message(self, server):
            client = Client(server, 'status/#')
            assert f'status/{BLANK}' not in client.topics()
            client.close()

        @pytest.mark.it('does not send blank status if first status')
        def test_does_not_send_blank_status_if_first_status(self, server):
            client = Client(server, 'status/#')
            client.read()
            client.messages.clear()
            assert server.post('/inject/i3').status == 200
            assert client.read() == []
            client.close()

        @pytest.mark.it('sends blank status if replacing retained')
        def test_sends_blank_status_if_replacing_retained(self, server):
            client = Client(server, 'status/#')
            assert client.read() == [{"topic": f"status/{HELLO}", "data": {"text": "hello"}}]
            assert server.post('/inject/i2').status == 200
            assert client.read() == [{"topic": f"status/{HELLO}", "data": {"text": "hello"}},
                                     {"topic": f"status/{HELLO}", "data": {}}]
            client.close()

        @pytest.mark.it('does not retain initial status blank message')
        def test_does_not_retain_initial_status_blank_message(self, server):
            # The blank status of a node at its start is not retained, the other retained messages
            # are.
            client = Client(server, f'status/{BLANK}', 'notification/runtime-deploy')
            client.read()
            assert client.topics() == ['notification/runtime-deploy']
            client.close()

        @pytest.mark.it('retained messages get cleared')
        def test_retained_messages_get_cleared(self, server):
            first = Client(server, f'status/{HELLO}')
            assert first.read() == [{"topic": f"status/{HELLO}", "data": {"text": "hello"}}]
            # Now we have a retained message, clear it
            assert server.post('/inject/i2').status == 200
            assert first.read() == [{"topic": f"status/{HELLO}", "data": {"text": "hello"}},
                                    {"topic": f"status/{HELLO}", "data": {}}]
            # Now add a second client and subscribe - no message should arrive
            second = Client(server, f'status/{HELLO}')
            assert second.read() == []
            first.close()
            second.close()

        @pytest.mark.it('treats regex quantifier characters in topic literally')
        def test_treats_regex_quantifier_characters_literally(self, server):
            # As a regular expression, the topic matches the retained status of HELLO.
            client = Client(server, 'status/1{16}')
            assert client.read() == []
            client.subscribe(f'status/{HELLO}')
            assert client.read() == [{"topic": f"status/{HELLO}", "data": {"text": "hello"}}]
            client.close()

        @pytest.mark.it('rejects non-string topics')
        def test_rejects_non_string_topics(self, server):
            client = Client(server, 1, True, {}, [], None)
            assert client.read() == []
            # The connection is still open.
            client.subscribe(f'status/{HELLO}')
            assert len(client.read()) == 1
            client.close()
