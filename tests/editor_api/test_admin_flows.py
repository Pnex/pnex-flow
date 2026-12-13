"""Ported specs for the flows routes of the admin API (`admin/flows.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/flows_spec.js` (v5.0.10).
The upstream spec stubs `runtime.flows`. Here the real server deploys the flows of its user
directory. The run state of the runtime API is `{state: "start" | "stop"}`
(`runtime/lib/api/flows.js` `getState`); the stub of the spec returns other values.
"""

import json

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

FLOWS = [
    {"id": "f1", "type": "tab", "label": "Flow 1"},
    {"id": "n1", "type": "comment", "z": "f1", "wires": []},
    {"id": "n2", "type": "comment", "z": "f1", "wires": []},
]


@pytest.fixture
def server(tmp_path):
    with RedServer(tmp_path, settings={"runtimeState": {"enabled": True}}, flows=FLOWS) as srv:
        yield srv


def _saved(server):
    return json.loads((server.user_dir / 'flows.json').read_text())


@pytest.mark.describe('api/admin/flows')
class TestAdminFlows:

    @pytest.mark.it('returns flow - v1')
    def test_returns_flow_v1(self, server):
        res = server.get('/flows', {'Accept': 'application/json'})
        assert res.status == 200
        assert len(res.json()) == 3

    @pytest.mark.it('returns flow - v2')
    def test_returns_flow_v2(self, server):
        res = server.get('/flows', {'Accept': 'application/json', 'Node-RED-API-Version': 'v2'})
        assert res.status == 200
        body = res.json()
        assert isinstance(body['rev'], str) and body['rev']
        assert len(body['flows']) == 3

    @pytest.mark.it('returns flow - bad version')
    def test_returns_flow_bad_version(self, server):
        res = server.get('/flows', {'Accept': 'application/json', 'Node-RED-API-Version': 'xxx'})
        assert res.status == 400
        assert res.json()['code'] == 'invalid_api_version'

    @pytest.mark.it('sets flows - default - v1')
    def test_sets_flows_default_v1(self, server):
        flows = [*FLOWS, {"id": "n3", "type": "comment", "z": "f1", "wires": []}]
        res = server.post('/flows', flows, {'Accept': 'application/json'})
        assert res.status == 204
        assert _saved(server) == flows
        assert len(server.get('/flows').json()) == 4

    @pytest.mark.it('sets flows - non-default - v1')
    def test_sets_flows_non_default_v1(self, server):
        flows = [*FLOWS[:2]]
        res = server.post('/flows', flows, {'Accept': 'application/json', 'Node-RED-Deployment-Type': 'nodes'})
        assert res.status == 204
        assert _saved(server) == flows

    @pytest.mark.it('set flows - rejects mismatched revision - v2')
    def test_set_flows_rejects_mismatched_revision_v2(self, server):
        res = server.post('/flows', {"rev": 456, "flows": [4, 5, 6]},
                          {'Accept': 'application/json', 'Node-RED-API-Version': 'v2'})
        assert res.status == 409
        assert res.json()['code'] == 'version_mismatch'
        assert _saved(server) == FLOWS
        # The current revision is accepted.
        rev = server.get('/flows', {'Node-RED-API-Version': 'v2'}).json()['rev']
        res = server.post('/flows', {"rev": rev, "flows": FLOWS[:2]}, {'Node-RED-API-Version': 'v2'})
        assert res.status == 200
        assert res.json()['rev'] != rev

    @pytest.mark.it('sets flow - bad version')
    def test_sets_flow_bad_version(self, server):
        res = server.post('/flows', [], {'Accept': 'application/json', 'Node-RED-API-Version': 'xxx'})
        assert res.status == 400
        assert res.json()['code'] == 'invalid_api_version'

    @pytest.mark.it('reloads flows')
    def test_reloads_flows(self, server):
        on_disk = [*FLOWS, {"id": "n9", "type": "comment", "z": "f1", "wires": []}]
        (server.user_dir / 'flows.json').write_text(json.dumps(on_disk))
        res = server.post('/flows', None, {'Accept': 'application/json', 'Node-RED-Deployment-Type': 'reload'})
        assert res.status == 204
        assert [n['id'] for n in server.get('/flows').json()] == ['f1', 'n1', 'n2', 'n9']

    @pytest.mark.it('returns flows run state')
    def test_returns_flows_run_state(self, server):
        res = server.get('/flows/state', {'Accept': 'application/json', 'Node-RED-Deployment-Type': 'reload'})
        assert res.status == 200
        assert res.json() == {"state": "start"}

    @pytest.mark.it('sets flows run state - stopped')
    def test_sets_flows_run_state_stopped(self, server):
        res = server.post('/flows/state', {"state": "stop"}, {'Accept': 'application/json'})
        assert res.status == 200
        assert res.json() == {"state": "stop"}
        assert server.get('/flows/state').json() == {"state": "stop"}
        res = server.post('/flows/state', {"state": "start"})
        assert res.json() == {"state": "start"}

    @pytest.mark.it('sets flows run state - bad value')
    def test_sets_flows_run_state_bad_value(self, server):
        res = server.post('/flows/state', {"state": "bad-state"}, {'Accept': 'application/json'})
        assert res.status == 400
        assert res.json() == {"code": "invalid_run_state", "message": "Cannot set runtime state. Invalid state"}
