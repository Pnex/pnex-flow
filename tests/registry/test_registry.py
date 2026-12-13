"""Ported spec of the node module list (`@node-red/registry/lib/registry.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/registry_spec.js` (v5.0.10).
The tests drive `pnex_flow.TypeRegistry` (`crates/pymod/src/registry.rs`), which wraps the
`TypeRegistry` of the runtime (`crates/core/src/runtime/registry/type_registry.rs`). The settings
stub is a `RuntimeSettings` with a Python storage: it is available when it is loaded, and the
storage keeps each save. An error is a `RuntimeError` with the upstream message. The events of
the registry are in `events()`.

Upstream `init(settings, loader)` takes a loader stub with `getNodeHelp`. Here the loader is the one
of the runtime: it gives the preloaded `help` of a node set, so the tests put the stub help there.

`#addNodeSet` is disabled upstream (`describe.skip`): `addNodeSet` was replaced by `addModule`. Here
its tests run with `add_module` and a module of one node set. The placeholders of upstream
(`it.skip` without a body) check the behaviour that their title names.
"""

import copy

import pytest

from tests import *
from tests.registry import RESOURCES, stub_settings


def _settings(available=False, initial=None):
    return stub_settings(pnex_flow, available, initial)


def _initial_config():
    return {"node-red": {"module": "testModule", "name": "testName", "version": "testVersion",
                         "nodes": {"node": {"id": "node-red/testName", "name": "test", "types": ["a", "b"],
                                            "enabled": True}}}}


TEST_NODE_SET_1 = {"id": "test-module/test-name", "module": "test-module", "name": "test-name", "enabled": True,
                   "loaded": False, "config": "configA", "types": ["test-a", "test-b"]}
TEST_NODE_SET_2 = {"id": "test-module/test-name-2", "module": "test-module", "name": "test-name-2", "enabled": True,
                   "loaded": False, "config": "configB", "types": ["test-c", "test-d"]}
TEST_NODE_SET_2_WITH_ERROR = {"id": "test-module/test-name-2", "module": "test-module", "name": "test-name-2",
                              "enabled": True, "loaded": False, "err": "I have an error", "config": "configC",
                              "types": ["test-c", "test-d"]}
TEST_NODE_SET_3 = {"id": "test-module-2/test-name-3", "module": "test-module-2", "name": "test-name-3",
                   "enabled": True, "loaded": False, "config": "configB", "types": ["test-a", "test-e"]}


def _module(name, sets, version="0.0.1", **extra):
    return {"name": name, "version": version, "nodes": {s["name"]: copy.deepcopy(s) for s in sets}, **extra}


def _file_set(**extra):
    return {"id": "test-module/test-name", "module": "test-module", "name": "test-name", "enabled": True,
            "loaded": False, "config": "configA", "types": ["test-a", "test-b"], "file": "abc", **extra}


