"""Ported specs for the single flow routes of the admin API (`admin/flow.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/flow_spec.js` (v5.0.10).
The upstream spec stubs `runtime.flows` and makes its errors up. Here the real server changes the
flows of its user directory, and the errors are the ones of upstream `flows.addFlow`,
`flows.updateFlow` and `flows.removeFlow`.
"""

import json

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

FLOWS = [
    {"id": "123", "type": "tab", "label": "Flow 1", "info": "about"},
    {"id": "n1", "type": "comment", "z": "123", "name": "c1", "x": 10, "y": 10, "wires": []},
    {"id": "g1", "type": "group", "z": "123", "nodes": []},
]


@pytest.fixture
def server(tmp_path):
    with RedServer(tmp_path, flows=FLOWS) as srv:
        yield srv


def _saved(server):
    return json.loads((server.user_dir / 'flows.json').read_text())


@pytest.mark.describe('api/admin/flow')
class TestAdminFlow:

    @pytest.mark.describe('get')
    class TestGet:

        @pytest.mark.it('gets a known flow')
        def test_gets_a_known_flow(self, server):
            res = server.get('/flow/123', {'Accept': 'application/json'})
            assert res.status == 200
            body = res.json()
            assert body['id'] == '123'
            assert body['label'] == 'Flow 1'
            assert body['info'] == 'about'
            assert sorted(n['id'] for n in body['nodes']) == ['g1', 'n1']

        @pytest.mark.it('404s an unknown flow')
        def test_404s_an_unknown_flow(self, server):
            res = server.get('/flow/456', {'Accept': 'application/json'})
            assert res.status == 404

    @pytest.mark.describe('add')
    class TestAdd:

        @pytest.mark.it('adds a new flow')
        def test_adds_a_new_flow(self, server):
            res = server.post('/flow', {"id": "123", "label": "new", "nodes": [
                {"id": "n2", "type": "comment", "wires": []}]}, {'Accept': 'application/json'})
            assert res.status == 200
            new_id = res.json()['id']
            # Upstream `addFlow` gives the flow a new id.
            assert new_id and new_id != '123'
            saved = _saved(server)
            assert {"type": "tab", "label": "new", "id": new_id} in saved
            assert next(n for n in saved if n['id'] == 'n2')['z'] == new_id

        @pytest.mark.it('400 an invalid flow')
        def test_400_an_invalid_flow(self, server):
            res = server.post('/flow', {"id": "error"}, {'Accept': 'application/json'})
            assert res.status == 400
            assert res.json() == {"code": "unexpected_error", "message": "missing nodes property"}

    @pytest.mark.describe('update')
    class TestUpdate:

        @pytest.mark.it('updates an existing flow')
        def test_updates_an_existing_flow(self, server):
            res = server.put('/flow/123', {"id": "123", "label": "changed", "nodes": [
                {"id": "n3", "type": "comment", "wires": []}]}, {'Accept': 'application/json'})
            assert res.status == 200
            assert res.json() == {"id": "123"}
            saved = _saved(server)
            assert next(n for n in saved if n['id'] == '123')['label'] == 'changed'
            assert [n['id'] for n in saved if n.get('z') == '123'] == ['n3']

        @pytest.mark.it('400 an invalid flow')
        def test_400_an_invalid_flow(self, server):
            res = server.put('/flow/123', {"id": "123", "nodes": [5]}, {'Accept': 'application/json'})
            assert res.status == 400
            assert res.json()['code'] == 'unexpected_error'
            assert _saved(server) == FLOWS
            # An unknown flow is not found.
            assert server.put('/flow/456', {"id": "456", "nodes": []}).status == 404

    @pytest.mark.describe('delete')
    class TestDelete:

        @pytest.mark.it('deletes an existing flow')
        def test_deletes_an_existing_flow(self, server):
            res = server.delete('/flow/123', {'Accept': 'application/json'})
            assert res.status == 204
            assert _saved(server) == []

        @pytest.mark.it('400 an invalid flow')
        def test_400_an_invalid_flow(self, server):
            res = server.delete('/flow/global', {'Accept': 'application/json'})
            assert res.status == 400
            assert res.json() == {"code": "unexpected_error", "message": "not allowed to remove global"}
            assert server.delete('/flow/456').status == 404
