"""Ported specs for `RED.util.exec` (`@node-red/util/lib/exec.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/util/lib/exec_spec.js` (v5.0.10). The module is
`pnex_flow_core::utils::exec`. Upstream stubs `child_process.spawn` with a fake process that emits
six output chunks. Here a real `sh` writes the same chunks, with a short pause between them so
each chunk is one read. A command that does not exist gives the spawn error, as Node.js.
"""

import sys

import pytest

from tests import *

pytestmark = pytest.mark.skipif(sys.platform == 'win32', reason="the commands of these tests are POSIX `sh` scripts")

# stdout "1", stderr "a", "b", stdout "2", "3", stderr "c", as the upstream fake process.
CHUNKS = "printf 1; sleep 0.1; printf a >&2; sleep 0.1; printf b >&2; sleep 0.1; " \
         "printf 2; sleep 0.1; printf 3; sleep 0.1; printf c >&2; exit {code}"


def run(code=0, emit=False):
    return pnex_flow.util_exec_run("sh", ["-c", CHUNKS.format(code=code)], emit=emit)


@pytest.mark.describe('runtime/exec')
class TestExec:

    @pytest.mark.it('runs command and resolves on success - no emit')
    def test_resolves_no_emit(self):
        result = run()
        assert result["resolved"] is True
        assert result["events"] == []
        assert (result["code"], result["stdout"], result["stderr"]) == (0, "123", "abc")

    @pytest.mark.it('runs command and resolves on success - emit')
    def test_resolves_emit(self):
        result = run(emit=True)
        assert result["resolved"] is True
        events = result["events"]
        # The command line, the six chunks, then the return code.
        assert len(events) == 8
        assert sorted(e["payload"]["data"] for e in events[1:7]) == ["1", "2", "3", "a", "b", "c"]
        assert events[0]["payload"]["data"].startswith("sh -c printf 1")
        assert events[7]["payload"] == {"ts": events[7]["payload"]["ts"], "data": "rc=0", "end": True}
        assert len({e["id"] for e in events}) == 1

    @pytest.mark.it('runs command and rejects on error - close')
    def test_rejects_close(self):
        result = run(code=123)
        assert result["resolved"] is False
        assert (result["code"], result["stdout"], result["stderr"]) == (123, "123", "abc")

    @pytest.mark.it('runs command and rejects on error - error')
    def test_rejects_error(self):
        result = pnex_flow.util_exec_run("pnex-flow-no-such-command", ["1", "2", "3"])
        assert result["resolved"] is False
        assert result["code"] < 0
        assert result["stdout"] == ""
        assert result["stderr"].startswith("Error: spawn pnex-flow-no-such-command")
