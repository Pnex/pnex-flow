"""Ported specs for the nodes part of the runtime API (`api/nodes.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/nodes_spec.js` (v5.0.12).
The upstream spec gives `getNodeInfo`, `getNodeList`, `getNodeConfig(s)` and `getModuleInfo` a
stubbed registry. Here the server answers from its real registry: the node sets that PNeX Flow
links into the binary. The language of a node config is the `Accept-Language` of the request.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

JSON = {'Accept': 'application/json'}
HTML = {'Accept': 'text/html'}


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('nodes')) as srv:
        yield srv


@pytest.mark.describe('runtime-api/nodes')
class TestRuntimeApiNodes:

    @pytest.mark.describe('getNodeInfo')
    class TestGetNodeInfo:

        @pytest.mark.it('returns node info')
        def test_returns_node_info(self, server):
            res = server.get('/nodes/node-red/inject', JSON)
            assert res.status == 200
            info = res.json()
            assert info['id'] == 'node-red/inject'
            assert info['types'] == ['inject']

        @pytest.mark.it('returns 404 if node not known')
        def test_returns_404_if_node_not_known(self, server):
            res = server.get('/nodes/node-red/not-a-set', JSON)
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

    @pytest.mark.describe('getNodeList')
    class TestGetNodeList:

        @pytest.mark.it('returns node list')
        def test_returns_node_list(self, server):
            res = server.get('/nodes', JSON)
            assert res.status == 200
            ids = [s['id'] for s in res.json()]
            assert 'node-red/inject' in ids and 'node-red/debug' in ids
            assert len(ids) == len(set(ids))

    @pytest.mark.describe('getNodeConfig')
    class TestGetNodeConfig:

        @pytest.mark.it('returns node config')
        def test_returns_node_config(self, server):
            res = server.get('/nodes/node-red/inject', {**HTML, 'Accept-Language': 'ja'})
            assert res.status == 200
            assert res.text.startswith('<!-- --- [red-module:node-red/inject] --- -->')
            # The help in the language of the request.
            help_ja = (server.cwd / 'target/ui_static/locales/ja/common/20-inject.html').read_text()
            assert help_ja.strip()[:80] in res.text

        @pytest.mark.it('returns 404 if node not known')
        def test_returns_404_if_node_not_known(self, server):
            res = server.get('/nodes/node-red/not-a-set', HTML)
            assert res.status == 404
            assert res.json()['code'] == 'not_found'

    @pytest.mark.describe('getNodeConfigs')
    class TestGetNodeConfigs:

        @pytest.mark.it('returns all node configs')
        def test_returns_all_node_configs(self, server):
            res = server.get('/nodes', {**HTML, 'Accept-Language': 'ja'})
            assert res.status == 200
            for set_id in ('node-red/inject', 'node-red/debug', 'node-red/function'):
                assert f'<!-- --- [red-module:{set_id}] --- -->' in res.text
            help_ja = (server.cwd / 'target/ui_static/locales/ja/common/21-debug.html').read_text()
            assert help_ja.strip()[:80] in res.text

    @pytest.mark.describe('getModuleInfo')
    class TestGetModuleInfo:

        @pytest.mark.it('returns node info')
        def test_returns_node_info(self, server):
            res = server.get('/nodes/node-red', JSON)
            assert res.status == 200
            assert res.json()['name'] == 'node-red'

        @pytest.mark.it('returns 404 if node not known')
        def test_returns_404_if_node_not_known(self, server):
            res = server.get('/nodes/not-a-module', JSON)
            assert res.status == 404
            assert res.json()['code'] == 'not_found'
