"""Ported specs for the flows part of the runtime API (`api/flows.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/flows_spec.js` (v5.0.12).
The upstream spec checks the arguments it gives to stubbed `runtime.flows` functions. Here the
real server deploys the flows of its user directory, and the tests check the effect: the saved
flows file, the revision, the credentials, and which nodes start again. A function node sets its
status when it starts, so a node that a deploy restarts publishes `status/<id>` on the websocket.
"""

import json
import time

import pytest
from websockets.sync.client import connect

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

V2 = {'Node-RED-API-Version': 'v2'}


def _function(id, text, z='f1'):
    return {"id": id, "type": "function", "z": z, "func": "return msg;", "outputs": 1,
            "initialize": f"node.status({{text: '{text}'}});", "x": 10, "y": 10, "wires": [[]]}


# 16 hex digits: the status topics give the ids in this form.
N1, N2, N3 = "1111111111111111", "2222222222222222", "3333333333333333"

FLOWS = [
    {"id": "f1", "type": "tab", "label": "Flow 1"},
    _function(N1, "n1 started"),
    _function(N2, "n2 started"),
]


@pytest.fixture
def server(tmp_path):
    with RedServer(tmp_path, flows=FLOWS) as srv:
        yield srv


def _saved(server):
    return json.loads((server.user_dir / 'flows.json').read_text())


def _rev(server):
    return server.get('/flows', V2).json()['rev']


def _started_during(server, action, wait=1.5):
    """The ids of the nodes that set their `started` status while `action` runs."""
    started = set()
    with connect(server.ws_url(), open_timeout=3) as ws:
        ws.send('{"subscribe":"status/#"}')
        # The retained statuses of the first start come first.
        deadline = time.monotonic() + 0.5
        while time.monotonic() < deadline:
            try:
                ws.recv(timeout=0.1)
            except TimeoutError:
                pass
        result = action()
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline:
            try:
                batch = json.loads(ws.recv(timeout=0.1))
            except TimeoutError:
                continue
            for message in batch:
                if str(message.get('data', {}).get('text', '')).endswith('started'):
                    started.add(message['topic'].removeprefix('status/'))
    return result, started


