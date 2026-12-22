"""Ported specs for the context part of the runtime API (`api/context.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/context_spec.js` (v5.0.12).
The upstream spec gives `context.getValue` and `context.delete` mock contexts. Here a function node
sets real values in its `initialize` code, in the `default` store (memory) and in the `file` store
(`localfilesystem`), and the tests read and delete them with `GET` and `DELETE /context/...`.
"""

import pytest

from tests.editor_api import RedServer, wait_for

pytestmark = pytest.mark.timeout(60)

INIT = """
global.set('abc', 111);
global.set('abc', 222, 'file');
flow.set('abc', 333);
flow.set('abc', 444, 'file');
context.set('abc', 555);
context.set('abc', 666, 'file');
"""

FLOW = '1234'
NODE = '5678'

FLOWS = [
    {"id": FLOW, "type": "tab", "label": "Flow 1"},
    {"id": NODE, "type": "function", "z": FLOW, "func": "return msg;", "initialize": INIT,
     "outputs": 1, "x": 10, "y": 10, "wires": [[]]},
]


def _start(path):
    config = {"runtime": {"context": {"default": "default", "stores": {
        "default": {"provider": "memory"},
        "file": {"provider": "localfilesystem", "dir": str(path / "context-store")},
    }}}}
    server = RedServer(path, flows=FLOWS, config=config).start()
    assert wait_for(lambda: server.get(f'/context/node/{NODE}').json().get('file', {}).get('abc'))
    return server


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    srv = _start(tmp_path_factory.mktemp('context'))
    yield srv
    srv.stop()


@pytest.fixture
def fresh(tmp_path):
    srv = _start(tmp_path)
    yield srv
    srv.stop()


def _number(n):
    return {"msg": str(n), "format": "number"}


@pytest.mark.describe('runtime-api/context')
class TestRuntimeApiContext:

    @pytest.mark.describe('getValue')
    class TestGetValue:

        @pytest.mark.it('gets global value of default store')
        def test_gets_global_value_of_default_store(self, server):
            assert server.get('/context/global/abc').json() == _number(111)

        @pytest.mark.it('gets global value of specified store')
        def test_gets_global_value_of_specified_store(self, server):
            assert server.get('/context/global/abc?store=file').json() == {**_number(222), "store": "file"}

        @pytest.mark.it('gets flow value of default store')
        def test_gets_flow_value_of_default_store(self, server):
            assert server.get(f'/context/flow/{FLOW}/abc').json() == _number(333)

        @pytest.mark.it('gets flow value of specified store')
        def test_gets_flow_value_of_specified_store(self, server):
            assert server.get(f'/context/flow/{FLOW}/abc?store=file').json() == {**_number(444), "store": "file"}

        @pytest.mark.it('gets node value of default store')
        def test_gets_node_value_of_default_store(self, server):
            assert server.get(f'/context/node/{NODE}/abc').json() == _number(555)

        @pytest.mark.it('gets node value of specified store')
        def test_gets_node_value_of_specified_store(self, server):
            assert server.get(f'/context/node/{NODE}/abc?store=file').json() == {**_number(666), "store": "file"}

        @pytest.mark.it('404s for unknown store')
        def test_404s_for_unknown_store(self, server):
            res = server.get('/context/global/abc?store=unknown')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('gets all global value properties')
        def test_gets_all_global_value_properties(self, server):
            assert server.get('/context/global').json() == {"default": {"abc": _number(111)},
                                                             "file": {"abc": _number(222)}}

        @pytest.mark.it('gets all flow value properties')
        def test_gets_all_flow_value_properties(self, server):
            assert server.get(f'/context/flow/{FLOW}').json() == {"default": {"abc": _number(333)},
                                                                   "file": {"abc": _number(444)}}

        @pytest.mark.it('gets all node value properties')
        def test_gets_all_node_value_properties(self, server):
            assert server.get(f'/context/node/{NODE}').json() == {"default": {"abc": _number(555)},
                                                                   "file": {"abc": _number(666)}}

        @pytest.mark.it("gets empty object when specified context doesn't exist")
        def test_gets_empty_object_when_specified_context_doesnt_exist(self, server):
            res = server.get('/context/node/9999/abc?store=file')
            assert res.status == 200
            assert res.json() == {}

    @pytest.mark.describe('delete')
    class TestDelete:

        @pytest.mark.it('deletes global value of default store')
        def test_deletes_global_value_of_default_store(self, fresh):
            assert fresh.delete('/context/global/abc').status == 204
            assert fresh.get('/context/global').json() == {"default": {}, "file": {"abc": _number(222)}}

        @pytest.mark.it('deletes global value of specified store')
        def test_deletes_global_value_of_specified_store(self, fresh):
            assert fresh.delete('/context/global/abc?store=file').status == 204
            assert fresh.get('/context/global').json() == {"default": {"abc": _number(111)}, "file": {}}

        @pytest.mark.it('deletes flow value of default store')
        def test_deletes_flow_value_of_default_store(self, fresh):
            assert fresh.delete(f'/context/flow/{FLOW}/abc').status == 204
            assert fresh.get(f'/context/flow/{FLOW}').json() == {"default": {}, "file": {"abc": _number(444)}}

        @pytest.mark.it('deletes flow value of specified store')
        def test_deletes_flow_value_of_specified_store(self, fresh):
            assert fresh.delete(f'/context/flow/{FLOW}/abc?store=file').status == 204
            assert fresh.get(f'/context/flow/{FLOW}').json() == {"default": {"abc": _number(333)}, "file": {}}

        @pytest.mark.it('deletes node value of default store')
        def test_deletes_node_value_of_default_store(self, fresh):
            assert fresh.delete(f'/context/node/{NODE}/abc').status == 204
            assert fresh.get(f'/context/node/{NODE}').json() == {"default": {}, "file": {"abc": _number(666)}}

        @pytest.mark.it('deletes node value of specified store')
        def test_deletes_node_value_of_specified_store(self, fresh):
            assert fresh.delete(f'/context/node/{NODE}/abc?store=file').status == 204
            assert fresh.get(f'/context/node/{NODE}').json() == {"default": {"abc": _number(555)}, "file": {}}

        @pytest.mark.it("does nothing when specified context doesn't exist")
        def test_does_nothing_when_specified_context_doesnt_exist(self, fresh):
            res = fresh.delete('/context/node/9999/abc?store=file')
            assert res.status == 204
            assert res.body == b''
            assert fresh.get(f'/context/node/{NODE}').json() == {"default": {"abc": _number(555)},
                                                                  "file": {"abc": _number(666)}}

        @pytest.mark.it('404s for unknown store')
        def test_404s_for_unknown_store(self, fresh):
            res = fresh.delete('/context/global/abc?store=unknown')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'
            assert fresh.get('/context/global').json() == {"default": {"abc": _number(111)},
                                                            "file": {"abc": _number(222)}}
