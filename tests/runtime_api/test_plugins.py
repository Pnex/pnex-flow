"""Ported specs for the plugins part of the runtime API (`api/plugins.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/api/plugins_spec.js` (v5.0.10).
The upstream spec gives the plugin functions a stubbed plugin registry. A Node-RED plugin is a
Node.js module, and PNeX Flow links no plugin into the binary: the real server has an empty
plugin registry, so the list, the configs and the catalogs are empty.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('plugins')) as srv:
        yield srv


@pytest.mark.describe('runtime-api/plugins')
class TestRuntimeApiPlugins:

    @pytest.mark.describe('getPluginList')
    class TestGetPluginList:

        @pytest.mark.it('gets the plugin list')
        def test_gets_the_plugin_list(self, server):
            res = server.get('/plugins', {'Accept': 'application/json'})
            assert res.status == 200
            assert res.json() == []

    @pytest.mark.describe('getPluginConfigs')
    class TestGetPluginConfigs:

        @pytest.mark.it('gets the plugin configs')
        def test_gets_the_plugin_configs(self, server):
            res = server.get('/plugins', {'Accept': 'text/html'})
            assert res.status == 200
            assert res.headers['content-type'].startswith('text/html')
            assert res.text == ''

    @pytest.mark.describe('getPluginCatalogs')
    class TestGetPluginCatalogs:

        @pytest.mark.it('gets the plugin catalogs')
        def test_gets_the_plugin_catalogs(self, server):
            res = server.get('/plugins/messages?lng=en-US')
            assert res.status == 200
            assert res.json() == {}
