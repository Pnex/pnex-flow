"""Ported specs for the runtime `Subflow` object.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/flows/Subflow_spec.js` (v5.0.12).
The upstream spec registers stub node types and reads their counters. Here the stubs are real nodes:

- `test`: a `function` node that logs `handled` for each message and `stopped` when it closes;
- `testStatus`, `testError`: a `function` node that calls `node.status()` or `node.error()`;
- `testEnv`, `testNameEnv`, `testIDEnv`: a `function` node that reads `env.get()`.

The node logs (`take_node_logs()`) give the counters, and a `test-once` node collects what the
`status` or `catch` node receives.
"""

import pytest

from tests import *


def _id(name):
    return red_id(f"subflow_spec:{name}")


T1 = _id("t1")


def _node(key, /, z=T1, wires=None, **extra):
    return {"id": _id(key), "z": z, "wires": [[_id(w) for w in port] for port in (wires or [])], **extra}


def _test(key, /, z=T1, wires=None, **extra):
    extra.setdefault("name", key)  # A node in a subflow instance gets a new id: count it by name.
    return _node(key, z, wires, type="function", func="node.log('handled'); return msg;",
                 finalize="node.log('stopped');", **extra)


def _func(key, func, /, z=T1, wires=None, **extra):
    return _node(key, z, wires, type="function", func=func, **extra)


def _subflow(name, ins, outs, **extra):
    return {"id": _id(name), "type": "subflow", "name": "Subflow 2", "info": "",
            "in": [{"wires": [{"id": _id(i)} for i in port]} for port in ins],
            "out": [{"wires": [{"id": _id(i), "port": 0} for i in port]} for port in outs], **extra}


def _instance(key, subflow, wires, /, z=T1, **extra):
    return _node(key, z, wires, type=f"subflow:{_id(subflow)}", **extra)


def _collector(name="out"):
    return {"id": _id(name), "z": T1, "type": "test-once"}


def _count(logs, name, text):
    return sum(1 for log in logs if log.get("name") == name and log["msg"] == text)


def _status_flow(sf_extra=None, sf_node=None, scope=None):
    status = _node("sn", wires=[["out"]], type="status")
    if scope:
        status["scope"] = [_id(s) for s in scope]
    return [
        {"id": T1, "type": "tab"},
        _test("1", wires=[["2"]], name="a"),
        _instance("2", "sf1", [["3"]]),
        _test("3"),
        _subflow("sf1", [["sf1-1"]], [["sf1-1"]], **(sf_extra or {})),
        sf_node or _func("sf1-1", "node.status({text:'test status'});", z=_id("sf1"), name="test-status-node"),
        status,
        _collector(),
    ]


def _error_flow(scope=None):
    catch = _node("sn", wires=[["out"]], type="catch", uncaught=False)
    if scope:
        catch["scope"] = [_id(s) for s in scope]
    return [
        {"id": T1, "type": "tab"},
        _test("1", wires=[["2"]], name="a"),
        _instance("2", "sf1", [["3"]]),
        _test("3"),
        _subflow("sf1", [["sf1-1"]], [["sf1-1"]]),
        _func("sf1-1", "node.error('test error', msg);", z=_id("sf1"), name="test-error-node"),
        catch,
        _collector(),
    ]


def _env_flow(env_node, tab_extra=None, instance_extra=None, sf_extra=None):
    return [
        {"id": T1, "type": "tab", **(tab_extra or {})},
        _test("1", wires=[["2"]]),
        _instance("2", "sf1", [["out"]], **(instance_extra or {})),
        _subflow("sf1", [["sf1-1"]], [["sf1-2"]], **(sf_extra or {})),
        _test("sf1-1", z=_id("sf1"), wires=[["sf1-2"]]),
        {**env_node, "id": _id("sf1-2"), "z": _id("sf1"), "wires": [[]]},
        _collector(),
    ]


async def _first(flows):
    return (await run_flow_with_msgs_ntimes(flows, [{"nid": _id("1"), "msg": {"payload": "test"}}], 1))[0]


