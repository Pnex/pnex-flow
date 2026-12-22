"""Ported specs for the routes of the admin API (`admin/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/index_spec.js` (v5.0.12).
The upstream spec stubs each handler and counts the permission checks. Without `adminAuth` no
permission is checked, so here each test checks that the route reaches its real handler: the
answer is the one of that handler, never the 404 or 405 of an unknown route.
"""

import pytest

from tests.editor_api import RedServer, wait_for

pytestmark = pytest.mark.timeout(60)

FLOWS = [
    {"id": "1234", "type": "tab", "label": "Flow 1"},
    {"id": "5678", "type": "function", "z": "1234", "func": "return msg;", "outputs": 1,
     "initialize": "context.set('foo', 1); flow.set('key', 2); global.set('key', 3);",
     "x": 10, "y": 10, "wires": [[]]},
]

JSON = {'Accept': 'application/json'}
MULTIPART = {'Content-Type': 'multipart/form-data; boundary=x'}
TARBALL = (b'--x\r\nContent-Disposition: form-data; name="tarball"; filename="test.tgz"\r\n'
           b'Content-Type: application/gzip\r\n\r\ntest\r\n--x--\r\n')


@pytest.fixture
def server(tmp_path):
    with RedServer(tmp_path, flows=FLOWS) as srv:
        assert wait_for(lambda: srv.get('/context/global').json().get('memory'))
        yield srv


