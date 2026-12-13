"""Ported specs for the runtime flows module (`flows/index.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/flows/index_spec.js` (v5.0.10).
The upstream spec drives the module with stubbed storage, credentials and `Flow` objects.
`pnex_flow.Flows` is the Rust flows module (`runtime::flows_module`) over a memory storage. The
node type `test` of the spec is a `comment` node here, a node type that PNeX Flow has.
"""

import pytest

from tests import *


def _id(name):
    return red_id(f"flows_index_spec:{name}")


def _test(key, z):
    return {"id": _id(key), "z": _id(z), "type": "function", "wires": [], "func": "return msg;",
            "initialize": "node.log('started');", "finalize": "node.log('stopped');"}


def _config():
    return [{"id": _id("t1-1"), "x": 10, "y": 10, "z": _id("t1"), "type": "comment", "wires": []},
            {"id": _id("t1"), "type": "tab"}]


def _flows(stored=None, credentials=None):
    return pnex_flow.Flows(stored, credentials, None, TEST_PNEX_FLOW_CONFIG)


def _count(logs, key, text):
    return sum(1 for log in logs if log["id"] == _id(key) and log["msg"] == text)


async def _partial_deployment(deployment_type):
    original = [_test("t1-1", "t1"), {"id": _id("t1"), "type": "tab"}]
    new = [*original, _test("t1-2", "t1"), {"id": _id("t2"), "type": "tab"}, _test("t2-1", "t2")]
    take_node_logs()
    await pnex_flow.redeploy_flows(original, new, 0.1, TEST_PNEX_FLOW_CONFIG, deployment_type)
    logs = take_node_logs()
    # t1 is updated: its node keeps running, and the new node starts. t2 starts.
    assert [_count(logs, k, "started") for k in ("t1-1", "t1-2", "t2-1")] == [1, 1, 1]
    assert [_count(logs, k, "stopped") for k in ("t1-1", "t1-2", "t2-1")] == [1, 1, 1]


