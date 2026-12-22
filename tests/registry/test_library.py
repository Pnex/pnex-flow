"""Ported spec of the example flows of the modules (`@node-red/registry/lib/library.js`).

Upstream: `3rd-party/node-red/test/unit/@node-red/registry/lib/library_spec.js` (v5.0.12).
The tests drive `pnex_flow.ExampleLibrary` (`crates/core/src/runtime/registry/library.rs`), which
the `examples` library of the editor uses. Upstream `library.init()` empties the module-level
library: here each test has a new one.
"""

import pytest

from tests import *
from tests.registry import RESOURCES


@pytest.mark.describe('library api')
class TestLibrary:

    @pytest.mark.it('returns null list when no modules have been registered')
    def test_returns_null_list_when_no_modules_have_been_registered(self):
        assert pnex_flow.ExampleLibrary().get_example_flows() is None

    @pytest.mark.it('returns null path when module is not known')
    def test_returns_null_path_when_module_is_not_known(self):
        assert pnex_flow.ExampleLibrary().get_example_flow_path('foo', 'bar') is None

    @pytest.mark.it('returns valid example paths')
    def test_returns_valid_example_paths(self):
        library = pnex_flow.ExampleLibrary()
        library.add_examples_dir("test-module", str(RESOURCES / 'examples'))
        assert library.get_example_flows() == {"test-module": {"f": ["1.2.3", "one"]}}
        assert library.get_example_flow_path('test-module', 'one') == str(RESOURCES / 'examples' / 'one.json')
        library.remove_examples_dir('test-module')
        assert library.get_example_flows() is None
        assert library.get_example_flow_path('test-module', 'one') is None
