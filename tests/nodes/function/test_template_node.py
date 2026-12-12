import pytest

from tests import *

@pytest.mark.describe('template node')
class TestTemplateNode:

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload using node-configured template')
    async def test_0001(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "payload", 
            "template": "payload={{payload}}", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        msgs = await run_flow_with_msgs_ntimes(flows, [
            {"payload": "foo", "topic": "bar", "template": "this should be ignored as the node has its own template {{payload}}"}
        ], 1)
        
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo'
        assert msgs[0]['template'] == 'this should be ignored as the node has its own template {{payload}}'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify the configured property using msg.template')
    async def test_0002(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "randomProperty", 
            "template": "", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        msgs = await run_flow_with_msgs_ntimes(flows, [
            {"payload": "foo", "topic": "bar", "template": "payload={{payload}}"}
        ], 1)
        
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'foo'
        assert msgs[0]['template'] == 'payload={{payload}}'
        assert msgs[0]['randomProperty'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should be able to overwrite msg.template using the template from msg.template')
    async def test_0003(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "payload", 
            "template": "", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        msgs = await run_flow_with_msgs_ntimes(flows, [
            {"payload": "foo", "topic": "bar", "template": "topic={{topic}}"}
        ], 1)
        
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'topic=bar'
        assert msgs[0]['template'] == 'topic={{topic}}'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from msg.template')
    async def test_0004(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "payload", 
            "template": "", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        injections = [
            {"payload": "foo", "topic": "bar", "template": "topic={{topic}}"},
            {"payload": "foo", "topic": "another bar", "template": "topic={{topic}}"},
            {"payload": "foo", "topic": "bar", "template": "payload={{payload}}"}
        ]
        
        msgs = await run_flow_with_msgs_ntimes(flows, injections, 3)
        
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'topic=bar'
        assert msgs[0]['template'] == 'topic={{topic}}'
        
        assert msgs[1]['topic'] == 'another bar'
        assert msgs[1]['payload'] == 'topic=another bar'
        assert msgs[1]['template'] == 'topic={{topic}}'
        
        assert msgs[2]['topic'] == 'bar'
        assert msgs[2]['payload'] == 'payload=foo'
        assert msgs[2]['template'] == 'payload={{payload}}'

    @pytest.mark.asyncio
    @pytest.mark.it('env var should modify payload from env variable')
    async def test_0005(self):
        """Upstream sets `process.env.TEST`. PNeX Flow never gives the process env to flows (SEC-3),
        so the variable is an env variable of the tab: the lookup of the node is the same."""
        flows = [{"id": "t1", "type": "tab", "env": [{"name": "TEST", "value": "xyzzy", "type": "str"}]},
                 {"id": "1", "type": "template", "z": "t1", "field": "payload",
                  "template": "payload={{env.TEST}}", "wires": [["2"]]},
                 {"id": "2", "type": "test-once", "z": "t1"}]
        msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": "foo", "topic": "bar"}], 1)
        assert msgs[0]['payload'] == 'payload=xyzzy'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from flow context')
    async def test_0006(self):
        msgs = await _run_with_context('payload={{flow.value}}', [{'t': 'set', 'p': 'value', 'pt': 'flow', 'to': 'foo', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from persistable flow context')
    async def test_0007(self):
        msgs = await _run_with_context('payload={{flow[memory1].value}}', [{'t': 'set', 'p': '#:(memory1)::value', 'pt': 'flow', 'to': 'foo', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should handle nested context tags - property not set')
    async def test_0008(self):
        msgs = await _run_with_context('{{#flow.time}}time={{flow.time}}{{/flow.time}}{{^flow.time}}!time{{/flow.time}}{{#flow.random}}random={{flow.random}}randomtime={{flow.randomtime}}{{/flow.random}}{{^flow.random}}!random{{/flow.random}}', [])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == '!time!random'

    @pytest.mark.asyncio
    @pytest.mark.it('should handle nested context tags - property set')
    async def test_0009(self):
        msgs = await _run_with_context('{{#flow.time}}time={{flow.time}}{{/flow.time}}{{^flow.time}}!time{{/flow.time}}{{#flow.random}}random={{flow.random}}randomtime={{flow.randomtime}}{{/flow.random}}{{^flow.random}}!random{{/flow.random}}', [{'t': 'set', 'p': 'time', 'pt': 'flow', 'to': '123', 'tot': 'str'}, {'t': 'set', 'p': 'random', 'pt': 'flow', 'to': '456', 'tot': 'str'}, {'t': 'set', 'p': 'randomtime', 'pt': 'flow', 'to': '789', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'time=123random=456randomtime=789'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from two persistable flow context')
    async def test_0010(self):
        msgs = await _run_with_context('payload={{flow[memory1].value}}/{{flow[memory2].value}}', [{'t': 'set', 'p': '#:(memory1)::value', 'pt': 'flow', 'to': 'foo', 'tot': 'str'}, {'t': 'set', 'p': '#:(memory2)::value', 'pt': 'flow', 'to': 'bar', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo/bar'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from global context')
    async def test_0011(self):
        msgs = await _run_with_context('payload={{global.value}}', [{'t': 'set', 'p': 'value', 'pt': 'global', 'to': 'foo', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from persistable global context')
    async def test_0012(self):
        msgs = await _run_with_context('payload={{global[memory1].value}}', [{'t': 'set', 'p': '#:(memory1)::value', 'pt': 'global', 'to': 'foo', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from two persistable global context')
    async def test_0013(self):
        msgs = await _run_with_context('payload={{global[memory1].value}}/{{global[memory2].value}}', [{'t': 'set', 'p': '#:(memory1)::value', 'pt': 'global', 'to': 'foo', 'tot': 'str'}, {'t': 'set', 'p': '#:(memory2)::value', 'pt': 'global', 'to': 'bar', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo/bar'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload from persistable flow & global context')
    async def test_0014(self):
        msgs = await _run_with_context('payload={{flow[memory1].value}}/{{global[memory1].value}}', [{'t': 'set', 'p': '#:(memory1)::value', 'pt': 'flow', 'to': 'foo', 'tot': 'str'}, {'t': 'set', 'p': '#:(memory1)::value', 'pt': 'global', 'to': 'bar', 'tot': 'str'}])
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo/bar'

    @pytest.mark.asyncio
    @pytest.mark.it('should handle missing node context')
    async def test_0015(self):
        # Without `z`, the nodes are in the global flow, as upstream.
        node = {"id": "1", "type": "template", "field": "payload",
                "template": "payload={{flow.value}},{{global.value}}", "wires": [["2"]]}
        msgs = await run_flow_with_msgs_ntimes([node, {"id": "2", "type": "test-once"}],
                                               [{"payload": "foo", "topic": "bar"}], 1)
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=,'

    @pytest.mark.asyncio
    @pytest.mark.it('should handle escape characters in Mustache format and JSON output mode')
    async def test_0016(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "payload", "syntax": "mustache",
            "template": '{"data":"{{payload}}"}', "output": "json", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        original_payload = "line\t1\nline\\2\r\nline\b3\f"
        msgs = await run_flow_with_msgs_ntimes(flows, [
            {"payload": original_payload}
        ], 1)
        
        # Should parse as JSON and handle escape characters
        assert isinstance(msgs[0]['payload'], dict), "Result should be parsed as JSON object"
        assert 'data' in msgs[0]['payload'], "JSON should contain 'data' field"
        assert msgs[0]['payload']['data'] == original_payload, "Data field should match original payload with escape characters preserved"

    @pytest.mark.asyncio
    @pytest.mark.it('should modify payload in plain text mode')
    async def test_0017(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "payload", "syntax": "plain",
            "template": "payload={{payload}}", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        msgs = await run_flow_with_msgs_ntimes(flows, [
            {"payload": "foo", "topic": "bar"}
        ], 1)
        
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload={{payload}}'  # Should not process template in plain mode

    @pytest.mark.asyncio
    @pytest.mark.it('should modify flow context')
    async def test_0018(self):
        msgs = await _run_and_read_context('payload', 'flow', 'payload')
        # The message is intact, the result is in the context.
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'foo'
        assert msgs[0]['ctx'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify persistable flow context')
    async def test_0019(self):
        msgs = await _run_and_read_context('#:(memory1)::payload', 'flow', '#:(memory1)::payload')
        # The message is intact, the result is in the context.
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'foo'
        assert msgs[0]['ctx'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify global context')
    async def test_0020(self):
        msgs = await _run_and_read_context('payload', 'global', 'payload')
        # The message is intact, the result is in the context.
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'foo'
        assert msgs[0]['ctx'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should modify persistable global context')
    async def test_0021(self):
        msgs = await _run_and_read_context('#:(memory1)::payload', 'global', '#:(memory1)::payload')
        # The message is intact, the result is in the context.
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'foo'
        assert msgs[0]['ctx'] == 'payload=foo'


    @pytest.mark.asyncio
    @pytest.mark.it('should handle if the field isn\'t set')
    async def test_0022(self):
        node = {
            "id": "1", "z": "0", "type": "template", 
            "template": "payload={{payload}}", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        msgs = await run_flow_with_msgs_ntimes(flows, [
            {"payload": "foo", "topic": "bar"}
        ], 1)
        
        assert msgs[0]['topic'] == 'bar'
        assert msgs[0]['payload'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should handle deeper objects')
    async def test_0023(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "topic.foo.bar",
            "template": "payload={{payload.doh.rei.me}}", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        msgs = await run_flow_with_msgs_ntimes(flows, [{"payload": {"doh": {"rei": {"me": "foo"}}}}], 1)
        assert msgs[0]['topic']['foo']['bar'] == 'payload=foo'

    @pytest.mark.asyncio
    @pytest.mark.it('should handle block contexts objects')
    async def test_0024(self):
        node = {
            "id": "1", "z": "0", "type": "template", 
            "template": "A{{#payload.A}}{{payload.A}}{{.}}{{/payload.A}}B", "wires": [["2"]]
        }
        console_node = {"id": "2", "type": "test-once", "z": "0"}
        flows = [{"id": "0", "type": "tab"}, node, console_node]
        
        msgs = await run_flow_with_msgs_ntimes(flows, [
            {"payload": {"A": "abc"}}
        ], 1)
        
        assert msgs[0]['payload'] == 'AabcabcB'

    @pytest.mark.asyncio
    @pytest.mark.it('should raise error if passed bad template')
    async def test_0025(self):
        node = {
            "id": "1", "z": "0", "type": "template", "field": "payload",
            "template": "payload={{payload", "wires": [["2"]]
        }
        flows = [{"id": "0", "type": "tab"}, node, {"id": "2", "type": "test-once", "z": "0"},
                 {"id": "3", "z": "0", "type": "catch", "scope": ["1"], "uncaught": False, "wires": [["2"]]}]
        msgs = await run_flow_with_msgs_ntimes(flows, [{"nid": "1", "msg": {"payload": "foo"}}], 1)
        assert msgs[0]["error"]["source"]["type"] == "template"
        assert msgs[0]["error"]["message"].startswith("Unclosed tag at ")


async def _run_with_context(template, rules):
    """Upstream sets the context with `n1.context()` before `n1.receive`: here a change node does it."""
    flows = [{"id": "t1", "type": "tab"},
             {"id": "0", "type": "change", "z": "t1", "rules": rules, "wires": [["1"]]},
             {"id": "1", "type": "template", "z": "t1", "field": "payload", "template": template, "wires": [["2"]]},
             {"id": "2", "type": "test-once", "z": "t1"}]
    return await run_flow_with_msgs_ntimes(flows, [{"nid": "0", "msg": {"payload": "foo", "topic": "bar"}}], 1)


async def _run_and_read_context(field, field_type, key):
    """Upstream reads the context with `n2.context()`: here a change node copies it to `msg.ctx`."""
    flows = [{"id": "t1", "type": "tab"},
             {"id": "1", "type": "template", "z": "t1", "field": field, "fieldType": field_type,
              "template": "payload={{payload}}", "wires": [["3"]]},
             {"id": "3", "type": "change", "z": "t1", "wires": [["2"]],
              "rules": [{"t": "set", "p": "ctx", "pt": "msg", "to": key, "tot": field_type}]},
             {"id": "2", "type": "test-once", "z": "t1"}]
    return await run_flow_with_msgs_ntimes(flows, [{"payload": "foo", "topic": "bar"}], 1)
