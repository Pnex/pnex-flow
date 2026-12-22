"""Ported specs for the flow configuration helpers.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/flows/util_spec.js` (v5.0.12).
The helpers are Rust (`pnex_flow_core::runtime::flows_util`, `eval::map_env_var_properties`), and
the pymod bridge calls them. The upstream stub of the type registry knows every type except
`missing`: `_parse` passes that list.
"""

import pytest

from tests import *


def _parse(config):
    return pnex_flow.flows_parse_config(config, ["missing"])


def _diff(config, new_config):
    original = _parse(config)
    return original, pnex_flow.flows_diff_configs(original, _parse(new_config))


def _map_env(obj, settings):
    return pnex_flow.flows_map_env_var_properties(obj, settings)


@pytest.mark.describe('flows/util')
class TestFlowsUtil:

    @pytest.mark.describe('#mapEnvVarProperties')
    class TestMapEnvVarProperties:
        ENV = {"foo1": "bar1", "foo2": "bar2", "foo3": "bar3"}

        @pytest.mark.it('handles ENV substitutions in an object - $()')
        def test_handles_env_substitutions_in_an_object_dollar_paren(self):
            foo = {"a": "$(foo1)", "b": "$(foo2)", "c": {"d": "$(foo3)"}}
            assert _map_env(foo, self.ENV) == {"a": "bar1", "b": "bar2", "c": {"d": "bar3"}}

        @pytest.mark.it('handles ENV substitutions in an object - ${}')
        def test_handles_env_substitutions_in_an_object_dollar_brace(self):
            foo = {"a": "${foo1}", "b": "${foo2}", "c": {"d": "${foo3}"}}
            assert _map_env(foo, self.ENV) == {"a": "bar1", "b": "bar2", "c": {"d": "bar3"}}

        @pytest.mark.it('gets ENV from parent flow')
        def test_gets_env_from_parent_flow(self):
            # The upstream stub returns the upper-case name for a name that starts with "f".
            foo = {"a": "$(unknown)", "b": "$(foo2)", "c": {"d": "$(foo3)"}}
            assert _map_env(foo, {"foo2": "FOO2", "foo3": "FOO3"}) == {"a": "$(unknown)", "b": "FOO2",
                                                                        "c": {"d": "FOO3"}}

    @pytest.mark.describe('#getEnvVar')
    class TestGetEnvVar:
        SKIP = ("process environment variables: PNeX Flow never gives them to flows (SEC-3), because they "
                "carry the platform credentials, so `getEnvVar` and `envVarExcludes` do not exist")

        @pytest.mark.skip(reason=SKIP)
        @pytest.mark.it('returns a known env var')
        def test_returns_a_known_env_var(self):
            pass

        @pytest.mark.skip(reason=SKIP)
        @pytest.mark.it('returns undefined for an unknown env var')
        def test_returns_undefined_for_an_unknown_env_var(self):
            pass

        @pytest.mark.skip(reason=SKIP)
        @pytest.mark.it('returns undefined for an excluded env var')
        def test_returns_undefined_for_an_excluded_env_var(self):
            pass

        @pytest.mark.skip(reason=SKIP)
        @pytest.mark.it('returns undefined for properties inherited by process.env')
        def test_returns_undefined_for_inherited_properties(self):
            pass

    @pytest.mark.describe('#validateConfig')
    class TestValidateConfig:

        @pytest.mark.it('accepts a valid flow configuration')
        def test_accepts_a_valid_flow_configuration(self):
            assert pnex_flow.flows_validate_config([
                {"id": "t1", "type": "tab"},
                {"id": "sf1", "type": "subflow", "in": [{"wires": [{"id": "sf1-1"}]}],
                 "out": [{"wires": [{"id": "sf1-1", "port": 0}]}], "status": {"wires": [{"id": "sf1-1", "port": 0}]}},
                {"id": "sf1-1", "type": "test", "z": "sf1", "wires": []},
                {"id": "g1", "type": "group", "z": "t1", "nodes": ["t1-1"]},
                {"id": "t1-1", "type": "test", "z": "t1", "g": "g1", "wires": [["t1-2"]]},
                {"id": "t1-2", "type": "link out", "z": "t1", "links": ["t1-3"], "wires": []},
                {"id": "t1-3", "type": "link in", "z": "t1", "links": ["t1-2"], "wires": []},
                {"id": "t1-4", "type": "subflow:sf1", "z": "t1", "wires": []},
                {"id": "t1-5", "type": "test", "z": "t1", "name": "constructor", "topic": "__proto__", "wires": []},
            ]) is None

        @pytest.mark.it('rejects unsafe ids')
        def test_rejects_unsafe_ids(self):
            for element in [
                {"id": "__proto__", "type": "test"},
                {"id": "n1", "type": "test", "z": "constructor"},
                {"id": "n1", "type": "test", "z": "t1", "g": "prototype"},
                {"id": "n1", "type": "constructor", "z": "t1"},
                {"id": "n1", "type": "subflow:__proto__", "z": "t1"},
                {"id": "n1", "type": "test", "z": "t1", "wires": [["n2", "__proto__"]]},
                {"id": "n1", "type": "link in", "z": "t1", "links": ["__proto__"]},
                {"id": "g1", "type": "group", "z": "t1", "nodes": ["__proto__"]},
                {"id": "sf1", "type": "subflow", "in": [{"wires": [{"id": "__proto__"}]}]},
                {"id": "sf1", "type": "subflow", "out": [{"wires": [{"id": "constructor", "port": 0}]}]},
                {"id": "sf1", "type": "subflow", "status": {"wires": [{"id": "prototype", "port": 0}]}},
            ]:
                assert pnex_flow.flows_validate_config([element]) == "invalid_flow_id", element

    @pytest.mark.describe('#diffNodes')
    class TestDiffNodes:

        @pytest.mark.it('handles a null old node')
        def test_handles_a_null_old_node(self):
            assert pnex_flow.flows_diff_nodes(None, {}) is True

        @pytest.mark.it('ignores x/y changes')
        def test_ignores_x_y_changes(self):
            assert pnex_flow.flows_diff_nodes({"x": 10, "y": 10}, {"x": 20, "y": 10}) is False
            assert pnex_flow.flows_diff_nodes({"x": 10, "y": 10}, {"x": 10, "y": 20}) is False

        @pytest.mark.it('ignores wiring changes')
        def test_ignores_wiring_changes(self):
            assert pnex_flow.flows_diff_nodes({"wires": []}, {"wires": [1, 2, 3]}) is False

        @pytest.mark.it('spots existing property change - string')
        def test_spots_existing_property_change_string(self):
            assert pnex_flow.flows_diff_nodes({"a": "foo"}, {"a": "bar"}) is True

        @pytest.mark.it('spots existing property change - number')
        def test_spots_existing_property_change_number(self):
            assert pnex_flow.flows_diff_nodes({"a": 0}, {"a": 1}) is True

        @pytest.mark.it('spots existing property change - boolean')
        def test_spots_existing_property_change_boolean(self):
            assert pnex_flow.flows_diff_nodes({"a": True}, {"a": False}) is True

        @pytest.mark.it('spots existing property change - truthy')
        def test_spots_existing_property_change_truthy(self):
            assert pnex_flow.flows_diff_nodes({"a": True}, {"a": 1}) is True

        @pytest.mark.it('spots existing property change - falsey')
        def test_spots_existing_property_change_falsey(self):
            assert pnex_flow.flows_diff_nodes({"a": False}, {"a": 0}) is True

        @pytest.mark.it('spots existing property change - array')
        def test_spots_existing_property_change_array(self):
            assert pnex_flow.flows_diff_nodes({"a": [0, 1, 2]}, {"a": [0, 2, 3]}) is True

        @pytest.mark.it('spots existing property change - object')
        def test_spots_existing_property_change_object(self):
            assert pnex_flow.flows_diff_nodes({"a": {"a": [0, 1, 2]}}, {"a": {"a": [0, 2, 3]}}) is True
            assert pnex_flow.flows_diff_nodes({"a": {"a": [0, 1, 2]}}, {"a": {"b": [0, 1, 2]}}) is True

        @pytest.mark.it('spots added property')
        def test_spots_added_property(self):
            assert pnex_flow.flows_diff_nodes({"a": "foo"}, {"a": "foo", "b": "bar"}) is True

        @pytest.mark.it('spots removed property')
        def test_spots_removed_property(self):
            assert pnex_flow.flows_diff_nodes({"a": "foo", "b": "bar"}, {"a": "foo"}) is True

    @pytest.mark.describe('#parseConfig')
    class TestParseConfig:

        @pytest.mark.it('parses a single-tab flow')
        def test_parses_a_single_tab_flow(self):
            config = [{'id': 't1-1', 'x': 10, 'y': 10, 'z': 't1', 'type': 'test', 'wires': []},
                      {'id': 't1', 'type': 'tab'}]
            expected = {'allNodes': {'t1-1': {'id': 't1-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'test',
                                              'wires': []},
                                     't1': {'id': 't1', 'type': 'tab'}},
                        'subflows': {},
                        'configs': {},
                        'flows': {'t1': {'id': 't1',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'groups': {},
                                         'nodes': {'t1-1': {'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'test',
                                                            'wires': []}}}},
                        'missingTypes': []}
            assert _parse(config) == expected

        @pytest.mark.it('parses a single-tab flow with global config node')
        def test_parses_a_single_tab_flow_with_global_config_node(self):
            config = [{'id': 't1-1', 'x': 10, 'y': 10, 'z': 't1', 'type': 'test', 'foo': 'cn', 'wires': []},
                      {'id': 'cn', 'type': 'test'},
                      {'id': 't1', 'type': 'tab'}]
            expected = {'allNodes': {'t1-1': {'id': 't1-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'test',
                                              'foo': 'cn',
                                              'wires': []},
                                     'cn': {'id': 'cn', 'type': 'test'},
                                     't1': {'id': 't1', 'type': 'tab'}},
                        'subflows': {},
                        'configs': {'cn': {'id': 'cn', 'type': 'test', '_users': ['t1-1']}},
                        'flows': {'t1': {'id': 't1',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'groups': {},
                                         'nodes': {'t1-1': {'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'test',
                                                            'foo': 'cn',
                                                            'wires': []}}}},
                        'missingTypes': []}
            assert _parse(config) == expected

        @pytest.mark.it('parses a multi-tab flow')
        def test_parses_a_multi_tab_flow(self):
            config = [{'id': 't1', 'type': 'tab'},
                      {'id': 't1-1', 'x': 10, 'y': 10, 'z': 't1', 'type': 'test', 'wires': []},
                      {'id': 't2', 'type': 'tab'},
                      {'id': 't2-1', 'x': 10, 'y': 10, 'z': 't2', 'type': 'test', 'wires': []}]
            expected = {'allNodes': {'t1': {'id': 't1', 'type': 'tab'},
                                     't1-1': {'id': 't1-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'test',
                                              'wires': []},
                                     't2': {'id': 't2', 'type': 'tab'},
                                     't2-1': {'id': 't2-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't2',
                                              'type': 'test',
                                              'wires': []}},
                        'subflows': {},
                        'configs': {},
                        'flows': {'t1': {'id': 't1',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'groups': {},
                                         'nodes': {'t1-1': {'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'test',
                                                            'wires': []}}},
                                  't2': {'id': 't2',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'groups': {},
                                         'nodes': {'t2-1': {'id': 't2-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't2',
                                                            'type': 'test',
                                                            'wires': []}}}},
                        'missingTypes': []}
            assert _parse(config) == expected

        @pytest.mark.it('parses a subflow flow')
        def test_parses_a_subflow_flow(self):
            config = [{'id': 't1', 'type': 'tab'},
                      {'id': 't1-1', 'x': 10, 'y': 10, 'z': 't1', 'type': 'subflow:sf1', 'wires': []},
                      {'id': 'sf1', 'type': 'subflow'},
                      {'id': 'sf1-1', 'x': 10, 'y': 10, 'z': 'sf1', 'type': 'test', 'wires': []}]
            expected = {'allNodes': {'t1': {'id': 't1', 'type': 'tab'},
                                     't1-1': {'id': 't1-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'subflow:sf1',
                                              'wires': []},
                                     'sf1': {'id': 'sf1', 'type': 'subflow'},
                                     'sf1-1': {'id': 'sf1-1',
                                               'x': 10,
                                               'y': 10,
                                               'z': 'sf1',
                                               'type': 'test',
                                               'wires': []}},
                        'subflows': {'sf1': {'id': 'sf1',
                                             'type': 'subflow',
                                             'configs': {},
                                             'groups': {},
                                             'nodes': {'sf1-1': {'id': 'sf1-1',
                                                                 'x': 10,
                                                                 'y': 10,
                                                                 'z': 'sf1',
                                                                 'type': 'test',
                                                                 'wires': []}},
                                             'instances': [{'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'subflow:sf1',
                                                            'wires': [],
                                                            'subflow': 'sf1'}]}},
                        'configs': {},
                        'flows': {'t1': {'id': 't1',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'groups': {},
                                         'nodes': {'t1-1': {'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'subflow:sf1',
                                                            'wires': [],
                                                            'subflow': 'sf1'}}}},
                        'missingTypes': []}
            assert _parse(config) == expected

        @pytest.mark.it('parses a flow with a missing type')
        def test_parses_a_flow_with_a_missing_type(self):
            config = [{'id': 't1', 'type': 'tab'},
                      {'id': 't1-1', 'x': 10, 'y': 10, 'z': 't1', 'type': 'sf1', 'wires': []},
                      {'id': 't1-2', 'x': 10, 'y': 10, 'z': 't1', 'type': 'missing', 'wires': []}]
            expected = {'allNodes': {'t1': {'id': 't1', 'type': 'tab'},
                                     't1-1': {'id': 't1-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'sf1',
                                              'wires': []},
                                     't1-2': {'id': 't1-2',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'missing',
                                              'wires': []}},
                        'subflows': {},
                        'configs': {},
                        'flows': {'t1': {'id': 't1',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'groups': {},
                                         'nodes': {'t1-1': {'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'sf1',
                                                            'wires': []},
                                                   't1-2': {'id': 't1-2',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'missing',
                                                            'wires': []}}}},
                        'missingTypes': ['missing']}
            assert _parse(config)["missingTypes"] == ["missing"]
            assert _parse(config) == expected

        @pytest.mark.it('parses a flow with a missing flow')
        def test_parses_a_flow_with_a_missing_flow(self):
            config = [{'id': 't1-1', 'x': 10, 'y': 10, 'z': 't1', 'type': 'test', 'foo': 'cn', 'wires': []},
                      {'id': 'cn', 'type': 'test'}]
            expected = {'allNodes': {'t1-1': {'id': 't1-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'test',
                                              'foo': 'cn',
                                              'wires': []},
                                     'cn': {'id': 'cn', 'type': 'test'}},
                        'subflows': {},
                        'configs': {'cn': {'id': 'cn', 'type': 'test', '_users': ['t1-1']}},
                        'flows': {'t1': {'id': 't1',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'nodes': {'t1-1': {'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'test',
                                                            'foo': 'cn',
                                                            'wires': []}}}},
                        'missingTypes': []}
            assert _parse(config) == expected

        @pytest.mark.it('parses a flow including a group')
        def test_parses_a_flow_including_a_group(self):
            config = [{'id': 't1', 'type': 'tab'},
                      {'id': 't1-1', 'x': 10, 'y': 10, 'z': 't1', 'type': 'test', 'wires': []},
                      {'id': 'g1', 'type': 'group', 'z': 't1'}]
            expected = {'allNodes': {'t1': {'id': 't1', 'type': 'tab'},
                                     't1-1': {'id': 't1-1',
                                              'x': 10,
                                              'y': 10,
                                              'z': 't1',
                                              'type': 'test',
                                              'wires': []},
                                     'g1': {'id': 'g1', 'type': 'group', 'z': 't1'}},
                        'subflows': {},
                        'configs': {},
                        'flows': {'t1': {'id': 't1',
                                         'type': 'tab',
                                         'subflows': {},
                                         'configs': {},
                                         'groups': {'g1': {'id': 'g1', 'type': 'group', 'z': 't1'}},
                                         'nodes': {'t1-1': {'id': 't1-1',
                                                            'x': 10,
                                                            'y': 10,
                                                            'z': 't1',
                                                            'type': 'test',
                                                            'wires': []}}}},
                        'missingTypes': []}
            assert _parse(config) == expected

        @pytest.mark.it('does not modify Object.prototype via link node ids')
        def test_unsafe_link_node_ids(self):
            # The configuration is Rust maps: the parser takes the names as the other ones.
            result = _parse([
                {"id": "t1", "type": "tab"},
                {"id": "a", "type": "link in", "x": 10, "y": 10, "z": "t1", "links": ["__proto__"], "wires": []},
                {"id": "__proto__", "type": "link out", "x": 10, "y": 10, "z": "t1", "links": ["b"], "wires": []},
            ])
            assert set(result["allNodes"]) == {"t1", "a", "__proto__"}

    @pytest.mark.describe('#diffConfigs')
    class TestDiffConfigs:

        @pytest.mark.it('handles an identical configuration')
        def test_handles_an_identical_configuration(self):
            config = [{'id': '123', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '123', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert len(diff["linked"]) == 0

        @pytest.mark.it('identifies nodes with changed properties, including downstream linked')
        def test_identifies_nodes_with_changed_properties_including_downstream_linked(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [[1]]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'b', 'wires': []},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [[1]]},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert diff["changed"] == ["1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert diff["linked"] == ["2"]

        @pytest.mark.it('identifies nodes with changed properties, including upstream linked')
        def test_identifies_nodes_with_changed_properties_including_upstream_linked(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': '2', 'type': 'test', 'bar': 'c', 'wires': [['1']]},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert diff["changed"] == ["2"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert diff["linked"] == ["1"]

        @pytest.mark.it('identifies nodes with changed credentials, including downstream linked')
        def test_identifies_nodes_with_changed_credentials_including_downstream_linked(self):
            config = [{'id': '1', 'type': 'test', 'wires': []},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [], 'credentials': {}},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']]},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert diff["changed"] == ["1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert diff["linked"] == ["2"]

        @pytest.mark.it('identifies nodes with changed wiring')
        def test_identifies_nodes_with_changed_wiring(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 0
            assert diff["rewired"] == ["2"]
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('identifies nodes with changed wiring - second connection added')
        def test_identifies_nodes_with_changed_wiring_second_connection_added(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1', '1']]},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 0
            assert diff["rewired"] == ["2"]
            assert sorted(diff["linked"]) == ["1"]

        @pytest.mark.it('identifies nodes with changed wiring - node connected')
        def test_identifies_nodes_with_changed_wiring_node_connected(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': [['2']]},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [[]]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': [['2']]},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [[], '3']},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 0
            assert diff["rewired"] == ["2"]
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('identifies new nodes')
        def test_identifies_new_nodes(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']]}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert diff["added"] == ["2"]
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1"]

        @pytest.mark.it('identifies deleted nodes')
        def test_identifies_deleted_nodes(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': [['2']]},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert diff["removed"] == ["2"]
            assert diff["rewired"] == ["1"]
            assert sorted(diff["linked"]) == ["3"]

        @pytest.mark.it('identifies config nodes changes, node->config')
        def test_identifies_config_nodes_changes_node_config(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'configNode', 'wires': [['2']]},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': 'configNode', 'type': 'testConfig'}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'configNode', 'wires': [['2']]},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': 'configNode', 'type': 'testConfig', 'foo': 'bar'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["1","configNode"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["2","3"]

        @pytest.mark.it('identifies config nodes changes, node->config->config')
        def test_identifies_config_nodes_changes_node_config_config(self):
            config = [{'id': '1', 'type': 'test', 'foo': 'configNode1', 'wires': [['2']]},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': 'configNode1', 'foo': 'configNode2', 'type': 'testConfig'},
                      {'id': 'configNode2', 'type': 'testConfig'}]
            new_config = [{'id': '1', 'type': 'test', 'foo': 'configNode1', 'wires': [['2']]},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'foo': 'a', 'wires': []},
                          {'id': 'configNode1', 'foo': 'configNode2', 'type': 'testConfig'},
                          {'id': 'configNode2', 'type': 'testConfig', 'foo': 'bar'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["1","configNode1","configNode2"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["2","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal property change')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_property_change(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1', 'type': 'subflow'},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'foo': 'a', 'wires': []},
                      {'id': '4', 'type': 'subflow:sf1', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1', 'type': 'subflow'},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'foo': 'b', 'wires': []},
                          {'id': '4', 'type': 'subflow:sf1', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","4","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal wiring change')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_wiring_change(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1', 'type': 'subflow'},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1', 'type': 'subflow'},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': [['sf1-2']]},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal node add')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_node_add(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1', 'type': 'subflow'},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1', 'type': 'subflow'},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'sf1-3', 'z': 'sf1', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal node delete')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_node_delete(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1', 'type': 'subflow'},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1', 'type': 'subflow'},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1"]
            assert len(diff["removed"]) == 1
            assert sorted(diff["removed"]) == ["sf1-2"]
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal subflow wiring change - input removed')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_subflow_wiring_change_input_removed(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1',
                       'type': 'subflow',
                       'in': [{'wires': [{'id': 'sf1-1'}]}],
                       'out': [{'wires': [{'id': 'sf1-2', 'port': 0}]}]},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1',
                           'type': 'subflow',
                           'in': [{'wires': []}],
                           'out': [{'wires': [{'id': 'sf1-2', 'port': 0}]}]},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal subflow wiring change - input added')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_subflow_wiring_change_input_added(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1',
                       'type': 'subflow',
                       'in': [{'wires': [{'id': 'sf1-1'}]}],
                       'out': [{'wires': [{'id': 'sf1-2', 'port': 0}]}]},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1',
                           'type': 'subflow',
                           'in': [{'wires': [{'id': 'sf1-1'}, {'id': 'sf1-2'}]}],
                           'out': [{'wires': [{'id': 'sf1-2', 'port': 0}]}]},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal subflow wiring change - output added')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_subflow_wiring_change_output_added(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1',
                       'type': 'subflow',
                       'in': [{'wires': [{'id': 'sf1-1'}]}],
                       'out': [{'wires': [{'id': 'sf1-2', 'port': 0}]}]},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1',
                           'type': 'subflow',
                           'in': [{'wires': [{'id': 'sf1-1'}]}],
                           'out': [{'wires': [{'id': 'sf1-2', 'port': 0}, {'id': 'sf1-2', 'port': 0}]}]},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal subflow wiring change - output removed')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_subflow_wiring_change_output_removed(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1',
                       'type': 'subflow',
                       'in': [{'wires': [{'id': 'sf1-1'}]}],
                       'out': [{'wires': [{'id': 'sf1-2', 'port': 0}]}]},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1',
                           'type': 'subflow',
                           'in': [{'wires': [{'id': 'sf1-1'}]}],
                           'out': [{'wires': []}]},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for a global config node change')
        def test_marks_a_parent_subflow_as_changed_for_a_global_config_node_change(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1', 'type': 'subflow'},
                      {'id': 'sf1-1', 'z': 'sf1', 'prop': 'configNode', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'configNode', 'a': 'foo', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1', 'type': 'subflow'},
                          {'id': 'sf1-1', 'z': 'sf1', 'prop': 'configNode', 'type': 'test', 'wires': []},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'configNode', 'a': 'bar', 'type': 'test', 'wires': []}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","configNode","sf1"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('marks a parent subflow as changed for an internal subflow instance change')
        def test_marks_a_parent_subflow_as_changed_for_an_internal_subflow_instance_change(self):
            config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                      {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                      {'id': '3', 'type': 'test', 'wires': []},
                      {'id': 'sf1', 'type': 'subflow'},
                      {'id': 'sf2', 'type': 'subflow'},
                      {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                      {'id': 'sf1-2', 'z': 'sf1', 'type': 'subflow:sf2', 'wires': []},
                      {'id': 'sf2-1', 'z': 'sf2', 'type': 'test', 'wires': []},
                      {'id': 'sf2-2', 'z': 'sf2', 'type': 'test', 'wires': []}]
            new_config = [{'id': '1', 'type': 'test', 'wires': [['2']]},
                          {'id': '2', 'type': 'subflow:sf1', 'wires': [['3']]},
                          {'id': '3', 'type': 'test', 'wires': []},
                          {'id': 'sf1', 'type': 'subflow'},
                          {'id': 'sf2', 'type': 'subflow'},
                          {'id': 'sf1-1', 'z': 'sf1', 'type': 'test', 'wires': []},
                          {'id': 'sf1-2', 'z': 'sf1', 'type': 'subflow:sf2', 'wires': []},
                          {'id': 'sf2-1', 'z': 'sf2', 'type': 'test', 'wires': []},
                          {'id': 'sf2-2', 'z': 'sf2', 'type': 'test', 'wires': [], 'a': 'bar'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert sorted(diff["changed"]) == ["2","sf1","sf2"]
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0
            assert sorted(diff["linked"]) == ["1","3"]

        @pytest.mark.it('ignores tab changes that are immaterial')
        def test_ignores_tab_changes_that_are_immaterial(self):
            config = [{'id': '1', 'type': 'tab', 'label': 'fred'},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1'}]
            new_config = [{'id': '1', 'type': 'tab', 'label': 'barney'},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0

        @pytest.mark.it('marks a deleted tab as removed')
        def test_marks_a_deleted_tab_as_removed(self):
            config = [{'id': 'f1', 'type': 'tab', 'label': 'fred'},
                      {'id': 'n1', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': 'f1'},
                      {'id': 'f2', 'type': 'tab', 'label': 'fred'},
                      {'id': 'n2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': 'f2'}]
            new_config = [{'id': 'f1', 'type': 'tab', 'label': 'fred'},
                          {'id': 'n1', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': 'f1'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert sorted(diff["removed"]) == ["f2","n2"]
            assert len(diff["rewired"]) == 0

        @pytest.mark.it('marks all nodes as added when tab state changes disabled to enabled')
        def test_marks_all_nodes_as_added_when_tab_state_changes_disabled_to_enabled(self):
            config = [{'id': '1', 'type': 'tab', 'disabled': True, 'label': 'fred'},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1'},
                      {'id': '3', 'type': 'test'}]
            new_config = [{'id': '1', 'type': 'tab', 'disabled': False, 'label': 'fred'},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1'},
                          {'id': '3', 'type': 'test'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 2
            assert sorted(diff["added"]) == ["1","2"]
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 0
            assert len(diff["rewired"]) == 0

        @pytest.mark.it('marks all nodes as removed when tab state changes enabled to disabled')
        def test_marks_all_nodes_as_removed_when_tab_state_changes_enabled_to_disabled(self):
            config = [{'id': '1', 'type': 'tab', 'disabled': False, 'label': 'fred'},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1'},
                      {'id': '3', 'type': 'test'}]
            new_config = [{'id': '1', 'type': 'tab', 'disabled': True, 'label': 'fred'},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1'},
                          {'id': '3', 'type': 'test'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 0
            assert len(diff["removed"]) == 2
            assert sorted(diff["removed"]) == ["1","2"]
            assert len(diff["rewired"]) == 0

        @pytest.mark.it('marks a node as removed when its state changes enabled to disabled')
        def test_marks_a_node_as_removed_when_its_state_changes_enabled_to_disabled(self):
            config = [{'id': '1', 'type': 'tab', 'disabled': False, 'label': 'fred'},
                      {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1'},
                      {'id': '3', 'type': 'test'}]
            new_config = [{'id': '1', 'type': 'tab', 'disabled': False, 'label': 'fred'},
                          {'id': '2', 'type': 'test', 'bar': 'b', 'wires': [['1']], 'z': '1', 'd': True},
                          {'id': '3', 'type': 'test'}]
            original, diff = _diff(config, new_config)
            assert len(original["missingTypes"]) == 0
            assert len(diff["added"]) == 0
            assert len(diff["changed"]) == 2
            assert sorted(diff["changed"]) == ["1","2"]
            assert len(diff["removed"]) == 1
            assert sorted(diff["removed"]) == ["2"]
            assert len(diff["rewired"]) == 0