@pytest.mark.describe('Subflow')
class TestSubflow:

    @pytest.mark.describe('#start')
    class TestStart:

        @pytest.mark.asyncio
        @pytest.mark.it('instantiates a subflow and stops it')
        async def test_instantiates_a_subflow_and_stops_it(self):
            flows = [
                {"id": T1, "type": "tab"},
                _test("1", wires=[["2"]], foo="a"),
                _instance("2", "sf1", [["3"], ["4"]]),
                _test("3", foo="a", wires=[["out"]]),
                _test("4", foo="a", wires=[["out"]]),
                _subflow("sf1", [["sf1-1"]], [["sf1-2"], ["sf1"]]),
                _test("sf1-1", z=_id("sf1"), wires=[["sf1-2"]]),
                _test("sf1-2", z=_id("sf1"), wires=[[]]),
                _collector(),
            ]
            take_node_logs()
            await run_flow_for_seconds(flows, [{"nid": _id("1"), "msg": {"payload": "test"}}], 0.3)
            logs = take_node_logs()
            for name in ["1", "3", "4", "sf1-1", "sf1-2"]:
                assert _count(logs, name, "handled") == 1, name
                assert _count(logs, name, "stopped") == 1, name

        @pytest.mark.asyncio
        @pytest.mark.it('instantiates a subflow inside a subflow and stops it')
        async def test_instantiates_a_subflow_inside_a_subflow_and_stops_it(self):
            sf2 = {"id": _id("sf2"), "type": "subflow", "name": "Subflow 2", "info": "", "in": [{"wires": []}],
                   "out": [{"wires": [{"id": _id("sf2"), "port": 0}]}]}
            flows = [
                {"id": T1, "type": "tab"},
                _test("1", wires=[["2"]], foo="a"),
                _instance("2", "sf1", [["3"], ["4"]]),
                _test("3", foo="a", wires=[["out"]]),
                _test("4", foo="a"),
                _subflow("sf1", [["sf1-1"]], [["sf1-2"]]),
                sf2,
                _collector(),
                _test("sf1-1", z=_id("sf1"), wires=[["sf1-2"]]),
                _instance("sf1-2", "sf2", [[]], z=_id("sf1")),
            ]
            take_node_logs()
            await run_flow_for_seconds(flows, [{"nid": _id("1"), "msg": {"payload": "test"}}], 0.3)
            logs = take_node_logs()
            assert _count(logs, "1", "handled") == 1
            assert _count(logs, "3", "handled") == 1
            assert all(_count(logs, name, "stopped") == 1 for name in ["1", "3", "4", "sf1-1"])

        @pytest.mark.asyncio
        @pytest.mark.it('rewires a subflow node on update/start')
        async def test_rewires_a_subflow_node_on_update_start(self):
            # An inject node plays node "1": it sends one message on each start.
            flows = [
                {"id": T1, "type": "tab"},
                _node("0", wires=[["1"]], type="inject", once=True, onceDelay=0, repeat="", props=[]),
                _test("1", wires=[["2"]], foo="a"),
                _instance("2", "sf1", [["3"]]),
                _test("3", foo="a"),
                _test("4", foo="a"),
                _subflow("sf1", [["sf1-1"]], [["sf1-2"]]),
                _test("sf1-1", z=_id("sf1"), wires=[["sf1-2"]]),
                _test("sf1-2", z=_id("sf1"), wires=[[]]),
            ]
            new_flows = [dict(n) for n in flows]
            new_flows[3] = _instance("2", "sf1", [["4"]])
            take_node_logs()
            await pnex_flow.redeploy_flows(flows, new_flows, 0.3, TEST_PNEX_FLOW_CONFIG)
            logs = take_node_logs()
            assert _count(logs, "1", "handled") == 2
            assert _count(logs, "sf1-2", "handled") == 2
            assert _count(logs, "3", "handled") == 1
            assert _count(logs, "4", "handled") == 1

    @pytest.mark.describe('#stop')
    class TestStop:

        @pytest.mark.asyncio
        @pytest.mark.it('stops subflow instance nodes')
        async def test_stops_subflow_instance_nodes(self):
            flows = [
                {"id": T1, "type": "tab"},
                _test("1", wires=[["2"]], foo="a"),
                _instance("2", "sf1", [["3"]]),
                _test("3", foo="a"),
                _subflow("sf1", [["sf1-1"]], [["sf1-1"]]),
                _test("sf1-1", z=_id("sf1")),
            ]
            # A `nodes` deploy that changes the instance 2 stops it, with the nodes of its subflow.
            new_flows = [*flows[:2], _instance("2", "sf1", [["3"]], name="changed"), *flows[3:]]
            take_node_logs()
            await pnex_flow.redeploy_flows(flows, new_flows, 0.1, TEST_PNEX_FLOW_CONFIG, "nodes")
            logs = take_node_logs()
            # The last stop of the engine stops all the nodes one more time.
            assert [_count(logs, k, "stopped") for k in ("1", "sf1-1", "3")] == [1, 2, 1]

    @pytest.mark.describe('#handleStatus')
    class TestHandleStatus:

        @pytest.mark.asyncio
        @pytest.mark.it("passes a status event to the subflow's parent tab status node - all scope")
        async def test_passes_a_status_event_to_the_subflows_parent_tab_status_node_all_scope(self):
            msg = await _first(_status_flow())
            assert msg["status"]["text"] == "test status"
            assert msg["status"]["source"]["type"] == "function"
            assert msg["status"]["source"]["name"] == "test-status-node"

        @pytest.mark.asyncio
        @pytest.mark.it("passes a status event to the subflow's parent tab status node - targetted scope")
        async def test_passes_a_status_event_to_the_subflows_parent_tab_status_node_targetted_scope(self):
            msg = await _first(_status_flow(scope=["2"]))
            assert msg["status"]["text"] == "test status"
            assert msg["status"]["source"]["type"] == "function"
            assert msg["status"]["source"]["name"] == "test-status-node"

    @pytest.mark.describe('status node')
    class TestStatusNode:
        SF_STATUS = {"status": {"wires": [{"id": _id("sf1-1"), "port": 0}]}}

        def _flow(self):
            return _status_flow(self.SF_STATUS, _test("sf1-1", z=_id("sf1"), wires=[[]], name="test"))

        async def _status_of(self, msg):
            return (await run_flow_with_msgs_ntimes(self._flow(), [{"nid": _id("1"), "msg": msg}], 1))[0]["status"]

        @pytest.mark.asyncio
        @pytest.mark.it('emits a status event when a message is passed to a subflow-status node - msg.payload as string')
        async def test_emits_a_status_event_msg_payload_as_string(self):
            status = await self._status_of({"payload": "test-payload"})
            assert status["text"] == "test-payload"
            assert status["source"]["id"] == _id("2")
            assert status["source"]["type"] == f"subflow:{_id('sf1')}"

        @pytest.mark.asyncio
        @pytest.mark.it('emits a status event when a message is passed to a subflow-status node - msg.payload as status obj')
        async def test_emits_a_status_event_msg_payload_as_status_obj(self):
            status = await self._status_of({"payload": {"text": "payload-obj"}})
            assert status["text"] == "payload-obj"
            assert status["source"]["id"] == _id("2")
            assert status["source"]["type"] == f"subflow:{_id('sf1')}"

        @pytest.mark.asyncio
        @pytest.mark.it('emits a status event when a message is passed to a subflow-status node - msg.status')
        async def test_emits_a_status_event_msg_status(self):
            status = await self._status_of({"status": {"text": "status-obj"}})
            assert status["text"] == "status-obj"
            assert status["source"]["id"] == _id("2")
            assert status["source"]["type"] == f"subflow:{_id('sf1')}"

        @pytest.mark.asyncio
        @pytest.mark.it('does not emit a regular status event if it contains a subflow-status node')
        async def test_does_not_emit_a_regular_status_event_if_it_contains_a_subflow_status_node(self):
            flows = _status_flow({"status": {"wires": []}})
            flows[1]["wires"][0].append(_id("out"))  # One message for the collector, to end the run.
            msgs = await run_flow_for_seconds(flows, [{"nid": _id("1"), "msg": {"payload": "test-payload"}}], 0.3)
            assert [m for m in msgs if "status" in m] == []

    @pytest.mark.describe('#handleError')
    class TestHandleError:

        @pytest.mark.asyncio
        @pytest.mark.it("passes an error event to the subflow's parent tab catch node - all scope")
        async def test_passes_an_error_event_to_the_subflows_parent_tab_catch_node_all_scope(self):
            msg = await _first(_error_flow())
            assert msg["error"]["message"] == "test error"
            assert msg["error"]["source"]["type"] == "function"
            assert msg["error"]["source"]["name"] == "test-error-node"

        @pytest.mark.asyncio
        @pytest.mark.it("passes an error event to the subflow's parent tab catch node - targetted scope")
        async def test_passes_an_error_event_to_the_subflows_parent_tab_catch_node_targetted_scope(self):
            msg = await _first(_error_flow(scope=["2"]))
            assert msg["error"]["message"] == "test error"
            assert msg["error"]["source"]["type"] == "function"
            assert msg["error"]["source"]["name"] == "test-error-node"

    @pytest.mark.describe('#env var')
    class TestEnvVar:
        TEST_ENV = {"type": "function", "func": (
            "const receivedEnv = {};"
            "['__KEY__','__KEY1__','__KEY2__','__KEY3__','__KEY4__'].forEach(k => { receivedEnv[k] = env.get(k); });"
            "return {payload: env.get('__KEY__'), receivedEnv};")}

        @pytest.mark.skip(reason="process environment variables: PNeX Flow never gives them to flows (SEC-3), "
                                 "because they carry the platform credentials")
        @pytest.mark.it('can access process env var')
        def test_can_access_process_env_var(self):
            pass

        @pytest.mark.asyncio
        @pytest.mark.it('can access subflow env var')
        async def test_can_access_subflow_env_var(self):
            flows = _env_flow(self.TEST_ENV, sf_extra={"env": [{"name": "__KEY__", "value": "__VAL1__", "type": "str"}]})
            assert (await _first(flows))["payload"] == "__VAL1__"

        @pytest.mark.asyncio
        @pytest.mark.it('can access nested subflow env var')
        async def test_can_access_nested_subflow_env_var(self):
            # The `__KEY__` of upstream is a process environment variable: out of scope (SEC-3).
            flows = [
                {"id": T1, "type": "tab", "env": [{"name": "__KEY1__", "value": "t1", "type": "str"}]},
                _test("1", wires=[["2"]]),
                _instance("2", "sf1", [["out"]]),
                {**_subflow("sf1", [["sf1-1"]], [["sf1-2"]]), "name": "Subflow 1",
                 "env": [{"name": "__KEY2__", "value": "sf1", "type": "str"}]},
                {**_subflow("sf2", [["sf2-1"]], [["sf2-2"]]),
                 "env": [{"name": "__KEY3__", "value": "sf2", "type": "str"}]},
                _test("sf1-1", z=_id("sf1"), wires=[["sf1-2"]]),
                _instance("sf1-2", "sf2", [[]], z=_id("sf1"), env=[{"name": "__KEY4__", "value": "sf1-2", "type": "str"}]),
                _test("sf2-1", z=_id("sf2"), wires=[["sf2-2"]]),
                {**self.TEST_ENV, "id": _id("sf2-2"), "z": _id("sf2"), "wires": [[]]},
                _collector(),
            ]
            env = (await _first(flows))["receivedEnv"]
            assert env["__KEY1__"] == "t1"
            assert env["__KEY2__"] == "sf1"
            assert env["__KEY3__"] == "sf2"
            assert env["__KEY4__"] == "sf1-2"

        @pytest.mark.asyncio
        @pytest.mark.it('can access name of subflow as env var')
        async def test_can_access_name_of_subflow_as_env_var(self):
            # A function node reads `NR_NODE_NAME` of itself (`RED.util.getSetting`): `NR_SUBFLOW_NAME`
            # reaches the same branch of `Subflow#getSetting`.
            node = {"type": "function", "func": "return {payload: env.get('NR_SUBFLOW_NAME')};"}
            assert (await _first(_env_flow(node, instance_extra={"name": "SFN"})))["payload"] == "SFN"

        @pytest.mark.asyncio
        @pytest.mark.it('can access id of subflow as env var')
        async def test_can_access_id_of_subflow_as_env_var(self):
            node = {"type": "function", "func": "return {payload: env.get('NR_SUBFLOW_ID')};"}
            assert (await _first(_env_flow(node, instance_extra={"name": "SFN"})))["payload"] == _id("2")

        @pytest.mark.asyncio
        @pytest.mark.it('does not write credential env values into the flow config')
        async def test_does_not_write_credential_env_values(self):
            node = {"type": "function", "func": "return {payload: [env.get('TPL_KEY'), env.get('INST_KEY')]};"}
            flows = _env_flow(
                node,
                instance_extra={"env": [{"name": "INST_KEY", "type": "cred"}], "credentials": {"INST_KEY": "instance-secret"}},
                sf_extra={"env": [{"name": "TPL_KEY", "type": "cred"}, {"name": "INST_KEY", "type": "cred"}],
                          "credentials": {"TPL_KEY": "template-secret", "INST_KEY": "template-inst-secret"}})
            assert (await _first(flows))["payload"] == ["template-secret", "instance-secret"]

            module = pnex_flow.Flows(None, None, None, TEST_PNEX_FLOW_CONFIG)
            await module.set_flows([{**f, "type": "debug"} if f["type"] == "test-once" else f for f in flows])
            await module.start_flows()
            config = module.get_flows()
            await module.stop_flows()
            for element in config:
                assert "credentials" not in element
                for env in element.get("env", []):
                    assert "value" not in env and "ui" not in env
