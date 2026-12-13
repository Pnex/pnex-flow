"""Spec of the plugin registry (`@node-red/registry/lib/plugins.js`), skipped.

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/plugins_spec.js` (v5.0.10).
Each test registers a plugin definition of a JavaScript plugin module.
"""

import pytest

from tests.registry import PLUGINS


@pytest.mark.describe('red/nodes/registry/plugins')
class TestPlugins:

    @pytest.mark.describe('registerPlugin')
    class TestRegisterplugin:

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('registers a plugin')
        def test_0001(self):
            pass

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('calls a plugins onadd function')
        def test_0002(self):
            pass

    @pytest.mark.describe('getPlugin')
    class TestGetplugin:

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('returns a registered plugin')
        def test_0003(self):
            pass

    @pytest.mark.describe('getPluginsByType')
    class TestGetpluginsbytype:

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('returns a plugins of a given type')
        def test_0004(self):
            pass

    @pytest.mark.describe('getPluginConfigs')
    class TestGetpluginconfigs:

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('gets all plugin configs')
        def test_0005(self):
            pass

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('does not return Object.prototype properties for lang')
        def test_prototype_lang(self):
            pass

    @pytest.mark.describe('getPluginList')
    class TestGetpluginlist:

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('returns a plugins of a given type')
        def test_0006(self):
            pass

    @pytest.mark.describe('exportPluginSettings')
    class TestExportpluginsettings:

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('exports plugin settings - default false')
        def test_0007(self):
            pass

        @pytest.mark.skip(reason=PLUGINS)
        @pytest.mark.it('exports plugin settings - default true')
        def test_0008(self):
            pass
