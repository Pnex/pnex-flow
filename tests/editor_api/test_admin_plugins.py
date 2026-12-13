"""Ported specs for the plugins routes of the admin API (`admin/plugins.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/editor-api/lib/admin/plugins_spec.js` (v5.0.10).
The upstream spec stubs a plugin list. Node-RED plugins are Node.js modules that the runtime
loads with `require`: PNeX Flow has none (`docs/architecture/palette.md`). So the real list, the
configs and the catalogs are empty.
"""

import pytest

from tests.editor_api import RedServer

pytestmark = pytest.mark.timeout(60)

PLUGINS = ("The upstream stub makes the list of JavaScript plugins fail: PNeX Flow has no Node.js module loader, so it "
           "has no plugins and the route has no failure path")


@pytest.fixture(scope='module')
def server(tmp_path_factory):
    with RedServer(tmp_path_factory.mktemp('plugins')) as srv:
        yield srv


@pytest.mark.describe('api/editor/plugins')
class TestPlugins:

    @pytest.mark.it('returns the list of plugins')
    def test_returns_the_list_of_plugins(self, server):
        res = server.get('/plugins', {'Accept': 'application/json'})
        assert res.status == 200
        assert res.json() == []

    @pytest.mark.it('returns the plugin configs')
    def test_returns_the_plugin_configs(self, server):
        res = server.get('/plugins', {'Accept': 'text/html'})
        assert res.status == 200
        assert res.headers['content-type'].startswith('text/html')
        assert res.text == ''

    @pytest.mark.it('returns the plugin catalogs')
    def test_returns_the_plugin_catalogs(self, server):
        res = server.get('/plugins/messages', {'Accept': 'application/json'})
        assert res.status == 200
        assert res.json() == {}

    @pytest.mark.describe('error handling')
    class TestErrorHandling:

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('returns error if plugin list fails')
        def test_list_fails(self):
            pass

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('returns error if plugin configs cannot be sent')
        def test_configs_cannot_be_sent(self):
            pass
