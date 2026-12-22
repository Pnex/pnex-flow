"""Ported specs for the runtime `Node` object.

Upstream: `3rd-party/node-red/test/unit/@node-red/runtime/lib/nodes/Node_spec.js` (v5.0.12).
The upstream spec builds a JavaScript `Node` with a stubbed flow. In PNeX Flow the nodes are Rust,
and the JavaScript `Node` API exists only as the `node` object of the `function` node. So these
tests drive that object through flows, and observe the flow side (`catch`, `complete`, `status`
nodes, node logs) where upstream reads its stubs.

The hook tests register Python handlers (`hooks_add`): a handler sees the events of all the nodes of
the flow, so it keeps the events of node `123`. A runtime event is a dict (see `crates/pymod/src/hooks.rs`).
"""

import pytest

from tests import *

TAB = "0000000000000789"


def _function(func, node_id="1", **extra):
    return {"id": node_id, "z": TAB, "type": "function", "func": func, "wires": [["2"]], **extra}


def _flow(*nodes):
    return [{"id": TAB, "type": "tab"}, *nodes, {"id": "2", "z": TAB, "type": "test-once"}]


def _catch(scope="1"):
    return {"id": "8", "z": TAB, "type": "catch", "scope": [scope], "uncaught": False, "wires": [["2"]]}


N123 = "0000000000000123"


class _Hooks:
    """Upstream `hooks.add(...)` in the test and `hooks.clear()` after it."""

    def __enter__(self):
        pnex_flow.hooks_clear()
        return self

    def __exit__(self, *exc):
        pnex_flow.hooks_clear()

    def add(self, hook_id, handler):
        pnex_flow.hooks_add(hook_id, handler)


def _of_123(handler):
    """Call `handler` only for the events of node `123`."""
    def filtered(event):
        node = event.get("destination") or event.get("node")
        return handler(event) if node["id"] == N123 else None
    return filtered


async def _run_with_sentinel(flows, msg):
    """Send `msg` to node `123`, then a sentinel to the collector, so that the run ends."""
    return await run_flow_for_seconds_scheduled(
        flows, [{"nid": "123", "msg": msg, "delay_ms": 0}, {"nid": "2", "msg": {"payload": "sentinel"}, "delay_ms": 300}],
        0.6)


def _logs(level=None):
    return [log for log in take_node_logs() if level is None or log["level"] == level]


