"""Ported specs for the nodes routes of the admin API (`admin/nodes.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/nodes_spec.js` (v5.0.10).
The upstream spec stubs `runtime.nodes`. Here the server answers from its real registry: the node
sets that PNeX Flow links into the binary, their editor HTML and help, their message catalogs and
their enabled state, kept in `<userDir>/.config.nodes.json`.
"""

import json

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

JSON = {'Accept': 'application/json'}
HTML = {'Accept': 'text/html'}

FLOWS = [
    {"id": "f1", "type": "tab", "label": "Flow 1"},
    {"id": "n1", "type": "inject", "z": "f1", "props": [{"p": "payload"}], "payload": "", "payloadType": "date",
     "repeat": "", "crontab": "", "once": False, "topic": "", "x": 10, "y": 10, "wires": [[]]},
]

NPM = ("Installing and removing palette modules needs npm and the Node.js module loader: PNeX Flow "
       "links its nodes into the binary (docs/architecture/palette.md)")

NO_FAILURE = ("The upstream stub makes the JavaScript runtime API fail (a promise that rejects, or a function that "
              "Express cannot send). The nodes of PNeX Flow are linked into the binary and held in memory: the route "
              "has no failure path")


@pytest.fixture
def server(tmp_path):
    with RedServer(tmp_path, flows=FLOWS) as srv:
        yield srv


def _set(server, set_id):
    return next(s for s in server.get('/nodes', JSON).json() if s['id'] == set_id)


