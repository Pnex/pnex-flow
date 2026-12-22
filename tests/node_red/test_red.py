"""Ported specs for the `node-red` package entry (`node-red/lib/red.js`).

Upstream: `3rd-party/node-red/test/unit/node-red/lib/red_spec.js` (v5.0.12). The package entry of
PNeX Flow is the `pnex-flow` binary: `RED.version()` is its `--version` output. The other upstream
tests are `it.skip` without a body.
"""

import re
import subprocess

import pytest

from tests.editor_api import _binary

EMPTY = "upstream test is it.skip with no body: nothing to check"


@pytest.mark.describe('red/red')
class TestRed:

    @pytest.mark.describe('externals')
    class TestExternals:

        @pytest.mark.it('reports version')
        def test_reports_version(self):
            out = subprocess.run([str(_binary()), '--version'], capture_output=True, text=True, timeout=30)
            assert out.returncode == 0, out.stderr
            assert re.search(r'\d+\.\d+\.\d+(-git)?', out.stdout)

        @pytest.mark.skip(reason=EMPTY)
        @pytest.mark.it('access server externals')
        def test_access_server_externals(self):
            pass

        @pytest.mark.skip(reason=EMPTY)
        @pytest.mark.it('only initialises api component if httpAdmin enabled')
        def test_only_initialises_api(self):
            pass

        @pytest.mark.skip(reason=EMPTY)
        @pytest.mark.it('stubs httpAdmin if httpAdmin disabled')
        def test_stubs_http_admin(self):
            pass

        @pytest.mark.skip(reason=EMPTY)
        @pytest.mark.it('stubs httpNode if httpNode disabled')
        def test_stubs_http_node(self):
            pass
