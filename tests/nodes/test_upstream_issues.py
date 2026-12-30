"""Bugs reported to Node-RED that Node-RED 5.0.12 still has, and their state here.

The number in each name is the issue or the pull request of `node-red/node-red`. The record is
`docs/journal/2026-12-30-upstream-issues.md`. These are not upstream specs: they have no `it()` title.
"""
import asyncio
import copy
import time

import pytest
from tests import *

A = pytest.mark.asyncio

def flow(*nodes, sink='2'):
    return [{"id": "100", "type": "tab"}] + [dict(n, z="100") for n in nodes] + [{"id": "2", "z": "100", "type": "test-once"}]

async def secs(nodes, msgs, seconds=0.6, **kw):
    return await sample(flow(*nodes), [{"nid": "1", "msg": m} for m in msgs], seconds)

async def sample(f, msgs, seconds):
    # The harness never returns when nothing comes out.
    try: return await asyncio.wait_for(run_flow_for_seconds(f, msgs, seconds), seconds + 1.5)
    except asyncio.TimeoutError: return []

def P(ms): return [m.get("payload") for m in ms]

@A
async def test_6209_delay_queue_rate():
    n = {"id": "1", "type": "delay", "pauseType": "queue", "timeout": 1, "timeoutUnits": "seconds", "rate": "20", "nbRateUnits": "1", "rateUnits": "second", "drop": False, "allowrate": True, "outputs": 1, "wires": [["2"]]}
    r = await secs([n], [{"topic": "a", "payload": 1, "rate": 20}, {"topic": "b", "payload": 2}])
    assert P(r) == [1, 2]

@A
async def test_5324_flush_ghost():
    for t in ("delay", "rate"):
        n = {"id": "1", "type": "delay", "pauseType": t, "timeout": 0.1, "timeoutUnits": "seconds", "rate": "10", "nbRateUnits": "1", "rateUnits": "second", "drop": False, "outputs": 1, "wires": [["2"]]}
        f = {"id": "3", "type": "function", "func": "return {flush:1}", "wires": [["1"]]}
        r = await sample(flow(n, f), [{"nid": "3", "msg": {"payload": "x"}}], 0.6)
        assert r == [], t

@A
async def test_5324_flush_event():
    n = {"id": "1", "type": "delay", "pauseType": "rate", "timeout": 0.1, "timeoutUnits": "seconds", "rate": "10", "nbRateUnits": "1", "rateUnits": "second", "drop": False, "outputs": 1, "wires": [["2"]]}
    assert await secs([n], [{"flush": 1, "_msgid": "x", "_event": "node:abc"}]) == []

@A
async def test_flush_count_from_js():
    n = {"id": "1", "type": "delay", "pauseType": "queue", "timeout": 1, "timeoutUnits": "seconds", "rate": "1", "nbRateUnits": "10", "rateUnits": "second", "drop": False, "outputs": 1, "wires": [["2"]]}
    f = {"id": "3", "type": "function", "func": "return [['a','b','c'].map(t=>({topic:t,payload:t})).concat([{flush:4/2}])]", "wires": [["1"]]}
    r = await sample(flow(n, f), [{"nid": "3", "msg": {"payload": "x"}}], 0.6)
    assert P(r) == ["a", "b"]

@A
async def test_4573_csv_crlf():
    n = {"id": "1", "type": "csv", "sep": ",", "hdrin": True, "hdrout": "none", "multi": "one", "ret": "\\n", "temp": "", "skip": "0", "strings": True, "include_empty_strings": True, "include_null_values": False, "wires": [["2"]]}
    assert P(await secs([n], [{"payload": "a,b\r\n1,2\r\n3,4\r\n"}])) == [{"a": 1, "b": 2}, {"a": 3, "b": 4}]

@A
async def test_csv_skip_crlf():
    n = {"id": "1", "type": "csv", "sep": ",", "hdrin": False, "hdrout": "none", "multi": "mult", "ret": "\\n", "temp": "a,b", "skip": "2", "strings": True, "wires": [["2"]]}
    assert P(await secs([n], [{"payload": "x\r\ny\r\n1,2\r\n"}])) == [[{"a": 1, "b": 2}]]

@A
async def test_6204_csv_multiline():
    n = {"id": "1", "type": "csv", "sep": ",", "hdrin": False, "hdrout": "none", "multi": "one", "ret": "\\n", "temp": "", "skip": "0", "wires": [["2"]]}
    assert P(await secs([n], [{"payload": {"a": "x\ny", "b": "z\rw"}}])) == ['"x\ny","z\rw"\n']

@A
async def test_6031_rbe_reset():
    n = {"id": "1", "type": "rbe", "func": "rbe", "gap": "", "start": "", "inout": "out", "septopics": True, "property": "payload", "topi": "device", "wires": [["2"]]}
    r = await secs([n], [{"device": "a", "payload": 1}, {"device": "a", "payload": 1}, {"device": "a", "reset": True}, {"device": "a", "payload": 1}])
    assert P(r) == [1, 1]