@pytest.mark.describe('api/admin/nodes')
class TestAdminNodes:

    @pytest.mark.describe('get nodes')
    class TestGetNodes:

        @pytest.mark.it('returns node list')
        def test_returns_node_list(self, server):
            res = server.get('/nodes', JSON)
            assert res.status == 200
            sets = res.json()
            assert isinstance(sets, list)
            inject = next(s for s in sets if s['id'] == 'node-red/inject')
            assert inject['types'] == ['inject']
            assert inject['enabled'] is True
            assert inject['module'] == 'node-red'

        @pytest.mark.it('returns node configs')
        def test_returns_node_configs(self, server):
            res = server.get('/nodes', HTML)
            assert res.status == 200
            assert '<!-- --- [red-module:node-red/inject] --- -->' in res.text
            assert '<!-- --- [red-module:node-red/debug] --- -->' in res.text
            # The help of the node, from the `en-US` catalog.
            assert 'data-help-name="inject"' in res.text

        @pytest.mark.skip(reason=NO_FAILURE)
        @pytest.mark.it('returns error if node list fails')
        def test_list_fails(self):
            pass

        @pytest.mark.skip(reason=NO_FAILURE)
        @pytest.mark.it('returns error if node configs fails')
        def test_configs_fail(self):
            pass

        @pytest.mark.skip(reason=NO_FAILURE)
        @pytest.mark.it('returns error if node configs cannot be sent')
        def test_configs_cannot_be_sent(self):
            pass

        @pytest.mark.it('returns node module info')
        def test_returns_node_module_info(self, server):
            res = server.get('/nodes/node-red')
            assert res.status == 200
            info = res.json()
            assert info['name'] == 'node-red'
            assert any(s['id'] == 'node-red/inject' for s in info['nodes'])

        @pytest.mark.it('returns 404 for unknown module')
        def test_returns_404_for_unknown_module(self, server):
            res = server.get('/nodes/node-blue')
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

        @pytest.mark.it('returns individual node info')
        def test_returns_individual_node_info(self, server):
            res = server.get('/nodes/node-red/inject', JSON)
            assert res.status == 200
            assert res.json()['id'] == 'node-red/inject'

        @pytest.mark.it('returns individual node configs')
        def test_returns_individual_node_configs(self, server):
            res = server.get('/nodes/node-red/inject', HTML)
            assert res.status == 200
            assert res.text.startswith('<!-- --- [red-module:node-red/inject] --- -->')
            assert 'red-module:node-red/debug' not in res.text

        @pytest.mark.it('returns 404 for unknown node')
        def test_returns_404_for_unknown_node(self, server):
            res = server.get('/nodes/node-red/456', JSON)
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

    @pytest.mark.describe('install')
    class TestInstall:

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('installs the module and returns module info')
        def test_installs_the_module(self, server):
            pass

        @pytest.mark.it('returns error')
        def test_returns_error(self, server):
            res = server.post('/nodes', {"module": "foo", "version": "1.2.3",
                                         "url": "https://example/foo-1.2.3.tgz"})
            assert res.status == 400
            assert res.json()['code'] == 'not_supported'

    @pytest.mark.describe('delete')
    class TestDelete:

        @pytest.mark.skip(reason=NPM)
        @pytest.mark.it('uninstalls the module')
        def test_uninstalls_the_module(self, server):
            pass

        @pytest.mark.it('returns error')
        def test_returns_error(self, server):
            # The modules of PNeX Flow are not user modules (upstream `unrecognised-module`).
            res = server.delete('/nodes/node-red-node-cbor')
            assert res.status == 400
            assert res.json() == {"code": "unexpected_error",
                                  "message": "Unrecognised module: node-red-node-cbor"}

    @pytest.mark.describe('enable/disable node set')
    class TestNodeSetState:

        @pytest.mark.it('returns 400 for invalid request payload')
        def test_returns_400_for_invalid_request_payload(self, server):
            res = server.put('/nodes/node-red/comment', {})
            assert res.status == 400
            assert res.json() == {"code": "invalid_request", "message": "Invalid request"}

        @pytest.mark.it('sets node state and returns node info')
        def test_sets_node_state_and_returns_node_info(self, server):
            res = server.put('/nodes/node-red/comment', {"enabled": False})
            assert res.status == 200
            assert res.json()['id'] == 'node-red/comment'
            assert res.json()['enabled'] is False
            assert _set(server, 'node-red/comment')['enabled'] is False
            assert 'red-module:node-red/comment' not in server.get('/nodes', HTML).text
            saved = json.loads((server.user_dir / '.config.nodes.json').read_text())
            assert saved['node-red']['nodes']['comment']['enabled'] is False
            # The state stays after a restart.
            server.stop()
            server.start()
            assert _set(server, 'node-red/comment')['enabled'] is False
            res = server.put('/nodes/node-red/comment', {"enabled": True})
            assert res.status == 200
            assert res.json()['enabled'] is True
            # A node set that the flows use cannot be disabled.
            res = server.put('/nodes/node-red/inject', {"enabled": False})
            assert res.status == 400
            assert res.json() == {"code": "type_in_use", "message": "Type in use: inject"}

    @pytest.mark.describe('enable/disable module')
    class TestModuleState:

        @pytest.mark.it('returns 400 for invalid request payload')
        def test_returns_400_for_invalid_request_payload(self, server):
            res = server.put('/nodes/node-red', {})
            assert res.status == 400
            assert res.json() == {"code": "invalid_request", "message": "Invalid request"}

        @pytest.mark.it('sets module state and returns module info')
        def test_sets_module_state_and_returns_module_info(self, server):
            res = server.put('/nodes/node-red-node-cbor', {"enabled": False})
            assert res.status == 200
            info = res.json()
            assert info['name'] == 'node-red-node-cbor'
            assert all(not s['enabled'] for s in info['nodes'])
            res = server.put('/nodes/node-red-node-cbor', {"enabled": True})
            assert all(s['enabled'] for s in res.json()['nodes'])

    @pytest.mark.describe('get icons')
    class TestGetIcons:

        @pytest.mark.it('returns icon list')
        def test_returns_icon_list(self, server):
            res = server.get('/icons')
            assert res.status == 200
            icons = res.json()
            assert isinstance(icons['node-red'], list)
            assert 'inject.svg' in icons['node-red']

    @pytest.mark.describe('get module messages')
    class TestGetModuleMessages:

        @pytest.mark.it('returns message catalog')
        def test_returns_message_catalog(self, server):
            res = server.get('/nodes/node-red-node-serialport/serialport/messages')
            assert res.status == 200
            assert res.json()['serial']['label']['serialport'] == 'Serial Port'

        @pytest.mark.it('returns all node catalogs')
        def test_returns_all_node_catalogs(self, server):
            res = server.get('/nodes/messages')
            assert res.status == 200
            catalogs = res.json()
            assert catalogs['node-red-node-serialport/serialport']['serial']['label']['serialport'] == 'Serial Port'
            # The core nodes use the `node-red` catalog.
            assert not any(key.startswith('node-red/') for key in catalogs)
