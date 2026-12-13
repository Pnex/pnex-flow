"""The runtime plugins spec (`test/unit/@node-red/runtime/lib/plugins_spec.js`, v5.0.10).

Upstream has one `it.skip` whose body is only a comment. The runtime plugin functions are the
registry functions, checked by `tests/runtime_api/test_plugins.py` and `tests/registry/`.
"""

import pytest


@pytest.mark.describe('runtime/plugins')
class TestRuntimePlugins:

    @pytest.mark.skip(reason="upstream test is it.skip with no body: nothing to check")
    @pytest.mark.it('delegates all functions to registry module')
    def test_0001(self):
        pass