@A
async def test_6007_split_buffer():
    s = {"id": "1", "type": "split", "splt": "\\n", "spltType": "str", "arraySplt": 1, "wires": [["2"]]}
    r = await secs([s], [{"payload": {"$__el_type": "Buffer", "data": [65,10,66,10]}}])
    assert len(r) == r[0]["parts"]["count"] == 3

@A
async def test_3983_split_stream_done():
    s = {"id": "1", "type": "split", "splt": "\\n", "spltType": "str", "arraySplt": 1, "stream": True, "wires": [[]]}
    c = {"id": "3", "type": "complete", "scope": ["1"], "uncaught": False, "wires": [["2"]]}
    assert await secs([s, c], [{"payload": "aa"}]) == []

@A
async def test_3933_join_timeout_accumulate():
    j = {"id": "1", "type": "join", "mode": "custom", "build": "object", "property": "payload", "propertyType": "msg", "key": "topic", "joiner": "\\n", "joinerType": "str", "accumulate": True, "timeout": "0.1", "count": "", "wires": [["2"]]}
    d = {"id": "3", "type": "delay", "pauseType": "delayv", "timeout": "0", "timeoutUnits": "seconds", "rate": "1", "wires": [["1"]]}
    r = await sample(flow(j, d), [{"nid": "3", "msg": {"topic": "a", "payload": 1, "delay": 1}}, {"nid": "3", "msg": {"topic": "b", "payload": 2, "delay": 300}}], 0.9)
    assert len(r) == 2, r

@A
async def test_5101_join_done():
    j = {"id": "1", "type": "join", "mode": "custom", "build": "object", "property": "payload", "propertyType": "msg", "key": "topic", "joiner": "\\n", "joinerType": "str", "accumulate": False, "timeout": "", "count": "2", "wires": [[]]}
    c = {"id": "3", "type": "complete", "scope": ["1"], "uncaught": False, "wires": [["2"]]}
    assert P(await secs([j, c], [{"topic": "a", "payload": i} for i in range(4)])) == [0, 1, 2]

def batch(topics): return {"id": "1", "type": "batch", "mode": "concat", "count": 2, "overlap": 0, "interval": 10, "allowEmptySequence": False, "topics": [{"topic": t} for t in topics], "wires": [["2"]]}
def pt(t, i, g): return {"topic": t, "payload": i, "parts": {"id": g, "index": 0, "count": 1}}

@A
async def test_6239_batch_repeat():
    r = await secs([batch(["a", "b", "a"])], [pt("a", 1, "g1"), pt("a", 2, "g2"), pt("b", 3, "g3"), pt("b", 4, "g4")])
    assert P(r) == [1, 3, 1, 2, 4, 2]

@A
async def test_6054_batch_overflow():
    c = {"id": "3", "type": "catch", "scope": ["1"], "uncaught": False, "wires": [["2"]]}
    cfg = copy.deepcopy(TEST_PNEX_FLOW_CONFIG); cfg['runtime']['flow'] = {'node_message_buffer_max_length': 3}
    msgs = [dict(pt("a", i, f"g{i}"), _msgid=f"m{i}") for i in range(4)]
    r = await run_flow_with_msgs_ntimes(flow(batch(["a", "b"]), c), msgs, 1, config=cfg)
    assert P(r) == [3]

@A
async def test_6060_change_ctx_bool():
    f = {"id": "1", "type": "function", "func": "flow.set('v','foo'); return msg", "wires": [["3"]]}
    c = {"id": "3", "type": "change", "rules": [{"t": "change", "p": "v", "pt": "flow", "from": "foo", "fromt": "str", "to": "true", "tot": "bool"}, {"t": "set", "p": "payload", "pt": "msg", "to": "v", "tot": "flow"}], "wires": [["2"]]}
    assert P(await secs([f, c], [{"payload": 0}])) == [True]

@A
async def test_6055_trigger_date():
    t = {"id": "1", "type": "trigger", "op1": "", "op1type": "nul", "op2": "", "op2type": "date", "duration": "200", "extend": True, "units": "ms", "reset": "", "bytopic": "all", "outputs": 1, "wires": [["2"]]}
    s = time.time() * 1000
    r = await secs([t], [{"payload": 1}, {"payload": 2}])
    assert len(r) == 1 and r[0]["payload"] - s > 180

@A
async def test_6052_exec_spawn_error():
    e = {"id": "1", "type": "exec", "command": "/no/such/prog", "addpay": "", "append": "", "useSpawn": "true", "timer": "", "wires": [[], [], []]}
    c = {"id": "3", "type": "catch", "scope": ["1"], "uncaught": False, "wires": [["2"]]}
    assert len(await secs([e, c], [{"payload": 1}])) == 1

@A
async def test_4532_jsonata_msg_in_string():
    c = {"id": "1", "type": "change", "rules": [{"t": "set", "p": "payload", "pt": "msg", "to": "payload & ' msg '", "tot": "jsonata"}], "wires": [["2"]]}
    assert P(await secs([c], [{"payload": "x"}])) == ["x msg "]