@pytest.mark.describe('Node')
class TestNode:

    @pytest.mark.describe('#constructor')
    class TestConstructor:

        @pytest.mark.asyncio
        @pytest.mark.it('is called with an id and a type')
        async def test_id_and_type(self):
            flows = _flow({**_function("throw new Error('x');", node_id="123"), "wires": []}, _catch("123"))
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "x"}], 1, injectee_node_id="123")
            source = msgs[0]["error"]["source"]
            assert source["id"] == "0000000000000123"
            assert source["type"] == "function"
            assert "name" not in source

        @pytest.mark.asyncio
        @pytest.mark.it('is called with an id, a type and a name')
        async def test_id_type_and_name(self):
            flows = _flow({**_function("throw new Error('x');", node_id="123", name="barney"), "wires": []},
                          _catch("123"))
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "x"}], 1, injectee_node_id="123")
            source = msgs[0]["error"]["source"]
            assert source["id"] == "0000000000000123"
            assert source["type"] == "function"
            assert source["name"] == "barney"

        @pytest.mark.asyncio
        @pytest.mark.it('is called with an id, a type and some wires')
        async def test_id_type_and_wires(self):
            flows = _flow({**_function("return [{payload: 'a'}, {payload: 'b'}];", node_id="123", outputs=2),
                           "wires": [["2"], ["2"]]})
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "x"}], 2, injectee_node_id="123")
            assert sorted(m["payload"] for m in msgs) == ["a", "b"]

    @pytest.mark.describe('#close')
    class TestClose:

        @pytest.mark.asyncio
        @pytest.mark.it('emits close event when closed')
        async def test_close_event(self):
            take_node_logs()
            func = "node.on('close', function() { node.log('closed'); }); return msg;"
            await run_flow_with_msgs_ntimes(_flow(_function(func)), [{"payload": "x"}], 1)
            assert [log["msg"] for log in _logs("INFO")] == ["closed"]

        @pytest.mark.asyncio
        @pytest.mark.it('returns a promise when provided a callback with a done parameter')
        async def test_close_waits_for_done(self):
            take_node_logs()
            func = ("node.on('close', function(done) { setTimeout(function() { node.log('closed'); done(); }, 50); });"
                    " return msg;")
            await run_flow_with_msgs_ntimes(_flow(_function(func)), [{"payload": "x"}], 1)
            # The engine stop waited for `done`: the log of the timer is there.
            assert [log["msg"] for log in _logs("INFO")] == ["closed"]

        @pytest.mark.asyncio
        @pytest.mark.it('accepts a callback with "removed" and "done" parameters')
        async def test_close_removed_and_done(self):
            take_node_logs()
            func = ("node.on('close', function(removed, done) {"
                    " setTimeout(function() { node.log('removed:' + removed); done(); }, 50); });"
                    " return msg;")
            flows = [
                {"id": TAB, "type": "tab"},
                {"id": "5", "z": TAB, "type": "inject", "once": True, "onceDelay": 0.05, "repeat": "",
                 "props": [{"p": "payload"}], "payload": "x", "payloadType": "str", "wires": [["1"]]},
                {**_function(func), "wires": []},
            ]
            # The deploy removes the function node: `close(removed = true)`.
            await pnex_flow.redeploy_flows(flows, [{"id": TAB, "type": "tab"}], 0.3, TEST_PNEX_FLOW_CONFIG)
            assert [log["msg"] for log in _logs("INFO")] == ["removed:true"]

        @pytest.mark.asyncio
        @pytest.mark.it('allows multiple close handlers to be registered')
        async def test_multiple_close_handlers(self):
            take_node_logs()
            func = ("node.on('close', function(done) { setTimeout(function() { node.log('a'); done(); }, 50); });"
                    "node.on('close', function(done) { setTimeout(function() { node.log('b'); done(); }, 75); });"
                    "node.on('close', function() { node.log('c'); });"
                    " return msg;")
            await run_flow_with_msgs_ntimes(_flow(_function(func)), [{"payload": "x"}], 1)
            assert sorted(log["msg"] for log in _logs("INFO")) == ["a", "b", "c"]

    @pytest.mark.describe('#receive')
    class TestReceive:

        @pytest.mark.asyncio
        @pytest.mark.it('emits input event when called')
        async def test_input_event(self):
            msgs = await run_flow_with_msgs_ntimes(_flow(_function("return msg;")), [{"payload": "hello world"}], 1)
            assert msgs[0]["payload"] == "hello world"

        @pytest.mark.asyncio
        @pytest.mark.it('writes metric info with undefined msg')
        async def test_receive_undefined(self):
            func = "msg.payload = typeof msg._msgid; return msg;"
            msgs = await run_flow_with_msgs_ntimes(_flow(_function(func)), [None], 1)
            assert msgs[0]["payload"] == "string"

        @pytest.mark.asyncio
        @pytest.mark.it('writes metric info with null msg')
        async def test_receive_null(self):
            # The bridge has one `None` for JavaScript `undefined` and `null`.
            func = "msg.payload = typeof msg._msgid; return msg;"
            msgs = await run_flow_with_msgs_ntimes(_flow(_function(func)), [None], 1)
            assert msgs[0]["payload"] == "string"

        @pytest.mark.asyncio
        @pytest.mark.it('handles thrown errors')
        async def test_thrown_errors(self):
            flows = _flow({**_function("throw new Error('test error');"), "wires": []}, _catch())
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "hello world"}], 1)
            assert msgs[0]["payload"] == "hello world"
            assert "test error" in msgs[0]["error"]["message"]

        @pytest.mark.asyncio
        @pytest.mark.it('calls parent flow handleComplete when callback provided')
        async def test_complete_on_done(self):
            flows = _flow({**_function("setTimeout(function() { node.done(); }, 20);"), "wires": []},
                          {"id": "7", "z": TAB, "type": "complete", "scope": ["1"], "uncaught": False,
                           "wires": [["2"]]})
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "hello world"}], 1)
            assert msgs[0]["payload"] == "hello world"

        @pytest.mark.skip(reason="several `input` listeners on one node need a node written in JavaScript and "
                                 "loaded with the Node.js `require`: PNeX Flow nodes are Rust, and the function "
                                 "node forbids `node.on('input')`, as upstream")
        @pytest.mark.asyncio
        @pytest.mark.it('calls parent flow handleComplete when multiple callbacks provided')
        async def test_complete_multiple_callbacks(self):
            pass

        @pytest.mark.asyncio
        @pytest.mark.it('logs error if callback provides error')
        async def test_done_with_error(self):
            take_node_logs()
            flows = _flow({**_function("node.done(new Error('test error'));"), "wires": []}, _catch())
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "hello world"}], 1)
            assert msgs[0]["payload"] == "hello world"
            assert msgs[0]["error"]["message"] == "Error: test error"
            assert [log["msg"] for log in _logs("ERROR")] == ["Error: test error"]

        @pytest.mark.asyncio
        @pytest.mark.it('triggers onComplete hook when done callback provided')
        async def test_on_complete_hook(self):
            events = []
            with _Hooks() as hooks:
                hooks.add("onComplete", _of_123(events.append))
                flows = _flow({**_function("node.done();", node_id="123"), "wires": []},
                              {"id": "7", "z": TAB, "type": "complete", "scope": ["123"], "uncaught": False,
                               "wires": [["2"]]})
                msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "hello world"}], 1, injectee_node_id="123")
            # The hook runs before `handleComplete`, which the `complete` node shows.
            assert msgs[0]["payload"] == "hello world"
            assert len(events) == 1
            assert events[0]["error"] is None
            assert events[0]["msg"]["payload"] == "hello world"
            assert events[0]["node"]["id"] == N123
            assert events[0]["node"]["node"]["id"] == N123

        @pytest.mark.asyncio
        @pytest.mark.it('triggers onComplete hook when done callback provided - with error')
        async def test_on_complete_hook_with_error(self):
            events = []
            with _Hooks() as hooks:
                hooks.add("onComplete", _of_123(events.append))
                # `node.done()` in the script tells the function node that the script completes its
                # messages: the node is then a node with a `done` callback, as upstream's.
                func = "if (false) { node.done(); } node.done(new Error('test error'));"
                flows = _flow({**_function(func, node_id="123"), "wires": []},
                              _catch("123"),
                              {"id": "7", "z": TAB, "type": "complete", "scope": ["123"], "uncaught": False,
                               "wires": [["2"]]})
                msgs = await _run_with_sentinel(flows, {"payload": "hello world"})
            assert len(events) == 1
            assert events[0]["error"] == "Error: test error"
            assert events[0]["msg"]["payload"] == "hello world"
            assert events[0]["node"]["node"]["id"] == N123
            # The error goes to `catch`, and `handleComplete` is not called: no `complete` message.
            assert [m.get("error", {}).get("message") for m in msgs] == ["Error: test error", None]

        @pytest.mark.asyncio
        @pytest.mark.it("triggers hooks when receiving a message")
        async def test_receive_hooks(self):
            called = []
            refs = []

            def on_receive(event):
                called.append("onReceive")
                refs.append(event["msgRef"])
                assert event["destination"]["node"]["id"] == N123

            def post_receive(event):
                called.append("postReceive")
                refs.append(event["msgRef"])

            with _Hooks() as hooks:
                hooks.add("onReceive", _of_123(on_receive))
                hooks.add("postReceive", _of_123(post_receive))
                # The `send` of the node shows when its input handler runs.
                hooks.add("onSend", lambda events: called.append("input") if events[0]["source"]["id"] == N123
                          else None)
                flows = _flow(_function("return msg;", node_id="123"))
                msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "hello world"}], 1, injectee_node_id="123")
            assert msgs[0]["payload"] == "hello world"
            assert called == ["onReceive", "input", "postReceive"]
            assert refs[0] == refs[1]

        @pytest.mark.describe("errors thrown by hooks are reported")
        class TestHookErrors:

            async def _test_hook(self, hook, msg_expected):
                def fail(name):
                    def handler(event):
                        if event["msg"]["payload"] == "trigger-" + name:
                            raise Exception(name + " Error")
                    return _of_123(handler)

                with _Hooks() as hooks:
                    hooks.add("onReceive", fail("onReceive"))
                    hooks.add("postReceive", fail("postReceive"))
                    take_node_logs()
                    flows = _flow(_function("return msg;", node_id="123"))
                    msgs = await _run_with_sentinel(flows, {"payload": "trigger-" + hook})
                assert len(msgs) == (2 if msg_expected else 1)
                errors = [log["msg"] for log in _logs("ERROR") if log["id"] == N123]
                assert len(errors) == 1 and hook in errors[0]

            @pytest.mark.asyncio
            @pytest.mark.it("onReceive")
            async def test_on_receive(self):
                await self._test_hook("onReceive", False)

            @pytest.mark.asyncio
            @pytest.mark.it("postReceive")
            async def test_post_receive(self):
                await self._test_hook("postReceive", True)

    @pytest.mark.describe("hooks can halt receive")
    class TestHooksCanHaltReceive:

        @pytest.mark.asyncio
        @pytest.mark.it("onReceive")
        async def test_on_receive(self):
            with _Hooks() as hooks:
                hooks.add("onReceive", _of_123(lambda e: False if e["msg"]["payload"] == "trigger-onReceive" else None))
                take_node_logs()
                flows = _flow(_function("return msg;", node_id="123"))
                msgs = await _run_with_sentinel(flows, {"payload": "trigger-onReceive"})
            assert [m["payload"] for m in msgs] == ["sentinel"]
            assert _logs("ERROR") == []

    @pytest.mark.describe('#send')
    class TestSend:

        @pytest.mark.asyncio
        @pytest.mark.it('emits a single message')
        async def test_single_message(self):
            msgs = await run_flow_with_msgs_ntimes(_flow(_function("node.send(msg);")), [{"payload": "hello world"}], 1)
            assert msgs[0]["payload"] == "hello world"

        @pytest.mark.asyncio
        @pytest.mark.it('emits a message with callback provided send')
        async def test_send_then_done(self):
            msgs = await run_flow_with_msgs_ntimes(_flow(_function("node.send(msg); node.done();")),
                                                   [{"payload": "hello world"}], 1)
            assert msgs[0]["payload"] == "hello world"

        @pytest.mark.asyncio
        @pytest.mark.it('emits multiple messages on a single output')
        async def test_multiple_on_one_output(self):
            func = "node.send([[{payload: 'hello world'}, {payload: 'hello world again'}]]);"
            msgs = await run_flow_with_msgs_ntimes(_flow(_function(func)), [{"payload": "x"}], 2)
            assert [m["payload"] for m in msgs] == ["hello world", "hello world again"]

        @pytest.mark.asyncio
        @pytest.mark.it('emits messages to multiple outputs')
        async def test_multiple_outputs(self):
            def tag(node_id):
                return {"id": node_id, "z": TAB, "type": "change", "wires": [["2"]],
                        "rules": [{"t": "set", "p": "to", "pt": "msg", "to": node_id, "tot": "str"},
                                  {"t": "set", "p": "mid", "pt": "msg", "to": "_msgid", "tot": "msg"}]}
            func = "node.send([{payload: 'hello world'}, null, {payload: 'hello world again'}]);"
            flows = _flow({**_function(func, outputs=3), "wires": [["a2"], ["a3"], ["a4", "a5"]]},
                          tag("a2"), tag("a3"), tag("a4"), tag("a5"))
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "x"}], 3)
            got = sorted((m["to"], m["payload"]) for m in msgs)
            assert got == [("a2", "hello world"), ("a4", "hello world again"), ("a5", "hello world again")]
            # The copies of one `send` keep the message id.
            assert len({m["mid"] for m in msgs}) == 1

        @pytest.mark.asyncio
        @pytest.mark.it('emits no messages')
        async def test_no_messages(self):
            msgs = await run_flow_for_seconds_scheduled(
                _flow(_function("node.send(); return null;")),
                [{"nid": "1", "msg": {"payload": "x"}, "delay_ms": 0},
                 {"nid": "2", "msg": {"payload": "sentinel"}, "delay_ms": 300}],
                0.6,
            )
            assert [m["payload"] for m in msgs] == ["sentinel"]

    @pytest.mark.describe('#log')
    class TestLog:

        @pytest.mark.asyncio
        @pytest.mark.it('produces a log message')
        async def test_log(self):
            take_node_logs()
            await run_flow_with_msgs_ntimes(_flow(_function("node.log('a log message'); return msg;", node_id="123")),
                                            [{"payload": "x"}], 1, injectee_node_id="123")
            [log] = _logs("INFO")
            assert {k: log[k] for k in ("level", "id", "type", "msg", "z")} == {
                "level": "INFO", "id": "0000000000000123", "type": "function", "msg": "a log message", "z": TAB}
            assert "name" not in log

        @pytest.mark.asyncio
        @pytest.mark.it('produces a log message with a name')
        async def test_log_with_name(self):
            take_node_logs()
            node = _function("node.log('a log message'); return msg;", node_id="123", name="barney")
            await run_flow_with_msgs_ntimes(_flow(node), [{"payload": "x"}], 1, injectee_node_id="123")
            [log] = _logs("INFO")
            assert {k: log[k] for k in ("level", "id", "name", "type", "msg", "z")} == {
                "level": "INFO", "id": "0000000000000123", "name": "barney", "type": "function",
                "msg": "a log message", "z": TAB}

    @pytest.mark.describe('#warn')
    class TestWarn:

        @pytest.mark.asyncio
        @pytest.mark.it('produces a warning message')
        async def test_warn(self):
            take_node_logs()
            await run_flow_with_msgs_ntimes(_flow(_function("node.warn('a warning'); return msg;", node_id="123")),
                                            [{"payload": "x"}], 1, injectee_node_id="123")
            [log] = _logs("WARN")
            assert {k: log[k] for k in ("level", "id", "type", "msg", "z")} == {
                "level": "WARN", "id": "0000000000000123", "type": "function", "msg": "a warning", "z": TAB}

    @pytest.mark.describe('#error')
    class TestError:

        @pytest.mark.asyncio
        @pytest.mark.it('handles a null error message')
        async def test_null_error(self):
            flows = _flow({**_function("node.error(null, msg);"), "wires": []}, _catch())
            msgs = await run_flow_with_msgs_ntimes(flows, [{"a": 1}], 1)
            assert msgs[0]["a"] == 1
            assert msgs[0]["error"]["message"] == ""

        @pytest.mark.asyncio
        @pytest.mark.it('produces an error message')
        async def test_error(self):
            flows = _flow({**_function("node.error('This is an error', msg);"), "wires": []}, _catch())
            msgs = await run_flow_with_msgs_ntimes(flows, [{"a": 2}], 1)
            assert msgs[0]["a"] == 2
            assert msgs[0]["error"]["message"] == "This is an error"

    @pytest.mark.describe('#status')
    class TestStatus:

        async def _status(self, value):
            flows = _flow({**_function(f"node.status({value}); return null;"), "wires": []},
                          {"id": "6", "z": TAB, "type": "status", "scope": ["1"], "wires": [["2"]]})
            msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "x"}], 1)
            status = dict(msgs[0]["status"])
            status.pop("source", None)
            return status

        @pytest.mark.asyncio
        @pytest.mark.it('publishes status')
        async def test_status(self):
            status = await self._status('{fill: "green", shape: "dot", text: "connected"}')
            assert status == {"fill": "green", "shape": "dot", "text": "connected"}

        @pytest.mark.asyncio
        @pytest.mark.it('publishes status for plain string')
        async def test_status_string(self):
            assert await self._status('"text status"') == {"text": "text status"}

        @pytest.mark.asyncio
        @pytest.mark.it('publishes status for plain boolean')
        async def test_status_boolean(self):
            assert await self._status('false') == {"text": "false"}

        @pytest.mark.asyncio
        @pytest.mark.it('publishes status for plain number')
        async def test_status_number(self):
            assert await self._status('123') == {"text": "123"}

    @pytest.mark.describe('#metric')
    class TestMetric:
        """`Node.metric` is the Rust `red_log::node_metric`, driven through the bridge; a recording
        log handler takes the place of the sinon stub of `Log.log`."""

        @pytest.mark.it('produces a metric message')
        def test_metric_message(self):
            recorder = pnex_flow.log_add_recorder()
            try:
                pnex_flow.node_metric("123", "abc", "test.metric", {"payload": "foo", "_msgid": "987654321"}, "15mb")
                [loginfo] = pnex_flow.log_recorded(recorder)
            finally:
                pnex_flow.log_remove_recorder(recorder)
            loginfo.pop("timestamp")
            assert loginfo == {"value": "15mb", "level": 99, "nodeid": "123", "event": "node.abc.test.metric",
                               "msgid": "987654321"}

    @pytest.mark.describe('#metric')
    class TestMetricValue:

        @pytest.mark.it('returns metric value if eventname undefined')
        def test_metric_enabled(self):
            assert isinstance(pnex_flow.node_metric("123", "abc", None, {"payload": "foo"}, "15mb"), bool)

        @pytest.mark.it('returns not defined if eventname defined')
        def test_metric_event(self):
            assert pnex_flow.node_metric("123", "abc", "info", {"payload": "foo", "_msgid": "987654321"}, "15mb") is None
