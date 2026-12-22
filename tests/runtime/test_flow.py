"""Ported specs for the runtime `Flow` object.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/flows/Flow_spec.js` (v5.0.12).
The upstream spec registers stub node types and calls `Flow` methods. Here the stubs are real nodes:

- a config node of the flow (no `x` and `y`): `test-config`, a config node type for the specs;
- `test`: a `function` node that logs `handled` for each message and `stopped` when it closes;
- `handleStatus` / `handleError` of a node: a `function` node that calls `node.status()` or
  `node.error()`;
- a property that upstream reads on the node object (`foo`): the `to` value of a `change` node rule,
  which the node then writes to `msg.payload`.

The process environment of upstream (`getSetting: v => process.env[v]`) is the global environment:
PNeX Flow never gives the process environment to flows (SEC-3), so a `global-config` node holds it.

`Flow#send` gets the send events of a node: here node `1` is a `function` node that sends, and
Python hooks (`hooks_add`) read and change the events. `msgRef` is the identity of a message, and an
`onSend` handler sets `cloneMessage` where upstream builds the event itself. Only node `1` sends in
upstream's test, so the handlers act on the events of node `1` only. An error that a hook reports
to node `1` goes to a `catch` node.
"""

import pytest

from tests import *


def _id(name):
    return red_id(f"flow_spec:{name}")


T1 = _id("t1")


def _node(key, /, wires=None, **extra):
    return {"id": _id(key), "z": T1, "wires": [[_id(w) for w in port] for port in (wires or [])], **extra}


def _test(key, /, wires=None, **extra):
    return _node(key, wires, type="function", func="node.log('handled'); return msg;",
                 finalize="node.log('stopped');", **extra)


def _live(key, /, wires=None, **extra):
    """A `test` node that also logs `started` when it starts."""
    return _test(key, wires, initialize="node.log('started');", **extra)


async def _partial_deploy(flows, new_flows, deployment_type="nodes"):
    take_node_logs()
    await pnex_flow.redeploy_flows(flows, new_flows, 0.1, TEST_PNEX_FLOW_CONFIG, deployment_type)
    return take_node_logs()


def _config(key, /, **extra):
    """A config node in the flow: `test-config` logs `created`, `started` and `stopped`."""
    return {"id": _id(key), "z": T1, "type": "test-config", **extra}


def _events(logs, keys):
    """The `(key, msg)` log events of the listed nodes, in order."""
    names = {_id(k): k for k in keys}
    return [(names[log["id"]], log["msg"]) for log in logs if log["id"] in names]


def _func(key, func, /, wires=None, **extra):
    return _node(key, wires, type="function", func=func, **extra)


def _group(key, /, parent=None, env=None):
    group = {"id": _id(key), "z": T1, "type": "group", "env": env or []}
    if parent:
        group["g"] = _id(parent)
    return group


def _tagged(scoped, /, **extra):
    """A `status`, `catch` or `complete` node, and a node that tags what it sends with its name."""
    tag = _func(f"{scoped}-tag", f"msg.via = '{scoped}'; return msg;", wires=[["out"]])
    return [_node(scoped, wires=[[f"{scoped}-tag"]], **extra), tag]


def _collector():
    return {"id": _id("out"), "z": T1, "type": "test-once"}


def _count(logs, key, text):
    return sum(1 for log in logs if log["id"] == _id(key) and log["msg"] == text)


async def _run(flows, msgs, seconds=0.2):
    return await run_flow_for_seconds(flows, [{"nid": _id(nid), "msg": msg} for nid, msg in msgs], seconds)


def _by_via(msgs):
    result = {}
    for msg in msgs:
        result.setdefault(msg.get("via"), []).append(msg)
    return result


def _change(key, to, /, group=None, tot="str"):
    node = _node(key, [["out"]], type="change", rules=[
        {"t": "set", "p": "payload", "pt": "msg", "to": to, "tot": tot},
        {"t": "set", "p": "topic", "pt": "msg", "to": key, "tot": "str"}])
    if group:
        node["g"] = _id(group)
    return node


async def _payloads(flows, keys):
    msgs = await run_flow_with_msgs_ntimes(flows, [{"nid": _id(k), "msg": {}} for k in keys], len(keys))
    return {msg["topic"]: msg["payload"] for msg in msgs}


def _env(pairs, type_="str"):
    return [{"name": name, "value": value, "type": type_} for name, value in pairs]


