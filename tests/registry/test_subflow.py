"""Ported spec of the subflow modules (`@node-red/registry/lib/subflow.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/subflow_spec.js` (v5.0.12). Upstream
has one placeholder, `it.skip("NEEDS TESTS")`. Here the placeholder checks what `subflow.js` does
(`crates/core/src/runtime/registry/subflow.rs`): the type of a subflow module, the editor
definition that the registry generates for it, and its registration in a node set.
"""

import json

import pytest

from tests import *

SUBFLOW = {
    "id": "a1b2", "type": "subflow", "name": "My Subflow", "category": "common", "color": "#DDAA99",
    "in": [{"x": 50, "y": 30, "wires": []}], "out": [{"x": 50, "y": 30, "wires": []}, {"x": 50, "y": 30, "wires": []}],
    "env": [
        {"name": "S", "type": "str", "value": "hello"},
        {"name": "N", "type": "num", "value": "12"},
        {"name": "B", "type": "bool", "value": "true"},
        {"name": "P", "type": "cred", "ui": {}},
        {"name": "J", "type": "json", "value": "{}"},
    ],
    "info": "Some *help*",
    "meta": {"type": "my-subflow", "module": "node-red-contrib-my-subflow", "version": "1.0.0"},
    "flow": [],
}


def _defaults(config):
    line = next(l for l in config.splitlines() if l.strip().startswith("defaults:"))
    return json.loads(line.split("defaults:", 1)[1].strip().rstrip(","))


@pytest.mark.describe('red/nodes/registry/subflow')
class TestSubflow:

    @pytest.mark.it('NEEDS TESTS')
    def test_subflow_module(self):
        result = pnex_flow.registry_subflow_register(SUBFLOW)
        assert result["type"] == "my-subflow"
        assert result["subflow"] == SUBFLOW
        config = result["config"]
        assert 'RED.nodes.registerType("my-subflow",{' in config
        assert 'category: "common",' in config
        assert 'color: "#DDAA99",' in config
        assert 'inputs:1,' in config and 'outputs:2,' in config
        assert 'icon: "arrow-in.svg",' in config
        assert 'paletteLabel: "My Subflow",' in config
        assert 'credentials: {"P":{"type":"password"}},' in config
        assert _defaults(config) == {
            "name": {"value": ""}, "S": {"value": "hello"}, "N": {"value": 12}, "B": {"value": True},
            "P": {"value": "", "ui": {"type": "cred"}}, "J": {"value": {"type": "json", "value": "{}"}}}
        assert '<script type="text/markdown" data-help-name="my-subflow">Some *help*</script>' in config
        # Without `meta.type`, the type is `sf:<id>` and the defaults of upstream apply.
        bare = pnex_flow.registry_subflow_register({"id": "x9", "type": "subflow"})
        assert bare["type"] == "sf:x9"
        assert 'category: "function",' in bare["config"] and 'paletteLabel: "sf:x9",' in bare["config"]
        assert 'inputs:0,' in bare["config"]
        # The registry adds the type to its node set, with the generated editor definition.
        registry = pnex_flow.TypeRegistry()
        registry.add_module({"name": "node-red-contrib-my-subflow", "version": "1.0.0", "nodes": {"my-subflow": {
            "id": "node-red-contrib-my-subflow/my-subflow", "module": "node-red-contrib-my-subflow",
            "name": "my-subflow", "types": [], "enabled": True}}})
        registry.register_subflow("node-red-contrib-my-subflow/my-subflow", SUBFLOW)
        assert registry.get_type_id("my-subflow") == "node-red-contrib-my-subflow/my-subflow"
        assert registry.get_subflow_module("my-subflow") == SUBFLOW
        assert registry.events() == [['type-registered', 'my-subflow']]
        assert 'RED.nodes.registerType("my-subflow"' in registry.get_all_node_configs()
        with pytest.raises(RuntimeError, match="^my-subflow already registered$"):
            registry.register_subflow("node-red-contrib-my-subflow/my-subflow", SUBFLOW)
