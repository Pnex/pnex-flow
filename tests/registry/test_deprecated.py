"""Ported spec of the deprecated node types (`@node-red/registry/lib/deprecated.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/deprecated_spec.js` (v5.0.10).
The table is `crates/core/src/runtime/registry/deprecated.rs`. The engine uses it when a flow
has a missing type: the log names the module of a type that moved out of the core.
"""

import pytest

from tests import *


@pytest.mark.describe('deprecated')
class TestDeprecated:

    @pytest.mark.it('should return info on a node')
    def test_should_return_info_on_a_node(self):
        assert pnex_flow.registry_deprecated("irc in") == {"module": "node-red-node-irc"}

    @pytest.mark.it('should return null for non-deprecated node')
    def test_should_return_null_for_non_deprecated_node(self):
        assert pnex_flow.registry_deprecated("foo") is None