@pytest.mark.describe('Flow')
class TestFlow:

    @pytest.mark.describe('#constructor')
    class TestConstructor:

        @pytest.mark.asyncio
        @pytest.mark.it('called with an empty flow')
        async def test_called_with_an_empty_flow(self):
            take_node_logs()
            await pnex_flow.redeploy_flows([{"id": T1, "type": "tab"}], [{"id": T1, "type": "tab"}], 0.05,
                                           TEST_PNEX_FLOW_CONFIG)
            assert take_node_logs() == []

    @pytest.mark.describe('#start')
    class TestStart:

        @pytest.mark.asyncio
        @pytest.mark.it('instantiates an initial configuration and stops it')
        async def test_instantiates_an_initial_configuration_and_stops_it(self):
            flows = [{"id": T1, "type": "tab"}, _test("1", [["2"]], foo="a"), _test("2", [["3"]], foo="a"),
                     _test("3", [["out"]], foo="a"), _test("4", foo="a"), _collector()]
            take_node_logs()
            await _run(flows, [("1", {"payload": "test"})])
            logs = take_node_logs()
            assert [_count(logs, k, "handled") for k in "1234"] == [1, 1, 1, 0]
            assert [_count(logs, k, "stopped") for k in "1234"] == [1, 1, 1, 1]

        @pytest.mark.asyncio
        @pytest.mark.it('instantiates a node with environment variable property values')
        async def test_instantiates_a_node_with_environment_variable_property_values(self):
            flows = [
                {"id": T1, "type": "tab"},
                {"id": _id("gc"), "type": "global-config", "env": _env([("NODE_RED_TEST_VALUE", "a-value")])},
                _change("1", "$(NODE_RED_TEST_VALUE)"),
                _change("3", " $(NODE_RED_TEST_VALUE)"),
                _change("4", "$(NODE_RED_TEST_VALUE) "),
                _change("5", "$(NODE_RED_TEST_VALUE_NONE)"),
                _collector(),
            ]
            # The `to` value sits in an object in an array (`rules`): the cases "2" and "6" of upstream.
            assert await _payloads(flows, "1345") == {
                "1": "a-value",
                "3": " $(NODE_RED_TEST_VALUE)",
                "4": "$(NODE_RED_TEST_VALUE) ",
                "5": "$(NODE_RED_TEST_VALUE_NONE)",
            }

        @pytest.mark.asyncio
        @pytest.mark.it('instantiates config nodes in the right order')
        async def test_instantiates_config_nodes_in_the_right_order(self):
            flows = [{"id": T1, "type": "tab"}, _live("1", [["2"]], foo="a"), _live("2", [["3"]], foo="a"),
                     _live("3", foo="a"), _config("4", foo=_id("5")), _config("5"), _collector()]  # 4 depends on 5
            take_node_logs()
            await _run(flows, [("out", {})])
            events = _events(take_node_logs(), "12345")
            # The config nodes are created first, 5 before 4, and start before the other nodes.
            started = [k for k, msg in events if msg == "started"]
            assert started[:2] == ["5", "4"] and sorted(started[2:]) == ["1", "2", "3"]
            assert sorted(k for k, msg in events if msg == "stopped") == ["1", "2", "3", "4", "5"]

        @pytest.mark.asyncio
        @pytest.mark.it('detects dependency loops in config nodes')
        async def test_detects_dependency_loops_in_config_nodes(self):
            flows = [{"id": T1, "type": "tab"}, _config("node1", foo=_id("node2")),
                     _config("node2", foo=_id("node1"))]
            with pytest.raises(Exception, match=f"Circular config node dependency detected: {_id('node1')}"):
                await _run(flows, [])

        @pytest.mark.asyncio
        @pytest.mark.it('rewires nodes specified by diff')
        async def test_rewires_nodes_specified_by_diff(self):
            flows = [{"id": T1, "type": "tab"}, _live("1", [["2"]], foo="a"), _live("2", [["3"]], foo="a"),
                     _live("3", foo="a")]
            # The new configuration only rewires 2. An added `inject` node sends a message through it.
            new_flows = [flows[0], flows[1], _live("2", [["4"]], foo="a"), flows[3], _live("4", foo="a"),
                         _node("i", [["1"]], type="inject", once=True, onceDelay=0.01, props=[{"p": "payload"}],
                               payload="", payloadType="date", repeat="", topic="")]
            logs = await _partial_deploy(flows, new_flows)
            # No node is created again: 2 keeps running with its new wires.
            assert [_count(logs, k, "started") for k in "1234"] == [1, 1, 1, 1]
            assert [_count(logs, k, "handled") for k in "1234"] == [1, 1, 0, 1]

        @pytest.mark.asyncio
        @pytest.mark.it('ignores disabled nodes')
        async def test_ignores_disabled_nodes(self):
            flows = [{"id": T1, "type": "tab"}, _test("1", [["2", "out"]], foo="a"),
                     _test("2", [["3"]], d=True, foo="a"), _test("3", foo="a"), _test("4", foo="a"),
                     _test("5", d=True, foo="a"), _collector()]
            take_node_logs()
            await _run(flows, [("1", {"payload": "test"})])
            logs = take_node_logs()
            # The message does not reach 3, as 2 is disabled.
            assert [_count(logs, k, "handled") for k in "13"] == [1, 0]
            assert [_count(logs, k, "stopped") for k in "12345"] == [1, 0, 1, 1, 0]

    @pytest.mark.describe('#stop')
    class TestStop:

        @pytest.mark.asyncio
        @pytest.mark.it('stops all nodes')
        async def test_stops_all_nodes(self):
            async_test = _func("3", "return msg;", wires=[["out"]],
                               finalize="await new Promise(r => setTimeout(r, 50)); node.log('stopped');")
            flows = [{"id": T1, "type": "tab"}, _test("1", [["2"]], foo="a"), _test("2", [["3"]], foo="a"),
                     async_test, _collector()]
            take_node_logs()
            await _run(flows, [("1", {"payload": "test"})])
            logs = take_node_logs()
            assert [_count(logs, k, "stopped") for k in "123"] == [1, 1, 1]

        @pytest.mark.asyncio
        @pytest.mark.it('stops specified nodes')
        async def test_stops_specified_nodes(self):
            flows = [{"id": T1, "type": "tab"}, _live("1", [["2"]], foo="a"), _live("2", [["3"]], foo="a"),
                     _live("3", foo="a")]
            new_flows = [flows[0], flows[1], _live("2", [["3"]], foo="b"), flows[3]]
            logs = await _partial_deploy(flows, new_flows)
            # The deploy stops and starts 2 only. The last stop of the engine stops all the nodes.
            assert [_count(logs, k, "stopped") for k in "123"] == [1, 2, 1]
            assert [_count(logs, k, "started") for k in "123"] == [1, 2, 1]

        @pytest.mark.asyncio
        @pytest.mark.it('stops config nodes last')
        async def test_stops_config_nodes_last(self):
            flows = [{"id": T1, "type": "tab"}, _test("1", [["2"]], foo="a"), _config("c1"),
                     _test("2", [["3"]], foo="a"), _config("c2"), _test("3", foo="a"), _config("c3"), _collector()]
            take_node_logs()
            await _run(flows, [("out", {})])
            stopped = [k for k, msg in _events(take_node_logs(), ["1", "2", "3", "c1", "c2", "c3"]) if msg == "stopped"]
            # The nodes stop at the same time, so their order is free. The config nodes stop after them.
            assert sorted(stopped[:3]) == ["1", "2", "3"] and stopped[3:] == ["c1", "c2", "c3"]

        @pytest.mark.asyncio
        @pytest.mark.it('Times out a node that fails to close')
        async def test_times_out_a_node_that_fails_to_close(self):
            config = {**TEST_PNEX_FLOW_CONFIG,
                      "runtime": {**TEST_PNEX_FLOW_CONFIG["runtime"], "flow": {"node_close_timeout": 50}}}
            slow = _func("1", "return msg;", wires=[["2"]], initialize=(
                "node.on('close', function(done) { setTimeout(function() { node.log('stopped'); done(); }, 80); });"))
            flows = [{"id": T1, "type": "tab"}, slow, _test("2", [["3"]], foo="a"), _test("3", foo="a"),
                     _collector()]
            take_node_logs()
            await pnex_flow.run_flows_for_once(0.1, flows, [(_id("out"), {}, 0.0)], config)
            logs = take_node_logs()
            # The stop does not wait for 1 past the timeout: 1 reports the timeout, and closes later.
            assert [_count(logs, k, "stopped") for k in "123"] == [0, 1, 1]
            assert _count(logs, "1", "Error stopping node: Close timed out") == 1

    @pytest.mark.describe('#getNode')
    class TestGetNode:

        @staticmethod
        def _flows():
            # The parent of upstream knows any id: here the parent knows the node of another flow.
            return [{"id": T1, "type": "tab"}, _test("1", [["2"]], foo="a"), _test("2", [["3"]], foo="a"),
                    _test("3", foo="a"), _config("4", foo="a"), {"id": _id("t2"), "type": "tab"},
                    {"id": _id("parentNode"), "z": _id("t2"), "type": "test-once"}]

        def _get(self, key, cancel_bubble=False):
            return pnex_flow.flow_get_node(self._flows(), T1, _id(key), cancel_bubble, TEST_PNEX_FLOW_CONFIG)

        @pytest.mark.it('gets a node known to the flow')
        def test_gets_a_node_known_to_the_flow(self):
            assert [self._get(k) for k in "1234"] == [_id(k) for k in "1234"]

        @pytest.mark.it('passes to parent if node not known locally')
        def test_passes_to_parent_if_node_not_known_locally(self):
            assert self._get("1") == _id("1")
            assert self._get("parentNode") == _id("parentNode")

        @pytest.mark.it('does not pass to parent if cancelBubble set')
        def test_does_not_pass_to_parent_if_cancel_bubble_set(self):
            assert self._get("1", True) == _id("1")
            assert self._get("parentNode", True) is None

    @pytest.mark.describe('#getNode with inherited property names')
    class TestGetNodeInheritedNames:

        @pytest.mark.it('does not return inherited properties as nodes')
        def test_does_not_return_inherited_properties(self):
            flows = [{"id": T1, "type": "tab"}, _group("g1"), _test("1", g=_id("g1")), _config("2")]

            def get(node_id, cancel_bubble=False):
                return pnex_flow.flow_get_node(flows, T1, node_id, cancel_bubble, TEST_PNEX_FLOW_CONFIG)

            for name in ("constructor", "__proto__", "toString", "hasOwnProperty", "valueOf"):
                assert get(name, True) is None
                assert get(name) is None
            assert get(_id("1")) == _id("1")
            assert get(_id("2")) == _id("2")

    @pytest.mark.describe('#handleStatus')
    class TestHandleStatus:

        @pytest.mark.asyncio
        @pytest.mark.it('passes a status event to the adjacent status node')
        async def test_passes_a_status_event_to_the_adjacent_status_node(self):
            flows = [{"id": T1, "type": "tab"},
                     _func("1", "node.status({text: 'my-status', random: 'otherProperty'});", name="a"),
                     *_tagged("sn", type="status"), *_tagged("sn2", type="status"), _collector()]
            by_via = _by_via(await _run(flows, [("1", {"payload": "test"})]))
            for via in ["sn", "sn2"]:
                assert len(by_via[via]) == 1
                status = by_via[via][0]["status"]
                assert status["text"] == "my-status"
                assert status["random"] == "otherProperty"
                assert status["source"] == {"id": _id("1"), "type": "function", "name": "a"}

        @pytest.mark.asyncio
        @pytest.mark.it('passes a status event to the adjacent scoped status node ')
        async def test_passes_a_status_event_to_the_adjacent_scoped_status_node(self):
            flows = [{"id": T1, "type": "tab"}, _func("1", "node.status({text: 'my-status'});", name="a"),
                     *_tagged("sn", type="status", scope=[_id("2")]),
                     *_tagged("sn2", type="status", scope=[_id("1")]), _collector()]
            by_via = _by_via(await _run(flows, [("1", {"payload": "test"})]))
            assert "sn" not in by_via
            assert len(by_via["sn2"]) == 1
            status = by_via["sn2"][0]["status"]
            assert status["text"] == "my-status"
            assert status["source"] == {"id": _id("1"), "type": "function", "name": "a"}

        @pytest.mark.asyncio
        @pytest.mark.it('passes a status event to the group scoped status node')
        async def test_passes_a_status_event_to_the_group_scoped_status_node(self):
            flows = [{"id": T1, "type": "tab"}, _group("g1", parent="g3"), _group("g2"), _group("g3"),
                     _func("1", "node.status({text: 'my-status'});", g=_id("g1"), name="a"),
                     *_tagged("sn", type="status", g=_id("g1"), scope="group"),
                     *_tagged("sn2", type="status", g=_id("g2"), scope="group"),
                     *_tagged("sn3", type="status", g=_id("g3"), scope="group"),
                     *_tagged("sn4", type="status", g=_id("g2")), _collector()]
            by_via = _by_via(await _run(flows, [("1", {"payload": "test"})]))
            assert len(by_via["sn"]) == 1
            assert "sn2" not in by_via
            assert len(by_via["sn3"]) == 1

    @pytest.mark.describe('#handleError')
    class TestHandleError:

        @pytest.mark.asyncio
        @pytest.mark.it('passes an error event to the adjacent catch node')
        async def test_passes_an_error_event_to_the_adjacent_catch_node(self):
            flows = [{"id": T1, "type": "tab"}, _func("1", "node.error('my-error', msg);", name="a"),
                     *_tagged("sn", type="catch"), *_tagged("sn2", type="catch"),
                     *_tagged("sn3", type="catch", uncaught=True), _collector()]
            by_via = _by_via(await _run(flows, [("1", {"a": "foo"})]))
            for via in ["sn", "sn2"]:
                assert len(by_via[via]) == 1
                error = by_via[via][0]["error"]
                assert error["message"] == "my-error"
                assert {k: error["source"][k] for k in ["id", "type", "name"]} == \
                    {"id": _id("1"), "type": "function", "name": "a"}
            # Node sn3 has uncaught:true - so should not get called
            assert "sn3" not in by_via

        @pytest.mark.asyncio
        @pytest.mark.it('passes an error event to the adjacent scoped catch node ')
        async def test_passes_an_error_event_to_the_adjacent_scoped_catch_node(self):
            flows = [{"id": T1, "type": "tab"}, _func("1", "node.error('my-error', msg);", name="a"),
                     _func("3", "node.error('my-error-2', msg);"),
                     *_tagged("sn", type="catch", scope=[_id("2")]), *_tagged("sn2", type="catch", scope=[_id("1")]),
                     *_tagged("sn3", type="catch", uncaught=True), *_tagged("sn4", type="catch", uncaught=True),
                     _collector()]
            by_via = _by_via(await _run(flows, [("1", {"a": "foo"})]))
            assert "sn" not in by_via and "sn3" not in by_via and "sn4" not in by_via
            assert by_via["sn2"][0]["error"]["message"] == "my-error"
            assert by_via["sn2"][0]["error"]["source"]["id"] == _id("1")
            # An error that sn and sn2 ignore goes to sn3 and sn4.
            by_via = _by_via(await _run(flows, [("3", {"a": "foo-2"})]))
            assert "sn" not in by_via and "sn2" not in by_via
            assert len(by_via["sn3"]) == 1 and len(by_via["sn4"]) == 1
            assert by_via["sn3"][0]["error"]["message"] == "my-error-2"
            assert by_via["sn3"][0]["error"]["source"]["id"] == _id("3")
            assert by_via["sn3"][0]["error"]["source"]["type"] == "function"

        @pytest.mark.asyncio
        @pytest.mark.it('passes an error event to the group scoped catch node')
        async def test_passes_an_error_event_to_the_group_scoped_catch_node(self):
            flows = [{"id": T1, "type": "tab"}, _group("g1", parent="g3"), _group("g2"), _group("g3"),
                     _func("1", "node.error('my-error', msg);", g=_id("g1"), name="a"),
                     *_tagged("sn", type="catch", g=_id("g1"), scope="group"),
                     *_tagged("sn2", type="catch", g=_id("g2"), scope="group"),
                     *_tagged("sn3", type="catch", g=_id("g3"), scope="group"),
                     *_tagged("sn4", type="catch", g=_id("g2")), _collector()]
            by_via = _by_via(await _run(flows, [("1", {"a": "foo"})]))
            assert len(by_via["sn"]) == 1
            assert "sn2" not in by_via
            assert len(by_via["sn3"]) == 1

        @pytest.mark.asyncio
        @pytest.mark.it('group catch-all ignores handled errors regardless of catch node order')
        async def test_group_catch_all_ignores_handled_errors_regardless_of_catch_node_order(self):
            flows = [{"id": T1, "type": "tab"}, _group("g1"), _group("g2"),
                     _func("1", "node.error('my-error', msg);", g=_id("g1"), name="a"),
                     _func("3", "node.error('unhandled-error', msg);", g=_id("g1"), name="c"),
                     *_tagged("c1-scoped", type="catch", g=_id("g1"), scope=[_id("1")]),
                     *_tagged("c1-all", type="catch", g=_id("g1"), scope="group", uncaught=True),
                     _func("2", "node.error('my-error', msg);", g=_id("g2"), name="b"),
                     *_tagged("c2-all", type="catch", g=_id("g2"), scope="group", uncaught=True),
                     *_tagged("c2-scoped", type="catch", g=_id("g2"), scope=[_id("2")]), _collector()]
            by_via = _by_via(await _run(flows, [("1", {"a": "foo"}), ("2", {"a": "foo"})]))
            # node-scoped catch handles the error in both groups
            assert len(by_via["c1-scoped"]) == 1 and len(by_via["c2-scoped"]) == 1
            # catch-all must ignore it in both groups, order notwithstanding
            assert "c1-all" not in by_via and "c2-all" not in by_via
            # regression guard: catch-all still fires when nothing else handles it
            by_via = _by_via(await _run(flows, [("3", {"a": "bar"})]))
            assert len(by_via["c1-all"]) == 1 and "c1-scoped" not in by_via

        @pytest.mark.asyncio
        @pytest.mark.it('moves any existing error object sideways')
        async def test_moves_any_existing_error_object_sideways(self):
            flows = [{"id": T1, "type": "tab"}, _func("1", "node.error('my-error', msg);", name="a"),
                     *_tagged("sn", type="catch"), _collector()]
            msg = _by_via(await _run(flows, [("1", {"a": "foo", "error": "existing"})]))["sn"][0]
            assert msg["_error"] == "existing"
            assert msg["error"]["message"] == "my-error"
            assert {k: msg["error"]["source"][k] for k in ["id", "type", "name"]} == \
                {"id": _id("1"), "type": "function", "name": "a"}

        @pytest.mark.asyncio
        @pytest.mark.it('handles a msg with an own hasOwnProperty property')
        async def test_handles_a_msg_with_an_own_hasownproperty_property(self):
            flows = [{"id": T1, "type": "tab"}, _func("1", "node.error('my-error', msg);", name="a"),
                     *_tagged("sn", type="catch"), _collector()]
            caught = _by_via(await _run(flows, [
                ("1", {"hasOwnProperty": 1, "error": "existing"}),
                ("1", {"error": {"hasOwnProperty": 1, "source": {"id": "x"}}})]))["sn"]
            assert len(caught) == 2
            first = next(m for m in caught if m["_error"] == "existing")
            assert first["error"]["message"] == "my-error"

        @pytest.mark.asyncio
        @pytest.mark.it('prevents an error looping more than 10 times')
        async def test_prevents_an_error_looping_more_than_10_times(self):
            # The catch node sends the error back to the node that raises it again.
            flows = [{"id": T1, "type": "tab"},
                     _func("1", "node.log('handled'); node.error('loop', msg); return null;"),
                     _node("c", [["1", "out"]], type="catch", scope=[_id("1")]), _collector()]
            take_node_logs()
            caught = await _run(flows, [("1", {"payload": "test"})], 0.3)
            logs = take_node_logs()
            assert _count(logs, "1", "handled") == 10
            assert [m["error"]["source"]["count"] for m in caught] == list(range(1, 10))
            assert _count(logs, "1", "Message exceeded maximum number of catches") == 1

    @pytest.mark.describe('#handleComplete')
    class TestHandleComplete:

        @pytest.mark.asyncio
        @pytest.mark.it('passes a complete event to the adjacent Complete node')
        async def test_passes_a_complete_event_to_the_adjacent_complete_node(self):
            flows = [{"id": T1, "type": "tab"}, _func("1", "return msg;", wires=[["2"]], name="a"),
                     _func("2", "return msg;", wires=[["3"]]), _func("3", "return msg;", foo="a"),
                     *_tagged("cn", type="complete", scope=[_id("1"), _id("3")]), _collector()]
            by_via = _by_via(await _run(flows, [("1", {"payload": "hello world"})]))
            assert len(by_via["cn"]) == 2

    @pytest.mark.describe("#send")
    class TestSend:

        @staticmethod
        def _flows(func="return msg;"):
            return [{"id": T1, "type": "tab"}, _func("1", func, wires=[["2"]]),
                    {"id": _id("2"), "z": T1, "type": "test-once"},
                    _node("c", [["2"]], type="catch", scope=[_id("1")], uncaught=False)]

        @staticmethod
        def _from_1(handler):
            """Call `handler` only for the send events of node `1`."""
            n1 = _id("1")

            def filtered(event):
                first = event[0] if isinstance(event, list) else event
                return handler(event) if first["source"]["id"] == n1 else None
            return filtered

        @staticmethod
        def _to_2(handler):
            n2 = _id("2")
            return lambda event: handler(event) if event["destination"]["id"] == n2 else None

        async def _send(self, hooks_to_add, msgs, func="return msg;"):
            pnex_flow.hooks_clear()
            try:
                for hook_id, handler in hooks_to_add:
                    pnex_flow.hooks_add(hook_id, handler)
                return await _run(self._flows(func), [("1", msg) for msg in msgs], 0.3)
            finally:
                pnex_flow.hooks_clear()

        @pytest.mark.asyncio
        @pytest.mark.it("sends a message - no cloning")
        async def test_sends_a_message_no_cloning(self):
            sent, received = [], []

            def on_send(events):
                events[0]["cloneMessage"] = False
                sent.append(events[0]["msgRef"])

            msgs = await self._send([("onSend", self._from_1(on_send)),
                                     ("onReceive", self._to_2(lambda e: received.append(e["msgRef"])))],
                                    [{"payload": "hello"}])
            assert [m["payload"] for m in msgs] == ["hello"]
            assert received == sent

        @pytest.mark.asyncio
        @pytest.mark.it("sends a message - cloning")
        async def test_sends_a_message_cloning(self):
            sent, received = [], []

            def on_send(events):
                events[0]["cloneMessage"] = True
                sent.append(events[0]["msgRef"])

            msgs = await self._send([("onSend", self._from_1(on_send)),
                                     ("onReceive", self._to_2(lambda e: received.append(e)))],
                                    [{"payload": "hello"}])
            assert [m["payload"] for m in msgs] == ["hello"]
            # The message is a copy: the same content, another message.
            assert received[0]["msg"]["payload"] == "hello"
            assert received[0]["msgRef"] != sent[0]

        @pytest.mark.asyncio
        @pytest.mark.it("sends multiple messages")
        async def test_sends_multiple_messages(self):
            sent, received = [], []

            def on_send(events):
                for event in events:
                    event["cloneMessage"] = False
                    sent.append(event["msgRef"])

            msgs = await self._send([("onSend", self._from_1(on_send)),
                                     ("onReceive", self._to_2(lambda e: received.append(e["msgRef"])))],
                                    [{"payload": "x"}],
                                    func="node.send([[{payload: 'hello'}, {payload: 'world'}]]);")
            assert [m["payload"] for m in msgs] == ["hello", "world"]
            assert len(sent) == 2 and received == sent

        @pytest.mark.asyncio
        @pytest.mark.it("sends a message - triggers hooks")
        async def test_sends_a_message_triggers_hooks(self):
            called, refs = [], {}

            def on_send(events):
                called.append("onSend")
                assert len(events) == 1
                events[0]["cloneMessage"] = True
                refs["sent"] = events[0]["msgRef"]

            def pre_route(event):
                called.append("preRoute")
                assert event["msgRef"] == refs["sent"]
                assert event["destination"]["node"] is None

            def pre_deliver(event):
                called.append("preDeliver")
                # Cloning has happened, and the destination node is known.
                assert event["msgRef"] != refs["sent"]
                assert event["destination"]["node"]["id"] == _id("2")

            msgs = await self._send([
                ("onSend", self._from_1(on_send)),
                ("preRoute", self._from_1(pre_route)),
                ("preDeliver", self._from_1(pre_deliver)),
                ("postDeliver", self._from_1(lambda e: called.append("postDeliver"))),
                ("onReceive", self._to_2(lambda e: called.append("received"))),
            ], [{"payload": "hello"}])
            assert [m["payload"] for m in msgs] == ["hello"]
            assert called == ["onSend", "preRoute", "preDeliver", "postDeliver", "received"]

        @pytest.mark.describe("errors thrown by hooks are reported to the sending node")
        class TestHookErrors:

            async def _test_hook(self, hook, msg_expected):
                send = TestFlow.TestSend()

                def fail(name):
                    def handler(event):
                        first = event[0] if isinstance(event, list) else event
                        if first["msg"]["payload"] == "trigger-" + name:
                            raise Exception(name + " Error")
                    return send._from_1(handler)

                msgs = await send._send([(h, fail(h)) for h in ("onSend", "preRoute", "preDeliver", "postDeliver")],
                                        [{"payload": "trigger-" + hook}])
                received = [m for m in msgs if "error" not in m]
                errors = [m["error"]["message"] for m in msgs if "error" in m]
                assert (len(received) == 1) == msg_expected
                assert len(errors) == 1 and hook in errors[0]

            @pytest.mark.asyncio
            @pytest.mark.it("onSend")
            async def test_on_send(self):
                await self._test_hook("onSend", False)

            @pytest.mark.asyncio
            @pytest.mark.it("preRoute")
            async def test_pre_route(self):
                await self._test_hook("preRoute", False)

            @pytest.mark.asyncio
            @pytest.mark.it("preDeliver")
            async def test_pre_deliver(self):
                await self._test_hook("preDeliver", False)

            @pytest.mark.asyncio
            @pytest.mark.it("postDeliver")
            async def test_post_deliver(self):
                await self._test_hook("postDeliver", True)

        @pytest.mark.describe("hooks can stop the sending of messages")
        class TestHooksCanStop:

            async def _test_hook(self, hook):
                send = TestFlow.TestSend()

                def halt(name):
                    def handler(event):
                        first = event[0] if isinstance(event, list) else event
                        if first["msg"]["payload"] == "trigger-" + name:
                            return False
                    return send._from_1(handler)

                msgs = await send._send([(h, halt(h)) for h in ("onSend", "preRoute", "preDeliver", "postDeliver")],
                                        [{"payload": "pass"}, {"payload": "trigger-" + hook}])
                # `pass` arrives, the halted message does not, and no error is reported.
                assert msgs == [{**msgs[0], "payload": "pass"}]

            @pytest.mark.asyncio
            @pytest.mark.it("onSend")
            async def test_on_send(self):
                await self._test_hook("onSend")

            @pytest.mark.asyncio
            @pytest.mark.it("preRoute")
            async def test_pre_route(self):
                await self._test_hook("preRoute")

            @pytest.mark.asyncio
            @pytest.mark.it("preDeliver")
            async def test_pre_deliver(self):
                await self._test_hook("preDeliver")

    @pytest.mark.describe('#env')
    class TestEnv:

        @pytest.mark.asyncio
        @pytest.mark.it('can instantiate a node with environment variable property values of group and tab')
        async def test_can_instantiate_a_node_with_environment_variable_property_values_of_group_and_tab(self):
            flows = [
                {"id": _id("gc"), "type": "global-config", "env": _env([("V0", "gv0"), ("V1", "gv1"), ("V3", "gv3")])},
                {"id": T1, "type": "tab", "env": _env([("V0", "t1v0"), ("V2", "t1v2")])},
                _group("g1", env=_env([("V0", "g1v0"), ("V1", "g1v1")])),
                _group("g2", parent="g1", env=_env([("V1", "g2v1")])),
                _change("t1__V0", "${V0}"),
                _change("t1g1V0", "${V0}", group="g1"),
                _change("t1g1V1", "${V1}", group="g1"),
                _change("t1g2V0", "${V0}", group="g2"),
                _change("t1g2V1", "${V1}", group="g2"),
                _change("t1g2V2", "${V2}", group="g2"),
                _change("t1g2V3", "${V3}", group="g2"),
                _change("t1__V1", "${V1}"),
                _collector(),
            ]
            keys = ["t1__V0", "t1__V1", "t1g1V0", "t1g1V1", "t1g2V0", "t1g2V1", "t1g2V2", "t1g2V3"]
            assert await _payloads(flows, keys) == {
                "t1__V0": "t1v0", "t1__V1": "gv1", "t1g1V0": "g1v0", "t1g1V1": "g1v1",
                "t1g2V0": "g1v0", "t1g2V1": "g2v1", "t1g2V2": "t1v2", "t1g2V3": "gv3",
            }

        @pytest.mark.asyncio
        @pytest.mark.it('can use environment variables named after Object.prototype properties')
        async def test_can_use_environment_variables_with_prototype_names(self):
            flows = [
                {"id": T1, "type": "tab", "env": _env([("hasOwnProperty", "t1v0")])},
                _group("g1", env=_env([("hasOwnProperty", "g1v0")])),
                _change("t1__V0", "${hasOwnProperty}"),
                _change("t1g1V0", "${hasOwnProperty}", group="g1"),
                _change("t1__V1", "${constructor}"),
                _collector(),
            ]
            # `constructor` is an environment variable that is not set: the text does not change.
            assert await _payloads(flows, ["t1__V0", "t1g1V0", "t1__V1"]) == {
                "t1__V0": "t1v0", "t1g1V0": "g1v0", "t1__V1": "${constructor}"}

        @pytest.mark.asyncio
        @pytest.mark.it('can access environment variable property using $parent')
        async def test_can_access_environment_variable_property_using_parent(self):
            flows = [
                {"id": _id("gc"), "type": "global-config", "env": _env([("V0", "gv0"), ("V1", "gv1")])},
                {"id": T1, "type": "tab", "env": _env([("V0", "v0")])},
                _group("g1", env=_env([("V0", "v1"), ("V1", "v2")])),
                _group("g2", parent="g1", env=_env([("V1", "v3")])),
                _change("1", "${$parent.V0}"),
                _change("2", "${$parent.V0}", group="g1"),
                _change("3", "${$parent.V1}", group="g1"),
                _change("4", "${$parent.V1}", group="g2"),
                _change("5", "${$parent.V1}"),
                _collector(),
            ]
            assert await _payloads(flows, "12345") == {"1": "gv0", "2": "v0", "3": "gv1", "4": "v2", "5": "gv1"}

        @pytest.mark.asyncio
        @pytest.mark.it('can define environment variable using JSONata')
        async def test_can_define_environment_variable_using_jsonata(self):
            flows = [
                {"id": T1, "type": "tab", "env": _env([("V0", "1+2")], "jsonata")},
                _group("g1", env=_env([("V1", "2+3")], "jsonata")),
                # `$(V0)` would put the number 3 in a `to` that the change node reads as a string: the
                # `env` type reads the same variable.
                _change("1", "V0", group="g1", tot="env"),
                _change("2", "V1", group="g1", tot="env"),
                _collector(),
            ]
            assert await _payloads(flows, "12") == {"1": 3, "2": 5}

        @pytest.mark.asyncio
        @pytest.mark.it('global flow can access global-config defined environment variables')
        async def test_global_flow_can_access_global_config_defined_environment_variables(self):
            flows = [
                # The editor sends the credentials of the `global-config` node with the deploy.
                {"id": _id("gc"), "type": "global-config",
                 "env": [{"name": "GC0", "value": "3+4", "type": "jsonata"}, {"name": "GC_CRED", "type": "cred"}],
                 "credentials": {"map": {"GC_CRED": "gc_cred"}}},
                {"id": T1, "type": "tab"},
                _change("1", "GC0", tot="env"),
                _change("2", "GC_CRED", tot="env"),
                _collector(),
            ]
            assert await _payloads(flows, "12") == {"1": 7, "2": "gc_cred"}

        @pytest.mark.asyncio
        @pytest.mark.it('can access global environment variables defined as JSONata values')
        async def test_can_access_global_environment_variables_defined_as_jsonata_values(self):
            # The upstream body is the same as the test above.
            flows = [
                {"id": T1, "type": "tab", "env": _env([("V0", "1+2")], "jsonata")},
                _group("g1", env=_env([("V1", "2+3")], "jsonata")),
                # `$(V0)` would put the number 3 in a `to` that the change node reads as a string: the
                # `env` type reads the same variable.
                _change("1", "V0", group="g1", tot="env"),
                _change("2", "V1", group="g1", tot="env"),
                _collector(),
            ]
            assert await _payloads(flows, "12") == {"1": 3, "2": 5}