@pytest.mark.describe('api/admin/index')
class TestAdminIndex:

    @pytest.mark.describe('Ensure all API routes are correctly mounted, with the expected permissions checks')
    class TestRoutes:

        @pytest.mark.it('GET /flows')
        def test_get_flows(self, server):
            res = server.get('/flows')
            assert res.status == 200
            assert [n['id'] for n in res.json()] == ['1234', '5678']

        @pytest.mark.it('POST /flows')
        def test_post_flows(self, server):
            assert server.post('/flows', FLOWS).status == 204

        @pytest.mark.it('GET /flow/1234')
        def test_get_flow(self, server):
            res = server.get('/flow/1234')
            assert res.status == 200
            assert res.json()['id'] == '1234'

        @pytest.mark.it('POST /flow')
        def test_post_flow(self, server):
            res = server.post('/flow', {"label": "new", "nodes": []})
            assert res.status == 200
            assert res.json()['id']

        @pytest.mark.it('DELETE /flow/1234')
        def test_delete_flow(self, server):
            assert server.delete('/flow/1234').status == 204
            assert server.get('/flow/1234').status == 404

        @pytest.mark.it('PUT /flow/1234')
        def test_put_flow(self, server):
            res = server.put('/flow/1234', {"label": "renamed", "nodes": []})
            assert res.status == 200
            assert res.json() == {"id": "1234"}

        @pytest.mark.it('GET /nodes')
        def test_get_nodes(self, server):
            res = server.get('/nodes', JSON)
            assert res.status == 200
            assert any(s['id'] == 'node-red/inject' for s in res.json())

        @pytest.mark.it('POST /nodes')
        def test_post_nodes(self, server):
            # The install handler answers: PNeX Flow has no module installer.
            res = server.post('/nodes', {"module": "node-red-contrib-x"})
            assert res.status == 400
            assert res.json()['code'] == 'not_supported'

        @pytest.mark.it('POST /nodes rejects multipart request without api version header')
        def test_post_nodes_multipart_without_api_version(self, server):
            res = server.post('/nodes', TARBALL, MULTIPART)
            assert res.status == 400
            assert res.json()['code'] == 'invalid_request'

        @pytest.mark.it('POST /nodes accepts multipart request with api version header')
        def test_post_nodes_multipart_with_api_version(self, server):
            # The install handler answers: PNeX Flow has no module installer.
            res = server.post('/nodes', TARBALL, {**MULTIPART, 'Node-RED-API-Version': 'v2'})
            assert res.status == 400
            assert res.json()['code'] == 'not_supported'

        @pytest.mark.it('GET /nodes/module')
        def test_get_nodes_module(self, server):
            res = server.get('/nodes/node-red', JSON)
            assert res.status == 200
            assert res.json()['name'] == 'node-red'

        @pytest.mark.it('GET /nodes/@scope/module')
        def test_get_nodes_scoped_module(self, server):
            res = server.get('/nodes/@scope/module', JSON)
            assert res.status == 404
            assert res.json() == {"code": "not_found", "message": "Module not found"}

        @pytest.mark.it('PUT /nodes/module')
        def test_put_nodes_module(self, server):
            res = server.put('/nodes/node-red', {"enabled": True})
            assert res.status == 200
            assert res.json()['name'] == 'node-red'

        @pytest.mark.it('PUT /nodes/@scope/module')
        def test_put_nodes_scoped_module(self, server):
            res = server.put('/nodes/@scope/module', {"enabled": True})
            assert res.status == 400
            assert res.json() == {"code": "not_found", "message": "Module not found"}

        @pytest.mark.it('DELETE /nodes/module')
        def test_delete_nodes_module(self, server):
            res = server.delete('/nodes/node-red')
            assert res.status == 400
            assert res.json() == {"code": "unexpected_error", "message": "Unrecognised module: node-red"}

        @pytest.mark.it('DELETE /nodes/@scope/module')
        def test_delete_nodes_scoped_module(self, server):
            res = server.delete('/nodes/@scope/module')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('GET /nodes/module/set')
        def test_get_nodes_module_set(self, server):
            res = server.get('/nodes/node-red/inject', JSON)
            assert res.status == 200
            assert res.json()['id'] == 'node-red/inject'

        @pytest.mark.it('GET /nodes/@scope/module/set')
        def test_get_nodes_scoped_module_set(self, server):
            res = server.get('/nodes/@scope/module/set', JSON)
            assert res.status == 404
            assert res.json() == {"code": "not_found", "message": "Node not found"}

        @pytest.mark.it('PUT /nodes/module/set')
        def test_put_nodes_module_set(self, server):
            res = server.put('/nodes/node-red/inject', {"enabled": True})
            assert res.status == 200
            assert res.json()['id'] == 'node-red/inject'

        @pytest.mark.it('PUT /nodes/@scope/module/set')
        def test_put_nodes_scoped_module_set(self, server):
            res = server.put('/nodes/@scope/module/set', {"enabled": True})
            assert res.status == 400
            assert res.json() == {"code": "not_found", "message": "Node not found"}

        @pytest.mark.it('GET /nodes/messages')
        def test_get_nodes_messages(self, server):
            res = server.get('/nodes/messages')
            assert res.status == 200
            assert isinstance(res.json(), dict)

        @pytest.mark.it('GET /nodes/module/set/messages')
        def test_get_nodes_module_set_messages(self, server):
            res = server.get('/nodes/node-red/inject/messages')
            assert res.status == 200
            assert isinstance(res.json(), dict)

        @pytest.mark.it('GET /nodes/@scope/module/set/messages')
        def test_get_nodes_scoped_module_set_messages(self, server):
            res = server.get('/nodes/@scope/module/set/messages')
            assert res.status == 200
            assert res.json() == {}

        @pytest.mark.it('GET /context/global')
        def test_get_context_global(self, server):
            res = server.get('/context/global')
            assert res.status == 200
            assert 'memory' in res.json()

        @pytest.mark.it('GET /context/global/key?store=memory')
        def test_get_context_global_key(self, server):
            res = server.get('/context/global/key?store=memory')
            assert res.status == 200
            assert res.json() == {"msg": "3", "format": "number"}

        @pytest.mark.it('GET /context/flow/1234')
        def test_get_context_flow(self, server):
            res = server.get('/context/flow/1234')
            assert res.status == 200
            assert res.json() == {"memory": {"key": {"msg": "2", "format": "number"}}}

        @pytest.mark.it('GET /context/flow/1234/key?store=memory')
        def test_get_context_flow_key(self, server):
            res = server.get('/context/flow/1234/key?store=memory')
            assert res.status == 200
            assert res.json() == {"msg": "2", "format": "number"}

        @pytest.mark.it('GET /context/node/5678')
        def test_get_context_node(self, server):
            res = server.get('/context/node/5678')
            assert res.status == 200
            assert res.json() == {"memory": {"foo": {"msg": "1", "format": "number"}}}

        @pytest.mark.it('GET /context/node/5678/foo?store=memory')
        def test_get_context_node_key(self, server):
            res = server.get('/context/node/5678/foo?store=memory')
            assert res.status == 200
            assert res.json() == {"msg": "1", "format": "number"}

        @pytest.mark.it('DELETE /context/global/key?store=memory')
        def test_delete_context_global_key(self, server):
            assert server.delete('/context/global/key?store=memory').status == 204
            assert server.get('/context/global').json() == {"memory": {}}

        @pytest.mark.it('DELETE /context/flow/1234/key?store=memory')
        def test_delete_context_flow_key(self, server):
            assert server.delete('/context/flow/1234/key?store=memory').status == 204
            assert server.get('/context/flow/1234').json() == {"memory": {}}

        @pytest.mark.it('DELETE /context/node/5678/foo?store=memory')
        def test_delete_context_node_key(self, server):
            assert server.delete('/context/node/5678/foo?store=memory').status == 204
            assert server.get('/context/node/5678').json() == {"memory": {}}
