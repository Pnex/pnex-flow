"""Ported specs for the context routes of the admin API (`admin/context.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/context_spec.js` (v5.0.12).
The upstream spec checks the arguments it passes to a stubbed `context.getValue` and
`context.delete`. Here the server reads and deletes real values: a function node sets them in its
`initialize` code, in the `memory` store and in the `file` store (`localfilesystem`).
"""

import pytest

from tests.editor_api import RedServer, wait_for

pytestmark = pytest.mark.timeout(60)

INIT = """
context.set('foo', 'node-memory');
context.set('foo', 'node-file', 'file');
context.set('foo#123', 'unsafe', 'file');
flow.set('abc', 'flow-memory');
flow.set('abc', 'flow-file', 'file');
global.set('abc', 'global-memory');
global.set('abc', 'global-file', 'file');
"""

FLOWS = [
    {"id": "1234", "type": "tab", "label": "Flow 1"},
    {"id": "5678", "type": "function", "z": "1234", "func": "return msg;", "initialize": INIT,
     "outputs": 1, "x": 10, "y": 10, "wires": [[]]},
]


@pytest.fixture
def server(tmp_path):
    config = {"runtime": {"context": {"default": "memory", "stores": {
        "memory": {"provider": "memory"},
        "file": {"provider": "localfilesystem", "dir": str(tmp_path / "context-store")},
    }}}}
    with RedServer(tmp_path, flows=FLOWS, config=config) as srv:
        assert wait_for(lambda: srv.get('/context/global').json().get('memory', {}).get('abc'))
        yield srv


def _value(text):
    return {"msg": text, "format": f"string[{len(text)}]"}


@pytest.mark.describe('api/admin/context')
class TestAdminContext:

    @pytest.mark.describe('get')
    class TestGet:

        @pytest.mark.it('should call context.getValue to get global contexts')
        def test_get_global_contexts(self, server):
            res = server.get('/context/global')
            assert res.status == 200
            assert res.json() == {"memory": {"abc": _value('global-memory')},
                                  "file": {"abc": _value('global-file')}}

        @pytest.mark.it('should call context.getValue to get flow contexts')
        def test_get_flow_contexts(self, server):
            res = server.get('/context/flow/1234/')
            assert res.status == 200
            assert res.json() == {"memory": {"abc": _value('flow-memory')},
                                  "file": {"abc": _value('flow-file')}}

        @pytest.mark.it('should call context.getValue to get a node context')
        def test_get_a_node_context(self, server):
            res = server.get('/context/node/5678/foo?store=file')
            assert res.status == 200
            assert res.json() == {**_value('node-file'), "store": "file"}

        @pytest.mark.it('should call context.getValue to get a node context value - url unsafe keyname')
        def test_get_a_node_context_url_unsafe_keyname(self, server):
            res = server.get('/context/node/5678/foo%23123?store=file')
            assert res.status == 200
            assert res.json() == {**_value('unsafe'), "store": "file"}

        @pytest.mark.it('should handle error which context.getValue causes')
        def test_handle_error_of_get_value(self, server):
            # An unknown store is not found (upstream `context.getValue`).
            res = server.get('/context/global?store=nostore')
            assert res.status == 404
            assert res.json() == {"code": "not_found", "message": "Error"}

    @pytest.mark.describe('delete')
    class TestDelete:

        @pytest.mark.it('should call context.delete to delete a global context')
        def test_delete_a_global_context(self, server):
            res = server.delete('/context/global/abc?store=memory')
            assert res.status == 204
            assert server.get('/context/global').json() == {"memory": {}, "file": {"abc": _value('global-file')}}

        @pytest.mark.it('should call context.delete to delete a flow context')
        def test_delete_a_flow_context(self, server):
            res = server.delete('/context/flow/1234/abc?store=file')
            assert res.status == 204
            assert server.get('/context/flow/1234').json() == {"memory": {"abc": _value('flow-memory')}, "file": {}}

        @pytest.mark.it('should call context.delete to delete a node context')
        def test_delete_a_node_context(self, server):
            res = server.delete('/context/node/5678/foo?store=file')
            assert res.status == 204
            assert server.get('/context/node/5678?store=file').json() == {"file": {"foo#123": _value('unsafe')}}

        @pytest.mark.it('should call context.delete to delete a node context - url unsafe keyname')
        def test_delete_a_node_context_url_unsafe_keyname(self, server):
            res = server.delete('/context/node/5678/foo%23123?store=file')
            assert res.status == 204
            assert server.get('/context/node/5678?store=file').json() == {"file": {"foo": _value('node-file')}}

        @pytest.mark.it('should handle error which context.delete causes')
        def test_handle_error_of_delete(self, server):
            res = server.delete('/context/global/abc?store=nostore')
            assert res.status == 404
            assert res.json() == {"code": "not_found", "message": "Error"}
            assert server.get('/context/global?store=memory').json() == {"memory": {"abc": _value('global-memory')}}