@A
async def test_4255_html_accents():
    h = {"id": "1", "type": "html", "tag": "p", "ret": "html", "as": "single", "wires": [["2"]]}
    assert P(await secs([h], [{"payload": "<p>caf\u00e9 <b>\u00e8</b></p>"}])) == [["caf\u00e9 <b>\u00e8</b>"]]

@A
async def test_5953_buffer_isolated():
    s = {"id": "1", "type": "function", "func": "msg.payload=new Uint8Array([1,2]); return msg", "wires": [["3", "4"]]}
    a = {"id": "3", "type": "function", "func": "msg.payload[0]=99; return msg", "wires": [["2"]]}
    b = {"id": "4", "type": "function", "func": "return new Promise(r=>setTimeout(()=>{msg.payload=msg.payload[0];r(msg)},50))", "wires": [["2"]]}
    r = await secs([s, a, b], [{"payload": 0}])
    assert 1 in P(r), r

@A
async def test_6242_file_lines_multibyte(tmp_path):
    p = tmp_path / "t.txt"; p.write_text("a" * 65535 + "\u00e9b\nc", encoding="utf8")
    f = {"id": "1", "type": "file in", "filename": str(p), "filenameType": "str", "format": "lines", "encoding": "none", "wires": [["2"]]}
    assert P(await secs([f], [{"payload": 0}])) == ["a" * 65535 + "\u00e9b", "c"]


@A
async def test_2528_trigger_env_loop():
    t = {"id": "1", "type": "trigger", "op1": "1", "op1type": "str", "op2": "", "op2type": "nul", "duration": "${T_EVERY}", "extend": False, "units": "ms", "reset": "", "bytopic": "all", "outputs": 1, "wires": [["2"]]}
    f = flow(t); f[0]["env"] = [{"name": "T_EVERY", "value": "-100", "type": "num"}]
    assert len(await sample(f, [{"nid": "1", "msg": {"payload": 1}}], 0.6)) >= 3

@A
async def test_6051_change_invalid_from():
    n = {"id": "1", "type": "change", "rules": [{"t": "change", "p": "payload", "pt": "msg", "from": "missing", "fromt": "msg", "to": "X", "tot": "str"}], "wires": [["2"]]}
    c = {"id": "3", "type": "catch", "scope": None, "wires": [["2"]]}
    r = await sample(flow(n, c), [{"nid": "1", "msg": {"payload": "is undefined here"}}], 0.6)
    assert len(r) == 1 and r[0]["error"] and P(r) == ["is undefined here"]

@A
async def test_2700_jsonata_keeps_the_array():
    n = {"id": "1", "type": "change", "rules": [{"t": "set", "p": "payload", "pt": "msg", "to": "payload[true][]", "tot": "jsonata"}], "wires": [["3"]]}
    m = {"id": "3", "type": "change", "rules": [{"t": "set", "p": "output", "pt": "msg", "to": "(payload)[]", "tot": "jsonata"}], "wires": [["2"]]}
    r = await sample(flow(n, m), [{"nid": "1", "msg": {"payload": ["one"]}}], 0.6)
    assert (r[0]["payload"], r[0]["output"]) == (["one"], ["one"])

@A
async def test_4018_tcp_request_null_and_number():
    async def echo(reader, writer):
        while data := await reader.read(100):
            writer.write(data)
    server = await asyncio.start_server(echo, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    n = {"id": "1", "type": "tcp request", "server": "127.0.0.1", "port": str(port), "out": "time", "splitc": "100", "ret": "string", "wires": [["2"]]}
    r = await secs([n], [{"payload": None}, {"payload": 12}, {"payload": "end"}], 1)
    server.close()
    assert "".join(P(r)).endswith("12end")

@A
async def test_5217_udp_text_to_mqtt():
    import random, socket
    from tests.resources.mqtt_broker import mqtt_broker
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0)); udp = s.getsockname()[1]
    async with mqtt_broker(port=0) as (host, port):
        f = flow({"id": "1", "type": "udp in", "iface": "", "port": str(udp), "ipv": "udp4", "multicast": "false", "group": "", "datatype": "utf8", "wires": [["3"]]},
                 {"id": "3", "type": "mqtt out", "topic": "t/udp", "qos": "0", "broker": "9", "wires": []},
                 {"id": "4", "type": "mqtt in", "topic": "t/udp", "qos": "0", "datatype": "buffer", "broker": "9", "wires": [["2"]]})
        f.append({"id": "9", "type": "mqtt-broker", "broker": host, "port": str(port)})
        async def send():
            await asyncio.sleep(0.8)
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                for _ in range(300):
                    s.sendto(random.randbytes(random.randint(1, 1400)), ("127.0.0.1", udp)); await asyncio.sleep(0.001)
                s.sendto(b"end", ("127.0.0.1", udp))
        task = asyncio.create_task(send())
        r = await sample(f, [], 2.5)
        await task
    assert len(r) == 301 and P(r)[-1]["data"] == list(b"end")
