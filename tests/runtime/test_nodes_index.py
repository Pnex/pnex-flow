"""Ported specs for the runtime node registry entry points.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/nodes/index_spec.js` (v5.0.12).
In PNeX Flow the node types are Rust and register at build time (`#[flow_node]` and `inventory`,
D5), so `registerType` has no runtime caller. The tests check the same behaviour on the nodes and
the stores that exist.

The enable and disable tests use the Admin API of a `pnex-flow` process (`PUT /nodes/<module>/<set>`,
`docs/architecture/palette.md`): it is the caller of upstream `disableNode`.
"""

import base64
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from tests import *
from tests.editor_api import RedServer

_JS_REGISTRATION = ("`registerType` is the registration API of node modules written in JavaScript: PNeX Flow "
                    "node types are Rust, registered at build time (D5), and it has no Node.js module loader")
_MODULE_REMOVAL = ("removing a node module is out of scope: the modules are statically linked, so the runtime "
                   "cannot remove one (`DELETE /nodes/{module}`, docs/architecture/palette.md)")


class _BasicAuthEcho(BaseHTTPRequestHandler):
    def do_GET(self):
        user, _, password = base64.b64decode(self.headers["Authorization"].split(" ", 1)[1]).decode().partition(":")
        body = json.dumps({"user": user, "pass": password}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


@pytest.mark.describe('red/nodes/index')
class TestNodesIndex:

    @pytest.mark.asyncio
    @pytest.mark.it('nodes are initialised with credentials')
    async def test_credentials(self):
        server = ThreadingHTTPServer(("127.0.0.1", 0), _BasicAuthEcho)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            flows = [
                # PNeX Flow reads `$(foo)` from the settings of the flow, never from the process (SEC-3).
                {"id": "100", "type": "tab", "env": [{"name": "foo", "value": "bar", "type": "str"}]},
                {"id": "1", "z": "100", "type": "http request", "method": "GET", "ret": "obj",
                 "url": f"http://127.0.0.1:{server.server_port}/", "authType": "basic",
                 "credentials": {"user": "2", "password": "$(foo)"}, "wires": [["2"]]},
                {"id": "2", "z": "100", "type": "test-once"},
            ]
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "x"}], 1)
            assert msgs[0]["payload"] == {"user": "2", "pass": "bar"}
        finally:
            server.shutdown()
            server.server_close()

    @pytest.mark.asyncio
    @pytest.mark.it('flows should be initialised')
    async def test_flows_initialised(self):
        flows = [
            {"id": "100", "type": "tab", "label": "Sheet 1"},
            {"id": "1", "z": "100", "type": "function", "func": "msg.payload = 'loaded'; return msg;",
             "wires": [["2"]]},
            {"id": "2", "z": "100", "type": "test-once"},
        ]
        msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "x"}], 1)
        assert msgs[0]["payload"] == "loaded"

    @pytest.mark.describe("registerType")
    class TestRegisterType:

        @pytest.mark.describe("logs deprecated usage")
        class TestDeprecated:

            @pytest.mark.skip(reason=_JS_REGISTRATION)
            @pytest.mark.it("called without node-set name")
            def test_without_node_set(self):
                pass

        @pytest.mark.describe("extends constructor with Node constructor")
        class TestExtendsConstructor:

            @pytest.mark.skip(reason=_JS_REGISTRATION + ", so there is no JavaScript constructor to extend")
            @pytest.mark.it('extends a constructor with the Node constructor')
            def test_extends(self):
                pass

            @pytest.mark.skip(reason=_JS_REGISTRATION + ", so there is no JavaScript constructor to extend")
            @pytest.mark.it('does not override a constructor prototype')
            def test_keeps_prototype(self):
                pass

        @pytest.mark.describe("register credentials definition")
        class TestCredentialsDefinition:

            @pytest.mark.it('definition defined')
            def test_definition(self):
                # A node crate submits its definition at build time; the store has it from `init`.
                store = pnex_flow.Credentials(None)
                assert store.get_definition("mqtt-broker") == {"user": {"type": "text"},
                                                               "password": {"type": "password"}}

        @pytest.mark.describe("register settings definition")
        class TestSettingsDefinition:

            @pytest.mark.skip(reason=_JS_REGISTRATION + ", so no node module brings settings to register")
            @pytest.mark.it('registers valid settings')
            def test_valid_settings(self):
                pass

            @pytest.mark.skip(reason=_JS_REGISTRATION + ", so no node module brings settings to register")
            @pytest.mark.it('logs invalid settings')
            def test_invalid_settings(self):
                pass

    @pytest.mark.describe('allows nodes to be added/removed/enabled/disabled from the registry')
    class TestEnableDisable:

        _FLOWS = [{"id": "f1", "type": "tab"},
                  {"id": "n1", "type": "comment", "z": "f1", "x": 10, "y": 10, "wires": []}]

        @pytest.fixture
        def server(self, tmp_path):
            with RedServer(tmp_path, flows=self._FLOWS) as srv:
                yield srv

        @pytest.mark.timeout(60)
        @pytest.mark.it('allows an unused node type to be disabled')
        def test_unused(self, server):
            res = server.put('/nodes/node-red/inject', {"enabled": False})
            assert res.status == 200
            assert res.json()['types'] == ['inject']
            assert res.json()['enabled'] is False

        @pytest.mark.timeout(60)
        @pytest.mark.it('prevents disabling a node type that is in use')
        def test_in_use(self, server):
            res = server.put('/nodes/node-red/comment', {"enabled": False})
            assert res.status == 400
            assert res.json()['code'] == 'type_in_use'

        @pytest.mark.timeout(60)
        @pytest.mark.it('prevents disabling a node type that is unknown')
        def test_unknown(self, server):
            res = server.put('/nodes/node-red/doesnotexist', {"enabled": False})
            assert res.status == 400
            assert res.json()['code'] == 'not_found'

    @pytest.mark.describe('allows modules to be removed from the registry')
    class TestRemoveModule:

        @pytest.mark.skip(reason=_MODULE_REMOVAL)
        @pytest.mark.it('prevents removing a module that is in use')
        def test_in_use(self):
            pass

        @pytest.mark.skip(reason=_MODULE_REMOVAL)
        @pytest.mark.it('prevents removing a module that is unknown')
        def test_unknown(self):
            pass