@pytest.mark.describe('runtime-api/flows')
class TestRuntimeApiFlows:

    @pytest.mark.describe('getFlows')
    class TestGetFlows:

        @pytest.mark.it('returns the current flow configuration')
        def test_returns_the_current_flow_configuration(self, server):
            res = server.get('/flows', V2)
            assert res.status == 200
            assert res.json()['flows'] == FLOWS

    @pytest.mark.describe('setFlows')
    class TestSetFlows:

        @pytest.mark.it('defaults to full deploy')
        def test_defaults_to_full_deploy(self, server):
            rev = _rev(server)
            flows = [*FLOWS[:2], _function(N2, "n2 changed started")]
            res, started = _started_during(server, lambda: server.post('/flows', {"flows": flows}, V2))
            assert res.status == 200
            assert res.json()['rev'] != rev
            assert _saved(server) == flows
            # A full deploy starts all the nodes again, the unchanged ones too.
            assert started == {N1, N2}

        @pytest.mark.it('includes credentials when part of the request')
        def test_includes_credentials_when_part_of_the_request(self, tmp_path):
            config = {"credentialSecret": "a-secret"}
            node = {"id": "r1", "type": "http request", "z": "f1", "url": "http://127.0.0.1:9/",
                    "x": 10, "y": 10, "wires": [[]]}
            # The encrypted credentials, as another runtime with the same key saved them.
            with RedServer(tmp_path / 'a', config=config) as other:
                creds = {**node, "credentials": {"user": "abc", "password": "123"}}
                assert other.post('/flows', {"flows": [FLOWS[0], creds]}, V2).status == 200
                encrypted = json.loads((other.user_dir / 'flows_cred.json').read_text())
            assert list(encrypted) == ['$']
            with RedServer(tmp_path / 'b', config=config) as server:
                res = server.post('/flows', {"flows": [FLOWS[0], node], "credentials": encrypted}, V2)
                assert res.status == 200
                assert server.get('/credentials/http-request/r1').json() == {"user": "abc", "has_password": True}

        @pytest.mark.it('passes through other deploy types')
        def test_passes_through_other_deploy_types(self, server):
            flows = [*FLOWS[:2], _function(N2, "n2 changed started")]
            res, started = _started_during(
                server, lambda: server.post('/flows', {"flows": flows}, {**V2, 'Node-RED-Deployment-Type': 'nodes'}))
            assert res.status == 200
            assert _saved(server) == flows
            # A `nodes` deploy starts only the changed nodes again.
            assert started == {N2}

        @pytest.mark.it('triggers a flow reload')
        def test_triggers_a_flow_reload(self, server):
            flows = [*FLOWS, _function(N3, "n3 started")]
            (server.user_dir / 'flows.json').write_text(json.dumps(flows))
            res, started = _started_during(
                server, lambda: server.post('/flows', headers={**V2, 'Node-RED-Deployment-Type': 'reload'}))
            assert res.status == 200
            assert isinstance(res.json()['rev'], str)
            assert server.get('/flows', V2).json()['flows'] == flows
            assert N3 in started

        @pytest.mark.it('allows update when revision matches')
        def test_allows_update_when_revision_matches(self, server):
            flows = [*FLOWS[:2], _function(N2, "n2 changed started")]
            res = server.post('/flows', {"flows": flows, "rev": _rev(server)},
                              {**V2, 'Node-RED-Deployment-Type': 'nodes'})
            assert res.status == 200
            assert _saved(server) == flows

        @pytest.mark.it('rejects update when revision does not match')
        def test_rejects_update_when_revision_does_not_match(self, server):
            res = server.post('/flows', {"flows": FLOWS[:1], "rev": "notTheCurrentRev"},
                              {**V2, 'Node-RED-Deployment-Type': 'nodes'})
            assert res.status == 409
            assert res.json()['code'] == 'version_mismatch'
            assert _saved(server) == FLOWS

        @pytest.mark.it('rejects when reload fails')
        def test_rejects_when_reload_fails(self, server):
            (server.user_dir / 'flows.json').write_text('[ not json')
            res = server.post('/flows', headers={**V2, 'Node-RED-Deployment-Type': 'reload'})
            assert res.status == 400
            assert res.json()['code'] == 'unexpected_error'

        @pytest.mark.it('rejects when update fails')
        def test_rejects_when_update_fails(self, server):
            res = server.post('/flows', {"flows": "error"}, {**V2, 'Node-RED-Deployment-Type': 'full'})
            assert res.status == 400
            assert res.json()['code'] == 'unexpected_error'
            assert _saved(server) == FLOWS

    @pytest.mark.describe('addFlow')
    class TestAddFlow:

        @pytest.mark.it('adds a flow')
        def test_adds_a_flow(self, server):
            res = server.post('/flow', {"label": "new", "nodes": []})
            assert res.status == 200
            new_id = res.json()['id']
            assert {"type": "tab", "label": "new", "id": new_id} in _saved(server)

        @pytest.mark.it('rejects when add fails')
        def test_rejects_when_add_fails(self, server):
            res = server.post('/flow', {"label": "error"})
            assert res.status == 400
            assert res.json()['code'] == 'unexpected_error'
            assert _saved(server) == FLOWS

    @pytest.mark.describe('getFlow')
    class TestGetFlow:

        @pytest.mark.it('gets a flow')
        def test_gets_a_flow(self, server):
            res = server.get('/flow/f1')
            assert res.status == 200
            assert res.json()['id'] == 'f1'
            assert [n['id'] for n in res.json()['nodes']] == [N1, N2]

        @pytest.mark.it('rejects when flow not found')
        def test_rejects_when_flow_not_found(self, server):
            res = server.get('/flow/unknown')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

    @pytest.mark.describe('updateFlow')
    class TestUpdateFlow:

        @pytest.mark.it('updates a flow')
        def test_updates_a_flow(self, server):
            res = server.put('/flow/f1', {"id": "f1", "label": "changed", "nodes": [FLOWS[1]]})
            assert res.status == 200
            assert res.json() == {"id": "f1"}
            saved = _saved(server)
            assert next(n for n in saved if n['id'] == 'f1')['label'] == 'changed'
            assert [n['id'] for n in saved if n.get('z') == 'f1'] == [N1]

        @pytest.mark.it('rejects when flow not found')
        def test_rejects_when_flow_not_found(self, server):
            res = server.put('/flow/unknown', {"id": "unknown", "nodes": []})
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('rejects when update fails')
        def test_rejects_when_update_fails(self, server):
            res = server.put('/flow/f1', {"id": "f1", "nodes": [5]})
            assert res.status == 400
            assert res.json()['code'] == 'unexpected_error'
            assert _saved(server) == FLOWS

    @pytest.mark.describe('deleteFlow')
    class TestDeleteFlow:

        @pytest.mark.it('deletes a flow')
        def test_deletes_a_flow(self, server):
            assert server.delete('/flow/f1').status == 204
            assert _saved(server) == []

        @pytest.mark.it('rejects when flow not found')
        def test_rejects_when_flow_not_found(self, server):
            res = server.delete('/flow/unknown')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('rejects when delete fails')
        def test_rejects_when_delete_fails(self, server):
            res = server.delete('/flow/global')
            assert res.status == 400
            assert res.json()['code'] == 'unexpected_error'
            assert _saved(server) == FLOWS

    @pytest.mark.describe('getNodeCredentials')
    class TestGetNodeCredentials:

        @pytest.fixture
        def creds_server(self, tmp_path):
            with RedServer(tmp_path) as srv:
                creds = {"credentials": {"user": "abc", "password": "123"}}
                flows = [{**FLOWS[0], **creds}, {"id": "g1", "type": "group", "z": "f1", "nodes": [], **creds},
                         {"id": "sf1", "type": "subflow", "name": "sf", "in": [], "out": [], **creds},
                         {"id": "sfi1", "type": "subflow:sf1", "z": "f1", "x": 10, "y": 10, "wires": [], **creds},
                         {"id": "known3", "type": "unknown-type", "z": "f1", "x": 10, "y": 10, "wires": [[]], **creds},
                         {"id": "known", "type": "http request", "z": "f1", "url": "http://127.0.0.1:9/",
                          "x": 10, "y": 10, "wires": [[]], "credentials": {"user": "abc", "password": "123"}},
                         {"id": "known2", "type": "http request", "z": "f1", "url": "http://127.0.0.1:9/",
                          "x": 10, "y": 10, "wires": [[]], "credentials": {"user": "abc", "password": ""}}]
                assert srv.post('/flows', {"flows": flows}, V2).status == 200
                yield srv

        @pytest.mark.it('returns an empty object for an unknown node')
        def test_returns_an_empty_object_for_an_unknown_node(self, creds_server):
            assert creds_server.get('/credentials/http-request/unknown').json() == {}

        @pytest.mark.it('gets the filtered credentials for a known node with password')
        def test_gets_the_filtered_credentials_for_a_known_node_with_password(self, creds_server):
            res = creds_server.get('/credentials/http-request/known')
            assert res.json() == {"user": "abc", "has_password": True}

        @pytest.mark.it('gets the filtered credentials for a known node without password')
        def test_gets_the_filtered_credentials_for_a_known_node_without_password(self, creds_server):
            res = creds_server.get('/credentials/http-request/known2')
            assert res.json() == {"user": "abc", "has_password": False}

        @pytest.mark.it('gets the empty credentials for a known node without a registered definition')
        def test_gets_the_empty_credentials_for_a_known_node_without_a_registered_definition(self, creds_server):
            assert creds_server.get('/credentials/unknown-type/known3').json() == {}

        @pytest.mark.it('returns an empty object for a node that is not deployed')
        def test_returns_an_empty_object_for_a_node_that_is_not_deployed(self, creds_server):
            assert creds_server.get('/credentials/http-request/not-deployed').json() == {}

        @pytest.mark.it('returns an empty object if the requested type does not match the deployed node')
        def test_returns_an_empty_object_for_another_type(self, creds_server):
            assert creds_server.get('/credentials/unknown-type/known2').json() == {}
            assert creds_server.get('/credentials/mqtt-broker/known').json() == {}

        @pytest.mark.it('handles node types containing whitespace')
        def test_handles_node_types_containing_whitespace(self, creds_server):
            assert creds_server.get('/credentials/http-request/known').json() == {"user": "abc", "has_password": True}

        @pytest.mark.it('masks tab/group/subflow credentials')
        def test_masks_container_credentials(self, creds_server):
            for path in ('tab/f1', 'group/g1', 'subflow/sf1', 'subflow/sfi1'):
                assert creds_server.get(f'/credentials/{path}').json() == {"has_user": True, "has_password": True}

        @pytest.mark.it('does not reveal tab/group/subflow credentials when a different type is requested')
        def test_does_not_reveal_container_credentials(self, creds_server):
            for node in ('f1', 'g1', 'sf1', 'sfi1'):
                assert creds_server.get(f'/credentials/http-request/{node}').json() == {}
            assert creds_server.get('/credentials/subflow:sf1/sfi1').json() == {}

    @pytest.mark.describe('flow run state')
    class TestFlowRunState:

        @pytest.fixture
        def state_server(self, tmp_path):
            with RedServer(tmp_path, settings={"runtimeState": {"enabled": True, "ui": True}}, flows=FLOWS) as srv:
                yield srv

        @pytest.fixture
        def disabled_server(self, tmp_path):
            with RedServer(tmp_path, settings={"runtimeState": {"enabled": False, "ui": True}},
                           flows=FLOWS) as srv:
                yield srv

        @pytest.mark.it('gets flows run state')
        def test_gets_flows_run_state(self, state_server):
            assert state_server.get('/flows/state').json() == {"state": "start"}

        @pytest.mark.it('permits getting flows run state when setting disabled')
        def test_permits_getting_flows_run_state_when_setting_disabled(self, disabled_server):
            assert disabled_server.get('/flows/state').json() == {"state": "start"}

        @pytest.mark.it('start flows')
        def test_start_flows(self, state_server):
            assert state_server.post('/flows/state', {"state": "stop"}).json() == {"state": "stop"}
            res, started = _started_during(state_server,
                                           lambda: state_server.post('/flows/state', {"state": "start"}))
            assert res.json() == {"state": "start"}
            assert started == {N1, N2}
            assert state_server.get('/flows/state').json() == {"state": "start"}

        @pytest.mark.it('stop flows')
        def test_stop_flows(self, state_server):
            res = state_server.post('/flows/state', {"state": "stop"})
            assert res.status == 200
            assert res.json() == {"state": "stop"}
            assert state_server.get('/flows/state').json() == {"state": "stop"}

        @pytest.mark.it('rejects starting flows when setting disabled')
        def test_rejects_starting_flows_when_setting_disabled(self, disabled_server):
            # Upstream `admin/index.js` adds `POST /flows/state` only with `runtimeState.enabled`.
            res = disabled_server.post('/flows/state', {"state": "start"})
            assert res.status == 405
            assert disabled_server.get('/flows/state').json() == {"state": "start"}

        @pytest.mark.it('rejects stopping flows when setting disabled')
        def test_rejects_stopping_flows_when_setting_disabled(self, disabled_server):
            res = disabled_server.post('/flows/state', {"state": "stop"})
            assert res.status == 405
            assert disabled_server.get('/flows/state').json() == {"state": "start"}

        @pytest.mark.it('rejects setting invalid flows run state')
        def test_rejects_setting_invalid_flows_run_state(self, state_server):
            res = state_server.post('/flows/state', {"state": "bad-state"})
            assert res.status == 400
            assert res.json()['code'] == 'invalid_run_state'
            assert state_server.get('/flows/state').json() == {"state": "start"}