@pytest.mark.describe('red/nodes/registry/registry')
class TestRegistry:

    @pytest.mark.describe('#init/load')
    class TestInitLoad:

        @pytest.mark.it('loads initial config')
        def test_loads_initial_config(self):
            settings, _ = _settings(True, _initial_config())
            registry = pnex_flow.TypeRegistry(settings)
            assert len(registry.get_node_list()) == 0
            registry.load()
            assert len(registry.get_node_list()) == 1

        @pytest.mark.it('migrates legacy format')
        def test_migrates_legacy_format(self):
            legacy = {
                "123": {"name": "72-sentiment.js", "types": ["sentiment"], "enabled": True},
                "456": {"name": "20-inject.js", "types": ["inject"], "enabled": True},
                "789": {"name": "testModule:a-module.js", "types": ["example"], "enabled": True,
                        "module": "testModule"},
            }
            expected = {
                "node-red": {"name": "node-red", "nodes": {
                    "sentiment": {"name": "sentiment", "types": ["sentiment"], "enabled": True, "module": "node-red"},
                    "inject": {"name": "inject", "types": ["inject"], "enabled": True, "module": "node-red"}}},
                "testModule": {"name": "testModule", "nodes": {
                    "a-module.js": {"name": "a-module.js", "types": ["example"], "enabled": True,
                                    "module": "testModule"}}},
            }
            settings, storage = _settings(True, legacy)
            registry = pnex_flow.TypeRegistry(settings)
            registry.load()
            assert len(storage.saved) == 1
            assert storage.saved[0]["nodes"] == expected

    @pytest.mark.describe('#addNodeSet')
    class TestAddNodeSet:

        @pytest.mark.it('adds a node set for an unknown module')
        def test_adds_a_node_set_for_an_unknown_module(self):
            settings, _ = _settings()
            registry = pnex_flow.TypeRegistry(settings)
            assert len(registry.get_node_list()) == 0
            assert registry.get_module_list() == {}
            registry.add_module(_module("test-module", [TEST_NODE_SET_1]))
            assert len(registry.get_node_list()) == 1
            module_list = registry.get_module_list()
            assert module_list["test-module"]["name"] == "test-module"
            assert module_list["test-module"]["version"] == "0.0.1"
            assert module_list["test-module"]["nodes"]["test-name"] == {
                "config": 'configA', "id": 'test-module/test-name', "module": 'test-module', "name": 'test-name',
                "enabled": True, "loaded": False, "types": ['test-a', 'test-b']}

        @pytest.mark.it('adds a node set to an existing module')
        def test_adds_a_node_set_to_an_existing_module(self):
            settings, _ = _settings()
            registry = pnex_flow.TypeRegistry(settings)
            assert len(registry.get_node_list()) == 0
            assert registry.get_module_list() == {}
            registry.add_module(_module("test-module", [TEST_NODE_SET_1]))
            assert len(registry.get_node_list()) == 1
            module_list = registry.get_module_list()
            assert len(module_list) == 1
            assert module_list["test-module"]["name"] == "test-module"
            assert module_list["test-module"]["version"] == "0.0.1"
            assert list(module_list["test-module"]["nodes"]) == ["test-name"]
            # The module is added again with its new node set.
            registry.add_module(_module("test-module", [TEST_NODE_SET_1, TEST_NODE_SET_2]))
            assert len(registry.get_node_list()) == 2
            module_list = registry.get_module_list()
            assert len(module_list) == 1
            assert list(module_list["test-module"]["nodes"]) == ["test-name", "test-name-2"]
            assert registry.get_type_id("test-a") == "test-module/test-name"

        @pytest.mark.it('doesnt add node set types if node set has an error')
        def test_doesnt_add_node_set_types_if_node_set_has_an_error(self):
            settings, _ = _settings()
            registry = pnex_flow.TypeRegistry(settings)
            assert len(registry.get_node_list()) == 0
            registry.add_module(_module("test-module", [TEST_NODE_SET_1]))
            assert registry.get_type_id("test-a") == "test-module/test-name"
            assert registry.get_type_id("test-c") is None
            registry.add_module(_module("test-module", [TEST_NODE_SET_1, TEST_NODE_SET_2_WITH_ERROR]))
            assert registry.get_type_id("test-c") is None

        @pytest.mark.it('doesnt add node set if type already exists')
        def test_doesnt_add_node_set_if_type_already_exists(self):
            settings, _ = _settings()
            registry = pnex_flow.TypeRegistry(settings)
            assert registry.get_type_id("test-e") is None
            registry.add_module(_module("test-module", [TEST_NODE_SET_1]))
            assert len(registry.get_node_list()) == 1
            assert registry.get_type_id("test-a") is not None
            registry.add_module(_module("test-module-2", [TEST_NODE_SET_3]))
            assert len(registry.get_node_list()) == 2
            # testNodeSet3 registers a duplicate test-a and unique test-e: test-e is not registered.
            assert registry.get_type_id("test-e") is None
            result = registry.get_node_list()[1]
            assert result["err"]["code"] == "type_already_registered"
            assert result["err"]["details"]["type"] == "test-a"
            assert result["err"]["details"]["moduleA"] == "test-module"
            assert result["err"]["details"]["moduleB"] == "test-module-2"

    @pytest.mark.describe('#enableNodeSet')
    class TestEnableNodeSet:

        @pytest.mark.it('throws error if settings unavailable')
        def test_throws_error_if_settings_unavailable(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            with pytest.raises(RuntimeError, match="^Settings unavailable$"):
                registry.enable_node_set("test-module/test-name")

        @pytest.mark.it('throws error if module unknown')
        def test_throws_error_if_module_unknown(self):
            registry = pnex_flow.TypeRegistry(_settings(True, _initial_config())[0])
            with pytest.raises(RuntimeError, match="^Unrecognised id: test-module/unknown$"):
                registry.enable_node_set("test-module/unknown")

        @pytest.mark.it('enables the node')
        def test_enables_the_node(self):
            settings, storage = _settings(True, {})
            registry = pnex_flow.TypeRegistry(settings)
            registry.add_module(_module("test-module", [{**TEST_NODE_SET_1, "enabled": False}]))
            info = registry.enable_node_set("test-a")
            assert info["id"] == "test-module/test-name"
            assert info["enabled"] is True
            assert storage.saved[-1]["nodes"]["test-module"]["nodes"]["test-name"]["enabled"] is True

    @pytest.mark.describe('#disableNodeSet')
    class TestDisableNodeSet:

        @pytest.mark.it('throws error if settings unavailable')
        def test_throws_error_if_settings_unavailable(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            with pytest.raises(RuntimeError, match="^Settings unavailable$"):
                registry.disable_node_set("test-module/test-name")

        @pytest.mark.it('throws error if module unknown')
        def test_throws_error_if_module_unknown(self):
            registry = pnex_flow.TypeRegistry(_settings(True, _initial_config())[0])
            with pytest.raises(RuntimeError, match="^Unrecognised id: test-module/unknown$"):
                registry.disable_node_set("test-module/unknown")

        @pytest.mark.it('disables the node')
        def test_disables_the_node(self):
            settings, storage = _settings(True, {})
            registry = pnex_flow.TypeRegistry(settings)
            registry.add_module(_module("test-module", [TEST_NODE_SET_1]))
            info = registry.disable_node_set("test-module/test-name")
            assert info["enabled"] is False
            assert registry.get_node_info("test-a")["enabled"] is False
            assert storage.saved[-1]["nodes"]["test-module"]["nodes"]["test-name"]["enabled"] is False
            # A disabled node set gives no editor configuration.
            assert "red-module:test-module/test-name" not in registry.get_all_node_configs()

    @pytest.mark.describe('#getNodeConfig')
    class TestGetNodeConfig:

        @pytest.mark.it('returns nothing for an unregistered type config')
        def test_returns_nothing_for_an_unregistered_type_config(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            assert registry.get_node_config("imaginary-shark") is None

    @pytest.mark.describe('#saveNodeList')
    class TestSaveNodeList:

        @pytest.mark.it('rejects when settings unavailable')
        def test_rejects_when_settings_unavailable(self):
            registry = pnex_flow.TypeRegistry(_settings(False, {})[0])
            registry.add_module({"name": "test-module", "version": "0.0.1", "nodes": {
                "test-name": {"module": "test-module", "name": "test-name", "types": []}}})
            with pytest.raises(RuntimeError):
                registry.save_node_list()

        @pytest.mark.it('saves the list')
        def test_saves_the_list(self):
            settings, storage = _settings(True, {})
            registry = pnex_flow.TypeRegistry(settings)
            registry.add_module(_module("test-module", [TEST_NODE_SET_1, TEST_NODE_SET_2_WITH_ERROR]))
            registry.save_node_list()
            assert storage.saved
            nodes = storage.saved[-1]["nodes"]
            assert "test-module" in nodes
            for n in nodes["test-module"]["nodes"].values():
                assert "err" not in n
                assert "id" not in n

    @pytest.mark.describe('#removeModule')
    class TestRemoveModule:

        @pytest.mark.it('throws error for unknown module')
        def test_throws_error_for_unknown_module(self):
            registry = pnex_flow.TypeRegistry(_settings(True, {})[0])
            with pytest.raises(RuntimeError, match="^Unrecognised module: test-module/unknown$"):
                registry.remove_module("test-module/unknown")

        @pytest.mark.it('throws error for unavaiable settings')
        def test_throws_error_for_unavaiable_settings(self):
            registry = pnex_flow.TypeRegistry(_settings(False, {})[0])
            with pytest.raises(RuntimeError, match="^Settings unavailable$"):
                registry.remove_module("test-module/unknown")

        @pytest.mark.it('removes a known module')
        def test_removes_a_known_module(self):
            registry = pnex_flow.TypeRegistry(_settings(True, {})[0])
            registry.add_module(_module("test-module", [TEST_NODE_SET_1]))
            assert "test-module" in registry.get_module_list()
            assert len(registry.get_node_list()) == 1
            registry.remove_module('test-module')
            assert "test-module" not in registry.get_module_list()
            assert len(registry.get_node_list()) == 0

        @pytest.mark.it('keeps a module in the runtime if another module depends on it')
        def test_keeps_a_module_in_the_runtime_if_another_module_depends_on_it(self):
            registry = pnex_flow.TypeRegistry(_settings(True, {})[0])
            registry.add_module(_module("test-module", [TEST_NODE_SET_1], user=True, usedBy=["other-module"]))
            assert [i["id"] for i in registry.remove_module('test-module')] == ["test-module/test-name"]
            assert registry.get_module_list()["test-module"]["user"] is False
            # Hidden from the palette, but its types are still registered
            assert len(registry.get_node_list()) == 0
            assert registry.get_node_info("test-a")["id"] == "test-module/test-name"

        @pytest.mark.it('removes a module whose usedBy list is empty')
        def test_removes_a_module_whose_usedby_list_is_empty(self):
            registry = pnex_flow.TypeRegistry(_settings(True, {})[0])
            registry.add_module(_module("test-module", [TEST_NODE_SET_1], usedBy=[]))
            registry.remove_module('test-module')
            assert "test-module" not in registry.get_module_list()
            assert len(registry.get_node_list()) == 0

    @pytest.mark.describe('#get[All]NodeConfigs')
    class TestGetAllNodeConfigs:

        @pytest.mark.it('returns node config')
        def test_returns_node_config(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            # The help of upstream's loader stub (`"HE"+config.name+"LP"`), preloaded.
            registry.add_module(_module("test-module", [
                {**TEST_NODE_SET_1, "help": {"en-US": "HEtest-nameLP"}},
                {**TEST_NODE_SET_2, "help": {"en-US": "HEtest-name-2LP"}}]))
            assert registry.get_node_config("test-module/test-name") == \
                '<!-- --- [red-module:test-module/test-name] --- -->\nconfigAHEtest-nameLP'
            assert registry.get_node_config("test-module/test-name-2") == \
                '<!-- --- [red-module:test-module/test-name-2] --- -->\nconfigBHEtest-name-2LP'
            assert registry.get_all_node_configs() == (
                '\n<!-- --- [red-module:test-module/test-name] --- -->\nconfigAHEtest-nameLP'
                '\n<!-- --- [red-module:test-module/test-name-2] --- -->\nconfigBHEtest-name-2LP')

        @pytest.mark.it('does not return Object.prototype properties for lang')
        def test_does_not_return_object_prototype_properties_for_lang(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [{**TEST_NODE_SET_1, "help": {"en-US": "HEtest-nameLP"}}]))
            for lang in ["constructor", "toString", "hasOwnProperty", "__proto__"]:
                assert registry.get_all_node_configs(lang) == \
                    '\n<!-- --- [red-module:test-module/test-name] --- -->\nconfigAHEtest-nameLP'

    @pytest.mark.describe('#getModuleInfo')
    class TestGetModuleInfo:

        @pytest.mark.it('returns module info')
        def test_returns_module_info(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [_file_set()]))
            info = registry.get_module_info("test-module")
            assert info["name"] == 'test-module'
            assert info["version"] == '0.0.1'
            assert len(info["nodes"]) == 1
            assert info["nodes"][0]["id"] == 'test-module/test-name'
            assert "file" not in info["nodes"][0]

    @pytest.mark.describe('#getNodeInfo')
    class TestGetNodeInfo:

        @pytest.mark.it('returns node info')
        def test_returns_node_info(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [_file_set()]))
            info = registry.get_node_info("test-module/test-name")
            assert info["id"] == "test-module/test-name"
            assert "config" not in info
            assert "file" not in info

    @pytest.mark.describe('#getFullNodeInfo')
    class TestGetFullNodeInfo:

        @pytest.mark.it('returns node info')
        def test_returns_node_info(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [_file_set()]))
            info = registry.get_full_node_info("test-module/test-name")
            assert info["id"] == "test-module/test-name"
            assert "config" in info
            assert "file" in info

    @pytest.mark.describe('#cleanModuleList')
    class TestCleanModuleList:

        @pytest.mark.it('cleans the module list')
        def test_cleans_the_module_list(self):
            initial = {
                "node-red": {"name": "node-red", "nodes": {
                    "inject": {"name": "inject", "types": ["inject"], "enabled": True, "module": "node-red"},
                    "gone": {"name": "gone", "types": ["gone"], "enabled": True, "module": "node-red"}}},
                "missing-module": {"name": "missing-module", "nodes": {
                    "x": {"name": "x", "types": ["x"], "enabled": True, "module": "missing-module"}}},
            }
            settings, storage = _settings(True, initial)
            registry = pnex_flow.TypeRegistry(settings)
            registry.load()
            registry.add_module({"name": "node-red", "version": "1.0.0", "nodes": {
                "inject": {"id": "node-red/inject", "module": "node-red", "name": "inject", "types": ["inject"],
                           "enabled": True, "loaded": True},
                "gone": {"id": "node-red/gone", "module": "node-red", "name": "gone", "types": ["gone"],
                         "enabled": True, "loaded": False}}})
            registry.clean_module_list()
            assert list(registry.get_module_list()) == ["node-red"]
            assert [n["id"] for n in registry.get_node_list()] == ["node-red/inject"]
            assert list(storage.saved[-1]["nodes"]) == ["node-red"]

    @pytest.mark.describe('#getNodeList')
    class TestGetNodeList:

        @pytest.mark.it('returns a filtered list')
        def test_returns_a_filtered_list(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [
                _file_set(), {"id": "test-module/test-name-2", "module": "test-module", "name": "test-name-2",
                              "enabled": True, "loaded": False, "config": "configB", "types": ["test-c", "test-d"],
                              "file": "def"}]))
            calls = []

            def keep(n):
                calls.append(n)
                return n["name"] == 'test-name-2'

            filtered = registry.get_node_list(keep)
            assert len(calls) == 2
            assert len(filtered) == 1
            assert filtered[0]["id"] == "test-module/test-name-2"

    @pytest.mark.describe('#registerNodeConstructor')
    class TestRegisterNodeConstructor:

        @pytest.mark.it('registers a node constructor')
        def test_registers_a_node_constructor(self):
            registry = pnex_flow.TypeRegistry()
            registry.register_node_constructor('node-set', 'node-type')
            assert registry.events() == [['type-registered', 'node-type']]

        @pytest.mark.it('throws error on duplicate node registration')
        def test_throws_error_on_duplicate_node_registration(self):
            registry = pnex_flow.TypeRegistry()
            registry.register_node_constructor('node-set', 'node-type')
            assert registry.events() == [['type-registered', 'node-type']]
            with pytest.raises(RuntimeError, match="^node-type already registered$"):
                registry.register_node_constructor('node-set', 'node-type')
            assert len(registry.events()) == 1

    @pytest.mark.describe('#getNodeIconPath')
    class TestGetNodeIconPath:

        @pytest.mark.it('returns the null when getting an unknown icon')
        def test_returns_the_null_when_getting_an_unknown_icon(self):
            registry = pnex_flow.TypeRegistry()
            assert registry.get_node_icon_path('random-module', 'youwonthaveme.png') is None

        @pytest.mark.it('returns a registered icon')
        def test_returns_a_registered_icon(self):
            test_icon = RESOURCES / 'userDir' / 'lib' / 'icons'
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [_file_set()],
                                        icons=[{"path": str(test_icon), "icons": ['test_icon.png']}]))
            assert registry.get_node_icon_path('test-module', 'test_icon.png') == str(test_icon / 'test_icon.png')

        @pytest.mark.it('returns null when getting an unknown module')
        def test_returns_null_when_getting_an_unknown_module(self):
            registry = pnex_flow.TypeRegistry()
            assert registry.get_node_icon_path('unknown-module', 'debug.png') is None

    @pytest.mark.describe('#getNodeIcons')
    class TestGetNodeIcons:

        @pytest.mark.it('returns empty icon list when no modules are registered')
        def test_returns_empty_icon_list_when_no_modules_are_registered(self):
            assert pnex_flow.TypeRegistry().get_node_icons() == {}

        @pytest.mark.it('returns an icon list of registered node module')
        def test_returns_an_icon_list_of_registered_node_module(self):
            test_icon = RESOURCES / 'userDir' / 'lib' / 'icons'
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [_file_set()],
                                        icons=[{"path": str(test_icon), "icons": ['test_icon.png']}]))
            assert registry.get_node_icons() == {"test-module": ["test_icon.png"]}

    @pytest.mark.describe('#getModuleResource')
    class TestGetModuleResource:

        @pytest.fixture
        def registry(self):
            registry = pnex_flow.TypeRegistry(_settings()[0])
            registry.add_module(_module("test-module", [_file_set()],
                                        resources={"path": str(RESOURCES / 'examples')}))
            return registry

        @pytest.mark.it('Returns valid resource path')
        def test_returns_valid_resource_path(self, registry):
            assert registry.get_module_resource("test-module", "one.json") == str(RESOURCES / 'examples' / 'one.json')

        @pytest.mark.it('Returns null for path that tries to break out')
        def test_returns_null_for_path_that_tries_to_break_out(self, registry):
            # The path exists, but `..` cannot leave the resources directory.
            assert registry.get_module_resource("test-module", "../../index_spec.js") is None

        @pytest.mark.it('Returns null for path that does not exist')
        def test_returns_null_for_path_that_does_not_exist(self, registry):
            assert registry.get_module_resource("test-module", "two.json") is None
