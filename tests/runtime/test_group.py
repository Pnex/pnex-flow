"""Ported specs for the runtime `Group` object.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/flows/Group_spec.js` (v5.0.10).
The upstream spec calls `Group#getSetting` with a stub parent. Here a `function` node inside the
group calls `env.get()`, which reaches the same lookup, and the tab environment is the parent.
"""

import pytest

from tests import *

TAB = "0000000000000a01"


def _flow(func, groups, tab_env=None):
    node = {"id": "1", "z": TAB, "type": "function", "func": func, "g": groups[-1]["id"], "wires": [["2"]]}
    return [{"id": TAB, "type": "tab", "env": tab_env or []}, *groups, node,
            {"id": "2", "z": TAB, "type": "test-once"}]


def _group(group_id, name, nodes, parent=None, env=None):
    group = {"id": group_id, "z": TAB, "type": "group", "name": name, "nodes": nodes, "env": env or []}
    if parent:
        group["g"] = parent
    return group


async def _payload(flows):
    return (await run_flow_with_msgs_ntimes(flows, [{"payload": None}], 1))[0]["payload"]


@pytest.mark.describe('Group')
class TestGroup:

    @pytest.mark.describe('getSetting')
    class TestGetSetting:

        @pytest.mark.asyncio
        @pytest.mark.it('returns group name/id')
        async def test_returns_group_name_id(self):
            func = "msg.payload = [env.get('NR_GROUP_NAME'), env.get('NR_GROUP_ID')]; return msg;"
            group = _group("0000000000000a11", "g1", ["1"])
            assert await _payload(_flow(func, [group])) == ["g1", "0000000000000a11"]

        @pytest.mark.asyncio
        @pytest.mark.it('returns cloned env var property')
        async def test_returns_cloned_env_var_property(self):
            func = ("const r = env.get('jsonEnvVar'); const a = r.a; r.a = 2; r.b = 'hello';"
                    "msg.payload = [a, env.get('jsonEnvVar')]; return msg;")
            group = _group("0000000000000a11", "g1", ["1"],
                           env=[{"name": "jsonEnvVar", "type": "json", "value": '{"a":1}'}])
            assert await _payload(_flow(func, [group])) == [1, {"a": 1}]

        @pytest.mark.asyncio
        @pytest.mark.it('delegates to parent if not found')
        async def test_delegates_to_parent_if_not_found(self):
            func = "msg.payload = env.get('123'); return msg;"
            group = _group("0000000000000a11", "g1", ["1"])
            flows = _flow(func, [group], tab_env=[{"name": "123", "type": "str", "value": "123123"}])
            assert await _payload(flows) == "123123"

        @pytest.mark.asyncio
        @pytest.mark.it('delegates to parent if explicit requested')
        async def test_delegates_to_parent_if_explicit_requested(self):
            func = "msg.payload = [env.get('$parent.NR_GROUP_NAME'), env.get('$parent.NR_GROUP_ID')]; return msg;"
            parent = _group("0000000000000a10", "g0", ["0000000000000a11"])
            group = _group("0000000000000a11", "g1", ["1"], parent="0000000000000a10")
            assert await _payload(_flow(func, [parent, group])) == ["g0", "0000000000000a10"]
