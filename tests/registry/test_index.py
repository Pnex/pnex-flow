"""Ported spec of the registry entry points (`@node-red/registry/lib/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/index_spec.js` (v5.0.10).
The tests drive `pnex_flow.TypeRegistry`: `enable_node` is upstream `registry.enableNode` (enable
the node set, then load it when it was not loaded). `#init` checks that the registry gets the
linked node modules (`load_builtins`). `addModule` adds an npm module at run time: it is skipped.
"""

import pytest

from tests import *
from tests.registry import REQUIRE, stub_settings


def _registry(set_config):
    settings, storage = stub_settings(pnex_flow, True, {})
    registry = pnex_flow.TypeRegistry(settings)
    registry.add_module({"name": "test-module", "version": "0.0.1", "nodes": {"node-set": set_config}})
    return registry, storage


@pytest.mark.describe('red/registry/index')
class TestRegistryIndex:

    @pytest.mark.describe('#init')
    class TestInit:

        @pytest.mark.it('intialises components')
        def test_intialises_components(self):
            settings, storage = stub_settings(pnex_flow, True, None)
            registry = pnex_flow.TypeRegistry(settings)
            registry.load()
            registry.load_builtins()
            # The type registry has the linked modules, the loader gave them their constructors.
            info = registry.get_node_info("inject")
            assert info["id"] == "node-red/inject"
            assert info["module"] == "node-red"
            assert info["loaded"] is True
            assert ['type-registered', 'inject'] in registry.events()
            assert "node-red" in storage.saved[-1]["nodes"]

    @pytest.mark.describe('#addModule')
    class TestAddModule:

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('loads the module and returns its info')
        def test_loads_the_module_and_returns_its_info(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('rejects if loader rejects')
        def test_rejects_if_loader_rejects(self):
            pass

    @pytest.mark.describe('#enableNode')
    class TestEnableNode:

        @pytest.mark.it('enables a node set')
        def test_enables_a_node_set(self):
            registry, storage = _registry({"id": "test-module/node-set", "module": "test-module", "name": "node-set",
                                           "types": ["test-a"], "enabled": False, "loaded": True})
            ns = registry.enable_node("test-module/node-set")
            assert ns["id"] == "test-module/node-set"
            assert ns["enabled"] is True
            assert storage.saved[-1]["nodes"]["test-module"]["nodes"]["node-set"]["enabled"] is True

        @pytest.mark.it('rejects if node unknown')
        def test_rejects_if_node_unknown(self):
            registry, _ = _registry({"id": "test-module/node-set", "module": "test-module", "name": "node-set",
                                     "types": ["test-a"], "enabled": True})
            with pytest.raises(RuntimeError):
                registry.enable_node("node-set")

        @pytest.mark.it('triggers a node load')
        def test_triggers_a_node_load(self):
            registry, _ = _registry({"id": "test-module/node-set", "module": "test-module", "name": "node-set",
                                     "types": ["test-a"], "enabled": False, "loaded": False})
            ns = registry.enable_node("test-module/node-set")
            assert ns["id"] == "test-module/node-set"
            assert ns["loaded"] is True
            assert registry.events() == [['type-registered', 'test-a']]
