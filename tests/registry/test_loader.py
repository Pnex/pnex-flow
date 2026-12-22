"""Ported spec of the node loader (`@node-red/registry/lib/loader.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/loader_spec.js` (v5.0.12).
Upstream `require`s the JavaScript files of the node sets. PNeX Flow node types are Rust, linked
at build time (D5): `TypeRegistry.load_builtins(modules)` is the loader of the linked node sets
(`TypeRegistry::load_metas`), and `registry_get_node_help` is `getNodeHelp`
(`crates/core/src/runtime/registry/loader.rs`). The tests that `require` a JavaScript file or add
an npm module are skipped.

The `getNodeHelp` specs stub `fs.readFileSync` and count its calls. Here the help files are real
files: a cached help stays after its file is removed, and a missing help is read again.
"""

import pytest

from tests import *
from tests.registry import PLACEHOLDER, REQUIRE, stub_settings


def _help_node(tmp_path, help=None):
    return {"template": str(tmp_path / "file.html"), "help": help if help is not None else {}}


def _write_help(tmp_path, lang, text):
    path = tmp_path / "locales" / lang / "file.html"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    return path


@pytest.mark.describe('red/nodes/registry/loader')
class TestLoader:

    @pytest.mark.describe('#load')
    class TestLoad:

        @pytest.mark.it('load empty set without settings available')
        def test_load_empty_set_without_settings_available(self):
            settings, storage = stub_settings(pnex_flow, False, None)
            registry = pnex_flow.TypeRegistry(settings)
            registry.load_builtins([])
            assert registry.get_node_list() == []
            assert storage.saved == []

        @pytest.mark.it('load empty set with settings available triggers registery save')
        def test_load_empty_set_with_settings_available_triggers_registery_save(self):
            settings, storage = stub_settings(pnex_flow, True, None)
            registry = pnex_flow.TypeRegistry(settings)
            registry.load_builtins([])
            assert len(storage.saved) == 1
            assert storage.saved[0]["nodes"] == {}

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('load core node files scanned by lfs - single node single file')
        def test_single_node_single_file(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('derives html template for .mjs node files')
        def test_derives_html_template_for_mjs_node_files(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('load core node files scanned by lfs - ignore html if disableEditor true')
        def test_ignore_html_if_disable_editor_true(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('load core node files scanned by lfs - multiple nodes single file')
        def test_multiple_nodes_single_file(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('load core node files scanned by lfs - node with promise')
        def test_node_with_promise(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('load core node files scanned by lfs - node with rejecting promise')
        def test_node_with_rejecting_promise(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('load plugin that errors on require - reports the error line')
        def test_plugin_error_line(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('load core node files scanned by lfs - missing file')
        def test_missing_file(self):
            pass

    @pytest.mark.describe('#addModule')
    class TestAddModule:

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('throws error if settings unavailable')
        def test_throws_error_if_settings_unavailable(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('returns rejected error if module already loaded')
        def test_returns_rejected_error_if_module_already_loaded(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('returns rejected error if module not found')
        def test_returns_rejected_error_if_module_not_found(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('loads module by name')
        def test_loads_module_by_name(self):
            pass

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('skips module that fails version check')
        def test_skips_module_that_fails_version_check(self):
            pass

        @pytest.mark.skip(reason=PLACEHOLDER)
        @pytest.mark.it('registers a message catalog')
        def test_registers_a_message_catalog(self):
            pass

    @pytest.mark.describe('#loadNodeSet')
    class TestLoadNodeSet:

        @pytest.mark.it('no-ops the load if node is not enabled')
        def test_no_ops_the_load_if_node_is_not_enabled(self):
            registry = pnex_flow.TypeRegistry()
            registry.add_module({"name": "node-red", "nodes": {"TestNode1": {
                "id": "node-red/TestNode1", "module": "node-red", "name": "TestNode1", "types": ["test-node-1"],
                "enabled": False}}})
            node = registry.load_node_set("node-red/TestNode1")
            assert node["enabled"] is False
            assert registry.events() == []

        @pytest.mark.skip(reason=REQUIRE)
        @pytest.mark.it('handles node that errors on require')
        def test_handles_node_that_errors_on_require(self):
            pass

    @pytest.mark.describe('#getNodeHelp')
    class TestGetNodeHelp:

        @pytest.mark.it('returns preloaded help')
        def test_returns_preloaded_help(self):
            help, _ = pnex_flow.registry_get_node_help({"help": {"en": "foo"}}, "en")
            assert help == "foo"

        @pytest.mark.it('loads help, caching result')
        def test_loads_help_caching_result(self, tmp_path):
            path = _write_help(tmp_path, "fr", "bar")
            help, node = pnex_flow.registry_get_node_help(_help_node(tmp_path, {"en": "foo"}), "fr")
            assert help == "bar"
            assert node["help"]["fr"] == "bar"
            path.unlink()
            help, _ = pnex_flow.registry_get_node_help(node, "fr")
            assert help == "bar"

        @pytest.mark.it('loads help, defaulting to en-US content')
        def test_loads_help_defaulting_to_en_us_content(self, tmp_path):
            help, node = pnex_flow.registry_get_node_help(_help_node(tmp_path, {"en-US": "foo"}), "fr")
            assert help == "foo"
            assert node["help"]["fr"] == "foo"
            _write_help(tmp_path, "fr", "bar")
            help, _ = pnex_flow.registry_get_node_help(node, "fr")
            assert help == "foo"

        @pytest.mark.it('loads help, defaulting to en-US content for extra nodes')
        def test_loads_help_defaulting_to_en_us_content_for_extra_nodes(self, tmp_path):
            path = _write_help(tmp_path, "en-US", "bar")
            help, node = pnex_flow.registry_get_node_help(_help_node(tmp_path), "fr")
            assert help == "bar"
            assert node["help"]["fr"] == "bar"
            path.unlink()
            help, _ = pnex_flow.registry_get_node_help(node, "fr")
            assert help == "bar"

        @pytest.mark.it('fails to load en-US help content')
        def test_fails_to_load_en_us_help_content(self, tmp_path):
            help, node = pnex_flow.registry_get_node_help(_help_node(tmp_path), "en-US")
            assert help is None
            assert "en-US" not in node["help"]
            # Not cached: the help is read again, from `en-US` then `en`.
            _write_help(tmp_path, "en", "late")
            help, _ = pnex_flow.registry_get_node_help(node, "en-US")
            assert help == "late"
