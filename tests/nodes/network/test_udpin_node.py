"""Ported specs for the `udp in` node.

Upstream: `3rd-party/node-red/test/nodes/core/network/32-udpin_spec.js` (v5.0.12).

Like upstream's `checkRecv`, each test deploys a `udp in` node and sends one IPv4 datagram to
it from the test process. A `udp6` node also receives it, as an IPv4-mapped address.
"""

import asyncio
import socket

import pytest

from tests import TEST_PNEX_FLOW_CONFIG, pnex_flow


def _free_udp_port():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


async def _check_recv(datatype, proto, sent, expected):
    port = _free_udp_port()
    flow = [
        {"id": "0", "type": "tab"},
        {"id": "1", "type": "udp in", "z": "0", "group": "", "multicast": False, "port": port, "ipv": proto,
         "datatype": datatype, "iface": "", "wires": [["2"]]},
        {"id": "2", "type": "test-once", "z": "0"},
    ]
    task = asyncio.ensure_future(pnex_flow.run_flows_once(1, 5.0, flow, [], TEST_PNEX_FLOW_CONFIG))
    try:
        # The node binds when the flow starts; send until the datagram is read, as UDP may drop it.
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            while not task.done():
                sock.sendto(sent.encode(), ("127.0.0.1", port))
                await asyncio.wait([task], timeout=0.1)
        msgs = await task
    finally:
        if not task.done():
            task.cancel()
    msg = msgs[0]
    ip = ('::ffff:' if proto == 'udp6' else '') + '127.0.0.1'
    assert msg['ip'] == ip
    assert 'port' in msg
    assert msg['payload'] == expected


BUFFER_HELLO = {"$__el_type": "Buffer", "data": list(b"hello")}


@pytest.mark.describe('UDP in Node')
class TestUdpInNode:
    @pytest.mark.asyncio
    @pytest.mark.it('should recv IPv4 data (Buffer)')
    async def test_0001(self):
        await _check_recv('buffer', 'udp4', 'hello', BUFFER_HELLO)

    @pytest.mark.asyncio
    @pytest.mark.it('should recv IPv4 data (String)')
    async def test_0002(self):
        await _check_recv('utf8', 'udp4', 'hello', 'hello')

    @pytest.mark.asyncio
    @pytest.mark.it('should recv IPv4 data (base64)')
    async def test_0003(self):
        await _check_recv('base64', 'udp4', 'hello', 'aGVsbG8=')

    @pytest.mark.asyncio
    @pytest.mark.it('should recv IPv6 data (Buffer)')
    async def test_0004(self):
        await _check_recv('buffer', 'udp6', 'hello', BUFFER_HELLO)

    @pytest.mark.asyncio
    @pytest.mark.it('should recv IPv6 data (String)')
    async def test_0005(self):
        await _check_recv('utf8', 'udp6', 'hello', 'hello')

    @pytest.mark.asyncio
    @pytest.mark.it('should recv IPv6 data (base64)')
    async def test_0006(self):
        await _check_recv('base64', 'udp6', 'hello', 'aGVsbG8=')