@pytest.mark.describe('flows/index')
class TestFlowsIndex:

    @pytest.mark.describe('#setFlows')
    class TestSetFlows:

        @pytest.mark.asyncio
        @pytest.mark.it('sets the full flow')
        async def test_sets_the_full_flow(self):
            flows = _flows()
            await flows.set_flows(_config())
            assert flows.saved() is not None
            assert flows.get_flows() == _config()

        @pytest.mark.asyncio
        @pytest.mark.it('loads the full flow for type load')
        async def test_loads_the_full_flow_for_type_load(self):
            flows = _flows(_config())
            await flows.set_flows(_config(), None, "load")
            # 'load' type does not trigger a save
            assert flows.saved() is None
            assert flows.get_flows() == _config()

        @pytest.mark.asyncio
        @pytest.mark.it('extracts credentials from the full flow')
        async def test_extracts_credentials_from_the_full_flow(self):
            original = _config()
            original[0]["credentials"] = {"a": 1}
            flows = _flows()
            await flows.set_flows(original)
            cleaned = flows.get_flows()
            assert flows.saved()["flows"] == cleaned
            assert cleaned != original
            cleaned[0]["credentials"] = {"a": 1}
            assert cleaned == original

        @pytest.mark.asyncio
        @pytest.mark.it('sets the full flow including credentials')
        async def test_sets_the_full_flow_including_credentials(self):
            flows = _flows()
            await flows.set_flows(_config(), {_id("t1-1"): {"a": 1}})
            assert flows.saved()["credentials"] is not None
            assert flows.get_flows() == _config()

        @pytest.mark.asyncio
        @pytest.mark.it('returns error if it cannot decrypt credentials')
        async def test_returns_error_if_it_cannot_decrypt_credentials(self):
            with pytest.raises(RuntimeError, match="credentials_load_failed"):
                await _flows().set_flows(_config(), {"$": "fail"})

        @pytest.mark.asyncio
        @pytest.mark.it('updates existing flows with partial deployment - nodes')
        async def test_updates_existing_flows_with_partial_deployment_nodes(self):
            await _partial_deployment("nodes")

        @pytest.mark.asyncio
        @pytest.mark.it('updates existing flows with partial deployment - flows')
        async def test_updates_existing_flows_with_partial_deployment_flows(self):
            await _partial_deployment("flows")

    @pytest.mark.describe('#load')
    class TestLoad:

        @pytest.mark.asyncio
        @pytest.mark.it('loads the flow config')
        async def test_loads_the_flow_config(self):
            flows = _flows(_config())
            await flows.load()
            # 'load' type does not trigger a save
            assert flows.saved() is None
            assert flows.get_flows() == _config()
            assert not await flows.is_running()

    @pytest.mark.describe('#startFlows')
    class TestStartFlows:

        @pytest.mark.asyncio
        @pytest.mark.it('starts the loaded config')
        async def test_starts_the_loaded_config(self):
            flows = _flows(_config())
            await flows.load()
            await flows.start_flows()
            assert await flows.is_running()
            await flows.stop_flows()

        @pytest.mark.asyncio
        @pytest.mark.it('does not start if nodes missing')
        async def test_does_not_start_if_nodes_missing(self):
            flows = [_test("t1-1", "t1"), {"id": _id("t1-2"), "z": _id("t1"), "type": "missing", "wires": []},
                     {"id": _id("t1"), "type": "tab"}]
            take_node_logs()
            await pnex_flow.redeploy_flows(flows, flows, 0.05, TEST_PNEX_FLOW_CONFIG)
            assert _count(take_node_logs(), "t1-1", "started") == 0

        @pytest.mark.skip(reason="a node type registered at run time (`type-registered`) comes from a JavaScript "
                                 "node module that npm installs and the Node.js `require` loads: PNeX Flow node "
                                 "types are Rust, linked at build time (D5)")
        @pytest.mark.it('starts when missing nodes registered')
        def test_starts_when_missing_nodes_registered(self):
            pass

        @pytest.mark.skip(reason="external modules of the `function` node (`libs`): they need the Node.js package "
                                 "ecosystem, out of scope on embedded hardware (D1)")
        @pytest.mark.it('does not start if external modules missing')
        def test_does_not_start_if_external_modules_missing(self):
            pass

    @pytest.mark.describe('#eachNode')
    class TestEachNode:

        @pytest.mark.asyncio
        @pytest.mark.it('iterates the flow nodes')
        async def test_iterates_the_flow_nodes(self):
            flows = _flows(_config())
            await flows.load()
            assert len(flows.each_node()) == 2

    @pytest.mark.describe('#checkTypeInUse')
    class TestCheckTypeInUse:

        @pytest.mark.asyncio
        @pytest.mark.it('returns cleanly if type not is use')
        async def test_returns_cleanly_if_type_not_is_use(self):
            flows = _flows()
            await flows.set_flows(_config())
            flows.check_type_in_use("node-red/delay")

        @pytest.mark.asyncio
        @pytest.mark.it('throws error if type is in use')
        async def test_throws_error_if_type_is_in_use(self):
            flows = _flows()
            await flows.set_flows(_config())
            with pytest.raises(RuntimeError, match="^type_in_use: "):
                flows.check_type_in_use("node-red/comment")

    @pytest.mark.describe('#addFlow')
    class TestAddFlow:

        @pytest.mark.asyncio
        @pytest.mark.it("rejects duplicate node id")
        async def test_rejects_duplicate_node_id(self):
            flows = _flows(_config())
            await flows.load()
            with pytest.raises(RuntimeError, match="duplicate id"):
                await flows.add_flow({"label": "new flow", "nodes": [_config()[0]]})

        @pytest.mark.asyncio
        @pytest.mark.it("addFlow")
        async def test_add_flow(self):
            flows = _flows(_config())
            await flows.load()
            await flows.start_flows()
            node = {"x": 10, "y": 10, "z": _id("t1"), "type": "comment", "wires": []}
            tab_id = await flows.add_flow({"label": "new flow", "nodes": [
                {**node, "id": _id("t2-1")}, {**node, "id": _id("t2-2")},
                {"id": _id("t2-3"), "z": _id("t1"), "type": "comment"}]})
            config = flows.get_flows()
            assert len(config) == 6
            assert {"type": "tab", "label": "new flow", "id": tab_id} in config
            assert all(n["z"] == tab_id for n in config[3:])
            assert await flows.is_running()
            await flows.stop_flows()

    @pytest.mark.describe('#updateFlow')
    class TestUpdateFlow:

        @pytest.mark.skip(reason="upstream test is it.skip with no body: nothing to check")
        @pytest.mark.it("updateFlow")
        def test_updateflow(self):
            pass

    @pytest.mark.describe('#removeFlow')
    class TestRemoveFlow:

        @pytest.mark.skip(reason="upstream test is it.skip with no body: nothing to check")
        @pytest.mark.it("removeFlow")
        def test_removeflow(self):
            pass

    @pytest.mark.describe('#disableFlow')
    class TestDisableFlow:

        @pytest.mark.skip(reason="upstream test is it.skip with no body: nothing to check")
        @pytest.mark.it("disableFlow")
        def test_disableflow(self):
            pass

    @pytest.mark.describe('#enableFlow')
    class TestEnableFlow:

        @pytest.mark.skip(reason="upstream test is it.skip with no body: nothing to check")
        @pytest.mark.it("enableFlow")
        def test_enableflow(self):
            pass
